//! Multi-chart dashboards benchmark suite (`brightfield-bench/dashboards/1`).
//!
//! Measures multi-tile dashboard workloads strictly offline across three tiers:
//!
//! 1. Bundled offline starts (`examples/starts/palmer-penguins`,
//!    `examples/starts/usgs-earthquakes-2025`).
//! 2. Opt-in staged Protocol directories (`--protocol-dir <path>`, repeatable).
//! 3. Compiled-in synthetic 5-tile linked dashboards
//!    (`benchmarks/specs/multi-tile-dashboard.yaml`) at 100,000 and 1,000,000 rows
//!    (100,000 rows under `--quick`).
//!
//! Each workload reports five distinct dashboard operations:
//!
//! 1. Dashboard open: bare DuckDB SQL floor (exact emitted tile SQL run serially on
//!    one connection and in parallel across per-tile connections) beside Brightfield
//!    `first_tile_ms` and `all_tiles_ms` (keeping `first_tile_ms == all_tiles_ms`
//!    while `LiveDashboard::present` renders synchronously), per-tile internal
//!    diagnostics (`tile_0_internal_ms`, `worst_tile_ms`, `worst_tile_id`), query
//!    and scan counts, exact Arrow bytes held, and Vello `FrameInk` readback.
//! 2. Multi-tile crossfilter: 20 distinct drag/click steps propagating `$sel` across
//!    sibling tiles, reporting `coordinator_apply`, `live_apply`, cube hits, worst
//!    single tile, sibling row reduction, and full-window wgpu `frames.steady` and
//!    `frames.interaction`.
//! 3. Tile focus and return: switching between all panels / all tiles and a single
//!    focused tile and returning.
//! 4. In-dashboard shelf and axis edits: worker-backed `bench_install_shelf_preview`
//!    beside worker-backed `ChartDoc::set_axis_row`, separating `main_thread_stall_ms`
//!    from `settle_ms`.
//! 5. Protocol run + dashboard open (for Protocol-backed dashboards): embedded `arc`
//!    subprocess execution (`arc_run_ms`) reported separately from
//!    `dashboard_open_ms`, which times the app's full `Boot::open` path across
//!    both `panels/` and `dashboards/` Protocols.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use brightfield_engine::coordinator::{Coordinator, Interaction};
use brightfield_engine::{Engine, RowsAudience, Session, SqlPredicate};
use brightfield_protocol::layout::Flow;
use brightfield_shell::boundaries;
use brightfield_shell::capture::{
    bench_frames, bench_frames_until_settled, bench_frames_until_settled_prepared,
};
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{LiveDashboard, TileTiming};
use brightfield_shell::protocol_panels;
use brightfield_shell::run::{bench_arc_run_command, ENGINE_ENV};
use brightfield_shell::shelf::{RowEdit, SettingValue, TITLE_ROW};
use brightfield_shell::window::Boot;
use brightfield_spec::analysis::{
    analyse_spec, build_brushable_bindings, BrushKind, ComponentPath,
};
use brightfield_spec::ast::{MarkData, SpecValue};
use brightfield_spec::edit::{self, ChartEdit};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::{emit_sources, SourceKindTag};
use brightfield_sql::ir::ScalarValue;
use brightfield_sql::{collect_marks, collect_plot_groups};
use brightfield_workbench::channel::ShelfChannel;
use serde::Serialize;

use crate::data;
use crate::frame_ink::{self, FrameInk, Picture};
use crate::machine::MachineProfile;
use crate::scenario::Drag;
use crate::stats::Stats;

/// Schema identifier for multi-chart dashboard benchmark records.
pub const DASHBOARDS_SCHEMA: &str = "brightfield-bench/dashboards/1";

/// Subdirectory under `--out-dir` where dashboard records are written.
const DASHBOARDS_SUBDIR: &str = "dashboards";

/// Default number of distinct crossfilter steps per workload.
pub const DEFAULT_CROSSFILTER_STEPS: usize = 20;

/// Compiled-in synthetic 5-tile linked dashboard spec.
pub const SPEC_MULTI_TILE: &str =
    include_str!("../../../benchmarks/specs/multi-tile-dashboard.yaml");

/// Bundled offline starts executed by the `dashboards` suite.
const BUNDLED_STARTS: &[&str] = &["palmer-penguins", "usgs-earthquakes-2025"];

/// Synthetic 5-tile row counts for full and quick runs.
const FULL_SYNTHETIC_ROWS: &[u64] = &[100_000, 1_000_000];
const QUICK_SYNTHETIC_ROWS: &[u64] = &[100_000];

/// Options controlling [`run`].
pub struct DashboardsOpts<'a> {
    pub repo_root: &'a Path,
    pub out_dir: &'a Path,
    pub data_dir: &'a Path,
    pub protocol_dirs: &'a [PathBuf],
    pub quick: bool,
    pub skip_frames: bool,
    pub warmup_frames: usize,
    pub measured_frames: usize,
    pub frame_scale: f32,
    pub machine: MachineProfile,
    pub label: Option<&'a str>,
}

/// Top-level `brightfield-bench/dashboards/1` JSON record.
#[derive(Debug, Clone, Serialize)]
pub struct DashboardsRecord {
    pub schema: &'static str,
    pub suite: &'static str,
    pub machine: MachineProfile,
    pub quick: bool,
    pub methodology: Vec<String>,
    pub workloads: Vec<DashboardWorkload>,
}

/// Complete five-operation benchmark results for one dashboard workload.
#[derive(Debug, Clone, Serialize)]
pub struct DashboardWorkload {
    pub name: String,
    pub tier: String,
    pub rows: u64,
    pub tiles: usize,
    pub open: DashboardOpenResult,
    pub crossfilter: CrossfilterResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile_switch: Option<TileSwitchResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shelf_edit: Option<EditBenchResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis_edit: Option<EditBenchResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_run: Option<ProtocolRunResult>,
}

/// Per-tile internal timing record serialised inside [`DashboardOpenResult`].
#[derive(Debug, Clone, Serialize)]
pub struct TileTimingRecord {
    pub tile_id: String,
    pub query_ms: f64,
    pub compose_ms: f64,
    pub total_ms: f64,
}

impl From<&TileTiming> for TileTimingRecord {
    fn from(t: &TileTiming) -> Self {
        Self {
            tile_id: t.tile_id.clone(),
            query_ms: round3(t.query_ms),
            compose_ms: round3(t.compose_ms),
            total_ms: round3(t.total_ms),
        }
    }
}

/// Bare DuckDB SQL floor measured over a dashboard's exact emitted mark queries.
#[derive(Debug, Clone)]
pub struct DuckDbFloor {
    pub serial_ms: f64,
    pub parallel_ms: f64,
    /// Exact SQL statements executed on raw DuckDB connections, in mark order.
    pub executed_sql: Vec<String>,
}

/// Operation 1: dashboard open latency vs. throughput beside bare DuckDB SQL floor.
#[derive(Debug, Clone, Serialize)]
pub struct DashboardOpenResult {
    pub first_tile_ms: f64,
    pub all_tiles_ms: f64,
    pub duckdb_floor_serial_ms: f64,
    pub duckdb_floor_parallel_ms: f64,
    pub tile_0_internal_ms: f64,
    pub worst_tile_ms: f64,
    pub worst_tile_id: String,
    pub queries: usize,
    pub scans: Option<u32>,
    pub arrow_held_bytes: u64,
    pub frame_ink: FrameInk,
    pub per_tile: Vec<TileTimingRecord>,
}

/// Full-window wgpu frame timings for a dashboard workload.
#[derive(Debug, Clone, Serialize)]
pub struct CrossfilterFrames {
    pub steady: Stats,
    pub interaction: Stats,
}

/// Operation 2: multi-tile crossfilter propagation across sibling tiles.
#[derive(Debug, Clone, Serialize)]
pub struct CrossfilterResult {
    pub steps: usize,
    pub coordinator_apply: Stats,
    pub live_apply: Stats,
    pub cubes_built: usize,
    pub cube_hits: usize,
    pub worst_tile_ms: f64,
    pub worst_tile_id: String,
    pub unfiltered_rows: u64,
    pub filtered_rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<CrossfilterFrames>,
}

/// Operation 3: tile focus and return full-window timings.
#[derive(Debug, Clone, Serialize)]
pub struct TileSwitchResult {
    pub mode: &'static str,
    pub focus_ms: f64,
    pub return_ms: f64,
    pub settle_ms: Stats,
    pub main_thread_stall_ms: f64,
    pub frames: Stats,
}

/// Operation 4: worker-backed shelf preview or synchronous axis-row edit timing.
#[derive(Debug, Clone, Serialize)]
pub struct EditBenchResult {
    pub mode: &'static str,
    pub main_thread_stall_ms: f64,
    pub settle_ms: f64,
    pub frames_elapsed: usize,
    pub frames: Stats,
}

/// Operation 5: Protocol subprocess run (`arc`) and dashboard load timings.
#[derive(Debug, Clone, Serialize)]
pub struct ProtocolRunResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arc_run_ms: Option<f64>,
    pub dashboard_open_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Temporary directory removed automatically when dropped.
struct TempStaging(PathBuf);

impl TempStaging {
    fn new(prefix: &str) -> Result<Self, String> {
        use std::sync::atomic::AtomicUsize;
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-dash-{prefix}-{}-{}-{nanos}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempStaging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Enforce the non-vacuity guard rejecting blank Vello readbacks.
///
/// # Errors
///
/// Returns an error naming the workload and pixel count whenever `picture` is
/// [`Picture::Blank`].
pub fn ensure_picture_inked(name: &str, picture: &Picture) -> Result<(), String> {
    match picture {
        Picture::Drew(_) => Ok(()),
        Picture::Blank(reason) => Err(format!(
            "dashboard `{name}` rendered a blank Vello picture: {reason}"
        )),
    }
}

/// Enforce the non-vacuity guard rejecting crossfilter steps that fail to
/// reduce sibling tile rows or touch zero subscribing marks.
///
/// # Errors
///
/// Returns an error when `unfiltered_rows == 0`, `filtered_rows >= unfiltered_rows`,
/// or `affected_marks == 0`.
pub fn ensure_crossfilter_reduced(
    name: &str,
    unfiltered_rows: u64,
    filtered_rows: u64,
    affected_marks: usize,
) -> Result<(), String> {
    if unfiltered_rows == 0 {
        return Err(format!(
            "dashboard `{name}` crossfilter non-vacuity failed: unfiltered sibling rows == 0"
        ));
    }
    if affected_marks == 0 {
        return Err(format!(
            "dashboard `{name}` crossfilter non-vacuity failed: interaction affected 0 marks"
        ));
    }
    if filtered_rows >= unfiltered_rows {
        return Err(format!(
            "dashboard `{name}` crossfilter non-vacuity failed: sibling rows did not reduce \
             ({filtered_rows} >= {unfiltered_rows})"
        ));
    }
    Ok(())
}

/// Apply any geometry-key relationships declared in `base_dir`'s
/// `model.ossie.yaml` to `session`, matching [`LiveDashboard`] and
/// `brightfield_shell::pipeline::compose_with`.
fn apply_geometry_keys(session: &mut Session, base_dir: Option<&Path>) {
    if let Some(dir) = base_dir {
        session.set_geometry_keys(boundaries::geometry_keys_in(dir));
    }
}

/// Measure bare DuckDB serial and parallel SQL floor for a dashboard spec by
/// executing the exact `brightfield-sql`-emitted query for each mark on raw
/// `duckdb::Connection` instances
/// (`duckdb_floor_executes_exact_emitted_sql_serial_and_parallel`).
///
/// When `base_dir` holds a `model.ossie.yaml` with geometry-key relationships,
/// those keys are registered on the session before emitting mark SQL so keyed
/// choropleth `mark: geo` layers lower to their boundary join
/// (`duckdb_floor_applies_model_geometry_keys_for_choropleth_geo_marks`).
///
/// # Errors
///
/// Returns an error if the spec fails to parse/analyse/load, emits zero mark
/// queries, or if any raw DuckDB query fails.
pub fn measure_duckdb_floor(
    spec_text: &str,
    base_dir: Option<&Path>,
) -> Result<DuckDbFloor, String> {
    let parsed = parse_spec(spec_text, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let spec = parsed.spec;
    let analysis = analyse_spec(&spec).map_err(|e| format!("analyse: {e}"))?;

    let emit_output = emit_sources(&spec, base_dir).map_err(|e| format!("emit sources: {e}"))?;
    let ddl_statements: Vec<String> = emit_output
        .statements
        .iter()
        .map(|s| s.sql.clone())
        .collect();
    let needs_spatial = emit_output
        .statements
        .iter()
        .any(|s| s.source_kind == SourceKindTag::Spatial);

    let engine = Engine::new();
    let load = engine
        .load_spec(spec.clone(), analysis, base_dir)
        .map_err(|e| format!("engine load: {e}"))?;
    let mut session = load.session;
    apply_geometry_keys(&mut session, base_dir);

    let mark_count = collect_marks(&spec).len();
    if mark_count == 0 {
        return Err("dashboard spec emitted 0 marks".to_string());
    }

    let mut mark_sql = Vec::with_capacity(mark_count);
    for mi in 0..mark_count {
        let sql = session
            .emitted_sql_for_mark(mi)
            .map_err(|e| format!("emit mark {mi} SQL: {e}"))?;
        mark_sql.push(sql);
    }

    let groups = collect_plot_groups(&spec);
    let mut tile_queries: Vec<Vec<String>> = groups
        .iter()
        .map(|g| {
            g.mark_indices
                .iter()
                .filter_map(|&mi| mark_sql.get(mi).cloned())
                .collect()
        })
        .filter(|qs: &Vec<String>| !qs.is_empty())
        .collect();
    if tile_queries.is_empty() {
        tile_queries.push(mark_sql.clone());
    }
    drop(session);

    // Serial floor: one raw DuckDB connection running every mark query in order.
    let serial_conn = open_raw_duckdb(&ddl_statements, needs_spatial)?;
    let serial_started = Instant::now();
    for sql in &mark_sql {
        drain_raw_query(&serial_conn, sql)?;
    }
    let serial_ms = serial_started.elapsed().as_secs_f64() * 1000.0;
    drop(serial_conn);

    // Parallel floor: one raw DuckDB connection per tile, DDL prepared before a
    // shared start barrier so wall time measures concurrent tile execution.
    let worker_count = tile_queries.len();
    let barrier = Barrier::new(worker_count + 1);
    let parallel_result: Result<f64, String> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for queries in &tile_queries {
            let ddl = &ddl_statements;
            let bar = &barrier;
            handles.push(scope.spawn(move || -> Result<(), String> {
                let conn_res = open_raw_duckdb(ddl, needs_spatial);
                bar.wait();
                let conn = conn_res?;
                for sql in queries {
                    drain_raw_query(&conn, sql)?;
                }
                Ok(())
            }));
        }
        barrier.wait();
        let parallel_started = Instant::now();
        let mut first_err: Option<String> = None;
        for handle in handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(_) => {
                    if first_err.is_none() {
                        first_err = Some("parallel DuckDB floor thread panicked".to_string());
                    }
                }
            }
        }
        let elapsed_ms = parallel_started.elapsed().as_secs_f64() * 1000.0;
        if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(elapsed_ms)
        }
    });

    Ok(DuckDbFloor {
        serial_ms,
        parallel_ms: parallel_result?,
        executed_sql: mark_sql,
    })
}

fn open_raw_duckdb(ddl: &[String], needs_spatial: bool) -> Result<duckdb::Connection, String> {
    let conn = duckdb::Connection::open_in_memory().map_err(|e| format!("raw duckdb open: {e}"))?;
    if needs_spatial {
        let _ = conn.execute_batch("LOAD spatial;");
    }
    for stmt in ddl {
        conn.execute_batch(stmt)
            .map_err(|e| format!("raw duckdb DDL `{stmt}`: {e}"))?;
    }
    Ok(conn)
}

fn drain_raw_query(conn: &duckdb::Connection, sql: &str) -> Result<usize, String> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("raw duckdb prepare: {e}\nSQL: {sql}"))?;
    let arrow = stmt
        .query_arrow([])
        .map_err(|e| format!("raw duckdb query: {e}\nSQL: {sql}"))?;
    let mut rows = 0usize;
    for batch in arrow {
        rows += batch.num_rows();
    }
    Ok(rows)
}

/// Run the full `dashboards` suite and write `brightfield-bench/dashboards/1`
/// JSON and Markdown summaries under `<out_dir>/dashboards/`.
///
/// # Errors
///
/// Returns an error if any bundled start, `--protocol-dir`, or synthetic
/// workload fails to run, produces a blank picture, or fails crossfilter
/// non-vacuity verification.
pub fn run(opts: &DashboardsOpts<'_>) -> Result<(DashboardsRecord, Vec<PathBuf>), String> {
    let gen_conn = duckdb::Connection::open_in_memory().map_err(|e| format!("duckdb: {e}"))?;
    let mut workloads = Vec::new();

    // Tier 1: Bundled offline starts.
    for start_name in BUNDLED_STARTS {
        let start_dir = opts.repo_root.join("examples/starts").join(start_name);
        if !start_dir.is_dir() {
            return Err(format!(
                "bundled start directory missing at {}",
                start_dir.display()
            ));
        }
        eprintln!("dashboards [bundled_start] {start_name} ...");
        workloads.push(run_protocol_workload(
            start_name,
            "bundled_start",
            &start_dir,
            opts,
        )?);
    }

    // Tier 2: Opt-in staged multi-chart gallery / Protocol dashboards.
    for raw_dir in opts.protocol_dirs {
        let dir = if raw_dir.is_file() {
            raw_dir
                .parent()
                .ok_or_else(|| format!("protocol path has no parent: {}", raw_dir.display()))?
                .to_path_buf()
        } else {
            raw_dir.clone()
        };
        if !dir.is_dir() {
            return Err(format!(
                "--protocol-dir does not exist or is not a directory: {}",
                dir.display()
            ));
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "protocol".to_string());
        eprintln!("dashboards [protocol_dir] {name} ...");
        workloads.push(run_protocol_workload(&name, "protocol_dir", &dir, opts)?);
    }

    // Tier 3: Compiled-in synthetic 5-tile linked dashboards.
    let synthetic_rows = if opts.quick {
        QUICK_SYNTHETIC_ROWS
    } else {
        FULL_SYNTHETIC_ROWS
    };
    for &rows in synthetic_rows {
        let name = format!("synthetic-5-tile-{rows}");
        eprintln!("dashboards [synthetic] {name} ...");
        let parquet = data::ensure_dataset(&gen_conn, opts.data_dir, rows)?;
        let spec_text = SPEC_MULTI_TILE.replace(
            "__DATA_PARQUET__",
            parquet.to_str().ok_or("dataset path is not UTF-8")?,
        );
        let staging = TempStaging::new(&format!("synth-{rows}"))?;
        let spec_path = staging.path().join(format!("multi-tile-{rows}.yaml"));
        std::fs::write(&spec_path, &spec_text)
            .map_err(|e| format!("write {}: {e}", spec_path.display()))?;
        let workload = measure_spec_workload(SpecWorkloadInput {
            name: &name,
            tier: "synthetic",
            rows,
            spec_text: &spec_text,
            spec_path: &spec_path,
            base_dir: None,
            protocol_manifest: None,
            protocol_run: None,
            opts,
        })?;
        workloads.push(workload);
    }

    let record = DashboardsRecord {
        schema: DASHBOARDS_SCHEMA,
        suite: "dashboards",
        machine: opts.machine.clone(),
        quick: opts.quick,
        methodology: methodology(),
        workloads,
    };

    let paths = write_outputs(&record, opts.out_dir, opts.label)?;
    Ok((record, paths))
}

fn methodology() -> Vec<String> {
    vec![
        "Dashboard open runs LiveDashboard::load_str + LiveDashboard::present end to end. Because LiveDashboard::present currently executes and composes every tile synchronously before returning one scene, first_tile_ms is reported honestly equal to all_tiles_ms alongside internal per-tile timings (tile_0_internal_ms, worst_tile_ms, worst_tile_id).".to_string(),
        "Bare DuckDB SQL floor executes the exact brightfield-sql-emitted SQL for every mark on raw duckdb::Connection instances (both serially on one connection and in parallel across one connection per tile synchronised on a start barrier), draining all Arrow batches.".to_string(),
        "Every dashboard workload renders through VelloRenderer::frame_ink before timing and fails loudly if the target reads back blank. Every crossfilter run asserts that sibling tile row count strictly decreases under the active selection and at least one mark re-queries.".to_string(),
        "Shelf preview and axis-row edit timing both enable MeridianApp's background worker and run through bench_frames_until_settled_prepared so main_thread_stall_ms (longest frame) is separated from settle_ms (wall time until the edit lands).".to_string(),
        "Protocol-backed workloads copy the Protocol into an isolated temporary directory and invoke the embedded arc runner subprocess (BRIGHTFIELD_RUN_AS_ARC=1) when neither arcform.yaml nor models/*.sql references http_fetch or http(s):// URLs, reporting arc_run_ms separately from dashboard_open_ms. dashboard_open_ms measures the app's full Boot::open path across both panels/ and dashboards/ Protocols (including protocol load, table snapshots, and initial dashboard composition). Staged Protocols carrying network references reuse their pre-built local database with zero network access.".to_string(),
    ]
}

fn run_protocol_workload(
    name: &str,
    tier: &str,
    source_dir: &Path,
    opts: &DashboardsOpts<'_>,
) -> Result<DashboardWorkload, String> {
    let manifest_src = source_dir.join("arcform.yaml");
    if !manifest_src.is_file() {
        return Err(format!(
            "protocol directory {} has no arcform.yaml",
            source_dir.display()
        ));
    }
    let uses_network_fetch = protocol_needs_network(source_dir)?;
    let has_prebuilt_db = dir_has_duckdb(&source_dir.join("build"));

    let staging = TempStaging::new(name)?;
    let staged_dir = staging.path().join(name);

    let (arc_run_ms, note) = if uses_network_fetch && has_prebuilt_db {
        copy_dir_filtered(source_dir, &staged_dir, true)?;
        (
            None,
            Some("pre-built offline staging; arc run skipped to keep zero network access".into()),
        )
    } else if uses_network_fetch {
        return Err(format!(
            "protocol `{name}` references network sources (http_fetch or http(s)://) and has no \
             pre-built database under {}; stage a pre-run offline copy before running --suite \
             dashboards",
            source_dir.join("build").display()
        ));
    } else {
        // Offline-runnable Protocol: exclude build/ so arc run executes cleanly.
        copy_dir_filtered(source_dir, &staged_dir, false)?;
        let elapsed = run_arc_subprocess(&staged_dir, opts.repo_root)?;
        (Some(round3(elapsed)), None)
    };

    let opened = open_protocol_dashboard(name, &staged_dir)?;

    let spec_path = staged_dir.join("_bench_primary_panel.yaml");
    std::fs::write(&spec_path, &opened.spec_text)
        .map_err(|e| format!("write {}: {e}", spec_path.display()))?;

    let rows = count_primary_table_rows(&opened.spec_text, Some(&staged_dir))?;
    let staged_manifest = staged_dir.join("arcform.yaml");

    measure_spec_workload(SpecWorkloadInput {
        name,
        tier,
        rows,
        spec_text: &opened.spec_text,
        spec_path: &spec_path,
        base_dir: Some(&staged_dir),
        protocol_manifest: opened.uses_panel_tiles.then_some(staged_manifest.as_path()),
        protocol_run: Some(ProtocolRunResult {
            arc_run_ms,
            dashboard_open_ms: round3(opened.dashboard_open_ms),
            note,
        }),
        opts,
    })
}

/// Result of opening a staged Protocol through the app's [`Boot::open`] path.
struct OpenedProtocolDashboard {
    /// Holds [`Boot`] alive so temporary Parquet snapshots
    /// (`ProtocolPanels::tables` or `Boot::run_table_copy`) remain on disk
    /// while the workload's timings execute.
    _boot: Boot,
    /// Bound, chart-resolved YAML spec ready for `LiveDashboard::load_str`,
    /// `measure_duckdb_floor`, `measure_crossfilter`, and full-window hooks.
    spec_text: String,
    /// Wall-clock open duration measured across [`Boot::open`].
    dashboard_open_ms: f64,
    /// Whether the Protocol opened through the `panels/` tile gallery
    /// (`protocol_panels` tile switching) rather than directly onto a
    /// `dashboards/` page (`plot_focus` switching).
    uses_panel_tiles: bool,
}

/// Open a staged Protocol's dashboard through [`Boot::open_for_bench`],
/// matching the app's own [`Boot::open`] dispatch across `panels/`
/// (`protocol_panels::load`), one-step/generated saved dashboards
/// (`load_saved_chart`), and agent-authored `dashboards/`
/// (`open_agent_chart_or_graph_with`, preferring the richest brushable
/// multi-plot dashboard when more than one exists)
/// (`open_protocol_dashboard_loads_dashboards_folder_and_resolves_named_charts`,
/// `open_protocol_dashboard_prefers_brushed_multi_plot_dashboard_over_single_plot`,
/// `open_protocol_dashboard_loads_one_step_saved_dashboard`,
/// `open_protocol_dashboard_preserves_panels_folder_route`,
/// `open_protocol_dashboard_refuses_protocol_without_panels_or_dashboards`,
/// `open_protocol_dashboard_reports_unopenable_dashboards_distinctly`).
fn open_protocol_dashboard(
    name: &str,
    staged_dir: &Path,
) -> Result<OpenedProtocolDashboard, String> {
    let manifest_path = staged_dir.join("arcform.yaml");
    let manifest_str = manifest_path
        .to_str()
        .ok_or_else(|| format!("manifest path is not UTF-8: {}", manifest_path.display()))?;

    let open_started = Instant::now();
    let opened =
        Boot::open_for_bench(manifest_str).map_err(|e| format!("Boot::open({name}): {e}"))?;
    let dashboard_open_ms = open_started.elapsed().as_secs_f64() * 1000.0;
    let boot = opened.boot;

    if let Some((_, problem)) = &boot.panels_problem {
        return Err(format!(
            "protocol_panels::load({name}): {}",
            problem.message()
        ));
    }

    if let Some(panels) = &boot.panels {
        let primary_idx = choose_primary_panel_index(panels);
        let tile = panels
            .tiles
            .get(primary_idx)
            .ok_or_else(|| format!("protocol `{name}` has no panel files under panels/"))?;
        if let Err(problems) = &tile.outcome {
            let detail = problems
                .iter()
                .map(protocol_panels::PanelProblem::message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "protocol `{name}` panel `{}` failed to draw: {detail}",
                tile.file.display()
            ));
        }
        let spec_text = protocol_panels::with_protocol_tables(&tile.source, panels.tables_dir())
            .map_err(|e| format!("with_protocol_tables({name}): {e}"))?;
        return Ok(OpenedProtocolDashboard {
            _boot: boot,
            spec_text,
            dashboard_open_ms,
            uses_panel_tiles: true,
        });
    }

    if let (Some(chart_path), Some(_live)) = (boot.spec_path.as_deref(), boot.live.as_ref()) {
        if let Some(drawn_over) = &boot.drawn_over {
            let raw = std::fs::read_to_string(chart_path)
                .map_err(|e| format!("read {}: {e}", chart_path.display()))?;
            let resolved = drawn_over
                .bind(&raw)
                .map_err(|e| format!("dashboard_file::DrawnOver::bind({name}): {e}"))?;
            if !resolved.missing.is_empty() {
                return Err(format!(
                    "protocol `{name}` dashboard `{}` references missing chart(s): {}",
                    chart_path.display(),
                    resolved.missing.join(", ")
                ));
            }
            return Ok(OpenedProtocolDashboard {
                _boot: boot,
                spec_text: resolved.text,
                dashboard_open_ms,
                uses_panel_tiles: false,
            });
        }
        if let Some(saved_spec_text) = opened.saved_spec_text {
            return Ok(OpenedProtocolDashboard {
                _boot: boot,
                spec_text: saved_spec_text,
                dashboard_open_ms,
                uses_panel_tiles: false,
            });
        }
    }

    if brightfield_shell::protocol::offline_optin() {
        return Err(format!(
            "protocol `{name}` opened onto the graph because BRIGHTFIELD_PROTOCOL_OFFLINE is set; \
             unset it to load dashboards/ through the app open path"
        ));
    }

    let existing_files = list_yaml_files(staged_dir, "dashboards")
        .into_iter()
        .chain(list_yaml_files(staged_dir, "charts"))
        .collect::<Vec<_>>();
    if !existing_files.is_empty() {
        return Err(format!(
            "protocol `{name}` has dashboard/chart file(s) ({}) that could not open through \
             Boot::open; ensure the Protocol has run and every table they read exists in its \
             run database",
            existing_files.join(", ")
        ));
    }

    Err(format!(
        "protocol `{name}` has no dashboard files under panels/ or dashboards/"
    ))
}

fn list_yaml_files(dir: &Path, folder: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "yaml"))
        .filter_map(|p| {
            p.file_name()
                .map(|n| format!("{folder}/{}", n.to_string_lossy()))
        })
        .collect();
    names.sort();
    names
}

fn choose_primary_panel_index(panels: &protocol_panels::ProtocolPanels) -> usize {
    panels
        .tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.outcome.is_ok())
        .max_by_key(|(_, t)| match &t.outcome {
            Ok(composed) => composed.plots.len(),
            Err(_) => 0,
        })
        .map_or(0, |(idx, _)| idx)
}

fn dir_has_duckdb(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let p = entry.path();
        p.is_file() && p.extension().is_some_and(|e| e == "duckdb")
    })
}

/// Inspect `arcform.yaml` and `models/*.sql` for network fetch operators or
/// `http://`/`https://` source references so offline dashboard runs never issue
/// network requests.
fn protocol_needs_network(source_dir: &Path) -> Result<bool, String> {
    let manifest_path = source_dir.join("arcform.yaml");
    let manifest = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
    if text_mentions_network(&manifest) {
        return Ok(true);
    }
    let models_dir = source_dir.join("models");
    if models_dir.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&models_dir)
            .map_err(|e| format!("read {}: {e}", models_dir.display()))?
            .map(|e| e.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read {}: {e}", models_dir.display()))?;
        entries.sort();
        for path in entries {
            if path.extension().is_some_and(|ext| ext == "sql") {
                let sql = std::fs::read_to_string(&path)
                    .map_err(|e| format!("read {}: {e}", path.display()))?;
                if text_mentions_network(&sql) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn text_mentions_network(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("http_fetch") || lower.contains("https://") || lower.contains("http://")
}

fn copy_dir_filtered(src: &Path, dst: &Path, include_build: bool) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(src)
        .map_err(|e| format!("read {}: {e}", src.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read {}: {e}", src.display()))?;
    entries.sort();

    for path in entries {
        let Some(file_name) = path.file_name() else {
            continue;
        };
        let name = file_name.to_string_lossy();
        if name == ".git" || (!include_build && name == "build") {
            continue;
        }
        let target = dst.join(file_name);
        if path.is_dir() {
            copy_dir_filtered(&path, &target, include_build)?;
        } else if path.is_file() {
            std::fs::copy(&path, &target)
                .map_err(|e| format!("copy {} to {}: {e}", path.display(), target.display()))?;
        }
    }
    Ok(())
}

/// Build the embedded `arc run --no-download-assets` subprocess command for
/// `protocol_dir` through `brightfield_shell::run::bench_arc_run_command`,
/// falling back to `target/duckdb-cli/duckdb` when no engine override is set
/// (`arc_subprocess_command_passes_no_download_assets_and_runner_env`).
fn build_arc_subprocess_command(
    exe: &Path,
    protocol_dir: &Path,
    repo_root: &Path,
) -> std::process::Command {
    let mut cmd = bench_arc_run_command(exe, protocol_dir);
    let has_engine_override = std::env::var_os(ENGINE_ENV).is_some()
        || cmd.get_envs().any(|(k, v)| k == ENGINE_ENV && v.is_some());
    if !has_engine_override {
        let pinned_duckdb = repo_root.join("target/duckdb-cli/duckdb");
        if pinned_duckdb.is_file() {
            cmd.env(ENGINE_ENV, pinned_duckdb);
        }
    }
    cmd
}

/// Run the embedded `arc` runner subprocess on `protocol_dir` using the shell's
/// `arc_command` configuration (including `--no-download-assets` so missing
/// asset packs fail loudly instead of fetching over the network).
fn run_arc_subprocess(protocol_dir: &Path, repo_root: &Path) -> Result<f64, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut cmd = build_arc_subprocess_command(&exe, protocol_dir, repo_root);

    let started = Instant::now();
    let output = cmd.output().map_err(|e| {
        format!(
            "spawn embedded arc runner for {}: {e}",
            protocol_dir.display()
        )
    })?;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "arc run failed in {} with {}: {}{}",
            protocol_dir.display(),
            output.status,
            stderr.trim(),
            if stdout.trim().is_empty() {
                String::new()
            } else {
                format!("\nstdout: {}", stdout.trim())
            }
        ));
    }
    Ok(elapsed_ms)
}

fn count_primary_table_rows(spec_text: &str, base_dir: Option<&Path>) -> Result<u64, String> {
    let parsed = parse_spec(spec_text, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let analysis = analyse_spec(&parsed.spec).map_err(|e| format!("analyse: {e}"))?;
    let engine = Engine::new();
    let load = engine
        .load_spec(parsed.spec.clone(), analysis, base_dir)
        .map_err(|e| format!("load for row count: {e}"))?;
    let mut session = load.session;
    apply_geometry_keys(&mut session, base_dir);
    let mark_count = collect_marks(&parsed.spec).len();
    let mut max_rows = 0u64;
    for mi in 0..mark_count {
        if let Ok(n) = session.step_rows_count(mi, RowsAudience::Plot) {
            max_rows = max_rows.max(n);
        }
    }
    Ok(max_rows)
}

struct SpecWorkloadInput<'a> {
    name: &'a str,
    tier: &'a str,
    rows: u64,
    spec_text: &'a str,
    spec_path: &'a Path,
    base_dir: Option<&'a Path>,
    protocol_manifest: Option<&'a Path>,
    protocol_run: Option<ProtocolRunResult>,
    opts: &'a DashboardsOpts<'a>,
}

fn measure_spec_workload(input: SpecWorkloadInput<'_>) -> Result<DashboardWorkload, String> {
    let SpecWorkloadInput {
        name,
        tier,
        rows,
        spec_text,
        spec_path,
        base_dir,
        protocol_manifest,
        protocol_run,
        opts,
    } = input;

    // Non-vacuity ink probe before timing anything.
    let probe = frame_ink::probe(spec_path, opts.frame_scale)?;
    ensure_picture_inked(name, &probe.picture)?;

    // Operation 1: Dashboard open + bare DuckDB SQL floor + per-tile timings.
    let floor = measure_duckdb_floor(spec_text, base_dir)?;

    let open_started = Instant::now();
    let mut live = LiveDashboard::load_str(spec_text, base_dir)?;
    let composed = live.present()?;
    let all_tiles_ms = open_started.elapsed().as_secs_f64() * 1000.0;
    // Honest reporting while LiveDashboard::present renders synchronously.
    let first_tile_ms = all_tiles_ms;
    let tiles = composed.plots.len();
    let timings = composed.timings.clone();
    drop(composed);
    drop(live);

    // Count scans and exact Arrow bytes held on a separate pass so EXPLAIN
    // statements do not perturb the open wall-clock timing above.
    let mut scan_live = LiveDashboard::load_str(spec_text, base_dir)?;
    let (_scan_composed, tally) = scan_live.present_counting_scans()?;
    let scans = tally.scans();
    let arrow_held_bytes = measure_arrow_bytes(spec_text, base_dir)?;
    drop(scan_live);

    let open = DashboardOpenResult {
        first_tile_ms: round3(first_tile_ms),
        all_tiles_ms: round3(all_tiles_ms),
        duckdb_floor_serial_ms: round3(floor.serial_ms),
        duckdb_floor_parallel_ms: round3(floor.parallel_ms),
        tile_0_internal_ms: round3(timings.tile_0_internal_ms),
        worst_tile_ms: round3(timings.worst_tile_ms),
        worst_tile_id: timings.worst_tile_id.clone(),
        queries: floor.executed_sql.len(),
        scans,
        arrow_held_bytes,
        frame_ink: probe.ink,
        per_tile: timings
            .per_tile
            .iter()
            .map(TileTimingRecord::from)
            .collect(),
    };

    // Operation 2: 20-step multi-tile crossfilter + worst tile + wgpu frames.
    let crossfilter = measure_crossfilter(
        name,
        spec_text,
        spec_path,
        base_dir,
        DEFAULT_CROSSFILTER_STEPS,
        opts,
    )?;

    // Operations 3 & 4: Full-window GPU operations (tile focus/return + shelf/axis edits).
    let (tile_switch, shelf_edit, axis_edit) = if opts.skip_frames {
        (None, None, None)
    } else {
        let ts = measure_tile_switch(spec_path, protocol_manifest, opts.frame_scale)?;
        let se = measure_worker_shelf_edit(spec_path, opts.frame_scale)?;
        let ae = measure_axis_edit(spec_path, opts.frame_scale)?;
        (Some(ts), Some(se), Some(ae))
    };

    Ok(DashboardWorkload {
        name: name.to_string(),
        tier: tier.to_string(),
        rows,
        tiles,
        open,
        crossfilter,
        tile_switch,
        shelf_edit,
        axis_edit,
        protocol_run,
    })
}

fn measure_arrow_bytes(spec_text: &str, base_dir: Option<&Path>) -> Result<u64, String> {
    let parsed = parse_spec(spec_text, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let analysis = analyse_spec(&parsed.spec).map_err(|e| format!("analyse: {e}"))?;
    let engine = Engine::new();
    let mut session = engine
        .load_spec(parsed.spec, analysis, base_dir)
        .map_err(|e| format!("engine load: {e}"))?
        .session;
    apply_geometry_keys(&mut session, base_dir);
    let results = session.execute_all();
    let mut bytes = 0u64;
    for (mi, res) in results.into_iter().enumerate() {
        let batches = res.map_err(|e| format!("arrow_bytes mark {mi} execute: {e}"))?;
        for batch in batches {
            bytes = bytes.saturating_add(batch.get_array_memory_size() as u64);
        }
    }
    Ok(bytes)
}

/// Discovered interactive binding and step generator for crossfilter benchmarking.
struct CrossfilterDriver {
    sibling_mark_index: usize,
    steps: Vec<Interaction>,
}

fn build_crossfilter_driver(
    name: &str,
    spec_text: &str,
    base_dir: Option<&Path>,
    step_count: usize,
) -> Result<CrossfilterDriver, String> {
    let parsed = parse_spec(spec_text, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let spec = &parsed.spec;
    let _analysis = analyse_spec(spec).map_err(|e| format!("analyse: {e}"))?;
    let bindings = build_brushable_bindings(spec);
    if bindings.is_empty() {
        return Err(format!("dashboard `{name}` has no brushable bindings"));
    }

    // Prefer an interval binding (brush) over a point toggle so 20 distinct
    // steps always sweep real sub-ranges of the data.
    let binding = bindings
        .iter()
        .find(|b| {
            matches!(
                b.kind,
                BrushKind::IntervalX | BrushKind::IntervalY | BrushKind::IntervalXY
            ) && binding_column(b).is_some()
        })
        .or_else(|| bindings.iter().find(|b| binding_column(b).is_some()))
        .ok_or_else(|| format!("dashboard `{name}` has no binding with a concrete column"))?;

    let column = binding_column(binding)
        .ok_or_else(|| format!("dashboard `{name}` binding has no column"))?;

    // Find a sibling subscribing mark (belonging to a different plot than the
    // contributor so crossfilter self-exclusion does not skip it).
    let marks = collect_marks(spec);
    let groups = collect_plot_groups(spec);
    let sibling_mark_index = groups
        .iter()
        .find_map(|g| {
            if g.plot_path == binding.parent_plot.0 {
                return None;
            }
            g.mark_indices.iter().copied().find(|&mi| {
                marks
                    .get(mi)
                    .and_then(|m| m.data.as_ref())
                    .is_some_and(|d| {
                        matches!(
                            d,
                            MarkData::From {
                                filter_by: Some(fb),
                                ..
                            } if fb.0 == binding.selection
                        )
                    })
            })
        })
        .ok_or_else(|| {
            format!(
                "dashboard `{name}` has no sibling mark filtered by ${}",
                binding.selection
            )
        })?;

    // Discover the column's actual data domain or distinct values from DuckDB.
    let table_name = match marks.get(sibling_mark_index).and_then(|m| m.data.as_ref()) {
        Some(MarkData::From { source, .. }) => source.as_str(),
        _ => {
            return Err(format!(
                "dashboard `{name}` sibling mark has no data.from table"
            ))
        }
    };

    let emit_output = emit_sources(spec, base_dir).map_err(|e| format!("emit sources: {e}"))?;
    let ddl: Vec<String> = emit_output
        .statements
        .iter()
        .map(|s| s.sql.clone())
        .collect();
    let needs_spatial = emit_output
        .statements
        .iter()
        .any(|s| s.source_kind == SourceKindTag::Spatial);
    let conn = open_raw_duckdb(&ddl, needs_spatial)?;

    let quoted_col = format!("\"{}\"", column.replace('"', "\"\""));
    let quoted_table = format!("\"{}\"", table_name.replace('"', "\"\""));

    let steps = match binding.kind {
        BrushKind::IntervalX | BrushKind::IntervalY | BrushKind::IntervalXY => {
            let (min_val, max_val): (f64, f64) = conn
                .query_row(
                    &format!(
                        "SELECT MIN({quoted_col})::DOUBLE, MAX({quoted_col})::DOUBLE \
                         FROM {quoted_table} WHERE {quoted_col} IS NOT NULL"
                    ),
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| format!("domain query for `{name}`.{column}: {e}"))?;
            if !(min_val.is_finite() && max_val.is_finite() && max_val > min_val) {
                return Err(format!(
                    "dashboard `{name}` column `{column}` has degenerate domain [{min_val}, {max_val}]"
                ));
            }
            (0..step_count)
                .map(|i| {
                    let (lo, hi) = Drag::Brush.interval_in((min_val, max_val), i);
                    Interaction::Select {
                        name: binding.selection.clone(),
                        contributor: binding.contributor.clone(),
                        predicate: SqlPredicate::Interval {
                            column: column.clone(),
                            lo: ScalarValue::Float(lo),
                            hi: ScalarValue::Float(hi),
                            meta: None,
                        },
                    }
                })
                .collect()
        }
        _ => {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT DISTINCT CAST({quoted_col} AS VARCHAR) FROM {quoted_table} \
                     WHERE {quoted_col} IS NOT NULL ORDER BY 1 LIMIT 64"
                ))
                .map_err(|e| format!("distinct values query for `{name}`.{column}: {e}"))?;
            let values: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("distinct values map for `{name}`.{column}: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("distinct values collect for `{name}`.{column}: {e}"))?;
            let subsets = build_distinct_toggle_subsets(name, &column, &values, step_count)?;
            subsets
                .into_iter()
                .map(|subset| Interaction::Select {
                    name: binding.selection.clone(),
                    contributor: binding.contributor.clone(),
                    predicate: SqlPredicate::Point {
                        column: column.clone(),
                        values: subset.into_iter().map(ScalarValue::Text).collect(),
                        meta: None,
                    },
                })
                .collect()
        }
    };

    Ok(CrossfilterDriver {
        sibling_mark_index,
        steps,
    })
}

/// Build `step_count` strictly distinct, non-empty proper subsets of `values`
/// so toggle-only crossfilter benchmarks avoid repeating a predicate and timing
/// the engine's SQL cache instead of DuckDB
/// (`toggle_subsets_stay_distinct_and_refuse_too_few_categories`).
///
/// Fails loudly when `values` cannot yield `step_count` distinct non-empty
/// proper subsets (singletons first, then pairs, then bitmask subsets).
fn build_distinct_toggle_subsets(
    name: &str,
    column: &str,
    values: &[String],
    step_count: usize,
) -> Result<Vec<Vec<String>>, String> {
    if values.len() < 2 {
        return Err(format!(
            "dashboard `{name}` toggle column `{column}` has {} distinct value(s); \
             need at least 2 to filter sibling rows",
            values.len()
        ));
    }
    let n = values.len();
    let max_proper_subsets: usize = if n >= 20 {
        usize::MAX
    } else {
        (1usize << n) - 2
    };
    if step_count > max_proper_subsets {
        return Err(format!(
            "dashboard `{name}` toggle column `{column}` has only {n} distinct values \
             ({max_proper_subsets} distinct non-empty proper subsets), which cannot serve \
             {step_count} distinct crossfilter steps without repeating SQL and timing the cache"
        ));
    }

    if step_count == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(step_count);
    // Singletons first (canonical single-bar clicks).
    for v in values {
        out.push(vec![v.clone()]);
        if out.len() == step_count {
            return Ok(out);
        }
    }
    // Pairs next, then higher-cardinality proper subsets (strictly < n).
    let usable_bits = n.min(20);
    let full_mask = (1usize << usable_bits) - 1;
    for k in 2..usable_bits {
        for mask in 1..full_mask {
            if mask.count_ones() as usize != k {
                continue;
            }
            let subset: Vec<String> = (0..usable_bits)
                .filter(|&bit| (mask & (1usize << bit)) != 0)
                .map(|bit| values[bit].clone())
                .collect();
            out.push(subset);
            if out.len() == step_count {
                return Ok(out);
            }
        }
    }

    Err(format!(
        "dashboard `{name}` toggle column `{column}` produced only {} of {step_count} distinct \
         subsets",
        out.len()
    ))
}

fn binding_column(b: &brightfield_spec::analysis::BrushableBinding) -> Option<String> {
    let field = match b.kind {
        BrushKind::IntervalY | BrushKind::PointY => b.channels.y.as_ref().or(b.channels.x.as_ref()),
        _ => b.channels.x.as_ref().or(b.channels.y.as_ref()),
    };
    field?.column().map(str::to_string)
}

fn measure_crossfilter(
    name: &str,
    spec_text: &str,
    spec_path: &Path,
    base_dir: Option<&Path>,
    steps: usize,
    opts: &DashboardsOpts<'_>,
) -> Result<CrossfilterResult, String> {
    let driver = build_crossfilter_driver(name, spec_text, base_dir, steps)?;

    // 1. Coordinator seam (predicate push-down + DuckDB re-query + cube stats).
    let parsed = parse_spec(spec_text, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let analysis = analyse_spec(&parsed.spec).map_err(|e| format!("analyse: {e}"))?;
    let mut coord =
        Coordinator::load(parsed.spec, analysis, base_dir).map_err(|e| format!("coord: {e}"))?;
    apply_geometry_keys(coord.session_mut(), base_dir);
    coord.session_mut().set_preagg_enabled(true);
    for (mi, res) in coord.session_mut().execute_all().into_iter().enumerate() {
        res.map_err(|e| format!("coordinator initial execute({name}) mark {mi} failed: {e}"))?;
    }

    let unfiltered_rows = coord
        .session()
        .step_rows_count(driver.sibling_mark_index, RowsAudience::Plot)
        .map_err(|e| format!("unfiltered step_rows_count({name}): {e}"))?;

    let mut coord_ms = Vec::with_capacity(driver.steps.len());
    let mut min_affected = usize::MAX;
    for interaction in &driver.steps {
        let t0 = Instant::now();
        let outcome = coord.apply(interaction.clone());
        coord_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        for (mark_index, res) in &outcome.affected {
            if let Err(e) = res {
                return Err(format!(
                    "coordinator.apply({name}) mark {mark_index} failed: {e}"
                ));
            }
        }
        min_affected = min_affected.min(outcome.affected.len());
    }
    let filtered_rows = coord
        .session()
        .step_rows_count(driver.sibling_mark_index, RowsAudience::Plot)
        .map_err(|e| format!("filtered step_rows_count({name}): {e}"))?;
    let preagg_stats = coord.session().preagg_stats().clone();
    drop(coord);

    ensure_crossfilter_reduced(
        name,
        unfiltered_rows,
        filtered_rows,
        if min_affected == usize::MAX {
            0
        } else {
            min_affected
        },
    )?;

    // 2. LiveDashboard::apply seam (re-query + Vello re-compose + per-tile worst).
    let mut live = LiveDashboard::load_str(spec_text, base_dir)?;
    let _ = live.present()?;
    let mut live_ms = Vec::with_capacity(driver.steps.len());
    let mut worst_tile_ms = 0.0_f64;
    let mut worst_tile_id = String::new();
    for interaction in &driver.steps {
        let t0 = Instant::now();
        let composed = live.apply(interaction.clone())?;
        live_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        if composed.timings.worst_tile_ms > worst_tile_ms {
            worst_tile_ms = composed.timings.worst_tile_ms;
            worst_tile_id = composed.timings.worst_tile_id.clone();
        }
    }
    drop(live);

    // 3. Full-window wgpu steady and interaction frames.
    let frames = if opts.skip_frames {
        None
    } else {
        let steady = crate::frames::frames_steady(
            spec_path,
            opts.frame_scale,
            opts.warmup_frames,
            opts.measured_frames,
        )?;
        let total_frames = opts.warmup_frames + opts.measured_frames;
        let frame_steps = build_crossfilter_driver(name, spec_text, base_dir, total_frames)?.steps;
        let boot = Boot::open(
            spec_path.to_str().ok_or("spec path is not UTF-8")?,
            Flow::default(),
            None,
        )?;
        let mut applied = 0usize;
        let frame_times = bench_frames(
            boot,
            Mode::Light,
            opts.frame_scale,
            total_frames,
            |app, i| {
                if let Some(step) = frame_steps.get(i) {
                    if app.chart_doc_mut().apply_interaction(step.clone()) {
                        applied += 1;
                    }
                }
            },
        )?;
        if applied != total_frames {
            return Err(format!(
                "dashboard `{name}` interaction frames: only {applied}/{total_frames} applies landed"
            ));
        }
        let interaction = Stats::from_durations(&frame_times[opts.warmup_frames..])
            .ok_or_else(|| format!("dashboard `{name}` measured 0 interaction frames"))?;
        Some(CrossfilterFrames {
            steady,
            interaction,
        })
    };

    let coordinator_apply = Stats::from_ms(coord_ms)
        .ok_or_else(|| format!("dashboard `{name}` measured 0 coordinator_apply steps"))?;
    let live_apply = Stats::from_ms(live_ms)
        .ok_or_else(|| format!("dashboard `{name}` measured 0 live_apply steps"))?;

    Ok(CrossfilterResult {
        steps: driver.steps.len(),
        coordinator_apply,
        live_apply,
        cubes_built: preagg_stats.cubes_built,
        cube_hits: preagg_stats.cube_hits,
        worst_tile_ms: round3(worst_tile_ms),
        worst_tile_id,
        unfiltered_rows,
        filtered_rows,
        frames,
    })
}

fn measure_tile_switch(
    spec_path: &Path,
    protocol_manifest: Option<&Path>,
    scale: f32,
) -> Result<TileSwitchResult, String> {
    if let Some(manifest) = protocol_manifest {
        let manifest_str = manifest.to_str().ok_or("manifest path is not UTF-8")?;

        // Focus: All panels -> panel 0 live beside its grid, on a worker thread
        // as the live window runs.
        let boot_focus = Boot::open(manifest_str, Flow::default(), None)?;
        let focused = Arc::new(AtomicBool::new(false));
        let focused_trigger = Arc::clone(&focused);
        let focus_stats = bench_frames_until_settled_prepared(
            boot_focus,
            Mode::Light,
            scale,
            200,
            |app| {
                app.set_opening_protocols_on_a_worker(true);
            },
            move |app| {
                let ok = app.open_panel_with_grid(0);
                focused_trigger.store(ok, Ordering::SeqCst);
            },
            |app| {
                !app.panel_tile_opening() && app.panel_tiles().and_then(|t| t.selected()) == Some(0)
            },
        )?;
        if !focused.load(Ordering::SeqCst) {
            return Err(format!(
                "tile_switch focus failed on protocol {}",
                manifest.display()
            ));
        }

        // Return: focused panel 0 -> All panels (waits for any PanelTiles reload to finish).
        let boot_return = Boot::open(manifest_str, Flow::default(), None)?;
        let returned = Arc::new(AtomicBool::new(false));
        let returned_trigger = Arc::clone(&returned);
        let return_stats = bench_frames_until_settled_prepared(
            boot_return,
            Mode::Light,
            scale,
            400,
            |app| {
                let _ = app.open_panel_with_grid(0);
                app.set_opening_protocols_on_a_worker(true);
            },
            move |app| {
                let ok = app.back_to_panel_tiles();
                returned_trigger.store(ok, Ordering::SeqCst);
            },
            |app| {
                app.panel_tiles().and_then(|t| t.selected()).is_none()
                    && !app.panel_tiles_reloading()
            },
        )?;
        if !returned.load(Ordering::SeqCst) {
            return Err(format!(
                "tile_switch return failed on protocol {}",
                manifest.display()
            ));
        }

        return Ok(build_tile_switch_result(
            "protocol_panels",
            &focus_stats,
            &return_stats,
        ));
    }

    // Standalone multi-plot dashboard: focus plot 0 -> return to all plots.
    let spec_str = spec_path.to_str().ok_or("spec path is not UTF-8")?;

    let boot_focus = Boot::open(spec_str, Flow::default(), None)?;
    let focused = Arc::new(AtomicBool::new(false));
    let focused_trigger = Arc::clone(&focused);
    let focus_stats = bench_frames_until_settled(
        boot_focus,
        Mode::Light,
        scale,
        30,
        move |app| {
            let ok = app.chart_doc_mut().bench_focus_tile(Some(0));
            focused_trigger.store(ok, Ordering::SeqCst);
        },
        |app| {
            let plots = &app.chart_doc().composed.plots;
            plots.len() > 1
                && plots[0].rect.width > 0.0
                && plots[1..].iter().all(|p| p.rect.width == 0.0)
        },
    )?;
    if !focused.load(Ordering::SeqCst) {
        return Err(format!(
            "bench_focus_tile(Some(0)) failed on {}",
            spec_path.display()
        ));
    }

    let boot_return = Boot::open(spec_str, Flow::default(), None)?;
    let returned = Arc::new(AtomicBool::new(false));
    let returned_trigger = Arc::clone(&returned);
    let return_stats = bench_frames_until_settled_prepared(
        boot_return,
        Mode::Light,
        scale,
        30,
        |app| {
            let _ = app.chart_doc_mut().bench_focus_tile(Some(0));
        },
        move |app| {
            let ok = app.chart_doc_mut().bench_focus_tile(None);
            returned_trigger.store(ok, Ordering::SeqCst);
        },
        |app| {
            let plots = &app.chart_doc().composed.plots;
            plots.len() > 1 && plots.iter().all(|p| p.rect.width > 0.0)
        },
    )?;
    if !returned.load(Ordering::SeqCst) {
        return Err(format!(
            "bench_focus_tile(None) failed on {}",
            spec_path.display()
        ));
    }

    Ok(build_tile_switch_result(
        "plot_focus",
        &focus_stats,
        &return_stats,
    ))
}

fn build_tile_switch_result(
    mode: &'static str,
    focus: &brightfield_shell::capture::SettledFrameStats,
    back: &brightfield_shell::capture::SettledFrameStats,
) -> TileSwitchResult {
    let mut all_frames: Vec<Duration> =
        Vec::with_capacity(focus.frame_durations.len() + back.frame_durations.len());
    all_frames.extend_from_slice(&focus.frame_durations);
    all_frames.extend_from_slice(&back.frame_durations);
    let frames = Stats::from_durations(&all_frames).expect("tile switch measured frames");
    let settle_ms =
        Stats::from_ms(vec![focus.settle_ms, back.settle_ms]).expect("two settle samples");
    let main_thread_stall_ms = focus.main_thread_stall_ms.max(back.main_thread_stall_ms);
    TileSwitchResult {
        mode,
        focus_ms: round3(focus.settle_ms),
        return_ms: round3(back.settle_ms),
        settle_ms,
        main_thread_stall_ms: round3(main_thread_stall_ms),
        frames,
    }
}

fn measure_worker_shelf_edit(spec_path: &Path, scale: f32) -> Result<EditBenchResult, String> {
    let spec_str = spec_path.to_str().ok_or("spec path is not UTF-8")?;
    let boot = Boot::open(spec_str, Flow::default(), None)?;
    let started = Arc::new(AtomicBool::new(false));
    let started_trigger = Arc::clone(&started);

    let stats = bench_frames_until_settled_prepared(
        boot,
        Mode::Light,
        scale,
        500,
        |app| {
            app.set_loading_shelf_pages_on_a_worker(true);
            app.chart_doc_mut().set_shelf_pages_on_a_worker(true);
        },
        move |app| {
            let doc = app.chart_doc_mut();
            let Some(plot) = doc.composed.plots.first() else {
                return;
            };
            let plot_path = ComponentPath(plot.path.clone());
            let Some(live) = doc.live_dashboard() else {
                return;
            };
            let mut preview_spec = live.spec().clone();
            let chart_edit = ChartEdit::SetPlotAttribute {
                plot: plot_path,
                key: "xLabel".to_string(),
                value: SpecValue::String("bench preview x".to_string()),
            };
            if edit::apply_for_fresh_load(&mut preview_spec, &chart_edit).is_err() {
                return;
            }
            let ok = doc.bench_install_shelf_preview(
                preview_spec,
                ShelfChannel::X,
                "bench_preview".to_string(),
                None,
                vec![chart_edit],
            );
            started_trigger.store(ok, Ordering::SeqCst);
        },
        |app| {
            !app.chart_doc().shelf_page_loading()
                && app.chart_doc().shelf_preview() == Some((ShelfChannel::X, "bench_preview"))
        },
    )?;

    if !started.load(Ordering::SeqCst) {
        return Err(format!(
            "worker shelf edit failed to start on {}",
            spec_path.display()
        ));
    }

    let frames = Stats::from_durations(&stats.frame_durations)
        .ok_or_else(|| "worker shelf edit recorded 0 frames".to_string())?;
    Ok(EditBenchResult {
        mode: "worker",
        main_thread_stall_ms: round3(stats.main_thread_stall_ms),
        settle_ms: round3(stats.settle_ms),
        frames_elapsed: stats.frames_elapsed,
        frames,
    })
}

fn measure_axis_edit(spec_path: &Path, scale: f32) -> Result<EditBenchResult, String> {
    let spec_str = spec_path.to_str().ok_or("spec path is not UTF-8")?;
    let boot = Boot::open(spec_str, Flow::default(), None)?;
    let applied = Arc::new(AtomicBool::new(false));
    let applied_trigger = Arc::clone(&applied);

    let stats = bench_frames_until_settled_prepared(
        boot,
        Mode::Light,
        scale,
        500,
        |app| {
            app.set_loading_shelf_pages_on_a_worker(true);
            app.chart_doc_mut().set_shelf_pages_on_a_worker(true);
        },
        move |app| {
            let ok = app.chart_doc_mut().set_axis_row(
                0,
                &RowEdit {
                    channel: ShelfChannel::X,
                    row: TITLE_ROW,
                    value: SettingValue::Text("Updated benchmark x".to_string()),
                },
            );
            applied_trigger.store(ok, Ordering::SeqCst);
        },
        |app| !app.chart_doc().shelf_page_loading() && app.chart_doc().has_unsaved_edit(),
    )?;

    if !applied.load(Ordering::SeqCst) {
        return Err(format!(
            "worker set_axis_row was refused on {}",
            spec_path.display()
        ));
    }

    let frames = Stats::from_durations(&stats.frame_durations)
        .ok_or_else(|| "axis edit recorded 0 frames".to_string())?;
    Ok(EditBenchResult {
        mode: "worker",
        main_thread_stall_ms: round3(stats.main_thread_stall_ms),
        settle_ms: round3(stats.settle_ms),
        frames_elapsed: stats.frames_elapsed,
        frames,
    })
}

fn write_outputs(
    record: &DashboardsRecord,
    out_dir: &Path,
    label: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let dir = out_dir.join(DASHBOARDS_SUBDIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;

    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let slug = machine_slug(&record.machine.cpu);
    let stem = match label {
        Some(l) if !l.is_empty() => format!("{date}-{slug}-{l}"),
        _ => format!("{date}-{slug}"),
    };

    let json_path = dir.join(format!("{stem}.json"));
    let md_path = dir.join(format!("{stem}.md"));

    let json_text =
        serde_json::to_string_pretty(record).map_err(|e| format!("serialise dashboards: {e}"))?;
    std::fs::write(&json_path, format!("{json_text}\n"))
        .map_err(|e| format!("write {}: {e}", json_path.display()))?;

    let md_text = render_markdown(record);
    std::fs::write(&md_path, md_text).map_err(|e| format!("write {}: {e}", md_path.display()))?;

    Ok(vec![json_path, md_path])
}

fn machine_slug(cpu: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in cpu.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "machine".to_string()
    } else {
        trimmed.to_string()
    }
}

fn render_markdown(record: &DashboardsRecord) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Brightfield Multi-Chart Dashboards Baseline\n");
    let _ = writeln!(out, "- **Schema:** `{}`", record.schema);
    let _ = writeln!(
        out,
        "- **Machine:** {} | {} | {} ({} CPUs, {} GiB RAM)",
        record.machine.cpu,
        record.machine.os,
        record.machine.gpu_adapter,
        record.machine.logical_cpus,
        record.machine.memory_gib
    );
    let _ = writeln!(
        out,
        "- **Build:** `{}` (`{}`) | commit `{}` | load `{}` | DuckDB `{}`\n",
        record.machine.build_profile,
        record.machine.rustc,
        record.machine.commit,
        record.machine.load_average,
        record.machine.duckdb
    );

    let _ = writeln!(
        out,
        "## Dashboard Open (Latency vs. Throughput & DuckDB Floor)\n"
    );
    let _ = writeln!(
        out,
        "| Workload | Tier | Rows | Tiles | First tile (ms) | All tiles (ms) | DuckDB serial (ms) | DuckDB parallel (ms) | Tile 0 internal (ms) | Worst tile (ms) | Scans | Ink |"
    );
    let _ = writeln!(
        out,
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |"
    );
    for w in &record.workloads {
        let scans = w
            .open
            .scans
            .map_or_else(|| "n/a".to_string(), |s| s.to_string());
        let ink = if w.open.frame_ink.drew_ink {
            "inked"
        } else {
            "BLANK"
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} (`{}`) | {} | {} |",
            w.name,
            w.tier,
            w.rows,
            w.tiles,
            w.open.first_tile_ms,
            w.open.all_tiles_ms,
            w.open.duckdb_floor_serial_ms,
            w.open.duckdb_floor_parallel_ms,
            w.open.tile_0_internal_ms,
            w.open.worst_tile_ms,
            w.open.worst_tile_id,
            scans,
            ink
        );
    }

    let _ = writeln!(out, "\n## Crossfilter (20 Steps)\n");
    let _ = writeln!(
        out,
        "| Workload | Coord p50/p95 (ms) | Live apply p50/p95 (ms) | Cube hits | Worst tile (ms) | Rows (before -> after) | Steady frame p95 (ms) | Interaction frame p95 (ms) |"
    );
    let _ = writeln!(
        out,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    for w in &record.workloads {
        let (steady_p95, inter_p95) = match &w.crossfilter.frames {
            Some(f) => (
                format!("{:.2}", f.steady.p95_ms),
                format!("{:.2}", f.interaction.p95_ms),
            ),
            None => ("skipped".to_string(), "skipped".to_string()),
        };
        let _ = writeln!(
            out,
            "| {} | {:.2} / {:.2} | {:.2} / {:.2} | {} | {:.2} (`{}`) | {} -> {} | {} | {} |",
            w.name,
            w.crossfilter.coordinator_apply.p50_ms,
            w.crossfilter.coordinator_apply.p95_ms,
            w.crossfilter.live_apply.p50_ms,
            w.crossfilter.live_apply.p95_ms,
            w.crossfilter.cube_hits,
            w.crossfilter.worst_tile_ms,
            w.crossfilter.worst_tile_id,
            w.crossfilter.unfiltered_rows,
            w.crossfilter.filtered_rows,
            steady_p95,
            inter_p95
        );
    }

    let _ = writeln!(out, "\n## Tile Switch, Edits & Protocol Run\n");
    let _ = writeln!(
        out,
        "| Workload | Tile focus/return (ms) | Worker shelf stall/settle (ms) | Axis edit stall/settle (ms) | arc run (ms) | Protocol open (ms) |"
    );
    let _ = writeln!(out, "| --- | ---: | ---: | ---: | ---: | ---: |");
    for w in &record.workloads {
        let ts = w.tile_switch.as_ref().map_or_else(
            || "skipped".to_string(),
            |t| format!("{:.2} / {:.2}", t.focus_ms, t.return_ms),
        );
        let se = w.shelf_edit.as_ref().map_or_else(
            || "skipped".to_string(),
            |e| format!("{:.2} / {:.2}", e.main_thread_stall_ms, e.settle_ms),
        );
        let ae = w.axis_edit.as_ref().map_or_else(
            || "skipped".to_string(),
            |e| format!("{:.2} / {:.2}", e.main_thread_stall_ms, e.settle_ms),
        );
        let (arc_ms, popen_ms) = match &w.protocol_run {
            Some(pr) => (
                pr.arc_run_ms
                    .map_or_else(|| "n/a".to_string(), |v| format!("{v:.2}")),
                format!("{:.2}", pr.dashboard_open_ms),
            ),
            None => ("n/a".to_string(), "n/a".to_string()),
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} |",
            w.name, ts, se, ae, arc_ms, popen_ms
        );
    }

    out
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn multi_tile_dashboard_spec_parses_and_has_five_linked_tiles() {
        let staging = TempStaging::new("spec-test").expect("temp dir");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        let parquet = data::ensure_dataset(&conn, staging.path(), 1_000).expect("dataset");
        let spec_text =
            SPEC_MULTI_TILE.replace("__DATA_PARQUET__", parquet.to_str().expect("utf8 path"));

        let parsed =
            parse_spec(&spec_text, Format::Yaml).expect("multi-tile-dashboard.yaml must parse");
        let analysis = analyse_spec(&parsed.spec).expect("multi-tile-dashboard.yaml must analyse");
        let plots = brightfield_spec::layout::collect_plot_nodes(&parsed.spec);
        assert_eq!(plots.len(), 5, "synthetic dashboard must have 5 tiles");

        let marks = collect_marks(&parsed.spec);
        let mark_kinds: BTreeSet<_> = marks.iter().map(|m| m.kind.wire_name()).collect();
        assert!(
            mark_kinds.len() >= 4,
            "synthetic dashboard must use >= 4 distinct mark kinds, got {mark_kinds:?}"
        );

        assert!(
            parsed.spec.params.contains_key("sel"),
            "synthetic dashboard must declare $sel crossfilter selection"
        );
        let bindings = build_brushable_bindings(&parsed.spec);
        assert!(
            !bindings.is_empty() && bindings.iter().all(|b| b.selection == "sel"),
            "synthetic dashboard must bind interactive controls to $sel"
        );
        assert!(
            analysis.selection_subscribers.contains_key("sel"),
            "analysis must register $sel subscribers"
        );

        // Verify the spec executes and composes with zero mark faults and non-empty tile timings.
        let mut live = LiveDashboard::load_str(&spec_text, None).expect("spec loads live");
        let composed = live.present().expect("spec composes");
        assert!(
            composed.mark_faults.is_empty(),
            "synthetic dashboard must have zero mark faults: {:?}",
            composed.mark_faults
        );
        assert!(
            composed.diagnostics.is_empty(),
            "synthetic dashboard must have zero load/compose diagnostics: {:?}",
            composed.diagnostics
        );
        assert_eq!(composed.plots.len(), 5);
        // An authored dashboard composes every plot: none stands in at no size.
        assert!(
            composed
                .plots
                .iter()
                .all(|p| p.rect.width > 0.0 && p.rect.height > 0.0),
            "an authored dashboard composes every plot: {:?}",
            composed.plots.iter().map(|p| p.rect).collect::<Vec<_>>()
        );
        assert_eq!(composed.timings.per_tile.len(), 5);
        assert!(composed.timings.worst_tile_ms > 0.0);
        assert!(!composed.timings.worst_tile_id.is_empty());
    }

    #[test]
    fn duckdb_floor_executes_exact_emitted_sql_serial_and_parallel() {
        let staging = TempStaging::new("floor-test").expect("temp dir");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        let parquet = data::ensure_dataset(&conn, staging.path(), 5_000).expect("dataset");
        let spec_text =
            SPEC_MULTI_TILE.replace("__DATA_PARQUET__", parquet.to_str().expect("utf8 path"));

        let floor = measure_duckdb_floor(&spec_text, None).expect("duckdb floor succeeds");
        let parsed = parse_spec(&spec_text, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("load")
            .session;
        let expected_sql: Vec<String> = (0..collect_marks(&parsed.spec).len())
            .map(|mi| session.emitted_sql_for_mark(mi).expect("emit sql"))
            .collect();
        assert_eq!(
            floor.executed_sql, expected_sql,
            "DuckDB floor must execute the exact SQL emitted by brightfield-sql for each mark"
        );
        assert!(
            floor.executed_sql.len() >= 5,
            "expected >= 5 mark queries, got {}",
            floor.executed_sql.len()
        );
        assert!(
            floor.serial_ms > 0.0,
            "duckdb_floor_serial_ms must be positive"
        );
        assert!(
            floor.parallel_ms > 0.0,
            "duckdb_floor_parallel_ms must be positive"
        );
    }

    #[test]
    fn duckdb_floor_applies_model_geometry_keys_for_choropleth_geo_marks() {
        let staging = TempStaging::new("choropleth-floor").expect("temp dir");
        let dir = staging.path();

        let countries_parquet = dir.join("countries.parquet");
        let orders_parquet = dir.join("retail_orders_countries.parquet");

        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        let countries_path = countries_parquet
            .to_str()
            .expect("utf8 path")
            .replace('\'', "''");
        let orders_path = orders_parquet
            .to_str()
            .expect("utf8 path")
            .replace('\'', "''");

        conn.execute_batch(&format!(
            r#"
            COPY (
                SELECT * FROM (VALUES
                    ('GBR', 'United Kingdom', '{{"type":"Polygon","coordinates":[[[-5,50],[2,50],[2,58],[-5,58],[-5,50]]]}}'),
                    ('FRA', 'France',         '{{"type":"Polygon","coordinates":[[[-4,43],[7,43],[7,51],[-4,51],[-4,43]]]}}'),
                    ('DEU', 'Germany',        '{{"type":"Polygon","coordinates":[[[6,47],[15,47],[15,55],[6,55],[6,47]]]}}'),
                    ('USA', 'United States',  '{{"type":"Polygon","coordinates":[[[-124,25],[-67,25],[-67,49],[-124,49],[-124,25]]]}}'),
                    ('ATA', 'Antarctica',     '{{"type":"Polygon","coordinates":[[[-180,-85],[180,-85],[180,-70],[-180,-70],[-180,-85]]]}}')
                ) AS t(iso_a3, name, geom)
            ) TO '{countries_path}' (FORMAT PARQUET);

            COPY (
                SELECT
                    CAST(i % 24 AS INTEGER) AS month_number,
                    CASE (i % 5)
                        WHEN 0 THEN 'United Kingdom'
                        WHEN 1 THEN 'France'
                        WHEN 2 THEN 'Germany'
                        WHEN 3 THEN 'United States'
                        ELSE 'Unspecified'
                    END AS country,
                    CASE (i % 5)
                        WHEN 0 THEN 'GBR'
                        WHEN 1 THEN 'FRA'
                        WHEN 2 THEN 'DEU'
                        WHEN 3 THEN 'USA'
                        ELSE NULL
                    END AS iso_a3
                FROM range(120) AS r(i)
            ) TO '{orders_path}' (FORMAT PARQUET);
            "#
        ))
        .expect("write choropleth fixture parquet files");

        // Mirror `examples/starts/online-retail-ii/model.ossie.yaml`: the joined
        // fact table carries `iso_a3` without a `geom` column and looks up
        // polygons from `countries`.
        let model_yaml = r#"version: 0.2.0.dev0
name: choropleth-floor-fixture
datasets: []
relationships:
- name: retail_orders_countries_countries
  from: retail_orders_countries
  to: countries
  from_columns:
  - iso_a3
  to_columns:
  - iso_a3
  custom_extensions:
  - vendor_name: MERIDIAN
    data: '{"grade":"likely","evidence":{"value_overlap":0.0,"orphans":0,"child_rows":0,"types_agree":false,"name_similarity":0.0},"cardinality":"N:1","verified":"unmeasured","decided_by":"analyst","geometry":"geom","source_column":"country"}'
custom_extensions:
- vendor_name: MERIDIAN
  data: '{"generator":"brightfield"}'
"#;
        std::fs::write(dir.join("model.ossie.yaml"), model_yaml).expect("write model.ossie.yaml");

        let spec_text = format!(
            r##"data:
  countries: {{ file: "{}" }}
  retail_orders_countries: {{ file: "{}" }}
params:
  sel: {{ select: crossfilter }}
hconcat:
  - plot:
    - mark: rectY
      data: {{ from: retail_orders_countries }}
      x: {{ bin: month_number, steps: 12 }}
      y: {{ count: }}
    - select: intervalX
      as: $sel
    width: 320
    height: 200
  - plot:
    - mark: geo
      data: {{ from: countries, filter: "iso_a3 <> 'ATA'" }}
      fill: "#7f7a7530"
      stroke: "var(--plot-background)"
      strokeWidth: 0.5
    - mark: geo
      data: {{ from: retail_orders_countries, filter: "iso_a3 <> 'ATA'", filterBy: $sel }}
      fill: {{ count: }}
      stroke: "var(--plot-background)"
      strokeWidth: 0.5
      tip: true
    - select: toggle
      as: $sel
    colorScheme: blues
    colorScale: log
    projectionType: equirectangular
    width: 320
    height: 200
"##,
            countries_parquet.display(),
            orders_parquet.display(),
        );
        let spec_path = dir.join("dashboard.yaml");
        std::fs::write(&spec_path, &spec_text).expect("write dashboard.yaml");

        // Negative control: without `base_dir`, `model.ossie.yaml` is not read
        // and the unkeyed `geo` SQL fails because `retail_orders_countries` has
        // no `geom` column.
        let unkeyed_err = measure_duckdb_floor(&spec_text, None)
            .expect_err("unkeyed floor over a code-only table must fail with missing geom column");
        assert!(
            unkeyed_err.contains("geom"),
            "expected missing `geom` binder error without model geometry keys, got: {unkeyed_err}"
        );

        // Positive path: with `base_dir`, `measure_duckdb_floor` registers the
        // model's geometry keys and runs the keyed boundary-join SQL serially
        // and in parallel on bare DuckDB.
        let floor = measure_duckdb_floor(&spec_text, Some(dir))
            .expect("keyed choropleth duckdb floor must succeed");
        let parsed = parse_spec(&spec_text, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let mut session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, Some(dir))
            .expect("load")
            .session;
        apply_geometry_keys(&mut session, Some(dir));
        let expected_sql: Vec<String> = (0..collect_marks(&parsed.spec).len())
            .map(|mi| session.emitted_sql_for_mark(mi).expect("emit sql"))
            .collect();
        assert_eq!(floor.executed_sql.len(), 3);
        assert_eq!(
            floor.executed_sql, expected_sql,
            "DuckDB floor must execute the exact keyed SQL emitted for every mark"
        );
        let choropleth_sql = &floor.executed_sql[2];
        assert!(
            choropleth_sql.contains("LEFT JOIN") && choropleth_sql.contains("\"countries\""),
            "choropleth mark SQL must join onto `countries`, got: {choropleth_sql}"
        );
        assert!(
            floor.serial_ms > 0.0,
            "duckdb_floor_serial_ms must be positive"
        );
        assert!(
            floor.parallel_ms > 0.0,
            "duckdb_floor_parallel_ms must be positive"
        );

        // Sibling measurements (`measure_arrow_bytes` and `measure_crossfilter`)
        // must also apply model geometry keys so choropleth marks execute cleanly.
        let arrow_bytes = measure_arrow_bytes(&spec_text, Some(dir))
            .expect("measure_arrow_bytes must execute keyed choropleth marks");
        assert!(arrow_bytes > 0, "arrow_held_bytes must be positive");

        let opts = DashboardsOpts {
            repo_root: dir,
            out_dir: dir,
            data_dir: dir,
            protocol_dirs: &[],
            quick: true,
            skip_frames: true,
            warmup_frames: 0,
            measured_frames: 0,
            frame_scale: 1.0,
            machine: MachineProfile {
                cpu: "test".to_string(),
                logical_cpus: "1".to_string(),
                memory_gib: "1".to_string(),
                os: "test".to_string(),
                gpu_adapter: "test".to_string(),
                rustc: "test".to_string(),
                build_profile: "test".to_string(),
                commit: "test".to_string(),
                load_average: "0.00".to_string(),
                captured_at: "2026-01-01T00:00:00Z".to_string(),
                duckdb: "test".to_string(),
            },
            label: None,
        };
        let cf = measure_crossfilter(
            "choropleth-fixture",
            &spec_text,
            &spec_path,
            Some(dir),
            5,
            &opts,
        )
        .expect("measure_crossfilter must succeed across keyed choropleth sibling mark");
        assert_eq!(cf.steps, 5);
        assert!(
            cf.filtered_rows < cf.unfiltered_rows,
            "crossfilter must reduce choropleth sibling rows ({} < {})",
            cf.filtered_rows,
            cf.unfiltered_rows
        );
    }

    #[test]
    fn toggle_subsets_stay_distinct_and_refuse_too_few_categories() {
        let too_few: Vec<String> = ["a", "b", "c"].iter().map(|s| (*s).to_string()).collect();
        // 3 categories only yield 2^3 - 2 = 6 non-empty proper subsets, so 20 steps must fail loudly.
        assert!(
            build_distinct_toggle_subsets("low-card", "species", &too_few, 20).is_err(),
            "toggle driver must refuse to repeat predicates when distinct subsets < step_count"
        );

        let six: Vec<String> = (0..6).map(|i| format!("c{i}")).collect();
        let exact = build_distinct_toggle_subsets("six-card", "category", &six, 6)
            .expect("6 categories yield 6 singletons when step_count == values.len()");
        assert_eq!(exact.len(), 6);
        assert!(
            exact.iter().all(|s| s.len() == 1),
            "exact-match step_count must return singletons immediately"
        );
        let subsets = build_distinct_toggle_subsets("six-card", "category", &six, 35)
            .expect("6 categories yield 62 distinct proper subsets");
        assert_eq!(subsets.len(), 35);
        let unique: BTreeSet<Vec<String>> = subsets.iter().cloned().collect();
        assert_eq!(
            unique.len(),
            35,
            "every toggle crossfilter step must be distinct"
        );
        assert!(
            subsets.iter().all(|s| !s.is_empty() && s.len() < six.len()),
            "every subset must be non-empty and proper so sibling rows can reduce"
        );
    }

    #[test]
    fn blank_dashboard_picture_or_noop_crossfilter_returns_err() {
        let blank = Picture::Blank("target came back empty".to_string());
        assert!(
            ensure_picture_inked("synthetic-5-tile", &blank).is_err(),
            "blank Vello picture must return Err"
        );

        assert!(
            ensure_crossfilter_reduced("synthetic-5-tile", 10_000, 10_000, 3).is_err(),
            "crossfilter that does not reduce sibling rows must return Err"
        );
        assert!(
            ensure_crossfilter_reduced("synthetic-5-tile", 0, 0, 3).is_err(),
            "empty unfiltered rows must return Err"
        );
        assert!(
            ensure_crossfilter_reduced("synthetic-5-tile", 10_000, 4_000, 0).is_err(),
            "zero affected marks must return Err"
        );
        assert!(
            ensure_crossfilter_reduced("synthetic-5-tile", 10_000, 4_000, 3).is_ok(),
            "valid row reduction with affected marks must succeed"
        );
    }

    #[test]
    fn arc_subprocess_command_passes_no_download_assets_and_runner_env() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("repo root");
        let exe = Path::new("/tmp/brightfield-bench-test");
        let dir = root.join("examples/starts/palmer-penguins");
        let cmd = build_arc_subprocess_command(exe, &dir, root);

        let args: Vec<&str> = cmd
            .get_args()
            .map(|a| a.to_str().expect("utf-8 arg"))
            .collect();
        assert_eq!(
            args,
            vec!["run", "--no-download-assets"],
            "arc subprocess must pass --no-download-assets to prevent implicit network fetches"
        );
        assert_eq!(cmd.get_current_dir(), Some(dir.as_path()));

        let envs: BTreeMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            envs.get(brightfield_shell::run::RUNNER_ENV),
            Some(&Some("1".to_string()))
        );
        assert_eq!(envs.get("NO_COLOR"), Some(&Some("1".to_string())));
        assert_eq!(
            envs.get("ARCFORM_HISTORY_WAY"),
            Some(&Some("brightfield".to_string()))
        );
    }

    /// Create a minimal pre-run Protocol in `dir` with two steps (`raw_orders`
    /// -> `orders`) and a local DuckDB database under `build/orders_proto.duckdb`.
    fn write_prebuilt_orders_protocol(dir: &Path) {
        std::fs::create_dir_all(dir.join("models")).expect("models/");
        std::fs::create_dir_all(dir.join("build")).expect("build/");
        std::fs::write(
            dir.join("arcform.yaml"),
            r#"name: orders_proto
db: build/orders_proto.duckdb
engine: duckdb
engine_version: '>=1.2'
steps:
  - name: raw_orders
    sql: models/01_raw_orders.sql
  - name: orders
    sql: models/02_orders.sql
"#,
        )
        .expect("arcform.yaml");
        std::fs::write(
            dir.join("models/01_raw_orders.sql"),
            "CREATE OR REPLACE TABLE raw_orders AS SELECT i AS order_id, (i % 100)::DOUBLE AS amount, CASE (i % 4) WHEN 0 THEN 'north' WHEN 1 THEN 'south' WHEN 2 THEN 'east' ELSE 'west' END AS region FROM range(200) AS r(i);\n",
        )
        .expect("01_raw_orders.sql");
        std::fs::write(
            dir.join("models/02_orders.sql"),
            "CREATE OR REPLACE TABLE orders AS SELECT order_id, amount, region FROM raw_orders;\n",
        )
        .expect("02_orders.sql");

        let db_path = dir.join("build/orders_proto.duckdb");
        let conn = duckdb::Connection::open(&db_path).expect("open protocol duckdb");
        conn.execute_batch(
            "CREATE OR REPLACE TABLE raw_orders AS \
                 SELECT i AS order_id, (i % 100)::DOUBLE AS amount, \
                 CASE (i % 4) WHEN 0 THEN 'north' WHEN 1 THEN 'south' WHEN 2 THEN 'east' ELSE 'west' END AS region \
                 FROM range(200) AS r(i); \
             CREATE OR REPLACE TABLE orders AS SELECT order_id, amount, region FROM raw_orders;",
        )
        .expect("populate protocol duckdb");
    }

    fn test_dashboards_opts<'a>(dir: &'a Path, machine: MachineProfile) -> DashboardsOpts<'a> {
        DashboardsOpts {
            repo_root: dir,
            out_dir: dir,
            data_dir: dir,
            protocol_dirs: &[],
            quick: true,
            skip_frames: true,
            warmup_frames: 0,
            measured_frames: 0,
            frame_scale: 1.0,
            machine,
            label: None,
        }
    }

    fn test_machine_profile() -> MachineProfile {
        MachineProfile {
            cpu: "test".to_string(),
            logical_cpus: "1".to_string(),
            memory_gib: "1".to_string(),
            os: "test".to_string(),
            gpu_adapter: "test".to_string(),
            rustc: "test".to_string(),
            build_profile: "test".to_string(),
            commit: "test".to_string(),
            load_average: "0.00".to_string(),
            captured_at: "2026-01-01T00:00:00Z".to_string(),
            duckdb: "test".to_string(),
        }
    }

    #[test]
    fn open_protocol_dashboard_loads_dashboards_folder_and_resolves_named_charts() {
        let staging = TempStaging::new("dashboards-folder").expect("temp dir");
        let dir = staging.path().join("orders_proto");
        write_prebuilt_orders_protocol(&dir);
        std::fs::create_dir_all(dir.join("charts")).expect("charts/");
        std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards/");

        // Chart referenced by name from `dashboards/overview.yaml`.
        std::fs::write(
            dir.join("charts/by_region.yaml"),
            r#"plot:
  - mark: barX
    data: { from: orders, filterBy: $sel }
    x: { count: }
    y: region
width: 320
height: 200
"#,
        )
        .expect("charts/by_region.yaml");

        // Dashboard under `dashboards/` (no `panels/` directory at all) mixing
        // an inline brush plot and a `chart:` reference.
        std::fs::write(
            dir.join("dashboards/overview.yaml"),
            r#"params:
  sel: { select: crossfilter }
hconcat:
  - plot:
      - mark: rectY
        data: { from: orders }
        x: { bin: amount, steps: 10 }
        y: { count: }
      - select: intervalX
        as: $sel
    width: 320
    height: 200
  - chart: by_region
"#,
        )
        .expect("dashboards/overview.yaml");

        assert!(
            !dir.join("panels").exists(),
            "fixture must not have a panels/ directory"
        );

        let opened = open_protocol_dashboard("orders_proto", &dir)
            .expect("dashboards/ Protocol must open through Boot::open");
        assert!(
            !opened.uses_panel_tiles,
            "dashboards/ Protocol must not route through legacy panel_tiles switching"
        );
        assert!(
            opened.dashboard_open_ms >= 0.0,
            "dashboard_open_ms must be non-negative"
        );

        let mut live =
            LiveDashboard::load_str(&opened.spec_text, Some(&dir)).expect("bound spec loads live");
        let composed = live.present().expect("bound spec composes");
        assert_eq!(
            composed.plots.len(),
            2,
            "both inline plot and resolved `chart: by_region` must compose"
        );
        assert!(
            composed.mark_faults.is_empty(),
            "composed dashboard must have zero mark faults: {:?}",
            composed.mark_faults
        );

        let floor = measure_duckdb_floor(&opened.spec_text, Some(&dir))
            .expect("DuckDB floor must execute on resolved dashboards/ spec");
        assert_eq!(floor.executed_sql.len(), 2);

        let spec_path = dir.join("_test_dashboards.yaml");
        std::fs::write(&spec_path, &opened.spec_text).expect("write spec");
        let opts = test_dashboards_opts(&dir, test_machine_profile());
        let cf = measure_crossfilter(
            "orders_proto",
            &opened.spec_text,
            &spec_path,
            Some(&dir),
            5,
            &opts,
        )
        .expect("crossfilter must reduce sibling rows across inline + named chart plots");
        assert_eq!(cf.steps, 5);
        assert!(
            cf.filtered_rows < cf.unfiltered_rows,
            "crossfilter must reduce sibling rows ({} < {})",
            cf.filtered_rows,
            cf.unfiltered_rows
        );
    }

    #[test]
    fn open_protocol_dashboard_preserves_panels_folder_route() {
        let staging = TempStaging::new("panels-folder").expect("temp dir");
        let dir = staging.path().join("orders_proto");
        write_prebuilt_orders_protocol(&dir);
        std::fs::create_dir_all(dir.join("panels")).expect("panels/");
        std::fs::write(
            dir.join("panels/dashboard.yaml"),
            r#"params:
  sel: { select: crossfilter }
hconcat:
  - plot:
      - mark: rectY
        data: { from: orders }
        x: { bin: amount, steps: 10 }
        y: { count: }
      - select: intervalX
        as: $sel
    width: 320
    height: 200
  - plot:
      - mark: barX
        data: { from: orders, filterBy: $sel }
        x: { count: }
        y: region
    width: 320
    height: 200
"#,
        )
        .expect("panels/dashboard.yaml");

        let opened = open_protocol_dashboard("orders_proto", &dir)
            .expect("panels/ Protocol must keep opening through Boot::open");
        assert!(
            opened.uses_panel_tiles,
            "panels/ Protocol must keep protocol_panels tile switching"
        );
        let mut live =
            LiveDashboard::load_str(&opened.spec_text, Some(&dir)).expect("bound spec loads live");
        let composed = live.present().expect("bound spec composes");
        assert_eq!(composed.plots.len(), 2);
        assert!(composed.mark_faults.is_empty());
    }

    #[test]
    fn open_protocol_dashboard_prefers_brushed_multi_plot_dashboard_over_single_plot() {
        let staging = TempStaging::new("multi-dashboards").expect("temp dir");
        let dir = staging.path().join("orders_proto");
        write_prebuilt_orders_protocol(&dir);
        std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards/");

        // First in alphabetical/graph order: a single-plot dashboard with no brush.
        std::fs::write(
            dir.join("dashboards/a_single.yaml"),
            r#"plot:
  - mark: barX
    data: { from: orders }
    x: { count: }
    y: region
width: 320
height: 200
"#,
        )
        .expect("dashboards/a_single.yaml");

        // Second in alphabetical/graph order: a two-plot crossfiltered dashboard.
        std::fs::write(
            dir.join("dashboards/b_linked.yaml"),
            r#"params:
  sel: { select: crossfilter }
hconcat:
  - plot:
      - mark: rectY
        data: { from: orders }
        x: { bin: amount, steps: 10 }
        y: { count: }
      - select: intervalX
        as: $sel
    width: 320
    height: 200
  - plot:
      - mark: barX
        data: { from: orders, filterBy: $sel }
        x: { count: }
        y: region
    width: 320
    height: 200
"#,
        )
        .expect("dashboards/b_linked.yaml");

        let opened = open_protocol_dashboard("orders_proto", &dir)
            .expect("multi-dashboard Protocol must open through Boot::open_for_bench");
        assert!(!opened.uses_panel_tiles);

        let spec_path = dir.join("_test_multi_dashboards.yaml");
        std::fs::write(&spec_path, &opened.spec_text).expect("write spec");
        let opts = test_dashboards_opts(&dir, test_machine_profile());
        let cf = measure_crossfilter(
            "orders_proto",
            &opened.spec_text,
            &spec_path,
            Some(&dir),
            5,
            &opts,
        )
        .expect("bench must select b_linked.yaml ahead of a_single.yaml for crossfiltering");
        assert_eq!(cf.steps, 5);
        assert!(cf.filtered_rows < cf.unfiltered_rows);
    }

    #[test]
    fn open_protocol_dashboard_loads_one_step_saved_dashboard() {
        let staging = TempStaging::new("one-step-saved").expect("temp dir");
        let dir = staging.path().join("one_step_proto");
        std::fs::create_dir_all(dir.join("models")).expect("models/");
        std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards/");

        let mut csv = String::from("amount,region\n");
        let regions = ["north", "south", "east", "west"];
        for i in 0..100 {
            let _ = writeln!(csv, "{},{}", i % 50, regions[i % regions.len()]);
        }
        std::fs::write(dir.join("orders.csv"), csv).expect("orders.csv");
        std::fs::write(
            dir.join("arcform.yaml"),
            r#"name: one_step_proto
engine: duckdb
engine_version: '>=1.2'
steps:
  - name: orders
    sql: models/01_orders.sql
    depends_on:
      - orders.csv
"#,
        )
        .expect("arcform.yaml");
        std::fs::write(
            dir.join("models/01_orders.sql"),
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('orders.csv');\n",
        )
        .expect("01_orders.sql");
        // Saved dashboard matching the one-step table's slug under `dashboards/`,
        // using a relative `file:` path resolved through `saved_chart_base`.
        std::fs::write(
            dir.join("dashboards/orders.yaml"),
            r#"data:
  orders: { file: "orders.csv" }
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
      - mark: rectY
        data: { from: orders }
        x: { bin: amount, steps: 10 }
        y: { count: }
      - select: intervalX
        as: $sel
    width: 320
    height: 200
  - plot:
      - mark: barX
        data: { from: orders, filterBy: $sel }
        x: { count: }
        y: region
    width: 320
    height: 200
"#,
        )
        .expect("dashboards/orders.yaml");

        let opened = open_protocol_dashboard("one_step_proto", &dir)
            .expect("one-step saved dashboard must open through Boot::open_for_bench");
        assert!(!opened.uses_panel_tiles);

        let mut live =
            LiveDashboard::load_str(&opened.spec_text, None).expect("bound spec is self-contained");
        let composed = live.present().expect("one-step saved dashboard composes");
        assert_eq!(composed.plots.len(), 2);
        assert!(composed.mark_faults.is_empty());
    }

    #[test]
    fn open_protocol_dashboard_refuses_protocol_without_panels_or_dashboards() {
        let staging = TempStaging::new("no-dashboards").expect("temp dir");
        let dir = staging.path().join("orders_proto");
        write_prebuilt_orders_protocol(&dir);

        let err = match open_protocol_dashboard("orders_proto", &dir) {
            Ok(_) => panic!("Protocol with neither panels/ nor dashboards/ must return Err"),
            Err(err) => err,
        };
        assert!(
            err.contains("panels/") && err.contains("dashboards/"),
            "error should name both checked folders, got: {err}"
        );
    }

    #[test]
    fn open_protocol_dashboard_reports_unopenable_dashboards_distinctly() {
        let staging = TempStaging::new("unrun-dashboard").expect("temp dir");
        let dir = staging.path().join("orders_proto");
        write_prebuilt_orders_protocol(&dir);
        // Remove the prebuilt database so the Protocol has a dashboard on disk
        // but no run database to draw it from.
        std::fs::remove_dir_all(dir.join("build")).expect("remove build/");
        std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards/");
        std::fs::write(
            dir.join("dashboards/overview.yaml"),
            r#"plot:
  - mark: barX
    data: { from: orders }
    x: { count: }
    y: region
width: 320
height: 200
"#,
        )
        .expect("dashboards/overview.yaml");

        let err = match open_protocol_dashboard("orders_proto", &dir) {
            Ok(_) => panic!("unrun Protocol with dashboards/ must fail closed"),
            Err(err) => err,
        };
        assert!(
            err.contains("dashboards/overview.yaml") && err.contains("could not open"),
            "error should distinguish an unopenable dashboard from a missing folder, got: {err}"
        );
    }
}

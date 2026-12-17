//! Baseline benchmark suite for the opening Data Grid and column list
//! (`brightfield-bench/calm-screen1/1`). The column list is the right rail's
//! Columns tab, the one list of a table's columns the window draws.
//!
//! The record keeps the field names it had when the list was a grid layout
//! drawn in place of the grid's rows, but a record from before that change
//! timed a different frame: the column-list pass then drew the list alone,
//! and now draws the grid's rows and the rail's Columns tab beside them. The
//! right rail beside the rows also changed for the other passes, from the
//! inspector to the Columns tab, which the window shows over the grid. So
//! the first record after the change is a new baseline for
//! `frames_column_list_scroll`, `frames_steady` and both grid scrolls, not a
//! point to compare an earlier record with.
//!
//! Measures 14,133-row and 100,000-row 22-column deterministic CSVs through the
//! real headless `MeridianApp` via [`bench_frames_with_events`]:
//!
//! 1. Profile scan count (`SCANS_PER_SOURCE <= 3`) and `data_file::open` wall time.
//! 2. Steady-state Data Grid frames (`frames_steady`).
//! 3. Vertical Data Grid scrolling (`frames_grid_scroll_vertical`).
//! 4. Horizontal Data Grid scrolling (`frames_grid_scroll_horizontal`).
//! 5. Column-list vertical scrolling (`frames_column_list_scroll`): the
//!    Columns tab's rows, with the grid on the canvas.
//!
//! Every frame pass asserts non-blank final-frame wgpu ink readback (taken
//! outside the frame timer) and non-vacuous viewport movement.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use brightfield_engine::{profile, Engine, LoadOptions, ProfileOutcome};
use brightfield_shell::capture::{bench_frames_with_events, BenchFrameConfig, BenchFrameRun};
use brightfield_shell::data_file;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::NodeView;
use brightfield_shell::window::{Boot, MeridianApp, RightRailTab};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};
use serde::Serialize;

use crate::machine::MachineProfile;
use crate::open_scan::{self, Shape};
use crate::stats::Stats;

/// Schema identifier for opening Data Grid and column-list baseline records.
pub const CALM_SCREEN1_SCHEMA: &str = "brightfield-bench/calm-screen1/1";

/// Subdirectory under `--out-dir` where `calm-screen1` records are written.
const CALM_SCREEN1_SUBDIR: &str = "calm-screen1";

/// Logical window dimensions `(width, height)` in points used for every
/// `calm-screen1` frame sweep.
///
/// Wide enough to open the table pane comfortably while guaranteeing horizontal
/// overflow across 22 columns, and short enough that the Columns tab's 22
/// closed rows (22 x 25 pt = 550 pt) overflow the list under its header, so
/// column-list scrolling is genuinely exercised. The column-list pass checks
/// that overflow on every measured frame rather than trusting this sum.
pub const CALM_WINDOW_SIZE: (f32, f32) = (1200.0, 600.0);

/// 14,133-row, 22-column fixture shape (14 numeric, 6 text, 2 temporal),
/// matching `open_scan::WIDE` so both suites share the same cached CSV.
pub const WIDE_14K: Shape = open_scan::WIDE;

/// 100,000-row, 22-column fixture shape (14 numeric, 6 text, 2 temporal).
pub const WIDE_100K: Shape = Shape {
    name: "wide",
    rows: 100_000,
    numeric: 14,
    text: 6,
    timestamps: 2,
};

/// Workloads run by the `calm-screen1` suite, in report order.
const WORKLOAD_SPECS: &[(&str, Shape)] = &[("14k", WIDE_14K), ("100k", WIDE_100K)];

/// Options controlling [`run`].
pub struct CalmScreen1Opts<'a> {
    pub gen_conn: &'a duckdb::Connection,
    pub out_dir: &'a Path,
    pub data_dir: &'a Path,
    pub quick: bool,
    pub warmup_frames: usize,
    pub measured_frames: usize,
    pub frame_scale: f32,
    pub machine: MachineProfile,
    pub label: Option<&'a str>,
}

/// Scroll axis driven during one synthetic wheel sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    /// Vertical Data Grid row scrolling (downward into the table).
    GridVertical,
    /// Horizontal Data Grid column scrolling (sweeping across columns).
    GridHorizontal,
    /// Vertical column-list scrolling (sweeping across the Columns tab's rows).
    ColumnListVertical,
}

/// Generate a deterministic, non-zero synthetic wheel delta `(dx, dy)` in
/// logical points for `step`.
///
/// Consecutive steps always differ so no frame repeats an identical wheel
/// gesture. Horizontal grid and column-list sweeps oscillate symmetrically
/// across a bounded half-period so they stay within the 22-column scroll reach
/// without clamping at either edge.
#[must_use]
pub fn scroll_delta_for_step(axis: ScrollAxis, step: usize) -> egui::Vec2 {
    match axis {
        ScrollAxis::GridVertical => {
            #[allow(clippy::cast_precision_loss)]
            let mag = 160.0 + ((step * 17) % 31) as f32 * 5.0 + (step / 31) as f32 * 3.0;
            egui::vec2(0.0, -mag)
        }
        ScrollAxis::GridHorizontal => {
            let half_period = 8;
            let cycle = step / (half_period * 2);
            let phase = step % (half_period * 2);
            let (dir, slot) = if phase < half_period {
                (-1.0_f32, phase)
            } else {
                (1.0_f32, half_period - 1 - (phase - half_period))
            };
            #[allow(clippy::cast_precision_loss)]
            let mag = 70.0 + (slot as f32) * 5.0 + (cycle as f32) * 2.0;
            egui::vec2(dir * mag, 0.0)
        }
        ScrollAxis::ColumnListVertical => {
            let half_period = 6;
            let cycle = step / (half_period * 2);
            let phase = step % (half_period * 2);
            let (dir, slot) = if phase < half_period {
                (-1.0_f32, phase)
            } else {
                (1.0_f32, half_period - 1 - (phase - half_period))
            };
            #[allow(clippy::cast_precision_loss)]
            let mag = 22.0 + (slot as f32) * 3.0 + (cycle as f32) * 0.5;
            egui::vec2(0.0, dir * mag)
        }
    }
}

/// Build the synthetic [`egui::Event`] sequence for one scrolling frame over
/// `pointer`.
#[must_use]
pub fn scroll_events_for_frame(
    axis: ScrollAxis,
    pointer: egui::Pos2,
    step: usize,
) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pointer),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: scroll_delta_for_step(axis, step),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        },
    ]
}

/// Non-vacuity telemetry recorded beside each workload's frame timings.
#[derive(Debug, Clone, Serialize)]
pub struct ScrollVerification {
    /// Highest visible row index reached during vertical Data Grid scrolling.
    pub vertical_max_row: u64,
    /// Distinct top-row positions observed across measured vertical scroll frames.
    pub vertical_distinct_positions: usize,
    /// Distinct horizontal header positions observed across measured horizontal scroll frames.
    pub horizontal_distinct_positions: usize,
    /// Distinct scroll positions of the Columns tab's rows observed across
    /// measured column-list scroll frames.
    pub column_list_distinct_positions: usize,
    /// Minimum inked pixel count observed across the four final-frame readbacks.
    pub min_inked_pixels: u64,
    /// Total device pixels in each offscreen render target.
    pub total_pixels: u64,
}

/// Top-level `brightfield-bench/calm-screen1/1` JSON record.
///
/// Top-level `open_ms` and `frames_*` summarise the largest measured table
/// (`100k` rows) for direct regression tracking, while `workloads` carries the
/// breakdown for both table sizes (`14k` and `100k`).
#[derive(Debug, Clone, Serialize)]
pub struct CalmScreen1Record {
    pub schema: &'static str,
    pub suite: &'static str,
    pub machine: MachineProfile,
    pub quick: bool,
    pub columns: usize,
    pub rows: Vec<u64>,
    pub open_ms: f64,
    pub scans: u32,
    pub scan_bound: u32,
    pub frames_steady: Stats,
    pub frames_grid_scroll_vertical: Stats,
    pub frames_grid_scroll_horizontal: Stats,
    /// Frames scrolling the right rail's Columns tab, the window's column list.
    pub frames_column_list_scroll: Stats,
    pub workloads: BTreeMap<String, CalmScreen1Workload>,
    pub methodology: Vec<String>,
}

/// Per-table-size measurements inside [`CalmScreen1Record::workloads`].
#[derive(Debug, Clone, Serialize)]
pub struct CalmScreen1Workload {
    pub name: String,
    pub rows: u64,
    pub columns: usize,
    pub bytes: u64,
    pub open_ms: f64,
    pub scans: u32,
    pub scan_bound: u32,
    pub frames_steady: Stats,
    pub frames_grid_scroll_vertical: Stats,
    pub frames_grid_scroll_horizontal: Stats,
    /// Frames scrolling the right rail's Columns tab, the window's column list.
    pub frames_column_list_scroll: Stats,
    pub verification: ScrollVerification,
    /// Extension point for Column Explorer rail profile + initial render timing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_explorer_profile_ms: Option<f64>,
    /// Left empty: the Columns tab's scroll is what
    /// [`Self::frames_column_list_scroll`] times, so this field has nothing of
    /// its own to hold. Kept so the record's schema does not change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames_column_explorer_scroll: Option<Stats>,
    /// Extension point for Column Explorer histogram brush / categorical bar crossfilter timing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_explorer_crossfilter_ms: Option<Stats>,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn count_profile_scans(path: &Path, shape: &Shape) -> Result<u32, String> {
    let spec = data_file::source_spec(path);
    let parsed = parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let analysis = analyse_spec(&parsed.spec).map_err(|e| format!("analysis: {e}"))?;
    let load = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, &LoadOptions::packaged())
        .map_err(|e| format!("load: {e}"))?;
    let (profiles, tally) = load.session.profile_sources_counting_scans();
    let (columns, rows) = profiles
        .iter()
        .find(|p| p.name == data_file::SOURCE)
        .map_or((0, 0), |p| match &p.outcome {
            ProfileOutcome::Profiled {
                columns, row_count, ..
            } => (columns.len(), *row_count),
            _ => (0, 0),
        });
    if columns != shape.columns() {
        return Err(format!(
            "{}: expected {} columns, profiled {columns}",
            path.display(),
            shape.columns()
        ));
    }
    if rows != shape.rows {
        return Err(format!(
            "{}: expected {} rows, profiled {rows}",
            path.display(),
            shape.rows
        ));
    }
    let scans = tally.scans().ok_or_else(|| {
        format!(
            "{}: profile scan tally did not produce a scan count",
            path.display()
        )
    })?;
    if scans > profile::SCANS_PER_SOURCE {
        return Err(format!(
            "{}: profile scan count {scans} exceeds SCANS_PER_SOURCE ({})",
            path.display(),
            profile::SCANS_PER_SOURCE
        ));
    }
    Ok(scans)
}

fn ensure_non_blank(label: &str, run: &BenchFrameRun) -> Result<(), String> {
    if run.uniform || run.inked_pixels == 0 {
        return Err(format!(
            "{label}: offscreen render target came back blank (inked_pixels={}, total_pixels={}, uniform={})",
            run.inked_pixels, run.total_pixels, run.uniform
        ));
    }
    Ok(())
}

fn visible_grid_center(app: &MeridianApp) -> Option<egui::Pos2> {
    let drawn = app.chart_doc().grid_drawn()?;
    let mut union: Option<egui::Rect> = None;
    for (_, rect, clip) in &drawn.row_cells {
        let vis = rect.intersect(*clip);
        if vis.width() > 1.0 && vis.height() > 1.0 {
            union = Some(match union {
                Some(acc) => acc.union(vis),
                None => vis,
            });
        }
    }
    union.map(|r| r.center())
}

/// Where to turn the wheel over the Columns tab: the middle of its list, when
/// the tab drew rows this frame.
fn visible_column_list_center(app: &MeridianApp) -> Option<egui::Pos2> {
    let drawn = app.column_explorer_drawn()?;
    let list = drawn.list_rect.intersect(drawn.rect);
    (!drawn.rows.is_empty() && list.width() > 1.0 && list.height() > 1.0).then(|| list.center())
}

/// The command-option-G press that puts the table's grid on the canvas, the
/// activity over which the rail's tab follows to Columns.
fn grid_activity_key() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::G,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            alt: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            command: true,
            shift: false,
        },
    }
}

fn measure_steady(
    chosen: &str,
    shape: &Shape,
    opts: &CalmScreen1Opts<'_>,
) -> Result<(Stats, BenchFrameRun), String> {
    let boot = Boot::data_file(chosen)?;
    let total = opts.warmup_frames + opts.measured_frames;
    let mut saw_grid_frames = 0usize;
    let mut observed_rows = 0_u64;
    let mut observed_cols = 0_usize;
    let run = bench_frames_with_events(
        BenchFrameConfig {
            boot,
            mode: Mode::Light,
            scale: opts.frame_scale,
            size: CALM_WINDOW_SIZE,
            frames: total,
        },
        |_| {},
        |_, _| Vec::new(),
        |app, i| {
            if i >= opts.warmup_frames {
                if let Some(drawn) = app.chart_doc().grid_drawn() {
                    if !drawn.row_cells.is_empty() {
                        saw_grid_frames += 1;
                        observed_rows = drawn.rows;
                        observed_cols = drawn.columns;
                    }
                }
            }
        },
    )?;
    ensure_non_blank(&format!("calm-screen1 steady ({} rows)", shape.rows), &run)?;
    if saw_grid_frames != opts.measured_frames {
        return Err(format!(
            "calm-screen1 steady ({} rows): Data Grid drew rows on only {saw_grid_frames}/{} measured frames",
            shape.rows, opts.measured_frames
        ));
    }
    // `data_file::open` projects derived helper columns (e.g. temporal epoch
    // bins) onto the grid's backing view, so `observed_cols` is at least the
    // source CSV's column count.
    if observed_rows != shape.rows || observed_cols < shape.columns() {
        return Err(format!(
            "calm-screen1 steady ({} rows): grid reported {observed_rows}x{observed_cols}, expected {} rows and >= {} columns",
            shape.rows,
            shape.rows,
            shape.columns()
        ));
    }
    let stats = Stats::from_durations(&run.durations[opts.warmup_frames..])
        .ok_or_else(|| "calm-screen1 steady: no measured frames".to_string())?;
    Ok((stats, run))
}

fn measure_grid_vertical_scroll(
    chosen: &str,
    shape: &Shape,
    opts: &CalmScreen1Opts<'_>,
) -> Result<(Stats, BenchFrameRun, u64, usize), String> {
    let boot = Boot::data_file(chosen)?;
    let setup_frames = 1usize;
    let discard = setup_frames + opts.warmup_frames;
    let total = discard + opts.measured_frames;
    let mut target_point: Option<egui::Pos2> = None;
    let mut baseline_top_row: Option<u64> = None;
    let mut max_row = 0_u64;
    let mut distinct_top_rows = BTreeSet::new();

    let run = bench_frames_with_events(
        BenchFrameConfig {
            boot,
            mode: Mode::Light,
            scale: opts.frame_scale,
            size: CALM_WINDOW_SIZE,
            frames: total,
        },
        |_| {},
        |app, i| {
            if i < setup_frames {
                Vec::new()
            } else {
                if target_point.is_none() {
                    target_point = visible_grid_center(app);
                }
                let pt = target_point.unwrap_or_else(|| {
                    egui::pos2(CALM_WINDOW_SIZE.0 * 0.4, CALM_WINDOW_SIZE.1 * 0.55)
                });
                scroll_events_for_frame(ScrollAxis::GridVertical, pt, i - setup_frames)
            }
        },
        |app, i| {
            if let Some(drawn) = app.chart_doc().grid_drawn() {
                if let Some((first_row, _, _)) = drawn.row_cells.first() {
                    if i == 0 {
                        baseline_top_row = Some(*first_row);
                    } else if i >= discard {
                        distinct_top_rows.insert(*first_row);
                    }
                }
                if let Some((last_row, _, _)) = drawn.row_cells.last() {
                    max_row = max_row.max(*last_row);
                }
            }
        },
    )?;
    ensure_non_blank(
        &format!("calm-screen1 grid vertical scroll ({} rows)", shape.rows),
        &run,
    )?;
    let base_top = baseline_top_row.ok_or_else(|| {
        format!(
            "calm-screen1 grid vertical scroll ({} rows): no rows drawn on setup frame",
            shape.rows
        )
    })?;
    let min_distinct = (opts.measured_frames / 2).max(2).min(opts.measured_frames);
    if max_row <= base_top || distinct_top_rows.len() < min_distinct {
        return Err(format!(
            "calm-screen1 grid vertical scroll ({} rows): viewport did not advance across frames (baseline_top={base_top}, max_row={max_row}, distinct_top_rows={}, need >= {min_distinct})",
            shape.rows,
            distinct_top_rows.len()
        ));
    }
    let stats = Stats::from_durations(&run.durations[discard..])
        .ok_or_else(|| "calm-screen1 grid vertical scroll: no measured frames".to_string())?;
    Ok((stats, run, max_row, distinct_top_rows.len()))
}

fn measure_grid_horizontal_scroll(
    chosen: &str,
    shape: &Shape,
    opts: &CalmScreen1Opts<'_>,
) -> Result<(Stats, BenchFrameRun, usize), String> {
    let boot = Boot::data_file(chosen)?;
    let setup_frames = 1usize;
    let discard = setup_frames + opts.warmup_frames;
    let total = discard + opts.measured_frames;
    let mut target_point: Option<egui::Pos2> = None;
    let mut distinct_positions: BTreeSet<(usize, i32)> = BTreeSet::new();

    let run = bench_frames_with_events(
        BenchFrameConfig {
            boot,
            mode: Mode::Light,
            scale: opts.frame_scale,
            size: CALM_WINDOW_SIZE,
            frames: total,
        },
        |_| {},
        |app, i| {
            if i < setup_frames {
                Vec::new()
            } else {
                if target_point.is_none() {
                    target_point = visible_grid_center(app);
                }
                let pt = target_point.unwrap_or_else(|| {
                    egui::pos2(CALM_WINDOW_SIZE.0 * 0.4, CALM_WINDOW_SIZE.1 * 0.55)
                });
                scroll_events_for_frame(ScrollAxis::GridHorizontal, pt, i - setup_frames)
            }
        },
        |app, i| {
            if i >= discard {
                if let Some(drawn) = app.chart_doc().grid_drawn() {
                    if let Some((col_idx, rect, _)) = drawn
                        .header_cells
                        .iter()
                        .find(|(_, rect, clip)| clip.intersect(*rect).width() > 1.0)
                    {
                        #[allow(clippy::cast_possible_truncation)]
                        let left_tenths = (rect.left() * 10.0).round() as i32;
                        distinct_positions.insert((*col_idx, left_tenths));
                    }
                }
            }
        },
    )?;
    ensure_non_blank(
        &format!("calm-screen1 grid horizontal scroll ({} rows)", shape.rows),
        &run,
    )?;
    let min_distinct = (opts.measured_frames / 2).max(2).min(opts.measured_frames);
    if distinct_positions.len() < min_distinct {
        return Err(format!(
            "calm-screen1 grid horizontal scroll ({} rows): horizontal header position did not shift across frames (distinct={}, need >= {min_distinct})",
            shape.rows,
            distinct_positions.len()
        ));
    }
    let stats = Stats::from_durations(&run.durations[discard..])
        .ok_or_else(|| "calm-screen1 grid horizontal scroll: no measured frames".to_string())?;
    Ok((stats, run, distinct_positions.len()))
}

fn measure_column_list_scroll(
    chosen: &str,
    shape: &Shape,
    opts: &CalmScreen1Opts<'_>,
) -> Result<(Stats, BenchFrameRun, usize), String> {
    let boot = Boot::data_file(chosen)?;
    // Frame 0 puts the grid alone on the canvas and frame 1 settles the rail
    // onto its Columns tab; the wheel turns from frame 2.
    let setup_frames = 2usize;
    let discard = setup_frames + opts.warmup_frames;
    let total = discard + opts.measured_frames;
    let mut target_point: Option<egui::Pos2> = None;
    let mut distinct_positions: BTreeSet<i32> = BTreeSet::new();
    let mut drawn_frames = 0usize;
    let mut grid_frames = 0usize;
    let mut overflowed_frames = 0usize;
    let label = format!("calm-screen1 column-list scroll ({} rows)", shape.rows);

    let run = bench_frames_with_events(
        BenchFrameConfig {
            boot,
            mode: Mode::Light,
            scale: opts.frame_scale,
            size: CALM_WINDOW_SIZE,
            frames: total,
        },
        |app| {
            app.set_right_rail_tab(RightRailTab::Columns);
        },
        |app, i| {
            if i == 0 {
                return if app.canvas_holds().view() == Some(NodeView::Grid) {
                    Vec::new()
                } else {
                    vec![grid_activity_key()]
                };
            }
            if app.right_rail_tab() != RightRailTab::Columns {
                app.set_right_rail_tab(RightRailTab::Columns);
            }
            if i < setup_frames {
                return Vec::new();
            }
            if target_point.is_none() {
                target_point = visible_column_list_center(app);
            }
            // No list on screen, no wheel: the frames that follow then fail
            // the drawn and moved checks below rather than scroll elsewhere.
            target_point.map_or_else(Vec::new, |pt| {
                scroll_events_for_frame(ScrollAxis::ColumnListVertical, pt, i - setup_frames)
            })
        },
        |app, i| {
            if i < discard {
                return;
            }
            if app.canvas_holds().view() == Some(NodeView::Grid) {
                grid_frames += 1;
            }
            let Some(drawn) = app.column_explorer_drawn() else {
                return;
            };
            if drawn.rows.is_empty() {
                return;
            }
            drawn_frames += 1;
            if drawn.content_height > drawn.list_rect.height() + 1.0 {
                overflowed_frames += 1;
            }
            #[allow(clippy::cast_possible_truncation)]
            let scroll_tenths = (drawn.scroll * 10.0).round() as i32;
            distinct_positions.insert(scroll_tenths);
        },
    )?;
    ensure_non_blank(&label, &run)?;
    if grid_frames != opts.measured_frames {
        return Err(format!(
            "{label}: the canvas held the grid on only {grid_frames}/{} measured frames",
            opts.measured_frames
        ));
    }
    if drawn_frames != opts.measured_frames {
        return Err(format!(
            "{label}: the Columns tab drew rows on only {drawn_frames}/{} measured frames",
            opts.measured_frames
        ));
    }
    if overflowed_frames != opts.measured_frames {
        return Err(format!(
            "{label}: the Columns tab's rows overflowed its list on only {overflowed_frames}/{} measured frames, so there was nothing to scroll",
            opts.measured_frames
        ));
    }
    let min_distinct = (opts.measured_frames / 2).max(2).min(opts.measured_frames);
    if distinct_positions.len() < min_distinct {
        return Err(format!(
            "{label}: the Columns tab's rows did not move across frames (distinct={}, need >= {min_distinct})",
            distinct_positions.len()
        ));
    }
    let stats = Stats::from_durations(&run.durations[discard..])
        .ok_or_else(|| "calm-screen1 column-list scroll: no measured frames".to_string())?;
    Ok((stats, run, distinct_positions.len()))
}

fn measure_workload(
    key: &str,
    shape: &Shape,
    opts: &CalmScreen1Opts<'_>,
) -> Result<CalmScreen1Workload, String> {
    let csv_path = open_scan::ensure_csv(opts.gen_conn, opts.data_dir, shape)?;
    let bytes = std::fs::metadata(&csv_path)
        .map_err(|e| format!("stat {}: {e}", csv_path.display()))?
        .len();
    let chosen = csv_path
        .to_str()
        .ok_or_else(|| format!("non-UTF-8 path: {}", csv_path.display()))?;

    eprintln!(
        "calm-screen1 {key} ({} rows x {} cols, {} bytes) ...",
        shape.rows,
        shape.columns(),
        bytes
    );

    let scans = count_profile_scans(&csv_path, shape)?;
    let open_started = Instant::now();
    let opened = data_file::open(chosen)?;
    let open_ms = round3(open_started.elapsed().as_secs_f64() * 1000.0);
    if opened.protocol.profiles.len() != shape.columns() {
        return Err(format!(
            "calm-screen1 {key}: data_file::open profiled {} columns, expected {}",
            opened.protocol.profiles.len(),
            shape.columns()
        ));
    }
    drop(opened);

    let (frames_steady, steady_run) = measure_steady(chosen, shape, opts)?;
    let (frames_grid_scroll_vertical, vert_run, vertical_max_row, vertical_distinct_positions) =
        measure_grid_vertical_scroll(chosen, shape, opts)?;
    let (frames_grid_scroll_horizontal, horiz_run, horizontal_distinct_positions) =
        measure_grid_horizontal_scroll(chosen, shape, opts)?;
    let (frames_column_list_scroll, list_run, column_list_distinct_positions) =
        measure_column_list_scroll(chosen, shape, opts)?;

    let min_inked_pixels = [
        steady_run.inked_pixels,
        vert_run.inked_pixels,
        horiz_run.inked_pixels,
        list_run.inked_pixels,
    ]
    .into_iter()
    .min()
    .unwrap_or(0);

    eprintln!(
        "  open={open_ms:.1} ms | scans={scans}/{} | steady p95={:.2} ms | grid_v p95={:.2} ms (row {vertical_max_row}) | grid_h p95={:.2} ms | col_list p95={:.2} ms",
        profile::SCANS_PER_SOURCE,
        frames_steady.p95_ms,
        frames_grid_scroll_vertical.p95_ms,
        frames_grid_scroll_horizontal.p95_ms,
        frames_column_list_scroll.p95_ms
    );

    Ok(CalmScreen1Workload {
        name: format!("wide-{key}"),
        rows: shape.rows,
        columns: shape.columns(),
        bytes,
        open_ms,
        scans,
        scan_bound: profile::SCANS_PER_SOURCE,
        frames_steady,
        frames_grid_scroll_vertical,
        frames_grid_scroll_horizontal,
        frames_column_list_scroll,
        verification: ScrollVerification {
            vertical_max_row,
            vertical_distinct_positions,
            horizontal_distinct_positions,
            column_list_distinct_positions,
            min_inked_pixels,
            total_pixels: steady_run.total_pixels,
        },
        column_explorer_profile_ms: None,
        frames_column_explorer_scroll: None,
        column_explorer_crossfilter_ms: None,
    })
}

fn methodology() -> Vec<String> {
    vec![
        "Measures the opening Data Grid and column list over 14,133-row and 100,000-row 22-column deterministic CSV fixtures (14 numeric, 6 text, 2 temporal) generated into benchmarks/.data/.".to_string(),
        "Scan counts are verified via Session::profile_sources_counting_scans against SCANS_PER_SOURCE (<= 3) before timing wall-clock data_file::open.".to_string(),
        format!(
            "Frame suites drive the real MeridianApp headlessly through egui_wgpu at logical size {}x{} and device scale 2.0, timed per frame through GPU completion with warm-up frames discarded.",
            CALM_WINDOW_SIZE.0, CALM_WINDOW_SIZE.1
        ),
        "Vertical grid, horizontal grid, and column-list scroll passes inject distinct per-frame PointerMoved + MouseWheel events inside the drawn viewport and assert non-vacuous scroll progression and non-blank final-frame pixel readback (read back once after timed frames finish).".to_string(),
        "The column list is the right rail's Columns tab, drawn beside the grid's rows; its pass fails when the canvas does not hold the grid, when the tab draws no rows, or when its rows do not overflow the list on a measured frame, or when the scroll does not move.".to_string(),
        "A record from before the column list moved to the right rail's Columns tab timed different frames: that pass then drew the list in place of the rows, and the rail beside the rows in every pass held the inspector. The first record after the change is a new baseline for frames_column_list_scroll, frames_steady and both grid scrolls.".to_string(),
        "Top-level open_ms and frames_* summarise the 100,000-row workload for baseline regression tracking; workloads carries both 14k and 100k results plus optional extension fields for Column Explorer profile and crossfilter timings, empty today.".to_string(),
    ]
}

fn write_outputs(
    record: &CalmScreen1Record,
    out_dir: &Path,
    label: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let dir = out_dir.join(CALM_SCREEN1_SUBDIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;

    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let slug = crate::slugify(&record.machine.cpu);
    let stem = match label {
        Some(l) if !l.is_empty() => format!("{date}-{slug}-{l}"),
        _ => format!("{date}-{slug}"),
    };

    let json_path = dir.join(format!("{stem}.json"));
    let md_path = dir.join(format!("{stem}.md"));

    let json_text =
        serde_json::to_string_pretty(record).map_err(|e| format!("serialise calm-screen1: {e}"))?;
    std::fs::write(&json_path, format!("{json_text}\n"))
        .map_err(|e| format!("write {}: {e}", json_path.display()))?;

    let md_text = render_markdown(record);
    std::fs::write(&md_path, md_text).map_err(|e| format!("write {}: {e}", md_path.display()))?;

    Ok(vec![json_path, md_path])
}

fn render_markdown(record: &CalmScreen1Record) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# Brightfield calm-screen1 baseline\n");
    let _ = writeln!(md, "- **Schema:** `{}`", record.schema);
    let _ = writeln!(
        md,
        "- **Machine:** {} | {} | {} | profile={} | load_1m={}",
        record.machine.cpu,
        record.machine.os,
        record.machine.gpu_adapter,
        record.machine.build_profile,
        record.machine.load_average
    );
    let _ = writeln!(
        md,
        "- **Scan bound:** {} / {}\n",
        record.scans, record.scan_bound
    );
    let _ = writeln!(
        md,
        "| Workload | Rows | Cols | Open (ms) | Scans | Steady p50 / p95 / max (ms) | Grid V-scroll p50 / p95 / max (ms) | Grid H-scroll p50 / p95 / max (ms) | Column list p50 / p95 / max (ms) |"
    );
    let _ = writeln!(
        md,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    for (key, w) in &record.workloads {
        let fmt = |s: &Stats| format!("{:.2} / {:.2} / {:.2}", s.p50_ms, s.p95_ms, s.max_ms);
        let _ = writeln!(
            md,
            "| `{key}` | {} | {} | {:.1} | {}/{} | {} | {} | {} | {} |",
            w.rows,
            w.columns,
            w.open_ms,
            w.scans,
            w.scan_bound,
            fmt(&w.frames_steady),
            fmt(&w.frames_grid_scroll_vertical),
            fmt(&w.frames_grid_scroll_horizontal),
            fmt(&w.frames_column_list_scroll),
        );
    }
    md
}

/// Run the `calm-screen1` baseline suite over 14,133-row and 100,000-row
/// 22-column Data Grid and column-list workloads, writing JSON and Markdown
/// records under `opts.out_dir/calm-screen1/`.
///
/// # Errors
/// Returns an error if fixture generation fails, scan count exceeds
/// [`profile::SCANS_PER_SOURCE`], any render comes back blank, any synthetic
/// scroll sweep fails to move the viewport, or output files cannot be written.
pub fn run(opts: &CalmScreen1Opts<'_>) -> Result<(CalmScreen1Record, Vec<PathBuf>), String> {
    let mut workloads = BTreeMap::new();
    let mut rows = Vec::with_capacity(WORKLOAD_SPECS.len());
    let mut max_scans = 0_u32;

    for (key, shape) in WORKLOAD_SPECS {
        let measured = measure_workload(key, shape, opts)?;
        max_scans = max_scans.max(measured.scans);
        rows.push(shape.rows);
        workloads.insert((*key).to_string(), measured);
    }

    let primary = workloads
        .get("100k")
        .or_else(|| workloads.values().next_back())
        .ok_or_else(|| "calm-screen1: no workloads measured".to_string())?;

    let record = CalmScreen1Record {
        schema: CALM_SCREEN1_SCHEMA,
        suite: "calm-screen1",
        machine: opts.machine.clone(),
        quick: opts.quick,
        columns: WIDE_100K.columns(),
        rows,
        open_ms: primary.open_ms,
        scans: max_scans,
        scan_bound: profile::SCANS_PER_SOURCE,
        frames_steady: primary.frames_steady.clone(),
        frames_grid_scroll_vertical: primary.frames_grid_scroll_vertical.clone(),
        frames_grid_scroll_horizontal: primary.frames_grid_scroll_horizontal.clone(),
        frames_column_list_scroll: primary.frames_column_list_scroll.clone(),
        workloads,
        methodology: methodology(),
    };

    let paths = write_outputs(&record, opts.out_dir, opts.label)?;
    Ok((record, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_stats(base: f64) -> Stats {
        Stats::from_ms(vec![base, base + 1.0, base + 2.0, base + 3.0, base + 4.0])
            .expect("non-empty sample")
    }

    #[test]
    fn grid_scroll_events_advance_viewport_non_vacuously() {
        let pointer = egui::pos2(400.0, 320.0);
        for axis in [
            ScrollAxis::GridVertical,
            ScrollAxis::GridHorizontal,
            ScrollAxis::ColumnListVertical,
        ] {
            let mut deltas = Vec::new();
            let mut offset = egui::Vec2::ZERO;
            let mut peak_displacement = 0.0_f32;
            for step in 0..16 {
                let events = scroll_events_for_frame(axis, pointer, step);
                assert!(
                    events
                        .iter()
                        .any(|ev| matches!(ev, egui::Event::PointerMoved(p) if *p == pointer)),
                    "{axis:?} step {step} must position pointer inside viewport"
                );
                let wheel = events
                    .iter()
                    .find_map(|ev| match ev {
                        egui::Event::MouseWheel { delta, .. } => Some(*delta),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{axis:?} step {step} must emit MouseWheel"));
                assert!(
                    wheel.length() > 0.0,
                    "{axis:?} step {step} wheel delta must be non-zero"
                );
                if let Some(prev) = deltas.last() {
                    assert_ne!(
                        *prev, wheel,
                        "{axis:?} consecutive steps {step} must use distinct wheel deltas"
                    );
                }
                deltas.push(wheel);
                offset -= wheel;
                peak_displacement = peak_displacement.max(offset.length());
            }
            assert!(
                peak_displacement > 100.0,
                "{axis:?} synthetic scroll sequence must advance viewport (peak={peak_displacement})"
            );
        }
        // Horizontal and column-list sweeps oscillate symmetrically so they
        // never drift past scroll reach on long runs.
        for axis in [ScrollAxis::GridHorizontal, ScrollAxis::ColumnListVertical] {
            let period = if axis == ScrollAxis::GridHorizontal {
                16
            } else {
                12
            };
            let net: egui::Vec2 = (0..period)
                .map(|s| scroll_delta_for_step(axis, s))
                .fold(egui::Vec2::ZERO, |a, b| a + b);
            assert!(
                net.length() < 1e-3,
                "{axis:?} full cycle must return near zero net drift (net={net:?})"
            );
        }
    }

    #[test]
    fn calm_screen1_record_carries_scan_bound_and_frame_stats() {
        let mut workloads = BTreeMap::new();
        workloads.insert(
            "14k".to_string(),
            CalmScreen1Workload {
                name: "wide-14k".to_string(),
                rows: 14_133,
                columns: 22,
                bytes: 1_800_000,
                open_ms: 42.5,
                scans: 3,
                scan_bound: profile::SCANS_PER_SOURCE,
                frames_steady: sample_stats(2.0),
                frames_grid_scroll_vertical: sample_stats(3.5),
                frames_grid_scroll_horizontal: sample_stats(3.0),
                frames_column_list_scroll: sample_stats(4.0),
                verification: ScrollVerification {
                    vertical_max_row: 120,
                    vertical_distinct_positions: 8,
                    horizontal_distinct_positions: 8,
                    column_list_distinct_positions: 8,
                    min_inked_pixels: 500_000,
                    total_pixels: 2_880_000,
                },
                column_explorer_profile_ms: None,
                frames_column_explorer_scroll: None,
                column_explorer_crossfilter_ms: None,
            },
        );
        let record = CalmScreen1Record {
            schema: CALM_SCREEN1_SCHEMA,
            suite: "calm-screen1",
            machine: MachineProfile {
                cpu: "Test CPU".to_string(),
                logical_cpus: "16".to_string(),
                memory_gib: "64".to_string(),
                os: "macOS".to_string(),
                gpu_adapter: "Test GPU".to_string(),
                rustc: "rustc 1.95.0".to_string(),
                duckdb: "1.5.2".to_string(),
                build_profile: "release".to_string(),
                commit: "abc1234".to_string(),
                load_average: "0.50".to_string(),
                captured_at: "2026-12-17T00:00:00Z".to_string(),
            },
            quick: true,
            columns: 22,
            rows: vec![14_133, 100_000],
            open_ms: 42.5,
            scans: 3,
            scan_bound: profile::SCANS_PER_SOURCE,
            frames_steady: sample_stats(2.0),
            frames_grid_scroll_vertical: sample_stats(3.5),
            frames_grid_scroll_horizontal: sample_stats(3.0),
            frames_column_list_scroll: sample_stats(4.0),
            workloads,
            methodology: methodology(),
        };

        let val = serde_json::to_value(&record).expect("serialise CalmScreen1Record");
        assert_eq!(val["schema"], "brightfield-bench/calm-screen1/1");
        assert_eq!(val["suite"], "calm-screen1");
        assert_eq!(val["scans"], 3);
        assert_eq!(val["scan_bound"], 3);
        assert_eq!(val["columns"], 22);
        assert_eq!(val["rows"], serde_json::json!([14_133, 100_000]));
        for key in [
            "frames_steady",
            "frames_grid_scroll_vertical",
            "frames_grid_scroll_horizontal",
            "frames_column_list_scroll",
        ] {
            let stats = &val[key];
            assert!(stats["p50_ms"].is_f64(), "{key}.p50_ms must be f64");
            assert!(stats["p95_ms"].is_f64(), "{key}.p95_ms must be f64");
            assert!(stats["max_ms"].is_f64(), "{key}.max_ms must be f64");
        }
        assert!(val["workloads"]["14k"]["frames_steady"]["p95_ms"].is_f64());
        assert!(val["workloads"]["14k"]["column_explorer_profile_ms"].is_null());
        assert_eq!(val["machine"]["build_profile"], "release");
    }

    #[test]
    fn ensure_non_blank_rejects_uniform_or_zero_ink_runs() {
        let blank = BenchFrameRun {
            durations: vec![],
            size_px: [2400, 1200],
            inked_pixels: 0,
            total_pixels: 2_880_000,
            uniform: true,
        };
        assert!(ensure_non_blank("blank", &blank).is_err());

        let uniform_non_clear = BenchFrameRun {
            durations: vec![],
            size_px: [2400, 1200],
            inked_pixels: 2_880_000,
            total_pixels: 2_880_000,
            uniform: true,
        };
        assert!(ensure_non_blank("uniform", &uniform_non_clear).is_err());

        let ok = BenchFrameRun {
            durations: vec![],
            size_px: [2400, 1200],
            inked_pixels: 500_000,
            total_pixels: 2_880_000,
            uniform: false,
        };
        assert!(ensure_non_blank("ok", &ok).is_ok());
    }
}

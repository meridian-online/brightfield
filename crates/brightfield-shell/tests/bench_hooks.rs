//! Integration tests for `bench-hooks` helpers and async-settle frame timing.
//!
//! Run with:
//! `cargo nextest run -p brightfield-shell --test gpu --features bench-hooks --test-threads 1 bench_hooks::`

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use brightfield_protocol::layout::Flow;
use brightfield_shell::capture::bench_frames_until_settled;
use brightfield_shell::design::Mode;
use brightfield_shell::shelf::{RowEdit, SettingValue, TITLE_ROW};
use brightfield_shell::window::Boot;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::edit::{self, ChartEdit};
use brightfield_workbench::channel::ShelfChannel;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-bench-hooks-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_multi_plot_fixture(dir: &TempDir, rows: usize) -> PathBuf {
    let parquet = dir.0.join("data.parquet");
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "COPY (
            SELECT
                i::BIGINT AS id,
                ((hash(i) % 100000) / 1000.0)::DOUBLE AS value_a,
                ((hash(i * 3 + 1) % 100000) / 1000.0)::DOUBLE AS value_b,
                ('g' || (hash(i * 7 + 5) % 8))::VARCHAR AS category
            FROM range({rows}) AS r(i)
        ) TO '{}' (FORMAT PARQUET)",
        parquet.display()
    ))
    .expect("generate parquet fixture");

    let spec_path = dir.0.join("dashboard.yaml");
    let yaml = format!(
        "meta:\n\
         \x20 title: Bench hooks fixture\n\
         params:\n\
         \x20 sel: {{ select: crossfilter }}\n\
         data:\n\
         \x20 t:\n\
         \x20   file: {}\n\
         hconcat:\n\
         \x20 - plot:\n\
         \x20     - mark: rectY\n\
         \x20       data: {{ from: t, filterBy: $sel }}\n\
         \x20       x: {{ bin: value_a }}\n\
         \x20       y: {{ count: }}\n\
         \x20     - select: intervalX\n\
         \x20       as: $sel\n\
         \x20   width: 420\n\
         \x20   height: 280\n\
         \x20 - plot:\n\
         \x20     - mark: barX\n\
         \x20       data: {{ from: t, filterBy: $sel }}\n\
         \x20       x: {{ count: }}\n\
         \x20       y: category\n\
         \x20   width: 420\n\
         \x20   height: 280\n",
        parquet.display()
    );
    std::fs::write(&spec_path, yaml).expect("write spec");
    spec_path
}

#[test]
fn bench_frames_until_settled_separates_main_thread_stall_from_worker_settle() {
    let dir = TempDir::new("worker-settle");
    let spec_path = write_multi_plot_fixture(&dir, 80_000);
    let boot = Boot::open(
        spec_path.to_str().expect("utf8 path"),
        Flow::default(),
        None,
    )
    .expect("boot opens");

    let preview_started = Arc::new(AtomicBool::new(false));
    let preview_started_trigger = Arc::clone(&preview_started);

    let stats = bench_frames_until_settled(
        boot,
        Mode::Light,
        1.0,
        500,
        move |app| {
            app.set_loading_shelf_pages_on_a_worker(true);
            let doc = app.chart_doc_mut();
            doc.set_shelf_pages_on_a_worker(true);
            let plot_path = ComponentPath(doc.composed.plots[0].path.clone());
            let mut preview_spec = doc.live_dashboard().expect("live dashboard").spec().clone();
            let chart_edit = ChartEdit::SetPlotAttribute {
                plot: plot_path,
                key: "xLabel".to_string(),
                value: SpecValue::String("previewed x".to_string()),
            };
            edit::apply_for_fresh_load(&mut preview_spec, &chart_edit).expect("apply preview edit");
            let began = doc.bench_install_shelf_preview(
                preview_spec,
                ShelfChannel::X,
                "value_a".to_string(),
                None,
                vec![chart_edit],
            );
            preview_started_trigger.store(began, Ordering::SeqCst);
        },
        |app| {
            !app.chart_doc().shelf_page_loading()
                && app.chart_doc().shelf_preview() == Some((ShelfChannel::X, "value_a"))
        },
    )
    .expect("worker-backed shelf preview settles");

    assert!(
        preview_started.load(Ordering::SeqCst),
        "bench_install_shelf_preview must start a worker load"
    );
    assert!(
        stats.frames_elapsed >= 2,
        "worker-backed preview should span at least 2 frames (got {})",
        stats.frames_elapsed
    );
    assert_eq!(stats.frame_durations.len(), stats.frames_elapsed);
    assert!(
        stats.main_thread_stall_ms > 0.0,
        "main_thread_stall_ms must be positive"
    );
    assert!(
        stats.main_thread_stall_ms < stats.settle_ms,
        "worker-backed preview must separate main_thread_stall_ms ({:.3}) < settle_ms ({:.3})",
        stats.main_thread_stall_ms,
        stats.settle_ms
    );
}

#[test]
fn synchronous_axis_row_edit_records_main_thread_stall() {
    let dir = TempDir::new("sync-axis-row");
    let spec_path = write_multi_plot_fixture(&dir, 5_000);
    let boot = Boot::open(
        spec_path.to_str().expect("utf8 path"),
        Flow::default(),
        None,
    )
    .expect("boot opens");

    let applied = Arc::new(AtomicBool::new(false));
    let applied_trigger = Arc::clone(&applied);

    let stats = bench_frames_until_settled(
        boot,
        Mode::Light,
        1.0,
        30,
        move |app| {
            let ok = app.chart_doc_mut().set_axis_row(
                0,
                &RowEdit {
                    channel: ShelfChannel::X,
                    row: TITLE_ROW,
                    value: SettingValue::Text("Updated axis title".to_string()),
                },
            );
            applied_trigger.store(ok, Ordering::SeqCst);
        },
        |app| app.chart_doc().has_unsaved_edit(),
    )
    .expect("synchronous axis row edit settles");

    assert!(
        applied.load(Ordering::SeqCst),
        "set_axis_row must accept the title edit"
    );
    assert_eq!(
        stats.frames_elapsed, 1,
        "synchronous axis edit settles on the trigger frame"
    );
    assert_eq!(stats.frame_durations.len(), 1);
    assert!(
        stats.main_thread_stall_ms > 0.0,
        "main_thread_stall_ms must be positive"
    );
    assert!(
        stats.settle_ms >= stats.main_thread_stall_ms,
        "settle_ms ({:.3}) must be >= main_thread_stall_ms ({:.3})",
        stats.settle_ms,
        stats.main_thread_stall_ms
    );
}

#[test]
fn worker_axis_row_edit_separates_main_thread_stall_from_worker_settle() {
    let dir = TempDir::new("worker-axis-row");
    let spec_path = write_multi_plot_fixture(&dir, 80_000);
    let boot = Boot::open(
        spec_path.to_str().expect("utf8 path"),
        Flow::default(),
        None,
    )
    .expect("boot opens");

    let applied = Arc::new(AtomicBool::new(false));
    let applied_trigger = Arc::clone(&applied);

    let stats = brightfield_shell::capture::bench_frames_until_settled_prepared(
        boot,
        Mode::Light,
        1.0,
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
                    value: SettingValue::Text("Updated worker axis title".to_string()),
                },
            );
            applied_trigger.store(ok, Ordering::SeqCst);
        },
        |app| !app.chart_doc().shelf_page_loading() && app.chart_doc().has_unsaved_edit(),
    )
    .expect("worker axis row edit settles");

    assert!(
        applied.load(Ordering::SeqCst),
        "set_axis_row must accept the title edit in worker mode"
    );
    assert!(
        stats.frames_elapsed >= 2,
        "worker-backed axis edit should span at least 2 frames (got {})",
        stats.frames_elapsed
    );
    assert_eq!(stats.frame_durations.len(), stats.frames_elapsed);
    assert!(
        stats.main_thread_stall_ms < stats.settle_ms,
        "worker-backed axis edit must separate main_thread_stall_ms ({:.3}) < settle_ms ({:.3})",
        stats.main_thread_stall_ms,
        stats.settle_ms
    );
}

#[test]
fn bench_focus_tile_switches_between_single_tile_and_all_tiles() {
    let dir = TempDir::new("focus-tile");
    let spec_path = write_multi_plot_fixture(&dir, 2_000);
    let spec_str = spec_path.to_str().expect("utf8 path");

    let boot_focus = Boot::open(spec_str, Flow::default(), None).expect("boot opens");
    let focus_stats = bench_frames_until_settled(
        boot_focus,
        Mode::Light,
        1.0,
        16,
        |app| {
            assert!(
                app.chart_doc_mut().bench_focus_tile(Some(0)),
                "focusing tile 0 should recompose"
            );
        },
        |app| {
            let plots = &app.chart_doc().composed.plots;
            plots.len() == 2 && plots[0].rect.width > 0.0 && plots[1].rect.width == 0.0
        },
    )
    .expect("focusing tile 0 persists across a rendered frame");
    assert_eq!(focus_stats.frames_elapsed, 1);
    assert!(focus_stats.main_thread_stall_ms > 0.0);

    let boot_return = Boot::open(spec_str, Flow::default(), None).expect("boot opens");
    let return_stats = brightfield_shell::capture::bench_frames_until_settled_prepared(
        boot_return,
        Mode::Light,
        1.0,
        16,
        |app| {
            assert!(app.chart_doc_mut().bench_focus_tile(Some(0)));
        },
        |app| {
            assert!(
                app.chart_doc_mut().bench_focus_tile(None),
                "returning to all tiles should recompose"
            );
        },
        |app| {
            let plots = &app.chart_doc().composed.plots;
            plots.len() == 2 && plots.iter().all(|p| p.rect.width > 0.0)
        },
    )
    .expect("returning to all tiles settles");
    assert_eq!(return_stats.frames_elapsed, 1);
    assert!(return_stats.main_thread_stall_ms > 0.0);
}

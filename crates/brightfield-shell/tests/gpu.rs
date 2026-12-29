//! The `gpu` suite: the tests that run one at a time. The gate runs it with
//! `cargo nextest run --test gpu --test-threads 1`, each test in a process of
//! its own; `cargo nextest run -p brightfield-shell --test gpu --test-threads 1
//! <file>::` runs one file's tests.
//!
//! These files render through a wgpu device, and at default threads their
//! tests contend for it: at brightfield 17ea980 on 2026-10-07,
//! `dashboard_baseline` failed 7 of its 19 tests in one run and 9 in another
//! on an 8-core machine at default threads, and passed the 19 on one thread.
//!
//! A new test file that opens a device belongs here. The sign that one was
//! left in `shell.rs` is a test that fails at default threads and passes when
//! run alone. A file no root names is not compiled; `cargo xtask ci --step
//! shell-test-suites` fails on one.

mod support;

// The files whose process asks Metal for a device, including through a child
// it spawns. That was measured, not read off the source: each file's test
// executable was run with a dyld interposer on `MTLCreateSystemDefaultDevice`
// and `MTLCopyAllDevices` that logs the call, and a file is listed when its
// log was non-empty.
mod automatic_sample;
mod axis_vocabulary_rows_past;
mod banded_bar_ink;
mod bar_orientation;
#[cfg(feature = "bench-hooks")]
mod bench_hooks;
mod binned_histogram;
mod clip;
mod close_question_baseline;
mod colour_literals;
mod column_explorer_baseline;
mod column_header_type;
mod committed_selection_ink;
mod dark_appearance;
mod dark_mark_ink;
mod dashboard_baseline;
mod data_grid;
mod decimal_column;
mod editor_snapshot;
mod exit_after_first_frame;
mod front_door;
mod gallery_gate;
mod ghosted_histogram;
mod graph_fit_baseline;
mod grouped_histogram;
mod grouped_histogram_shares;
mod keyed_canvas;
mod legend_baseline;
mod legend_below_baseline;
mod legend_channels_baseline;
mod legend_short_chart;
mod log_binned_histogram;
mod motion_preset_preview;
mod navigation_extent;
mod navigator_spine;
mod normalised_stack_highlight;
mod online_retail_count_share;
mod outline_list;
mod pane_reflow;
mod part_of_whole_histogram;
mod point_map_baseline;
mod protocol_canvas_motion_gpu;
mod protocol_degrade_channel;
mod protocol_frame_crop;
mod ranked_category_bars;
mod report_view;
mod sampled_export;
mod scatter_kind;
mod scripted_open;
mod shelf_band;
mod shelf_band_window;
mod shelf_edit;
mod shelf_fallback;
mod shot_size;
mod snapshot;
mod sorted_bar_ink;
mod specialist_marks_baseline;
mod split_charts;
mod step_pane_baseline;
mod surfaces;
mod two_tones;
mod versions_panel;
mod versions_step_back;
mod workflow_graph_baseline;

// Opens no device and is here anyway. Two of its tests write the California
// Housing start's data file into one folder, `target/tmp/region_gate/config`,
// and the staging file that write renames from was once named by process id
// alone, so two tests at once shared it and the second rename found no file.
// `starts::write_fetched` now names the staging file per write, which removes
// that collision; the file stays here until a run at default threads shows it
// can leave.
mod region_gate;

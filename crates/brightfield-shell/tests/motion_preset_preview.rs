//! End-to-end verification of the candidate surface and motion preset in
//! Brightfield: live brush rolling counts, tabular width stability, reduced
//! motion snapping, and zero idle repaints once transitions settle.

use std::time::Duration;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_protocol::layout::Flow;
use brightfield_shell::appearance::Appearance;
use brightfield_shell::capture::{bench_frames_with_clock, BenchFrameConfig, BenchFrameSample};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp, COUNT_STATUS_ID, STATUS_LEAD_ID};
use brightfield_sql::ir::ScalarValue;
use meridian_egui::PreviewPreset;

use crate::support::harness::{command, example, press};

const SCALE: f32 = 1.0;
const SIZE: (f32, f32) = (1280.0, 800.0);

fn open_ghost_histogram() -> Boot {
    let path = example("rect-bin-count-ghost.yaml");
    Boot::open(
        path.to_str().expect("UTF-8 example path"),
        Flow::default(),
        None,
    )
    .expect("boot rect-bin-count-ghost example")
}

fn brush_selection_and_contributor(
    app: &MeridianApp,
) -> (String, brightfield_spec::analysis::ComponentPath) {
    let gesture = app.chart_doc().composed.plots[0]
        .gestures
        .first()
        .expect("ghost histogram scatter plot has a brush gesture");
    (gesture.selection.clone(), gesture.contributor.clone())
}

fn parse_displayed_selected(words: &str) -> Option<u64> {
    let head = words.split_whitespace().next()?;
    head.replace(',', "").parse().ok()
}

/// Assert that an idle frame requests no immediate animation repaint and carries
/// no repaint timer beyond the file watcher's own `WATCH_POLL` cadence (or
/// `Duration::MAX` when no file watch is armed).
fn assert_no_animation_repaint(sample: BenchFrameSample, has_watch: bool, context: &str) {
    assert!(
        !sample.wants_immediate_repaint,
        "{context}: must not request an immediate repaint"
    );
    if has_watch {
        // Disk-backed specs schedule only the file watcher poll (~300 ms minus
        // egui's one-frame adjustment, always >= 200 ms), never a 16 ms or 0 ms
        // animation frame.
        assert!(
            sample.repaint_delay >= Duration::from_millis(200),
            "{context}: unexpected short repaint_delay {:?} (expected >= 200 ms file-watch cadence or Duration::MAX)",
            sample.repaint_delay
        );
    } else {
        assert_eq!(
            sample.repaint_delay,
            Duration::MAX,
            "{context}: unwatched document must leave repaint_delay at Duration::MAX"
        );
    }
}

#[test]
fn live_brush_and_rolling_counts_settle_to_zero_idle_repaints() {
    // 0..=3: initial warm-up / layout settle (t = 0.00, 0.05, 0.10, 0.15)
    // 4: apply interval brush temp in [6.0, 15.0] -> 10 of 36 rows (t = 0.50)
    // 5..=7: mid-transition frames inside 320 ms (t = 0.56, 0.62, 0.70)
    // 8: final transition frame landing on exact 10 of 36 rows (t = 0.86, elapsed = 360 ms > 320 ms)
    // 9..=19: 5.0-second idle rest window (t = 1.00 ..= 6.00, 0.5 s steps)
    // 20: clear brush -> 36 rows (t = 6.50)
    // 21..=23: mid-transition return frames (t = 6.56, 6.62, 6.70)
    // 24: final return frame landing on exact 36 rows (t = 6.86)
    // 25..=35: second 5.0-second idle rest window (t = 7.00 ..= 12.00)
    let times: [f64; 36] = [
        0.00, 0.05, 0.10, 0.15, 0.50, 0.56, 0.62, 0.70, 0.86, 1.00, 1.50, 2.00, 2.50, 3.00, 3.50,
        4.00, 4.50, 5.00, 5.50, 6.00, 6.50, 6.56, 6.62, 6.70, 6.86, 7.00, 7.50, 8.00, 8.50, 9.00,
        9.50, 10.00, 10.50, 11.00, 11.50, 12.00,
    ];

    let mut target_binding = None;
    let mut has_watch = false;
    let mut observed_displayed: Vec<Option<String>> = Vec::new();
    let mut observed_exact: Vec<Option<String>> = Vec::new();
    let mut observed_count_rects: Vec<Option<egui::Rect>> = Vec::new();
    let mut observed_lead_rects: Vec<Option<egui::Rect>> = Vec::new();
    let mut observed_samples: Vec<BenchFrameSample> = Vec::new();

    let samples = bench_frames_with_clock(
        BenchFrameConfig {
            boot: open_ghost_histogram(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: times.len(),
        },
        |app| {
            app.set_motion_preset(PreviewPreset::Candidate);
            app.set_reduced_motion_override(Some(false));
            has_watch = app.chart_doc().watch.has_watches();
        },
        |i| Some(times[i]),
        |app, i| match i {
            4 => {
                let (selection, contributor) = brush_selection_and_contributor(app);
                target_binding = Some((selection.clone(), contributor.clone()));
                let applied = app.chart_doc_mut().apply_interaction(Interaction::Select {
                    name: selection,
                    contributor,
                    predicate: SqlPredicate::Interval {
                        column: "temp".to_string(),
                        lo: ScalarValue::Float(6.0),
                        hi: ScalarValue::Float(15.0),
                        meta: None,
                    },
                });
                assert!(
                    applied,
                    "brush interval must apply to ghost histogram document"
                );
            }
            20 => {
                let (selection, contributor) =
                    target_binding.clone().expect("binding recorded at frame 4");
                let cleared = app
                    .chart_doc_mut()
                    .apply_interaction(Interaction::ClearSelect {
                        name: selection,
                        contributor,
                    });
                assert!(cleared, "clearing the brush must apply");
            }
            _ => {}
        },
        |_, _| Vec::new(),
        |app, _, sample| {
            observed_displayed.push(app.displayed_status_count_words().map(str::to_owned));
            observed_exact.push(app.status_count_words());
            observed_count_rects.push(
                app.rail()
                    .rects
                    .iter()
                    .find(|(id, _)| *id == COUNT_STATUS_ID)
                    .map(|(_, r)| *r),
            );
            observed_lead_rects.push(
                app.rail()
                    .rects
                    .iter()
                    .find(|(id, _)| *id == STATUS_LEAD_ID)
                    .map(|(_, r)| *r),
            );
            observed_samples.push(*sample);
        },
    )
    .expect("headless GPU bench loop");

    assert_eq!(samples.len(), times.len());

    // Initial rest frame after warm-up settles with exact total and zero animation repaints.
    assert_eq!(observed_exact[3].as_deref(), Some("36 rows"));
    assert_eq!(observed_displayed[3].as_deref(), Some("36 rows"));
    assert_no_animation_repaint(observed_samples[3], has_watch, "initial rest frame");

    // Next-frame brush acknowledgement: exact count updates immediately on frame 4,
    // while rolling transition requests repaints during the 320 ms window.
    assert_eq!(observed_exact[4].as_deref(), Some("10 of 36 rows"));
    assert!(
        observed_samples[4].wants_immediate_repaint,
        "rolling count transition should animate while t < 320 ms"
    );

    let mid_brush_values: Vec<u64> = (5..=7)
        .filter_map(|i| {
            observed_displayed[i]
                .as_deref()
                .and_then(parse_displayed_selected)
        })
        .collect();
    assert!(
        mid_brush_values.iter().any(|&n| n > 10 && n < 36),
        "expected an intermediate rolling count strictly between 10 and 36, saw {:?}",
        &observed_displayed[4..=8]
    );

    // Tabular numeral stability: every two-digit "XX of 36 rows" frame across
    // mid-transition and settled state holds identical width in monospace so
    // adjacent status entries never jitter horizontally.
    let two_digit_widths: Vec<f32> = (5..=8)
        .filter(|&i| {
            observed_displayed[i]
                .as_deref()
                .and_then(parse_displayed_selected)
                .is_some_and(|n| (10..100).contains(&n))
        })
        .filter_map(|i| observed_count_rects[i].map(|r| r.width()))
        .collect();
    assert!(
        two_digit_widths.len() >= 2,
        "expected at least two two-digit count frames to compare tabular width, saw {:?}",
        &observed_displayed[5..=8]
    );
    for w in &two_digit_widths[1..] {
        assert!(
            (*w - two_digit_widths[0]).abs() < 0.01,
            "tabular count width shifted across digits: {two_digit_widths:?}"
        );
    }

    // Settled brushed frame (t = 0.86, elapsed 360 ms > 320 ms) lands on exact
    // count, and the full 5.0-second rest window (t = 1.00 ..= 6.00) requests
    // zero animation repaints.
    assert_eq!(observed_displayed[8].as_deref(), Some("10 of 36 rows"));
    for i in 9..=19 {
        assert_no_animation_repaint(
            observed_samples[i],
            has_watch,
            &format!("post-brush idle frame {i} (t={})", times[i]),
        );
    }

    // Clearing the brush rolls smoothly back toward 36 rows and settles to zero
    // animation repaints across the second 5.0-second rest window (t = 7.00 ..= 12.00).
    assert_eq!(observed_exact[20].as_deref(), Some("36 rows"));
    assert!(
        observed_samples[20].wants_immediate_repaint,
        "clearing brush should animate rolling return when motion is on"
    );
    let mid_clear_values: Vec<u64> = (21..=23)
        .filter_map(|i| {
            observed_displayed[i]
                .as_deref()
                .and_then(parse_displayed_selected)
        })
        .collect();
    assert!(
        mid_clear_values.iter().any(|&n| n > 10 && n < 36),
        "expected an intermediate rolling return count between 10 and 36, saw {:?}",
        &observed_displayed[20..=24]
    );
    assert_eq!(observed_displayed[24].as_deref(), Some("36 rows"));
    for i in 25..=35 {
        assert_no_animation_repaint(
            observed_samples[i],
            has_watch,
            &format!("post-clear idle frame {i} (t={})", times[i]),
        );
    }
    assert!(
        observed_lead_rects[8].is_some(),
        "status-lead must stay visible beside the count entry"
    );
}

#[test]
fn reduced_motion_snaps_brush_counts_with_zero_animation_repaints() {
    let times = [0.00, 0.05, 0.10, 0.15, 0.50, 0.56, 1.00, 1.06, 2.00];
    let mut target_binding = None;
    let mut has_watch = false;
    let mut displayed = Vec::new();
    let mut samples_seen = Vec::new();

    bench_frames_with_clock(
        BenchFrameConfig {
            boot: open_ghost_histogram(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: times.len(),
        },
        |app| {
            app.set_motion_preset(PreviewPreset::Candidate);
            app.set_reduced_motion_override(Some(true));
            has_watch = app.chart_doc().watch.has_watches();
        },
        |i| Some(times[i]),
        |app, i| match i {
            4 => {
                let (selection, contributor) = brush_selection_and_contributor(app);
                target_binding = Some((selection.clone(), contributor.clone()));
                assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
                    name: selection,
                    contributor,
                    predicate: SqlPredicate::Interval {
                        column: "temp".to_string(),
                        lo: ScalarValue::Float(6.0),
                        hi: ScalarValue::Float(15.0),
                        meta: None,
                    },
                }));
            }
            6 => {
                let (selection, contributor) =
                    target_binding.clone().expect("binding recorded at frame 4");
                assert!(app
                    .chart_doc_mut()
                    .apply_interaction(Interaction::ClearSelect {
                        name: selection,
                        contributor,
                    }));
            }
            _ => {}
        },
        |_, _| Vec::new(),
        |app, _, sample| {
            displayed.push(app.displayed_status_count_words().map(str::to_owned));
            samples_seen.push(*sample);
        },
    )
    .expect("reduced-motion brush loop");

    // Immediate snap on frame 4 (brush) and frame 6 (clear) with zero animation repaints.
    assert_eq!(displayed[4].as_deref(), Some("10 of 36 rows"));
    assert_eq!(displayed[6].as_deref(), Some("36 rows"));
    for (i, sample) in samples_seen.iter().enumerate().skip(3) {
        assert_no_animation_repaint(*sample, has_watch, &format!("reduced-motion frame {i}"));
    }
}

#[test]
fn preferences_segmented_and_chrome_settle_to_zero_idle_repaints() {
    // Open Preferences, switch Appearance segmented control Light -> Dark -> Light,
    // close Preferences, let transitions settle, then verify 5.0 seconds at rest
    // with an unwatched front-door boot (strict repaint_delay == Duration::MAX).
    let times: [f64; 24] = [
        0.00, 0.05, // warm-up
        0.20, 0.30, 0.45, // open Preferences + modal fade settle
        0.60, 0.68, 0.76, 0.90, // Appearance -> Dark (segmented glide + theme swap)
        1.10, 1.18, 1.26, 1.40, // Appearance -> Light
        1.60, 1.80, // Escape closes Preferences
        2.00, 2.50, 3.00, 3.50, 4.00, 4.50, 5.00, 6.00, 7.00, // 5 s idle rest
    ];

    let mut samples_seen = Vec::new();
    let mut modes_seen = Vec::new();
    let mut has_watch = false;

    bench_frames_with_clock(
        BenchFrameConfig {
            boot: Boot::empty(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: times.len(),
        },
        |app| {
            app.set_motion_preset(PreviewPreset::Candidate);
            app.set_reduced_motion_override(Some(false));
            has_watch = app.chart_doc().watch.has_watches();
        },
        |i| Some(times[i]),
        |app, i| match i {
            5 => app.set_appearance(Appearance::Dark),
            9 => app.set_appearance(Appearance::Light),
            _ => {}
        },
        |_, i| match i {
            2 => vec![press(egui::Key::Comma, command())],
            13 => vec![press(egui::Key::Escape, egui::Modifiers::NONE)],
            _ => Vec::new(),
        },
        |app, _, sample| {
            modes_seen.push(app.mode());
            samples_seen.push(*sample);
        },
    )
    .expect("preferences segmented idle check");

    assert!(!has_watch, "empty boot has no file watch armed");
    assert_eq!(modes_seen[6], Mode::Dark, "Appearance switched to Dark");
    assert_eq!(modes_seen[10], Mode::Light, "Appearance returned to Light");

    for i in 15..times.len() {
        assert_no_animation_repaint(
            samples_seen[i],
            false,
            &format!("post-preferences idle frame {i} (t={})", times[i]),
        );
    }
}

#[test]
fn rolling_count_snaps_without_carryover_on_document_swap() {
    let times = [0.00, 0.05, 0.50, 0.56, 0.62, 0.70];
    let mut displayed = Vec::new();
    let mut exact = Vec::new();

    bench_frames_with_clock(
        BenchFrameConfig {
            boot: open_ghost_histogram(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: times.len(),
        },
        |app| {
            app.set_motion_preset(PreviewPreset::Candidate);
            app.set_reduced_motion_override(Some(false));
        },
        |i| Some(times[i]),
        |app, i| match i {
            2 => {
                let (selection, contributor) = brush_selection_and_contributor(app);
                assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
                    name: selection,
                    contributor,
                    predicate: SqlPredicate::Interval {
                        column: "temp".to_string(),
                        lo: ScalarValue::Float(6.0),
                        hi: ScalarValue::Float(15.0),
                        meta: None,
                    },
                }));
            }
            4 => {
                // Swap to a fresh chart with the same total row count mid-transition;
                // the epoch increment must snap immediately instead of rolling from
                // the prior document's brushed count.
                let spec_path = example("rect-bin-count-ghost.yaml");
                let (_, fresh) = brightfield_shell::pipeline::live_spec(
                    spec_path.to_str().expect("UTF-8 example path"),
                )
                .expect("compose fresh ghost histogram");
                app.open_chart(fresh);
            }
            _ => {}
        },
        |_, _| Vec::new(),
        |app, _, _| {
            displayed.push(app.displayed_status_count_words().map(str::to_owned));
            exact.push(app.status_count_words());
        },
    )
    .expect("document swap snap check");

    assert_eq!(
        displayed[4], exact[4],
        "document swap must snap immediately to the new document's exact count"
    );
    assert_eq!(displayed[4].as_deref(), Some("36 rows"));
}

#[test]
fn re_enabling_motion_after_reduced_motion_brush_clear_does_not_replay_stale_count() {
    // Brush from 36 to 10 rows with motion on, enable reduced motion, clear the
    // brush to 36 rows, then re-enable motion: the epoch reset on MotionSettings
    // transitions must prevent replaying a stale 10 -> 36 roll.
    let times = [
        0.00, 0.05, 0.10, 0.15, 0.50, 0.90, 1.00, 1.10, 1.20, 1.30, 1.40, 1.50,
    ];
    let mut binding = None;
    let mut has_watch = false;
    let mut displayed = Vec::new();
    let mut samples_seen = Vec::new();

    bench_frames_with_clock(
        BenchFrameConfig {
            boot: open_ghost_histogram(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: times.len(),
        },
        |app| {
            app.set_motion_preset(PreviewPreset::Candidate);
            app.set_reduced_motion_override(Some(false));
            has_watch = app.chart_doc().watch.has_watches();
        },
        |i| Some(times[i]),
        |app, i| match i {
            4 => {
                let (selection, contributor) = brush_selection_and_contributor(app);
                binding = Some((selection.clone(), contributor.clone()));
                assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
                    name: selection,
                    contributor,
                    predicate: SqlPredicate::Interval {
                        column: "temp".to_string(),
                        lo: ScalarValue::Float(6.0),
                        hi: ScalarValue::Float(15.0),
                        meta: None,
                    },
                }));
            }
            7 => {
                app.set_reduced_motion_override(Some(true));
            }
            8 => {
                let (selection, contributor) =
                    binding.clone().expect("binding recorded at frame 4");
                assert!(app
                    .chart_doc_mut()
                    .apply_interaction(Interaction::ClearSelect {
                        name: selection,
                        contributor,
                    }));
            }
            10 => {
                app.set_reduced_motion_override(Some(false));
            }
            _ => {}
        },
        |_, _| Vec::new(),
        |app, _, sample| {
            displayed.push(app.displayed_status_count_words().map(str::to_owned));
            samples_seen.push(*sample);
        },
    )
    .expect("motion toggle snap check");

    assert_eq!(displayed[6].as_deref(), Some("10 of 36 rows"));
    assert_eq!(displayed[8].as_deref(), Some("36 rows"));
    // Re-enabling motion at frame 10 must keep "36 rows" immediately with zero
    // animation repaints (never rolling back through 10 -> 36).
    assert_eq!(displayed[10].as_deref(), Some("36 rows"));
    assert_eq!(displayed[11].as_deref(), Some("36 rows"));
    assert_no_animation_repaint(samples_seen[10], has_watch, "re-enabled motion frame 10");
    assert_no_animation_repaint(samples_seen[11], has_watch, "re-enabled motion frame 11");
}

#[derive(Debug, Clone, Copy)]
struct FrameSummary {
    p50_ms: f64,
    p95_ms: f64,
    max_ms: f64,
    idle_animation_repaints: usize,
}

fn summarize_frames(durations: &[Duration], idle_animation_repaints: usize) -> FrameSummary {
    let mut ms: Vec<f64> = durations.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    let rank = |q: f64| {
        let idx = ((q * ms.len() as f64).ceil() as usize)
            .saturating_sub(1)
            .min(ms.len() - 1);
        ms[idx]
    };
    FrameSummary {
        p50_ms: rank(0.50),
        p95_ms: rank(0.95),
        max_ms: *ms.last().expect("non-empty durations"),
        idle_animation_repaints,
    }
}

fn measure_brush_sweep(
    preset: PreviewPreset,
    reduced_motion: bool,
) -> (FrameSummary, FrameSummary, usize) {
    // 5 warm-up frames, 30 distinct live-brush frames (16.67 ms apart),
    // 3 settle frames past 320 ms, then 11 idle frames spanning 5.0 seconds.
    const WARMUP: usize = 5;
    const BRUSH_FRAMES: usize = 30;
    const SETTLE_FRAMES: usize = 3;
    const IDLE_FRAMES: usize = 11;
    let total_frames = WARMUP + BRUSH_FRAMES + SETTLE_FRAMES + IDLE_FRAMES;

    let mut binding = None;
    let mut applied_count = 0usize;
    let mut brush_durations = Vec::with_capacity(BRUSH_FRAMES);
    let mut idle_durations = Vec::with_capacity(IDLE_FRAMES);
    let mut idle_animation_repaints = 0usize;

    bench_frames_with_clock(
        BenchFrameConfig {
            boot: open_ghost_histogram(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: total_frames,
        },
        |app| {
            app.set_motion_preset(preset);
            app.set_reduced_motion_override(Some(reduced_motion));
        },
        |i| {
            if i < WARMUP + BRUSH_FRAMES {
                Some(i as f64 * (1.0 / 60.0))
            } else if i < WARMUP + BRUSH_FRAMES + SETTLE_FRAMES {
                let s = i - (WARMUP + BRUSH_FRAMES);
                Some((WARMUP + BRUSH_FRAMES) as f64 * (1.0 / 60.0) + 0.18 * (s + 1) as f64)
            } else {
                let k = i - (WARMUP + BRUSH_FRAMES + SETTLE_FRAMES);
                Some(2.0 + k as f64 * 0.5)
            }
        },
        |app, i| {
            if (WARMUP..WARMUP + BRUSH_FRAMES).contains(&i) {
                let step = i - WARMUP;
                let (selection, contributor) = binding
                    .get_or_insert_with(|| brush_selection_and_contributor(app))
                    .clone();
                let lo = 2.0 + (step % 10) as f64;
                let hi = lo + 8.0 + (step % 5) as f64;
                if app.chart_doc_mut().apply_interaction(Interaction::Select {
                    name: selection,
                    contributor,
                    predicate: SqlPredicate::Interval {
                        column: "temp".to_string(),
                        lo: ScalarValue::Float(lo),
                        hi: ScalarValue::Float(hi),
                        meta: None,
                    },
                }) {
                    applied_count += 1;
                }
            }
        },
        |_, _| Vec::new(),
        |_, i, sample| {
            if (WARMUP..WARMUP + BRUSH_FRAMES).contains(&i) {
                brush_durations.push(sample.duration);
            } else if i >= WARMUP + BRUSH_FRAMES + SETTLE_FRAMES {
                idle_durations.push(sample.duration);
                if sample.wants_immediate_repaint
                    || sample.repaint_delay < Duration::from_millis(200)
                {
                    idle_animation_repaints += 1;
                }
            }
        },
    )
    .expect("brush sweep");

    (
        summarize_frames(&brush_durations, 0),
        summarize_frames(&idle_durations, idle_animation_repaints),
        applied_count,
    )
}

fn measure_steady_and_segmented(
    preset: PreviewPreset,
    reduced_motion: bool,
) -> (FrameSummary, FrameSummary, usize) {
    // 5 warm-up, 30 steady frames, 12 Preferences segmented switch frames,
    // 3 settle frames, then 11 idle frames spanning 5.0 seconds.
    const WARMUP: usize = 5;
    const STEADY: usize = 30;
    const TRANSITION: usize = 12;
    const SETTLE: usize = 3;
    const IDLE: usize = 11;
    let total_frames = WARMUP + STEADY + TRANSITION + SETTLE + IDLE;

    let mut steady_durations = Vec::with_capacity(STEADY);
    let mut transition_durations = Vec::with_capacity(TRANSITION);
    let mut idle_repaints = 0usize;

    bench_frames_with_clock(
        BenchFrameConfig {
            boot: Boot::empty(),
            mode: Mode::Light,
            scale: SCALE,
            size: SIZE,
            frames: total_frames,
        },
        |app| {
            app.set_motion_preset(preset);
            app.set_reduced_motion_override(Some(reduced_motion));
        },
        |i| {
            if i < WARMUP + STEADY + TRANSITION {
                Some(i as f64 * (1.0 / 60.0))
            } else if i < WARMUP + STEADY + TRANSITION + SETTLE {
                let s = i - (WARMUP + STEADY + TRANSITION);
                Some(1.0 + 0.25 * (s + 1) as f64)
            } else {
                let k = i - (WARMUP + STEADY + TRANSITION + SETTLE);
                Some(2.5 + k as f64 * 0.5)
            }
        },
        |app, i| {
            if i == WARMUP + STEADY + 2 {
                app.set_appearance(Appearance::Dark);
            } else if i == WARMUP + STEADY + 7 {
                app.set_appearance(Appearance::Light);
            }
        },
        |_, i| {
            if i == WARMUP + STEADY {
                vec![press(egui::Key::Comma, command())]
            } else if i == WARMUP + STEADY + TRANSITION - 1 {
                vec![press(egui::Key::Escape, egui::Modifiers::NONE)]
            } else {
                Vec::new()
            }
        },
        |_, i, sample| {
            if (WARMUP..WARMUP + STEADY).contains(&i) {
                steady_durations.push(sample.duration);
            } else if (WARMUP + STEADY..WARMUP + STEADY + TRANSITION).contains(&i) {
                transition_durations.push(sample.duration);
            } else if i >= WARMUP + STEADY + TRANSITION + SETTLE
                && (sample.wants_immediate_repaint || sample.repaint_delay != Duration::MAX)
            {
                idle_repaints += 1;
            }
        },
    )
    .expect("steady and segmented sweep");

    (
        summarize_frames(&steady_durations, 0),
        summarize_frames(&transition_durations, idle_repaints),
        idle_repaints,
    )
}

#[test]
fn beat_02_and_beat_05_frame_budget_comparison() {
    let (cur_brush, cur_brush_idle, cur_applied) =
        measure_brush_sweep(PreviewPreset::Current, false);
    let (cand_brush, cand_brush_idle, cand_applied) =
        measure_brush_sweep(PreviewPreset::Candidate, false);
    let (red_brush, red_brush_idle, red_applied) =
        measure_brush_sweep(PreviewPreset::Candidate, true);

    let (cur_steady, cur_seg, cur_seg_idle) =
        measure_steady_and_segmented(PreviewPreset::Current, false);
    let (cand_steady, cand_seg, cand_seg_idle) =
        measure_steady_and_segmented(PreviewPreset::Candidate, false);
    let (red_steady, red_seg, red_seg_idle) =
        measure_steady_and_segmented(PreviewPreset::Candidate, true);

    assert_eq!(cur_applied, 30);
    assert_eq!(cand_applied, 30);
    assert_eq!(red_applied, 30);
    assert_eq!(cur_brush_idle.idle_animation_repaints, 0);
    assert_eq!(cand_brush_idle.idle_animation_repaints, 0);
    assert_eq!(red_brush_idle.idle_animation_repaints, 0);
    assert_eq!(cur_seg_idle, 0);
    assert_eq!(cand_seg_idle, 0);
    assert_eq!(red_seg_idle, 0);

    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    eprintln!(
        "MOTION_PREVIEW_METRICS profile={profile}\n\
         beat02_brush_current      p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat02_brush_candidate    p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat02_brush_reduced      p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat02_idle_candidate     p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat05_steady_current     p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat05_steady_candidate   p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat05_steady_reduced     p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat05_segmented_current  p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat05_segmented_cand     p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}\n\
         beat05_segmented_reduced  p50={:.3}ms p95={:.3}ms max={:.3}ms idle_repaints={}",
        cur_brush.p50_ms,
        cur_brush.p95_ms,
        cur_brush.max_ms,
        cur_brush_idle.idle_animation_repaints,
        cand_brush.p50_ms,
        cand_brush.p95_ms,
        cand_brush.max_ms,
        cand_brush_idle.idle_animation_repaints,
        red_brush.p50_ms,
        red_brush.p95_ms,
        red_brush.max_ms,
        red_brush_idle.idle_animation_repaints,
        cand_brush_idle.p50_ms,
        cand_brush_idle.p95_ms,
        cand_brush_idle.max_ms,
        cand_brush_idle.idle_animation_repaints,
        cur_steady.p50_ms,
        cur_steady.p95_ms,
        cur_steady.max_ms,
        cur_seg_idle,
        cand_steady.p50_ms,
        cand_steady.p95_ms,
        cand_steady.max_ms,
        cand_seg_idle,
        red_steady.p50_ms,
        red_steady.p95_ms,
        red_steady.max_ms,
        red_seg_idle,
        cur_seg.p50_ms,
        cur_seg.p95_ms,
        cur_seg.max_ms,
        cur_seg_idle,
        cand_seg.p50_ms,
        cand_seg.p95_ms,
        cand_seg.max_ms,
        cand_seg_idle,
        red_seg.p50_ms,
        red_seg.p95_ms,
        red_seg.max_ms,
        red_seg_idle,
    );
}

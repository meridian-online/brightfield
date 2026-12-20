//! **Non-blocking internal exploration, saved-asset close prompts, and unified
//! Step back.**
//!
//! 1. Switching tables, views, charts, dashboards, or reports inside an open
//!    window never raises a blocking Save modal; evicted uncommitted chart
//!    tweaks and drafts are preserved quietly in Versions history.
//! 2. Closing, quitting, or going Home from casual exploration of an unsaved
//!    dropped file does not prompt; prompts apply only when unsaved edits exist
//!    on an already-saved Protocol or saved chart/dashboard file.
//! 3. `Step back` (visible pane-header button and `⌥⌘Z`) peels off uncommitted
//!    exploratory moves in strict reverse order (chart tweaks, kept summary
//!    steps, sorts, filters), popping dashed pending draft marks from the thin
//!    spine without modifying the saved Protocol.

use std::path::PathBuf;
use std::time::Duration;

use crate::support::scenes;
use brightfield_protocol::chart_history::{HistoryKind, LocalHistory};
use brightfield_protocol::HistoryStore;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{SpineRole, ThinMarkKind};
use brightfield_shell::spine::SpineWidth;
use brightfield_shell::window::{Boot, CanvasHolds, Leaving, MeridianApp};
use brightfield_spec::layout::{PlotAxis, ScaleType};
use brightfield_workbench::channel::ShelfChannel;

const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";

/// Switching tables, charts, drafts, and reports inside the window never raises
/// a blocking Save modal and preserves evicted uncommitted chart edits in
/// Versions history.
#[test]
fn internal_view_and_node_switches_never_block_and_keep_evicted_tweaks_in_versions() {
    let history_root =
        scenes::scratch().join(format!("non-blocking-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);

    let mut win = scenes::two_tables("nonblock_internal", &[("charts/a.yaml", PLOT_OVER_PRICES)]);
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();

    let dir = win
        .app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("saved Protocol folder");
    let chart_file = dir.join("dashboards").join("prices.yaml");

    // 1. Make an uncommitted chart tweak on `prices`, then switch to `price_bands`.
    win.press("cmd-alt-c");
    if win.app.open_overlay() == Some("which-chart") {
        win.key(egui::Key::Enter);
        win.settle();
    }
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("Protocol source")
        .profiles
        .clone();
    assert!(
        win.app
            .chart_doc_mut()
            .keep_shelf_column(0, ShelfChannel::Colour, "beds", &profiles),
        "could not make an uncommitted chart tweak"
    );
    win.settle();
    assert!(win.app.has_unsaved_work());

    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "switching tables over an uncommitted chart tweak must not block"
    );
    assert!(win.app.close_question().is_none());
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(scenes::TWO_TABLES_BANDS)
    );
    let history = LocalHistory::at_root(history_root.clone());
    let chart_entries = history
        .entries_for_file(&chart_file)
        .expect("read Versions history");
    assert!(
        chart_entries.iter().any(|e| e.kind == HistoryKind::Unsaved),
        "evicted uncommitted chart tweak was not preserved in Versions history: {chart_entries:?}"
    );

    // 2. Return to `prices`, open a draft chart and pick a suggestion, then
    // switch directly to saved chart `a` without blocking.
    scenes::click_grid_under(&mut win, "prices");
    win.settle();
    win.press("cmd-alt-n");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    let draft_name = win.app.draft().expect("picked draft").name.clone();
    let draft_file = dir.join("charts").join(format!("{draft_name}.yaml"));

    win.expand_spine();
    let chart_a_rect = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "a")
        .expect("saved chart a row in spine")
        .rect;
    win.click(chart_a_rect.center());
    assert_eq!(
        win.app.open_overlay(),
        None,
        "switching from a picked draft to another chart must not block"
    );
    assert!(win.app.draft().is_none());
    let draft_entries = history
        .entries_for_file(&draft_file)
        .expect("read draft Versions history");
    assert!(
        draft_entries.iter().any(|e| e.kind == HistoryKind::Unsaved),
        "evicted uncommitted draft was not preserved in Versions history: {draft_entries:?}"
    );

    // 3. Tweak saved chart `a`, then switch directly to Grid and to the
    // table's dashboard without blocking.
    assert!(win
        .app
        .chart_doc_mut()
        .keep_shelf_column(0, ShelfChannel::Colour, "beds", &profiles));
    win.settle();
    assert!(win.app.has_unsaved_work());
    win.press("cmd-alt-g");
    assert_eq!(
        win.app.open_overlay(),
        None,
        "switching to Grid over an uncommitted chart tweak must not block"
    );
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::View { .. }));
    win.press("cmd-alt-c");
    if win.app.open_overlay() == Some("which-chart") {
        win.key(egui::Key::Enter);
        win.settle();
    }
    assert_eq!(
        win.app.open_overlay(),
        None,
        "switching back to the table's dashboard over uncommitted edits must not block"
    );
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
}

/// Casual exploration of an unsaved dropped file never prompts on window close,
/// quit, or going Home; prompts appear only once saved or when editing an
/// already-saved Protocol or standalone saved chart file.
#[test]
fn close_prompts_skip_unsaved_dropped_files_and_apply_to_saved_protocols_and_charts() {
    // 1. Raw single-file drop (`Boot::data_file`, no `arcform.yaml` on disk):
    //    close without prompting and leave no `arcform.yaml` in the folder.
    let drop_dir = scenes::scratch().join(format!("casual-boot-drop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&drop_dir);
    std::fs::create_dir_all(&drop_dir).expect("drop dir");
    let drop_csv = drop_dir.join("california_housing_sample.csv");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &drop_csv,
    )
    .expect("copy drop csv");
    let drop_boot = Boot::data_file(drop_csv.to_str().expect("utf-8 drop csv"))
        .expect("Boot::data_file opens raw csv");
    let mut dropped = scenes::Window::open_with_runner(drop_boot, None);
    dropped
        .app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 20".to_string()),
            order: None,
        });
    dropped.settle();
    assert!(dropped.app.has_unsaved_work());
    assert!(
        !dropped.app.ask_before_closing(),
        "unsaved dropped file must not prompt on close"
    );
    let ctx = dropped.ctx.clone();
    dropped.app.leave(&ctx, Leaving::Close);
    dropped.settle();
    assert_eq!(dropped.app.open_overlay(), None);
    assert!(dropped.app.front_door_is_live());
    assert!(
        !drop_dir.join("arcform.yaml").exists(),
        "closing a casual drop must not create arcform.yaml"
    );

    // 2. Raw single-file drop via `OpenRequest::Path(csv)`: casual exploration
    //    does not prompt on Close/Home until explicitly saved with ⌘S.
    let input_dir = scenes::scratch().join(format!("casual-open-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&input_dir);
    std::fs::create_dir_all(&input_dir).expect("input dir");
    let csv = input_dir.join("casual_open_drop.csv");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("copy housing csv");

    let mut opened = scenes::Window::open_with_runner(
        Boot::empty(),
        Some(brightfield_shell::run::Runner::at(env!(
            "CARGO_BIN_EXE_brightfield-shell"
        ))),
    );
    opened.open_path(&csv);
    opened
        .app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 25".to_string()),
            order: None,
        });
    opened.settle();
    assert!(opened.app.has_unsaved_work());
    assert!(
        !opened.app.ask_before_closing(),
        "raw file drop via OpenRequest::Path must not prompt on close before Save"
    );
    let ctx = opened.ctx.clone();
    opened.app.leave(&ctx, Leaving::Home);
    opened.settle();
    assert_eq!(opened.app.open_overlay(), None);
    assert!(opened.app.front_door_is_live());

    // 3. After an explicit Save (⌘S) commits work into the Protocol, further
    //    unsaved edits DO prompt on close.
    let mut saved_proto =
        scenes::data_file_of("saved_proto_close", "california_housing_sample.csv");
    saved_proto
        .app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 15".to_string()),
            order: None,
        });
    saved_proto.settle();
    saved_proto.press("cmd-s");
    assert!(
        !saved_proto.app.has_unsaved_work(),
        "⌘S did not save: {}",
        saved_proto.said()
    );
    saved_proto
        .app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 30".to_string()),
            order: None,
        });
    saved_proto.settle();
    assert!(
        saved_proto.app.ask_before_closing(),
        "unsaved edits on a saved Protocol must prompt on close"
    );
    assert_eq!(saved_proto.app.open_overlay(), Some("close-question"));

    // 4. Standalone saved chart YAML file with an unsaved edit prompts on close.
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/rect-bin-count-grouped-shares.yaml");
    let boot = Boot::open(
        spec.to_str().expect("utf-8 example path"),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .expect("open example chart yaml");
    let mut chart_app = MeridianApp::headless(boot, Mode::Light);
    let chart_ctx = egui::Context::default();
    let run_frame = |app: &mut MeridianApp| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            ..Default::default()
        };
        let _ = chart_ctx.run_ui(raw, |ui| app.draw(ui));
    };
    for _ in 0..3 {
        run_frame(&mut chart_app);
    }
    assert!(chart_app
        .chart_doc_mut()
        .set_plot_scale(0, PlotAxis::Y, ScaleType::Log));
    run_frame(&mut chart_app);
    assert!(
        chart_app.ask_before_closing(),
        "unsaved edit on a standalone saved chart file must prompt on close"
    );
    assert_eq!(chart_app.open_overlay(), Some("close-question"));
}

/// `Step back` (pane-header pill and `⌥⌘Z`) peels off uncommitted exploratory
/// moves in reverse order (chart tweak, kept summary step, sort, filter),
/// pops dashed pending marks from the thin spine, and never modifies the saved
/// Protocol file on disk.
#[test]
fn step_back_peels_exploratory_moves_in_reverse_via_button_and_shortcut_without_modifying_protocol()
{
    let mut win = scenes::two_tables("step_back_stack", &[]);
    let dir = win
        .app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("Protocol folder");
    let manifest_before =
        std::fs::read_to_string(dir.join("arcform.yaml")).expect("read arcform.yaml");

    // Start in Thin spine width so dashed pending draft marks are drawn and countable.
    for _ in 0..3 {
        if win.app.spine_width() == SpineWidth::Thin {
            break;
        }
        win.press("cmd-shift-b");
    }
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);

    let pending_marks = |win: &scenes::Window| -> usize {
        win.app
            .thin_marks()
            .iter()
            .filter(|m| m.kind == ThinMarkKind::Pending)
            .count()
    };

    // Clean state: no pending marks, no Step back pill, and ⌥⌘Z is refused.
    assert_eq!(pending_marks(&win), 0);
    assert!(win.app.step_back_drawn().is_none());
    win.press("cmd-alt-z");
    assert!(
        !win.answered.contains(&"step-back"),
        "step-back must be refused when nothing is pending"
    );

    // Move 1: grid filter (`where price > 10`).
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 10".to_string()),
            order: None,
        });
    win.settle();
    assert_eq!(pending_marks(&win), 1);
    let btn1 = win
        .app
        .step_back_drawn()
        .expect("Step back pill must show after filter");
    assert!(
        btn1.tooltip.contains("filter price > 10"),
        "unexpected tooltip: {}",
        btn1.tooltip
    );

    // Superseding the filter (`price > 20`) keeps the undo chain for Step back
    // while drawing a single pending filter mark naming the active clause.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 20".to_string()),
            order: None,
        });
    win.settle();
    assert_eq!(pending_marks(&win), 1);
    assert!(
        win.app
            .thin_marks()
            .iter()
            .any(|m| m.kind == ThinMarkKind::Pending && m.tooltip.contains("filter price > 20")),
        "pending filter mark must name the active filter"
    );
    win.press("cmd-alt-z");
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("price > 10")
    );
    assert_eq!(pending_marks(&win), 1);

    // Move 2: grid sort (`order by beds`).
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 10".to_string()),
            order: Some("beds".to_string()),
        });
    win.settle();
    assert_eq!(pending_marks(&win), 2);
    let btn2 = win
        .app
        .step_back_drawn()
        .expect("Step back pill must show after sort");
    assert!(
        btn2.tooltip.contains("sort beds"),
        "unexpected tooltip: {}",
        btn2.tooltip
    );

    // Move 3: kept SQL summary step (unrecorded).
    win.key(egui::Key::Space);
    win.type_text("select beds, count(*) as n from prices group by beds");
    assert!(
        win.app.finish_typed_reads(Duration::from_secs(60)),
        "typed summary SQL read did not finish: {}",
        win.said()
    );
    win.chord(egui::Modifiers::COMMAND, egui::Key::Enter);
    win.settle();
    assert_eq!(win.app.chart_doc().typed_steps().len(), 1);
    assert_eq!(
        pending_marks(&win),
        3,
        "thin spine should show 3 dashed pending marks (filter, sort, kept step)"
    );

    // Move 4: chart tweak on Chart view.
    win.press("cmd-alt-c");
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("Protocol source")
        .profiles
        .clone();
    assert!(win
        .app
        .chart_doc_mut()
        .keep_shelf_column(0, ShelfChannel::Colour, "beds", &profiles));
    win.settle();
    assert_eq!(
        pending_marks(&win),
        4,
        "thin spine should show 4 dashed pending marks after chart tweak"
    );
    let chart_btn = win
        .app
        .step_back_drawn()
        .expect("Step back pill must show in Chart header");

    // Peel Move 4 (chart tweak) by clicking the visible Step back button.
    win.click(chart_btn.rect.center());
    assert!(
        !win.app.chart_doc().has_unsaved_edit(),
        "clicking Step back must undo the chart tweak"
    );
    assert_eq!(pending_marks(&win), 3);

    // Peel Move 3 (kept summary step) via `⌥⌘Z`.
    win.press("cmd-alt-z");
    assert!(
        win.answered.contains(&"step-back"),
        "⌥⌘Z did not dispatch step-back"
    );
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "⌥⌘Z must discard the kept summary step"
    );
    assert_eq!(pending_marks(&win), 2);

    // Peel Move 2 (grid sort) via `⌥⌘Z`.
    win.press("cmd-alt-z");
    assert_eq!(win.app.chart_doc().grid_view().order.as_deref(), None);
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("price > 10")
    );
    assert_eq!(pending_marks(&win), 1);

    // Peel Move 1 (grid filter) by clicking the visible Step back button in Grid header.
    win.press("cmd-alt-g");
    let grid_btn = win
        .app
        .step_back_drawn()
        .expect("Step back pill must show in Grid header");
    win.click(grid_btn.rect.center());
    assert_eq!(win.app.chart_doc().grid_view().condition.as_deref(), None);
    assert!(!win.app.has_unsaved_work());
    assert_eq!(pending_marks(&win), 0);
    assert!(
        win.app.step_back_drawn().is_none(),
        "Step back pill must disappear once all exploratory moves are peeled"
    );

    // Saved Protocol on disk was not modified.
    let manifest_after =
        std::fs::read_to_string(dir.join("arcform.yaml")).expect("read arcform.yaml");
    assert_eq!(
        manifest_after, manifest_before,
        "Step back must not modify the saved Protocol on disk"
    );
}

/// If Versions history cannot record uncommitted edits (for example, when no
/// history store is configured), an internal table switch refuses cleanly with
/// a warning banner and leaves the edits held instead of dropping them.
#[test]
fn internal_switch_refuses_with_warning_when_versions_store_is_unavailable() {
    let mut win = scenes::two_tables(
        "nonblock_no_history",
        &[("charts/a.yaml", PLOT_OVER_PRICES)],
    );
    win.app.set_history(None);

    let prices = win
        .app
        .protocol_model()
        .node_of_step_table("prices")
        .cloned()
        .expect("prices node");

    // Make an uncommitted grid filter on `prices`.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 10".to_string()),
            order: None,
        });
    win.settle();
    assert!(win.app.has_unsaved_work());

    // Attempting to switch to `price_bands` with no Versions store refuses the
    // switch, raises a warning banner, and keeps the filter held on `prices`.
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "refusing an unkeepable switch does not open a blocking Save modal"
    );
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&prices),
        "window stays on prices when edits cannot be kept in Versions"
    );
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("price > 10"),
        "unsaved filter must remain held"
    );
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "expected refusal warning banner; got: {}",
        win.said()
    );
}

/// Plot-level edits (`edit_plot`: axis scale, attribute, regions switches) stay
/// on the Step back stack alongside earlier shelf tweaks, and editing a chart
/// over a moved table does not trap internal navigation when moving away.
#[test]
fn moved_table_plot_edit_switches_without_trapping_and_steps_back() {
    use brightfield_spec::layout::{PlotAxis, ScaleType};

    let history_root =
        scenes::scratch().join(format!("nonblock-moved-plot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);

    let mut win = scenes::two_tables(
        "nonblock_moved_plot",
        &[("charts/a.yaml", PLOT_OVER_PRICES)],
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    let dir = win
        .app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("saved Protocol folder");
    let prices = win
        .app
        .protocol_model()
        .node_of_step_table("prices")
        .cloned()
        .expect("prices node");
    let bands = win
        .app
        .protocol_model()
        .node_of_step_table("price_bands")
        .cloned()
        .expect("price_bands node");

    // 1. On `prices` chart, make a shelf tweak followed by a log-scale switch:
    //    both appear as pending marks, and Step back peels them in reverse
    //    order without losing the earlier shelf tweak.
    win.press("cmd-alt-c");
    if win.app.open_overlay() == Some("which-chart") {
        win.key(egui::Key::Enter);
        win.settle();
    }
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("Protocol source")
        .profiles
        .clone();
    assert!(
        win.app
            .chart_doc_mut()
            .keep_shelf_column(0, ShelfChannel::Colour, "beds", &profiles),
        "shelf tweak failed"
    );
    win.settle();
    assert!(
        win.app
            .chart_doc_mut()
            .set_plot_scale(0, PlotAxis::X, ScaleType::Log),
        "plot scale switch failed"
    );
    win.settle();
    assert_eq!(win.app.chart_doc().exploratory_moves().len(), 2);
    assert!(
        win.app.step_back_drawn().is_some(),
        "Step back pill must remain visible after plot scale edit"
    );

    // First Step back peels the log scale, keeping the earlier shelf tweak.
    win.press("cmd-alt-z");
    assert_eq!(win.app.chart_doc().exploratory_moves().len(), 1);
    assert!(win.app.has_unsaved_work());

    // Second Step back peels the earlier shelf tweak cleanly.
    win.press("cmd-alt-z");
    assert!(win.app.chart_doc().exploratory_moves().is_empty());
    assert!(!win.app.has_unsaved_work());

    // 2. Move to the second table (`price_bands`), verify `draft_text` stays
    //    `None` (so `park_moved_session` caches the live session), switch its
    //    generated dashboard's axis scale to log directly on the moved node,
    //    and navigate back to `prices`: must not get trapped and must keep the
    //    moved table's edit in Versions.
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert_eq!(
        win.app.chart_doc().draft_text,
        None,
        "ran moved table checkout must leave draft_text as None so TableSessions parks it"
    );
    let switched = win
        .app
        .chart_doc_mut()
        .set_plot_scale(0, PlotAxis::X, ScaleType::Log)
        || win
            .app
            .chart_doc_mut()
            .set_plot_scale(0, PlotAxis::Y, ScaleType::Log);
    assert!(switched, "could not switch axis scale on moved table chart");
    win.settle();
    assert!(win.app.has_unsaved_work());

    scenes::click_grid_under(&mut win, "prices");
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "moving off a moved table with a plot edit must not block"
    );
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&prices),
        "window must leave the moved table cleanly: {}",
        win.said()
    );
    let moved_version_path =
        brightfield_model::panel_capture::table_dashboard_file(&dir, "price_bands");
    let history = LocalHistory::at_root(history_root);
    let entries = history
        .entries_for_file(&moved_version_path)
        .expect("read moved table Versions");
    assert!(
        entries.iter().any(|e| e.kind == HistoryKind::Unsaved),
        "moved table edit was not kept in Versions at {moved_version_path:?}: {entries:?}"
    );

    // Returning to `price_bands` reloads cleanly from `entry.spec` rather than
    // reusing a dirty parked live dashboard whose log scale has no unsaved mark.
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert!(!win.app.has_unsaved_work());
    let has_log_scale = win.app.chart_doc().live_spec().is_some_and(|spec| {
        brightfield_spec::layout::collect_plot_nodes(spec)
            .into_iter()
            .any(|(_, node)| {
                node.attributes
                    .values()
                    .any(|v| format!("{v:?}").to_lowercase().contains("log"))
            })
    });
    assert!(
        !has_log_scale,
        "revisiting a moved table after leaving unsaved edits must not show a stale parked log scale"
    );
}

/// Explicitly clicking an unrun node while holding unsaved chart edits and a
/// Protocol run is in flight lands on that node once the run completes, keeping
/// the previous table's edits in Versions history.
#[test]
fn explicit_click_on_unrun_node_over_unsaved_edits_completes_when_run_lands() {
    use std::time::{Duration, Instant};

    let history_root = scenes::scratch().join(format!("nonblock-unrun-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);

    let input_dir = scenes::scratch().join(format!("nonblock-unrun-csv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&input_dir);
    std::fs::create_dir_all(&input_dir).expect("input dir");
    let csv = input_dir.join("prices_run.csv");
    std::fs::write(&csv, "price,beds\n10,1\n20,2\n30,3\n").expect("write csv");
    let mut win = scenes::Window::open(
        Boot::data_file(&csv.to_string_lossy()).expect("boot non-geo data file"),
    );
    // Give the spine enough vertical room that the saved filter step's grid
    // row stays visible above the opened console.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1400.0));
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    let (root_name, chart_file) = {
        let source = win.app.protocol_model().source().expect("Protocol source");
        (source.name.clone(), source.chart_file())
    };

    // Record a real filter step with ⌘S so the Protocol has a second, unrun
    // step table (`prices_run_filtered_by_price`).
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 10".to_string()),
            order: None,
        });
    win.settle();
    win.press("cmd-s");
    assert!(
        !win.app.has_unsaved_work(),
        "⌘S did not save filter step: {}",
        win.said()
    );
    let filter_label = win
        .app
        .protocol_model()
        .spine_with_joins()
        .rows
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label.contains("_filtered_"))
        .map(|r| r.label.clone())
        .expect("saved filter asset in spine");
    let filter_node = win
        .app
        .protocol_model()
        .node_of_step_table(&filter_label)
        .cloned()
        .expect("filter node");

    // Return to the root table, start a Protocol run, then make an unsaved
    // chart tweak while the run is in flight and explicitly click the unrun
    // filter table.
    scenes::click_grid_under(&mut win, &root_name);
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    assert!(win.app.run_protocol(&win.ctx), "Protocol run did not start");
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("Protocol source")
        .profiles
        .clone();
    assert!(
        win.app
            .chart_doc_mut()
            .keep_shelf_column(0, ShelfChannel::Colour, "beds", &profiles),
        "shelf tweak failed"
    );
    assert!(win.app.has_unsaved_work());
    // Let the pending draft row settle into the spine before reading the row's
    // coordinates for the click below.
    win.settle();

    scenes::click_grid_under(&mut win, &filter_label);
    assert_eq!(win.app.open_overlay(), None);

    let deadline = Instant::now() + Duration::from_secs(30);
    while win.app.run_outstanding() || win.app.protocol_model().table() != Some(&filter_node) {
        assert!(
            Instant::now() < deadline,
            "canvas did not land on {filter_label} after run: table={:?}, canvas={:?}, run_out={}, unsaved={}, said={}",
            win.app.protocol_model().table(),
            win.app.canvas_holds(),
            win.app.run_outstanding(),
            win.app.has_unsaved_work(),
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(vec![Vec::new()]);
    }
    assert_eq!(win.app.protocol_model().table(), Some(&filter_node));
    let history = LocalHistory::at_root(history_root);
    let entries = history
        .entries_for_file(&chart_file)
        .expect("read root chart Versions");
    assert!(
        entries.iter().any(|e| e.kind == HistoryKind::Unsaved),
        "unsaved chart tweak on root table was not preserved in Versions: {entries:?}"
    );
}

/// Leaving an unpicked draft that stands over an unrecorded grid order via
/// `OpenReport` drops the draft and leaves the grid order live on the chart put
/// back: it is the table's work, which the draft's swap carries, so no
/// version is recorded for it.
#[test]
fn untouched_draft_with_grid_order_keeps_it_live_on_open_report() {
    let history_root =
        scenes::scratch().join(format!("nonblock-untouched-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);

    let input_dir = scenes::scratch().join(format!(
        "nonblock-untouched-report-csv-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&input_dir);
    std::fs::create_dir_all(&input_dir).expect("input dir");
    let csv = input_dir.join("prices_draft_report.csv");
    std::fs::write(&csv, "price,beds\n10,1\n20,2\n30,3\n").expect("write csv");
    let mut win = scenes::Window::open(
        Boot::data_file(&csv.to_string_lossy()).expect("boot non-geo data file"),
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    let chart_file = win
        .app
        .protocol_model()
        .source()
        .expect("Protocol source")
        .chart_file();

    win.press("cmd-alt-n");
    win.settle();
    let draft = win.app.draft().expect("unpicked draft open");
    assert!(!draft.picked, "draft should start unpicked");

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("price".to_string()),
        });
    assert!(win.app.chart_doc().grid_view_unrecorded());

    let ctx = win.ctx.clone();
    win.app.leave(
        &ctx,
        Leaving::OpenReport {
            node: brightfield_protocol::graph::AssetId::from("report.test.brief"),
        },
    );
    assert_eq!(win.app.open_overlay(), None);
    assert!(
        win.app.draft().is_none(),
        "OpenReport should drop the unpicked draft"
    );
    assert!(
        win.app.chart_doc().grid_view_unrecorded(),
        "the grid order did not stay live on the chart put back"
    );

    let history = LocalHistory::at_root(history_root);
    let entries = history.entries_for_file(&chart_file).unwrap_or_default();
    assert!(
        !entries.iter().any(|e| e.kind == HistoryKind::Unsaved),
        "a version was recorded for work leaving the draft drops nothing of: {entries:?}"
    );
}

/// When `Cmd+S` parks the canvas on a newly saved unrun step and the user makes
/// a new unsaved chart edit before the Protocol run lands, the landing run
/// keeps the user on the original table with their unsaved edit intact.
#[test]
fn save_parked_unrun_step_does_not_evict_subsequent_unsaved_edits_when_run_lands() {
    use std::time::{Duration, Instant};

    let history_root =
        scenes::scratch().join(format!("nonblock-save-parked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);

    let input_dir =
        scenes::scratch().join(format!("nonblock-save-parked-csv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&input_dir);
    std::fs::create_dir_all(&input_dir).expect("input dir");
    let csv = input_dir.join("prices_parked.csv");
    std::fs::write(&csv, "price,beds\n10,1\n20,2\n30,3\n").expect("write csv");
    let mut win = scenes::Window::open(
        Boot::data_file(&csv.to_string_lossy()).expect("boot non-geo data file"),
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    let root_node = win
        .app
        .protocol_model()
        .table()
        .cloned()
        .expect("root table node");

    // Save a filter with ⌘S so the canvas parks on the newly saved unrun step.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 10".to_string()),
            order: None,
        });
    win.settle();
    win.press("cmd-s");
    assert!(
        !win.app.has_unsaved_work(),
        "⌘S did not save filter step: {}",
        win.said()
    );
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&root_node),
        "window should still hold the root table while the saved filter step is unrun"
    );

    // Make a new unsaved chart tweak while the run is in flight, then let the
    // Protocol run land: the `save_parked_node` hold keeps the window on the
    // original table with the unsaved edit intact.
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("Protocol source")
        .profiles
        .clone();
    assert!(
        win.app
            .chart_doc_mut()
            .keep_shelf_column(0, ShelfChannel::Colour, "beds", &profiles),
        "shelf tweak failed"
    );
    assert!(win.app.has_unsaved_work());
    assert!(win.app.run_protocol(&win.ctx), "Protocol run did not start");

    let deadline = Instant::now() + Duration::from_secs(30);
    while win.app.run_outstanding() {
        assert!(
            Instant::now() < deadline,
            "Protocol run did not land in time: {}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(vec![Vec::new()]);
    }
    win.settle();
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&root_node),
        "landing run must not jump away from the root table over subsequent unsaved edits"
    );
    assert!(
        win.app.has_unsaved_work(),
        "subsequent unsaved chart edit must stay intact when the parked run lands"
    );
}

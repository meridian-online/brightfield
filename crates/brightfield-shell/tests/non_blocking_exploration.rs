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

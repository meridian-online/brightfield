//! Bundled gallery starts (Epoch AI Models): clicking the SPINE `graph` chip
//! toggles the workflow graph on the canvas directly, and activating a table
//! node from the Spine, workflow graph, `View -> Grid`, or `File -> Quick
//! open...` opens its standalone Data Grid with column details populated in
//! the Inspector.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use brightfield_keys::Availability;
use brightfield_shell::design::Mode;
use brightfield_shell::inspector::Section;
use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{CanvasHolds, MeridianApp, RightRailTab};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;
use egui_kittest::Harness;

use crate::support::agent_protocol;
use crate::support::harness::button;
use crate::support::shipped_protocol;

const VIEWPORT: egui::Vec2 = egui::vec2(1440.0, 900.0);

static CONFIG: Mutex<()> = Mutex::new(());

#[must_use = "the directory is only this test's while the guard is held"]
fn datasets_into_scratch(test: &str) -> MutexGuard<'static, ()> {
    let held = CONFIG.lock().unwrap_or_else(PoisonError::into_inner);
    agent_protocol::arc_stores();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("gallery_start_navigation")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch config directory");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);
    held
}

fn open_epoch_ai(mode: Mode) -> Harness<'static, MeridianApp> {
    let start = starts::find(starts::EPOCH_AI_MODELS).expect("epoch-ai-models start exists");
    let boot = shipped_protocol::boot_offline(start).expect("epoch-ai-models boots offline");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), mode)
        .running_with(Some(shipped_protocol::runner()));
    let mut harness = Harness::builder()
        .with_size(VIEWPORT)
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    settle(&mut harness);
    harness
}

fn settle(harness: &mut Harness<'_, MeridianApp>) {
    for _ in 0..5 {
        harness.step();
    }
}

fn click_at(harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.push(button(pos, true));
    harness.step();
    harness.input_mut().events.push(button(pos, false));
    settle(harness);
}

fn double_click_at(harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.extend([
        button(pos, true),
        button(pos, false),
        button(pos, true),
        button(pos, false),
    ]);
    harness.step();
    settle(harness);
}

fn press_key(harness: &mut Harness<'_, MeridianApp>, key: egui::Key) {
    harness.input_mut().events.push(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    settle(harness);
}

fn graph_chip(harness: &Harness<'_, MeridianApp>) -> brightfield_shell::protocol::GraphChipDrawn {
    harness
        .state()
        .spine_rows()
        .iter()
        .find_map(|row| row.chip)
        .expect("SPINE head row drew the graph chip")
}

fn spine_asset_rect(harness: &Harness<'_, MeridianApp>, label: &str) -> egui::Rect {
    harness
        .state()
        .spine_rows()
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label == label)
        .map(|row| row.rect)
        .unwrap_or_else(|| {
            panic!(
                "no asset row {label:?} in spine: {:?}",
                harness
                    .state()
                    .spine_rows()
                    .iter()
                    .map(|r| (&r.role, &r.label))
                    .collect::<Vec<_>>()
            )
        })
}

fn assert_standalone_grid_with_inspector(
    harness: &mut Harness<'_, MeridianApp>,
    table_label: &str,
) {
    assert_eq!(
        harness.state().canvas_holds().view(),
        Some(NodeView::Grid),
        "canvas did not switch to standalone Grid view for {table_label}: {:?}",
        harness.state().canvas_holds()
    );
    let node = harness
        .state()
        .canvas_holds()
        .node()
        .expect("Grid view holds a table node");
    assert_eq!(
        harness.state().protocol_model().label_of(node),
        Some(table_label),
        "standalone Grid opened wrong table"
    );
    let panes = harness.state().canvas_panes();
    assert!(
        panes.pane("grid").is_some() && panes.pane("map").is_none(),
        "expected standalone grid pane alone, got {:?}",
        panes.panes.iter().map(|p| p.name).collect::<Vec<_>>()
    );
    let drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("standalone Data Grid drew rows");
    assert!(
        drawn.rows > 0 && drawn.columns > 0,
        "standalone Data Grid drew empty table: ({}, {})",
        drawn.rows,
        drawn.columns
    );
    assert!(
        !harness.state().rail_is_collapsed(INSPECTOR_RAIL),
        "Inspector rail stayed collapsed over standalone Data Grid"
    );
    assert!(
        !harness.state().chart_doc().column_facts().is_empty(),
        "column facts were not populated for {table_label}"
    );

    // The rail's Columns tab lists the grid's columns, as it does over any
    // table's grid. A tab the reader picked stands while the canvas stays, so
    // a second look at the same grid puts the rail back on Columns first.
    if harness.state().right_rail_tab() != RightRailTab::Columns {
        harness
            .state_mut()
            .set_right_rail_tab(RightRailTab::Columns);
        settle(harness);
    }
    let listed = harness
        .state()
        .column_explorer_drawn()
        .map_or(0, |drawn| drawn.rows.len());
    assert!(
        listed > 0,
        "the Columns tab listed no columns over the grid of {table_label}: {:?}",
        harness.state().column_explorer_said()
    );

    // Clicking a grid column header selects that column, and the Inspector
    // tab's Column section describes it.
    let (col_name, col_rect) = harness
        .state()
        .chart_doc()
        .header_drawn()
        .cells
        .first()
        .cloned()
        .expect("standalone Data Grid drew clickable column headers");
    click_at(harness, col_rect.center());
    let selected = harness
        .state()
        .chart_doc()
        .selected_column()
        .expect("clicking a grid column header populated selected_column");
    assert_eq!(
        selected.column, col_name,
        "selected column did not match clicked header"
    );
    // The rail stays on Columns over the grid; the reader's own switch to
    // Inspector shows the Column section for the column picked.
    harness
        .state_mut()
        .set_right_rail_tab(RightRailTab::Inspector);
    settle(harness);
    assert!(
        harness
            .state()
            .inspector_sections()
            .iter()
            .any(|(section, open)| *section == Section::Column && *open),
        "Inspector did not open the Column section after clicking header {col_name:?}: {:?}",
        harness.state().inspector_sections()
    );
}

#[test]
fn spine_graph_button_toggles_workflow_graph_in_light_and_dark_modes() {
    let _guard = datasets_into_scratch("graph_toggle");
    for mode in [Mode::Light, Mode::Dark] {
        let mut harness = open_epoch_ai(mode);
        assert_eq!(
            harness.state().panel_tiles().and_then(|t| t.selected()),
            Some(0),
            "{mode:?}: Epoch AI Models should land on its dashboard panel"
        );
        assert!(
            !harness.state().graph_on_canvas(),
            "{mode:?}: initial canvas should hold the dashboard panel, not the graph"
        );

        let chip = graph_chip(&harness);
        assert!(
            chip.live,
            "{mode:?}: SPINE graph chip must be live on a bundled gallery start"
        );
        assert!(
            !chip.filled,
            "{mode:?}: SPINE graph chip starts unfilled while the dashboard is shown"
        );

        click_at(&mut harness, chip.rect.center());
        assert_eq!(
            harness.state().canvas_holds(),
            &CanvasHolds::Graph,
            "{mode:?}: clicking the SPINE graph chip did not open the workflow graph"
        );
        assert!(harness.state().graph_on_canvas());
        assert!(
            harness.state().canvas_viewport().is_some(),
            "{mode:?}: DAG canvas pane did not draw"
        );
        assert!(
            graph_chip(&harness).filled,
            "{mode:?}: SPINE graph chip should be filled while the workflow graph is shown"
        );

        let chip_again = graph_chip(&harness);
        click_at(&mut harness, chip_again.rect.center());
        assert_eq!(
            harness.state().canvas_holds(),
            &CanvasHolds::Chart,
            "{mode:?}: second click on SPINE graph chip did not return to the dashboard panel"
        );
        assert!(!harness.state().graph_on_canvas());
        assert_eq!(
            harness.state().panel_tiles().and_then(|t| t.selected()),
            Some(0),
            "{mode:?}: returning from the graph did not keep the open panel"
        );
        assert!(!graph_chip(&harness).filled);
    }
}

#[test]
fn activating_table_from_spine_graph_view_menu_and_quick_open_opens_standalone_grid() {
    let _guard = datasets_into_scratch("standalone_grid_paths");
    let mut harness = open_epoch_ai(Mode::Light);

    // 1. View -> Grid (show-grid) is enabled on the dashboard while View -> Chart
    //    stays greyed on the open panel; invoking show-grid opens the panel's
    //    table in standalone Data Grid with Inspector populated.
    assert_eq!(
        harness.state().availability_of("show-grid"),
        Some(Availability::Available),
        "View -> Grid / show-grid must be enabled on a bundled gallery start"
    );
    assert!(
        matches!(
            harness.state().availability_of("show-chart"),
            Some(Availability::Missing(_))
        ),
        "View -> Chart must stay greyed while already on the open dashboard panel"
    );
    harness.state().open_queue().ask_verb("show-grid");
    settle(&mut harness);
    assert_standalone_grid_with_inspector(&mut harness, "models");
    assert!(
        harness.state().protocol_model().row_pages().is_empty(),
        "panel-tile Protocol must not expose standalone chart row pages while holding a Grid"
    );

    // 2. Clicking a second table node in the SPINE switches the standalone Grid
    //    and respects the reader's Inspector rail toggle.
    harness
        .state()
        .open_queue()
        .ask_verb("toggle-inspector-rail");
    settle(&mut harness);
    assert!(
        harness.state().rail_is_collapsed(INSPECTOR_RAIL),
        "Inspector rail did not collapse"
    );
    let raw_models_rect = spine_asset_rect(&harness, "raw_models");
    click_at(&mut harness, raw_models_rect.center());
    assert!(
        harness.state().rail_is_collapsed(INSPECTOR_RAIL),
        "switching between tables in standalone Grid must not reopen a collapsed Inspector"
    );
    harness
        .state()
        .open_queue()
        .ask_verb("toggle-inspector-rail");
    settle(&mut harness);
    assert_standalone_grid_with_inspector(&mut harness, "raw_models");

    // 3. View -> Chart returns cleanly to the dashboard panel.
    assert_eq!(
        harness.state().availability_of("show-chart"),
        Some(Availability::Available),
        "View -> Chart must be available to return to the dashboard panel"
    );
    harness.state().open_queue().ask_verb("show-chart");
    settle(&mut harness);
    assert_eq!(harness.state().canvas_holds(), &CanvasHolds::Chart);
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "View -> Chart should return to the open dashboard panel"
    );

    // 4. Single-clicking a table node directly from the SPINE while on the
    //    dashboard opens its standalone Data Grid.
    let models_rect = spine_asset_rect(&harness, "models");
    click_at(&mut harness, models_rect.center());
    assert_standalone_grid_with_inspector(&mut harness, "models");

    // 5. Return to dashboard via Esc, then open File -> Quick open... and
    //    choose raw_models: canvas leaves the dashboard for raw_models's Grid.
    press_key(&mut harness, egui::Key::Escape);
    assert_eq!(harness.state().canvas_holds(), &CanvasHolds::Chart);
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        Some(0)
    );

    harness.state().open_queue().ask_verb("quick-open");
    settle(&mut harness);
    assert!(
        !harness.state().quick_open_rows().is_empty(),
        "Quick open did not list the Protocol's tables"
    );
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("raw_models".to_owned()));
    settle(&mut harness);
    press_key(&mut harness, egui::Key::Enter);
    assert_standalone_grid_with_inspector(&mut harness, "raw_models");

    // 6. Toggle to the workflow Graph via the SPINE graph chip, then activate
    //    the `models` table node directly from the Graph.
    let chip = graph_chip(&harness);
    click_at(&mut harness, chip.rect.center());
    assert_eq!(harness.state().canvas_holds(), &CanvasHolds::Graph);

    let models_chip = harness
        .state()
        .canvas_chips()
        .iter()
        .find(|c| {
            c.view == NodeView::Grid
                && harness.state().protocol_model().label_of(&c.node) == Some("models")
        })
        .map(|c| c.rect)
        .expect("workflow graph drew a grid view chip on the models node");
    click_at(&mut harness, models_chip.center());
    assert_standalone_grid_with_inspector(&mut harness, "models");

    // 7. Double-clicking a table node card on the workflow Graph also opens its
    //    standalone Data Grid.
    let chip = graph_chip(&harness);
    click_at(&mut harness, chip.rect.center());
    assert_eq!(harness.state().canvas_holds(), &CanvasHolds::Graph);
    let viewport = harness
        .state()
        .canvas_viewport()
        .expect("DAG canvas viewport");
    let raw_node_pos = {
        let model = harness.state().protocol_model();
        let raw_id = model
            .tables()
            .into_iter()
            .find(|(_, label, _)| label == "raw_models")
            .map(|(id, _, _)| id)
            .expect("raw_models node exists");
        let rect = model
            .layout()
            .positions
            .get(&raw_id)
            .expect("raw_models laid out on canvas");
        egui::pos2(
            viewport.min.x + (rect.x + rect.width * 0.25) as f32,
            viewport.min.y + (rect.y + rect.height * 0.25) as f32,
        )
    };
    double_click_at(&mut harness, raw_node_pos);
    assert_standalone_grid_with_inspector(&mut harness, "raw_models");

    // 8. On the All Panels gallery with no table selected in the Spine, row
    //    commands (such as Save rows as CSV and View -> Grid) stay greyed
    //    rather than acting on a hidden table.
    press_key(&mut harness, egui::Key::Escape);
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        Some(0)
    );
    press_key(&mut harness, egui::Key::Escape);
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        None,
        "second Esc should return to All Panels gallery"
    );
    for verb in ["save-rows-csv", "show-grid"] {
        assert!(
            matches!(
                harness.state().availability_of(verb),
                Some(Availability::Missing(_))
            ),
            "{verb} must stay greyed on All Panels gallery with no table selected, got {:?}",
            harness.state().availability_of(verb)
        );
    }
}

#[test]
fn running_protocol_from_standalone_grid_over_panel_tiles_preserves_grid_and_return_to_panel() {
    let _guard = datasets_into_scratch("run_from_standalone_grid");
    let mut harness = open_epoch_ai(Mode::Light);

    harness.state().open_queue().ask_verb("show-grid");
    settle(&mut harness);
    assert_standalone_grid_with_inspector(&mut harness, "models");
    assert!(
        harness.state().protocol_model().row_pages().is_empty(),
        "panel-tile Protocol must not offer standalone chart row pages"
    );

    harness.state().open_queue().ask_verb("run-protocol");
    harness.step();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while harness.state().run_outstanding() || harness.state().panel_tiles_reloading() {
        assert!(
            std::time::Instant::now() < deadline,
            "Epoch AI Models run from standalone Grid timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        harness.step();
    }
    settle(&mut harness);

    assert!(
        harness.state().close_question().is_none(),
        "running the Protocol from a standalone Grid must not raise a close question"
    );
    assert!(
        harness
            .state()
            .protocol_model()
            .source()
            .is_some_and(|s| s.through_arc),
        "held run table should remain loaded through arc after Protocol run"
    );
    assert_standalone_grid_with_inspector(&mut harness, "models");

    harness.state().open_queue().ask_verb("show-chart");
    settle(&mut harness);
    assert_eq!(harness.state().canvas_holds(), &CanvasHolds::Chart);
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "View -> Chart must still return to the open panel after running from standalone Grid"
    );
}

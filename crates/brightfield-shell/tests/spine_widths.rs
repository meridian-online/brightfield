//! The navigator spine's three widths — Thin, List, and Graph — cycled by one
//! key (`⇧⌘B`), with each width keeping its own dragged extent.

use std::sync::Arc;

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{host_on_device, load_protocol_offline, SpineRole};
use brightfield_shell::spine::SpineWidth;
use brightfield_shell::window::{Boot, MeridianApp, CYCLE_SPINE_WIDTH, NAVIGATOR_TOGGLE};
use brightfield_workbench::arrangement;
use brightfield_workbench::PaneKey;

/// A path relative to the workspace root.
fn fixture(rel: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

/// Multi-step manifest Protocol fixture with several steps and assets.
fn crosswalk_boot() -> Boot {
    let spec = fixture("examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Boot::protocol(inputs, Flow::Vertical, None)
}

/// A live headless window backed by a single persistent `egui::Context`.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn over(boot: Boot) -> Self {
        let (w, h) = boot.window_size();
        // Give plenty of width so Graph width (480pt) + dragging wider fits cleanly.
        let w = w.max(1280.0);
        let h = h.max(800.0);
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)),
        };
        live.settle();
        live
    }

    fn gpu_over(boot: Boot) -> Self {
        let (device, queue) =
            brightfield_shell::capture::headless_device().expect("a GPU device for rail graph");
        let renderer = Arc::new(egui::mutex::RwLock::new(egui_wgpu::Renderer::new(
            &device,
            egui_wgpu::wgpu::TextureFormat::Rgba8Unorm,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: true,
            },
        )));
        let chart_host = host_on_device(device.clone(), queue.clone(), Arc::clone(&renderer));
        let protocol_host = host_on_device(device, queue, renderer);
        let (w, h) = boot.window_size();
        let w = w.max(1280.0);
        let h = h.max(800.0);
        let mut live = Self {
            app: MeridianApp::new(boot, chart_host, protocol_host, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)),
        };
        live.settle();
        live
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
    }

    fn press_cmd_shift_b(&mut self) {
        let mods = egui::Modifiers {
            command: true,
            shift: true,
            ..Default::default()
        };
        self.frame(vec![egui::Event::Key {
            key: egui::Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }]);
        self.settle();
    }

    fn press_cmd_b(&mut self) {
        let mods = egui::Modifiers {
            command: true,
            ..Default::default()
        };
        self.frame(vec![egui::Event::Key {
            key: egui::Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }]);
        self.settle();
    }

    fn click(&mut self, at: egui::Pos2) {
        let btn = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(vec![btn(true), btn(false)]);
        self.settle();
    }

    fn navigator_width(&self) -> f32 {
        self.app
            .region_rect(arrangement::NAVIGATOR_RAIL)
            .expect("the navigator rail drew")
            .width()
    }

    fn drag_navigator_to(&mut self, target_x: f32) {
        let rect = self
            .app
            .region_rect(arrangement::NAVIGATOR_RAIL)
            .expect("the navigator rail drew");
        let start = egui::pos2(rect.right(), rect.center().y);
        let end = egui::pos2(target_x, rect.center().y);
        let btn = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.frame(vec![egui::Event::PointerMoved(start)]);
        self.frame(vec![btn(start, true)]);
        self.frame(vec![egui::Event::PointerMoved(end)]);
        self.frame(vec![btn(end, false)]);
        self.settle();
    }
}

#[test]
fn the_spine_cycles_thin_list_graph_by_one_key() {
    let mut win = Live::over(crosswalk_boot());
    assert_eq!(win.app.spine_width(), SpineWidth::List);
    assert!(!win.app.rail_is_collapsed(arrangement::NAVIGATOR_RAIL));
    assert!(
        (win.navigator_width() - arrangement::NAVIGATOR_RAIL_WIDTH).abs() < 1e-3,
        "List opened at {}pt against {}pt",
        win.navigator_width(),
        arrangement::NAVIGATOR_RAIL_WIDTH
    );

    // List -> Graph
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Graph);
    assert!(!win.app.rail_is_collapsed(arrangement::NAVIGATOR_RAIL));
    assert!(
        (win.navigator_width() - arrangement::NAVIGATOR_GRAPH_WIDTH).abs() < 1e-3,
        "Graph opened at {}pt against {}pt",
        win.navigator_width(),
        arrangement::NAVIGATOR_GRAPH_WIDTH
    );

    // Graph -> Thin
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
    assert!(win.app.rail_is_collapsed(arrangement::NAVIGATOR_RAIL));
    assert!(
        (win.navigator_width() - arrangement::NAVIGATOR_THIN_WIDTH).abs() < 1e-3,
        "Thin opened at {}pt against {}pt",
        win.navigator_width(),
        arrangement::NAVIGATOR_THIN_WIDTH
    );

    // Thin -> List (and check keys_answered on the pressing frame itself)
    let mods = egui::Modifiers {
        command: true,
        shift: true,
        ..Default::default()
    };
    win.frame(vec![egui::Event::Key {
        key: egui::Key::B,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: mods,
    }]);
    assert!(
        win.app.keys_answered().contains(&CYCLE_SPINE_WIDTH),
        "⇧⌘B did not record {CYCLE_SPINE_WIDTH} in keys_answered: {:?}",
        win.app.keys_answered()
    );
    win.settle();
    assert_eq!(win.app.spine_width(), SpineWidth::List);
    assert!(!win.app.rail_is_collapsed(arrangement::NAVIGATOR_RAIL));
    assert!(
        (win.navigator_width() - arrangement::NAVIGATOR_RAIL_WIDTH).abs() < 1e-3,
        "List reopened at {}pt against {}pt",
        win.navigator_width(),
        arrangement::NAVIGATOR_RAIL_WIDTH
    );

    // ⌘B keeps its focus round trip without moving the spine width.
    let before_focus = win.app.focused_pane();
    let outline = PaneKey::new(brightfield_shell::protocol::OUTLINE);
    assert_ne!(before_focus, Some(outline));
    win.press_cmd_b();
    assert_eq!(win.app.spine_width(), SpineWidth::List);
    assert_eq!(win.app.focused_pane(), Some(outline));
    // Pressing ⌘B again returns focus where it came from.
    let mods_cmd = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    win.frame(vec![egui::Event::Key {
        key: egui::Key::B,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: mods_cmd,
    }]);
    assert!(win.app.keys_answered().contains(&NAVIGATOR_TOGGLE));
    win.settle();
    assert_eq!(win.app.focused_pane(), before_focus);
    assert_eq!(win.app.spine_width(), SpineWidth::List);
}

#[test]
fn thin_shows_one_mark_per_step_with_the_focused_one_marked() {
    use std::collections::BTreeSet;

    let mut win = Live::over(crosswalk_boot());
    let resting_fold = win.app.protocol_model().fold_state.clone();
    let full_seams: BTreeSet<String> = win
        .app
        .protocol_model()
        .full_graph()
        .seams
        .keys()
        .cloned()
        .collect();
    let folded_visible_steps: BTreeSet<String> = win
        .app
        .protocol_model()
        .spine_with_joins()
        .rows
        .iter()
        .filter(|r| r.is_thin_step())
        .map(|r| r.step.as_deref().unwrap_or(r.label.as_str()).to_string())
        .collect();
    assert!(
        folded_visible_steps.len() < full_seams.len(),
        "fixture must fold upstream stages/drawers at rest so Thin proves fold-independence \
         (folded={:?}, full={:?})",
        folded_visible_steps.len(),
        full_seams.len()
    );
    let expected_steps: Vec<String> = win
        .app
        .protocol_model()
        .spine_for_thin()
        .rows
        .iter()
        .filter(|r| r.is_thin_step() || r.has_thin_quarantine())
        .map(|r| r.step.as_deref().unwrap_or(r.label.as_str()).to_string())
        .collect();
    let expected_set: BTreeSet<String> = expected_steps.iter().cloned().collect();
    assert_eq!(
        expected_set, full_seams,
        "Thin spine must include every seam from full_graph() even inside folded stages and drawers"
    );

    // List -> Graph -> Thin.
    win.press_cmd_shift_b();
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
    assert_eq!(
        win.app.protocol_model().fold_state,
        resting_fold,
        "switching to Thin width must not mutate resting FoldState"
    );
    assert!(
        win.app.places_drawn().is_empty(),
        "Thin width must show no open places"
    );
    assert!(
        win.app.spine_rows().is_empty(),
        "Thin width must draw marks, not list rows"
    );

    let marks: Vec<_> = win.app.thin_marks().to_vec();
    let drawn_steps: Vec<String> = marks.iter().map(|m| m.step.clone()).collect();
    assert_eq!(
        drawn_steps, expected_steps,
        "Thin width must show one mark per step across the full graph in spine order"
    );
    let focused_before: Vec<_> = marks.iter().filter(|m| m.focused).collect();
    assert_eq!(
        focused_before.len(),
        1,
        "Thin width must mark the one focused step, got {focused_before:?}"
    );

    // Clicking a step mark inside a folded stage (absent from the resting
    // folded List spine) focuses that step and moves the focused mark.
    let other = marks
        .iter()
        .find(|m| !m.focused && !folded_visible_steps.contains(&m.step))
        .or_else(|| marks.iter().find(|m| !m.focused))
        .expect("at least one unfocused step mark inside a folded stage")
        .clone();
    win.click(other.rect.center());
    let after: Vec<_> = win.app.thin_marks().to_vec();
    let focused_after: Vec<_> = after.iter().filter(|m| m.focused).collect();
    assert_eq!(
        focused_after.len(),
        1,
        "exactly one step mark stays focused after click"
    );
    assert_eq!(
        focused_after[0].step, other.step,
        "clicking {}'s mark moved focus to {:?} instead",
        other.step, focused_after[0].step
    );
}

#[test]
fn the_graph_width_draws_the_dag_in_the_rail() {
    let mut win = Live::gpu_over(crosswalk_boot());
    assert_eq!(
        win.app.rail_graph_texture(),
        None,
        "List width must not present the rail graph slot"
    );

    // List -> Graph
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Graph);

    let rail_tex = win
        .app
        .rail_graph_texture()
        .expect("Graph width must present a texture into the rail graph slot");
    if let Some(canvas_tex) = win.app.protocol_doc().canvas.texture() {
        assert_ne!(
            rail_tex, canvas_tex,
            "the rail graph slot must be keyed apart from the main canvas slot"
        );
    }

    let rail = win
        .app
        .region_rect(arrangement::NAVIGATOR_RAIL)
        .expect("navigator rail drew");
    let graph_rect = win
        .app
        .rail_graph_rect()
        .expect("Graph width recorded the rail DAG rect");
    assert!(
        graph_rect.width() > 0.0 && graph_rect.height() > 0.0,
        "rail DAG rect is empty: {graph_rect:?}"
    );
    assert!(
        rail.intersects(graph_rect),
        "rail DAG rect {graph_rect:?} does not sit inside the navigator rail {rail:?}"
    );

    let nodes = win.app.rail_graph_nodes().to_vec();
    assert!(
        nodes.len() >= 2,
        "rail DAG drew fewer than two nodes: {nodes:?}"
    );
    let before = win.app.protocol_model().selected().cloned();
    let target = nodes
        .iter()
        .find(|n| Some(&n.id) != before.as_ref() && rail.contains(n.rect.center()))
        .expect("a visible unselected node in the rail DAG")
        .clone();

    win.click(target.rect.center());
    assert_eq!(
        win.app.protocol_model().selected(),
        Some(&target.id),
        "clicking node {} in the rail DAG did not focus it",
        target.id
    );
}

#[test]
fn each_width_reopens_at_the_extent_it_was_dragged_to() {
    let mut win = Live::over(crosswalk_boot());
    assert_eq!(win.app.spine_width(), SpineWidth::List);

    // Drag List wider.
    let list_want = arrangement::NAVIGATOR_RAIL_WIDTH + 60.0;
    win.drag_navigator_to(list_want);
    let list_dragged = win.navigator_width();
    assert!(
        (list_dragged - list_want).abs() < 1e-3,
        "List dragged to {list_dragged}pt, expected {list_want}pt"
    );

    // Cycle to Graph: it opens at its own default, not List's dragged width.
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Graph);
    let graph_open = win.navigator_width();
    assert!(
        (graph_open - arrangement::NAVIGATOR_GRAPH_WIDTH).abs() < 1e-3,
        "Graph opened at {graph_open}pt, expected {}pt",
        arrangement::NAVIGATOR_GRAPH_WIDTH
    );

    // Drag Graph wider.
    let graph_want = arrangement::NAVIGATOR_GRAPH_WIDTH + 48.0;
    win.drag_navigator_to(graph_want);
    let graph_dragged = win.navigator_width();
    assert!(
        (graph_dragged - graph_want).abs() < 1e-3,
        "Graph dragged to {graph_dragged}pt, expected {graph_want}pt"
    );

    // Cycle to Thin: fixed thin measure.
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
    assert!(
        (win.navigator_width() - arrangement::NAVIGATOR_THIN_WIDTH).abs() < 1e-3,
        "Thin drew at {}pt against {}pt",
        win.navigator_width(),
        arrangement::NAVIGATOR_THIN_WIDTH
    );

    // Cycle back to List: restores List's dragged extent.
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::List);
    let list_reopened = win.navigator_width();
    assert!(
        (list_reopened - list_dragged).abs() < 1e-3,
        "List reopened at {list_reopened}pt instead of its dragged {list_dragged}pt"
    );

    // Cycle back to Graph: restores Graph's dragged extent.
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Graph);
    let graph_reopened = win.navigator_width();
    assert!(
        (graph_reopened - graph_dragged).abs() < 1e-3,
        "Graph reopened at {graph_reopened}pt instead of its dragged {graph_dragged}pt"
    );
}

#[test]
fn clipped_thin_marks_do_not_register_off_screen_named_controls() {
    let mut win = Live {
        app: MeridianApp::headless(crosswalk_boot(), Mode::Light),
        ctx: egui::Context::default(),
        // Short window so lower step marks clip below the thin rail's scroll area.
        screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 220.0)),
    };
    win.settle();
    // List -> Graph -> Thin.
    win.press_cmd_shift_b();
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);

    let marks = win.app.thin_marks();
    let clipped: Vec<_> = marks.iter().filter(|m| !m.visible).collect();
    assert!(
        !clipped.is_empty(),
        "expected at least one clipped thin mark in a 220pt window"
    );
    let controls = win.app.named_controls();
    for mark in clipped {
        assert!(
            !controls.iter().any(|c| c.rect == mark.rect),
            "clipped thin mark {} at {:?} registered as a named control",
            mark.step,
            mark.rect
        );
    }
}

fn two_tables_with_check_and_measure(stem: &str) -> crate::support::scenes::Window {
    use crate::support::scenes;
    use brightfield_shell::protocol::load_protocol_str;

    let manifest = "name: prices\n\
                    engine: duckdb\n\
                    steps:\n  \
                    - name: load\n    \
                    sql: models/load.sql\n    \
                    depends_on:\n      \
                    - './prices.csv'\n    \
                    produces:\n      \
                    - prices\n  \
                    - name: bands\n    \
                    sql: models/bands.sql\n    \
                    depends_on:\n      \
                    - prices\n    \
                    produces:\n      \
                    - price_bands\n  \
                    - name: price_check\n    \
                    check: checks/price_check.sql\n    \
                    risk: Prices must stay non-negative.\n    \
                    depends_on:\n      \
                    - prices\n  \
                    - name: price_measure\n    \
                    measure: measures/price_measure.sql\n    \
                    depends_on:\n      \
                    - prices\n";
    let models = [
        (
            "models/load.sql",
            "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
        ),
        (
            "models/bands.sql",
            "CREATE OR REPLACE TABLE price_bands AS SELECT 'low' AS band, 7001 AS total;\n",
        ),
        (
            "checks/price_check.sql",
            "SELECT * FROM prices WHERE 1 = 0;\n",
        ),
        (
            "measures/price_measure.sql",
            "SELECT COUNT(*) AS n FROM prices;\n",
        ),
    ];
    let dir = scenes::scratch().join("input").join(stem);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder for the fixture");
    let data = dir.join("prices.csv");
    std::fs::write(&data, "price,band\n10,low\n20,high\n").expect("prices csv writes");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("the file opens");
    let mut inputs = load_protocol_str(manifest, &models).expect("manifest loads");
    let table = boot.protocol.table.clone().expect("prices table");
    inputs.hold_table(table);
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    scenes::Window::open(boot)
}

#[test]
fn clicking_a_table_row_in_list_opens_grid_and_marks_asset_row_on_canvas() {
    use crate::support::scenes;
    use brightfield_shell::protocol::NodeView;
    use brightfield_shell::window::CanvasHolds;

    let mut win = scenes::two_tables("list-table-click", &[]);
    win.expand_spine();
    let rows = win.app.spine_rows().to_vec();
    assert!(
        !rows.iter().any(|r| r.label == "grid"),
        "List spine must not emit redundant grid sub-rows: {:?}",
        rows.iter().map(|r| (r.role, &r.label)).collect::<Vec<_>>()
    );
    let bands = rows
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .cloned()
        .expect("price_bands asset row");
    win.click(bands.rect.center());
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View { node, view: NodeView::Grid } if node == scenes::TWO_TABLES_BANDS
        ),
        "clicking price_bands asset row must open its Grid, got {:?}",
        win.app.canvas_holds()
    );
    let after = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .expect("price_bands asset row after click");
    assert!(
        after.on_canvas.is_some(),
        "price_bands asset row must draw on_canvas when its Grid is held"
    );
}

#[test]
fn clicking_thin_step_dot_opens_output_grid_or_step_for_check() {
    use crate::support::scenes;
    use brightfield_shell::protocol::NodeView;
    use brightfield_shell::window::CanvasHolds;

    let mut win = two_tables_with_check_and_measure("thin-step-dot");
    // Cycle List -> Graph -> Thin.
    win.press("cmd-shift-b");
    win.press("cmd-shift-b");
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);

    let bands_dot = win
        .app
        .thin_marks()
        .iter()
        .find(|m| m.step == "bands")
        .cloned()
        .expect("bands thin mark");
    win.click(bands_dot.rect.center());
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View { node, view: NodeView::Grid } if node == scenes::TWO_TABLES_BANDS
        ),
        "clicking bands dot in Thin width must open price_bands Grid, got {:?}",
        win.app.canvas_holds()
    );

    let check_dot = win
        .app
        .thin_marks()
        .iter()
        .find(|m| m.step == "price_check")
        .cloned()
        .expect("price_check thin mark");
    win.click(check_dot.rect.center());
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("price_check"),
        "clicking check dot in Thin width must activate Pick::Step"
    );

    let measure_dot = win
        .app
        .thin_marks()
        .iter()
        .find(|m| m.step == "price_measure")
        .cloned()
        .expect("price_measure thin mark");
    win.click(measure_dot.rect.center());
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("price_measure"),
        "clicking measure dot in Thin width must activate Pick::Step"
    );
}

#[test]
fn clicking_step_row_in_list_picks_all_its_rows_and_dd_drafts_removal() {
    use brightfield_keys::Availability;
    use brightfield_shell::protocol::OUTLINE;

    let mut win = two_tables_with_check_and_measure("list-step-dd");
    win.expand_spine();
    // Standalone step row (`price_check`) is clickable directly and selects Pick::Step.
    let check_step = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "price_check")
        .cloned()
        .expect("price_check step row");
    assert!(check_step.control, "step row must be clickable");
    win.click(check_step.rect.center());
    win.settle();

    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("price_check")
    );
    assert!(win.app.protocol_model().selected().is_none());
    let spine = win.app.protocol_model().spine();
    let matching: Vec<_> = spine
        .iter()
        .filter(|r| r.role == SpineRole::Step && r.label == "price_check")
        .collect();
    assert!(!matching.is_empty());
    assert!(
        matching.iter().all(|r| r.selected),
        "every SpineRow belonging to picked step must be selected"
    );
    assert_eq!(
        win.app.availability_of("remove-step"),
        Some(Availability::Available),
        "remove-step palette availability must agree with Pick::Step"
    );

    win.app.focus_pane(PaneKey::new(OUTLINE));
    win.settle();
    win.press("d");
    win.press("d");
    win.settle();
    assert!(
        win.app.protocol_model().is_removing("price_check"),
        "d d under Pick::Step with Spine focused must draft step removal"
    );
}

#[test]
fn s_key_on_graph_picks_step_and_syncs_steps_sheet() {
    let mut win = Live::over(crosswalk_boot());
    win.app.protocol_model_mut().expand_all_folds();
    win.settle();
    let press_key = |win: &mut Live, key: egui::Key, shift: bool| {
        win.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                shift,
                ..Default::default()
            },
        }]);
        win.settle();
    };

    // First select an external input by clicking its spine row and verify `s`
    // picks its first reading step.
    let nav_rect = win
        .app
        .region_rect(arrangement::NAVIGATOR_RAIL)
        .expect("navigator rail");
    let external_label = win
        .app
        .protocol_model()
        .displayed_graph()
        .nodes
        .values()
        .find(|n| {
            (n.kind == brightfield_protocol::graph::AssetKind::Source || n.step.is_none())
                && n.kind != brightfield_protocol::graph::AssetKind::Family
                && win.app.spine_rows().iter().any(|r| {
                    r.role == SpineRole::Asset
                        && r.label == n.label
                        && nav_rect.contains(r.rect.center())
                })
        })
        .map(|n| n.label.clone())
        .expect("crosswalk has a visible external input");
    let ext_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == external_label)
        .cloned()
        .expect("external file row in spine");
    win.click(ext_row.rect.center());
    win.settle();
    press_key(&mut win, egui::Key::S, false);
    assert!(
        win.app.protocol_model().picked_step().is_some(),
        "s on an external input must pick its first reading step"
    );

    // Then select a visible produced node by clicking its spine row and press `s`.
    let produced = win
        .app
        .protocol_model()
        .displayed_graph()
        .nodes
        .values()
        .find(|n| {
            n.kind != brightfield_protocol::graph::AssetKind::Source
                && n.step.is_some()
                && win.app.spine_rows().iter().any(|r| {
                    r.role == SpineRole::Asset
                        && r.label == n.label
                        && nav_rect.contains(r.rect.center())
                })
        })
        .map(|n| (n.label.clone(), n.step.clone().unwrap()))
        .expect("crosswalk has a visible produced node");
    let prod_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == produced.0)
        .cloned()
        .expect("produced asset row in spine");
    assert!(
        nav_rect.contains(prod_row.rect.center()),
        "prod_row {:?} at {:?} outside nav_rect {:?}",
        prod_row.label,
        prod_row.rect,
        nav_rect
    );
    win.click(prod_row.rect.center());
    win.settle();
    assert_eq!(
        win.app
            .protocol_model()
            .selected()
            .and_then(|id| win.app.protocol_model().label_of(id)),
        Some(produced.0.as_str()),
        "clicking {} must select it, got pick {:?}",
        produced.0,
        win.app.protocol_model().pick()
    );
    press_key(&mut win, egui::Key::S, false);
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some(produced.1.as_str()),
        "s on a produced node must pick its producing step"
    );
    assert!(win.app.protocol_model().selected().is_none());

    // `y` is a no-op under Pick::Step.
    press_key(&mut win, egui::Key::Y, false);
    assert_eq!(
        win.app.protocol_model().yank_flash(),
        None,
        "y must be a no-op under Pick::Step"
    );

    // S opens StepsSheet on picked_step; j/k keeps picked_step synced; Esc closes sheet.
    press_key(&mut win, egui::Key::S, true);
    assert!(win.app.protocol_model().show_sheet());
    assert_eq!(
        win.app
            .protocol_model()
            .sheet()
            .selected()
            .map(|r| r.name.as_str()),
        Some(produced.1.as_str()),
        "StepsSheet cursor must land on picked_step"
    );
    let before = win.app.protocol_model().sheet().cursor();
    press_key(&mut win, egui::Key::J, false);
    if win.app.protocol_model().sheet().cursor() != before {
        assert_eq!(
            win.app.protocol_model().picked_step().map(String::as_str),
            win.app
                .protocol_model()
                .sheet()
                .selected()
                .map(|r| r.name.as_str())
        );
    } else {
        press_key(&mut win, egui::Key::K, false);
        assert_eq!(
            win.app.protocol_model().picked_step().map(String::as_str),
            win.app
                .protocol_model()
                .sheet()
                .selected()
                .map(|r| r.name.as_str())
        );
    }
    press_key(&mut win, egui::Key::Escape, false);
    assert!(!win.app.protocol_model().show_sheet());
    // Moving with `l` leaves Pick::Step for a neighbouring Pick::Asset.
    press_key(&mut win, egui::Key::L, false);
    assert!(
        win.app.protocol_model().picked_step().is_none(),
        "l must leave Pick::Step for Pick::Asset"
    );
    assert!(win.app.protocol_model().selected().is_some());
}

#[test]
fn step_pick_suppresses_asset_availability_and_inspector_fallback_over_grid() {
    use crate::support::scenes;
    use brightfield_keys::Availability;

    let mut win = scenes::two_tables("step-pick-availability", &[]);
    win.expand_spine();
    let canvas_node = win
        .app
        .canvas_holds()
        .node()
        .cloned()
        .expect("canvas holds a table node");
    assert_eq!(
        win.app.availability_of("pick-step"),
        Some(Availability::Available)
    );
    assert_eq!(
        win.app.availability_of("yank-address"),
        Some(Availability::Available)
    );

    let bands_asset = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .cloned()
        .expect("price_bands merged row");
    win.click(bands_asset.rect.center());
    win.settle();
    win.app
        .focus_pane(PaneKey::new(brightfield_shell::protocol::OUTLINE));
    win.settle();
    win.press("s");
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands")
    );
    assert_eq!(
        win.app.canvas_holds(),
        &brightfield_shell::window::CanvasHolds::Step {
            step: "bands".to_string()
        },
        "picking a step opens CanvasHolds::Step"
    );
    assert!(
        matches!(
            win.app.availability_of("pick-step"),
            Some(Availability::Missing(_))
        ),
        "pick-step must be unavailable under Pick::Step, got {:?}",
        win.app.availability_of("pick-step")
    );
    assert!(
        matches!(
            win.app.availability_of("yank-address"),
            Some(Availability::Missing(_))
        ),
        "yank-address must be unavailable under Pick::Step, got {:?}",
        win.app.availability_of("yank-address")
    );
    assert!(
        !win.app
            .protocol_model()
            .inspector(Some(&canvas_node))
            .present,
        "inspector() must not fall back to canvas_node under Pick::Step"
    );

    // Open the Inspector rail's Step section and verify it renders the step
    // heading cleanly rather than blank InspectorFacts::empty() fields.
    if win.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL) {
        win.press("cmd-alt-b");
    }
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    if !win
        .app
        .inspector_sections()
        .iter()
        .any(|(s, open)| *s == brightfield_shell::inspector::Section::Step && *open)
    {
        win.app
            .toggle_inspector_section(brightfield_shell::inspector::Section::Step);
    }
    win.settle();
    assert!(
        !win.drawn
            .iter()
            .any(|(_, t)| t.eq_ignore_ascii_case("ADDRESS") || t == "external input"),
        "InspectorPane must not draw blank asset fields under Pick::Step: {:?}",
        win.drawn.iter().map(|(_, t)| t).collect::<Vec<_>>()
    );
}

#[test]
fn dashboard_click_in_list_and_graph_rail_opens_dashboard_and_clears_picked_step() {
    use crate::support::scenes;
    use brightfield_shell::window::CanvasHolds;

    let mut win = scenes::two_tables("dashboard-clears-step", &[]);
    win.expand_spine();

    // 1. List width: pick `bands` step via price_bands + `s`, then click the dashboard asset row.
    let bands_asset = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .cloned()
        .expect("price_bands merged row");
    win.click(bands_asset.rect.center());
    win.settle();
    win.app
        .focus_pane(PaneKey::new(brightfield_shell::protocol::OUTLINE));
    win.settle();
    win.press("s");
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands")
    );

    let dashboard_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "dashboard")
        .cloned()
        .expect("dashboard asset row");
    win.click(dashboard_row.rect.center());
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "List dashboard click must open CanvasHolds::Dashboard, got {:?}",
        win.app.canvas_holds()
    );
    assert_eq!(
        win.app.protocol_model().picked_step(),
        None,
        "List dashboard click must clear prior Pick::Step"
    );
    assert!(win.app.protocol_model().selected().is_some());

    // 2. Graph rail width: cycle List -> Graph, move canvas to price_bands
    // grid, then click the dashboard node in the rail DAG.
    win.press("cmd-shift-b");
    assert_eq!(win.app.spine_width(), SpineWidth::Graph);

    // Move canvas away from Dashboard first so the Graph rail click proves it
    // routes back to CanvasHolds::Dashboard.
    let bands_node = win
        .app
        .protocol_doc()
        .rail_graph_nodes
        .iter()
        .find(|n| n.label == "price_bands")
        .cloned()
        .expect("price_bands node in rail graph");
    win.click(bands_node.rect.center());
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::View { .. }),
        "clicking price_bands in Graph rail opens its Grid, got {:?}",
        win.app.canvas_holds()
    );

    // Pick `bands` step via `s` on the selected price_bands node while focused
    // on the Outline pane.
    win.app
        .focus_pane(PaneKey::new(brightfield_shell::protocol::OUTLINE));
    win.settle();
    win.press("s");
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands")
    );

    let dashboard_node = win
        .app
        .protocol_doc()
        .rail_graph_nodes
        .iter()
        .find(|n| n.label == "dashboard")
        .cloned()
        .expect("dashboard node in rail graph");
    win.click(dashboard_node.rect.center());
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "Graph rail dashboard click must open CanvasHolds::Dashboard, got {:?}",
        win.app.canvas_holds()
    );
    assert_eq!(
        win.app.protocol_model().picked_step(),
        None,
        "Graph rail dashboard click must clear prior Pick::Step"
    );
    assert!(win.app.protocol_model().selected().is_some());
}

#[test]
fn unrun_manifest_only_protocol_keeps_step_canvas_across_frames() {
    use brightfield_keys::ribbon::Context;
    use brightfield_shell::spine::Place;
    use brightfield_shell::window::CanvasHolds;

    let mut win = Live::over(crosswalk_boot());
    assert!(win.app.chart_doc().is_empty(), "manifest-only has no chart");
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);

    let step_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step)
        .cloned()
        .expect("crosswalk spine drew at least one step row");
    let step = step_row.label.clone();
    assert!(step_row.control, "step row answers a click");

    win.click(step_row.rect.center());
    for _ in 0..6 {
        win.frame(Vec::new());
    }

    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step { step: step.clone() },
        "Step canvas must stay intact across frames on an unrun manifest-only Protocol"
    );
    assert!(
        win.app
            .open_places()
            .places()
            .contains(&Place::Step(step.clone())),
        "Place::Step({step}) must be recorded in OpenPlaces: {:?}",
        win.app.open_places().places()
    );
    assert_eq!(win.app.status_lead(), format!("{step} \u{b7} Step"));
    assert_eq!(
        win.app.ribbon_context(),
        Some((Context::Step, step.clone()))
    );

    // Clicking the graph chip round-trips to Graph and stays there across frames.
    let chip = win
        .app
        .spine_rows()
        .first()
        .and_then(|head| head.chip)
        .expect("spine head drew the graph chip while on CanvasHolds::Step");
    assert!(chip.live, "graph chip must be live on CanvasHolds::Step");
    win.click(chip.rect.center());
    for _ in 0..6 {
        win.frame(Vec::new());
    }
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Graph,
        "graph chip must switch Step canvas to Graph and stay there"
    );

    // Clicking the graph chip again returns to the Step canvas we left.
    let chip = win
        .app
        .spine_rows()
        .first()
        .and_then(|head| head.chip)
        .expect("spine head drew the graph chip while on Graph");
    assert!(chip.live, "graph chip must stay live to return to Step");
    win.click(chip.rect.center());
    for _ in 0..6 {
        win.frame(Vec::new());
    }
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step { step },
        "second graph chip click must return to CanvasHolds::Step"
    );
}

#[test]
fn alt_cmd_g_on_step_canvas_opens_active_output_grid() {
    use crate::support::scenes;
    use brightfield_keys::Availability;
    use brightfield_shell::node_activity::FocusedNode;
    use brightfield_shell::protocol::{load_protocol_str, NodeView};
    use brightfield_shell::window::CanvasHolds;

    // Step with a tabular output: Alt+Cmd+G switches Step canvas to that output's Grid.
    let mut win = scenes::two_tables("step-alt-cmd-g", &[]);
    win.expand_spine();
    let bands_asset = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .cloned()
        .expect("price_bands merged row");
    win.click(bands_asset.rect.center());
    win.settle();
    win.app
        .focus_pane(PaneKey::new(brightfield_shell::protocol::OUTLINE));
    win.settle();
    win.press("s");
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "bands".to_string()
        }
    );
    let active = win
        .app
        .step_active_output("bands")
        .expect("bands step writes a tabular output");
    assert_eq!(
        win.app.node_in_focus(),
        Some(FocusedNode::Table(active.clone()))
    );
    assert_eq!(
        win.app.availability_of("show-grid"),
        Some(Availability::Available)
    );
    win.press("cmd-alt-g");
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: active,
            view: NodeView::Grid,
        }
    );

    // Step-only check step with no tabular output: node_in_focus() is None and show-grid unavailable.
    let manifest = "\
name: checks_only
engine: duckdb
db: local.duckdb
steps:
  - name: load
    sql: models/load.sql
    produces:
      - prices
  - name: verify_prices
    check: checks/verify_prices.sql
    risk: negative prices should fail review
    depends_on:
      - load
";
    let inputs = load_protocol_str(
        manifest,
        &[
            ("models/load.sql", "SELECT 1 AS price"),
            (
                "checks/verify_prices.sql",
                "SELECT * FROM prices WHERE price < 0",
            ),
        ],
    )
    .expect("load check manifest");
    let mut check_win = Live::over(Boot::protocol(inputs, Flow::Vertical, None));
    let check_row = check_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "verify_prices")
        .cloned()
        .expect("verify_prices check step row");
    check_win.click(check_row.rect.center());
    check_win.settle();
    assert_eq!(
        check_win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "verify_prices".to_string()
        }
    );
    assert_eq!(check_win.app.step_active_output("verify_prices"), None);
    assert_eq!(check_win.app.node_in_focus(), None);
    assert!(
        matches!(
            check_win.app.availability_of("show-grid"),
            Some(Availability::Missing(_))
        ),
        "show-grid must be unavailable on a check-only Step canvas, got {:?}",
        check_win.app.availability_of("show-grid")
    );
}

#[test]
fn graph_width_rail_clicks_expand_folded_stage_tile_and_plumbing_drawer() {
    use brightfield_protocol::graph::AssetKind;
    use brightfield_shell::protocol::load_protocol_str;

    // 10 non-plumbing steps across Acquire, Shape, and Publish so Acquire and
    // Shape start collapsed as StageTiles at rest, plus a pre-join key-clean
    // plumbing drawer attached to the open Publish join anchor.
    let mut manifest = String::from(
        "name: rail_folds\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: fetch_a\n    sql: models/fetch_a.sql\n    stage: acquire\n    produces: [src_a]\n  - name: fetch_b\n    sql: models/fetch_b.sql\n    stage: acquire\n    produces: [src_b]\n",
    );
    let mut models: Vec<(String, String)> = vec![
        (
            "models/fetch_a.sql".to_string(),
            "CREATE TABLE src_a AS SELECT 1 AS id;".to_string(),
        ),
        (
            "models/fetch_b.sql".to_string(),
            "CREATE TABLE src_b AS SELECT 1 AS id;".to_string(),
        ),
    ];
    for i in 1..=7 {
        manifest.push_str(&format!(
            "  - name: shape_{i}\n    sql: models/shape_{i}.sql\n    stage: shape\n    depends_on: [src_a]\n    produces: [shape_{i}]\n"
        ));
        models.push((
            format!("models/shape_{i}.sql"),
            format!("CREATE TABLE shape_{i} AS SELECT id FROM src_a;"),
        ));
    }
    manifest.push_str(
        "  - name: src_a_clean_keys\n    sql: models/src_a_clean_keys.sql\n    tags: [plumbing, pre-join]\n    depends_on: [src_a]\n    produces: [src_a_clean_keys]\n  - name: final_joined\n    sql: models/final_joined.sql\n    depends_on: [src_a_clean_keys, src_b]\n    produces: [final_joined]\n",
    );
    models.push((
        "models/src_a_clean_keys.sql".to_string(),
        "-- brightfield-clean-keys: {\"source_table\":\"src_a\",\"side\":\"left\",\"key_columns\":[\"id\"]}\nCREATE TABLE src_a_clean_keys AS SELECT id FROM src_a;".to_string(),
    ));
    models.push((
        "models/final_joined.sql".to_string(),
        "-- brightfield-join: {\"left_table\":\"src_a\",\"right_table\":\"src_b\",\"kind\":\"left\"}\nCREATE TABLE final_joined AS SELECT a.id FROM src_a_clean_keys a LEFT JOIN src_b b USING (id);".to_string(),
    ));
    let model_refs: Vec<(&str, &str)> = models
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let inputs = load_protocol_str(&manifest, &model_refs).expect("load rail_folds manifest");
    let mut win = Live::over(Boot::protocol(inputs, Flow::Vertical, None));
    // Give plenty of height so every rail graph tile and drawer strip fits
    // without vertical scrolling.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 1400.0));
    win.settle();

    // Switch navigator rail from List to Graph width.
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Graph);

    // 1. Click a folded StageTile in the rail Graph and assert it expands.
    let stage_tile = win
        .app
        .rail_graph_nodes()
        .iter()
        .find(|n| {
            win.app
                .protocol_model()
                .displayed_graph()
                .nodes
                .get(&n.id)
                .is_some_and(|node| node.kind == AssetKind::StageTile)
        })
        .cloned()
        .expect("at least one collapsed StageTile drawn in SpineWidth::Graph");
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&stage_tile.id),
        "StageTile {} starts collapsed",
        stage_tile.id
    );
    win.click(stage_tile.rect.center());
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&stage_tile.id),
        "clicking StageTile {} in SpineWidth::Graph must expand it in FoldState",
        stage_tile.id
    );

    // 2. Click a collapsed plumbing drawer footer strip in the rail Graph and
    // assert it expands.
    let drawer = win
        .app
        .rail_graph_drawers()
        .first()
        .cloned()
        .expect("collapsed plumbing drawer footer drawn in SpineWidth::Graph");
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&drawer.anchor),
        "plumbing drawer on {} starts collapsed",
        drawer.anchor
    );
    win.click(drawer.rect.center());
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&drawer.anchor),
        "clicking plumbing drawer footer on {} in SpineWidth::Graph must expand it in FoldState",
        drawer.anchor
    );
}

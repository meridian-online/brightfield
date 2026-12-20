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
    let mut win = Live::over(crosswalk_boot());
    let expected_steps: Vec<String> = win
        .app
        .protocol_model()
        .spine_with_joins()
        .rows
        .iter()
        .filter(|r| matches!(r.role, SpineRole::Step | SpineRole::Model))
        .map(|r| r.label.clone())
        .collect();
    assert!(
        expected_steps.len() >= 2,
        "fixture needs at least two steps to test focus movement, got {expected_steps:?}"
    );

    // List -> Graph -> Thin.
    win.press_cmd_shift_b();
    win.press_cmd_shift_b();
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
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
        "Thin width must show one mark per step in spine order"
    );
    let focused_before: Vec<_> = marks.iter().filter(|m| m.focused).collect();
    assert_eq!(
        focused_before.len(),
        1,
        "Thin width must mark the one focused step, got {focused_before:?}"
    );

    // Clicking another step's mark focuses that step and moves the focused mark.
    let other = marks
        .iter()
        .find(|m| !m.focused)
        .expect("at least one unfocused step mark")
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
        !rows.iter().any(|r| r.role == SpineRole::View),
        "List spine must not emit redundant SpineRole::View sub-rows: {:?}",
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
    use crate::support::scenes;
    use brightfield_keys::Availability;
    use brightfield_shell::protocol::OUTLINE;

    let mut win = scenes::two_tables("list-step-dd", &[]);
    win.expand_spine();
    let bands_step = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "bands")
        .cloned()
        .expect("bands step row");
    assert!(bands_step.control, "step row must be clickable");
    win.click(bands_step.rect.center());
    win.settle();

    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands")
    );
    assert!(win.app.protocol_model().selected().is_none());
    let spine = win.app.protocol_model().spine();
    let matching: Vec<_> = spine
        .iter()
        .filter(|r| r.role == SpineRole::Step && r.label == "bands")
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
        win.app.protocol_model().is_removing("bands"),
        "d d under Pick::Step with Spine focused must draft step removal"
    );
}

#[test]
fn s_key_on_graph_picks_step_drills_part_and_syncs_steps_sheet() {
    let mut win = Live::over(crosswalk_boot());
    let total_nodes = win.app.protocol_model().displayed_graph().nodes.len();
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

    // Enter drills scope_graph to the step's part; Esc pops back keeping Pick::Step.
    press_key(&mut win, egui::Key::Enter, false);
    assert!(win.app.protocol_model().is_drilled());
    assert!(
        win.app.protocol_model().displayed_graph().nodes.len() < total_nodes,
        "Enter on Pick::Step must narrow scope_graph to the step's part"
    );
    press_key(&mut win, egui::Key::Escape, false);
    assert!(!win.app.protocol_model().is_drilled());
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some(produced.1.as_str())
    );

    // S opens StepsSheet on picked_step; j/k keeps picked_step synced.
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
}

#[test]
fn nested_step_drill_then_asset_drill_and_esc_leaves_no_stranded_breadcrumb() {
    let mut win = Live::over(crosswalk_boot());
    let press_key = |win: &mut Live, key: egui::Key| {
        win.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        win.settle();
    };
    let nav_rect = win
        .app
        .region_rect(arrangement::NAVIGATOR_RAIL)
        .expect("navigator rail");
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
        .expect("produced asset row");
    win.click(prod_row.rect.center());
    win.settle();

    // Pick step with `s`, confirm `y` is a no-op under Pick::Step.
    press_key(&mut win, egui::Key::S);
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some(produced.1.as_str())
    );
    press_key(&mut win, egui::Key::Y);
    assert_eq!(
        win.app.protocol_model().yank_flash(),
        None,
        "y must be a no-op under Pick::Step"
    );

    // Enter drills into the step's part, `l` returns to Pick::Asset, Enter
    // replaces the step drill with an asset lineage drill, and Esc pops that
    // breadcrumb cleanly with nothing stranded.
    press_key(&mut win, egui::Key::Enter);
    assert!(win.app.protocol_model().is_drilled());
    assert!(win.app.protocol_model().breadcrumb().is_empty());

    press_key(&mut win, egui::Key::L);
    assert!(
        win.app.protocol_model().picked_step().is_none(),
        "l must leave Pick::Step for Pick::Asset"
    );
    let drilled_node = win
        .app
        .protocol_model()
        .selected()
        .cloned()
        .expect("l selected a neighbour asset");

    press_key(&mut win, egui::Key::Enter);
    assert!(win.app.protocol_model().is_drilled());
    assert_eq!(win.app.protocol_model().breadcrumb().len(), 1);
    assert_eq!(
        win.app.protocol_model().selected(),
        Some(&drilled_node),
        "nested Enter drilled into the selected asset"
    );

    press_key(&mut win, egui::Key::Escape);
    assert!(
        !win.app.protocol_model().is_drilled(),
        "Esc must exit the nested asset drill back to the full graph"
    );
    assert!(
        win.app.protocol_model().breadcrumb().is_empty(),
        "Esc must not strand the nested node on nav.breadcrumb(): {:?}",
        win.app.protocol_model().breadcrumb()
    );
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

    let bands_step = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "bands")
        .cloned()
        .expect("bands step row");
    win.click(bands_step.rect.center());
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
        "clicking a List step row opens CanvasHolds::Step"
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

    // 1. List width: pick a step, then click the dashboard asset row.
    let bands_step = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "bands")
        .cloned()
        .expect("bands step row");
    win.click(bands_step.rect.center());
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

    // 2. Graph rail width: switch canvas to price_bands grid, pick `bands`
    // step, cycle List -> Graph, and click the dashboard node in the rail DAG.
    // (Generated dashboards have no producing step, so Thin width has no dot
    // for them; Thin's row_pages() arm mirrors List and Graph in
    // ProtocolDoc::draw_thin_spine.)
    let bands_step = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "bands")
        .cloned()
        .expect("bands step row");
    win.click(bands_step.rect.center());
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands")
    );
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
    let bands_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "bands")
        .cloned()
        .expect("bands step row");
    win.click(bands_row.rect.center());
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

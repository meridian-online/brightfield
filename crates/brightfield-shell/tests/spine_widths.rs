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

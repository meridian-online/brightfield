//! Fitting the graph to its pane: one key brings the whole of it into view from
//! every fold state and both flows, and what is drawn small still answers the
//! pointer where it is drawn.

use brightfield_keys::Availability;
use brightfield_protocol::layout::Flow;
use brightfield_render::asset_scene::detail::GraphDetail;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::harness::{click_at, key_down};

const EDGAR: &str = "../../examples/protocol/edgar_gleif/arcform.yaml";

struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn open(flow: Flow, size: egui::Vec2) -> Self {
        let inputs = load_protocol_offline(EDGAR).expect("load edgar_gleif offline");
        let mut live = Self {
            app: MeridianApp::headless(Boot::protocol(inputs, flow, None), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, size),
        };
        live.run(vec![Vec::new(); 3]);
        live
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = Vec::new();
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            shapes = self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes;
        }
        shapes
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![vec![key_down(key)], Vec::new(), Vec::new()]);
    }

    fn pane(&self) -> egui::Rect {
        self.app.canvas_viewport().expect("the graph pane drew")
    }

    /// Whether the graph's far corner lies inside the pane that draws it.
    fn whole_graph_in_pane(&self) -> bool {
        let (layout, scale) = (self.app.protocol_model().layout(), self.app.graph_scale());
        let drawn = egui::vec2(layout.width as f32, layout.height as f32) * scale;
        drawn.x <= self.pane().width() && drawn.y <= self.pane().height()
    }

    /// Where the pane draws the centre of `id`, with nothing scrolled.
    fn centre_of(&self, id: &str) -> egui::Pos2 {
        let rect = &self.app.protocol_model().layout().positions[id];
        let centre = egui::vec2(
            (rect.x + rect.width / 2.0) as f32,
            (rect.y + rect.height / 2.0) as f32,
        );
        self.pane().min + centre * self.app.graph_scale()
    }
}

const LAPTOP: egui::Vec2 = egui::vec2(1440.0, 920.0);

#[test]
fn one_key_brings_the_whole_graph_in_from_every_fold_state_and_flow() {
    let mut overflowed = 0;
    for flow in [Flow::Vertical, Flow::Horizontal] {
        for fold in ["resting", "everything open", "everything and the CTEs open"] {
            let mut win = Live::open(flow, LAPTOP);
            if fold != "resting" {
                win.app.protocol_model_mut().expand_all_folds();
            }
            if fold.ends_with("CTEs open") {
                let model = win.app.protocol_model_mut();
                let nodes = &model.displayed_graph().nodes;
                let steps = nodes.values().filter_map(|n| n.step.clone()).collect();
                model.fold_state.cte_expanded = steps;
                model.rebuild_folded();
            }
            win.run(vec![Vec::new(); 2]);
            overflowed += usize::from(!win.whole_graph_in_pane());

            win.press(egui::Key::F);
            assert!(win.whole_graph_in_pane(), "{flow:?}, {fold}");

            // It holds through a fold and a flip made while it is on.
            win.app.protocol_model_mut().reset_compact();
            win.press(egui::Key::T);
            assert!(win.whole_graph_in_pane(), "{flow:?}, {fold}, then flipped");

            win.press(egui::Key::F);
            assert_eq!(win.app.graph_scale(), 1.0, "the key also goes back");
        }
    }
    assert!(overflowed >= 4, "only {overflowed} states needed fitting");
}

#[test]
fn neither_key_does_anything_to_a_graph_the_steps_sheet_covers() {
    let mut win = Live::open(Flow::Horizontal, LAPTOP);
    win.app
        .protocol_model_mut()
        .dispatch("open-steps-sheet", None);
    win.press(egui::Key::F);
    assert!(!win.app.protocol_model().fits_graph());
    win.press(egui::Key::T);
    assert_eq!(win.app.protocol_model().flow(), Flow::Horizontal);
    for verb in ["fit-graph", "flip-flow"] {
        let Some(Availability::Missing(why)) = win.app.availability_of(verb) else {
            panic!("{verb} is offered over the Steps sheet");
        };
        assert!(why.contains("Close the Steps sheet"), "{why}");
    }
    win.app
        .protocol_model_mut()
        .dispatch("open-steps-sheet", None);
    win.run(vec![Vec::new()]);
    assert_eq!(
        win.app.availability_of("fit-graph"),
        Some(Availability::Available)
    );
    win.press(egui::Key::F);
    assert!(win.app.protocol_model().fits_graph());
    win.press(egui::Key::T);
    assert_eq!(win.app.protocol_model().flow(), Flow::Vertical);
}

#[test]
fn a_fitted_graph_follows_its_pane_when_the_window_is_resized() {
    let mut win = Live::open(Flow::Horizontal, LAPTOP);
    win.press(egui::Key::F);
    let before = win.app.graph_scale();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 760.0));
    win.run(vec![Vec::new(); 2]);
    assert!(win.app.graph_scale() < before);
    assert!(win.whole_graph_in_pane());
}

#[test]
fn a_node_drawn_as_its_name_is_picked_and_named_where_it_is_drawn() {
    let mut win = Live::open(Flow::Horizontal, LAPTOP);
    win.app.protocol_model_mut().expand_all_folds();
    win.press(egui::Key::F);
    assert_eq!(
        GraphDetail::for_scale(win.app.graph_scale()),
        GraphDetail::Names,
        "at {}",
        win.app.graph_scale()
    );
    assert!(win.app.canvas_chips().is_empty() && win.app.canvas_drawers().is_empty());

    let last = {
        let layout = win.app.protocol_model().layout();
        let far = |id: &&String| layout.positions[*id].x as i64;
        layout.positions.keys().max_by_key(far).unwrap().clone()
    };
    let at = win.centre_of(&last);
    win.run(vec![click_at(at), Vec::new()]);
    assert_eq!(win.app.protocol_model().selected(), Some(&last));

    let label = win.app.protocol_model().displayed_graph().nodes[&last]
        .label
        .clone();
    let named = |shapes: &[egui::epaint::ClippedShape]| {
        shapes.iter().any(|s| match &s.shape {
            egui::Shape::Text(t) => t.galley.text() == label && win_near(t.pos, at),
            _ => false,
        })
    };
    let shapes = win.run(vec![vec![egui::Event::PointerMoved(at)]; 90]);
    assert!(named(&shapes), "hovering {last} does not say {label:?}");
}

/// Whether `pos` is where a tooltip for the pointer at `at` would be.
fn win_near(pos: egui::Pos2, at: egui::Pos2) -> bool {
    pos.distance(at) < 400.0
}

#[test]
fn a_click_on_a_stage_goes_to_full_size_at_that_stage() {
    let mut win = Live::open(Flow::Horizontal, LAPTOP);
    win.app.protocol_model_mut().expand_all_folds();
    win.press(egui::Key::F);
    // No Protocol that ships is wide enough for this drawing on a laptop, so
    // the pane is made narrow enough instead.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 700.0));
    win.run(vec![Vec::new(); 3]);
    assert_eq!(
        GraphDetail::for_scale(win.app.graph_scale()),
        GraphDetail::Stages,
        "at {} in {:?}",
        win.app.graph_scale(),
        win.pane()
    );
    let hull = win
        .app
        .protocol_model()
        .stage_hulls()
        .pop()
        .expect("a stage");
    let target = hull.nodes[0].clone();
    let at = win.centre_of(&target);
    win.run(vec![click_at(at), Vec::new(), Vec::new()]);
    assert_eq!(win.app.graph_scale(), 1.0);
    let picked = win.app.protocol_model().selected().cloned();
    assert!(
        picked.as_ref().is_some_and(|id| hull.nodes.contains(id)),
        "{picked:?} is not in the stage clicked"
    );
}

/// The pane past the end of a graph smaller than it is ground as much as the
/// gaps between the cards.
#[test]
fn a_click_on_the_pane_beyond_a_small_graph_lets_go_of_the_choice() {
    let mut win = Live::open(Flow::Horizontal, LAPTOP);
    win.press(egui::Key::F);
    let model = win.app.protocol_model();
    let node = model.layout().positions.keys().next().cloned();
    win.app
        .protocol_model_mut()
        .select_id(node.expect("a node is drawn"));
    win.run(vec![Vec::new(); 2]);
    assert!(win.app.protocol_model().has_choice());

    let (layout, scale) = (win.app.protocol_model().layout(), win.app.graph_scale());
    let foot = win.pane().top() + layout.height as f32 * scale;
    let below = egui::pos2(win.pane().center().x, win.pane().bottom() - 20.0);
    assert!(below.y > foot + 20.0, "the graph fills its pane");
    win.run(vec![click_at(below), Vec::new()]);
    assert!(!win.app.protocol_model().has_choice());
}

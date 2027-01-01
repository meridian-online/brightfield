//! The DAG canvas pane: raster presentation, selection framing, canvas hit
//! testing.

use brightfield_keys::BindingContext;
use brightfield_protocol::graph::{AssetId, AssetKind};
use brightfield_protocol::layout::{Layout, Rect};
use brightfield_render::asset_scene::detail::{GraphDetail, StageHull};
use brightfield_render::asset_scene::motion::{
    ambient_field_opacity, ambient_field_segments, edge_dot_radius, edge_dots_at_time,
    has_animatable_edges, AmbientFieldMode, AMBIENT_LINE_WIDTH, AMBIENT_STATIC_TIME_MS,
};
use brightfield_render::asset_scene::{AssetInk, Emphasis};
use brightfield_workbench::{Affordance, EmptyState, Item, ItemCtx, ItemId, Subject};
use meridian_design::spacing;

use crate::starts;

use super::nav::FIT_GRAPH;
use super::spine::NodeView;
use super::{CanvasChipDrawn, CanvasDrawerDrawn, ProtocolDoc, ProtocolModel, CANVAS, ICON_CANVAS};

/// The DAG canvas: the presented Vello raster in a scroll area, with the
/// keyboard cursor ringed and click → select hit-testing.
pub(super) struct CanvasPane;

impl Item<ProtocolDoc> for CanvasPane {
    fn item_id(&self) -> ItemId {
        CANVAS
    }

    /// The protocol view's **front door**.
    ///
    /// Reached by switching to this view on a launch that named no manifest,
    /// so its prose cannot assume one was opened. The affordance opens the
    /// crosswalk that ships with the binary — see [`crate::starts`] for why it
    /// is an `Action::Open` and not a verb.
    ///
    /// The crosswalk is a manifest with no run behind it, which is the artifact
    /// class [`super::run_less_manifest_refusal`] gates. It is not exempted here by
    /// being shipped: it is exempted because its label carries
    /// [`starts::RUN_LESS_MARK`], which is the disclosure
    /// [`super::OFFLINE_VAR`] exists to force, made where the user is looking. That
    /// label is read straight off the [`starts::Start`], so the button and the
    /// exemption cannot say different things.
    ///
    /// The disclosure is made **here**, once, and the layout file remembers the
    /// pick — a later launch reopens the crosswalk without drawing this pane at
    /// all. [`super::run_less_manifest_refusal`] states that half of the rule.
    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        if !doc.model.displayed_graph().nodes.is_empty() {
            return None;
        }
        let mut empty = EmptyState::new(
            ICON_CANVAS,
            "Nothing to draw",
            "No Protocol is open, or this one has no tables or steps yet. \
             Start from the example below.",
        );
        if let Some(start) = starts::for_pane(CANVAS) {
            empty = empty.with_next(Affordance::open(start.label, start.id));
        }
        Some(empty)
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Canvas", ICON_CANVAS, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // Recorded *before* the texture check and *outside* the scroll area, so
        // a headless document still reports the box the dock gave this pane.
        // See `ProtocolDoc::viewport`.
        let viewport = ui.max_rect();
        let before = doc.viewport.replace(viewport);
        // The raster was made for the box of the frame before. While the graph
        // is fitted, a new box is a new scale, which the next frame rasters.
        if doc.model.fits_graph() && before != doc.viewport {
            cx.request_repaint();
        }
        let scale = doc.graph_scale();
        let detail = GraphDetail::for_scale(scale);
        let dark = ui.visuals().dark_mode;
        let palette = AssetInk::for_mode(dark);
        let motion_enabled = doc.window_focused && !doc.reduce_motion;
        let motion_running = motion_enabled && !doc.overlay_open;
        let raw_secs = ui.input(|i| i.time);
        let now_secs = if let Some(forced) = doc.motion_time_override {
            forced
        } else if motion_running || (motion_enabled && !doc.was_overlay_open) {
            doc.last_active_motion_secs = raw_secs;
            raw_secs
        } else {
            doc.last_active_motion_secs
        };
        doc.was_overlay_open = doc.overlay_open;

        // Reset per-frame motion stats before painting this frame's layers.
        doc.last_flow_dots_drawn = 0;
        doc.last_ambient_segments_drawn = 0;
        doc.last_motion_requested_repaint = false;

        // Layer 0 (behind the cached node texture): optional ambient vector
        // field, off by default until enabled in Preferences. Painted on the
        // canvas ground across the pane viewport before ScrollArea paints the
        // transparent graph texture so the node scene is never re-encoded per
        // frame.
        if doc.ambient_field && viewport.width() > 0.0 && viewport.height() > 0.0 {
            let bg_painter = ui.painter().with_clip_rect(viewport);
            bg_painter.rect_filled(viewport, 0.0, peniko_to_color32(palette.canvas, 1.0));
            let (t_ms, field_mode) = if doc.reduce_motion {
                (AMBIENT_STATIC_TIME_MS, AmbientFieldMode::StaticSnapshot)
            } else if motion_running {
                let ms = now_secs * 1000.0;
                doc.ambient_state.last_time_ms = ms;
                (ms, AmbientFieldMode::Animated)
            } else {
                (doc.ambient_state.last_time_ms, AmbientFieldMode::Frozen)
            };
            let segments = ambient_field_segments(
                &mut doc.ambient_state,
                viewport.width(),
                viewport.height(),
                t_ms,
                field_mode,
            );
            let stroke = egui::Stroke::new(
                AMBIENT_LINE_WIDTH,
                peniko_to_color32(palette.ambient_field, ambient_field_opacity(dark)),
            );
            let origin = viewport.min;
            let shapes: Vec<egui::Shape> = segments
                .iter()
                .map(|seg| {
                    egui::Shape::line_segment(
                        [
                            origin + egui::vec2(seg.a[0], seg.a[1]),
                            origin + egui::vec2(seg.b[0], seg.b[1]),
                        ],
                        stroke,
                    )
                })
                .collect();
            doc.last_ambient_segments_drawn = shapes.len();
            bg_painter.extend(shapes);
        }

        // No device behind this document draws no image, and that is the whole
        // of what a missing device costs: a headless document is a test
        // fixture, and its pane is blank rather than apologetic because a
        // message here would be chrome nobody sees. **Where the pane's content
        // sits, and what a click on it resolves to, are facts about the layout
        // and not about the device** — so they are worked out either way, which
        // is what lets a headless frame be clicked.
        let texture = doc.canvas.texture();
        let (w, h) = {
            let l = doc.model.layout();
            (l.width as f32 * scale, l.height as f32 * scale)
        };
        let mut chips: Vec<CanvasChipDrawn> = Vec::new();
        let mut drawers: Vec<CanvasDrawerDrawn> = Vec::new();
        let mut hit: Option<CanvasHit> = None;
        let mut stage: Option<StageHull> = None;
        let mut double_clicked = false;
        let mut clicked_ground = false;
        let mut flow_dots_drawn = 0usize;
        let mut has_animated_edges = false;
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The pane beyond a graph smaller than it is ground too. Sensed
                // first, so the graph's own rectangle lies over it.
                let beyond = ui.interact(
                    viewport.intersect(ui.clip_rect()),
                    ui.id().with("graph-ground"),
                    egui::Sense::click_and_drag(),
                );
                if beyond.clicked() {
                    // The second click of a double click that opened a fold was
                    // aimed at the tile, which the new layout moved.
                    let aimed_at_a_tile = std::mem::take(&mut doc.fold_toggle_consumed_click)
                        && beyond.double_clicked();
                    clicked_ground = !aimed_at_a_tile;
                }
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click_and_drag());
                if let Some(texture) = texture {
                    egui::Image::new((texture, rect.size()))
                        .tint(egui::Color32::WHITE)
                        .paint_at(ui, rect);
                }
                // Layer 2 (over the cached edges): idle flow-direction dots.
                // Drawn only while the window has focus and reduced motion is
                // off, leaving the static arrowheads as the still frame
                // otherwise. Dot ink comes from chrome tokens (`AssetInk`).
                if motion_enabled && detail != GraphDetail::Stages {
                    let path = doc.model.graph_path();
                    let emphasis = Emphasis {
                        picked_step: doc.model.picked_step(),
                        filter_matches: Some(&doc.model.filter_matches),
                        path: Some(&path),
                    };
                    has_animated_edges = has_animatable_edges(doc.model.layout(), emphasis, scale);
                    let dots = edge_dots_at_time(doc.model.layout(), emphasis, scale, now_secs);
                    let radius = edge_dot_radius(scale);
                    let clip = ui.clip_rect().expand(radius + 2.0);
                    let painter = ui.painter();
                    for dot in dots {
                        if dot.alpha <= 0.01 {
                            continue;
                        }
                        let pos = rect.min + egui::vec2(dot.x as f32, dot.y as f32) * scale;
                        if !clip.contains(pos) {
                            continue;
                        }
                        let base_ink = if dot.picked {
                            palette.pick_edge()
                        } else {
                            palette.flow_dot
                        };
                        painter.circle_filled(pos, radius, peniko_to_color32(base_ink, dot.alpha));
                        flow_dots_drawn += 1;
                    }
                }
                // Where the raster's chips landed on screen, recorded from the
                // origin this frame gave the image — so a scrolled canvas
                // reports where a chip is rather than where it would be at rest.
                // A smaller drawing than the cards has neither chips nor drawers.
                let cards = detail == GraphDetail::Cards;
                for (id, drawn) in doc.model.layout().view_chips.iter().filter(|_| cards) {
                    for chip in drawn {
                        if let Some(view) = NodeView::from_label(&chip.label) {
                            chips.push(CanvasChipDrawn {
                                node: id.clone(),
                                view,
                                rect: node_rect(rect.min, &chip.rect, scale),
                            });
                        }
                    }
                }
                for (anchor, drawer_rect) in
                    doc.model.layout().drawer_rects.iter().filter(|_| cards)
                {
                    drawers.push(CanvasDrawerDrawn {
                        anchor: anchor.clone(),
                        rect: node_rect(rect.min, drawer_rect, scale),
                    });
                }

                // The keyboard cursor, ringed with the design system's ONE
                // focus ring — `meridian-egui`'s, the same primitive every
                // Meridian surface draws, reading its mode from the themed
                // context. This was the last shell call site of the workbench
                // chrome's second ring implementation; the hand-rolled 2px
                // stroke at a 4px radius both replaced matched nothing else
                // in the product.
                // `selection_site`, not `selected`: when a stage, group,
                // family, or plumbing-drawer fold is collapsed, the selection
                // can name a node the fold absorbed, which the rail and the
                // Inspector still answer for while the canvas has no rectangle
                // for it. The ring goes on the node or tile it folded into.
                if let Some(sel) = doc.model.selection_site() {
                    let stage = (detail == GraphDetail::Stages)
                        .then(|| doc.model.stage_hulls())
                        .and_then(|hulls| hulls.into_iter().find(|h| h.nodes.contains(&sel)));
                    let node = doc.model.layout().positions.get(&sel).cloned();
                    // A stage drawn as one shape is ringed whole.
                    if let Some(node) = stage.map(|h| h.rect).or(node) {
                        let r = node_rect(rect.min, &node, scale);
                        meridian_egui::widgets::focus_ring(ui, r, meridian_design::radius::CONTROL);
                        frame_selection(ui, doc, cx, r, None);
                    }
                } else if let Some(step) = doc.model.picked_step() {
                    let part_rect = doc
                        .model
                        .step_part_nodes(step)
                        .into_iter()
                        .filter_map(|id| doc.model.layout().positions.get(&id))
                        .map(|nr| node_rect(rect.min, nr, scale))
                        .reduce(|acc, r| acc.union(r));
                    if let Some(r) = part_rect {
                        frame_selection(ui, doc, cx, r, Some(egui::Align::Center));
                    }
                }

                // Click → hit-test canvas-local coords against the layout. A
                // chip moves the canvas, a single click on a card moves the
                // selection, and a double-click on a tabular card opens its
                // Grid view directly.
                let at = |p: egui::Pos2| {
                    (
                        f64::from((p.x - rect.min.x) / scale),
                        f64::from((p.y - rect.min.y) / scale),
                    )
                };
                if let Some(p) = resp.hover_pos().filter(|_| !cards) {
                    let (lx, ly) = at(p);
                    if let Some(name) = name_at(&doc.model, detail, lx, ly) {
                        resp.clone().on_hover_text_at_pointer(name);
                    }
                }
                let mut clicked_canvas = false;
                if resp.double_clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let (lx, ly) = at(p);
                        stage = stage_at(&doc.model, detail, lx, ly);
                        hit = hit_test(doc.model.layout(), detail, lx, ly);
                        double_clicked = true;
                        clicked_canvas = true;
                    }
                } else if resp.clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let (lx, ly) = at(p);
                        stage = stage_at(&doc.model, detail, lx, ly);
                        hit = hit_test(doc.model.layout(), detail, lx, ly);
                        clicked_canvas = true;
                    }
                }
                if clicked_canvas && double_clicked && doc.fold_toggle_consumed_click {
                    // Click 1 already toggled a folded tile or drawer footer and
                    // rebuilt the layout; ignore click 2 so it cannot toggle an
                    // unrelated tile, open a tabular node's Grid or go into a stage.
                    doc.fold_toggle_consumed_click = false;
                    hit = None;
                    stage = None;
                } else if clicked_canvas && !double_clicked {
                    doc.fold_toggle_consumed_click = false;
                    clicked_ground = hit.is_none() && stage.is_none();
                }
            });
        doc.canvas_chips = chips;
        doc.canvas_drawers = drawers;
        doc.last_flow_dots_drawn = flow_dots_drawn;
        // Gate repaint scheduling on edge eligibility (`has_animated_edges`)
        // rather than `flow_dots_drawn > 0` so a single-edge or scrolled graph
        // keeps repainting when its dot passes through the `alpha <= 0.01`
        // fade-out dead zone at an edge endpoint
        // (`single_edge_protocol_keeps_repainting_across_dot_fade_dead_zone`).
        doc.last_motion_requested_repaint =
            motion_running && (doc.ambient_field || has_animated_edges);
        // A stage's shape has no node of its own to select, so a click on it
        // goes in: full size, at the stage's first node, which the reader did
        // not choose.
        if let Some(first) = stage.and_then(|s| s.nodes.into_iter().next()) {
            doc.model.select_id(first);
            doc.model.let_go_of_choice();
            doc.model.dispatch(FIT_GRAPH, None);
            // The second click of a double click lands on the full-size graph,
            // which it was not aimed at.
            doc.fold_toggle_consumed_click = !double_clicked;
            cx.request_repaint();
            return;
        }
        match hit {
            Some(CanvasHit::Drawer(anchor)) => {
                doc.fold_toggle_consumed_click = !double_clicked;
                doc.model.toggle_drawer_fold(&anchor);
                cx.request_repaint();
            }
            Some(CanvasHit::Node(id)) => {
                let kind = doc.model.displayed_graph().nodes.get(&id).map(|n| n.kind);
                match kind {
                    Some(AssetKind::StageTile) => {
                        doc.fold_toggle_consumed_click = !double_clicked;
                        doc.model.select_id(id.clone());
                        doc.model.toggle_stage_fold(&id);
                        cx.request_repaint();
                    }
                    Some(AssetKind::GroupTile) => {
                        doc.fold_toggle_consumed_click = !double_clicked;
                        doc.model.select_id(id.clone());
                        doc.model.toggle_group_fold(&id);
                        cx.request_repaint();
                    }
                    Some(AssetKind::Family) => {
                        doc.fold_toggle_consumed_click = !double_clicked;
                        doc.model.select_id(id.clone());
                        doc.model.toggle_family_fold(&id);
                        cx.request_repaint();
                    }
                    _ => {
                        if doc.model.is_report_node(&id) {
                            doc.canvas_pick =
                                Some(crate::window::CanvasHolds::Report { node: id.clone() });
                            cx.request_repaint();
                        } else if double_clicked
                            && doc.model.has_views()
                            && doc.model.is_tabular_node(&id)
                        {
                            doc.canvas_pick = Some(crate::window::CanvasHolds::View {
                                node: id.clone(),
                                view: NodeView::Grid,
                            });
                            cx.request_repaint();
                        } else {
                            cx.request_repaint();
                        }
                        doc.model.select_id(id);
                    }
                }
            }
            // The same channel a view row in the rail reports through, so the
            // window has one writer of what the canvas holds however the
            // gesture arrived.
            Some(CanvasHit::Chip(node, view)) => {
                doc.canvas_pick = Some(crate::window::CanvasHolds::View { node, view });
                cx.request_repaint();
            }
            // A click on the ground beside the cards lets go of the choice.
            None => {
                if clicked_ground && doc.model.let_go_of_choice() {
                    cx.request_repaint();
                }
            }
        }
    }
}

/// Frame follows selection: after a keyboard move, if the selected node has
/// scrolled out of the viewport (or is within a small margin of an edge), pan it
/// back into frame. A node that is already comfortably visible is left alone, so
/// manual scrolling is never fought.
fn frame_selection(
    ui: &mut egui::Ui,
    doc: &ProtocolDoc,
    cx: &ItemCtx<'_>,
    node: egui::Rect,
    align: Option<egui::Align>,
) {
    let frame_gen = doc.model.frame_gen();
    let framed_id = egui::Id::new(("proto-canvas-framed-gen", cx.tile));
    let last_framed = ui.ctx().data(|d| d.get_temp::<u64>(framed_id)).unwrap_or(0);
    if frame_gen == last_framed {
        return;
    }
    let margin = spacing::SPACE_7;
    let vis = ui.clip_rect();
    let out_of_frame = node.min.x < vis.min.x + margin
        || node.max.x > vis.max.x - margin
        || node.min.y < vis.min.y + margin
        || node.max.y > vis.max.y - margin;
    if out_of_frame {
        ui.scroll_to_rect(node.expand(margin), align);
    }
    ui.ctx().data_mut(|d| d.insert_temp(framed_id, frame_gen));
}

fn node_rect(origin: egui::Pos2, r: &Rect, scale: f32) -> egui::Rect {
    egui::Rect::from_min_size(
        origin + egui::vec2(r.x as f32, r.y as f32) * scale,
        egui::vec2(r.width as f32, r.height as f32) * scale,
    )
}

/// Convert a straight-alpha Vello `peniko::Color` into an `egui::Color32`,
/// scaling its alpha channel by `alpha_scale`.
fn peniko_to_color32(c: peniko::Color, alpha_scale: f32) -> egui::Color32 {
    let [r, g, b, a] = c.components;
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(to_u8(r), to_u8(g), to_u8(b), to_u8(a * alpha_scale))
}

/// What the pointer over `(lx, ly)` is on, by its full name: the drawings below
/// the cards cut names short or leave them off.
fn name_at(model: &ProtocolModel, detail: GraphDetail, lx: f64, ly: f64) -> Option<String> {
    if let Some(stage) = stage_at(model, detail, lx, ly) {
        return Some(stage.label);
    }
    let CanvasHit::Node(id) = hit_test(model.layout(), detail, lx, ly)? else {
        return None;
    };
    Some(model.displayed_graph().nodes.get(&id)?.label.clone())
}

/// The stage drawn at `(lx, ly)`, at the drawing that has stages: the smallest
/// where two overlap, since the larger can be reached beside it.
fn stage_at(model: &ProtocolModel, detail: GraphDetail, lx: f64, ly: f64) -> Option<StageHull> {
    if detail != GraphDetail::Stages {
        return None;
    }
    model
        .stage_hulls()
        .into_iter()
        .filter(|hull| inside(&hull.rect, lx, ly))
        .min_by(|a, b| a.area().total_cmp(&b.area()))
}

/// What a click on the DAG canvas landed on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CanvasHit {
    /// A node's card — clicking a collapsed tile/family expands its fold;
    /// clicking a regular node selects it (clicking a Report node also opens
    /// the Report, and double-clicking a tabular node opens its Grid).
    Node(AssetId),
    /// One of a node's **view chips**, which sits inside that node's card and
    /// is resolved before it. The click moves the canvas rather than the
    /// selection.
    Chip(AssetId, NodeView),
    /// An anchor node's collapsed plumbing drawer footer strip, checked before
    /// node cards so clicking the footer expands the drawer cleanly.
    Drawer(AssetId),
}

/// Whether `(lx, ly)` is inside `r`.
fn inside(r: &Rect, lx: f64, ly: f64) -> bool {
    lx >= r.x && lx <= r.x + r.width && ly >= r.y && ly <= r.y + r.height
}

/// What the canvas has at `(lx, ly)`, in canvas-local coordinates.
///
/// **Chips and drawer footers before cards, and the order is the whole of it.**
/// View chips sit strictly above an anchor's drawer footer strip, and both sit
/// inside the anchor's card rectangle; checking both before `positions` ensures
/// clicks on either control resolve to `CanvasHit::Chip` or `CanvasHit::Drawer`
/// rather than `CanvasHit::Node`
/// (`clicking_a_view_chip_on_the_graph_puts_that_view_on_the_canvas` and
/// `graph_canvas_click_toggles_stage_group_tile_and_drawer_footer`).
///
/// Cards are id-descending, as they were, so the topmost of two overlapping
/// cards wins.
///
/// Below [`GraphDetail::Cards`] neither chips nor footers are drawn, so neither
/// answers.
pub(super) fn hit_test(
    layout: &Layout,
    detail: GraphDetail,
    lx: f64,
    ly: f64,
) -> Option<CanvasHit> {
    let cards = detail == GraphDetail::Cards;
    for (id, chips) in layout.view_chips.iter().filter(|_| cards) {
        for chip in chips {
            if inside(&chip.rect, lx, ly) {
                if let Some(view) = NodeView::from_label(&chip.label) {
                    return Some(CanvasHit::Chip(id.clone(), view));
                }
            }
        }
    }
    for (anchor, drawer_rect) in layout.drawer_rects.iter().filter(|_| cards) {
        if inside(drawer_rect, lx, ly) {
            return Some(CanvasHit::Drawer(anchor.clone()));
        }
    }
    layout
        .positions
        .iter()
        .rev()
        .find(|(_, r)| inside(r, lx, ly))
        .map(|(id, _)| CanvasHit::Node(id.clone()))
}

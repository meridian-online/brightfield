//! The navigator rail's Protocol spine, outline, places strip, uniform left
//! stage headers, plumbing drawers, and thin spine.

use std::collections::BTreeMap;

use brightfield_keys::BindingContext;
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind};
use brightfield_workbench::{chrome, EmptyState, Item, ItemCtx, ItemId, Subject};
use meridian_design::marks::{glyph as mark_glyph, MarkShape};
use meridian_design::{control, radius, semantic, spacing};

use crate::design::Mode;
use crate::spine::{SpineFold, SpineFoldKind, SpineState};
use crate::text_ink;

use super::spine::{Spine, SpineMarker, SpineRole, SpineRow};
use super::{
    hash_graph, ui_font, with_pending_steps, CanvasHit, GraphChipDrawn, ProtocolDoc,
    RailGraphInput, SpineAsk, SpineRowDrawn, SpineTables, ThinMarkDrawn, ThinMarkKind,
    ICON_OUTLINE, OUTLINE,
};

/// Opacity applied to non-matching rows during active non-destructive
/// filtering, matching [`brightfield_render::asset_scene::FILTER_DIM_ALPHA`].
const FILTER_DIM_ALPHA: f32 = brightfield_render::asset_scene::FILTER_DIM_ALPHA;

// ---------------------------------------------------------------------------
// The panes.
// ---------------------------------------------------------------------------

/// The outline's title over a Protocol with nothing in it.
pub const NO_TABLES: &str = "No tables yet";

/// The topological outline rail: uniform left stage headers and folded spine.
pub(super) struct OutlinePane;

impl Item<ProtocolDoc> for OutlinePane {
    fn item_id(&self) -> ItemId {
        OUTLINE
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (!doc.model.has_assets()).then(|| {
            if let Some(chart) = &doc.bare_chart {
                return chart.navigator(ICON_OUTLINE);
            }
            EmptyState::new(
                ICON_OUTLINE,
                NO_TABLES,
                "This Protocol has no tables or steps yet, so there is nothing to list. \
                 Open a manifest whose steps build at least one table or file.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Protocol", ICON_OUTLINE, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        if doc.spine_width == crate::spine::SpineWidth::Graph {
            if doc.places.len() <= 1 {
                doc.spine_body = Some(ui.max_rect());
                doc.places_drawn.clear();
            } else {
                let (drawn, place_ask) = places_ui(ui, &doc.places);
                doc.spine_body = Some(ui.available_rect_before_wrap());
                doc.places_drawn = drawn;
                if place_ask.is_some() {
                    doc.place_ask = place_ask;
                    cx.request_repaint();
                }
            }
            doc.spine_drawn.clear();
            doc.new_chart_chip = None;
            doc.compact_chip = None;
            doc.list_menu = None;
            doc.expand_all_chip = None;
            doc.spine_filter_drawn = None;
            doc.thin_marks.clear();
            let overridden = doc.spine_override.clone();
            if let Some(o) = overridden {
                let override_hash = hash_graph(&o.graph);
                let focused = o
                    .graph
                    .nodes
                    .iter()
                    .find(|(_, n)| Some(&n.label) == o.selected_table.as_ref())
                    .map(|(id, _)| id.clone());
                let empty_cte = BTreeMap::new();
                let input = RailGraphInput {
                    graph: &o.graph,
                    statuses: &o.statuses,
                    marks: &o.marks,
                    row_counts: &o.row_counts,
                    cte_measurements: &empty_cte,
                    warning_badges: &o.warning_badges,
                    picked_step: o.selected_step.as_ref(),
                    override_hash,
                };
                let clicked = doc.draw_rail_graph_over(ui, &input, focused.as_ref(), cx.mode);
                match clicked {
                    Some(CanvasHit::Drawer(anchor)) => {
                        doc.model.fold_state.toggle_drawer(&anchor);
                        cx.request_repaint();
                    }
                    Some(CanvasHit::Node(id)) => match o.graph.nodes.get(&id).map(|n| n.kind) {
                        Some(AssetKind::StageTile) => {
                            doc.model.fold_state.toggle_stage(&id);
                            cx.request_repaint();
                        }
                        Some(AssetKind::GroupTile) => {
                            doc.model.fold_state.toggle_group(&id);
                            cx.request_repaint();
                        }
                        Some(AssetKind::Family) => {
                            doc.model.fold_state.toggle_family(&id);
                            cx.request_repaint();
                        }
                        _ => {
                            if let Some(table) = o.tables.0.get(&id) {
                                if Some(table) != o.selected_table.as_ref() {
                                    doc.spine_ask = Some(SpineAsk::Table(table.clone()));
                                    cx.request_repaint();
                                }
                            }
                        }
                    },
                    Some(CanvasHit::Chip(..)) | None => {}
                }
            } else {
                let graph = doc.model.displayed_graph().clone();
                let statuses = doc.model.statuses.clone();
                let marks = doc.model.step_marks();
                let row_counts = doc.model.graph_row_counts();
                let cte_measurements = doc.model.cte_measurements().clone();
                let warning_badges = doc.model.graph_warning_badges();
                let focused = doc.model.selection_site();
                let picked_step = doc.model.picked_step().cloned();
                let pending = match doc.pending_steps.as_slice() {
                    [] => None,
                    [one] => Some(one.clone()),
                    many => {
                        let last = &many[many.len() - 1];
                        let summary = many
                            .iter()
                            .map(|p| p.summary.as_str())
                            .collect::<Vec<_>>()
                            .join(" \u{b7} ");
                        Some(crate::spine::PendingSpineStep {
                            kind: last.kind,
                            summary,
                            parent_table: last.parent_table.clone(),
                        })
                    }
                };
                let input = RailGraphInput {
                    graph: &graph,
                    statuses: &statuses,
                    marks: &marks,
                    row_counts: &row_counts,
                    cte_measurements: &cte_measurements,
                    warning_badges: &warning_badges,
                    picked_step: picked_step.as_ref(),
                    override_hash: 0,
                };
                let clicked = if let Some(pending) = &pending {
                    let strip_h = control::binding(spacing::ROW_DENSE).row + spacing::SPACE_2;
                    let avail = ui.available_rect_before_wrap();
                    let dag_rect = egui::Rect::from_min_max(
                        avail.min,
                        egui::pos2(avail.max.x, (avail.max.y - strip_h).max(avail.min.y)),
                    );
                    let strip_rect = egui::Rect::from_min_max(
                        egui::pos2(avail.min.x, dag_rect.max.y),
                        avail.max,
                    );
                    let mut dag_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(dag_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    dag_ui.shrink_clip_rect(dag_rect);
                    let clicked =
                        doc.draw_rail_graph_over(&mut dag_ui, &input, focused.as_ref(), cx.mode);
                    let mut strip_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(strip_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    strip_ui.shrink_clip_rect(strip_rect);
                    doc.graph_pending_strip =
                        Some(draw_graph_pending_strip(&mut strip_ui, pending, cx.mode));
                    clicked
                } else {
                    doc.graph_pending_strip = None;
                    doc.draw_rail_graph_over(ui, &input, focused.as_ref(), cx.mode)
                };
                match clicked {
                    Some(CanvasHit::Drawer(anchor)) => {
                        doc.model.toggle_drawer_fold(&anchor);
                        cx.request_repaint();
                    }
                    Some(CanvasHit::Node(id)) => {
                        match doc.model.displayed_graph().nodes.get(&id).map(|n| n.kind) {
                            Some(AssetKind::StageTile) => {
                                doc.model.select_id(id.clone());
                                doc.model.toggle_stage_fold(&id);
                                cx.request_repaint();
                            }
                            Some(AssetKind::GroupTile) => {
                                doc.model.select_id(id.clone());
                                doc.model.toggle_group_fold(&id);
                                cx.request_repaint();
                            }
                            Some(AssetKind::Family) => {
                                doc.model.select_id(id.clone());
                                doc.model.toggle_family_fold(&id);
                                cx.request_repaint();
                            }
                            _ => {
                                let page =
                                    doc.model.row_pages().into_iter().find(|(d, _)| d == &id);
                                if let Some((node, table)) = page {
                                    doc.canvas_pick =
                                        Some(crate::window::CanvasHolds::Dashboard { node, table });
                                } else if doc.model.is_report_node(&id) {
                                    doc.canvas_pick = Some(crate::window::CanvasHolds::Report {
                                        node: id.clone(),
                                    });
                                } else if doc.model.has_views() && doc.model.is_tabular_node(&id) {
                                    doc.canvas_pick = Some(crate::window::CanvasHolds::View {
                                        node: id.clone(),
                                        view: super::NodeView::Grid,
                                    });
                                }
                                doc.model.select_id(id);
                                cx.request_repaint();
                            }
                        }
                    }
                    Some(CanvasHit::Chip(node, view)) => {
                        doc.canvas_pick = Some(crate::window::CanvasHolds::View { node, view });
                        cx.request_repaint();
                    }
                    None => {}
                }
            }
            return;
        }
        let overridden = doc.spine_override.clone();
        let picking = doc.spine_pick.clone();
        let spine = match &overridden {
            // The rows of what the canvas holds, a table or a step, are the ones marked, and the
            // model's step is a row to go back by, so it is never the selected one here.
            Some(o) => {
                let mut spine = o.spine.clone();
                for row in &mut spine.rows {
                    row.selected = on_canvas(o, row);
                }
                super::with_dirty_steps(spine, &doc.dirty_steps)
            }
            None => {
                let spine = if let Some(pick) = &picking {
                    let targets: Vec<&str> = std::iter::once(pick.in_front.as_str())
                        .chain(pick.candidates.iter().map(|(name, _)| name.as_str()))
                        .collect();
                    doc.model.spine_revealing_tables(&targets)
                } else {
                    doc.model.spine_with_joins()
                };
                let spine = if picking.is_none() && !doc.pending_steps.is_empty() {
                    with_pending_steps(spine, &doc.pending_steps)
                } else {
                    spine
                };
                super::with_dirty_steps(spine, &doc.dirty_steps)
            }
        };
        let table_of = |row: &SpineRow| -> Option<String> {
            match &overridden {
                Some(o) => o.tables.table(row).map(str::to_string),
                None => (row.role == SpineRole::Asset).then(|| row.label.clone()),
            }
        };
        let pick_table = |row: &SpineRow| -> Option<String> {
            let pick = picking.as_ref()?;
            let table = table_of(row)?;
            (table.eq_ignore_ascii_case(&pick.in_front) || pick.candidate(&table).is_some())
                .then_some(table)
        };
        let mut spine = spine;
        if let Some(pick) = &picking {
            for row in &mut spine.rows {
                row.kind_badge = None;
                // Clear filter dimming while picking a table so only the pick's
                // own `muted` rule controls fading
                // (`spine_pick_clears_active_filter_dimming_on_candidates`).
                row.dimmed = false;
                if let Some(table) = pick_table(row) {
                    pick.dress(row, &table);
                } else {
                    row.selected = false;
                }
            }
        }
        let spine = spine;
        let mut pick_clicked: Option<String> = None;
        let second_press = doc.spine_pick_took_on_click
            && picking.is_none()
            && ui.input(|i| {
                i.pointer
                    .button_double_clicked(egui::PointerButton::Primary)
            });
        let holds = doc.canvas_holds.clone();
        let spine_caption = match &overridden {
            Some(o) => o.caption.clone(),
            None => doc.model.spine_caption(),
        };
        let mut clicked: Option<AssetId> = None;
        let mut step_picked: Option<brightfield_protocol::graph::StepId> = None;
        let mut pick: Option<crate::window::CanvasHolds> = None;
        let pages = doc.model.row_pages();
        let mut fold_target: Option<SpineFold> = None;
        let holds_graph =
            overridden.is_none() && matches!(holds, crate::window::CanvasHolds::Graph);
        let chip_live = overridden.is_none()
            && (doc.model.has_views() || !holds_graph || doc.returns_to.is_some());
        let mut ask: Option<SpineAsk> = None;
        let edit_refusal = doc.edit_step_refusal.clone();
        let holds_manifest = doc.holds_manifest;
        // Each saved step, and whether **Edit step** opens it: an operator's, or one that
        // writes a file through an operation with a form.
        let saved_steps: std::collections::BTreeMap<String, bool> = spine
            .rows
            .iter()
            .filter_map(|row| row.step_id())
            .filter(|step| doc.model.is_saved_step(step))
            .map(|step| {
                let edited_in_a_form =
                    doc.model.is_saved_operator_step(step) || doc.editable_sinks.contains(step);
                (step.to_string(), edited_in_a_form)
            })
            .collect();
        if doc.places.len() <= 1 {
            doc.spine_body = Some(ui.max_rect());
            doc.places_drawn.clear();
        } else {
            let (drawn, place_ask) = places_ui(ui, &doc.places);
            doc.spine_body = Some(ui.available_rect_before_wrap());
            doc.places_drawn = drawn;
            if place_ask.is_some() {
                doc.place_ask = place_ask;
                cx.request_repaint();
            }
        }
        let show_spine_filter = !holds_graph && overridden.is_none() && picking.is_none();
        if !show_spine_filter {
            doc.spine_filter_drawn = None;
        }
        let mut spine_filter_changed = false;
        let new_chart_offer = doc
            .new_chart_offer
            .clone()
            .filter(|_| overridden.is_none() && picking.is_none());
        let style = SpineListStyle {
            caption: &spine_caption,
            holds_graph,
            chip_live,
            new_chart: new_chart_offer.as_deref(),
            filter: show_spine_filter.then(|| ListFilter {
                open: doc.model.spine_filter_open,
                active: doc.model.has_active_filter(),
            }),
            shows: &|row| match &overridden {
                Some(o) => on_canvas(o, row),
                None => holds.shows(row),
            },
            senses_click: &|row| match &overridden {
                _ if picking.is_some() => pick_table(row).is_some_and(|table| {
                    picking
                        .as_ref()
                        .is_some_and(|pick| pick.candidate(&table).is_some())
                }),
                // A row whose every click asks for what the canvas already holds is no control.
                Some(o) => [false, true]
                    .into_iter()
                    .any(|on_mark| new_ask(o, row, on_mark).is_some()),
                None => default_senses_click(row),
            },
            muted: &|row| {
                picking.as_ref().is_some_and(|pick| {
                    pick_table(row).is_none_or(|table| {
                        pick.dimmed.iter().any(|d| d.eq_ignore_ascii_case(&table))
                    })
                })
            },
            // Keep folds interactive on both normal Protocol views and
            // Model overrides; only disable while picking a join candidate.
            folds: picking.is_none(),
            step_menu: &|row| {
                let operator = saved_steps
                    .get(row.step_id()?)
                    .filter(|operator| **operator || holds_manifest)
                    .filter(|_| overridden.is_none() && picking.is_none())?;
                Some(StepMenu {
                    operator: *operator,
                    settings: holds_manifest,
                    refusal: edit_refusal.as_deref(),
                })
            },
        };
        let listed = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(spacing::SPACE_1);
                spine_list_ui_with_filter(ui, &spine, &style, cx.mode, |ui| {
                    if show_spine_filter {
                        spine_filter_changed = super::draw_spine_filter_strip(ui, doc, cx.mode);
                    }
                })
            })
            .inner;
        let graph_picked = listed.graph_picked;
        let compact_picked = listed.compact_picked;
        let expand_all_picked = listed.expand_all_picked;
        let (list_menu, filter_picked) = (listed.list_menu, listed.filter_picked);
        let compact_chip = listed.compact_chip;
        let expand_all_chip = listed.expand_all_chip;
        let menu_asked = listed.menu_asked.and_then(|(i, ask)| {
            let step = spine.rows.get(i)?.step_id()?;
            Some((step.to_string(), ask))
        });
        let new_chart_picked = listed.new_chart_picked;
        let new_chart_chip = listed.new_chart_chip;
        if style.folds {
            fold_target = listed
                .fold_clicked
                .and_then(|i| spine.rows.get(i))
                .and_then(|row| row.fold.clone());
        }
        let drawn = listed.rows;
        let row_clicked = listed.clicked.is_some() || listed.step_clicked.is_some();
        if second_press {
            // Answered by the first press.
        } else if let Some(pick) = &picking {
            pick_clicked = listed
                .clicked
                .or(listed.step_clicked)
                .and_then(|i| spine.rows.get(i))
                .and_then(&pick_table)
                .and_then(|table| pick.candidate(&table).map(|(name, _)| name.clone()));
        } else if overridden.is_some() {
            if let (Some(row), Some(o)) = (
                listed
                    .clicked
                    .or(listed.step_clicked)
                    .and_then(|i| spine.rows.get(i)),
                &overridden,
            ) {
                ask = new_ask(o, row, listed.step_clicked.is_some());
            }
        } else if let Some(row) = listed.step_clicked.and_then(|i| spine.rows.get(i)) {
            if let Some(step) = row.step_id() {
                step_picked = Some(step.to_string());
            }
        } else if let Some(row) = listed.clicked.and_then(|i| spine.rows.get(i)) {
            match (row.role, row.id.as_ref()) {
                (SpineRole::Asset, Some(id)) if pages.iter().any(|(d, _)| d == id) => {
                    if let Some((node, table)) = pages.iter().find(|(d, _)| d == id) {
                        clicked = Some(node.clone());
                        pick = Some(crate::window::CanvasHolds::Dashboard {
                            node: node.clone(),
                            table: table.clone(),
                        });
                    }
                }
                (SpineRole::Asset, Some(id)) if doc.model.is_report_node(id) => {
                    clicked = Some(id.clone());
                    pick = Some(crate::window::CanvasHolds::Report { node: id.clone() });
                }
                (SpineRole::Asset, Some(id)) => {
                    clicked = Some(id.clone());
                    if doc.model.has_views() && doc.model.is_tabular_node(id) {
                        pick = Some(crate::window::CanvasHolds::View {
                            node: id.clone(),
                            view: super::NodeView::Grid,
                        });
                    }
                }
                (SpineRole::Step | SpineRole::DrawerStep, _) => {
                    step_picked = Some(row.label.clone());
                }
                _ => {}
            }
        }
        if spine_filter_changed {
            cx.request_repaint();
        }
        doc.spine_drawn = drawn;
        doc.list_menu = list_menu;
        if filter_picked {
            doc.model.spine_filter_open = !doc.model.spine_filter_open;
            cx.request_repaint();
        }
        doc.compact_chip = compact_chip;
        doc.expand_all_chip = expand_all_chip;
        if row_clicked {
            doc.spine_pick_took_on_click = false;
        }
        if ask.is_some() {
            doc.spine_ask = ask;
            cx.request_repaint();
        }
        if let Some((step, ask)) = menu_asked {
            match ask {
                StepAsk::Edit => doc.ask_edit_step(&step),
                StepAsk::Settings => doc.ask_step_settings(&step),
            }
            cx.request_repaint();
        }
        if pick_clicked.is_some() {
            doc.spine_pick_click = pick_clicked;
            cx.request_repaint();
        }
        if let Some(id) = clicked {
            let open_canvas = pick.is_some();
            doc.model.select_id(id);
            if !open_canvas && holds_graph {
                doc.model.request_frame();
            }
        }
        if let Some(step) = step_picked {
            doc.step_pick = Some(step);
            cx.request_repaint();
        }
        if let Some(pick) = pick {
            doc.canvas_pick = Some(pick);
            cx.request_repaint();
        }
        if graph_picked {
            doc.graph_pick = true;
            cx.request_repaint();
        }
        doc.new_chart_chip = new_chart_chip;
        if new_chart_picked {
            doc.new_chart_pick = true;
            cx.request_repaint();
        }
        if compact_picked {
            if let Some(o) = &overridden {
                doc.model.fold_state = o.compact_fold.clone();
            } else {
                doc.model.reset_compact();
            }
            cx.request_repaint();
        }
        if expand_all_picked {
            if let Some(o) = &overridden {
                doc.model.fold_state = o.expand_all_fold.clone();
            } else {
                doc.model.expand_all_folds();
            }
            cx.request_repaint();
        }
        if let Some(fold) = fold_target {
            if overridden.is_some() {
                apply_fold_to_state(&mut doc.model.fold_state, &fold);
            } else {
                apply_fold_to_model(&mut doc.model, &fold);
            }
            cx.request_repaint();
        }
    }
}

/// Apply a [`SpineFold`] toggle directly to a [`brightfield_protocol::FoldState`]
/// (used when the Model pane or `SpineOverride` shares `ProtocolDoc`'s fold state).
pub(crate) fn apply_fold_to_state(state: &mut brightfield_protocol::FoldState, fold: &SpineFold) {
    match fold.kind {
        SpineFoldKind::Stage => {
            state.toggle_stage(&fold.family);
        }
        SpineFoldKind::Group => {
            state.toggle_group(&fold.family);
        }
        SpineFoldKind::Family => {
            state.toggle_family(&fold.family);
        }
        SpineFoldKind::Drawer => {
            state.toggle_drawer(&fold.family);
        }
    }
}

/// Apply a [`SpineFold`] toggle to a live [`super::ProtocolModel`], rebuilding
/// its folded graph and requesting a canvas re-frame.
fn apply_fold_to_model(model: &mut super::ProtocolModel, fold: &SpineFold) {
    match fold.kind {
        SpineFoldKind::Stage => model.toggle_stage_fold(&fold.family),
        SpineFoldKind::Group => model.toggle_group_fold(&fold.family),
        SpineFoldKind::Family => model.toggle_family_fold(&fold.family),
        SpineFoldKind::Drawer => model.toggle_drawer_fold(&fold.family),
    }
}

/// One open place, as the list above the spine names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceTab {
    /// The node's name, or "Protocol" for the graph.
    pub node: String,
    /// The activity the node is shown in: Grid, Chart or Graph.
    pub activity: &'static str,
    /// Whether this is the current place.
    pub current: bool,
    /// Whether it holds an unsaved draft.
    pub dirty: bool,
}

/// **Draw the open places** above a spine, top to bottom, answering where
/// each was drawn and what the reader asked of one this frame.
pub fn places_ui(ui: &mut egui::Ui, places: &[PlaceTab]) -> (Vec<PlaceDrawn>, Option<PlaceAsk>) {
    let mut place_ask: Option<PlaceAsk> = None;
    let mut places_drawn: Vec<PlaceDrawn> = Vec::new();
    let current = places.iter().position(|p| p.current);
    let shown_id = ui.id().with("open_places_current");
    let moved = ui.data_mut(|d| {
        let last = d.get_temp::<Option<usize>>(shown_id);
        d.insert_temp(shown_id, current);
        last != Some(current)
    });
    egui::ScrollArea::vertical()
        .id_salt("open_places")
        .max_height(ui.available_height() * PLACES_MAX_SHARE)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(spacing::LIST_INSET as i8, 0))
                .show(ui, |ui| {
                    meridian_egui::row_highlight_scope(
                        ui,
                        "open_places",
                        meridian_design::radius::CONTROL,
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let closable = places.len() > 1;
                            for (index, place) in places.iter().enumerate() {
                                let tab =
                                    meridian_egui::VerticalTab::new(&place.node, place.activity)
                                        .current(place.current)
                                        .dirty(place.dirty)
                                        .closable(closable);
                                let drawn = meridian_egui::vertical_tab(ui, tab);
                                if place.current && moved {
                                    drawn.response.scroll_to_me(None);
                                }
                                places_drawn.push(PlaceDrawn {
                                    rect: drawn.response.rect,
                                    label: format!("{} \u{b7} {}", place.node, place.activity),
                                    current: place.current,
                                    dirty: place.dirty,
                                });
                                if drawn.close_clicked {
                                    place_ask = Some(PlaceAsk::Close(index));
                                } else if drawn.clicked {
                                    place_ask = Some(PlaceAsk::Go(index));
                                }
                            }
                        },
                    );
                });
        });
    ui.add_space(spacing::SPACE_2);
    (places_drawn, place_ask)
}

/// The most of the spine pane's height the open places take before they
/// scroll in their own area: a third, so the spine keeps the rest.
pub const PLACES_MAX_SHARE: f32 = 1.0 / 3.0;

/// Where an open place was drawn, as a test reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceDrawn {
    /// The row.
    pub rect: egui::Rect,
    /// The tab's accessible name: the node, then its activity.
    pub label: String,
    /// Whether it was drawn as the current place.
    pub current: bool,
    /// Whether it was drawn with the unsaved dot.
    pub dirty: bool,
}

/// What a reader asked of an open place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAsk {
    /// Bring the place at this index back.
    Go(usize),
    /// Close the place at this index.
    Close(usize),
}

/// What `spine_list_ui` drew: the rows and controls as a test or a later pass
/// reads them, and what the pointer did.
pub struct SpineListDrawn {
    /// The head row first, then each spine row, as the pane records them.
    pub rows: Vec<SpineRowDrawn>,
    /// The index, into the `Spine::rows` passed in, of the row clicked.
    pub clicked: Option<usize>,
    /// The index, into the `Spine::rows` passed in, of a merged 1:1
    /// `(Step, Asset)` row whose leading `StepMark` target was clicked to open
    /// `CanvasHolds::Step`.
    pub step_clicked: Option<usize>,
    /// The index, into the `Spine::rows` passed in, of the row whose fold
    /// control was clicked.
    pub fold_clicked: Option<usize>,
    /// The head row's graph chip was clicked.
    pub graph_picked: bool,
    /// The Spine header's `Compact` chip was clicked.
    pub compact_picked: bool,
    /// The Spine header's `Expand all` chip was clicked.
    pub expand_all_picked: bool,
    /// Where the Spine header's `Compact` chip was drawn, when visible.
    pub compact_chip: Option<egui::Rect>,
    /// Where the Spine header's `Expand all` chip was drawn, when visible.
    pub expand_all_chip: Option<egui::Rect>,
    /// The index, into the `Spine::rows` passed in, of the step row whose menu
    /// was used, and what was chosen from it.
    pub menu_asked: Option<(usize, StepAsk)>,
    /// Where the head row's New chart chip was drawn, when it was.
    pub new_chart_chip: Option<egui::Rect>,
    /// The head row's New chart chip was clicked.
    pub new_chart_picked: bool,
    /// Where a plain list's [`LIST_MENU`] button was drawn, when it was.
    pub list_menu: Option<egui::Rect>,
    /// **Filter steps** was chosen from a plain list's menu.
    pub filter_picked: bool,
}

/// How a list's filter stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListFilter {
    /// Its controls are open, which **Filter steps** opens and shuts.
    pub open: bool,
    /// It holds something, so a plain list keeps its `Filter · on` and `Clear`
    /// chips in view while the controls are shut.
    pub active: bool,
}

/// How one spine list is dressed: its caption and chip, and which rows carry
/// the on-canvas bar and which are controls.
pub struct SpineListStyle<'a> {
    pub caption: &'a str,
    /// The head row's on-canvas bar.
    pub holds_graph: bool,
    pub chip_live: bool,
    /// What hovering the head row's New chart chip says, when the chip is
    /// drawn: only where `new-chart` can act.
    pub new_chart: Option<&'a str>,
    /// How the list's filter stands; absent on a list without a filter.
    pub filter: Option<ListFilter>,
    /// The on-canvas bar, per row.
    pub shows: &'a dyn Fn(&SpineRow) -> bool,
    /// Which rows are controls: a click on one is answered, and a click on
    /// any other row is ignored.
    pub senses_click: &'a dyn Fn(&SpineRow) -> bool,
    /// Which rows are drawn faded while the spine picks a table for an operation.
    pub muted: &'a dyn Fn(&SpineRow) -> bool,
    /// Whether fold controls (stage/group headers, drawers, families, and
    /// `Compact`/`Expand all`) are active.
    pub folds: bool,
    /// The menu a row carries, if it carries one: a saved step's row on the
    /// document's own spine.
    pub step_menu: &'a dyn Fn(&SpineRow) -> Option<StepMenu<'a>>,
}

/// The menu of a saved step's row.
#[derive(Clone, Copy, Debug)]
pub struct StepMenu<'a> {
    /// Whether **Edit step** opens the step: an operator's, or one that writes a
    /// file through an operation with a form.
    pub operator: bool,
    /// Whether the step is in a file, which **Step settings** reads.
    pub settings: bool,
    /// Why the step may not be edited, or `None` where it may.
    pub refusal: Option<&'a str>,
}

/// What was chosen from a step row's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepAsk {
    /// **Edit step**.
    Edit,
    /// **Step settings**.
    Settings,
}

impl StepMenu<'_> {
    /// Hang the menu on `response`, and answer what was chosen this frame.
    fn show(self, response: &egui::Response) -> Option<StepAsk> {
        let mut asked = None;
        response.context_menu(|ui| {
            let mut item = |ui: &mut egui::Ui, label: &str, ask| {
                if ui
                    .add_enabled(self.refusal.is_none(), egui::Button::new(label))
                    .clicked()
                {
                    asked = Some(ask);
                    ui.close();
                }
            };
            if self.operator {
                item(ui, super::EDIT_STEP, StepAsk::Edit);
            }
            if self.settings {
                item(ui, crate::step_settings::STEP_SETTINGS, StepAsk::Settings);
            }
            if let Some(refusal) = self.refusal {
                ui.label(refusal);
            }
        });
        asked
    }
}

/// The rule the outline pane uses for which spine rows are controls: every
/// asset row, standalone step row, and expanded drawer step answers a click,
/// while headers, drawers, captions, and pending rows use fold controls or readouts.
pub(crate) fn default_senses_click(row: &SpineRow) -> bool {
    matches!(
        row.role,
        SpineRole::Asset | SpineRole::Step | SpineRole::DrawerStep
    )
}

/// Draws the spine as a list: the head row, optional `Compact`/`Expand all`
/// fold controls, optional `+ new chart` chip, and each spine row.
pub(crate) fn spine_list_ui(
    ui: &mut egui::Ui,
    spine: &Spine,
    style: &SpineListStyle<'_>,
    mode: Mode,
) -> SpineListDrawn {
    spine_list_ui_with_filter(ui, spine, style, mode, |_| {})
}

/// [`spine_list_ui`] with an optional compact filter strip slot rendered
/// directly under the `Compact` / `Expand all` fold controls row.
fn spine_list_ui_with_filter(
    ui: &mut egui::Ui,
    spine: &Spine,
    style: &SpineListStyle<'_>,
    mode: Mode,
    mut draw_filter: impl FnMut(&mut egui::Ui),
) -> SpineListDrawn {
    let mut rows: Vec<SpineRowDrawn> = Vec::with_capacity(spine.rows.len() + 1);
    let mut clicked = None;
    let mut step_clicked = None;
    let mut fold_clicked = None;
    let mut menu_asked = None;
    let step_lanes = spine
        .rows
        .iter()
        .flat_map(|row| {
            let l = &row.lanes;
            l.node
                .iter()
                .chain(&l.through)
                .chain(&l.from_above)
                .chain(&l.to_below)
                .map(|lane| lane.saturating_add(1))
        })
        .max()
        .unwrap_or(0);
    let timed = spine.rows.iter().any(|row| {
        matches!(
            row.role,
            SpineRole::Step | SpineRole::Model | SpineRole::Asset
        ) && row.timing.is_some()
    });
    let mut chosen = None;
    let mut list_menu = None;
    let (record, graph_picked) = if spine.plain {
        let head = plain_head_row(ui, style, mode);
        chosen = head.chosen;
        list_menu = head.menu;
        (head.record, head.graph_picked)
    } else {
        spine_head_row(ui, style.caption, style.holds_graph, style.chip_live, mode)
    };
    rows.push(record);
    let (compact_chip, expand_all_chip, compact_picked, expand_all_picked) =
        if style.folds && !spine.plain {
            fold_controls_row(ui, mode)
        } else {
            let picked = |choice| chosen == Some(choice);
            (
                None,
                None,
                picked(ListChoice::Compact),
                picked(ListChoice::ExpandAll),
            )
        };
    if !spine.plain || style.filter.is_some_and(|f| f.open || f.active) {
        draw_filter(ui);
    }
    let (new_chart_chip, new_chart_picked) = match style.new_chart {
        Some(hint) if !spine.plain => new_chart_row(ui, hint, mode),
        _ => (None, chosen == Some(ListChoice::NewChart)),
    };

    let mut in_group = false;
    let mut open_drawer_depth: Option<u8> = None;
    for (i, row) in spine.rows.iter().enumerate() {
        match row.role {
            SpineRole::StageHeader => {
                in_group = false;
                open_drawer_depth = None;
                let (record, toggled) =
                    stage_header_row(ui, row, style.folds, (style.muted)(row), mode);
                rows.push(record);
                if toggled {
                    fold_clicked = Some(i);
                }
            }
            SpineRole::GroupHeader => {
                in_group = true;
                open_drawer_depth = None;
                let (record, toggled) =
                    group_header_row(ui, row, style.folds, (style.muted)(row), mode);
                rows.push(record);
                if toggled {
                    fold_clicked = Some(i);
                }
            }
            SpineRole::PlumbingDrawer => {
                open_drawer_depth = row
                    .fold
                    .as_ref()
                    .is_some_and(|f| !f.folded)
                    .then_some(row.depth);
                let section_indent = if in_group { spacing::SPACE_3 } else { 0.0 };
                let (record, toggled) = plumbing_drawer_row(
                    ui,
                    row,
                    style.folds,
                    (style.muted)(row),
                    section_indent,
                    mode,
                );
                rows.push(record);
                if toggled {
                    fold_clicked = Some(i);
                }
            }
            SpineRole::DrawerStep => {
                let section_indent = if in_group { spacing::SPACE_3 } else { 0.0 };
                let (record, was_clicked, asked) = drawer_step_row(
                    ui,
                    row,
                    (
                        (style.shows)(row),
                        (style.senses_click)(row),
                        (style.muted)(row),
                    ),
                    section_indent,
                    (style.step_menu)(row),
                    mode,
                );
                rows.push(record);
                if was_clicked {
                    clicked = Some(i);
                }
                if let Some(ask) = asked {
                    menu_asked = Some((i, ask));
                }
            }
            SpineRole::Pending => {
                open_drawer_depth = None;
                let section_indent = if in_group { spacing::SPACE_3 } else { 0.0 };
                rows.push(pending_spine_row(ui, row, section_indent, mode));
            }
            _ => {
                let inside_open_drawer = open_drawer_depth.is_some_and(|d| row.depth > d);
                if !inside_open_drawer {
                    open_drawer_depth = None;
                }
                if row.role == SpineRole::Caption || (in_group && row.depth <= 1) {
                    in_group = false;
                }
                let plain_section_indent = if in_group { spacing::SPACE_3 } else { 0.0 };
                let muted = (style.muted)(row);
                let (record, clicks) = if inside_open_drawer {
                    use meridian_egui::MeridianUi;
                    let row_left = ui.cursor().left();
                    let t = ui.tokens();
                    let outcome_extra = f32::from(step_lanes.saturating_sub(1)) * t.gutter_lane;
                    let base_nested = plain_section_indent + outcome_extra + spacing::SPACE_3;
                    let through_width =
                        row.lanes
                            .through
                            .iter()
                            .copied()
                            .max()
                            .map_or(0.0, |max_lane| {
                                plain_section_indent
                                    + 2.0 * t.gutter_pad
                                    + f32::from(max_lane.saturating_add(1)) * t.gutter_lane
                            });
                    let row_indent = base_nested.max(through_width);
                    let mut nested = row.clone();
                    nested.lanes = crate::spine::Lanes {
                        node: Some(0),
                        ..Default::default()
                    };
                    let (record, clicks) = spine_row(
                        ui,
                        &nested,
                        (style.shows)(row),
                        ((style.senses_click)(row), muted, style.folds),
                        (1, timed, row_indent),
                        (style.step_menu)(row),
                        mode,
                    );
                    if !row.lanes.through.is_empty() {
                        let alpha = if muted {
                            ui.visuals().disabled_alpha()
                        } else if row.dimmed {
                            FILTER_DIM_ALPHA
                        } else {
                            1.0
                        };
                        let full_rect = egui::Rect::from_x_y_ranges(
                            row_left..=record.rect.right(),
                            record.rect.y_range(),
                        );
                        let painter = ui.painter().with_clip_rect(full_rect);
                        let _ = paint_through_lanes(
                            ui,
                            &painter,
                            full_rect,
                            plain_section_indent,
                            &row.lanes.through,
                            alpha,
                            mode,
                        );
                    }
                    (record, clicks)
                } else {
                    spine_row(
                        ui,
                        row,
                        (style.shows)(row),
                        ((style.senses_click)(row), muted, style.folds),
                        (step_lanes, timed, plain_section_indent),
                        (style.step_menu)(row),
                        mode,
                    )
                };
                rows.push(record);
                if clicks.row {
                    clicked = Some(i);
                }
                if clicks.step {
                    step_clicked = Some(i);
                }
                if let Some(ask) = clicks.menu {
                    menu_asked = Some((i, ask));
                }
                if clicks.fold {
                    fold_clicked = Some(i);
                }
            }
        }
    }
    SpineListDrawn {
        rows,
        clicked,
        step_clicked,
        fold_clicked,
        graph_picked,
        compact_picked,
        expand_all_picked,
        compact_chip,
        expand_all_chip,
        menu_asked,
        new_chart_chip,
        new_chart_picked,
        list_menu,
        filter_picked: chosen == Some(ListChoice::Filter),
    }
}

/// What the button at the end of a plain list's head row is called.
pub const LIST_MENU: &str = "List options";

/// **Filter steps**, in a plain list's menu.
pub const FILTER_STEPS: &str = "Filter steps";

/// **New chart**, in a plain list's menu.
const NEW_CHART_ITEM: &str = "New chart";

/// How wide a plain list's menu is.
const LIST_MENU_WIDTH: f32 = 160.0;

/// What a plain list's menu offers: what a longer list has a chip for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListChoice {
    Filter,
    Compact,
    ExpandAll,
    NewChart,
}

/// A plain list's head row as it was drawn.
struct PlainHead {
    record: SpineRowDrawn,
    graph_picked: bool,
    menu: Option<egui::Rect>,
    chosen: Option<ListChoice>,
}

/// The head row of a plain list: how many steps it holds, **Graph**, and the
/// menu of what a longer list shows as chips, all in the quiet ink.
fn plain_head_row(ui: &mut egui::Ui, style: &SpineListStyle<'_>, mode: Mode) -> PlainHead {
    let sem = semantic(mode.is_dark());
    let row = control::binding(spacing::ROW_DENSE).row;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), row), egui::Sense::hover());
    let font = egui::FontId::proportional(meridian_design::typography::UI_SIZE);
    let muted = chrome::colour(sem.text.muted);

    // The menu button at the row's end.
    let side = control::HEIGHT_XS;
    let offers_menu = style.folds || style.filter.is_some() || style.new_chart.is_some();
    let menu_rect = egui::Rect::from_center_size(
        egui::pos2(
            rect.right() - spacing::SPACE_2 - side / 2.0,
            rect.center().y,
        ),
        egui::Vec2::splat(side),
    );
    let mut chosen = None;
    // Scrolled out of view, the button is neither pressed nor named.
    let menu = (offers_menu && ui.clip_rect().contains_rect(menu_rect)).then_some(menu_rect);
    if menu.is_some() {
        let button = ui
            .interact(menu_rect, ui.id().with("list-menu"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(LIST_MENU);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, LIST_MENU));
        let ink = if button.hovered() || button.has_focus() {
            chrome::colour(sem.text.primary)
        } else {
            muted
        };
        for step in [-1.0_f32, 0.0, 1.0] {
            let at = menu_rect.center() + egui::vec2(step * spacing::SPACE_2, 0.0);
            ui.painter().circle_filled(at, 1.25, ink);
        }
        if button.has_focus() {
            meridian_egui::widgets::focus_ring_for(ui, &button);
        }
        egui::Popup::menu(&button).show(|ui| {
            ui.set_width(LIST_MENU_WIDTH);
            let mut item = |ui: &mut egui::Ui, words: &str, checked: bool, choice| {
                let entry = meridian_egui::MenuItem::new(words).checked(checked);
                if meridian_egui::menu_item(ui, entry).response.clicked() {
                    chosen = Some(choice);
                    ui.close();
                }
            };
            if let Some(filter) = style.filter {
                item(ui, FILTER_STEPS, filter.open, ListChoice::Filter);
            }
            if style.folds {
                item(ui, COMPACT_CHIP, false, ListChoice::Compact);
                item(ui, EXPAND_ALL_CHIP, false, ListChoice::ExpandAll);
            }
            if style.new_chart.is_some() {
                item(ui, NEW_CHART_ITEM, false, ListChoice::NewChart);
            }
        });
    }

    // **Graph**, the Protocol's other view.
    let graph = ui
        .painter()
        .layout_no_wrap(PLAIN_GRAPH.to_owned(), font.clone(), muted);
    let end = if offers_menu {
        menu_rect.left()
    } else {
        rect.right() - spacing::SPACE_4
    };
    let graph_rect = egui::Rect::from_min_size(
        egui::pos2(
            end - graph.size().x - 2.0 * spacing::SPACE_1,
            rect.center().y - side / 2.0,
        ),
        egui::vec2(graph.size().x + 2.0 * spacing::SPACE_1, side),
    );
    let graph_in_view = ui.clip_rect().contains_rect(graph_rect);
    let live = style.chip_live && graph_in_view;
    let sense = if live {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let link = ui
        .interact(graph_rect, ui.id().with("plain-graph"), sense)
        .on_hover_text(GRAPH_CHIP_HINT);
    let link = if live {
        link.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        link
    };
    link.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            live,
            style.holds_graph,
            PLAIN_GRAPH,
        )
    });
    let ink = if style.holds_graph || (live && (link.hovered() || link.has_focus())) {
        chrome::colour(sem.text.primary)
    } else {
        muted
    };
    let at = graph_rect.center() - graph.size() / 2.0;
    ui.painter().galley_with_override_text_color(at, graph, ink);
    if link.has_focus() {
        meridian_egui::widgets::focus_ring_for(ui, &link);
    }

    let on_canvas = paint_row_marks(
        ui.painter(),
        rect,
        RowMarks {
            picked: false,
            hovered: false,
            on_canvas: style.holds_graph,
        },
        mode,
    );
    // The caption without its lead word, which the rail's own tab says.
    let words = style
        .caption
        .strip_prefix(SPINE_CAPTION)
        .unwrap_or(style.caption)
        .trim_start_matches([' ', '\u{b7}']);
    let count = ui.painter().layout_no_wrap(words.to_owned(), font, muted);
    let name_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.left() + spacing::SPACE_4,
            rect.center().y - count.size().y / 2.0,
        ),
        count.size(),
    );
    let room = rect.with_max_x((graph_rect.left() - spacing::SPACE_1).max(rect.left()));
    ui.painter()
        .with_clip_rect(room)
        .galley(name_rect.min, count, muted);

    PlainHead {
        record: SpineRowDrawn {
            label: words.to_string(),
            kind: String::new(),
            depth: 0,
            marker: SpineMarker::None,
            mark: None,
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::Caption,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas,
            washed: false,
            chip: graph_in_view.then_some(GraphChipDrawn {
                rect: graph_rect,
                filled: style.holds_graph,
                live: style.chip_live,
                hint: GRAPH_CHIP_HINT,
            }),
            control: false,
            struck: false,
            muted: false,
            step: None,
            step_rect: None,
            dimmed: false,
        },
        graph_picked: link.clicked(),
        menu,
        chosen,
    }
}

/// The spine's **head row**: the caption, and the `graph` chip at its trailing
/// end.
fn spine_head_row(
    ui: &mut egui::Ui,
    text: &str,
    filled: bool,
    live: bool,
    mode: Mode,
) -> (SpineRowDrawn, bool) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );

    let font = caption_font();
    let width = chrome::chip_width(ui, GRAPH_CHIP, font.clone());
    let box_ = egui::Rect::from_min_size(
        egui::pos2(
            (rect.right() - spacing::SPACE_4 - width).max(rect.left() + spacing::SPACE_2),
            rect.center().y - control::HEIGHT_XS / 2.0,
        ),
        egui::vec2(width, control::HEIGHT_XS),
    );
    let sense = if live {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = chrome::chip(ui, box_, GRAPH_CHIP, font, filled, sense, mode)
        .on_hover_text(GRAPH_CHIP_HINT);

    let ink = chrome::colour(sem.text.muted);
    let painter = ui.painter();
    let on_canvas = paint_row_marks(
        painter,
        rect,
        RowMarks {
            picked: false,
            hovered: false,
            on_canvas: filled,
        },
        mode,
    );
    let left = rect.left() + spacing::SPACE_4;
    let galley = painter.layout_no_wrap(text.to_owned(), caption_font(), ink);
    let name_rect = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley.size(),
    );
    let room = egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2(
            (box_.left() - spacing::SPACE_4).max(rect.left()),
            rect.bottom(),
        ),
    );
    painter
        .with_clip_rect(room)
        .galley(name_rect.min, galley, ink);

    (
        SpineRowDrawn {
            label: text.to_string(),
            kind: String::new(),
            depth: 0,
            marker: SpineMarker::None,
            mark: None,
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::Caption,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas,
            washed: false,
            chip: Some(GraphChipDrawn {
                rect: box_,
                filled,
                live,
                hint: GRAPH_CHIP_HINT,
            }),
            control: false,
            struck: false,
            muted: false,
            step: None,
            step_rect: None,
            dimmed: false,
        },
        response.clicked(),
    )
}

/// The `Compact` and `Expand all` fold controls row directly under the spine
/// head row, sized to fit cleanly down to the sheet's width at the rail's floor
/// (160 pt, which is `NAVIGATOR_RAIL_MIN_WIDTH` less the gaps round the sheet)
/// without clipping or registering off-screen hit rects.
fn fold_controls_row(
    ui: &mut egui::Ui,
    mode: Mode,
) -> (Option<egui::Rect>, Option<egui::Rect>, bool, bool) {
    let b = control::binding(spacing::ROW_DENSE);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );
    let font = caption_font();
    let y = rect.center().y - control::HEIGHT_XS / 2.0;

    let measure_text = |ui: &egui::Ui, label: &str| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
            .ceil()
    };
    let compact_text_w = measure_text(ui, COMPACT_CHIP);
    let expand_text_w = measure_text(ui, EXPAND_ALL_CHIP);
    let standard_total = spacing::SPACE_2 * 2.0
        + (compact_text_w + spacing::SPACE_2 * 2.0)
        + spacing::SPACE_1
        + (expand_text_w + spacing::SPACE_2 * 2.0);
    let (outer, pad) = if standard_total <= rect.width() {
        (spacing::SPACE_2, spacing::SPACE_2)
    } else {
        (spacing::SPACE_1, spacing::SPACE_1)
    };
    let max_right = rect.right() - outer;
    let compact_w = compact_text_w + pad * 2.0;
    let expand_w = expand_text_w + pad * 2.0;

    let compact_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + outer, y),
        egui::vec2(compact_w, control::HEIGHT_XS),
    );
    let (compact_drawn, compact_clicked) =
        if compact_rect.right() <= max_right && ui.clip_rect().contains_rect(compact_rect) {
            let resp = chrome::chip(
                ui,
                compact_rect,
                COMPACT_CHIP,
                font.clone(),
                false,
                egui::Sense::click(),
                mode,
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Reset stage bands and plumbing drawers to the compact resting fold");
            (Some(compact_rect), resp.clicked())
        } else {
            (None, false)
        };

    let expand_left = compact_drawn.map_or(rect.left() + outer, |r| r.right() + spacing::SPACE_1);
    let expand_rect = egui::Rect::from_min_size(
        egui::pos2(expand_left, y),
        egui::vec2(expand_w, control::HEIGHT_XS),
    );
    let (expand_drawn, expand_clicked) =
        if expand_rect.right() <= max_right && ui.clip_rect().contains_rect(expand_rect) {
            let resp = chrome::chip(
                ui,
                expand_rect,
                EXPAND_ALL_CHIP,
                font,
                false,
                egui::Sense::click(),
                mode,
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Expand all stage bands, groups, families, and plumbing drawers");
            (Some(expand_rect), resp.clicked())
        } else {
            (None, false)
        };

    (compact_drawn, expand_drawn, compact_clicked, expand_clicked)
}

/// The **New chart row** under the spine's head: one `+ new chart` chip at
/// the leading edge, drawn while `new-chart` can act on the table or view in
/// focus.
fn new_chart_row(ui: &mut egui::Ui, hint: &str, mode: Mode) -> (Option<egui::Rect>, bool) {
    let b = control::binding(spacing::ROW_DENSE);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );
    let font = caption_font();
    let width = chrome::chip_width(ui, NEW_CHART_CHIP, font.clone());
    let chip = egui::Rect::from_min_size(
        egui::pos2(
            rect.left() + spacing::SPACE_4,
            rect.center().y - control::HEIGHT_XS / 2.0,
        ),
        egui::vec2(width, control::HEIGHT_XS),
    );
    if chip.right() > rect.right() - spacing::SPACE_4 || !ui.clip_rect().contains_rect(chip) {
        return (None, false);
    }
    let response = chrome::chip(
        ui,
        chip,
        NEW_CHART_CHIP,
        font,
        false,
        egui::Sense::click(),
        mode,
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(hint);
    (Some(chip), response.clicked())
}

/// Paint one of the five canonical [`meridian_egui::StepMark`] glyphs centred at
/// `centre` using the semantic mark palette for `mode`, scaled by `alpha`.
fn paint_inline_step_mark(
    painter: &egui::Painter,
    centre: egui::Pos2,
    mark: meridian_egui::StepMark,
    alpha: f32,
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    let glyph = mark_glyph(mark, mode.is_dark());
    let color = chrome::colour(match mark {
        meridian_egui::StepMark::NotRun => sem.marks.not_run,
        meridian_egui::StepMark::Running => sem.marks.running,
        meridian_egui::StepMark::Ok => sem.marks.ok,
        meridian_egui::StepMark::Failed => sem.marks.failed,
        meridian_egui::StepMark::Stale => sem.marks.stale,
    })
    .gamma_multiply(alpha);
    let r = control::STEP_MARK / 2.0;
    let stroke = egui::Stroke::new(control::STEP_MARK_STROKE, color);
    match glyph.shape {
        MarkShape::Ring => {
            painter.circle_stroke(centre, r, stroke);
        }
        MarkShape::HalfDisc => {
            painter.circle_stroke(centre, r, stroke);
            const STEPS: usize = 8;
            let mut pts = Vec::with_capacity(STEPS + 2);
            pts.push(centre);
            for i in 0..=STEPS {
                let a =
                    -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (i as f32 / STEPS as f32);
                pts.push(centre + egui::vec2(a.cos() * r, a.sin() * r));
            }
            painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
        }
        MarkShape::Disc => {
            painter.circle_filled(centre, control::STEP_MARK_DISC_RADIUS, color);
        }
        MarkShape::Diamond => {
            let d = control::STEP_MARK_DIAMOND_REACH;
            let pts = vec![
                centre - egui::vec2(0.0, d),
                centre + egui::vec2(d, 0.0),
                centre + egui::vec2(0.0, d),
                centre - egui::vec2(d, 0.0),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
        }
        MarkShape::RingWithCentre => {
            painter.circle_stroke(centre, r, stroke);
            painter.circle_filled(centre, control::STEP_MARK_DOT_RADIUS, color);
        }
    }
}

/// Paint a compact pill right-aligned ending at `right_x` when room allows,
/// returning `(new_right_x, painted_rect)`.
fn paint_trailing_pill(
    painter: &egui::Painter,
    row_rect: egui::Rect,
    min_left: f32,
    right_x: f32,
    text: &str,
    (bg, border, fg): (egui::Color32, egui::Color32, egui::Color32),
) -> (f32, Option<egui::Rect>) {
    let font = caption_font();
    let galley = painter.layout_no_wrap(text.to_owned(), font, fg);
    let pill_w = galley.size().x + spacing::SPACE_2 * 2.0;
    let pill_h = control::HEIGHT_XS;
    let left = right_x - pill_w;
    if left < min_left {
        return (right_x, None);
    }
    let pill_rect = egui::Rect::from_min_size(
        egui::pos2(left, row_rect.center().y - pill_h / 2.0),
        egui::vec2(pill_w, pill_h),
    );
    painter.rect(
        pill_rect,
        radius::CONTROL,
        bg,
        egui::Stroke::new(control::HAIRLINE, border),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            pill_rect.left() + spacing::SPACE_2,
            pill_rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    (left - spacing::SPACE_2, Some(pill_rect))
}

/// Paint a warning badge as [`paint_trailing_pill`] does, with its count alone
/// where its words do not fit
/// (`a_warning_badge_gives_its_count_where_its_words_do_not_fit`). The row's
/// hover gives them whole ([`badge_hover_text`]). `1 warn` is not shortened: a
/// step's row draws its `!` flag where that does not fit.
fn paint_warning_badge(
    painter: &egui::Painter,
    row_rect: egui::Rect,
    min_left: f32,
    right_x: f32,
    badge: &str,
    inks: (egui::Color32, egui::Color32, egui::Color32),
) -> (f32, Option<egui::Rect>) {
    let whole = paint_trailing_pill(painter, row_rect, min_left, right_x, badge, inks);
    match badge.split_once(' ') {
        Some((count, words)) if whole.1.is_none() && words != "warn" => {
            paint_trailing_pill(painter, row_rect, min_left, right_x, count, inks)
        }
        _ => whole,
    }
}

/// What a header's or a drawer's hover says: its warning badge and what its
/// filters left out, whole.
fn badge_hover_text(row: &SpineRow) -> Option<String> {
    let said: Vec<&str> = [&row.badge_text, &row.lost]
        .into_iter()
        .filter_map(|words| words.as_deref())
        .collect();
    (!said.is_empty()).then(|| said.join("\n\n"))
}

/// Paint a dashed horizontal or rectangular border using spacing tokens.
fn paint_dashed_rect(painter: &egui::Painter, rect: egui::Rect, stroke: egui::Stroke) {
    let dash = spacing::SPACE_2;
    let gap = spacing::SPACE_1;
    let mut x = rect.left();
    while x < rect.right() {
        let next = (x + dash).min(rect.right());
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(next, rect.top())],
            stroke,
        );
        painter.line_segment(
            [
                egui::pos2(x, rect.bottom()),
                egui::pos2(next, rect.bottom()),
            ],
            stroke,
        );
        x += dash + gap;
    }
    let mut y = rect.top();
    while y < rect.bottom() {
        let next = (y + dash).min(rect.bottom());
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.left(), next)],
            stroke,
        );
        painter.line_segment(
            [egui::pos2(rect.right(), y), egui::pos2(rect.right(), next)],
            stroke,
        );
        y += dash + gap;
    }
}

/// Draw a uniform left [`SpineRole::StageHeader`] row:
/// `[▸/▾] [rolled-up StepMark] [Stage pill] [quiet summary when collapsed] ... [amber badge] [+M] [×N]`.
fn stage_header_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    folds: bool,
    muted: bool,
    mode: Mode,
) -> (SpineRowDrawn, bool) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let interactive = folds && !muted && row.fold.is_some();
    let sense = if interactive {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), b.row), sense);
    if interactive {
        let _ = response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let Some(words) = badge_hover_text(row) {
        let _ = response.clone().on_hover_text(words);
    }

    let painter = ui.painter().with_clip_rect(rect);
    let alpha = if muted {
        ui.visuals().disabled_alpha()
    } else if row.dimmed {
        FILTER_DIM_ALPHA
    } else {
        1.0
    };
    let tint = |c: egui::Color32| c.gamma_multiply(alpha);

    let _ = paint_row_marks(
        &painter,
        rect,
        RowMarks {
            picked: row.selected,
            hovered: interactive && response.hovered(),
            on_canvas: false,
        },
        mode,
    );

    let mut x = rect.left() + spacing::SPACE_3;
    let cy = rect.center().y;

    // 1. Disclosure chevron (▸ collapsed / ▾ open)
    let chevron = match row.fold.as_ref() {
        Some(f) if f.folded => "\u{25b8}",
        Some(_) => "\u{25be}",
        None => "\u{25be}",
    };
    let chev_galley = painter.layout_no_wrap(
        chevron.to_string(),
        ui_font(),
        tint(chrome::colour(sem.text.muted)),
    );
    painter.galley(
        egui::pos2(x, cy - chev_galley.size().y / 2.0),
        chev_galley,
        tint(chrome::colour(sem.text.muted)),
    );
    x += spacing::SPACE_4;

    // 2. Rolled-up canonical StepMark glyph
    let mark = row.state.map(spine_state_mark);
    if let Some(m) = mark {
        let mark_cx = x + control::STEP_MARK / 2.0;
        paint_inline_step_mark(&painter, egui::pos2(mark_cx, cy), m, alpha, mode);
        x += control::STEP_MARK + spacing::SPACE_2;
    }

    // 3. Stage pill: one neutral contrast-gated ink (`stages.custom`) for every
    // stage — colour in Brightfield means column kind only.
    let stage_ink = sem.stages.custom;
    let pill_fg = tint(chrome::colour(stage_ink.foreground));
    let pill_bg = tint(chrome::colour(stage_ink.background));
    let pill_border = tint(chrome::colour(stage_ink.border));
    let pill_galley = painter.layout_no_wrap(row.label.clone(), caption_font(), pill_fg);
    let pill_w = pill_galley.size().x + spacing::SPACE_2 * 2.0;
    let pill_h = control::HEIGHT_XS;
    let pill_rect = egui::Rect::from_min_size(
        egui::pos2(x, cy - pill_h / 2.0),
        egui::vec2(
            pill_w.min((rect.right() - x - spacing::SPACE_3).max(spacing::SPACE_4)),
            pill_h,
        ),
    );
    painter.rect(
        pill_rect,
        radius::CONTROL,
        pill_bg,
        egui::Stroke::new(control::HAIRLINE, pill_border),
        egui::StrokeKind::Inside,
    );
    let text_pos = egui::pos2(
        pill_rect.left() + spacing::SPACE_2,
        pill_rect.center().y - pill_galley.size().y / 2.0,
    );
    let name_rect = egui::Rect::from_min_size(text_pos, pill_galley.size());
    painter
        .with_clip_rect(pill_rect)
        .galley(text_pos, pill_galley, pill_fg);
    x = pill_rect.right() + spacing::SPACE_2;

    // 4. Trailing badges right-to-left: ×N, +M hidden matches, amber warn/fail badge
    let mut right_x = rect.right() - spacing::SPACE_3;
    if let Some(count) = row.count_badge {
        let count_text = format!("\u{d7}{count}");
        let count_ink = tint(chrome::colour(sem.text.muted));
        let count_galley = painter.layout_no_wrap(count_text, caption_font(), count_ink);
        let left = right_x - count_galley.size().x;
        if left >= x {
            painter.galley(
                egui::pos2(left, cy - count_galley.size().y / 2.0),
                count_galley,
                count_ink,
            );
            right_x = left - spacing::SPACE_2;
        }
    }
    if row.hidden_matches > 0 {
        let match_text = format!("+{}", row.hidden_matches);
        let focus = tint(chrome::colour(sem.borders.focus));
        let bg = tint(chrome::colour(sem.tabs.active_background));
        right_x =
            paint_trailing_pill(&painter, rect, x, right_x, &match_text, (bg, focus, focus)).0;
    }
    if let Some(badge) = &row.badge_text {
        let warn = sem.role(meridian_design::Role::Warning);
        right_x = paint_warning_badge(
            &painter,
            rect,
            x,
            right_x,
            badge,
            (
                tint(chrome::colour(warn.background.base)),
                tint(chrome::colour(warn.border.base)),
                tint(chrome::colour(warn.foreground.base)),
            ),
        )
        .0;
    }

    // 5. Quiet summary when collapsed (clipped to remaining middle space)
    if let Some(summary) = &row.output {
        if right_x - x > spacing::SPACE_5 {
            let sum_ink = tint(chrome::colour(sem.text.muted));
            let sum_galley = painter.layout_no_wrap(summary.clone(), caption_font(), sum_ink);
            let room = egui::Rect::from_min_max(
                egui::pos2(x, rect.top()),
                egui::pos2(right_x, rect.bottom()),
            );
            painter.with_clip_rect(room).galley(
                egui::pos2(x, cy - sum_galley.size().y / 2.0),
                sum_galley,
                sum_ink,
            );
        }
    }

    let fold_rect =
        (interactive && response.interact_rect.is_positive()).then_some(response.interact_rect);
    (
        SpineRowDrawn {
            label: row.label.clone(),
            kind: row.output.clone().unwrap_or_default(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark,
            duration: None,
            fold_rect,
            flag: None,
            role: SpineRole::StageHeader,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas: None,
            washed: row.selected,
            chip: None,
            control: false,
            struck: false,
            muted,
            step: None,
            step_rect: None,
            dimmed: row.dimmed,
        },
        interactive && response.clicked(),
    )
}

/// Draw an authored [`SpineRole::GroupHeader`] row (`depth: 1`):
/// `▸ ● <group_name> [Kind] [amber badge] [×N]`.
fn group_header_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    folds: bool,
    muted: bool,
    mode: Mode,
) -> (SpineRowDrawn, bool) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let interactive = folds && !muted && row.fold.is_some();
    let sense = if interactive {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), b.row), sense);
    if interactive {
        let _ = response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let Some(words) = badge_hover_text(row) {
        let _ = response.clone().on_hover_text(words);
    }

    let painter = ui.painter().with_clip_rect(rect);
    let alpha = if muted {
        ui.visuals().disabled_alpha()
    } else if row.dimmed {
        FILTER_DIM_ALPHA
    } else {
        1.0
    };
    let tint = |c: egui::Color32| c.gamma_multiply(alpha);

    let _ = paint_row_marks(
        &painter,
        rect,
        RowMarks {
            picked: row.selected,
            hovered: interactive && response.hovered(),
            on_canvas: false,
        },
        mode,
    );

    let mut x = rect.left() + spacing::SPACE_5;
    let cy = rect.center().y;

    let chevron = match row.fold.as_ref() {
        Some(f) if f.folded => "\u{25b8}",
        _ => "\u{25be}",
    };
    let chev_galley = painter.layout_no_wrap(
        chevron.to_string(),
        ui_font(),
        tint(chrome::colour(sem.text.muted)),
    );
    painter.galley(
        egui::pos2(x, cy - chev_galley.size().y / 2.0),
        chev_galley,
        tint(chrome::colour(sem.text.muted)),
    );
    x += spacing::SPACE_4;

    let mark = row.state.map(spine_state_mark);
    if let Some(m) = mark {
        let mark_cx = x + control::STEP_MARK / 2.0;
        paint_inline_step_mark(&painter, egui::pos2(mark_cx, cy), m, alpha, mode);
        x += control::STEP_MARK + spacing::SPACE_2;
    }

    // Reserve right side for ×N, +M, amber badge, and optional kind pill.
    let mut right_x = rect.right() - spacing::SPACE_3;
    let name_min_width = spacing::SPACE_7;
    if let Some(count) = row.count_badge {
        let count_text = format!("\u{d7}{count}");
        let count_ink = tint(chrome::colour(sem.text.muted));
        let count_galley = painter.layout_no_wrap(count_text, caption_font(), count_ink);
        let left = right_x - count_galley.size().x;
        if left >= x + name_min_width {
            painter.galley(
                egui::pos2(left, cy - count_galley.size().y / 2.0),
                count_galley,
                count_ink,
            );
            right_x = left - spacing::SPACE_2;
        }
    }
    if row.hidden_matches > 0 {
        let match_text = format!("+{}", row.hidden_matches);
        let focus = tint(chrome::colour(sem.borders.focus));
        let bg = tint(chrome::colour(sem.tabs.active_background));
        right_x = paint_trailing_pill(
            &painter,
            rect,
            x + name_min_width,
            right_x,
            &match_text,
            (bg, focus, focus),
        )
        .0;
    }
    if let Some(badge) = &row.badge_text {
        let warn = sem.role(meridian_design::Role::Warning);
        right_x = paint_warning_badge(
            &painter,
            rect,
            x + name_min_width,
            right_x,
            badge,
            (
                tint(chrome::colour(warn.background.base)),
                tint(chrome::colour(warn.border.base)),
                tint(chrome::colour(warn.foreground.base)),
            ),
        )
        .0;
    }
    if let Some(kind_badge) = &row.kind_badge {
        right_x = paint_trailing_pill(
            &painter,
            rect,
            x + name_min_width,
            right_x,
            kind_badge,
            (
                tint(chrome::colour(sem.surfaces.sunken)),
                tint(chrome::colour(sem.borders.subtle)),
                tint(chrome::colour(sem.text.secondary)),
            ),
        )
        .0;
    }

    let name_ink = tint(chrome::colour(sem.text.primary));
    let galley = painter.layout_no_wrap(row.label.clone(), ui_font(), name_ink);
    let name_rect =
        egui::Rect::from_min_size(egui::pos2(x, cy - galley.size().y / 2.0), galley.size());
    let room = egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2(right_x.max(x), rect.bottom()),
    );
    painter
        .with_clip_rect(room)
        .galley(name_rect.min, galley, name_ink);

    let fold_rect =
        (interactive && response.interact_rect.is_positive()).then_some(response.interact_rect);
    (
        SpineRowDrawn {
            label: row.label.clone(),
            kind: row.kind_badge.clone().unwrap_or_default(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark,
            duration: None,
            fold_rect,
            flag: None,
            role: SpineRole::GroupHeader,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas: None,
            washed: row.selected,
            chip: None,
            control: false,
            struck: false,
            muted,
            step: None,
            step_rect: None,
            dimmed: row.dimmed,
        },
        interactive && response.clicked(),
    )
}

/// Centre x-coordinate of gutter `lane` starting at `origin`, matching
/// [`meridian_egui::step_row()`].
fn gutter_lane_x(origin: f32, lane: u8, t: &meridian_egui::Tokens) -> f32 {
    origin + t.gutter_pad + f32::from(lane) * t.gutter_lane + t.gutter_lane / 2.0
}

/// Paint any active vertical `through` lanes for a non-`step_row` spine row
/// (`PlumbingDrawer` or `DrawerStep`) at the exact gutter x-coordinates used
/// by [`meridian_egui::step_row()`]. Returns the trailing edge of the painted
/// gutter when at least one lane was drawn, or `None` when `through` is empty.
fn paint_through_lanes(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    section_indent: f32,
    through: &[u8],
    alpha: f32,
    mode: Mode,
) -> Option<f32> {
    use meridian_egui::MeridianUi;
    let max_lane = through.iter().copied().max()?;
    let t = ui.tokens();
    let sem = semantic(mode.is_dark());
    let stroke = egui::Stroke::new(
        t.gutter_edge_stroke,
        chrome::colour(sem.borders.strong).gamma_multiply(alpha),
    );
    let origin = rect.left() + section_indent;
    for &lane in through {
        let x = gutter_lane_x(origin, lane, t);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            stroke,
        );
    }
    Some(origin + 2.0 * t.gutter_pad + f32::from(max_lane.saturating_add(1)) * t.gutter_lane)
}

/// Draw a dashed inset [`SpineRole::PlumbingDrawer`] row beneath an outcome node:
/// `▸ <drawer.label> · <kinds> [amber badge]`.
fn plumbing_drawer_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    folds: bool,
    muted: bool,
    section_indent: f32,
    mode: Mode,
) -> (SpineRowDrawn, bool) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let interactive = folds && !muted && row.fold.is_some();
    let sense = if interactive {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), b.row), sense);
    if interactive {
        let _ = response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let Some(words) = badge_hover_text(row) {
        let _ = response.clone().on_hover_text(words);
    }

    let painter = ui.painter().with_clip_rect(rect);
    let alpha = if muted {
        ui.visuals().disabled_alpha()
    } else if row.dimmed {
        FILTER_DIM_ALPHA
    } else {
        1.0
    };
    let tint = |c: egui::Color32| c.gamma_multiply(alpha);

    let through_right = paint_through_lanes(
        ui,
        &painter,
        rect,
        section_indent,
        &row.lanes.through,
        alpha,
        mode,
    );

    let indent = f32::from(row.depth.min(3)) * spacing::SPACE_3;
    let right_bound = if ui.clip_rect().is_positive() {
        rect.right().min(ui.clip_rect().right())
    } else {
        rect.right()
    };
    let mut box_left = rect.left() + spacing::SPACE_3 + indent;
    if let Some(gutter_right) = through_right {
        box_left = box_left.max(gutter_right + spacing::SPACE_1);
    }
    let box_right = (right_bound - spacing::SPACE_3).max(box_left);
    let box_rect = egui::Rect::from_min_max(
        egui::pos2(box_left, rect.top() + spacing::SPACE_1 / 2.0),
        egui::pos2(box_right, rect.bottom() - spacing::SPACE_1 / 2.0),
    );
    let bg = if interactive && response.hovered() {
        chrome::colour(sem.rows.hover_background)
    } else {
        tint(chrome::colour(sem.surfaces.sunken))
    };
    painter.rect_filled(box_rect, radius::CONTROL, bg);
    paint_dashed_rect(
        &painter,
        box_rect,
        egui::Stroke::new(control::HAIRLINE, tint(chrome::colour(sem.borders.subtle))),
    );

    let mut x = box_rect.left() + spacing::SPACE_2;
    let cy = box_rect.center().y;
    let chevron = match row.fold.as_ref() {
        Some(f) if f.folded => "\u{25b8}",
        _ => "\u{25be}",
    };
    let chev_ink = tint(chrome::colour(sem.text.muted));
    let chev_galley = painter.layout_no_wrap(chevron.to_string(), caption_font(), chev_ink);
    painter.galley(
        egui::pos2(x, cy - chev_galley.size().y / 2.0),
        chev_galley,
        chev_ink,
    );
    x += spacing::SPACE_3;

    // Paint the rolled-up step mark on the drawer row when its folded steps
    // carry an actionable state (`Failed`, `Stale`, or `Running`), keeping quiet
    // (`Ok` / `NotRun`) drawers uncluttered and recording `mark: None` when no
    // mark is painted
    // (`failed_ingest_step_run_from_model_pane_auto_expands_its_plumbing_drawer`).
    let drawn_mark = row.state.map(spine_state_mark).filter(|m| {
        matches!(
            m,
            meridian_egui::StepMark::Failed
                | meridian_egui::StepMark::Stale
                | meridian_egui::StepMark::Running
        )
    });
    if let Some(m) = drawn_mark {
        let mark_cx = x + control::STEP_MARK / 2.0;
        paint_inline_step_mark(&painter, egui::pos2(mark_cx, cy), m, alpha, mode);
        x += control::STEP_MARK + spacing::SPACE_1;
    }

    let mut right_x = box_rect.right() - spacing::SPACE_2;
    if row.hidden_matches > 0 {
        let match_text = format!("+{}", row.hidden_matches);
        let focus = tint(chrome::colour(sem.borders.focus));
        let mbg = tint(chrome::colour(sem.tabs.active_background));
        right_x = paint_trailing_pill(
            &painter,
            box_rect,
            x + spacing::SPACE_6,
            right_x,
            &match_text,
            (mbg, focus, focus),
        )
        .0;
    }
    if let Some(badge) = &row.badge_text {
        let warn = sem.role(meridian_design::Role::Warning);
        right_x = paint_warning_badge(
            &painter,
            box_rect,
            x + spacing::SPACE_6,
            right_x,
            badge,
            (
                tint(chrome::colour(warn.background.base)),
                tint(chrome::colour(warn.border.base)),
                tint(chrome::colour(warn.foreground.base)),
            ),
        )
        .0;
    }
    if let Some(lost) = &row.lost {
        // Rows a filter left out are its work and no warning, so they are
        // written in the row's own ink.
        let ink = tint(chrome::colour(sem.text.muted));
        let galley = painter.layout_no_wrap(lost.clone(), caption_font(), ink);
        let left = right_x - galley.size().x;
        if left >= x + spacing::SPACE_6 {
            painter.galley(egui::pos2(left, cy - galley.size().y / 2.0), galley, ink);
            right_x = left - spacing::SPACE_2;
        }
    }

    let full_text = match &row.kind_badge {
        Some(kinds) if !kinds.is_empty() => format!("{} \u{b7} {kinds}", row.label),
        _ => row.label.clone(),
    };
    let text_ink = tint(chrome::colour(sem.text.secondary));
    let font = caption_font();
    let max_text_w = (right_x - x).max(0.0);
    let fitted = fit_text_with_ellipsis(&painter, &full_text, &font, max_text_w);
    let galley = painter.layout_no_wrap(fitted, font, text_ink);
    let name_rect =
        egui::Rect::from_min_size(egui::pos2(x, cy - galley.size().y / 2.0), galley.size());
    let room = egui::Rect::from_min_max(
        egui::pos2(x, box_rect.top()),
        egui::pos2(right_x.max(x), box_rect.bottom()),
    );
    painter
        .with_clip_rect(room)
        .galley(name_rect.min, galley, text_ink);

    let fold_rect =
        (interactive && response.interact_rect.is_positive()).then_some(response.interact_rect);
    (
        SpineRowDrawn {
            label: row.label.clone(),
            kind: row.badge_text.clone().unwrap_or_default(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark: drawn_mark,
            duration: None,
            fold_rect,
            flag: None,
            role: SpineRole::PlumbingDrawer,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas: None,
            washed: false,
            chip: None,
            control: false,
            struck: false,
            muted,
            step: None,
            step_rect: None,
            dimmed: row.dimmed,
        },
        interactive && response.clicked(),
    )
}

/// Draw an indented [`SpineRole::DrawerStep`] row inside an open plumbing drawer.
fn drawer_step_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    (on_canvas, senses_click, muted): (bool, bool, bool),
    section_indent: f32,
    step_menu: Option<StepMenu<'_>>,
    mode: Mode,
) -> (SpineRowDrawn, bool, Option<StepAsk>) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_GRID);
    let sense = if (senses_click && !muted) || step_menu.is_some() {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), b.row), sense);
    if senses_click && !muted {
        let _ = response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let Some(words) = spine_row_hover_text(row) {
        let _ = response.clone().on_hover_text(words);
    }
    let menu = step_menu.and_then(|menu| menu.show(&response));

    let painter = ui.painter().with_clip_rect(rect);
    let alpha = if muted {
        ui.visuals().disabled_alpha()
    } else if row.dimmed {
        FILTER_DIM_ALPHA
    } else {
        1.0
    };
    let tint = |c: egui::Color32| c.gamma_multiply(alpha);

    let on_canvas_rect = paint_row_marks(
        &painter,
        rect,
        RowMarks {
            picked: row.selected,
            hovered: senses_click && !muted && response.hovered(),
            on_canvas,
        },
        mode,
    );

    let through_right = paint_through_lanes(
        ui,
        &painter,
        rect,
        section_indent,
        &row.lanes.through,
        alpha,
        mode,
    );

    let indent = f32::from(row.depth.min(4)) * spacing::SPACE_3;
    let mut x = rect.left() + spacing::SPACE_3 + indent;
    if let Some(gutter_right) = through_right {
        x = x.max(gutter_right + spacing::SPACE_2);
    }
    let cy = rect.center().y;

    let mark = row
        .state
        .map_or_else(|| marker_mark(row.marker), spine_state_mark);
    let mark_cx = x + control::STEP_MARK / 2.0;
    paint_inline_step_mark(&painter, egui::pos2(mark_cx, cy), mark, alpha, mode);
    x += control::STEP_MARK + spacing::SPACE_2;

    let mut right_x = rect.right() - spacing::SPACE_3;
    if let Some(badge) = &row.badge_text {
        let warn = sem.role(meridian_design::Role::Warning);
        right_x = paint_warning_badge(
            &painter,
            rect,
            x + spacing::SPACE_6,
            right_x,
            badge,
            (
                tint(chrome::colour(warn.background.base)),
                tint(chrome::colour(warn.border.base)),
                tint(chrome::colour(warn.foreground.base)),
            ),
        )
        .0;
    } else if let Some(trailing) = row.output.as_deref().or(row.kind_badge.as_deref()) {
        let trail_ink = tint(chrome::colour(sem.text.muted));
        let trail_galley = painter.layout_no_wrap(trailing.to_owned(), caption_font(), trail_ink);
        let left = right_x - trail_galley.size().x;
        if left >= x + spacing::SPACE_6 {
            painter.galley(
                egui::pos2(left, cy - trail_galley.size().y / 2.0),
                trail_galley,
                trail_ink,
            );
            right_x = left - spacing::SPACE_2;
        }
    }

    let name_ink = tint(chrome::colour(if row.struck {
        sem.text.secondary
    } else {
        sem.text.primary
    }));
    let galley = painter.layout_no_wrap(row.shown().to_owned(), ui_font(), name_ink);
    let name_rect =
        egui::Rect::from_min_size(egui::pos2(x, cy - galley.size().y / 2.0), galley.size());
    let room = egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2(right_x.max(x), rect.bottom()),
    );
    let clipped = painter.with_clip_rect(room);
    clipped.galley(name_rect.min, galley, name_ink);
    let rule_right = name_rect.right().min(room.right());
    if row.struck && rule_right > name_rect.left() {
        let y = name_rect.center().y;
        clipped.line_segment(
            [egui::pos2(name_rect.left(), y), egui::pos2(rule_right, y)],
            egui::Stroke::new(control::HAIRLINE, name_ink),
        );
    }

    let visible_control = senses_click && !muted && response.interact_rect.is_positive();
    (
        SpineRowDrawn {
            label: row.label.clone(),
            kind: row
                .output
                .as_deref()
                .or(row.kind_badge.as_deref())
                .unwrap_or_default()
                .to_string(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark: Some(mark),
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::DrawerStep,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas: on_canvas_rect.filter(|_| on_canvas),
            washed: row.selected,
            chip: None,
            control: visible_control,
            struck: row.struck,
            muted,
            step: Some(row.label.clone()),
            step_rect: visible_control
                .then(|| rect.intersect(ui.clip_rect()))
                .filter(|r| r.is_positive()),
            dimmed: row.dimmed,
        },
        visible_control && response.clicked(),
        menu,
    )
}

/// The word on the chip in the spine's head.
const GRAPH_CHIP: &str = "graph";

/// What a plain list's head row calls the graph.
const PLAIN_GRAPH: &str = "Graph";

/// The word a spine's caption opens with.
const SPINE_CAPTION: &str = "SPINE";

/// The word on the Spine header's compact-fold reset chip.
pub const COMPACT_CHIP: &str = "Compact";

/// The words on the Spine header's expand-all chip.
pub const EXPAND_ALL_CHIP: &str = "Expand all";

/// The words on the spine head's New chart chip.
pub const NEW_CHART_CHIP: &str = "+ new chart";

/// What hovering the graph chip says.
pub const GRAPH_CHIP_HINT: &str =
    "Switch the canvas between the Protocol's graph and the view it held";

/// One **spine row** (`Asset`, `Step`, or `Model`), drawn by the design
/// system's step row ([`meridian_egui::step_row()`]): the graph's edges in its
/// gutter with the row's state mark on its lane, an optional fold control, the
/// name, what the row produced, and for a step its timeline bar and duration.
///
/// # The two marks of place
///
/// The row the canvas holds is the step row's *focused* row, its selection
/// wash; [`SpineRow::selected`] is its *cursor*, where the keys act. They are
/// two facts drawn by two marks, so a reader who has picked a row while the
/// canvas shows another is told both, and a row that is both carries both.
///
/// # What a row's mark says
///
/// A step row, a merged 1:1 `(Step, Asset)` table row, a family tile (rolled
/// up from its members), and the model step row carry a [`SpineState`] in
/// `row.state` and draw that state's mark. Only rows with no `state` (such as
/// an unproduced external file or a multi-output child table) fall back to
/// their existence marker: a thing that is there is ok, and one that is not,
/// or is in no file yet, is not run. A step made from typed SQL says
/// `not recorded` where a step that ran says what it made, since its mark
/// alone reads as any step not run.
///
/// # What the row is told
///
/// - A row that is not a control is the step row's inert row: a readout with
///   no click, hover or keyboard focus, its cursor and wash kept.
/// - A step removed and not yet saved is the step row's struck row, its name
///   in the secondary ink with a rule through it, both inside the row so they
///   fade with a muted row.
/// - A family's row where its fold is not answered (`folds` false while the
///   spine is picking a table for an operation) shows a folded family's member
///   count alone, with no control, and an unfolded family's first member
///   neither.
///
/// # What Brightfield adds over the component
///
/// - A row the spine mutes while it picks a table is drawn disabled, so the
///   tables are what the eye lands on.
/// - A step short of the open standard has a warning flag after its name.
///
/// `timed` says whether any step of the spine has a timing: a spine with none
/// draws no timeline column on any row. Standalone `Step` and `Model` rows
/// (`StepEntry::Step`) reserve the timeline column when `timed` holds; merged
/// step/table rows (`StepEntry::Table`) still carry `row.timing` for row hover
/// tooltips, but do not reserve the timeline column so table names keep full
/// width after a run.
fn spine_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    on_canvas: bool,
    (senses_click, muted, folds): (bool, bool, bool),
    (lanes, timed, section_indent): (u8, bool, f32),
    step_menu: Option<StepMenu<'_>>,
    mode: Mode,
) -> (SpineRowDrawn, SpineRowClicks) {
    use meridian_egui::{Fold, Gutter, StepEntry, StepRow, Timeline};

    let entry = match row.role {
        SpineRole::Step | SpineRole::Model => StepEntry::Step,
        _ => StepEntry::Table,
    };
    let mark = row
        .state
        .map_or_else(|| marker_mark(row.marker), spine_state_mark);
    let node = row.lanes.node;
    let fold = row.fold.as_ref().filter(|_| folds).map(|f| {
        if f.folded {
            Fold::Folded { members: f.members }
        } else {
            Fold::Unfolded
        }
    });
    let members = row
        .fold
        .as_ref()
        .filter(|f| !folds && f.folded)
        .map(|f| f.members);
    let output = row.output.as_deref().or(row.kind_badge.as_deref());
    let duration = row.timing.as_ref().map(|t| t.duration.as_str());
    let config = |gutter_lanes| {
        let mut config = StepRow::new(
            entry,
            Gutter {
                lanes: gutter_lanes,
                node,
                through: &row.lanes.through,
                from_above: &row.lanes.from_above,
                to_below: &row.lanes.to_below,
            },
            mark,
            row.shown(),
        )
        .focused(on_canvas)
        .cursor(row.selected)
        .inert(!senses_click)
        .struck(row.struck)
        .timeline_column(timed && entry == StepEntry::Step);
        if let Some(output) = output {
            config = config.output(output);
        }
        if let (Some(timing), Some(duration)) = (row.timing.as_ref(), duration) {
            let (start, end) = timing.span.unwrap_or((f32::NAN, f32::NAN));
            config = config.timeline(Timeline { start, end }, duration);
        }
        if let Some(fold) = fold {
            config = config.fold(fold);
        }
        if let Some(members) = members {
            config = config.members(members);
        }
        config
    };

    let drawn = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if section_indent > 0.0 {
                ui.add_space(section_indent);
            }
            ui.scope(|ui| {
                if muted && !senses_click {
                    ui.disable();
                } else if muted {
                    ui.multiply_opacity(ui.visuals().disabled_alpha());
                } else if row.dimmed {
                    // Dimmed rows during filtering stay clickable (never disabled).
                    ui.multiply_opacity(FILTER_DIM_ALPHA);
                }
                meridian_egui::step_row(ui, config(lanes))
            })
            .inner
        })
        .inner;
    let rect = drawn.response.rect;
    let (fold_rect, name_rect) = (
        drawn.fold_rect.filter(|r| ui.clip_rect().intersects(*r)),
        drawn.name_rect,
    );
    let response = if step_menu.is_some() && !drawn.response.sense.senses_click() {
        drawn.response.interact(egui::Sense::click())
    } else {
        drawn.response.clone()
    };
    let menu = step_menu.and_then(|menu| menu.show(&response));
    let (timeline_kept, output_kept) = (drawn.timeline_kept, drawn.output_kept);

    let alpha = if muted {
        ui.visuals().disabled_alpha()
    } else if row.dimmed {
        FILTER_DIM_ALPHA
    } else {
        1.0
    };
    let tint = |c: egui::Color32| c.gamma_multiply(alpha);

    // Trailing hidden-match pill (`+N`) and amber badge on warning/quarantine
    // or collapsed Family rows when room permits.
    let mut room_right = name_room_right(ui, rect, output.filter(|_| output_kept), timeline_kept);
    let mut badge_rect = None;
    if row.hidden_matches > 0 {
        let sem = semantic(mode.is_dark());
        let painter = ui.painter().with_clip_rect(rect);
        let min_left = name_rect.right() + spacing::SPACE_2;
        let match_text = format!("+{}", row.hidden_matches);
        let focus = tint(chrome::colour(sem.borders.focus));
        let bg = tint(chrome::colour(sem.tabs.active_background));
        room_right = paint_trailing_pill(
            &painter,
            rect,
            min_left,
            room_right,
            &match_text,
            (bg, focus, focus),
        )
        .0;
    }
    if let Some(badge) = &row.badge_text {
        let sem = semantic(mode.is_dark());
        let warn = sem.role(meridian_design::Role::Warning);
        let painter = ui.painter().with_clip_rect(rect);
        let min_left = name_rect.right() + spacing::SPACE_2;
        let (next_right, painted) = paint_warning_badge(
            &painter,
            rect,
            min_left,
            room_right,
            badge,
            (
                tint(chrome::colour(warn.background.base)),
                tint(chrome::colour(warn.border.base)),
                tint(chrome::colour(warn.foreground.base)),
            ),
        );
        room_right = next_right;
        badge_rect = painted;
    }

    if let Some(words) = spine_row_hover_text(row) {
        if response.enabled() {
            response.clone().on_hover_text(words);
        } else {
            response.clone().on_disabled_hover_text(words);
        }
    }
    let flag = if row.marks.is_empty() {
        None
    } else {
        // When the trailing `"N warn"` badge already rendered, reuse its rect
        // as the warning flag metadata so the badge and `!` dot never collide
        // at 160-240 pt widths.
        badge_rect.or_else(|| step_row_flag(ui, rect, name_rect, room_right, alpha, mode))
    };

    let visible_control = senses_click && drawn.response.interact_rect.is_positive();
    let step_rect = if !visible_control || muted {
        None
    } else if row.role == SpineRole::Asset && row.step.is_some() {
        let right = name_rect.left().clamp(rect.left(), rect.right());
        let mark_box = egui::Rect::from_min_max(rect.min, egui::pos2(right, rect.bottom()))
            .intersect(ui.clip_rect());
        mark_box.is_positive().then_some(mark_box)
    } else if row.role == SpineRole::Step {
        let full = rect.intersect(ui.clip_rect());
        full.is_positive().then_some(full)
    } else {
        None
    };
    let step_clicked = row.role == SpineRole::Asset
        && row.step.is_some()
        && drawn.clicked
        && step_rect.is_some_and(|sr| {
            drawn
                .response
                .interact_pointer_pos()
                .is_some_and(|pos| sr.contains(pos))
        });
    (
        SpineRowDrawn {
            label: row.label.clone(),
            kind: output
                .filter(|_| output_kept)
                .unwrap_or_default()
                .to_string(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark: node.map(|_| mark),
            duration: duration
                .filter(|_| (entry == StepEntry::Step || row.step.is_some()) && timeline_kept)
                .map(str::to_string),
            fold_rect,
            flag,
            role: row.role,
            rect,
            name_rect,
            kind_rect: None,
            on_canvas: on_canvas.then_some(rect),
            washed: row.selected,
            chip: None,
            control: visible_control,
            struck: row.struck,
            muted,
            step: row.step_id().map(str::to_string),
            step_rect,
            dimmed: row.dimmed,
        },
        SpineRowClicks {
            row: drawn.clicked && !step_clicked,
            step: step_clicked,
            fold: drawn.fold_clicked,
            menu,
        },
    )
}

/// Hover tooltip text for a step, merged step/asset, or drawer-step Spine row:
/// combines its warning badge, measured step duration (when present) and any open-standard marks
/// (`merged_step_table_row_shows_row_count_and_step_mark`).
fn spine_row_hover_text(row: &SpineRow) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    // A narrow rail has no room for what the step lost beside its name, so the
    // pointer reads it here.
    if row.lost.is_some() {
        parts.extend(row.output.clone());
    }
    // Nor, on a narrow one, for its warning badge's words.
    if let Some(badge) = &row.badge_text {
        if !parts.iter().any(|said| said.contains(badge.as_str())) {
            parts.push(badge.clone());
        }
    }
    if let Some(timing) = &row.timing {
        if !timing.duration.is_empty() {
            parts.push(format!("Duration: {}", timing.duration));
        }
    }
    if let Some(rows) = row.row_count.filter(|_| row.lost.is_none()) {
        parts.push(super::spine::rows_output(rows));
    }
    if !row.marks.is_empty() {
        parts.push(row.marks.join("\n\n"));
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// The warning flag a step row draws after its name when the step lacks
/// something against the open standard.
fn step_row_flag(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    name_rect: egui::Rect,
    room_right: f32,
    alpha: f32,
    mode: Mode,
) -> Option<egui::Rect> {
    let size = meridian_design::typography::UI_SIZE;
    let left = name_rect.right() + spacing::SPACE_2;
    if name_rect.width() <= 0.0 || left + size > room_right.min(rect.right()) {
        return None;
    }
    let flag = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - size / 2.0),
        egui::vec2(size, size),
    );
    let warning = semantic(mode.is_dark()).role(meridian_design::Role::Warning);
    let painter = ui.painter().with_clip_rect(rect);
    painter.circle_filled(
        flag.center(),
        size / 2.0,
        chrome::colour(warning.background.base).gamma_multiply(alpha),
    );
    painter.text(
        flag.center(),
        egui::Align2::CENTER_CENTER,
        "!",
        egui::FontId::proportional(size * 0.8),
        chrome::colour(warning.foreground.base).gamma_multiply(alpha),
    );
    Some(flag)
}

/// What a click on one spine row asked for.
#[derive(Clone, Copy, Debug, Default)]
struct SpineRowClicks {
    /// The row itself, on a row that is a control.
    row: bool,
    /// The leading `StepMark` target on a merged 1:1 `(Step, Asset)` row.
    step: bool,
    /// Its fold control.
    fold: bool,
    /// What was chosen from its menu, if anything.
    menu: Option<StepAsk>,
}

/// The step mark a step's [`SpineState`] draws, one to one.
#[must_use]
pub fn spine_state_mark(state: SpineState) -> meridian_egui::StepMark {
    use meridian_egui::StepMark;
    match state {
        SpineState::NotRun => StepMark::NotRun,
        SpineState::Running => StepMark::Running,
        SpineState::Ok => StepMark::Ok,
        SpineState::Failed => StepMark::Failed,
        SpineState::Stale => StepMark::Stale,
    }
}

/// Draw the thin column of step marks (`meridian_egui::step_mark`) for the
/// step rows in `spine` (`thin_shows_one_mark_per_step_with_the_focused_one_marked`),
/// inside a vertical scroll area so tall Protocols scroll within the rail.
///
/// The column stands on the window's frame. The marks this file paints itself,
/// a quarantine diamond and a pending cell, take the frame's hover fill. An
/// ordinary mark is `step_mark`'s to paint, with the hover fill under it,
/// and that fill is the one chosen for a row on a sheet: it is opaque, so a
/// fill laid under it here would not show.
pub fn spine_thin_ui(
    ui: &mut egui::Ui,
    spine: &Spine,
    focused_row: Option<usize>,
    pending: &[crate::spine::PendingSpineStep],
    mode: Mode,
) -> (Vec<ThinMarkDrawn>, Option<usize>) {
    let mut drawn = Vec::new();
    let mut clicked = None;
    let mut pending_drawn = vec![false; pending.len()];
    let mut last_rect: Option<egui::Rect> = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(spacing::SPACE_1);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, spacing::SPACE_1);
            for (idx, row) in spine.rows.iter().enumerate() {
                if row.has_thin_quarantine() {
                    if let Some((q_step, _, q_table, q_rows, q_state)) = &row.quarantine_step {
                        let q = crate::spine::QuarantineBadgeInfo {
                            table_name: q_table.clone(),
                            failed_rows: *q_rows,
                        };
                        let mark = spine_state_mark(*q_state);
                        let state_word = meridian_design::marks::word(mark);
                        let focused = focused_row == Some(idx);
                        let tip = format!("{} ({state_word})", q.thin_tooltip());
                        let (resp, kind) = if mark == meridian_egui::StepMark::Ok {
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(spacing::SPACE_2);
                                    thin_quarantine_diamond(ui, focused, mode)
                                })
                                .inner
                                .on_hover_text(tip.clone());
                            (resp, ThinMarkKind::Quarantine)
                        } else {
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(spacing::SPACE_2);
                                    meridian_egui::step_mark(ui, mark, focused)
                                })
                                .inner
                                .on_hover_text(tip.clone());
                            (resp, ThinMarkKind::Step)
                        };
                        if resp.clicked() {
                            clicked = Some(idx);
                        }
                        let visible = ui.clip_rect().intersects(resp.rect);
                        last_rect = Some(resp.rect);
                        drawn.push(ThinMarkDrawn {
                            step: q_step.clone(),
                            shown: q.table_name,
                            mark,
                            kind,
                            tooltip: tip,
                            focused,
                            rect: resp.rect,
                            visible,
                            clickable: true,
                        });
                    }
                    continue;
                }
                if !row.is_thin_step() {
                    continue;
                }
                let step_name = row.step.as_deref().unwrap_or(row.label.as_str());
                let asset_row = if row.role == SpineRole::Asset {
                    Some(row)
                } else {
                    first_step_asset(spine, idx)
                };
                let quarantine = asset_row.and_then(|asset| {
                    let rows = asset.row_count.filter(|&n| n > 0)?;
                    asset
                        .label
                        .ends_with("__failed")
                        .then(|| crate::spine::QuarantineBadgeInfo {
                            table_name: asset.label.clone(),
                            failed_rows: rows,
                        })
                });
                let mark = row
                    .state
                    .map_or_else(|| marker_mark(row.marker), spine_state_mark);
                let state_word = meridian_design::marks::word(mark);
                let focused = focused_row == Some(idx);
                let display_step = if row.role == SpineRole::Asset {
                    step_name
                } else {
                    row.shown()
                };
                let (resp, kind, shown, tooltip) = if row.marker == SpineMarker::Unrecorded {
                    let tip = crate::spine::pending_tooltip(display_step, true);
                    let resp = draw_thin_pending_cell(ui, last_rect, focused, true, mode)
                        .on_hover_text(tip.clone());
                    (resp, ThinMarkKind::Pending, display_step.to_string(), tip)
                } else {
                    match quarantine {
                        Some(q) if mark == meridian_egui::StepMark::Ok => {
                            let tip = format!("{} ({state_word})", q.thin_tooltip());
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(spacing::SPACE_2);
                                    thin_quarantine_diamond(ui, focused, mode)
                                })
                                .inner
                                .on_hover_text(tip.clone());
                            (resp, ThinMarkKind::Quarantine, q.table_name, tip)
                        }
                        Some(q) => {
                            let tip = format!("{} ({state_word})", q.thin_tooltip());
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(spacing::SPACE_2);
                                    meridian_egui::step_mark(ui, mark, focused)
                                })
                                .inner
                                .on_hover_text(tip.clone());
                            (resp, ThinMarkKind::Step, q.table_name, tip)
                        }
                        None => {
                            let tip = match asset_row {
                                Some(asset) if asset.output.is_some() => format!(
                                    "{display_step} \u{b7} {} \u{b7} {} ({state_word})",
                                    asset.shown(),
                                    asset.output.as_deref().unwrap_or_default()
                                ),
                                _ => format!("{display_step} ({state_word})"),
                            };
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(spacing::SPACE_2);
                                    meridian_egui::step_mark(ui, mark, focused)
                                })
                                .inner
                                .on_hover_text(tip.clone());
                            (resp, ThinMarkKind::Step, display_step.to_string(), tip)
                        }
                    }
                };
                if resp.clicked() {
                    clicked = Some(idx);
                }
                let visible = ui.clip_rect().intersects(resp.rect);
                last_rect = Some(resp.rect);
                drawn.push(ThinMarkDrawn {
                    step: step_name.to_string(),
                    shown,
                    mark,
                    kind,
                    tooltip,
                    focused,
                    rect: resp.rect,
                    visible,
                    clickable: true,
                });

                for (p_idx, p) in pending.iter().enumerate() {
                    if !pending_drawn[p_idx]
                        && asset_row.is_some_and(|a| a.label.eq_ignore_ascii_case(&p.parent_table))
                    {
                        let mark_drawn = draw_thin_pending_mark(ui, last_rect, p, mode);
                        last_rect = Some(mark_drawn.rect);
                        drawn.push(mark_drawn);
                        pending_drawn[p_idx] = true;
                    }
                }
            }
            for (p_idx, p) in pending.iter().enumerate() {
                if !pending_drawn[p_idx] {
                    let mark_drawn = draw_thin_pending_mark(ui, last_rect, p, mode);
                    last_rect = Some(mark_drawn.rect);
                    drawn.push(mark_drawn);
                }
            }
        });
    (drawn, clicked)
}

/// First asset row listed under standalone step `step_idx` before the next
/// step, header, or model row.
fn first_step_asset(spine: &Spine, step_idx: usize) -> Option<&SpineRow> {
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(
            row.role,
            SpineRole::Step | SpineRole::Model | SpineRole::StageHeader | SpineRole::GroupHeader
        ) {
            break;
        }
        if row.role == SpineRole::Asset {
            return Some(row);
        }
    }
    None
}

/// Paint a dashed vertical connector between two `y` coordinates along `x`.
fn paint_dashed_vertical(
    painter: &egui::Painter,
    x: f32,
    y_start: f32,
    y_end: f32,
    stroke: egui::Stroke,
) {
    if y_end <= y_start {
        return;
    }
    let dash = spacing::SPACE_1;
    let gap = spacing::SPACE_1;
    let mut y = y_start;
    while y < y_end {
        let next = (y + dash).min(y_end);
        painter.line_segment([egui::pos2(x, y), egui::pos2(x, next)], stroke);
        y += dash + gap;
    }
}

/// Paint a dashed hollow circle centred at `centre` with radius `r`.
fn paint_dashed_circle(painter: &egui::Painter, centre: egui::Pos2, r: f32, stroke: egui::Stroke) {
    const DASHES: usize = 6;
    const SUB_STEPS: usize = 3;
    let step_angle = std::f32::consts::TAU / DASHES as f32;
    let dash_arc = step_angle * 0.56;
    for i in 0..DASHES {
        let start = -std::f32::consts::FRAC_PI_2 + i as f32 * step_angle;
        let pts: Vec<egui::Pos2> = (0..=SUB_STEPS)
            .map(|s| {
                let a = start + dash_arc * (s as f32 / SUB_STEPS as f32);
                centre + egui::vec2(a.cos() * r, a.sin() * r)
            })
            .collect();
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// Paint the warning-ink outlined diamond mark for an `ok` failed-rows
/// quarantine table in [`crate::spine::SpineWidth::Thin`].
fn thin_quarantine_diamond(ui: &mut egui::Ui, focused: bool, mode: Mode) -> egui::Response {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(t.step_mark_cell), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let sem = semantic(mode.is_dark());
        let painter = ui.painter();
        if focused {
            painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.selected_background));
            painter.rect_filled(row_bar(rect), 0.0, chrome::colour(sem.rows.cursor_bar));
        } else if response.hovered() {
            // The thin column stands on the window's frame, where a row's
            // hover fill all but vanishes.
            painter.rect_filled(rect, 0.0, chrome::colour(sem.surfaces.frame_hover));
        }
        let warn_ink = chrome::colour(sem.marks.stale);
        let d = t.step_mark_diamond_reach;
        let c = rect.center();
        let points = vec![
            c - egui::vec2(0.0, d),
            c + egui::vec2(d, 0.0),
            c + egui::vec2(0.0, d),
            c - egui::vec2(d, 0.0),
        ];
        painter.add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(t.step_mark_stroke, warn_ink),
        ));
        painter.circle_filled(c, t.step_mark_dot_radius, warn_ink);
    }
    response
}

/// Paint the dashed pending draft mark cell in [`crate::spine::SpineWidth::Thin`].
fn draw_thin_pending_cell(
    ui: &mut egui::Ui,
    prev_rect: Option<egui::Rect>,
    focused: bool,
    clickable: bool,
    mode: Mode,
) -> egui::Response {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(spacing::SPACE_2);
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(t.step_mark_cell), sense);
        if ui.is_rect_visible(rect) {
            let sem = semantic(mode.is_dark());
            let painter = ui.painter();
            if focused {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.selected_background));
                painter.rect_filled(row_bar(rect), 0.0, chrome::colour(sem.rows.cursor_bar));
            } else if response.hovered() {
                // On the window's frame, as the mark beside it is.
                painter.rect_filled(rect, 0.0, chrome::colour(sem.surfaces.frame_hover));
            }
            let accent = chrome::colour(sem.borders.focus);
            let r = t.step_mark / 2.0;
            let centre = rect.center();
            let connector_top =
                prev_rect.map_or(rect.top(), |prev| prev.center().y + r + t.step_mark_stroke);
            let connector_bottom = centre.y - r - t.step_mark_stroke;
            paint_dashed_vertical(
                painter,
                centre.x,
                connector_top,
                connector_bottom,
                egui::Stroke::new(1.25, accent),
            );
            paint_dashed_circle(
                painter,
                centre,
                r,
                egui::Stroke::new(t.step_mark_stroke, accent),
            );
        }
        response
    })
    .inner
}

/// Paint the dashed pending draft mark in [`crate::spine::SpineWidth::Thin`].
fn draw_thin_pending_mark(
    ui: &mut egui::Ui,
    prev_rect: Option<egui::Rect>,
    pending: &crate::spine::PendingSpineStep,
    mode: Mode,
) -> ThinMarkDrawn {
    let tip = pending.tooltip();
    let resp = draw_thin_pending_cell(ui, prev_rect, false, false, mode).on_hover_text(tip.clone());
    let visible = ui.clip_rect().intersects(resp.rect);
    ThinMarkDrawn {
        step: "pending".to_string(),
        shown: pending.summary.clone(),
        mark: meridian_egui::StepMark::NotRun,
        kind: ThinMarkKind::Pending,
        tooltip: tip,
        focused: false,
        rect: resp.rect,
        visible,
        clickable: false,
    }
}

/// Paint a [`SpineRole::Pending`] draft row inside [`spine_list_ui`] (`SpineWidth::List`).
fn pending_spine_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    section_indent: f32,
    mode: Mode,
) -> SpineRowDrawn {
    use meridian_egui::MeridianUi;
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let t = ui.tokens();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );
    let tooltip = row.marks.join("\n");
    if !tooltip.is_empty() {
        response.clone().on_hover_text(tooltip);
    }
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
    }
    let accent = chrome::colour(sem.borders.focus);
    let through_stroke = egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle));
    let origin = rect.left() + section_indent;
    for &lane in &row.lanes.through {
        let x = gutter_lane_x(origin, lane, t);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            through_stroke,
        );
    }
    let mark_x = gutter_lane_x(origin, row.lanes.node.unwrap_or(0), t);
    let mark_y = rect.center().y;
    let r = t.step_mark / 2.0;
    let node_continues = row
        .lanes
        .node
        .is_some_and(|lane| row.lanes.through.contains(&lane));
    if !node_continues {
        paint_dashed_vertical(
            painter,
            mark_x,
            rect.top(),
            mark_y - r - t.step_mark_stroke,
            egui::Stroke::new(1.25, accent),
        );
    }
    // At rest the disc takes the tone of the sheet the row stands on, so it hides the lane
    // line behind it and the dashed ring reads as hollow.
    let circle_fill = if response.hovered() {
        sem.rows.hover_background
    } else {
        sem.surfaces.raised
    };
    painter.circle_filled(egui::pos2(mark_x, mark_y), r, chrome::colour(circle_fill));
    paint_dashed_circle(
        painter,
        egui::pos2(mark_x, mark_y),
        r,
        egui::Stroke::new(t.step_mark_stroke, accent),
    );
    let text_left = mark_x + r + spacing::SPACE_3;
    let content = egui::Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2(rect.right() - b.pad_x, rect.bottom()),
    );
    let trailing = row.output.as_deref().unwrap_or("unsaved");
    let ends = text_ink::row_ends(
        painter,
        content,
        &text_ink::TwoEndedRow {
            leading: row.shown(),
            trailing,
            font: ui_font(),
            gap: spacing::SPACE_3,
            leading_ink: chrome::colour(sem.text.secondary),
            trailing_ink: accent,
        },
    );
    SpineRowDrawn {
        label: row.label.clone(),
        kind: trailing.to_string(),
        depth: row.depth,
        marker: SpineMarker::Unrecorded,
        mark: Some(meridian_egui::StepMark::NotRun),
        duration: None,
        fold_rect: None,
        flag: None,
        role: SpineRole::Pending,
        rect,
        name_rect: ends.leading,
        kind_rect: Some(ends.trailing),
        on_canvas: None,
        washed: false,
        chip: None,
        control: false,
        struck: false,
        muted: false,
        step: None,
        step_rect: None,
        dimmed: false,
    }
}

/// Paint a compact pending draft strip beneath the rail DAG in [`crate::spine::SpineWidth::Graph`].
fn draw_graph_pending_strip(
    ui: &mut egui::Ui,
    pending: &crate::spine::PendingSpineStep,
    mode: Mode,
) -> (egui::Rect, String) {
    use meridian_egui::MeridianUi;
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let t = ui.tokens();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );
    let _ = response.on_hover_text(pending.tooltip());
    let painter = ui.painter();
    let accent = chrome::colour(sem.borders.focus);
    painter.line_segment(
        [rect.left_top(), rect.right_top()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.divider)),
    );
    let r = t.step_mark / 2.0;
    let mark_x = rect.left() + b.pad_x + r;
    let mark_y = rect.center().y;
    paint_dashed_circle(
        painter,
        egui::pos2(mark_x, mark_y),
        r,
        egui::Stroke::new(t.step_mark_stroke, accent),
    );
    let content = egui::Rect::from_min_max(
        egui::pos2(mark_x + r + spacing::SPACE_3, rect.top()),
        egui::pos2(rect.right() - b.pad_x, rect.bottom()),
    );
    let save_key = crate::inspector::command_key("save-protocol").unwrap_or_default();
    let _ = text_ink::row_ends(
        painter,
        content,
        &text_ink::TwoEndedRow {
            leading: &pending.summary,
            trailing: &save_key,
            font: ui_font(),
            gap: spacing::SPACE_2,
            leading_ink: chrome::colour(sem.text.secondary),
            trailing_ink: accent,
        },
    );
    (rect, pending.summary.clone())
}

/// The asset id a click on step row `step_idx` focuses: the row's own asset id
/// on a merged 1:1 row, else the first asset row listed under that step in
/// `spine`, or the first non-source node produced by the step in `graph`.
pub(super) fn step_target_asset(
    spine: &Spine,
    step_idx: usize,
    graph: &AssetGraph,
) -> Option<AssetId> {
    let step = spine.rows.get(step_idx)?;
    if step.role == SpineRole::Asset {
        return step.id.clone();
    }
    let made = |id: &AssetId| {
        graph.nodes.get(id).is_some_and(|n| {
            n.kind != AssetKind::Source && n.step.as_deref() == Some(step.label.as_str())
        })
    };
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(
            row.role,
            SpineRole::Step | SpineRole::Model | SpineRole::StageHeader | SpineRole::GroupHeader
        ) {
            break;
        }
        if row.role == SpineRole::Asset {
            if let Some(id) = row.id.as_ref().filter(|id| made(id)) {
                return Some(id.clone());
            }
        }
    }
    graph
        .nodes
        .iter()
        .find(|(id, _)| made(id))
        .map(|(id, _)| id.clone())
}

/// What a click on `row` of a model's spine asks for, `on_mark` when it landed
/// on the step mark leading a merged `(Step, Asset)` row: a step's own row or a
/// drawer's opens the step, a table's row opens its rows, and a derived
/// table's mark opens the step that makes it. The whole of a model table's row
/// opens its rows: the step that writes it has a row in the drawer beneath.
pub(crate) fn row_ask(tables: &SpineTables, row: &SpineRow, on_mark: bool) -> Option<SpineAsk> {
    if row.role == SpineRole::Model {
        return Some(SpineAsk::Model);
    }
    let table = tables.table(row).map(|t| SpineAsk::Table(t.to_string()));
    let step = row_step(row).map(|step| SpineAsk::Step(step.to_string()));
    if on_mark {
        step.or(table)
    } else {
        table.or(step)
    }
}

/// The step `row` stands for on a model's spine: none on the row of a table
/// the model writes, whose step stands in the drawer beneath it.
fn row_step(row: &SpineRow) -> Option<&str> {
    row.step_id()
        .filter(|step| row.role != SpineRole::Asset || !crate::own_files::is_model_step(step))
}

/// [`row_ask`] over what the canvas holds: `None` when a click would ask for
/// the table or step already there.
fn new_ask(o: &super::SpineOverride, row: &SpineRow, on_mark: bool) -> Option<SpineAsk> {
    row_ask(&o.tables, row, on_mark).filter(|ask| match ask {
        SpineAsk::Model => true,
        SpineAsk::Table(table) => o.selected_table.as_ref() != Some(table),
        SpineAsk::Step(step) => o.selected_step.as_ref() != Some(step),
    })
}

/// Whether `row` stands for what the canvas holds over the model: the table
/// whose rows are in the grid, or the step on the canvas.
fn on_canvas(o: &super::SpineOverride, row: &SpineRow) -> bool {
    match &o.selected_step {
        Some(step) => row_step(row) == Some(step.as_str()),
        None => o
            .tables
            .table(row)
            .is_some_and(|table| o.selected_table.as_deref() == Some(table)),
    }
}

/// The model table opened by clicking row `step_idx` in an overridden model
/// spine: resolves quarantine drawers to their quarantine table (or anchor
/// table), resolves asset rows directly, and scans forward from
/// [`SpineRole::Step`] rows to their own child assets
/// (`thin_spine_quarantine_diamond_opens_orders_never_sibling_customers`).
pub(crate) fn step_target_table(
    spine: &Spine,
    step_idx: usize,
    tables: &SpineTables,
) -> Option<String> {
    let row = spine.rows.get(step_idx)?;
    if row.role == SpineRole::PlumbingDrawer {
        let (_, _, q_table, ..) = row.quarantine_step.as_ref()?;
        return tables
            .find_table(q_table)
            .or_else(|| row.id.as_ref().and_then(|id| tables.table_for_id(id)))
            .map(str::to_string);
    }
    if row.role == SpineRole::DrawerStep {
        if let Some((_, _, q_table, ..)) = row.quarantine_step.as_ref() {
            if let Some(t) = tables.find_table(q_table) {
                return Some(t.to_string());
            }
        }
        // Walk backwards to the enclosing PlumbingDrawer row and resolve its
        // anchor table so clicking any step inside a table's drawer in Thin
        // width opens that anchor table rather than falling through.
        for prev in spine.rows[..step_idx].iter().rev() {
            match prev.role {
                SpineRole::DrawerStep => continue,
                SpineRole::PlumbingDrawer => {
                    return prev
                        .id
                        .as_ref()
                        .and_then(|id| tables.table_for_id(id))
                        .map(str::to_string);
                }
                _ => break,
            }
        }
        return None;
    }
    if let Some(table) = tables.table(row) {
        return Some(table.to_string());
    }
    if row.role != SpineRole::Step {
        return None;
    }
    for child in spine.rows.iter().skip(step_idx + 1) {
        if matches!(
            child.role,
            SpineRole::Step
                | SpineRole::Model
                | SpineRole::StageHeader
                | SpineRole::GroupHeader
                | SpineRole::PlumbingDrawer
                | SpineRole::DrawerStep
        ) {
            break;
        }
        if let Some(table) = tables.table(child) {
            return Some(table.to_string());
        }
    }
    None
}

/// The step row index corresponding to `selected_table`'s row in an overridden
/// model spine, including quarantine drawers holding `selected_table`.
pub(super) fn preceding_step_for_table(
    spine: &Spine,
    tables: &SpineTables,
    selected_table: &str,
) -> Option<usize> {
    let mut last_step: Option<usize> = None;
    for (idx, row) in spine.rows.iter().enumerate() {
        if row
            .quarantine_step
            .as_ref()
            .is_some_and(|(_, _, q_table, ..)| q_table.eq_ignore_ascii_case(selected_table))
        {
            return Some(idx);
        }
        if tables.table(row) == Some(selected_table) {
            if row.is_thin_step() {
                return Some(idx);
            }
            return last_step;
        }
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
            last_step = Some(idx);
        }
    }
    None
}

/// The step mark a row with no run state draws, from its existence marker.
fn marker_mark(marker: SpineMarker) -> meridian_egui::StepMark {
    match marker {
        SpineMarker::Filled => meridian_egui::StepMark::Ok,
        SpineMarker::Hollow | SpineMarker::Unrecorded | SpineMarker::None => {
            meridian_egui::StepMark::NotRun
        }
    }
}

/// Where the name's room ends in a step row drawn in `rect`.
fn name_room_right(
    ui: &egui::Ui,
    rect: egui::Rect,
    output: Option<&str>,
    timeline_kept: bool,
) -> f32 {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let gap = t.space[3];
    let duration_right = rect.right() - t.space[4];
    let mut right = if timeline_kept {
        duration_right - t.duration_width - gap - t.timeline_width - gap
    } else {
        duration_right
    };
    if let Some(output) = output {
        let width = ui
            .painter()
            .layout_no_wrap(
                output.to_owned(),
                egui::FontId::proportional(meridian_design::typography::UI_SIZE),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        right -= width + gap;
    }
    right
}

/// What a row of the spine is, as far as its paint goes.
#[derive(Clone, Copy)]
struct RowMarks {
    picked: bool,
    hovered: bool,
    on_canvas: bool,
}

/// The bar on the leading edge of a row: [`control::ROW_BAR_WIDTH`] wide and as
/// tall as the row.
fn row_bar(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2(rect.left() + control::ROW_BAR_WIDTH, rect.bottom()),
    )
}

/// Paint what a row says about itself under its content, and hand back the bar
/// if it drew one.
fn paint_row_marks(
    painter: &egui::Painter,
    rect: egui::Rect,
    marks: RowMarks,
    mode: Mode,
) -> Option<egui::Rect> {
    let sem = semantic(mode.is_dark());
    let bar = row_bar(rect);
    if marks.picked {
        painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.cursor_background));
        painter.rect_filled(bar, 0.0, chrome::colour(sem.rows.cursor_bar));
        return Some(bar);
    }
    if marks.hovered {
        painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
    }
    marks.on_canvas.then(|| {
        painter.rect_filled(bar, 0.0, chrome::colour(sem.text.secondary));
        bar
    })
}

/// The face a caption row is drawn in: the mono family at one step under the UI
/// size.
pub(crate) fn caption_font() -> egui::FontId {
    egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0)
}

/// Truncate `text` to fit within `max_width` pixels in `font`, appending an
/// ellipsis (`…`) when truncated and trimming trailing spaces or middle dots
/// before the ellipsis.
fn fit_text_with_ellipsis(
    painter: &egui::Painter,
    text: &str,
    font: &egui::FontId,
    max_width: f32,
) -> String {
    if max_width <= 0.0 || text.is_empty() {
        return String::new();
    }
    let measure = |s: &str| {
        painter
            .layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE)
            .size()
            .x
    };
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let ellipsis = "\u{2026}";
    if measure(ellipsis) > max_width {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let prefix: String = chars[..mid].iter().collect();
        let trimmed = prefix.trim_end_matches([' ', '\u{b7}']);
        let candidate = format!("{trimmed}{ellipsis}");
        if measure(&candidate) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let prefix: String = chars[..lo].iter().collect();
    let trimmed = prefix.trim_end_matches([' ', '\u{b7}']);
    format!("{trimmed}{ellipsis}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plumbing_drawer_label_truncates_with_ellipsis_inside_160pt_box() {
        let ctx = egui::Context::default();
        let label = "3 ingest steps \u{b7} CSV \u{b7} SQL";
        let font = caption_font();
        let mut narrow_fitted = String::new();
        let mut narrow_w = 0.0_f32;
        let mut wide_fitted = String::new();
        let max_narrow = 112.0_f32;
        let max_wide = 220.0_f32;

        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter();
            narrow_fitted = fit_text_with_ellipsis(painter, label, &font, max_narrow);
            narrow_w = painter
                .layout_no_wrap(narrow_fitted.clone(), font.clone(), egui::Color32::WHITE)
                .size()
                .x;
            wide_fitted = fit_text_with_ellipsis(painter, label, &font, max_wide);
        });

        assert!(
            narrow_fitted.ends_with('\u{2026}'),
            "narrow 160pt drawer label must end with ellipsis: {narrow_fitted:?}"
        );
        assert!(
            narrow_w <= max_narrow + 0.1,
            "truncated width {narrow_w} must stay within inner width {max_narrow}"
        );
        assert_eq!(
            wide_fitted, label,
            "248pt width keeps full drawer label untruncated"
        );
    }

    /// A header, a drawer and a drawer's step keep their warning at the rail's
    /// default and least widths: the count alone where the words do not fit,
    /// and before the rows a filter left out.
    #[test]
    fn a_warning_badge_gives_its_count_where_its_words_do_not_fit() {
        let painted = |role: SpineRole, width: f32| -> Vec<String> {
            let ctx = egui::Context::default();
            let (label, depth, lost) = match role {
                SpineRole::StageHeader => ("Acquire", 0, None),
                SpineRole::GroupHeader => ("sales", 1, None),
                SpineRole::PlumbingDrawer => ("2 ingest steps", 2, Some("105 rows left out")),
                _ => ("orders", 2, None),
            };
            let row = SpineRow {
                label: label.to_string(),
                kind: String::new(),
                depth,
                marker: SpineMarker::None,
                role,
                selected: false,
                id: None,
                step: None,
                stage: Some(brightfield_protocol::ResolvedStage::Acquire),
                badge_text: Some("12 values not converted".to_string()),
                kind_badge: None,
                hidden_matches: 0,
                dimmed: false,
                count_badge: (depth < 2).then_some(9),
                struck: false,
                state: Some(SpineState::Ok),
                output: None,
                row_count: None,
                quarantine_step: None,
                lost: lost.map(str::to_string),
                timing: None,
                fold: None,
                lanes: crate::spine::Lanes::default(),
                marks: Vec::new(),
                shown: None,
            };
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.allocate_ui(egui::vec2(width, 40.0), |ui| match role {
                    SpineRole::StageHeader => {
                        stage_header_row(ui, &row, true, false, Mode::Light);
                    }
                    SpineRole::GroupHeader => {
                        group_header_row(ui, &row, true, false, Mode::Light);
                    }
                    SpineRole::PlumbingDrawer => {
                        plumbing_drawer_row(ui, &row, true, false, 0.0, Mode::Light);
                    }
                    _ => {
                        let can = (false, true, false);
                        drawer_step_row(ui, &row, can, 0.0, None, Mode::Light);
                    }
                });
            });
            let mut words = Vec::new();
            for clipped in &out.shapes {
                if let egui::Shape::Text(text) = &clipped.shape {
                    words.push(text.galley.text().to_string());
                }
            }
            words
        };
        let full = "12 values not converted".to_string();
        for role in [
            SpineRole::StageHeader,
            SpineRole::GroupHeader,
            SpineRole::PlumbingDrawer,
            SpineRole::DrawerStep,
        ] {
            for width in [160.0, 248.0] {
                let words = painted(role, width);
                assert!(
                    words.contains(&full) || words.contains(&"12".to_string()),
                    "{role:?} at {width}: {words:?}"
                );
            }
            let words = painted(role, 480.0);
            assert!(words.contains(&full), "{role:?}: {words:?}");
        }
    }

    #[test]
    fn drawer_step_row_paints_strikethrough_rule_when_struck() {
        let render = |struck: bool| -> (SpineRowDrawn, Vec<egui::epaint::ClippedShape>) {
            let ctx = egui::Context::default();
            let row = SpineRow {
                label: "validate".to_string(),
                kind: "step".to_string(),
                depth: 2,
                marker: SpineMarker::None,
                role: SpineRole::DrawerStep,
                selected: false,
                id: None,
                step: Some("validate".to_string()),
                stage: Some(brightfield_protocol::ResolvedStage::Publish),
                badge_text: None,
                kind_badge: Some("FineType".to_string()),
                hidden_matches: 0,
                dimmed: false,
                count_badge: None,
                struck,
                state: Some(SpineState::Ok),
                output: None,
                row_count: None,
                quarantine_step: None,
                lost: None,
                timing: None,
                fold: None,
                lanes: crate::spine::Lanes::default(),
                marks: Vec::new(),
                shown: None,
            };
            let mut drawn = None;
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.allocate_ui(egui::vec2(248.0, 40.0), |ui| {
                    let (rec, _, _) =
                        drawer_step_row(ui, &row, (false, true, false), 0.0, None, Mode::Light);
                    drawn = Some(rec);
                });
            });
            (drawn.expect("drawer step row drawn"), out.shapes)
        };

        let has_rule_across = |rec: &SpineRowDrawn, shapes: &[egui::epaint::ClippedShape]| {
            let cy = rec.name_rect.center().y;
            shapes.iter().any(|cs| match &cs.shape {
                egui::Shape::LineSegment { points: [a, b], .. } => {
                    (a.y - cy).abs() < 1.0
                        && (b.y - cy).abs() < 1.0
                        && (a.x - rec.name_rect.left()).abs() < 1.0
                        && b.x > a.x + 4.0
                }
                _ => false,
            })
        };

        let (plain_rec, plain_shapes) = render(false);
        assert!(
            !has_rule_across(&plain_rec, &plain_shapes),
            "unstruck drawer step row must paint no strikethrough rule"
        );

        let (struck_rec, struck_shapes) = render(true);
        assert!(struck_rec.struck);
        assert!(
            has_rule_across(&struck_rec, &struck_shapes),
            "struck drawer step row must paint a horizontal strikethrough rule across its name"
        );
    }

    /// A two-step Protocol's list as it is drawn `scrolled` points down, with a
    /// filter standing as `filter` says.
    fn draw_short_list(filter: ListFilter, scrolled: f32) -> (SpineListDrawn, bool) {
        let inputs = crate::protocol::load_protocol_str(
            "name: short\nsteps:\n  - name: make_a\n    sql: models/a.sql\n  - name: make_b\n    sql: models/b.sql\n",
            &[
                ("models/a.sql", "CREATE TABLE a AS SELECT 1 AS n;"),
                ("models/b.sql", "CREATE TABLE b AS SELECT * FROM a;"),
            ],
        )
        .expect("parse the short Protocol");
        let model = crate::protocol::ProtocolModel::new(
            inputs,
            brightfield_protocol::layout::Flow::Vertical,
        );
        let spine = model.spine_with_joins();
        assert!(spine.plain);
        let caption = model.spine_caption();
        let style = SpineListStyle {
            caption: &caption,
            holds_graph: false,
            chip_live: true,
            new_chart: None,
            filter: Some(filter),
            shows: &|_| false,
            senses_click: &default_senses_click,
            muted: &|_| false,
            folds: true,
            step_menu: &|_| None,
        };
        let ctx = egui::Context::default();
        let mut out = None;
        let mut strip = false;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let view = egui::Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(248.0, 300.0));
            let list = view.translate(egui::vec2(0.0, -scrolled));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
            child.set_clip_rect(view);
            out = Some(spine_list_ui_with_filter(
                &mut child,
                &spine,
                &style,
                Mode::Light,
                |_| strip = true,
            ));
        });
        (out.expect("the list draws"), strip)
    }

    #[test]
    fn a_plain_lists_controls_are_recorded_only_while_their_row_is_in_view() {
        let shut = ListFilter {
            open: false,
            active: false,
        };
        let drawn = |scrolled| {
            let list = draw_short_list(shut, scrolled).0;
            (list.list_menu.is_some(), list.rows[0].chip.is_some())
        };
        assert_eq!(drawn(0.0), (true, true));
        assert_eq!(drawn(60.0), (false, false));
    }

    #[test]
    fn a_plain_list_keeps_a_shut_filter_in_view_while_it_holds_something() {
        let strip = |open, active| draw_short_list(ListFilter { open, active }, 0.0).1;
        assert!(!strip(false, false));
        assert!(strip(false, true));
        assert!(strip(true, false));
    }

    #[test]
    fn multi_output_children_align_gutter_with_parent_step_and_plumbing_drawer_paints_through_lane()
    {
        use brightfield_protocol::layout::Flow;

        use crate::protocol::{load_protocol_offline, ProtocolModel};

        let edgar_yaml = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/protocol/edgar_gleif/arcform.yaml"
        );
        let inputs = load_protocol_offline(edgar_yaml).expect("load edgar_gleif");
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let spine = model.spine_with_joins();
        let caption = model.spine_caption();
        let style = SpineListStyle {
            caption: &caption,
            holds_graph: true,
            chip_live: true,
            new_chart: None,
            filter: None,
            shows: &|_| false,
            senses_click: &default_senses_click,
            muted: &|_| false,
            folds: true,
            step_menu: &|_| None,
        };

        let ctx = egui::Context::default();
        let mut drawn_rows = Vec::new();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(248.0, 600.0), |ui| {
                drawn_rows = spine_list_ui(ui, &spine, &style, Mode::Light).rows;
            });
        });

        let row_rect = |label: &str| {
            drawn_rows
                .iter()
                .find(|r| r.label == label)
                .unwrap_or_else(|| panic!("expected drawn row {label:?}"))
                .rect
        };
        let tier = row_rect("tier");
        let auth = row_rect("authoritative");
        let auth_d = row_rect("authoritative_d");
        assert!(
            (tier.left() - auth.left()).abs() < 0.01 && (tier.left() - auth_d.left()).abs() < 0.01,
            "multi-output child rows must align gutter origin with parent step: tier={tier:?} auth={auth:?} auth_d={auth_d:?}"
        );

        // A PlumbingDrawer carrying an active `through` lane paints a vertical
        // segment across its full row height at the step-row gutter x-coordinate
        // to the left of its dashed drawer box.
        let mut drawer = SpineRow {
            label: "2 ingest steps".to_string(),
            kind: "drawer".to_string(),
            depth: 2,
            marker: SpineMarker::None,
            role: SpineRole::PlumbingDrawer,
            selected: false,
            id: Some("asset.demo.orders".to_string()),
            step: None,
            stage: Some(brightfield_protocol::ResolvedStage::Acquire),
            badge_text: None,
            kind_badge: Some("CSV".to_string()),
            hidden_matches: 0,
            dimmed: false,
            count_badge: None,
            struck: false,
            state: Some(SpineState::Ok),
            output: None,
            row_count: None,
            quarantine_step: None,
            lost: None,
            timing: None,
            fold: Some(SpineFold {
                family: "asset.demo.orders".to_string(),
                kind: SpineFoldKind::Drawer,
                folded: true,
                members: 2,
            }),
            lanes: crate::spine::Lanes {
                node: None,
                through: vec![0],
                from_above: Vec::new(),
                to_below: Vec::new(),
            },
            marks: Vec::new(),
            shown: None,
        };
        let mut drawer_rec = None;
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(248.0, 40.0), |ui| {
                let (rec, _) = plumbing_drawer_row(ui, &drawer, true, false, 0.0, Mode::Light);
                drawer_rec = Some(rec);
            });
        });
        let rec = drawer_rec.expect("plumbing drawer drawn");
        let lane_x = rec.rect.left() + control::GUTTER_PAD + control::GUTTER_LANE / 2.0;
        let has_vertical_lane = out.shapes.iter().any(|cs| match &cs.shape {
            egui::Shape::LineSegment { points: [a, b], .. } => {
                (a.x - lane_x).abs() < 0.5
                    && (b.x - lane_x).abs() < 0.5
                    && (a.y - rec.rect.top()).abs() < 0.5
                    && (b.y - rec.rect.bottom()).abs() < 0.5
            }
            _ => false,
        });
        assert!(
            has_vertical_lane,
            "plumbing drawer with through=[0] must paint a full-height vertical lane at x={lane_x}"
        );
        assert!(
            rec.name_rect.left() > lane_x + control::GUTTER_LANE / 2.0,
            "drawer label must sit cleanly right of painted through lane"
        );
        drawer.lanes.through.clear();
        let out_empty = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(248.0, 40.0), |ui| {
                let _ = plumbing_drawer_row(ui, &drawer, true, false, 0.0, Mode::Light);
            });
        });
        let has_lane_when_empty = out_empty.shapes.iter().any(|cs| match &cs.shape {
            egui::Shape::LineSegment { points: [a, b], .. } => {
                (a.x - lane_x).abs() < 0.5
                    && (b.x - lane_x).abs() < 0.5
                    && (a.y - rec.rect.top()).abs() < 0.5
                    && (b.y - rec.rect.bottom()).abs() < 0.5
            }
            _ => false,
        });
        assert!(
            !has_lane_when_empty,
            "plumbing drawer with empty through must paint no vertical lane"
        );

        // Pending row beneath a drawer aligns its lane x with the drawer's through lane.
        let mut pending_row =
            crate::protocol::spine::pending_step_row(&crate::spine::PendingSpineStep {
                kind: crate::spine::PendingStepKind::Filter,
                summary: "filter total > 0".to_string(),
                parent_table: "orders".to_string(),
            });
        pending_row.lanes.node = Some(0);
        pending_row.lanes.from_above = vec![0];
        pending_row.lanes.through = vec![0];
        let mut pending_rec = None;
        let pending_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(248.0, 40.0), |ui| {
                pending_rec = Some(pending_spine_row(ui, &pending_row, 0.0, Mode::Light));
            });
        });
        let p_rec = pending_rec.expect("pending row drawn");
        let pending_lane_x = p_rec.rect.left() + control::GUTTER_PAD + control::GUTTER_LANE / 2.0;
        let has_aligned_pending_lane = pending_out.shapes.iter().any(|cs| match &cs.shape {
            egui::Shape::LineSegment { points: [a, b], .. } => {
                (a.x - pending_lane_x).abs() < 0.5
                    && (b.x - pending_lane_x).abs() < 0.5
                    && (a.y - p_rec.rect.top()).abs() < 0.5
                    && (b.y - p_rec.rect.bottom()).abs() < 0.5
            }
            _ => false,
        });
        assert!(
            has_aligned_pending_lane,
            "pending row through-lane must align with drawer through-lane at x={pending_lane_x}"
        );

        // A table revealed inside an open plumbing drawer (e.g. during table pick)
        // stays nested to the right of its outcome row while any passing section
        // through-lane stays aligned at the section's gutter x-coordinate across
        // outcome -> drawer -> revealed table -> consumer.
        let mut outcome = SpineRow {
            label: "orders".to_string(),
            kind: "table".to_string(),
            depth: 1,
            marker: SpineMarker::Filled,
            role: SpineRole::Asset,
            selected: false,
            id: Some("asset.demo.orders".to_string()),
            step: Some("silver_orders".to_string()),
            stage: Some(brightfield_protocol::ResolvedStage::Acquire),
            badge_text: None,
            kind_badge: None,
            hidden_matches: 0,
            dimmed: false,
            count_badge: None,
            struck: false,
            state: Some(SpineState::Ok),
            output: None,
            row_count: None,
            quarantine_step: None,
            lost: None,
            timing: None,
            fold: None,
            lanes: crate::spine::Lanes {
                node: Some(0),
                to_below: vec![0],
                ..Default::default()
            },
            marks: Vec::new(),
            shown: None,
        };
        let mut open_drawer = drawer.clone();
        open_drawer.lanes.through = vec![0];
        open_drawer.fold = Some(SpineFold {
            family: "asset.demo.orders".to_string(),
            kind: SpineFoldKind::Drawer,
            folded: false,
            members: 2,
        });
        let mut revealed_table = outcome.clone();
        revealed_table.label = "raw_orders".to_string();
        revealed_table.depth = 3;
        revealed_table.id = Some("asset.demo.raw_orders".to_string());
        revealed_table.step = Some("raw_orders".to_string());
        revealed_table.lanes = crate::spine::Lanes {
            node: None,
            through: vec![0],
            from_above: Vec::new(),
            to_below: Vec::new(),
        };
        let mut consumer = outcome.clone();
        consumer.label = "orders_clean".to_string();
        consumer.id = Some("asset.demo.orders_clean".to_string());
        consumer.step = Some("clean_orders".to_string());
        consumer.lanes = crate::spine::Lanes {
            node: Some(0),
            from_above: vec![0],
            ..Default::default()
        };
        outcome.lanes.from_above.clear();
        let pick_spine = Spine {
            rows: vec![outcome, open_drawer, revealed_table, consumer],
            plain: false,
        };
        let mut pick_rows = Vec::new();
        let pick_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(248.0, 240.0), |ui| {
                pick_rows = spine_list_ui(ui, &pick_spine, &style, Mode::Light).rows;
            });
        });
        let pick_row = |label: &str| {
            pick_rows
                .iter()
                .find(|r| r.label == label)
                .unwrap_or_else(|| panic!("expected row {label:?}"))
        };
        let orders_row = pick_row("orders");
        let drawer_row = pick_row("2 ingest steps");
        let raw_row = pick_row("raw_orders");
        let consumer_row = pick_row("orders_clean");
        assert!(
            raw_row.name_rect.left() > orders_row.name_rect.left() + spacing::SPACE_3,
            "table revealed inside an open drawer must stay nested right of its outcome row: raw={} orders={}",
            raw_row.name_rect.left(),
            orders_row.name_rect.left()
        );
        let expected_lane_x =
            orders_row.rect.left() + control::GUTTER_PAD + control::GUTTER_LANE / 2.0;
        let has_vertical_segment_in = |rect: egui::Rect, x: f32| {
            pick_out.shapes.iter().any(|cs| match &cs.shape {
                egui::Shape::LineSegment { points: [a, b], .. } => {
                    (a.x - x).abs() < 0.5
                        && (b.x - x).abs() < 0.5
                        && (b.y - a.y).abs() > 4.0
                        && a.y >= rect.top() - 1.0
                        && b.y <= rect.bottom() + 1.0
                }
                _ => false,
            })
        };
        for (name, rect) in [
            ("orders", orders_row.rect),
            ("open_drawer", drawer_row.rect),
            ("raw_orders", raw_row.rect),
            ("orders_clean", consumer_row.rect),
        ] {
            assert!(
                has_vertical_segment_in(rect, expected_lane_x),
                "lane 0 vertical segment in {name} ({rect:?}) must align at x={expected_lane_x}"
            );
        }

        // Even when a spine has a 3-lane fork elsewhere and no lane passes the
        // revealed drawer table, the revealed table's name stays nested right
        // of its outcome row's name.
        let mut forked = pick_spine.rows[0].clone();
        forked.label = "forked_step".to_string();
        forked.lanes = crate::spine::Lanes {
            node: Some(0),
            to_below: vec![0, 1, 2],
            ..Default::default()
        };
        let mut wide_outcome = pick_spine.rows[0].clone();
        wide_outcome.lanes = crate::spine::Lanes {
            node: Some(0),
            ..Default::default()
        };
        let mut wide_drawer = pick_spine.rows[1].clone();
        wide_drawer.lanes.through.clear();
        let mut wide_revealed = pick_spine.rows[2].clone();
        wide_revealed.lanes.through.clear();
        let wide_spine = Spine {
            rows: vec![forked, wide_outcome, wide_drawer, wide_revealed],
            plain: false,
        };
        let mut wide_rows = Vec::new();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(egui::vec2(248.0, 240.0), |ui| {
                wide_rows = spine_list_ui(ui, &wide_spine, &style, Mode::Light).rows;
            });
        });
        let wide_orders_left = wide_rows
            .iter()
            .find(|r| r.label == "orders")
            .expect("wide orders row")
            .name_rect
            .left();
        let wide_raw_left = wide_rows
            .iter()
            .find(|r| r.label == "raw_orders")
            .expect("wide raw_orders row")
            .name_rect
            .left();
        assert!(
            wide_raw_left >= wide_orders_left + spacing::SPACE_3 - 0.5,
            "revealed drawer table must stay nested right of outcome on a 3-lane spine: raw={wide_raw_left} orders={wide_orders_left}"
        );
    }

    #[test]
    fn places_ui_records_inset_rows_and_settles_idle_repaints() {
        for reduced_motion in [false, true] {
            let ctx = egui::Context::default();
            crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
            meridian_egui::set_motion_settings(
                &ctx,
                meridian_egui::MotionSettings { reduced_motion },
            );

            let places_for = |current_idx: usize| -> Vec<PlaceTab> {
                vec![
                    PlaceTab {
                        node: "orders".to_string(),
                        activity: "Grid",
                        current: current_idx == 0,
                        dirty: false,
                    },
                    PlaceTab {
                        node: "revenue".to_string(),
                        activity: "Chart",
                        current: current_idx == 1,
                        dirty: true,
                    },
                    PlaceTab {
                        node: "summary".to_string(),
                        activity: "Report",
                        current: current_idx == 2,
                        dirty: false,
                    },
                ]
            };

            let step = |time: f64, current_idx: usize, event: Option<egui::Event>| {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(248.0, 320.0),
                    )),
                    ..Default::default()
                };
                input.time = Some(time);
                if let Some(ev) = event {
                    input.events.push(ev);
                }
                let places = places_for(current_idx);
                let mut drawn_this_frame = Vec::new();
                let out = ctx.run_ui(input, |ui| {
                    ui.allocate_ui(egui::vec2(248.0, 320.0), |ui| {
                        let (drawn, _) = places_ui(ui, &places);
                        drawn_this_frame = drawn;
                    });
                });
                (drawn_this_frame, out)
            };

            // Warm up layout and capture row rects inside the concentric inset frame.
            let _ = step(0.00, 0, None);
            let (last_drawn, _) = step(0.05, 0, None);
            assert_eq!(last_drawn.len(), 3);
            assert!(last_drawn[0].current);
            assert!(!last_drawn[1].current);
            assert!(
                last_drawn[0].rect.left() >= spacing::LIST_INSET - 0.5,
                "open-places row should sit inside the concentric inset margin, got {:?}",
                last_drawn[0].rect
            );

            // Hover row 0, glide to row 1 while switching active place, then leave.
            let row0_center = last_drawn[0].rect.center();
            let row1_center = last_drawn[1].rect.center();
            let _ = step(0.10, 0, Some(egui::Event::PointerMoved(row0_center)));
            let (switched, _) = step(0.16, 1, Some(egui::Event::PointerMoved(row1_center)));
            assert!(switched[1].current);
            let _ = step(0.24, 1, Some(egui::Event::PointerGone));
            // Step past both highlight fade (120 ms) and spatial glide (180 ms) with no input.
            let _ = step(0.60, 1, None);
            let (_, settled) = step(0.80, 1, None);
            assert!(
                settled
                    .viewport_output
                    .values()
                    .all(|v| !v.repaint_delay.is_zero()),
                "reduced_motion={reduced_motion}: settled places_ui must stop requesting immediate repaints"
            );
            let (_, idle) = step(5.80, 1, None);
            assert!(
                idle.viewport_output
                    .values()
                    .all(|v| v.repaint_delay == std::time::Duration::MAX),
                "reduced_motion={reduced_motion}: idle places_ui must hold repaint_delay == Duration::MAX"
            );
        }
    }
}

//! The navigator rail's Protocol spine, outline, places strip, thin spine,
//! the shelf's column picker under the spine, and join curves.

use brightfield_keys::BindingContext;
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind};
use brightfield_workbench::{chrome, EmptyState, Item, ItemCtx, ItemId, Subject};
use meridian_design::{control, semantic, spacing};

use crate::design::Mode;
use crate::shelf::ListReport;
use crate::spine::SpineState;
use crate::text_ink;

use super::spine::{Spine, SpineMarker, SpineRole, SpineRow};
use super::{
    hash_graph, ui_font, with_pending_steps, GraphChipDrawn, ProtocolDoc, RailGraphInput, SpineAsk,
    SpineRowDrawn, SpineTables, ThinMarkDrawn, ThinMarkKind, ICON_OUTLINE, OUTLINE,
};

// ---------------------------------------------------------------------------
// The panes.
// ---------------------------------------------------------------------------

/// The topological outline rail: one row per asset, in run order.
///
/// A unit struct because it has no view-local state at all — its scroll
/// position is egui's, and everything it draws is a pure function of the
/// document.
pub(super) struct OutlinePane;

impl Item<ProtocolDoc> for OutlinePane {
    fn item_id(&self) -> ItemId {
        OUTLINE
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (!doc.model.has_assets()).then(|| {
            EmptyState::new(
                ICON_OUTLINE,
                "No assets yet",
                "This protocol declares no assets, so there is nothing to list. \
                 Open a manifest whose steps build at least one table or file.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Protocol", ICON_OUTLINE, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        if doc.spine_width == crate::spine::SpineWidth::Graph {
            if doc.places.is_empty() {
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
            doc.spine_curves.clear();
            doc.new_chart_chip = None;
            doc.thin_marks.clear();
            doc.shelf_list_viewport = None;
            doc.shelf_list_needs_card = false;
            let overridden = doc.spine_override.clone();
            if let Some(o) = overridden {
                let override_hash = hash_graph(&o.graph);
                let focused = o
                    .graph
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label == o.selected_table)
                    .map(|(id, _)| id.clone());
                let input = RailGraphInput {
                    graph: &o.graph,
                    statuses: &o.statuses,
                    marks: &o.marks,
                    picked_step: None,
                    override_hash,
                };
                let clicked = doc.draw_rail_graph_over(ui, &input, focused.as_ref(), cx.mode);
                if let Some(id) = clicked {
                    if let Some(table) = o.tables.0.get(&id) {
                        if table != &o.selected_table {
                            doc.spine_ask = Some(SpineAsk::Table(table.clone()));
                            cx.request_repaint();
                        }
                    }
                }
            } else {
                let graph = doc.model.displayed_graph().clone();
                let statuses = doc.model.statuses.clone();
                let marks = doc.model.step_marks();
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
                if let Some(id) = clicked {
                    let page = doc.model.row_pages().into_iter().find(|(d, _)| d == &id);
                    if let Some((node, table)) = page {
                        doc.canvas_pick =
                            Some(crate::window::CanvasHolds::Dashboard { node, table });
                    } else if doc.model.is_report_node(&id) {
                        doc.canvas_pick =
                            Some(crate::window::CanvasHolds::Report { node: id.clone() });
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
            return;
        }
        let overridden = doc.spine_override.clone();
        let picking = doc.spine_pick.clone();
        let spine = match &overridden {
            // The selected table's row is the one marked, and the model's step is a row to go
            // back by, so it is never the selected one here.
            Some(o) => {
                let mut spine = o.spine.clone();
                for row in &mut spine.rows {
                    row.selected = o.tables.table(row) == Some(o.selected_table.as_str());
                }
                spine
            }
            None => {
                let spine = doc.model.spine_with_joins();
                let spine = if picking.is_none() && !doc.pending_steps.is_empty() {
                    with_pending_steps(spine, &doc.pending_steps)
                } else {
                    spine
                };
                super::with_dirty_steps(spine, &doc.dirty_steps)
            }
        };
        // While the spine picks a table for an operation, a row stands for a
        // table when it is the table's own asset row: under an override, the
        // row the model's table opens from.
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
                if let Some(table) = pick_table(row) {
                    pick.dress(row, &table);
                } else {
                    row.selected = false;
                }
            }
        }
        let spine = spine;
        let mut pick_clicked: Option<String> = None;
        let mut row_clicked = false;
        // The second press of the double click whose first took a table for the pick: the pick
        // has closed, and the press is not a click on the row under it.
        // The mark is kept until the spine's next click, which comes frames after the first.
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
        let mut drawn: Vec<SpineRowDrawn> = Vec::new();
        let mut curves: Vec<SpineCurveDrawn> = Vec::new();
        let mut clicked: Option<AssetId> = None;
        let mut step_picked: Option<brightfield_protocol::graph::StepId> = None;
        let mut pick: Option<crate::window::CanvasHolds> = None;
        // The pages a click on a chart or dashboard's own row puts on the
        // canvas, each with the table it reads: the chart the document holds,
        // and every other chart or dashboard node of the graph that reads a
        // table or view.
        let pages = doc.model.row_pages();
        // Model-override step rows whose target table differs from the table
        // currently held in the grid.
        let override_steps: std::collections::BTreeSet<String> = overridden
            .as_ref()
            .map(|o| {
                spine
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| {
                        r.role == SpineRole::Step
                            && step_target_table(&spine, *i, &o.tables)
                                .is_some_and(|t| t != o.selected_table)
                    })
                    .map(|(_, r)| r.label.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut graph_picked = false;
        let mut new_chart_picked = false;
        let mut new_chart_chip = None;
        let mut fold_family: Option<AssetId> = None;
        // The list a shelf cell opens takes the columns' place while it is open.
        // It is taken out of the model for the frame, because drawing it moves
        // its cursor under a pointer moving over a row and on a click.
        let mut list = doc.model.column_list.take();
        let mut list_reports: Vec<ListReport> = Vec::new();
        // Whether the chip is a control here. A Protocol with no node that has
        // views — every Protocol read from a manifest — has nothing for the
        // canvas to hold but the graph, so the chip there is a readout of that
        // and not a way anywhere. See `spine_head_row`.
        // An overridden spine is the Protocol's, whose graph the canvas is not holding, so the
        // chip there is a readout.
        let holds_graph =
            overridden.is_none() && matches!(holds, crate::window::CanvasHolds::Graph);
        let chip_live = overridden.is_none()
            && (doc.model.has_views() || !holds_graph || doc.returns_to.is_some());
        let mut ask: Option<SpineAsk> = None;
        // The saved operator steps whose rows carry **Edit step**, read before
        // the list borrows the document.
        let edit_refusal = doc.edit_step_refusal.clone();
        let saved_ops: std::collections::BTreeSet<String> = spine
            .rows
            .iter()
            .filter(|row| {
                row.role == SpineRole::Step && doc.model.is_saved_operator_step(&row.label)
            })
            .map(|row| row.label.clone())
            .collect();
        let mut edit_asked: Option<String> = None;
        // The open places stand above the spine and do not scroll with it
        // (`places_ui`). The model's, while its spine stands in for this
        // document's, are drawn here too.
        if doc.places.is_empty() {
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
        let mut draw_spine = |ui: &mut egui::Ui, drawn: &mut Vec<SpineRowDrawn>| {
            ui.add_space(spacing::SPACE_1);
            // The spine's caption shares its row with the graph chip at the
            // trailing end; the outline's caption below has the row to
            // itself.
            // New chart's chip stands on the document's own spine while it
            // can act, and not while the spine picks a table for an operation.
            let new_chart = doc
                .new_chart_offer
                .as_deref()
                .filter(|_| overridden.is_none() && picking.is_none());
            let style = SpineListStyle {
                caption: &spine_caption,
                holds_graph,
                chip_live,
                new_chart,
                shows: &|row| match &overridden {
                    Some(o) => o.tables.table(row) == Some(o.selected_table.as_str()),
                    None => holds.shows(row),
                },
                senses_click: &|row| match &overridden {
                    // While the spine picks, a table the operation can read is the
                    // one kind of row that answers a click.
                    _ if picking.is_some() => pick_table(row).is_some_and(|table| {
                        picking
                            .as_ref()
                            .is_some_and(|pick| pick.candidate(&table).is_some())
                    }),
                    // The table already in the grid is not a control: a click on it would
                    // reopen the rows it is showing.
                    Some(o) => {
                        row.role == SpineRole::Model
                            || (row.role == SpineRole::Step && override_steps.contains(&row.label))
                            || o.tables
                                .table(row)
                                .is_some_and(|table| table != o.selected_table)
                    }
                    None => default_senses_click(row),
                },
                muted: &|row| {
                    picking.as_ref().is_some_and(|pick| {
                        pick_table(row).is_none_or(|table| {
                            pick.dimmed.iter().any(|d| d.eq_ignore_ascii_case(&table))
                        })
                    })
                },
                folds: overridden.is_none(),
                edits_step: &|row| {
                    overridden.is_none()
                        && picking.is_none()
                        && row.role == SpineRole::Step
                        && saved_ops.contains(&row.label)
                },
                edit_refusal: edit_refusal.as_deref(),
            };
            let listed = spine_list_ui(ui, &spine, &style, cx.mode);
            graph_picked = listed.graph_picked;
            edit_asked = listed
                .edit_asked
                .and_then(|i| spine.rows.get(i))
                .map(|row| row.label.clone());
            new_chart_picked = listed.new_chart_picked;
            new_chart_chip = listed.new_chart_chip;
            // A fold control folds the spine's own list, the one list that
            // draws it. While the spine picks, a family's row is not a
            // table, so it is drawn disabled and its control with it.
            if style.folds {
                fold_family = listed
                    .fold_clicked
                    .and_then(|i| spine.rows.get(i))
                    .and_then(|row| row.fold.as_ref())
                    .map(|fold| fold.family.clone());
            }
            *drawn = listed.rows;
            curves = listed.curves;
            row_clicked = listed.clicked.is_some();
            if second_press {
                // Answered by the first press.
            } else if let Some(pick) = &picking {
                // A click puts the cursor on the table, and a click on the table under the
                // cursor takes it, as Enter does.
                pick_clicked = listed
                    .clicked
                    .and_then(|i| spine.rows.get(i))
                    .and_then(&pick_table)
                    .and_then(|table| pick.candidate(&table).map(|(name, _)| name.clone()));
            } else if overridden.is_some() {
                if let (Some(row), Some(o)) =
                    (listed.clicked.and_then(|i| spine.rows.get(i)), &overridden)
                {
                    ask = match row.role {
                        SpineRole::Model => Some(SpineAsk::Model),
                        SpineRole::Step => listed
                            .clicked
                            .and_then(|i| step_target_table(&spine, i, &o.tables))
                            .filter(|t| t != &o.selected_table)
                            .map(SpineAsk::Table),
                        _ => o.tables.table(row).map(|t| SpineAsk::Table(t.to_string())),
                    };
                }
            } else if let Some(row) = listed.clicked.and_then(|i| spine.rows.get(i)) {
                match (row.role, row.id.as_ref(), row.view) {
                    // A view row addresses no node the nav can focus — it
                    // names one way of looking at the node above it, and
                    // what it moves is the canvas.
                    (SpineRole::View, Some(id), Some(v)) => {
                        pick = Some(crate::window::CanvasHolds::View {
                            node: id.clone(),
                            view: v,
                        });
                    }
                    // A chart or dashboard's row is an asset row, and what
                    // it moves is the canvas, as the view row it replaced
                    // did: the page is what a reader clicks it to see.
                    (SpineRole::Asset, Some(id), _) if pages.iter().any(|(d, _)| d == id) => {
                        if let Some((node, table)) = pages.iter().find(|(d, _)| d == id) {
                            clicked = Some(node.clone());
                            pick = Some(crate::window::CanvasHolds::Dashboard {
                                node: node.clone(),
                                table: table.clone(),
                            });
                        }
                    }
                    (SpineRole::Asset, Some(id), _) if doc.model.is_report_node(id) => {
                        clicked = Some(id.clone());
                        pick = Some(crate::window::CanvasHolds::Report { node: id.clone() });
                    }
                    (SpineRole::Asset, Some(id), _) => {
                        clicked = Some(id.clone());
                        if doc.model.has_views() && doc.model.is_tabular_node(id) {
                            pick = Some(crate::window::CanvasHolds::View {
                                node: id.clone(),
                                view: super::NodeView::Grid,
                            });
                        }
                    }
                    // A step row selects the step exclusively (`Pick::Step`).
                    (SpineRole::Step, _, _) => {
                        step_picked = Some(row.label.clone());
                    }
                    _ => {}
                }
            }
        };
        let avail = ui.available_height();
        let picker_gap = spacing::SPACE_4;
        let picker_fits_in_rail =
            avail >= SHELF_LIST_FALLBACK_FLOOR + picker_gap + SPINE_MIN_HEIGHT_WITH_PICKER;
        if let Some(active_list) = list.as_mut().filter(|_| picker_fits_in_rail) {
            // Give the open shelf picker its own bounded scroll budget beneath a
            // capped spine scroll area so a multi-step spine never pushes the
            // picker off screen, while a short one-step spine shrinks to its own
            // natural height and keeps the same layout.
            let list_budget = (avail * 0.62)
                .max(SHELF_LIST_MIN_HEIGHT)
                .min(avail - picker_gap - SPINE_MIN_HEIGHT_WITH_PICKER);
            let spine_cap = (avail - picker_gap - list_budget).max(SPINE_MIN_HEIGHT_WITH_PICKER);
            egui::ScrollArea::vertical()
                .id_salt("outline-spine-with-picker")
                .max_height(spine_cap)
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    draw_spine(ui, &mut drawn);
                });
            ui.add_space(picker_gap);
            let picker_viewport = ui.available_rect_before_wrap().intersect(ui.clip_rect());
            doc.shelf_list_viewport = Some(picker_viewport);
            doc.shelf_list_needs_card = false;
            let shown = egui::ScrollArea::vertical()
                .id_salt("outline-shelf-list")
                .auto_shrink([false, false])
                .show(ui, |ui| active_list.show(ui, cx.mode))
                .inner;
            drawn.extend(list_records(&shown));
            list_reports = shown.reports;
        } else {
            doc.shelf_list_viewport = None;
            doc.shelf_list_needs_card = list.is_some();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    draw_spine(ui, &mut drawn);
                });
        }
        doc.model.column_list = list;
        if !list_reports.is_empty() {
            doc.model.list_reports.extend(list_reports);
            cx.request_repaint();
        }
        doc.spine_drawn = drawn;
        doc.spine_curves = curves;
        if row_clicked {
            doc.spine_pick_took_on_click = false;
        }
        if ask.is_some() {
            doc.spine_ask = ask;
            cx.request_repaint();
        }
        if let Some(step) = edit_asked {
            doc.ask_edit_step(&step);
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
        if let Some(family) = fold_family {
            doc.model.toggle_spine_fold(&family);
            cx.request_repaint();
        }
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
///
/// They take at most [`PLACES_MAX_SHARE`] of the pane and scroll in their own
/// area past that, so the spine keeps the rest of the pane however long the
/// list. The current place is scrolled into view when it changes, and not on
/// every frame, which would undo the reader's own scroll. Shared by the Protocol's spine and the
/// model's, which the window draws beside the model pane.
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
            ui.spacing_mut().item_spacing.y = 0.0;
            // The last place is never closed, so a lone place has no close
            // control to offer.
            let closable = places.len() > 1;
            for (index, place) in places.iter().enumerate() {
                let tab = meridian_egui::VerticalTab::new(&place.node, place.activity)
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
                });
                if drawn.close_clicked {
                    place_ask = Some(PlaceAsk::Close(index));
                } else if drawn.clicked {
                    place_ask = Some(PlaceAsk::Go(index));
                }
            }
        });
    ui.add_space(spacing::SPACE_2);
    (places_drawn, place_ask)
}

/// The most of the spine pane's height the open places take before they
/// scroll in their own area: a third, so the spine keeps the rest.
pub const PLACES_MAX_SHARE: f32 = 1.0 / 3.0;

/// Target minimum visible height reserved for the active shelf picker in the
/// left rail so its heading, tab strip, query line, clickable rows, and key
/// hints stay visible beneath a multi-step spine without scrolling.
pub const SHELF_LIST_MIN_HEIGHT: f32 = 240.0;

/// Hard visibility floor below which the left rail cannot host the active
/// shelf picker alongside the spine, falling back to the floating shelf card.
pub const SHELF_LIST_FALLBACK_FLOOR: f32 = 160.0;

/// Minimum vertical height kept for the spine above an open shelf picker so
/// the top rows stay visible and scrollable.
const SPINE_MIN_HEIGHT_WITH_PICKER: f32 = 72.0;

/// Where an open place was drawn, as a test reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceDrawn {
    /// The row.
    pub rect: egui::Rect,
    /// The tab's accessible name: the node, then its activity.
    pub label: String,
    /// Whether it was drawn as the current place.
    pub current: bool,
}

/// What a reader asked of an open place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAsk {
    /// Bring the place at this index back.
    Go(usize),
    /// Close the place at this index.
    Close(usize),
}

/// What `spine_list_ui` drew: the rows and curves as a test or a later pass
/// reads them, and what the pointer did.
pub struct SpineListDrawn {
    /// The head row first, then each spine row, as the pane records them.
    pub rows: Vec<SpineRowDrawn>,
    pub curves: Vec<SpineCurveDrawn>,
    /// The index, into the `Spine::rows` passed in, of the row clicked.
    pub clicked: Option<usize>,
    /// The index, into the `Spine::rows` passed in, of the row whose fold
    /// control was clicked.
    pub fold_clicked: Option<usize>,
    /// The head row's chip was clicked.
    pub graph_picked: bool,
    /// The index, into the `Spine::rows` passed in, of the step row whose
    /// menu's **Edit step** was chosen.
    pub edit_asked: Option<usize>,
    /// Where the head row's New chart chip was drawn, when it was.
    pub new_chart_chip: Option<egui::Rect>,
    /// The head row's New chart chip was clicked.
    pub new_chart_picked: bool,
}

/// How one spine list is dressed: its caption and chip, and which rows carry
/// the on-canvas bar and which are controls. The list is drawn from two places
/// that differ in exactly these.
pub struct SpineListStyle<'a> {
    pub caption: &'a str,
    /// The head row's on-canvas bar.
    pub holds_graph: bool,
    pub chip_live: bool,
    /// What hovering the head row's New chart chip says, when the chip is
    /// drawn: only where `new-chart` can act.
    pub new_chart: Option<&'a str>,
    /// The on-canvas bar, per row.
    pub shows: &'a dyn Fn(&SpineRow) -> bool,
    /// Which rows are controls: a click on one is answered, and a click on
    /// any other row is ignored.
    pub senses_click: &'a dyn Fn(&SpineRow) -> bool,
    /// Which rows are drawn faded: none, but while the spine picks a table for
    /// an operation, each row that is not a table and each table the pick
    /// dims. A faded row that is not a control is drawn disabled.
    pub muted: &'a dyn Fn(&SpineRow) -> bool,
    /// Whether a family's row draws its fold control: only where a click on
    /// it is answered, on the document's own spine, where a muted row draws it
    /// disabled. Elsewhere a folded family's row draws its member count alone,
    /// with no control, and an unfolded family's first member draws neither.
    pub folds: bool,
    /// Which step rows carry a menu with **Edit step**: a saved operator step's
    /// row on the document's own spine. None elsewhere.
    pub edits_step: &'a dyn Fn(&SpineRow) -> bool,
    /// Why **Edit step** is unavailable, which the menu draws it disabled
    /// with, or `None` where it is available.
    pub edit_refusal: Option<&'a str>,
}

/// The rule the outline pane uses for which spine rows are controls: every
/// asset row and every step row answers a click, while captions and pending
/// rows are readouts.
pub(crate) fn default_senses_click(row: &SpineRow) -> bool {
    matches!(row.role, SpineRole::Asset | SpineRole::Step)
}

/// Draws the spine as a list: the head row, each spine row (an `Unjoined` one as
/// a caption), and the join curves in the gutter left of the rows.
///
/// The gutter is the width the join curves are drawn in, left of every spine
/// row's marker, so the rows hang off one ladder whether or not a curve reaches
/// them. It has no width when there is no join, and is at most
/// `SPINE_GUTTER_MAX` wide, as `a_table_joined_to_many_keeps_the_gutter_narrow`
/// pins: past that the lanes narrow, so a table joined to many leaves the rows
/// their room for names.
pub(crate) fn spine_list_ui(
    ui: &mut egui::Ui,
    spine: &Spine,
    style: &SpineListStyle<'_>,
    mode: Mode,
) -> SpineListDrawn {
    let routes = curve_lanes(&spine.join_curves);
    let lanes = routes
        .iter()
        .map(|&(_, _, lane)| lane + 1)
        .max()
        .unwrap_or(0);
    #[allow(clippy::cast_precision_loss)] // a handful of lanes
    let lane_width = if lanes == 0 {
        0.0
    } else {
        (SPINE_GUTTER_MAX / lanes as f32).min(SPINE_LANE)
    };
    #[allow(clippy::cast_precision_loss)] // a handful of lanes
    let gutter = lane_width * lanes as f32;
    let mut curves: Vec<SpineCurveDrawn> = Vec::with_capacity(routes.len());
    let mut rows: Vec<SpineRowDrawn> = Vec::with_capacity(spine.rows.len() + 1);
    let mut clicked = None;
    let mut fold_clicked = None;
    let mut edit_asked = None;
    // Every row's gutter is one width: as many lanes as the widest row uses.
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
    // The timeline column is the list's, drawn only once a step has a timing
    // to put in it. Before a run it would mark out a run that has not
    // happened and take half the rail's row from the names.
    let timed = spine
        .rows
        .iter()
        .any(|row| matches!(row.role, SpineRole::Step | SpineRole::Model) && row.timing.is_some());
    let (record, graph_picked) =
        spine_head_row(ui, style.caption, style.holds_graph, style.chip_live, mode);
    rows.push(record);
    let (new_chart_chip, new_chart_picked) = style
        .new_chart
        .map_or((None, false), |hint| new_chart_row(ui, hint, mode));
    let first = rows.len();
    for (i, row) in spine.rows.iter().enumerate() {
        if row.role == SpineRole::Unjoined {
            let mut record = caption_row(ui, &row.label, mode);
            record.role = SpineRole::Unjoined;
            rows.push(record);
            continue;
        }
        if row.role == SpineRole::Pending {
            rows.push(pending_spine_row(ui, row, gutter, mode));
            continue;
        }
        let (record, clicks) = spine_row(
            ui,
            row,
            (style.shows)(row),
            ((style.senses_click)(row), (style.muted)(row), style.folds),
            (gutter, step_lanes, timed),
            ((style.edits_step)(row)).then_some(style.edit_refusal),
            mode,
        );
        rows.push(record);
        if clicks.row {
            clicked = Some(i);
        }
        if clicks.edit {
            edit_asked = Some(i);
        }
        if clicks.fold {
            fold_clicked = Some(i);
        }
    }
    for &(from, to, lane) in &routes {
        curves.push(paint_join_curve(
            ui.painter(),
            (&rows[first + from], &rows[first + to]),
            (lane, lane_width),
            mode,
        ));
    }
    SpineListDrawn {
        rows,
        curves,
        clicked,
        fold_clicked,
        graph_picked,
        edit_asked,
        new_chart_chip,
        new_chart_picked,
    }
}

/// The rows of a drawn column list as the pane records them: the heading as a
/// caption and each column as a column row, the one under the cursor washed.
fn list_records(shown: &crate::shelf::ListDrawn) -> Vec<SpineRowDrawn> {
    let heading = SpineRowDrawn {
        label: shown.heading_text.clone(),
        kind: String::new(),
        depth: 0,
        marker: SpineMarker::None,
        mark: None,
        duration: None,
        fold_rect: None,
        flag: None,
        role: SpineRole::Caption,
        rect: shown.heading,
        name_rect: shown.heading_name,
        kind_rect: None,
        rug: None,
        on_canvas: None,
        washed: false,
        chip: None,
        control: false,
        struck: false,
        muted: false,
    };
    std::iter::once(heading)
        .chain(shown.rows.iter().map(|row| SpineRowDrawn {
            label: row.column.clone(),
            kind: row.kind.clone().unwrap_or_default(),
            depth: 1,
            marker: SpineMarker::None,
            mark: None,
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::Column,
            rect: row.rect,
            name_rect: row.name_rect,
            kind_rect: row.kind_rect,
            rug: row.rug.clone(),
            on_canvas: None,
            washed: row.bar.is_some(),
            chip: None,
            control: true,
            struck: false,
            muted: false,
        }))
        .collect()
}

/// A **caption row**: one dense row naming the band under it, in the mono face
/// at the reduced size the chrome uses for a readout rather than a label.
///
/// Mono because a caption is read as fields — a word, a name, a count — and the
/// mono face is what keeps the separators lining up between the two captions
/// this pane draws. The size is one step under the UI size, [`caption_font`].
///
/// It allocates a row and senses nothing: a caption is not a control, and a
/// caption that swallowed a click would be a dead zone between two lists that
/// both respond to one.
fn caption_row(ui: &mut egui::Ui, text: &str, mode: Mode) -> SpineRowDrawn {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );
    let ink = chrome::colour(sem.text.muted);
    let painter = ui.painter();
    let left = rect.left() + spacing::SPACE_4;
    let galley = painter.layout_no_wrap(text.to_owned(), caption_font(), ink);
    let name_rect = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley.size(),
    );
    // Clipped to its own row, so a caption too long for a rail dragged narrow
    // is cut at the pane rather than painted across the canvas beside it. The
    // rect handed back is the galley's own, clip or no clip, which is what lets
    // a test ask whether the caption fitted.
    painter
        .with_clip_rect(rect)
        .galley(name_rect.min, galley, ink);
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
        rug: None,
        on_canvas: None,
        washed: false,
        chip: None,
        control: false,
        struck: false,
        muted: false,
    }
}

/// The spine's **head row**: the caption, and the graph chip at its trailing
/// end.
///
/// # Why the chip lives on the caption's row
///
/// It is the one row of the pane that names the whole list rather than a member
/// of it, and the graph is the whole Protocol rather than one of its assets —
/// so the chip that puts the graph on the canvas belongs beside the word
/// `SPINE` and not among the rows. Every other row of the spine addresses one
/// node, and a chip in one of those would be read as addressing that node.
///
/// # The bar as well as the chip
///
/// The graph is not a row of the spine, so until the chip existed no row was
/// marked while the canvas held it — and a spine with no bar anywhere is a
/// spine that has stopped answering *what am I looking at*. It is this row's
/// bar now: the head names the whole Protocol, and the graph is the whole
/// Protocol. Drawn by the same bar in the secondary ink at the leading edge that
/// [`spine_row`] draws, so the mark means one thing wherever it appears.
///
/// # The two states, and the third thing that is not a state
///
/// Filled while the canvas holds the graph, hairline while it holds a view —
/// [`chrome::chip`] draws both and this decides which. `live` is separate and
/// is not a state of the chip: it is whether a click on it can move the canvas
/// at all. On a manifest Protocol — where `graph_takes_the_canvas` is true over
/// the documents and the window's reconciliation pins the latch to `Graph` each
/// frame, so the canvas has the graph and no second thing to give it to — a click
/// would be undone before the next frame drew. So the chip senses hover there
/// rather than pretending, which is the rule `spine_row` follows for a step
/// row.
///
/// Returns the row as it was drawn and whether the chip was clicked.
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

    // The chip first, because the caption's room is what the chip leaves.
    let font = caption_font();
    let width = chrome::chip_width(ui, GRAPH_CHIP, font.clone());
    let box_ = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - spacing::SPACE_4 - width,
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
    // Clipped to the room the chip leaves, less one more `SPACE_4` — so a
    // caption too long for a narrow rail is cut before it touches the chip
    // rather than painted under it. The rect handed back is the galley's own,
    // clip or no clip, which is what lets a test ask whether the caption fitted.
    let room = egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2(box_.left() - spacing::SPACE_4, rect.bottom()),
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
            rug: None,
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
        },
        response.clicked(),
    )
}

/// The **New chart row** under the spine's head: one `+ new chart` chip at
/// the leading edge, drawn while `new-chart` can act on the table or view in
/// focus, taking the verb ⌥⌘N takes. `hint` is what hovering it says.
///
/// # Why a row of its own
///
/// The chip acts on the focus, which the spine's bar marks, and not on any
/// one row, so it sits with the head, the one row that addresses no single
/// member. It is not on the head row itself because the head's caption and
/// graph chip fill it at the rail's default width, and the caption's step
/// count would be cut to make room.
///
/// Returns where the chip was drawn and whether it was clicked.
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

/// The word on the chip in the spine's head.
const GRAPH_CHIP: &str = "graph";

/// The words on the spine head's New chart chip.
pub const NEW_CHART_CHIP: &str = "+ new chart";

/// What hovering the graph chip says. One sentence for both of the chip's
/// states, because the same box puts the graph on the canvas and puts back
/// what the canvas held; the word on the chip alone does not say which.
pub const GRAPH_CHIP_HINT: &str =
    "Switch the canvas between the Protocol's graph and the view it held";

/// One **spine row**, drawn by the design system's step row
/// ([`meridian_egui::step_row()`]): the graph's edges in its gutter with the
/// row's state mark on its lane, an optional fold control, the name, what the
/// row produced, and for a step its timeline bar and duration.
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
/// A step's mark is its [`SpineState`]. A table, a family tile and the model
/// step have no run state of their own, so theirs reads their existence
/// marker: a thing that is there is ok, and one that is not, or is in no file
/// yet, is not run. A step made from typed SQL says `not recorded` where a step
/// that ran says what it made, since its mark alone reads as any step not run.
///
/// # What the row is told
///
/// - A row that is not a control is the step row's inert row: a readout with
///   no click, hover or keyboard focus, its cursor and wash kept.
/// - A step removed and not yet saved is the step row's struck row, its name
///   in the secondary ink with a rule through it, both inside the row so they
///   fade with a muted row.
/// - A family's row where its fold is not answered (`folds` false: another
///   document's spine, the model rail) shows a folded family's member count
///   alone, with no control, and an unfolded family's first member neither.
///
/// # What Brightfield adds over the component
///
/// - A row the spine mutes while it picks a table is drawn disabled, so the
///   tables are what the eye lands on.
/// - A step short of the open standard has a warning flag after its name.
/// - The join curves stay Brightfield's, in `gutter` of room left of the row.
///
/// `timed` says whether any step of the spine has a timing: a spine with none
/// draws no timeline column on any row, so the names take its room.
fn spine_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    on_canvas: bool,
    (senses_click, muted, folds): (bool, bool, bool),
    (gutter, lanes, timed): (f32, u8, bool),
    edit_menu: Option<Option<&str>>,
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
    let node = row.lanes.node.filter(|_| row.role != SpineRole::View);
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
    let output = row.output.as_deref();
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
        .timeline_column(timed);
        if let Some(output) = output {
            config = config.output(output);
        }
        if let (Some(timing), Some(duration)) = (row.timing.as_ref(), duration) {
            // A step whose record gives it no start draws its duration and no
            // bar: the component draws no bar for a NaN span.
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
            if gutter > 0.0 {
                ui.add_space(gutter);
            }
            // A muted row that answers no click is disabled, its fold control
            // with it. A muted row that does answer one (a candidate the pick
            // dims, which a click still puts the cursor on to say why) is
            // drawn as faded as a disabled one, and stays live.
            ui.scope(|ui| {
                if muted && !senses_click {
                    ui.disable();
                } else if muted {
                    ui.multiply_opacity(ui.visuals().disabled_alpha());
                }
                meridian_egui::step_row(ui, config(lanes))
            })
            .inner
        })
        .inner;
    let rect = drawn.response.rect;
    let (fold_rect, name_rect) = (drawn.fold_rect, drawn.name_rect);
    // A saved operator step's row opens a menu on a secondary click, whether
    // or not the row is a control: a step that writes nothing makes no node,
    // so this menu is the one way to its form. An inert row's own response
    // takes the click sense, so one widget holds both the menu and its marks'
    // words below (`an_unknown_operator_is_refused_calmly` hovers such a row).
    let response = if edit_menu.is_some() && !drawn.response.sense.senses_click() {
        drawn.response.interact(egui::Sense::click())
    } else {
        drawn.response.clone()
    };
    let mut edit = false;
    if let Some(refusal) = edit_menu {
        response.context_menu(|ui| {
            if ui
                .add_enabled(refusal.is_none(), egui::Button::new(super::EDIT_STEP))
                .clicked()
            {
                edit = true;
                ui.close();
            }
            if let Some(refusal) = refusal {
                ui.label(refusal);
            }
        });
    }
    let (timeline_kept, output_kept) = (drawn.timeline_kept, drawn.output_kept);

    let flag = if row.marks.is_empty() {
        None
    } else {
        // The words are on hover over the whole row, whether or not the row
        // had room for the flag, and on a row a pick has disabled as well.
        let words = row.marks.join("\n\n");
        if response.enabled() {
            response.clone().on_hover_text(words);
        } else {
            response.clone().on_disabled_hover_text(words);
        }
        let room_right = name_room_right(ui, rect, output.filter(|_| output_kept), timeline_kept);
        step_row_flag(ui, rect, name_rect, room_right, mode)
    };

    (
        SpineRowDrawn {
            label: row.label.clone(),
            // A row too narrow for its output gives it up, so the record says
            // what was drawn, as it does of the duration.
            kind: output
                .filter(|_| output_kept)
                .unwrap_or_default()
                .to_string(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark: node.map(|_| mark),
            // A row too narrow for its timeline column gives up the bar and the
            // duration together, so the record says what was drawn.
            duration: duration
                .filter(|_| entry == StepEntry::Step && timeline_kept)
                .map(str::to_string),
            fold_rect,
            flag,
            role: row.role,
            rect,
            name_rect,
            kind_rect: None,
            rug: None,
            on_canvas: on_canvas.then_some(rect),
            washed: row.selected,
            chip: None,
            control: senses_click,
            struck: row.struck,
            muted,
        },
        SpineRowClicks {
            row: drawn.clicked,
            fold: drawn.fold_clicked,
            edit,
        },
    )
}

/// The warning flag a step row draws after its name when the step lacks
/// something against the open standard: a dot in the warning ink with `!` in
/// it, the same treatment as a graph node's issue badge, and the marks' words
/// on hover over the whole row, so the flag says why rather than only that.
///
/// `None` when the name's room has no space left for it before the next
/// column the row kept, and then the flag is not drawn; the row's hover still
/// gives the words.
fn step_row_flag(
    ui: &egui::Ui,
    rect: egui::Rect,
    name_rect: egui::Rect,
    room_right: f32,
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
        chrome::colour(warning.background.base),
    );
    painter.text(
        flag.center(),
        egui::Align2::CENTER_CENTER,
        "!",
        egui::FontId::proportional(size * 0.8),
        chrome::colour(warning.foreground.base),
    );
    Some(flag)
}

/// What a click on one spine row asked for.
#[derive(Clone, Copy, Debug, Default)]
struct SpineRowClicks {
    /// The row itself, on a row that is a control.
    row: bool,
    /// Its fold control.
    fold: bool,
    /// **Edit step** on its menu.
    edit: bool,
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
/// Failed-rows quarantine steps (`<table>__failed` with `row_count > 0`) draw
/// as a warning-ink diamond mark, and an unrecorded grid-footer `pending`
/// draft step draws as a dashed hollow accent circle connected by a dashed edge
/// beneath its parent table's step.
/// Returns the drawn marks and the index in `spine.rows` of any clicked step.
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
                if !matches!(row.role, SpineRole::Step | SpineRole::Model) {
                    continue;
                }
                let asset_row = first_step_asset(spine, idx);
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
                let (resp, kind, shown, tooltip) = if row.marker == SpineMarker::Unrecorded {
                    let tip = format!(
                        "Pending: {} \u{b7} Press \u{2318}S to save step",
                        row.shown()
                    );
                    let resp = draw_thin_pending_cell(ui, last_rect, focused, true, mode)
                        .on_hover_text(tip.clone());
                    (resp, ThinMarkKind::Pending, row.shown().to_string(), tip)
                } else {
                    match quarantine {
                        // Draw the warning diamond only when the step itself is Ok, so a
                        // stale, failed, running, or unrun quarantine step always keeps its
                        // real run-state mark visible in the Thin column.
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
                                    "{} \u{b7} {} \u{b7} {} ({state_word})",
                                    row.shown(),
                                    asset.shown(),
                                    asset.output.as_deref().unwrap_or_default()
                                ),
                                _ => format!("{} ({state_word})", row.shown()),
                            };
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add_space(spacing::SPACE_2);
                                    meridian_egui::step_mark(ui, mark, focused)
                                })
                                .inner
                                .on_hover_text(tip.clone());
                            (resp, ThinMarkKind::Step, row.shown().to_string(), tip)
                        }
                    }
                };
                if resp.clicked() {
                    clicked = Some(idx);
                }
                let visible = ui.clip_rect().intersects(resp.rect);
                last_rect = Some(resp.rect);
                drawn.push(ThinMarkDrawn {
                    step: row.label.clone(),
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

/// First asset row listed under step `step_idx` before the next step or model row.
fn first_step_asset(spine: &Spine, step_idx: usize) -> Option<&SpineRow> {
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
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
    let dash = 2.0;
    let gap = 2.0;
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

/// Paint the warning-ink outlined diamond mark (hollow diamond outline with a
/// centre dot) for an `ok` failed-rows quarantine table in
/// [`crate::spine::SpineWidth::Thin`], matching [`meridian_egui::step_mark`]'s
/// cell size while staying distinct in shape from [`meridian_egui::StepMark::Failed`]'s
/// solid filled diamond.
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
            painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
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

/// Paint the dashed pending draft mark cell (with optional click sense and
/// focus treatment) and its dashed connector beneath the preceding mark in
/// [`crate::spine::SpineWidth::Thin`].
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
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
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

/// Paint the dashed pending draft mark and its dashed connector beneath the
/// preceding mark in [`crate::spine::SpineWidth::Thin`].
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
fn pending_spine_row(ui: &mut egui::Ui, row: &SpineRow, gutter: f32, mode: Mode) -> SpineRowDrawn {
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
    for &lane in &row.lanes.through {
        let x =
            rect.left() + b.pad_x + gutter + f32::from(lane) * t.gutter_lane + t.step_mark / 2.0;
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            through_stroke,
        );
    }
    let lane_idx = f32::from(row.lanes.node.unwrap_or(0));
    let mark_x = rect.left() + b.pad_x + gutter + lane_idx * t.gutter_lane + t.step_mark / 2.0;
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
    let circle_fill = if response.hovered() {
        sem.rows.hover_background
    } else {
        sem.surfaces.sidebar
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
        rug: None,
        on_canvas: None,
        washed: false,
        chip: None,
        control: false,
        struck: false,
        muted: false,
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
    let _ = text_ink::row_ends(
        painter,
        content,
        &text_ink::TwoEndedRow {
            leading: &pending.summary,
            trailing: "\u{2318}S",
            font: ui_font(),
            gap: spacing::SPACE_2,
            leading_ink: chrome::colour(sem.text.secondary),
            trailing_ink: accent,
        },
    );
    (rect, pending.summary.clone())
}

/// The asset id a click on step row `step_idx` focuses: the first asset row
/// listed under that step in `spine`, or the first non-source node produced by
/// the step in `graph`.
pub(super) fn step_target_asset(
    spine: &Spine,
    step_idx: usize,
    graph: &AssetGraph,
) -> Option<AssetId> {
    let step = spine.rows.get(step_idx)?;
    // Only a node the step makes: an asset row under a step that makes nothing can be the
    // next step's input, such as a file it reads.
    let made = |id: &AssetId| {
        graph.nodes.get(id).is_some_and(|n| {
            n.kind != AssetKind::Source && n.step.as_deref() == Some(step.label.as_str())
        })
    };
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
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

/// The model table opened by clicking step row `step_idx` in an overridden
/// model spine.
pub(crate) fn step_target_table(
    spine: &Spine,
    step_idx: usize,
    tables: &SpineTables,
) -> Option<String> {
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
            break;
        }
        if let Some(table) = tables.table(row) {
            return Some(table.to_string());
        }
    }
    None
}

/// The step row index preceding `selected_table`'s row in an overridden model
/// spine.
pub(super) fn preceding_step_for_table(
    spine: &Spine,
    tables: &SpineTables,
    selected_table: &str,
) -> Option<usize> {
    let mut last_step: Option<usize> = None;
    for (idx, row) in spine.rows.iter().enumerate() {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
            last_step = Some(idx);
        } else if tables.table(row) == Some(selected_table) {
            return last_step;
        }
    }
    None
}

/// The step mark a row with no run state draws, from its existence marker: a
/// thing that is there is ok, and one that is not, or is in no file yet, is not
/// run.
fn marker_mark(marker: SpineMarker) -> meridian_egui::StepMark {
    match marker {
        SpineMarker::Filled => meridian_egui::StepMark::Ok,
        SpineMarker::Hollow | SpineMarker::Unrecorded | SpineMarker::None => {
            meridian_egui::StepMark::NotRun
        }
    }
}

/// Where the name's room ends in a step row drawn in `rect`: the start of the
/// next trailing column the row kept, less the gap before it, or the row's
/// trailing padding when it kept neither. `output` is the output the row kept.
///
/// The step row reports where it drew the name and which columns it kept, not
/// where the output column starts, so the output's left edge is its width back
/// from the timeline column (or the trailing padding), as the row places it.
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

/// What a row of the spine or the Outline is, as far as its paint goes.
#[derive(Clone, Copy)]
struct RowMarks {
    /// The reader picked it: it is the cursor row.
    picked: bool,
    /// The pointer is over a row that would act on a click.
    hovered: bool,
    /// The canvas holds this row's content.
    on_canvas: bool,
}

/// The bar on the leading edge of a row: [`control::ROW_BAR_WIDTH`] wide and as
/// tall as the row.
///
/// Narrow on purpose. It marks a row without indenting one, so the rows above
/// and below it stay on the same ladder — a wider rule would have to take its
/// width out of the row's content and the list would step in and out as the
/// canvas moved.
fn row_bar(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2(rect.left() + control::ROW_BAR_WIDTH, rect.bottom()),
    )
}

/// Paint what a row says about itself under its content, and hand back the bar
/// if it drew one.
///
/// Square: a fill and a bar, no corner, no outline.
///
/// | the row is | fill | bar |
/// |---|---|---|
/// | at rest | none | none |
/// | under the pointer | `rows.hover_background` | none |
/// | on the canvas | none, or the hover fill under the pointer | `text.secondary` |
/// | picked | `rows.cursor_background` | `rows.cursor_bar`, the focus ink |
///
/// The two marks are two facts and stay two — a reader who has picked a column
/// while looking at the dashboard is being told both. **A row that is both
/// picked and on the canvas draws as picked**, because the picked row is where
/// the keys act and the row would otherwise need a bar in two inks at one edge.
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

/// The width of one lane of the spine's gutter, in logical points: what each
/// curve that would otherwise cross another is moved out by.
pub const SPINE_LANE: f32 = spacing::SPACE_3;

/// The widest the spine's gutter is drawn, in logical points: four lanes at
/// [`SPINE_LANE`]. More lanes than that share it, each narrower.
pub const SPINE_GUTTER_MAX: f32 = 4.0 * SPINE_LANE;

/// One **join curve** in the spine's gutter as it was drawn: from the row of
/// the table a join reads from to the row of the table it finds a row in.
#[derive(Clone, Debug, PartialEq)]
pub struct SpineCurveDrawn {
    /// The label of the row the curve starts at.
    pub from: String,
    /// The label of the row it ends at.
    pub to: String,
    /// Its lane, counted out from the markers.
    pub lane: usize,
    /// The curve's start, its two control points and its end, in window-space
    /// logical points.
    pub points: [egui::Pos2; 4],
    /// The leftmost the curve reaches.
    pub reach: f32,
}

/// A lane for each of `curves` (pairs of row indices): the lane nearest the
/// markers that no curve spanning a row of its own span holds, the shorter
/// curves placed first so the longer ones go round them. Each answer is the
/// curve's two rows and its lane, in the order `curves` gives them.
fn curve_lanes(curves: &[(usize, usize)]) -> Vec<(usize, usize, usize)> {
    let span = |&(a, b): &(usize, usize)| (a.min(b), a.max(b));
    let mut order: Vec<usize> = (0..curves.len()).collect();
    order.sort_by_key(|&at| {
        let (top, bottom) = span(&curves[at]);
        (bottom - top, top, at)
    });
    // The rows each lane's curves span.
    let mut taken: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut lanes = vec![0; curves.len()];
    for at in order {
        let (top, bottom) = span(&curves[at]);
        let free = |held: &Vec<(usize, usize)>| held.iter().all(|&(t, b)| bottom < t || top > b);
        let lane = match taken.iter().position(free) {
            Some(lane) => lane,
            None => {
                taken.push(Vec::new());
                taken.len() - 1
            }
        };
        taken[lane].push((top, bottom));
        lanes[at] = lane;
    }
    curves
        .iter()
        .zip(lanes)
        .map(|(&(a, b), lane)| (a, b, lane))
        .collect()
}

/// Paint one join's curve in the spine's gutter, between the markers of the
/// rows `rows` drew, out in lane `lane` of the gutter left of them, whose lanes
/// are each `lane_width` wide.
///
/// In the ink the sources browser draws an accepted join in, so a join reads
/// as the same thing on the canvas it was accepted on and on the spine.
fn paint_join_curve(
    painter: &egui::Painter,
    rows: (&SpineRowDrawn, &SpineRowDrawn),
    (lane, lane_width): (usize, f32),
    mode: Mode,
) -> SpineCurveDrawn {
    let sem = semantic(mode.is_dark());
    let (from, to) = rows;
    // The rows are drawn `gutter` in, so a row's leading edge is the gutter's
    // trailing one.
    let marker_left = from.rect.left();
    // Each end stops a hair short of the row it reaches, and the curve
    // bows out to its lane: a cubic's controls at `control` take its leftmost
    // point three quarters of the way out to them.
    let start = marker_left - spacing::SPACE_1 / 2.0;
    #[allow(clippy::cast_precision_loss)] // a handful of lanes
    let reach = marker_left - lane_width * (lane as f32 + 0.75);
    let control = start - (start - reach) / 0.75;
    let (a, b) = (from.rect.center().y, to.rect.center().y);
    let points = [
        egui::pos2(start, a),
        egui::pos2(control, a),
        egui::pos2(control, b),
        egui::pos2(start, b),
    ];
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
        points,
        false,
        egui::Color32::TRANSPARENT,
        egui::Stroke::new(1.25, chrome::colour(sem.text.link)),
    ));
    SpineCurveDrawn {
        from: from.label.clone(),
        to: to.label.clone(),
        lane,
        points,
        reach,
    }
}

/// The face a caption row is drawn in: the mono family at one step under the UI
/// size.
///
/// One step down because a caption names the band under it rather than
/// competing with it. Mono because a caption's clauses line up between the two
/// captions this pane draws, and a proportional face lines nothing up.
pub(crate) fn caption_font() -> egui::FontId {
    egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0)
}

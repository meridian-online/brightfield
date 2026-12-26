//! Spec-declared page inputs drawn on the chart page (`menu`, `slider`,
//! `search`, `table`), backed by the framework-free models in
//! `brightfield_model::inputs`.
//!
//! Each input draws at the page rect `brightfield_spec::layout::placed_inputs`
//! assigned it, respecting the pane clip so off-screen inputs never register
//! hit rects. Sliders on the page share `ChartDoc::interval_drags` and
//! `ChartDoc::composed.params` / `intervals` with the controls rail.

use brightfield_model::inputs::menu::PageMenuModel;
use brightfield_model::inputs::slider::PageSliderModel;
use brightfield_model::inputs::InputAction;
use brightfield_spec::layout::collect_input_nodes;
use brightfield_spec::vocab::InputKind;
use brightfield_workbench::chrome;
use indexmap::IndexMap;

use crate::app::ChartDoc;
use crate::design::Mode;

pub mod menu;
pub mod slider;

/// Live state for all composition-level inputs drawn on one chart page.
#[derive(Default)]
pub struct PageInputsState {
    /// `input: menu` models, keyed by component path (e.g. `root/vconcat[0]/hconcat[0]`).
    pub menus: IndexMap<String, PageMenuModel>,
    /// `input: slider` models, keyed by component path.
    pub sliders: IndexMap<String, PageSliderModel>,
    /// Screen-space rects drawn this frame for hit-testing (`(contributor_key, rect)`).
    /// Cleared at the start of every `draw_page_inputs` call.
    pub rects: Vec<(String, egui::Rect)>,
    /// Whether models have been built for the current live document.
    built: bool,
    /// Last live coordinator generation observed, so `filterBy` inputs refresh
    /// whenever an upstream selection changes.
    last_generation: Option<u64>,
    /// Whether any page slider is actively being dragged this frame.
    pub dragging: bool,
}

impl PageInputsState {
    /// Reset all input state on document swap or live-session replacement.
    pub fn clear(&mut self) {
        self.menus.clear();
        self.sliders.clear();
        self.rects.clear();
        self.built = false;
        self.last_generation = None;
        self.dragging = false;
    }

    /// Clear per-frame hit rects at the start of a frame.
    pub fn begin_frame(&mut self) {
        self.rects.clear();
        self.dragging = false;
    }

    /// Whether `pos` lands inside any page input drawn this frame.
    #[must_use]
    pub fn contains_pointer(&self, pos: egui::Pos2) -> bool {
        self.rects.iter().any(|(_, rect)| rect.contains(pos))
    }

    /// Look up the screen rect drawn this frame for the input at `path` (or
    /// matching contributor key).
    #[must_use]
    pub fn rect_for(&self, key: &str) -> Option<egui::Rect> {
        self.rects.iter().find(|(k, _)| k == key).map(|(_, r)| *r)
    }
}

/// Ensure all page-input models exist for `doc`'s live spec and are refreshed
/// against the live session whenever the document loads or selections change.
pub(crate) fn sync_page_inputs(doc: &mut ChartDoc) {
    let mut state = std::mem::take(&mut doc.page_inputs);
    if let Some(live) = doc.live_dashboard() {
        let generation = live.generation();
        let needs_build = !state.built;
        let needs_refresh = needs_build || state.last_generation != Some(generation);
        if needs_refresh {
            if needs_build {
                state.menus.clear();
                state.sliders.clear();
                let spec = live.spec();
                for (path, input) in collect_input_nodes(spec) {
                    match input.kind {
                        InputKind::Menu => {
                            if let Some(model) = PageMenuModel::from_input(spec, &path, input) {
                                state.menus.insert(path, model);
                            }
                        }
                        InputKind::Slider => {
                            if let Some(model) = PageSliderModel::from_input(spec, &path, input) {
                                state.sliders.insert(path, model);
                            }
                        }
                        InputKind::Search | InputKind::Table => {}
                    }
                }
                state.built = true;
            }
            let session = live.session();
            for model in state.menus.values_mut() {
                if needs_build || model.filter_by.is_some() {
                    let _ = model.refresh(session);
                }
                model.sync_from_session(session);
            }
            for model in state.sliders.values_mut() {
                if needs_build || (model.filter_by.is_some() && model.derives_range()) {
                    let _ = model.refresh(session);
                }
            }
            state.last_generation = Some(generation);
        }
    }
    doc.page_inputs = state;
}

/// Draw every placed page input over `page_rect`, returning `true` when an
/// interaction or pending coalesced drag requests a repaint.
pub(crate) fn draw_page_inputs(
    doc: &mut ChartDoc,
    ui: &mut egui::Ui,
    page_rect: egui::Rect,
    mode: Mode,
) -> bool {
    doc.page_inputs.begin_frame();
    if !doc.is_live() || doc.composed.page_inputs.is_empty() {
        return false;
    }

    sync_page_inputs(doc);

    let clip = doc
        .hero_pane
        .map_or(ui.clip_rect(), |hero| hero.intersect(ui.clip_rect()));
    let placed = doc.composed.page_inputs.clone();
    let intervals = doc.composed.intervals.clone();
    let mut actions: Vec<InputAction> = Vec::new();
    let mut slider_drags: Vec<(String, f64)> = Vec::new();
    let mut dragging = false;

    for item in &placed {
        let screen_rect = egui::Rect::from_min_size(
            page_rect.min + egui::vec2(item.rect.x as f32, item.rect.y as f32),
            egui::vec2(item.rect.width as f32, item.rect.height as f32),
        );
        // Never draw or register hit rects for inputs clipped wholly off-screen.
        let visible = screen_rect.intersect(clip);
        if visible.width() < 2.0 || visible.height() < 2.0 {
            continue;
        }

        if let Some(model) = doc.page_inputs.menus.get_mut(&item.path) {
            let key = model.contributor.0.clone();
            let (drawn_rect, maybe_action) = menu::draw_menu(ui, screen_rect, clip, model, mode);
            let hit_rect = drawn_rect.intersect(clip);
            if hit_rect.width() > 0.0 && hit_rect.height() > 0.0 {
                doc.page_inputs.rects.push((key.clone(), hit_rect));
                doc.page_inputs.rects.push((item.path.clone(), hit_rect));
                let label = model
                    .label
                    .as_deref()
                    .unwrap_or_else(|| model.current_label());
                doc.controls
                    .push(chrome::NamedControl::labelled(hit_rect, label));
            }
            if let Some(action) = maybe_action {
                actions.push(action);
            }
            continue;
        }

        if let Some(model) = doc.page_inputs.sliders.get_mut(&item.path) {
            let key = model.key().to_string();
            let is_selection = matches!(
                model.target,
                Some(brightfield_model::inputs::InputTarget::Selection { .. })
            );
            let current = if is_selection {
                doc.interval_drags.shown(&key, model.value)
            } else {
                // Keep scalar param slider synced with the live param value.
                if let Some(brightfield_model::inputs::InputTarget::Param(ref name)) = model.target
                {
                    if let Some(p) = doc.composed.params.iter().find(|p| p.name == *name) {
                        model.value = p.value;
                    }
                }
                model.value
            };

            let outcome = slider::draw_slider(ui, screen_rect, clip, model, current, mode);
            dragging |= outcome.dragging;
            let hit_rect = outcome.rect.intersect(clip);
            if hit_rect.width() > 0.0 && hit_rect.height() > 0.0 {
                doc.page_inputs.rects.push((key.clone(), hit_rect));
                doc.page_inputs.rects.push((item.path.clone(), hit_rect));
                doc.controls.push(chrome::NamedControl::labelled(
                    hit_rect,
                    model.display_label(),
                ));
            }
            if let Some(new_val) = outcome.changed {
                model.value = new_val;
                if is_selection {
                    slider_drags.push((key, new_val));
                } else if let Some(action) = model.action_for(new_val) {
                    actions.push(action);
                }
            }
        }
    }

    doc.page_inputs.dragging = dragging;
    if dragging {
        doc.set_input_dragging(true);
    }

    let mut repaint = false;
    for action in actions {
        if doc.apply_input_action(action) {
            repaint = true;
        }
    }

    // Coalesce selection slider drags through the shared `IntervalDrags` machine
    // so page sliders and controls-rail sliders behave identically.
    for (key, value) in slider_drags {
        if let Some(ctrl) = intervals.iter().find(|c| c.key() == key) {
            doc.note_interval_drag(ctrl, value);
            repaint = true;
        } else if let Some(model) = doc
            .page_inputs
            .sliders
            .values()
            .find(|m| m.key() == key)
            .cloned()
        {
            if let Some(action) = model.action_for(value) {
                if doc.apply_input_action(action) {
                    repaint = true;
                }
            }
        }
    }

    if !intervals.is_empty()
        && (doc.pump_interval_drags(&intervals) > 0 || doc.interval_drags.any_pending())
    {
        repaint = true;
    }

    if repaint {
        sync_page_inputs(doc);
    }

    repaint
}

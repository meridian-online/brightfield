//! Spec-declared page inputs drawn on the chart page (`menu`, `slider`,
//! `search`, `table`), backed by the framework-free models in
//! `brightfield_model::inputs`.
//!
//! Each input draws at the page rect `brightfield_spec::layout::placed_inputs`
//! assigned it, respecting the pane clip so off-screen inputs are skipped from
//! hit registration. Sliders on the page share `ChartDoc::interval_drags` and
//! `ChartDoc::composed.params` / `intervals` with the controls rail.

use brightfield_model::inputs::menu::PageMenuModel;
use brightfield_model::inputs::search::PageSearchModel;
use brightfield_model::inputs::slider::PageSliderModel;
use brightfield_model::inputs::table::PageTableModel;
use brightfield_model::inputs::InputAction;
use brightfield_spec::layout::collect_input_nodes;
use brightfield_spec::vocab::InputKind;
use brightfield_workbench::chrome;
use indexmap::IndexMap;

use crate::app::ChartDoc;
use crate::design::Mode;

pub mod menu;
pub mod search;
pub mod slider;
pub mod table;

/// Live state for composition-level inputs drawn on one chart page.
#[derive(Default)]
pub struct PageInputsState {
    /// `input: menu` models, keyed by component path (e.g. `root/vconcat[0]/hconcat[0]`).
    pub menus: IndexMap<String, PageMenuModel>,
    /// `input: slider` models, keyed by component path.
    pub sliders: IndexMap<String, PageSliderModel>,
    /// `input: search` models, keyed by component path.
    pub searches: IndexMap<String, PageSearchModel>,
    /// `input: table` models, keyed by component path.
    pub tables: IndexMap<String, PageTableModel>,
    /// Per-table screen geometry recorded on the last frame (keyed by path).
    pub table_rects: IndexMap<String, table::TableDrawnRects>,
    /// Per-search rendered suggestion rects on the last frame (keyed by path).
    pub search_suggestion_rects: IndexMap<String, Vec<(String, egui::Rect)>>,
    /// Per-menu rendered option rects while open on the last frame (keyed by path).
    pub menu_option_rects: IndexMap<String, Vec<(String, egui::Rect)>>,
    /// Last frame's hovered `(row_index, pointer_pos)` per table (for
    /// pointer-stillness gating matching `ChartItem`).
    table_hover_seen: IndexMap<String, Option<(usize, egui::Pos2)>>,
    /// Horizontal scroll offset per table so sticky headers stay locked to body columns.
    table_scroll_x: IndexMap<String, f32>,
    /// Screen-space rects drawn this frame for hit-testing (`(contributor_key, rect)`).
    /// Cleared at the start of `draw_page_inputs`.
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
    /// Reset input state on document swap or live-session replacement.
    pub fn clear(&mut self) {
        self.menus.clear();
        self.sliders.clear();
        self.searches.clear();
        self.tables.clear();
        self.table_rects.clear();
        self.search_suggestion_rects.clear();
        self.menu_option_rects.clear();
        self.table_hover_seen.clear();
        self.table_scroll_x.clear();
        self.rects.clear();
        self.built = false;
        self.last_generation = None;
        self.dragging = false;
    }

    /// Clear per-frame hit rects at the start of a frame.
    pub fn begin_frame(&mut self) {
        self.rects.clear();
        self.table_rects.clear();
        self.search_suggestion_rects.clear();
        self.menu_option_rects.clear();
        self.dragging = false;
    }

    /// Whether `pos` lands inside any page input drawn this frame.
    #[must_use]
    pub fn contains_pointer(&self, pos: egui::Pos2) -> bool {
        self.rects.iter().any(|(_, rect)| rect.contains(pos))
    }

    /// Look up the screen rect drawn this frame for the input at `key`.
    #[must_use]
    pub fn rect_for(&self, key: &str) -> Option<egui::Rect> {
        self.rects.iter().find(|(k, _)| k == key).map(|(_, r)| *r)
    }
}

/// Maximum bounded reconciliation passes during [`sync_page_inputs`] before
/// stopping with a diagnostic (preventing infinite recursion on disjoint
/// mutually-constraining inputs).
const MAX_SYNC_PASSES: usize = 8;

/// Title for diagnostics surfaced when page inputs fail to refresh or cannot
/// reconcile conflicting ranges.
const INPUT_FAULT_TITLE: &str = "Page input could not update";

struct SliderSyncUpdate {
    key: String,
    min: f64,
    max: f64,
    step: Option<f64>,
    value: f64,
    value_changed: bool,
    seed_settled: bool,
    update_control: bool,
}

/// Ensure page-input models exist for `doc`'s live spec and are refreshed
/// against the live session whenever the document loads or selections change.
pub(crate) fn sync_page_inputs(doc: &mut ChartDoc) {
    let mut seen_param_writes: std::collections::HashMap<
        String,
        Vec<brightfield_spec::ast::SpecValue>,
    > = std::collections::HashMap::new();

    for pass in 0..MAX_SYNC_PASSES {
        let mut state = std::mem::take(&mut doc.page_inputs);
        let mut stale_clears: Vec<InputAction> = Vec::new();
        let mut slider_updates: Vec<SliderSyncUpdate> = Vec::new();
        let mut first_error: Option<String> = None;

        if let Some(live) = doc.live_dashboard() {
            let generation = live.generation();
            let needs_build = !state.built;
            let needs_refresh = needs_build || state.last_generation != Some(generation);
            if needs_refresh {
                if needs_build {
                    state.menus.clear();
                    state.sliders.clear();
                    state.searches.clear();
                    state.tables.clear();
                    state.table_hover_seen.clear();
                    let spec = live.spec();
                    for (path, input) in collect_input_nodes(spec) {
                        match input.kind {
                            InputKind::Menu => {
                                if let Some(model) = PageMenuModel::from_input(spec, &path, input) {
                                    state.menus.insert(path, model);
                                }
                            }
                            InputKind::Slider => {
                                if let Some(model) = PageSliderModel::from_input(spec, &path, input)
                                {
                                    state.sliders.insert(path, model);
                                }
                            }
                            InputKind::Search => {
                                if let Some(model) = PageSearchModel::from_input(spec, &path, input)
                                {
                                    state.searches.insert(path, model);
                                }
                            }
                            InputKind::Table => {
                                if let Some(model) = PageTableModel::from_input(spec, &path, input)
                                {
                                    state.tables.insert(path, model);
                                }
                            }
                        }
                    }
                    state.built = true;
                }
                let session = live.session();
                for model in state.menus.values_mut() {
                    let param_source = model
                        .from
                        .as_ref()
                        .is_some_and(brightfield_engine::TableSource::is_param_ref);
                    if needs_build || model.filter_by.is_some() || param_source {
                        match model.refresh(session) {
                            Ok(Some(clear)) => stale_clears.push(clear),
                            Ok(None) => {}
                            Err(err) => {
                                first_error.get_or_insert(err);
                            }
                        }
                    }
                    model.sync_from_session(session);
                }
                for model in state.sliders.values_mut() {
                    let is_pending = doc.interval_drags.is_pending(model.key());
                    if !needs_build {
                        if let Some(shown) = doc.interval_drags.peek(model.key()) {
                            model.value = shown;
                        }
                    }
                    let param_source = model
                        .from
                        .as_ref()
                        .is_some_and(brightfield_engine::TableSource::is_param_ref);
                    let value_before = model.value;
                    let mut refreshed = false;
                    if needs_build
                        || ((model.filter_by.is_some() || param_source) && model.derives_range())
                    {
                        match model.refresh(session) {
                            Ok(reconcile) => {
                                refreshed = true;
                                if let Some(action) = reconcile {
                                    stale_clears.push(action);
                                }
                            }
                            Err(err) => {
                                first_error.get_or_insert(err);
                            }
                        }
                    }
                    // On initial build over a restored session already holding
                    // a clause for this slider, seed `interval_drags` settled so
                    // `shown()` does not overwrite the restored clause. On later
                    // generations (without a pending drag), sync against
                    // `session` so external clears reset the slider handle.
                    let seed_settled = needs_build && model.has_held_clause(session);
                    let synced_changed =
                        !needs_build && !is_pending && model.sync_from_session(session);
                    let value_changed = synced_changed
                        || (refreshed && (model.value - value_before).abs() > f64::EPSILON);
                    if seed_settled || value_changed || (!needs_build && refreshed) {
                        slider_updates.push(SliderSyncUpdate {
                            key: model.key().to_string(),
                            min: model.min,
                            max: model.max,
                            step: model.step,
                            value: model.value,
                            value_changed,
                            seed_settled,
                            update_control: true,
                        });
                    }
                }
                // Plot-nested selection sliders appear in `doc.composed.intervals`
                // without a `PageSliderModel` in `state.sliders`; keep their
                // `interval_drags` handles synchronised with live session clauses
                // on restore and after external retractions.
                for ctrl in &doc.composed.intervals {
                    if state.sliders.values().any(|m| m.key() == ctrl.key()) {
                        continue;
                    }
                    let (lo, hi) = (ctrl.min.min(ctrl.max), ctrl.min.max(ctrl.max));
                    let held = session
                        .current_selections()
                        .get(&ctrl.selection)
                        .and_then(|entries| entries.iter().find(|(c, _)| c == &ctrl.contributor))
                        .and_then(|(_, pred)| {
                            brightfield_model::inputs::slider::slider_value_from_predicate(pred)
                        })
                        .map(|v| v.clamp(lo, hi));
                    if needs_build {
                        if let Some(val) = held {
                            slider_updates.push(SliderSyncUpdate {
                                key: ctrl.key().to_string(),
                                min: ctrl.min,
                                max: ctrl.max,
                                step: ctrl.step,
                                value: val,
                                value_changed: false,
                                seed_settled: true,
                                update_control: false,
                            });
                        }
                    } else if !doc.interval_drags.is_pending(ctrl.key()) {
                        let target = held.unwrap_or_else(|| ctrl.resting_default());
                        let changed = doc
                            .interval_drags
                            .peek(ctrl.key())
                            .is_some_and(|shown| (shown - target).abs() > f64::EPSILON);
                        if changed {
                            slider_updates.push(SliderSyncUpdate {
                                key: ctrl.key().to_string(),
                                min: ctrl.min,
                                max: ctrl.max,
                                step: ctrl.step,
                                value: target,
                                value_changed: true,
                                seed_settled: false,
                                update_control: false,
                            });
                        }
                    }
                }
                for model in state.searches.values_mut() {
                    let param_source = model
                        .from
                        .as_ref()
                        .is_some_and(brightfield_engine::TableSource::is_param_ref);
                    if needs_build || model.filter_by.is_some() || param_source {
                        if let Err(err) = model.refresh(session) {
                            first_error.get_or_insert(err);
                        }
                    }
                    model.sync_from_session(session);
                }
                let mut reloaded_tables: Vec<String> = Vec::new();
                for (path, model) in &mut state.tables {
                    if needs_build || model.filter_by.is_some() || model.from.is_param_ref() {
                        match model.refresh(session) {
                            Ok(Some(clear)) => {
                                stale_clears.push(clear);
                                reloaded_tables.push(path.clone());
                            }
                            Ok(None) => {}
                            Err(err) => {
                                first_error.get_or_insert(err);
                            }
                        }
                    }
                    model.sync_from_session(session);
                }
                for path in reloaded_tables {
                    state.table_hover_seen.shift_remove(&path);
                }
                state.last_generation = Some(generation);
            }
        }
        doc.page_inputs = state;
        for update in slider_updates {
            if update.seed_settled {
                doc.interval_drags.seed_settled(&update.key, update.value);
            } else if update.value_changed {
                doc.interval_drags.sync_shown(&update.key, update.value);
            }
            if update.update_control {
                if let Some(ctrl) = doc
                    .composed
                    .intervals
                    .iter_mut()
                    .find(|c| c.key() == update.key)
                {
                    ctrl.min = update.min;
                    ctrl.max = update.max;
                    ctrl.step = update.step;
                    ctrl.value = update.value;
                }
            }
        }

        if stale_clears.is_empty() {
            if let Some(err) = first_error {
                doc.set_interaction_fault(crate::app::ChartFault::engine(INPUT_FAULT_TITLE, err));
            }
            return;
        }

        // Reconcile per-target `SetParam` proposals so two sliders with
        // disjoint ranges targeting the same parameter cannot oscillate forever
        // (`disjoint_filter_by_sliders_on_same_param_converge_with_diagnostic`).
        let mut param_proposals: std::collections::HashMap<
            String,
            brightfield_spec::ast::SpecValue,
        > = std::collections::HashMap::new();
        let mut conflicting_params: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for action in &stale_clears {
            if let InputAction::SetParam { name, value } = action {
                if let Some(prev) = param_proposals.get(name) {
                    if prev != value {
                        conflicting_params.insert(name.clone());
                    }
                } else {
                    param_proposals.insert(name.clone(), value.clone());
                }
            }
        }
        let conflict_fault = if conflicting_params.is_empty() {
            None
        } else {
            let mut names: Vec<String> = conflicting_params.iter().cloned().collect();
            names.sort();
            Some(crate::app::ChartFault::new(
                INPUT_FAULT_TITLE,
                format!(
                    "Conflicting slider ranges for parameter(s): {}",
                    names.join(", ")
                ),
            ))
        };

        let mut dispatched_any = false;
        let mut cycle_detected = false;
        for action in stale_clears {
            match &action {
                InputAction::SetParam { name, value } => {
                    if conflicting_params.contains(name) {
                        continue;
                    }
                    let history = seen_param_writes.entry(name.clone()).or_default();
                    if history.contains(value) {
                        cycle_detected = true;
                        continue;
                    }
                    history.push(value.clone());
                }
                InputAction::ClearSelect { name, contributor } => {
                    // Re-verify ownership right before dispatching so a stale
                    // menu under `single` resolution cannot clear a replacement
                    // contributor's clause.
                    let owns = doc.live_dashboard().is_some_and(|live| {
                        live.session()
                            .current_selections()
                            .get(name)
                            .is_some_and(|entries| entries.iter().any(|(c, _)| c == contributor))
                    });
                    if !owns {
                        continue;
                    }
                }
                InputAction::Select { .. } => {}
            }
            if doc.apply_page_action(action) {
                dispatched_any = true;
            }
        }
        if let Some(fault) = conflict_fault {
            doc.set_interaction_fault(fault);
        } else if let Some(err) = first_error {
            if doc.interaction_fault().is_none() {
                doc.set_interaction_fault(crate::app::ChartFault::engine(INPUT_FAULT_TITLE, err));
            }
        }
        if cycle_detected || (dispatched_any && pass + 1 == MAX_SYNC_PASSES) {
            doc.set_interaction_fault(crate::app::ChartFault::new(
                INPUT_FAULT_TITLE,
                "Page inputs did not converge after reconciliation; stopped updating.",
            ));
            return;
        }
        if !dispatched_any {
            return;
        }
    }
}

/// Retract any active table hover clauses for tables not drawn this frame
/// (e.g. clipped completely off-screen or when the chart pane stops drawing).
fn clear_unseen_table_hovers(
    doc: &mut ChartDoc,
    drawn_tables: &std::collections::HashSet<String>,
    actions: &mut Vec<InputAction>,
) {
    let paths: Vec<String> = doc
        .page_inputs
        .tables
        .keys()
        .filter(|p| !drawn_tables.contains(*p))
        .cloned()
        .collect();
    for path in paths {
        doc.page_inputs.table_hover_seen.shift_remove(&path);
        if let Some(model) = doc.page_inputs.tables.get_mut(&path) {
            if let Some(clear) = model.hover_action(None) {
                actions.push(clear);
            }
        }
    }
}

/// Draw the placed page inputs over `page_rect`, returning `true` when an
/// interaction or pending coalesced update requests a repaint.
pub(crate) fn draw_page_inputs(
    doc: &mut ChartDoc,
    ui: &mut egui::Ui,
    page_rect: egui::Rect,
    mode: Mode,
) -> bool {
    doc.page_inputs.begin_frame();
    if !doc.is_live() || doc.composed.page_inputs.is_empty() {
        let mut stale = Vec::new();
        clear_unseen_table_hovers(doc, &std::collections::HashSet::new(), &mut stale);
        let mut cleared = false;
        for action in stale {
            if doc.apply_page_action(action) {
                cleared = true;
            }
        }
        return cleared;
    }

    sync_page_inputs(doc);

    let clip = doc
        .hero_pane
        .map_or(ui.clip_rect(), |hero| hero.intersect(ui.clip_rect()));
    let placed = doc.composed.page_inputs.clone();
    let intervals = doc.composed.intervals.clone();
    let mut actions: Vec<InputAction> = Vec::new();
    let mut slider_drags: Vec<(String, f64)> = Vec::new();
    let mut table_sorts: Vec<(String, String, bool)> = Vec::new();
    let mut table_load_more: Vec<String> = Vec::new();
    let mut drawn_tables: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut dragging = false;
    let mut repaint = false;
    let pointer_pos = ui.ctx().input(|i| i.pointer.hover_pos());
    let gesturing = ui
        .ctx()
        .input(|i| i.pointer.any_down() || i.smooth_scroll_delta != egui::Vec2::ZERO)
        || doc.is_input_dragging();

    for item in &placed {
        let screen_rect = egui::Rect::from_min_size(
            page_rect.min + egui::vec2(item.rect.x as f32, item.rect.y as f32),
            egui::vec2(item.rect.width as f32, item.rect.height as f32),
        );
        let visible = screen_rect.intersect(clip);
        if visible.width() < 2.0 || visible.height() < 2.0 {
            continue;
        }

        if let Some(model) = doc.page_inputs.menus.get_mut(&item.path) {
            let key = model.contributor.0.clone();
            let outcome = menu::draw_menu(ui, screen_rect, clip, model, mode);
            let hit_rect = outcome.rect.intersect(visible);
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
            if !outcome.option_rects.is_empty() {
                for (_, opt_rect) in &outcome.option_rects {
                    doc.page_inputs
                        .rects
                        .push((format!("{key}/option"), *opt_rect));
                }
                doc.page_inputs
                    .menu_option_rects
                    .insert(item.path.clone(), outcome.option_rects);
            }
            if let Some(action) = outcome.action {
                actions.push(action);
            }
            continue;
        }

        if let Some(model) = doc.page_inputs.sliders.get_mut(&item.path) {
            if !model.range_ready {
                continue;
            }
            let key = model.key().to_string();
            let in_intervals = intervals.iter().any(|c| c.key() == key);
            let current = if in_intervals {
                doc.interval_drags.shown(&key, model.value)
            } else {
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
            let hit_rect = outcome.rect.intersect(visible);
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
                if in_intervals {
                    slider_drags.push((key, new_val));
                } else if let Some(action) = model.action_for(new_val) {
                    actions.push(action);
                }
            }
            continue;
        }

        if let Some(model) = doc.page_inputs.searches.get_mut(&item.path) {
            let key = model.contributor.0.clone();
            let outcome = search::draw_search(ui, screen_rect, clip, model, mode);
            let hit_rect = outcome.rect.intersect(visible);
            if hit_rect.width() > 0.0 && hit_rect.height() > 0.0 {
                doc.page_inputs.rects.push((key.clone(), hit_rect));
                doc.page_inputs.rects.push((item.path.clone(), hit_rect));
                let label = model.label.as_deref().unwrap_or("Search");
                doc.controls
                    .push(chrome::NamedControl::labelled(hit_rect, label));
            }
            if let Some(clear_rect) = outcome.clear_rect {
                let clear_vis = clear_rect.intersect(visible);
                if clear_vis.width() > 0.0 && clear_vis.height() > 0.0 {
                    doc.page_inputs
                        .rects
                        .push((format!("{key}/clear"), clear_vis));
                    doc.controls
                        .push(chrome::NamedControl::labelled(clear_vis, "Clear search"));
                }
            }
            if let Some(popup_rect) = outcome.popup_rect {
                doc.page_inputs
                    .rects
                    .push((format!("{key}/popup"), popup_rect));
            }
            if !outcome.suggestion_rects.is_empty() {
                doc.page_inputs
                    .search_suggestion_rects
                    .insert(item.path.clone(), outcome.suggestion_rects);
            }
            if outcome.changed || model.has_pending() {
                if let Some(action) = model.take_pending_action() {
                    actions.push(action);
                }
            }
            continue;
        }

        if let Some(model) = doc.page_inputs.tables.get_mut(&item.path) {
            drawn_tables.insert(item.path.clone());
            let key = model.contributor.0.clone();
            let prev_scroll_x = doc
                .page_inputs
                .table_scroll_x
                .get(&item.path)
                .copied()
                .unwrap_or(0.0);
            let outcome = table::draw_table(ui, screen_rect, clip, model, prev_scroll_x, mode);
            if (outcome.scroll_x - prev_scroll_x).abs() > 0.5 {
                repaint = true;
            }
            doc.page_inputs
                .table_scroll_x
                .insert(item.path.clone(), outcome.scroll_x);
            if let Some(hit_rect) = outcome.drawn.rect {
                if hit_rect.width() > 0.0 && hit_rect.height() > 0.0 {
                    doc.page_inputs.rects.push((key, hit_rect));
                    doc.page_inputs.rects.push((item.path.clone(), hit_rect));
                    doc.controls.push(chrome::NamedControl::labelled(
                        hit_rect,
                        model.from.display_name(),
                    ));
                }
            }
            doc.page_inputs
                .table_rects
                .insert(item.path.clone(), outcome.drawn);

            if let Some((col, reset)) = outcome.sort_click {
                table_sorts.push((item.path.clone(), col, reset));
            }
            if outcome.wants_more {
                table_load_more.push(item.path.clone());
            }

            // Pointer-stillness gate for table row hover (DEV-0022): compare
            // both the row index and exact pointer position across two frames,
            // suppress publication during active gestures, and clear immediately
            // on leave.
            let prev = doc
                .page_inputs
                .table_hover_seen
                .get(&item.path)
                .copied()
                .flatten();
            if outcome.hovered_row.is_none() {
                doc.page_inputs
                    .table_hover_seen
                    .insert(item.path.clone(), None);
                if let Some(action) = model.hover_action(None) {
                    actions.push(action);
                }
            } else if gesturing || dragging {
                doc.page_inputs
                    .table_hover_seen
                    .insert(item.path.clone(), None);
            } else if let Some((row_idx, pos)) = outcome.hovered_row.zip(pointer_pos) {
                doc.page_inputs
                    .table_hover_seen
                    .insert(item.path.clone(), Some((row_idx, pos)));
                if prev != Some((row_idx, pos)) {
                    repaint = true;
                } else if let Some(action) = model.hover_action(Some(row_idx)) {
                    actions.push(action);
                }
            }
        }
    }

    // Any table clipped completely off-screen this frame acts as a pointer leave.
    clear_unseen_table_hovers(doc, &drawn_tables, &mut actions);

    doc.page_inputs.dragging = dragging;

    // Apply table header sorts and incremental scroll batch loads against the session.
    let mut table_error: Option<String> = None;
    if !table_sorts.is_empty() || !table_load_more.is_empty() {
        let mut state = std::mem::take(&mut doc.page_inputs);
        if let Some(live) = doc.live_dashboard() {
            let session = live.session();
            for (path, col, reset) in table_sorts {
                if let Some(model) = state.tables.get_mut(&path) {
                    match model.toggle_sort(&col, reset, session) {
                        Ok(clear) => {
                            repaint = true;
                            state.table_hover_seen.shift_remove(&path);
                            if let Some(action) = clear {
                                actions.push(action);
                            }
                        }
                        Err(err) => {
                            table_error.get_or_insert(err);
                        }
                    }
                }
            }
            for path in table_load_more {
                if let Some(model) = state.tables.get_mut(&path) {
                    match model.load_more(session) {
                        Ok(true) => repaint = true,
                        Ok(false) => {}
                        Err(err) => {
                            table_error.get_or_insert(err);
                        }
                    }
                }
            }
        }
        doc.page_inputs = state;
    }

    for action in actions {
        // A table publishes the row under the pointer, which nobody chose.
        let hovered = match &action {
            InputAction::Select { contributor, .. }
            | InputAction::ClearSelect { contributor, .. } => doc
                .page_inputs
                .tables
                .values()
                .any(|table| table.contributor == *contributor),
            InputAction::SetParam { .. } => false,
        };
        let applied = if hovered {
            doc.apply_page_action(action)
        } else {
            doc.apply_input_action(action)
        };
        if applied {
            repaint = true;
        }
    }

    // Surface table sort/load errors after dispatching concurrent hover clears
    // so a ClearSelect in the same frame does not wipe the error banner.
    if let Some(err) = table_error {
        if doc.interaction_fault().is_none() {
            doc.set_interaction_fault(crate::app::ChartFault::engine(INPUT_FAULT_TITLE, err));
        }
    }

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

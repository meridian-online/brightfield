//! Keyboard grammar, cursor movement, unified 3-layer folding, non-destructive
//! filtering, strict Escape unwind, yanking, and verb dispatch on
//! [`ProtocolModel`].

use std::collections::{BTreeMap, BTreeSet};

use brightfield_keys::BindingContext;
use brightfield_protocol::checks::CheckOutcome;
use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_protocol::filter::{evaluate_filter, FilterState, LineageDirection};
use brightfield_protocol::graph::{AssetId, AssetKind, SeamKind, StepId};
use brightfield_protocol::layout::Flow;
use brightfield_protocol::stage::{ClassificationInput, KindBadge, ResolvedStage};
use brightfield_protocol::{fold_graph, Dir, FoldState, ProtocolNav};
use brightfield_workbench::channel::ShelfChannel;

use super::spine::{is_about, is_about_one_item, FilterSignalMaps, NodeView};
use super::ProtocolModel;

// ---------------------------------------------------------------------------
// Key dispatch — routed through the brightfield-keys registry.
// ---------------------------------------------------------------------------

/// Build the Protocol-context keystroke → verb-longname table from the
/// `brightfield-keys` registry, so the binding definitions are the single source
/// of truth (not a map duplicated here). Keyed by the registry's keystroke
/// strings (`"h"`, `"z a"`, `"shift-s"`, …).
pub(super) fn protocol_key_table() -> BTreeMap<String, &'static str> {
    let mut table = BTreeMap::new();
    for verb in brightfield_keys::registry::registry() {
        for spec in &verb.binding_specs {
            if spec.context == BindingContext::Protocol {
                table.insert(spec.keystrokes.to_string(), verb.longname);
            }
        }
    }
    table
}

/// The `remove-step` verb's longname: the registry's, spelled once here.
pub const REMOVE_STEP: &str = "remove-step";

/// The `open-sources-browser` verb's longname: the registry's, spelled once here.
pub const OPEN_SOURCES_BROWSER: &str = "open-sources-browser";

/// The `organise-joins` verb's longname: the registry's, spelled once here.
pub const ORGANISE_JOINS: &str = "organise-joins";

/// The `pick-step` verb's longname: the registry's, spelled once here.
pub const PICK_STEP: &str = "pick-step";
/// The `fit-graph` verb's longname: the registry's, spelled once here.
pub const FIT_GRAPH: &str = "fit-graph";
/// The `flip-flow` verb's longname: the registry's, spelled once here.
pub const FLIP_FLOW: &str = "flip-flow";

/// The keystrokes the registry binds `remove-step` to in the Protocol context,
/// which [`ProtocolModel::feed_events`] reads as a chord of two `d`s.
pub(super) const REMOVE_STEP_KEYS: &str = "d d";

/// The verbs that put the Outline's column on a channel of the hero's shelf,
/// each with its channel. Their keys are the registry's (`z x`, `z y`, `z c`),
/// read through `protocol_key_table` as the other Protocol bindings are; what
/// is declared here is which channel each verb names.
pub const PUT_COLUMN_VERBS: [(ShelfChannel, &str); 3] = [
    (ShelfChannel::X, "put-column-on-x"),
    (ShelfChannel::Y, "put-column-on-y"),
    (ShelfChannel::Colour, "put-column-on-colour"),
];

/// The channel `verb` puts the Outline's column on, or `None` for a verb that
/// is not one of [`PUT_COLUMN_VERBS`].
#[must_use]
pub fn put_column_channel(verb: &str) -> Option<ShelfChannel> {
    PUT_COLUMN_VERBS
        .iter()
        .find(|(_, v)| *v == verb)
        .map(|(channel, _)| *channel)
}

/// The second key of a `z` chord as the registry spells it — `Key::A` → `"a"`
/// in `"z a"`. Only the letters a `z` chord in the registry ends in.
pub(super) fn chord_letter(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::A => "a",
        Key::X => "x",
        Key::Y => "y",
        Key::C => "c",
        _ => return None,
    })
}

/// Map an egui key press to the registry keystroke token it stands for in the
/// Protocol context (`Key::H` → `"h"`, shift+`S` → `"shift-s"`). `z` is handled
/// as the prefix of its chords by the caller, not here.
fn key_token(key: egui::Key, mods: egui::Modifiers) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::H => "h",
        Key::L => "l",
        Key::J => "j",
        Key::K => "k",
        Key::Y => "y",
        Key::Enter => "enter",
        Key::Escape => "escape",
        Key::S if mods.shift => "shift-s",
        Key::S if mods.is_none() => "s",
        Key::F if mods.is_none() => "f",
        Key::T if mods.is_none() => "t",
        Key::A if mods.shift_only() => "shift-a",
        Key::O if mods.is_none() => "o",
        _ => return None,
    })
}

impl ProtocolModel {
    /// Whether any parameterised family is currently expanded.
    #[must_use]
    pub fn is_expanded(&self) -> bool {
        !self.fold_state.open_families.is_empty()
    }

    /// Whether any SQL step currently has its top-level CTEs expanded.
    #[must_use]
    pub fn is_cte_expanded(&self) -> bool {
        !self.fold_state.cte_expanded.is_empty()
    }

    /// Whether any filter criterion (query, stage chip, kind chip, warnings
    /// toggle, or lineage anchor) is currently active.
    #[must_use]
    pub fn has_active_filter(&self) -> bool {
        !self.filter.query.trim().is_empty()
            || self.filter.stage.is_some()
            || self.filter.kind.is_some()
            || self.filter.warnings_only
            || self.filter.lineage_anchor.is_some()
    }

    /// Whether [`Self::escape_step`] has something inside the Protocol model
    /// to unwind before an outer window handler should act on `Escape`.
    #[must_use]
    pub fn has_escape_target(&self) -> bool {
        self.filter_search_focused || self.has_active_filter() || self.show_sheet
    }

    /// Recompute [`Self::folded`], [`Self::filter_matches`], spatial nav
    /// geometry, and the canvas layout while projecting focus/selection onto
    /// the newly visible graph cleanly.
    pub fn rebuild_folded(&mut self) {
        let prev_cursor = self.nav.cursor().cloned();
        let prev_selected = self.selected().cloned();
        let prev_bands = self.folded.bands.clone();
        let prev_cte_steps: BTreeMap<AssetId, StepId> = self
            .folded
            .cte_working_graph()
            .map(|cte_g| {
                cte_g
                    .nodes
                    .iter()
                    .filter(|(id, _)| !self.graph_full.nodes.contains_key(*id))
                    .filter_map(|(id, node)| node.step.as_ref().map(|s| (id.clone(), s.clone())))
                    .collect()
            })
            .unwrap_or_default();

        let input = ClassificationInput {
            sql_sources: &self.sql_sources,
            source_steps: &self.source_steps,
        };
        self.folded = fold_graph(&self.graph_full, &input, &self.fold_state);
        // Retain against the CTE working graph rather than the folded visible
        // graph so measurements survive enclosing stage/group/family/drawer
        // folds while still clearing immediately when a step's CTEs collapse
        // (`enclosing_stage_fold_and_unfold_preserves_cte_measurements`).
        if let Some(working) = self.folded.cte_working_graph() {
            self.cte_measurements
                .retain(|id, _| working.nodes.contains_key(id));
        } else {
            self.cte_measurements.clear();
        }

        let project = |id: &AssetId| -> Option<AssetId> {
            if self.folded.graph.nodes.contains_key(id) {
                return Some(id.clone());
            }
            if let Some(vis) = self
                .folded
                .full_to_visible
                .get(id)
                .filter(|v| self.folded.graph.nodes.contains_key(*v))
            {
                return Some(vis.clone());
            }
            // Closed CTE node: project back onto its parent step's visible node.
            if let Some(step) = prev_cte_steps.get(id) {
                if let Some(vis) = self
                    .folded
                    .step_to_visible
                    .get(step)
                    .filter(|v| self.folded.graph.nodes.contains_key(*v))
                {
                    return Some(vis.clone());
                }
            }
            // Expanded StageTile or GroupTile: project onto its first visible member.
            for band in &prev_bands {
                if &band.id == id {
                    if let Some(first) = band.node_ids.iter().find_map(|nid| {
                        let vis = self.folded.full_to_visible.get(nid).unwrap_or(nid);
                        self.folded
                            .graph
                            .nodes
                            .contains_key(vis)
                            .then(|| vis.clone())
                    }) {
                        return Some(first);
                    }
                }
                for group in &band.groups {
                    if &group.id == id {
                        if let Some(first) = group.node_ids.iter().find_map(|nid| {
                            let vis = self.folded.full_to_visible.get(nid).unwrap_or(nid);
                            self.folded
                                .graph
                                .nodes
                                .contains_key(vis)
                                .then(|| vis.clone())
                        }) {
                            return Some(first);
                        }
                    }
                }
            }
            // Expanded Family tile: project onto the first visible node of its members.
            for fam in brightfield_protocol::families(&self.graph_full) {
                if &fam.id == id {
                    if let Some(first) = fam.members.iter().find_map(|step| {
                        self.folded
                            .step_to_visible
                            .get(step)
                            .filter(|v| self.folded.graph.nodes.contains_key(*v))
                            .cloned()
                    }) {
                        return Some(first);
                    }
                }
            }
            None
        };

        // Preserve lineage focus across fold/unfold changes and CTE collapses.
        if let Some(anchor) = self.filter.lineage_anchor.clone() {
            let eval_graph = self.folded.cte_working_graph().unwrap_or(&self.graph_full);
            let parent_node_for_step = |step: &str| -> Option<AssetId> {
                let mut produced: Vec<&brightfield_protocol::graph::AssetNode> = eval_graph
                    .nodes
                    .values()
                    .filter(|n| {
                        n.step.as_deref() == Some(step)
                            || eval_graph.earliest_producer(&n.id) == Some(step)
                    })
                    .collect();
                produced.sort_by_key(|n| {
                    let rank = match n.kind {
                        AssetKind::Table => 0,
                        AssetKind::Dataset => 1,
                        AssetKind::File => 2,
                        AssetKind::Internal => 3,
                        _ => 4,
                    };
                    (rank, n.id.as_str())
                });
                produced.first().map(|n| n.id.clone())
            };

            if !self.filter.lineage_seed_nodes.is_empty() {
                let mut next_seeds = BTreeSet::new();
                for seed in &self.filter.lineage_seed_nodes {
                    if eval_graph.nodes.contains_key(seed) {
                        next_seeds.insert(seed.clone());
                    } else if let Some(step) = prev_cte_steps.get(seed) {
                        if let Some(parent) = parent_node_for_step(step) {
                            next_seeds.insert(parent);
                        }
                    }
                }
                self.filter.lineage_seed_nodes = next_seeds;
            } else if !eval_graph.nodes.contains_key(&anchor) {
                if let Some(step) = prev_cte_steps.get(&anchor) {
                    if let Some(parent) = parent_node_for_step(step) {
                        self.filter.lineage_seed_nodes.insert(parent);
                    }
                }
            }

            if !self.folded.graph.nodes.contains_key(&anchor) {
                let next_anchor = project(&anchor).or_else(|| {
                    self.filter.lineage_seed_nodes.iter().find_map(|nid| {
                        let vis = self.folded.full_to_visible.get(nid).unwrap_or(nid);
                        self.folded
                            .graph
                            .nodes
                            .contains_key(vis)
                            .then(|| vis.clone())
                    })
                });
                let has_surviving_seed = !self.filter.lineage_seed_nodes.is_empty()
                    || eval_graph.nodes.contains_key(&anchor);
                if has_surviving_seed {
                    if let Some(projected) = next_anchor {
                        self.filter.lineage_anchor = Some(projected);
                    } else {
                        self.filter.lineage_anchor = None;
                        self.filter.lineage_dir = None;
                        self.filter.lineage_seed_nodes.clear();
                    }
                } else {
                    self.filter.lineage_anchor = None;
                    self.filter.lineage_dir = None;
                    self.filter.lineage_seed_nodes.clear();
                }
            }
        }

        let next_cursor = prev_cursor.as_ref().and_then(&project);
        let next_selected = prev_selected.as_ref().map(&project);

        self.recompute_filter_matches();

        self.nav = ProtocolNav::new(&self.folded.graph);

        if let Some(cur) = next_cursor {
            self.nav.focus(&cur);
        }
        // A tile that opened hands its selection to a member the reader did not
        // choose. A node that folded away, or a CTE that closed, is still the
        // one they chose.
        let same_choice = match (
            &prev_selected,
            next_selected.as_ref().and_then(Option::as_ref),
        ) {
            (Some(was), Some(now)) => {
                was == now
                    || self.folded.full_to_visible.get(was) == Some(now)
                    || prev_cte_steps.contains_key(was)
            }
            (Some(_), None) => false,
            (None, _) => true,
        };
        self.chosen &= same_choice;
        if let Some(projected_sel) = next_selected {
            let next = projected_sel.or_else(|| self.nav.cursor().cloned());
            self.pick = next.map(super::Pick::Asset);
            if let Some(super::Pick::Asset(ref id)) = self.pick {
                self.nav.focus(id);
            }
        }

        self.recompute_layout();
    }

    /// Collect the quarantine row counts and step warnings used by graph and
    /// Spine filter evaluation.
    pub(super) fn filter_signal_maps(&self) -> FilterSignalMaps {
        let mut quarantine_rows = BTreeMap::new();
        for (id, node) in &self.graph_full.nodes {
            if node.kind.is_tabular() && node.label.ends_with("__failed") {
                if let Some(rows) = self
                    .assets
                    .get(id)
                    .and_then(|meta| meta.row_count)
                    .filter(|&n| n > 0)
                {
                    quarantine_rows.insert(id.clone(), rows);
                }
            }
        }
        let mut warning_steps: BTreeSet<StepId> = BTreeSet::new();
        let mut one_item_warnings: BTreeMap<StepId, BTreeSet<AssetId>> = BTreeMap::new();
        for (step, marks) in &self.marks {
            for mark in marks {
                if !is_about_one_item(mark) {
                    warning_steps.insert(step.clone());
                    continue;
                }
                let items = self
                    .graph_full
                    .nodes
                    .iter()
                    .filter(|(id, node)| is_about(mark, step, id, node))
                    .map(|(id, _)| id.clone());
                one_item_warnings
                    .entry(step.clone())
                    .or_default()
                    .extend(items);
            }
        }
        warning_steps.extend(self.join_warnings.keys().cloned());
        for (step, detail) in &self.steps {
            if detail
                .check
                .as_ref()
                .is_some_and(|c| CheckOutcome::of(c).flagged())
            {
                warning_steps.insert(step.clone());
            }
        }
        FilterSignalMaps {
            quarantine_rows,
            warning_steps,
            one_item_warnings,
        }
    }

    /// Re-evaluate [`Self::filter_matches`] from [`Self::filter`] and current
    /// run/warning signals without re-laying-out the graph.
    pub(super) fn recompute_filter_matches(&mut self) {
        let maps = self.filter_signal_maps();
        let signals = maps.signals(&self.statuses);
        let mut next = evaluate_filter(&self.graph_full, &self.folded, &signals, &self.filter);
        if self.model_joins.is_some() {
            let stage_label = ResolvedStage::Model.display_label();
            next.selector_issue = brightfield_protocol::selector::reconcile_synthetic_step_issue(
                &self.filter.query,
                next.selector_issue,
                super::spine::MODEL_STEP,
                &stage_label,
            );
        }
        if next != self.filter_matches {
            self.filter_matches = next;
            self.filter_gen = self.filter_gen.wrapping_add(1);
        }
    }

    /// Compute the compact resting default [`FoldState`] for this Protocol
    /// (without failure auto-expansion) so `Compact` always returns to resting
    /// defaults even after a failed run
    /// (`failed_ingest_step_run_from_model_pane_auto_expands_its_plumbing_drawer`).
    #[must_use]
    pub fn compact_fold_state(&self) -> FoldState {
        let input = ClassificationInput {
            sql_sources: &self.sql_sources,
            source_steps: &self.source_steps,
        };
        FoldState::reset_compact(&self.graph_full, &input)
    }

    /// Reset [`Self::fold_state`] to the compact resting default for this
    /// Protocol and rebuild the folded graph.
    pub fn reset_compact(&mut self) {
        self.fold_state = self.compact_fold_state();
        self.rebuild_folded();
        self.request_frame();
    }

    /// Expand every stage, group, family, and plumbing drawer and rebuild.
    pub fn expand_all_folds(&mut self) {
        self.fold_state = FoldState::expand_all(&self.folded);
        self.rebuild_folded();
        self.request_frame();
    }

    /// Reset fold state to resting defaults and clear all filter and search
    /// focus state (called when switching to another Protocol document).
    pub fn reset_for_document_swap(&mut self) {
        self.filter = FilterState::default();
        self.filter_search_focused = false;
        self.spine_filter_open = false;
        self.fit_graph = false;
        self.chosen = false;
        self.reset_compact();
    }

    /// Toggle whether `band_id` is expanded in [`Self::fold_state`] and rebuild.
    pub fn toggle_stage_fold(&mut self, band_id: &str) {
        self.fold_state.toggle_stage(band_id);
        self.rebuild_folded();
        self.request_frame();
    }

    /// Toggle whether `group_id` is expanded in [`Self::fold_state`] and rebuild.
    pub fn toggle_group_fold(&mut self, group_id: &str) {
        self.fold_state.toggle_group(group_id);
        self.rebuild_folded();
        self.request_frame();
    }

    /// Toggle whether `family_id` is expanded in [`Self::fold_state`] and rebuild.
    pub fn toggle_family_fold(&mut self, family_id: &str) {
        self.fold_state.toggle_family(family_id);
        self.rebuild_folded();
        self.request_frame();
    }

    /// Toggle whether the plumbing drawer on `anchor` is expanded and rebuild.
    pub fn toggle_drawer_fold(&mut self, anchor: &str) {
        self.fold_state.toggle_drawer(anchor);
        self.rebuild_folded();
        self.request_frame();
    }

    /// Expand any collapsed stage, group, family, or plumbing drawer in
    /// `fold_state` enclosing steps currently marked [`SeamStatus::Failed`].
    /// Returns `true` when `fold_state` changed.
    pub fn auto_expand_failed_into(&self, fold_state: &mut FoldState) -> bool {
        let failed_steps: BTreeSet<StepId> = self
            .statuses
            .iter()
            .filter(|(_, status)| **status == SeamStatus::Failed)
            .map(|(step, _)| step.clone())
            .collect();
        if failed_steps.is_empty() {
            return false;
        }
        let input = ClassificationInput {
            sql_sources: &self.sql_sources,
            source_steps: &self.source_steps,
        };
        fold_state.auto_expand_failed(&self.graph_full, &input, &failed_steps)
    }

    /// Expand any collapsed stage, group, family, or plumbing drawer enclosing
    /// steps currently marked [`SeamStatus::Failed`]. Returns `true` when
    /// [`Self::fold_state`] changed.
    pub fn apply_run_failure_auto_expand(&mut self) -> bool {
        let mut next = self.fold_state.clone();
        let changed = self.auto_expand_failed_into(&mut next);
        if changed {
            self.fold_state = next;
            self.rebuild_folded();
            self.request_frame();
        }
        changed
    }

    /// Update the live filter search query and recompute matches.
    pub fn set_filter_query(&mut self, query: String) {
        self.filter.query = query;
        self.recompute_filter_matches();
    }

    /// Set or clear the stage quick-filter chip and recompute matches.
    pub fn set_filter_stage(&mut self, stage: Option<ResolvedStage>) {
        self.filter.stage = stage;
        self.recompute_filter_matches();
    }

    /// Set or clear the kind quick-filter chip and recompute matches.
    pub fn set_filter_kind(&mut self, kind: Option<KindBadge>) {
        self.filter.kind = kind;
        self.recompute_filter_matches();
    }

    /// Toggle the warnings-only filter chip and recompute matches.
    pub fn toggle_filter_warnings(&mut self) {
        self.filter.warnings_only = !self.filter.warnings_only;
        self.recompute_filter_matches();
    }

    /// Set or clear non-destructive lineage focus (upstream/downstream/both)
    /// and recompute matches.
    pub fn set_lineage_focus(&mut self, anchor: Option<AssetId>, dir: Option<LineageDirection>) {
        self.filter.lineage_seed_nodes.clear();
        if let Some(ref anchor_id) = anchor {
            let eval_graph = self.folded.cte_working_graph().unwrap_or(&self.graph_full);
            if eval_graph.nodes.contains_key(anchor_id) {
                self.filter.lineage_seed_nodes.insert(anchor_id.clone());
            } else {
                for (full_id, vis_id) in &self.folded.full_to_visible {
                    if vis_id == anchor_id && eval_graph.nodes.contains_key(full_id) {
                        self.filter.lineage_seed_nodes.insert(full_id.clone());
                    }
                }
            }
        }
        self.filter.lineage_anchor = anchor;
        self.filter.lineage_dir = if self.filter.lineage_anchor.is_some() {
            dir
        } else {
            None
        };
        self.recompute_filter_matches();
    }

    /// Clear every active filter criterion and lineage focus.
    pub fn clear_filters(&mut self) {
        self.filter = FilterState::default();
        self.recompute_filter_matches();
    }

    /// Strict `Escape` unwind order inside the Protocol view:
    /// 1. Blur and clear the search input if focused.
    /// 2. Clear active lineage focus and filter chips.
    /// 3. Close the Steps sheet (`show_sheet`).
    /// 4. Let go of the choice the graph is drawn round.
    ///
    /// The last is no part of [`Self::has_escape_target`]: it changes the graph
    /// alone, so a handler over the graph asks after it with
    /// [`Self::has_choice`].
    ///
    /// Returns `false` when none of them had anything to unwind, allowing outer
    /// window handlers (overlays, panel tiles) to handle `Escape`
    /// (`escape_unwinds_strictly_search_then_filters_then_sheet_then_outer`).
    pub fn escape_step(&mut self) -> bool {
        if self.filter_search_focused {
            self.filter_search_focused = false;
            if !self.filter.query.is_empty() {
                self.filter.query.clear();
                self.recompute_filter_matches();
            }
            return true;
        }
        if self.has_active_filter() {
            self.clear_filters();
            return true;
        }
        if self.show_sheet {
            self.show_sheet = false;
            return true;
        }
        self.let_go_of_choice()
    }

    /// Where the selection's ring belongs on the canvas: the selected asset if
    /// visible, or the collapsed tile/anchor it projects into.
    #[must_use]
    pub fn selection_site(&self) -> Option<AssetId> {
        let sel = self.selected()?;
        if self.layout.positions.contains_key(sel) {
            return Some(sel.clone());
        }
        self.folded
            .full_to_visible
            .get(sel)
            .filter(|vis| self.layout.positions.contains_key(*vis))
            .cloned()
            .or_else(|| Some(sel.clone()))
    }

    /// Point the selection (and nav cursor) at `id` — the shared entry a canvas
    /// click and an outline-row click both route through.
    pub fn select_id(&mut self, id: AssetId) {
        self.nav.focus(&id);
        self.select_on_spine(Some(id));
        self.yank_flash = None;
    }

    /// Put the Steps sheet's cursor on row `at` and pick that row's step
    /// exclusively (`Pick::Step`), matching `j`/`k` navigation on the sheet.
    /// Returns the picked step id, or `None` when `at` is out of range.
    pub fn select_sheet_row(&mut self, at: usize) -> Option<StepId> {
        if at >= self.sheet.len() {
            return None;
        }
        self.sheet.set_cursor(at);
        let step = self.sheet.rows().get(at)?.name.clone();
        self.select_step(step.clone());
        Some(step)
    }

    /// Flip the reading axis and re-lay-out. The nav's spatial geometry is
    /// re-seeded so `hjkl` follow the new axis, and the selection is re-framed.
    pub fn toggle_flow(&mut self) {
        self.flow = match self.flow {
            Flow::Vertical => Flow::Horizontal,
            Flow::Horizontal => Flow::Vertical,
        };
        self.recompute_layout();
        self.request_frame();
    }

    /// Drain a pending yank (the address to copy to the clipboard), if any.
    pub fn take_yank_request(&mut self) -> Option<AssetId> {
        self.yank_request.take()
    }

    /// Feed one frame's egui events, dispatching key presses through the
    /// registry grammar. Returns whether anything changed (a repaint cue).
    ///
    /// `canvas_node` is the node whose view the window's canvas holds —
    /// [`crate::window::CanvasHolds::node`] — passed through to any verb that
    /// needs a subject and finds no explicit selection. See
    /// [`ProtocolModel::has_selection`] for why one can be missing on a window
    /// with something plainly on screen.
    pub fn feed_events(&mut self, events: &[egui::Event], canvas_node: Option<&AssetId>) -> bool {
        let mut changed = false;
        for event in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                changed |= self.feed_key(*key, *modifiers, canvas_node);
            }
        }
        changed
    }

    /// Dispatch a single key press. Handles the `z` chords: `z a` folds, and
    /// `z` then a channel's letter puts the Outline's column on that channel.
    fn feed_key(
        &mut self,
        key: egui::Key,
        mods: egui::Modifiers,
        canvas_node: Option<&AssetId>,
    ) -> bool {
        // While the filter search box holds focus, bare keys belong to the
        // input field; only unshifted Escape unwinds it.
        if self.filter_search_focused {
            if key == egui::Key::Escape && mods.is_none() {
                self.drop_chord();
                return self.key_dispatch("protocol-drill-out", canvas_node);
            }
            return false;
        }
        // Resolve a pending `z` and the key after it to the verb the registry
        // binds to the pair.
        if self.pending_z {
            self.pending_z = false;
            if let Some(verb) = self.chord_verb(key) {
                return self.key_dispatch(verb, canvas_node);
            }
            // Otherwise fall through and treat this key normally.
        }
        if key == egui::Key::Z {
            self.pending_z = true;
            self.pending_d = false;
            return false;
        }
        // `d d`, as vim deletes a line: the first `d` waits for the second, and
        // any other key lets it go and is treated as itself.
        if key == egui::Key::D && mods.is_none() {
            if std::mem::take(&mut self.pending_d) {
                if let Some(verb) = self.key_table.get(REMOVE_STEP_KEYS).copied() {
                    return self.key_dispatch(verb, canvas_node);
                }
                return false;
            }
            self.pending_d = true;
            return false;
        }
        self.pending_d = false;
        // Backspace is a plain-key fallback for Esc unwind.
        if key == egui::Key::Backspace {
            return self.escape_step();
        }
        let Some(token) = key_token(key, mods) else {
            return false;
        };
        match self.key_table.get(token).copied() {
            Some(verb) => self.key_dispatch(verb, canvas_node),
            None => false,
        }
    }

    /// [`Self::dispatch`] for a verb a key resolved to, noting the verb as the
    /// one its key performed when the model has an arm for it.
    pub(super) fn key_dispatch(
        &mut self,
        verb: &'static str,
        canvas_node: Option<&AssetId>,
    ) -> bool {
        let performed = self.perform(verb, canvas_node);
        if performed.is_some() {
            self.keys_answered.push(verb);
        }
        performed.unwrap_or(false)
    }

    /// The verbs a key performed since this was last called, the open column
    /// list's among them, oldest first.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// Dispatch a resolved verb longname to the model action. Returns whether
    /// state changed. The four motion verbs are bound to fixed vim keys; each
    /// maps to that key's **pixel direction**, and [`brightfield_protocol::ProtocolNav::move_dir`]
    /// resolves the direction to a producer/consumer or sibling by the flow — so
    /// `h`/`l` and `j`/`k` always move along the drawn layout.
    ///
    /// Public because it is now the *second* way a verb reaches the model: a
    /// keystroke resolves through [`ProtocolModel::feed_events`], and a control
    /// a pane declares in its [`brightfield_workbench::Subject`] arrives as a
    /// [`Request::Verb`](brightfield_workbench::Request) the shell drains after
    /// the frame. Both land here, so a click and a keystroke cannot drift into
    /// two implementations of one verb.
    ///
    /// `canvas_node` is threaded through from [`ProtocolModel::feed_events`] /
    /// the window's own `apply` for the one verb that reads it today,
    /// `yank-address` — see `ProtocolModel::yank`.
    pub fn dispatch(&mut self, verb: &str, canvas_node: Option<&AssetId>) -> bool {
        self.perform(verb, canvas_node).unwrap_or(false)
    }

    /// Perform `verb`, and answer whether state changed, or `None` for a verb
    /// the model has no arm for. A caller that must tell "nothing changed" from
    /// "not one of mine" reads the difference; [`Self::dispatch`] does not.
    pub fn perform(&mut self, verb: &str, canvas_node: Option<&AssetId>) -> Option<bool> {
        Some(match verb {
            "protocol-producer" => self.move_dir(Dir::Left), // h
            "protocol-consumer" => self.move_dir(Dir::Right), // l
            "protocol-sibling-next" => {
                if self.show_sheet {
                    let moved = self.sheet.cursor_down();
                    if moved {
                        if let Some(name) = self.sheet.selected().map(|r| r.name.clone()) {
                            self.select_step(name);
                            self.request_frame();
                        }
                    }
                    moved
                } else {
                    self.move_dir(Dir::Down) // j
                }
            }
            "protocol-sibling-prev" => {
                if self.show_sheet {
                    let moved = self.sheet.cursor_up();
                    if moved {
                        if let Some(name) = self.sheet.selected().map(|r| r.name.clone()) {
                            self.select_step(name);
                            self.request_frame();
                        }
                    }
                    moved
                } else {
                    self.move_dir(Dir::Up) // k
                }
            }
            "toggle-fold" => self.toggle_fold(),
            "protocol-drill-in" => self.activate_focused(),
            "protocol-drill-out" => self.escape_step(),
            "open-steps-sheet" => {
                // Toggle, so `S` both opens and closes the sheet — pressing it
                // again is the obvious way back to the canvas (`Esc` also
                // closes it via `escape_step`).
                self.show_sheet = !self.show_sheet;
                if self.show_sheet {
                    self.filter_search_focused = false;
                    if let Some(step) = self.picked_step().cloned() {
                        if let Some(pos) = self.sheet.rows().iter().position(|r| r.name == step) {
                            self.sheet.set_cursor(pos);
                        }
                    }
                }
                true
            }
            // The Steps sheet covers the graph, so there is nothing to fit or
            // to flip.
            FIT_GRAPH | FLIP_FLOW if self.show_sheet => false,
            FIT_GRAPH => {
                self.fit_graph = !self.fit_graph;
                // Back at full size the canvas has to find the selection again.
                self.request_frame();
                true
            }
            // The keyboard twin of the title band's "flow: …" control.
            FLIP_FLOW => {
                self.toggle_flow();
                true
            }
            PICK_STEP => self.pick_step(canvas_node),
            "yank-address" => self.yank(canvas_node),
            REMOVE_STEP => self.ask_remove(),
            OPEN_SOURCES_BROWSER => {
                self.browser_ask = true;
                true
            }
            ORGANISE_JOINS => {
                self.organise_ask = true;
                true
            }
            other => self.put_outline_column(put_column_channel(other)?),
        })
    }

    /// `s`: pick the selected asset's producing step, or the earliest-indexed
    /// step reading an external input.
    fn pick_step(&mut self, canvas_node: Option<&AssetId>) -> bool {
        let target = match self.pick.as_ref() {
            Some(super::Pick::Asset(id)) => Some(id.clone()),
            Some(super::Pick::Step(_)) => return false,
            None => canvas_node.cloned(),
        };
        let Some(id) = target else {
            return false;
        };
        let Some(step) = self.step_for_asset(&id) else {
            return false;
        };
        self.select_step(step);
        self.request_frame();
        true
    }

    /// Resolve an asset node to its producing step, or the earliest-indexed
    /// step that reads it when the asset is an external input.
    fn step_for_asset(&self, id: &AssetId) -> Option<StepId> {
        let graph = if self.folded.graph.nodes.contains_key(id) {
            &self.folded.graph
        } else {
            &self.graph_full
        };
        let node = graph.nodes.get(id)?;
        if node.kind != AssetKind::Source {
            if let Some(step) = &node.step {
                return Some(step.clone());
            }
        }
        let first_reader = graph
            .edges
            .iter()
            .filter(|e| e.from == *id)
            .filter_map(|e| {
                e.via
                    .as_ref()
                    .or_else(|| graph.nodes.get(&e.to).and_then(|n| n.step.as_ref()))
            })
            .min_by_key(|step| {
                (
                    graph.seams.get(*step).map_or(usize::MAX, |s| s.index),
                    step.as_str(),
                )
            })
            .cloned();
        first_reader.or_else(|| node.step.clone())
    }

    /// Move the cursor one node in the pressed vim direction (resolved to the
    /// on-screen producer/consumer/sibling by the flow); on a real move, re-sync
    /// the selection from the cursor. Under `Pick::Step`, pick the nearest
    /// participating or layout neighbour in `dir` and return to `Pick::Asset`.
    fn move_dir(&mut self, dir: Dir) -> bool {
        if let Some(step) = self.picked_step().cloned() {
            let parts = self.step_part_nodes(&step);
            let target = self.nearest_asset_from_step(&parts, dir);
            if let Some(next) = target {
                self.nav.focus(&next);
                self.select_on_spine(Some(next));
                self.yank_flash = None;
                self.request_frame();
                return true;
            }
            if let Some(cursor) = self.nav.cursor().cloned() {
                self.select_on_spine(Some(cursor));
                self.yank_flash = None;
                self.request_frame();
                return true;
            }
            return false;
        }
        if self.nav.move_dir(dir) {
            self.select_on_spine(self.nav.cursor().cloned());
            self.yank_flash = None;
            self.request_frame();
            true
        } else {
            false
        }
    }

    /// Pick the nearest asset node to `parts` in direction `dir`, preferring
    /// nodes inside `parts` that sit in `dir`, then any layout node in `dir`,
    /// then the nearest node inside `parts`.
    fn nearest_asset_from_step(&self, parts: &BTreeSet<AssetId>, dir: Dir) -> Option<AssetId> {
        let mut sum_x = 0.0;
        let mut sum_y = 0.0;
        let mut count = 0.0;
        for id in parts {
            if let Some(r) = self.layout.positions.get(id) {
                sum_x += r.x + r.width * 0.5;
                sum_y += r.y + r.height * 0.5;
                count += 1.0;
            }
        }
        if count == 0.0 {
            return parts
                .iter()
                .find(|id| self.folded.graph.nodes.contains_key(*id))
                .cloned();
        }
        let (cx, cy) = (sum_x / count, sum_y / count);
        let in_dir = |dx: f64, dy: f64| match dir {
            Dir::Left => dx < -1e-3,
            Dir::Right => dx > 1e-3,
            Dir::Up => dy < -1e-3,
            Dir::Down => dy > 1e-3,
        };
        let pick_best = |in_parts_only: bool, require_dir: bool| -> Option<AssetId> {
            self.layout
                .positions
                .iter()
                .filter(|(id, _)| {
                    self.folded.graph.nodes.contains_key(*id)
                        && (!in_parts_only || parts.contains(*id))
                })
                .filter_map(|(id, r)| {
                    let dx = (r.x + r.width * 0.5) - cx;
                    let dy = (r.y + r.height * 0.5) - cy;
                    if require_dir && !in_dir(dx, dy) {
                        return None;
                    }
                    let dist = dx * dx + dy * dy;
                    Some((dist, id))
                })
                .min_by(|(da, a), (db, b)| da.total_cmp(db).then_with(|| a.cmp(b)))
                .map(|(_, id)| id.clone())
        };
        pick_best(true, true)
            .or_else(|| pick_best(false, true))
            .or_else(|| pick_best(true, false))
            .or_else(|| pick_best(false, false))
    }

    /// Signal that the selection moved under keyboard control, so the canvas
    /// should bring the newly-selected node back into frame if it has scrolled
    /// out of (or near the edge of) the visible viewport.
    pub(crate) fn request_frame(&mut self) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
    }

    /// A monotonic counter that changes each time a keyboard move re-selects a
    /// node — the canvas compares it against the last node it framed and scrolls
    /// the selection into view when it differs.
    #[must_use]
    pub fn frame_gen(&self) -> u64 {
        self.frame_gen
    }

    /// `Enter` — expand a focused folded tile (`StageTile`, `GroupTile`, or
    /// `Family`) or closed plumbing drawer when the selection is hidden inside
    /// one, or request opening a focused tabular/report node's Grid or Report
    /// view without re-laying-out the graph.
    fn activate_focused(&mut self) -> bool {
        if self.show_sheet || self.picked_step().is_some() {
            return false;
        }
        let Some(id) = self.selected().or_else(|| self.nav.cursor()).cloned() else {
            return false;
        };
        let visible_id = self
            .folded
            .full_to_visible
            .get(&id)
            .cloned()
            .unwrap_or_else(|| id.clone());
        let Some(node) = self.folded.graph.nodes.get(&visible_id) else {
            return false;
        };
        match node.kind {
            AssetKind::StageTile => {
                self.toggle_stage_fold(&visible_id);
                true
            }
            AssetKind::GroupTile => {
                self.toggle_group_fold(&visible_id);
                true
            }
            AssetKind::Family => {
                self.toggle_family_fold(&visible_id);
                true
            }
            _ if visible_id != id && node.plumbing_drawer.is_some() => {
                self.toggle_drawer_fold(&visible_id);
                true
            }
            _ if visible_id != id => false,
            AssetKind::Report => {
                self.open_ask = Some(crate::window::CanvasHolds::Report { node: id });
                true
            }
            kind if kind.is_tabular() && self.has_views() => {
                self.open_ask = Some(crate::window::CanvasHolds::View {
                    node: id,
                    view: NodeView::Grid,
                });
                true
            }
            _ => false,
        }
    }

    /// Ensure `node_id` is visible on the folded graph by opening inner folds
    /// (plumbing drawers and parameterised families) first, then outer folds
    /// (enclosing stage and group bands). Leaves `fold_state` unchanged when
    /// `node_id` is already visible.
    pub fn reveal_node(&mut self, node_id: &str) {
        if self.folded.graph.nodes.contains_key(node_id) {
            return;
        }

        // Layer 1 & 2 first: open any plumbing drawer hiding `node_id`, and any
        // parameterised family whose member steps produce `node_id`.
        let mut inner_changed = false;
        for (anchor, drawer) in &self.folded.classification.drawers {
            if drawer.hidden_nodes.iter().any(|n| n == node_id) {
                inner_changed |= self.fold_state.open_drawers.insert(anchor.clone());
            }
        }
        let node_id_key = node_id.to_string();
        let node_step = self
            .graph_full
            .nodes
            .get(node_id)
            .and_then(|n| n.step.as_deref());
        let earliest = self.graph_full.earliest_producer(&node_id_key);
        for family in brightfield_protocol::families(&self.graph_full) {
            let matches_family = node_step.is_some_and(|s| family.members.iter().any(|m| m == s))
                || earliest.is_some_and(|s| family.members.iter().any(|m| m == s));
            if matches_family {
                inner_changed |= self.fold_state.open_families.insert(family.id);
            }
        }
        if inner_changed {
            self.rebuild_folded();
        }

        // Layer 3: open any StageBand and GroupBand enclosing `node_id` (or its
        // current visible projection) on the refreshed bands.
        let projected = self.folded.full_to_visible.get(node_id).cloned();
        let matches_band_node =
            |n: &AssetId| n == node_id || projected.as_deref().is_some_and(|vis| n == vis);
        let mut outer_changed = false;
        for band in &self.folded.bands {
            if band.node_ids.iter().any(matches_band_node)
                || projected.as_deref() == Some(band.id.as_str())
            {
                outer_changed |= self.fold_state.open_stages.insert(band.id.clone());
            }
            for group in &band.groups {
                if group.node_ids.iter().any(matches_band_node)
                    || projected.as_deref() == Some(group.id.as_str())
                {
                    outer_changed |= self.fold_state.open_stages.insert(band.id.clone());
                    outer_changed |= self.fold_state.open_groups.insert(group.id.clone());
                }
            }
        }
        if outer_changed {
            self.rebuild_folded();
        }
    }

    /// `za` — toggle whichever `StageTile`, `GroupTile`, `Family` tile,
    /// plumbing drawer, CTE-bearing SQL node, open `Family` member, or open
    /// `GroupBand` / `StageBand` member is currently focused, keeping Spine
    /// and Graph in sync through [`Self::fold_state`].
    fn toggle_fold(&mut self) -> bool {
        if self.show_sheet || self.picked_step().is_some() {
            return false;
        }
        let Some(raw_id) = self.selected().or_else(|| self.nav.cursor()).cloned() else {
            return false;
        };
        let id = if self.folded.graph.nodes.contains_key(&raw_id) {
            raw_id
        } else if let Some(vis) = self.folded.full_to_visible.get(&raw_id) {
            vis.clone()
        } else {
            return false;
        };
        let Some(node) = self.folded.graph.nodes.get(&id) else {
            return false;
        };
        let kind = node.kind;
        let step = node.step.clone();

        match kind {
            AssetKind::StageTile => {
                self.toggle_stage_fold(&id);
                return true;
            }
            AssetKind::GroupTile => {
                self.toggle_group_fold(&id);
                return true;
            }
            AssetKind::Family => {
                self.toggle_family_fold(&id);
                return true;
            }
            _ => {}
        }

        if self.folded.classification.drawers.contains_key(&id) {
            if let Some(step_id) = step
                .as_deref()
                .filter(|s| self.fold_state.cte_expanded.contains(*s) || self.step_has_ctes(s))
            {
                // When a plumbing-drawer anchor's own SQL step also has CTEs,
                // cycle `closed -> drawer open -> drawer + CTEs open -> both closed`
                // (`za_on_drawer_anchor_with_ctes_cycles_drawer_then_ctes_then_closes_both`).
                let drawer_open = self.fold_state.open_drawers.contains(&id);
                let cte_open = self.fold_state.cte_expanded.contains(step_id);
                if !drawer_open {
                    self.fold_state.open_drawers.insert(id);
                } else if !cte_open {
                    self.fold_state.cte_expanded.insert(step_id.to_string());
                } else {
                    self.fold_state.open_drawers.remove(&id);
                    self.fold_state.cte_expanded.remove(step_id);
                }
                self.rebuild_folded();
                self.request_frame();
                return true;
            }
            self.toggle_drawer_fold(&id);
            return true;
        }
        if let Some(anchor) =
            self.folded
                .classification
                .drawers
                .iter()
                .find_map(|(anchor, drawer)| {
                    (self.fold_state.open_drawers.contains(anchor)
                        && drawer.hidden_nodes.contains(&id))
                    .then(|| anchor.clone())
                })
        {
            self.toggle_drawer_fold(&anchor);
            return true;
        }

        if let Some(step_id) = step.as_deref() {
            if self.fold_state.cte_expanded.contains(step_id) || self.step_has_ctes(step_id) {
                self.fold_state.toggle_cte(step_id);
                self.rebuild_folded();
                self.request_frame();
                return true;
            }
            if !self.fold_state.open_families.is_empty() {
                if let Some(family) = brightfield_protocol::families(&self.graph_full)
                    .into_iter()
                    .find(|fam| {
                        self.fold_state.open_families.contains(&fam.id)
                            && fam.members.iter().any(|m| m == step_id)
                    })
                {
                    self.toggle_family_fold(&family.id);
                    return true;
                }
            }
        }

        if let Some(group_id) = self.folded.bands.iter().find_map(|band| {
            band.groups.iter().find_map(|group| {
                (self.fold_state.open_groups.contains(&group.id) && group.node_ids.contains(&id))
                    .then(|| group.id.clone())
            })
        }) {
            self.toggle_group_fold(&group_id);
            return true;
        }

        if let Some(stage_id) = self.folded.bands.iter().find_map(|band| {
            (self.fold_state.open_stages.contains(&band.id)
                && !band.node_ids.is_empty()
                && band.node_ids.contains(&id))
            .then(|| band.id.clone())
        }) {
            self.toggle_stage_fold(&stage_id);
            return true;
        }

        false
    }

    /// Whether `step` is a `sql:` step whose SQL text declares at least one
    /// top-level CTE that [`brightfield_protocol::explode_ctes`] expands.
    fn step_has_ctes(&self, step: &str) -> bool {
        let is_sql = self
            .graph_full
            .seams
            .get(step)
            .is_some_and(|seam| matches!(seam.kind, SeamKind::Sql { .. }));
        if !is_sql {
            return false;
        }
        let Some(sql) = self.sql_sources.get(step) else {
            return false;
        };
        let single = BTreeMap::from([(step.to_string(), sql.clone())]);
        let exploded = brightfield_protocol::explode_ctes(&self.graph_full, &single);
        exploded.nodes.len() > self.graph_full.nodes.len()
    }

    /// `y` — request the selected asset's dotted address be yanked (the shell
    /// performs the actual clipboard write) and flash a confirmation.
    ///
    /// **A verb that needs a subject.** `self.selected` is `None` on a fresh
    /// data-file open by design — [`ProtocolModel::new`] — but the canvas
    /// already holds a view of the table the file became, held by
    /// `yanking_a_fresh_open_falls_back_to_the_tables_address`. `canvas_node`
    /// is that fallback, so a caller that reaches this method with no
    /// explicit selection still gets the address of what is on screen rather
    /// than a refusal. **This method does not decide when `y` reaches it.**
    /// [`ProtocolModel::feed_events`] runs while the graph is the thing on
    /// the canvas and no overlay is open. A data-file window does not feed this
    /// keystroke to the model today, so the fallback above answers for a caller
    /// that does reach this method rather than promising that every window's `y`
    /// does.
    fn yank(&mut self, canvas_node: Option<&AssetId>) -> bool {
        let target = match self.pick.as_ref() {
            Some(super::Pick::Step(_)) => return false,
            Some(super::Pick::Asset(id)) => Some(id.clone()),
            None => canvas_node.cloned(),
        };
        if let Some(id) = target {
            self.yank_request = Some(id.clone());
            self.yank_flash = Some(id);
            true
        } else {
            false
        }
    }

    /// Recompute the layout for the current folded graph + flow, sync spatial
    /// nav geometry, and bump `layout_gen` so the raster cache invalidates.
    pub(super) fn recompute_layout(&mut self) {
        let cfg = Self::layout_config(&self.folded.graph, self.table.as_ref(), self.flow);
        let laid = brightfield_protocol::layout(&self.folded.graph, &cfg);
        self.layout = laid;
        self.layout_gen = self.layout_gen.wrapping_add(1);
        self.layout_key = (self.layout_gen, self.flow);
        self.sync_nav_geometry();
    }

    /// The `(layout_gen, flow)` view state — the fold + flow half of the cache key.
    #[must_use]
    pub(super) fn layout_key(&self) -> (u64, Flow) {
        self.layout_key
    }

    /// A monotonic counter that changes on every re-layout.
    #[must_use]
    pub(super) fn layout_gen(&self) -> u64 {
        self.layout_gen
    }

    /// A monotonic counter that changes whenever [`Self::filter_matches`] changes.
    #[must_use]
    pub(super) fn filter_gen(&self) -> u64 {
        self.filter_gen
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use brightfield_protocol::graph::{AssetId, AssetKind};
    use brightfield_protocol::layout::Flow;

    use super::super::load::{load_protocol_offline, load_protocol_str};
    use super::super::tests::{model, EDGAR};
    use super::super::ProtocolModel;
    use super::{protocol_key_table, FIT_GRAPH, OPEN_SOURCES_BROWSER, ORGANISE_JOINS};

    /// A verb the model has no arm for is not one of its own, which `perform`
    /// tells from one of its own that left the model as it was.
    #[test]
    fn perform_answers_none_for_a_verb_it_has_no_arm_for() {
        let mut m = model();
        assert_eq!(m.perform("zoom-in", None), None);
        assert_eq!(m.perform("no-such-verb", None), None);
        assert!(m.perform("open-steps-sheet", None).is_some());
        // No column under the Outline's cursor: the model's own verb, and
        // nothing put.
        assert_eq!(m.perform("put-column-on-x", None), Some(false));
        assert!(!m.dispatch("zoom-in", None));
        assert!(
            m.take_keys_answered().is_empty(),
            "a verb performed by a call is not one a key performed"
        );
    }

    /// The key table is sourced from the registry and covers the Protocol verbs.
    #[test]
    fn key_table_covers_protocol_grammar() {
        let t = protocol_key_table();
        assert_eq!(t.get("h").copied(), Some("protocol-producer"));
        assert_eq!(t.get("l").copied(), Some("protocol-consumer"));
        assert_eq!(t.get("j").copied(), Some("protocol-sibling-next"));
        assert_eq!(t.get("k").copied(), Some("protocol-sibling-prev"));
        assert_eq!(t.get("z a").copied(), Some("toggle-fold"));
        assert_eq!(t.get("enter").copied(), Some("protocol-drill-in"));
        assert_eq!(t.get("escape").copied(), Some("protocol-drill-out"));
        assert_eq!(t.get("shift-s").copied(), Some("open-steps-sheet"));
        assert_eq!(t.get("y").copied(), Some("yank-address"));
        assert_eq!(t.get("shift-a").copied(), Some(OPEN_SOURCES_BROWSER));
        assert_eq!(t.get("o").copied(), Some(ORGANISE_JOINS));
    }

    #[test]
    fn o_from_the_graph_or_the_spine_asks_to_organise_the_joins() {
        let mut m = model();
        assert!(m.feed_events(&[key(egui::Key::O)], None));
        assert!(m.take_organise_ask());
        assert!(m.feed_column_chord(egui::Key::O, egui::Modifiers::NONE));
        assert!(m.take_organise_ask());
        // A modifier held leaves it to the window, as Cmd+O opens a file.
        assert!(!m.feed_column_chord(egui::Key::O, egui::Modifiers::COMMAND));
        assert!(!m.feed_events(&[key_shift(egui::Key::O)], None));
        assert!(!m.take_organise_ask());
    }

    #[test]
    fn organise_joins_raises_the_ask_once() {
        let mut m = model();
        assert!(m.dispatch(ORGANISE_JOINS, None));
        assert!(m.take_organise_ask());
        assert!(!m.take_organise_ask());
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn key_shift(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                shift: true,
                ..Default::default()
            },
        }
    }

    /// The centre of a node's rendered rect in the model's current layout — the
    /// on-screen geometry a spatial move is asserted against.
    fn centre(m: &ProtocolModel, id: &AssetId) -> (f64, f64) {
        let r = &m.layout().positions[id];
        (r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    /// An edgar_gleif model at a chosen reading flow.
    fn model_flow(flow: Flow) -> ProtocolModel {
        ProtocolModel::new(
            load_protocol_offline(EDGAR).expect("load edgar_gleif"),
            flow,
        )
    }

    /// An edgar_gleif model with its stage and group bands opened (leaving the
    /// ncen parameterised family and SQL CTEs collapsed), so multi-column
    /// sibling rows, the family tile, and `sec_entities` are visible on screen.
    fn model_stages_open(flow: Flow) -> ProtocolModel {
        let mut m = model_flow(flow);
        let stage_ids: Vec<String> = m.folded.bands.iter().map(|b| b.id.clone()).collect();
        for id in stage_ids {
            if !m.fold_state.open_stages.contains(&id) {
                m.toggle_stage_fold(&id);
            }
        }
        let group_ids: Vec<String> = m
            .folded
            .bands
            .iter()
            .flat_map(|b| b.groups.iter().map(|g| g.id.clone()))
            .collect();
        for id in group_ids {
            if !m.fold_state.open_groups.contains(&id) {
                m.toggle_group_fold(&id);
            }
        }
        m
    }

    /// Vertical flow: `j`/`k` run the producer/consumer axis and `h`/`l` step
    /// siblings — each landing on a node whose rendered centre is strictly in
    /// the pressed screen direction.
    #[test]
    fn vertical_keys_move_in_the_pressed_screen_direction() {
        let mut m = model_stages_open(Flow::Vertical);
        assert_eq!(m.flow(), Flow::Vertical);
        // Pick a node that sits between two horizontal siblings on the top row.
        let family = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("family tile");
        m.select_id(family.clone());
        let start = family;
        let sy = centre(&m, &start).1;

        // j = down: the new selection sits strictly BELOW the start (a consumer).
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j moved down the flow"
        );
        let down = m.selected().cloned().unwrap();
        assert_ne!(down, start, "the selection advanced");
        assert!(
            centre(&m, &down).1 > sy + 0.5,
            "j landed strictly below: {down}"
        );
        assert_eq!(
            m.outline().iter().filter(|r| r.selected).count(),
            1,
            "one row marked"
        );

        // k = up from the top row: a wall (nothing above), else strictly above.
        let mut m = model_stages_open(Flow::Vertical);
        m.select_id(start.clone());
        if m.feed_events(&[key(egui::Key::K)], None) {
            let up = m.selected().cloned().unwrap();
            assert!(
                centre(&m, &up).1 < sy - 0.5,
                "k landed strictly above: {up}"
            );
        }

        // `h` and `l` start from a node with a sibling on each side of its row,
        // so each key has somewhere to go and must move.
        let m = model_stages_open(Flow::Vertical);
        let same_row = |a: &AssetId, b: &AssetId| (centre(&m, a).1 - centre(&m, b).1).abs() < 0.5;
        let ids: Vec<AssetId> = m.displayed_graph().nodes.keys().cloned().collect();
        let middle = ids
            .iter()
            .find(|id| {
                let x = centre(&m, id).0;
                let beside = |right: bool| {
                    ids.iter().any(|other| {
                        same_row(id, other)
                            && if right {
                                centre(&m, other).0 > x + 0.5
                            } else {
                                centre(&m, other).0 < x - 0.5
                            }
                    })
                };
                beside(false) && beside(true)
            })
            .cloned()
            .expect("a node with a sibling on each side");
        let mx = centre(&m, &middle).0;

        // l = right: a same-row sibling strictly to the RIGHT.
        let mut m = model_stages_open(Flow::Vertical);
        m.select_id(middle.clone());
        assert!(m.feed_events(&[key(egui::Key::L)], None), "l moved");
        let right = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &right).0 > mx + 0.5,
            "l landed strictly right: {right}"
        );

        // h = left: a same-row sibling strictly to the LEFT.
        let mut m = model_stages_open(Flow::Vertical);
        m.select_id(middle);
        assert!(m.feed_events(&[key(egui::Key::H)], None), "h moved");
        let left = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &left).0 < mx - 0.5,
            "h landed strictly left: {left}"
        );
    }

    /// Horizontal flow rotates the axes: `l`/`h` become producer/consumer and
    /// `j`/`k` step siblings.
    #[test]
    fn horizontal_keys_rotate_with_the_flow() {
        let mut m = model_stages_open(Flow::Horizontal);
        assert_eq!(m.flow(), Flow::Horizontal);
        let family = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("family tile");
        m.select_id(family.clone());
        let (sx, sy) = centre(&m, &family);

        // l = right: a consumer down the flow, strictly to the RIGHT.
        assert!(
            m.feed_events(&[key(egui::Key::L)], None),
            "l consumed down the flow"
        );
        let right = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &right).0 > sx + 0.5,
            "l landed strictly right: {right}"
        );

        // j = down or k = up: a sibling across the flow.
        let mut m = model_stages_open(Flow::Horizontal);
        m.select_id(family);
        let moved_down = m.feed_events(&[key(egui::Key::J)], None);
        if moved_down {
            let down = m.selected().cloned().unwrap();
            assert!(
                centre(&m, &down).1 > sy + 0.5,
                "j landed strictly below: {down}"
            );
        } else {
            assert!(
                m.feed_events(&[key(egui::Key::K)], None),
                "family has at least one vertical sibling"
            );
            let up = m.selected().cloned().unwrap();
            assert!(
                centre(&m, &up).1 < sy - 0.5,
                "k landed strictly above: {up}"
            );
        }
    }

    /// `S` opens the steps sheet; `Esc` closes it.
    #[test]
    fn shift_s_opens_sheet_esc_closes() {
        let mut m = model();
        assert!(!m.show_sheet());
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(m.show_sheet(), "S opened the steps sheet");
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(!m.show_sheet(), "S again toggled the steps sheet closed");
        m.feed_events(&[key_shift(egui::Key::S)], None);
        m.feed_events(&[key(egui::Key::Escape)], None);
        assert!(!m.show_sheet(), "Esc closed the steps sheet");
        m.feed_events(&[key_shift(egui::Key::S)], None);
        m.feed_events(&[key(egui::Key::Backspace)], None);
        assert!(!m.show_sheet(), "Backspace closed the steps sheet");
    }

    /// `za` on the family re-lays-out: the displayed graph and the layout both
    /// change (collapsed tile ⇄ expanded members). Sending `z` then `a`.
    #[test]
    fn za_chord_folds_and_relayouts() {
        let mut m = model_stages_open(Flow::Vertical);
        let family = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("family");
        m.select_id(family);
        assert!(!m.is_expanded());
        let before_nodes = m.layout().positions.len();
        let before_key = m.layout_key();

        // The chord: z then a.
        m.feed_events(&[key(egui::Key::Z)], None);
        let changed = m.feed_events(&[key(egui::Key::A)], None);
        assert!(changed, "za toggled the fold");
        assert!(m.is_expanded(), "the family is now expanded");
        assert_ne!(m.layout_key(), before_key, "the layout cache key changed");
        assert!(
            m.layout().positions.len() > before_nodes,
            "the expanded raster has more nodes ({} > {})",
            m.layout().positions.len(),
            before_nodes
        );

        // za again on the projected member collapses back to the family tile.
        m.feed_events(&[key(egui::Key::Z)], None);
        m.feed_events(&[key(egui::Key::A)], None);
        assert!(!m.is_expanded(), "za again folded the family");
        assert_eq!(m.layout().positions.len(), before_nodes, "back to the tile");
    }

    /// The crosswalk's one relation with CTEs behind it: `sec_entities.sql`.
    const SQL_PRODUCED: &str = "asset.edgar_gleif.sec_entities";

    /// The two CTEs that statement declares, in id order.
    const STEP_CTES: [&str; 2] = [
        "cte.edgar_gleif.sec_entities#ck",
        "cte.edgar_gleif.sec_entities#tk",
    ];

    /// A node no `sql:` step produced: `fetch_edgar` is an `op:` step.
    const OP_PRODUCED: &str = "file.edgar_gleif.build/edgar.parquet";

    fn node_ids(m: &ProtocolModel) -> BTreeSet<AssetId> {
        m.displayed_graph().nodes.keys().cloned().collect()
    }

    /// Send the `z` then `a` of the chord, returning whether the second press
    /// changed anything.
    fn za(m: &mut ProtocolModel) -> bool {
        m.feed_events(&[key(egui::Key::Z)], None);
        m.feed_events(&[key(egui::Key::A)], None)
    }

    /// `za` with the cursor on a SQL-produced relation draws that statement's
    /// CTEs and re-lays-out; pressing `za` again collapses them back.
    #[test]
    fn za_on_a_sql_produced_node_draws_and_collapses_that_steps_ctes() {
        let mut m = model_stages_open(Flow::Vertical);
        m.select_id(SQL_PRODUCED.to_string());
        assert!(!m.is_cte_expanded(), "the fold opens closed");

        let before = node_ids(&m);
        let before_edges = m.displayed_graph().edges.len();
        let before_gen = m.layout_gen();

        assert!(za(&mut m), "za opened the CTE fold");
        assert!(m.is_cte_expanded());

        let after = node_ids(&m);
        let added: Vec<&str> = after.difference(&before).map(String::as_str).collect();
        assert_eq!(added, STEP_CTES, "exactly the CTEs of that one statement");
        let removed: Vec<&str> = before.difference(&after).map(String::as_str).collect();
        assert!(
            removed.is_empty(),
            "the fold takes nothing away: {removed:?}"
        );
        assert_eq!(
            m.displayed_graph().edges.len() as i64 - before_edges as i64,
            2
        );
        assert_ne!(m.layout_gen(), before_gen, "a re-layout was forced");
        assert!(
            m.layout().positions.contains_key(STEP_CTES[0])
                && m.layout().positions.contains_key(STEP_CTES[1])
        );

        assert!(za(&mut m), "closed");
        assert!(!m.is_cte_expanded());
        assert_eq!(node_ids(&m), before);
    }

    /// `za` on an op-produced node inside an open group folds that enclosing
    /// group without expanding CTEs or families (`za_on_an_op_node_in_open_group_folds_that_group`).
    #[test]
    fn za_on_an_op_node_in_open_group_folds_that_group() {
        let mut m = model_stages_open(Flow::Vertical);
        m.select_id(OP_PRODUCED.to_string());
        let enclosing_group = m
            .folded
            .bands
            .iter()
            .flat_map(|b| &b.groups)
            .find(|g| g.node_ids.iter().any(|n| n == OP_PRODUCED))
            .expect("op node belongs to an authored group")
            .id
            .clone();
        assert!(m.fold_state.open_groups.contains(&enclosing_group));

        assert!(za(&mut m), "za folded the enclosing open group");
        assert!(!m.is_cte_expanded(), "CTE fold stayed closed");
        assert!(!m.is_expanded(), "family fold stayed closed");
        assert!(
            !m.fold_state.open_groups.contains(&enclosing_group),
            "enclosing group is now folded"
        );
        assert!(
            m.displayed_graph().nodes.contains_key(&enclosing_group),
            "GroupTile is visible after folding"
        );
        assert_eq!(
            m.selected().map(String::as_str),
            Some(enclosing_group.as_str())
        );
    }

    /// `Enter` and `za` are no-ops while `Pick::Step` is active, rather than
    /// acting on a stale asset cursor (`enter_and_za_are_no_ops_under_step_pick`).
    #[test]
    fn enter_and_za_are_no_ops_under_step_pick() {
        let mut m = model();
        let stage_tile = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::StageTile)
            .map(|(id, _)| id.clone())
            .expect("resting StageTile");
        m.select_id(stage_tile.clone());
        let step_id = m
            .graph_full
            .seams
            .keys()
            .next()
            .expect("at least one seam")
            .clone();
        m.select_step(step_id);
        assert!(m.picked_step().is_some());

        let before_gen = m.layout_gen();
        let before_open = m.fold_state.open_stages.clone();
        assert!(
            !m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter must not expand the stale cursor tile while Pick::Step holds focus"
        );
        assert!(
            !za(&mut m),
            "za must not toggle the stale cursor tile while Pick::Step holds focus"
        );
        assert_eq!(m.fold_state.open_stages, before_open);
        assert_eq!(m.layout_gen(), before_gen);
        assert!(m.take_open_ask().is_none());
    }

    /// `za` expands a `StageTile` and re-folds it from a focused member back
    /// to the starting tile, and does the same round-trip on a `GroupTile`
    /// (`za_round_trips_stage_and_group_tiles`).
    #[test]
    fn za_round_trips_stage_and_group_tiles() {
        let mut m = model();

        // Pick an ungrouped stage band (for example Model or Publish), fold it
        // to a StageTile if it starts open at rest, then verify `za` expands
        // the StageTile onto a member and `za` again re-folds back to the tile.
        let ungrouped_stage = m
            .folded
            .bands
            .iter()
            .find(|b| b.groups.is_empty() && !b.node_ids.is_empty())
            .expect("at least one ungrouped stage band")
            .id
            .clone();
        if m.fold_state.open_stages.contains(&ungrouped_stage) {
            m.toggle_stage_fold(&ungrouped_stage);
        }
        assert!(
            m.displayed_graph().nodes.contains_key(&ungrouped_stage),
            "StageTile is visible while folded"
        );
        m.select_id(ungrouped_stage.clone());
        assert!(za(&mut m), "za expanded StageTile");
        assert!(m.fold_state.open_stages.contains(&ungrouped_stage));
        assert_ne!(
            m.selected().map(String::as_str),
            Some(ungrouped_stage.as_str()),
            "expanding StageTile projected focus onto a member"
        );
        // Ensure focused member has neither plumbing drawer nor SQL CTEs so
        // `za` exercises the enclosing StageBand re-fold branch.
        if let Some(member) =
            m.folded
                .bands
                .iter()
                .find(|b| b.id == ungrouped_stage)
                .and_then(|b| {
                    b.node_ids.iter().find(|nid| {
                        !m.folded.classification.drawers.contains_key(*nid)
                            && m.displayed_graph().nodes.get(*nid).is_some_and(|n| {
                                n.step.as_deref().is_none_or(|s| !m.step_has_ctes(s))
                            })
                    })
                })
                .cloned()
        {
            m.select_id(member);
        }
        assert!(za(&mut m), "za on focused member re-folded StageBand");
        assert!(!m.fold_state.open_stages.contains(&ungrouped_stage));
        assert_eq!(
            m.selected().map(String::as_str),
            Some(ungrouped_stage.as_str()),
            "re-folding restored focus onto the starting StageTile"
        );

        // Now open a grouped stage and round-trip one of its GroupTiles.
        let (grouped_stage, group_id) = m
            .folded
            .bands
            .iter()
            .find_map(|b| b.groups.first().map(|g| (b.id.clone(), g.id.clone())))
            .expect("at least one grouped stage band");
        m.toggle_stage_fold(&grouped_stage);
        assert!(
            m.displayed_graph().nodes.contains_key(&group_id),
            "GroupTile is visible once enclosing stage opens"
        );
        m.select_id(group_id.clone());
        assert!(za(&mut m), "za expanded GroupTile");
        assert!(m.fold_state.open_groups.contains(&group_id));
        assert_ne!(
            m.selected().map(String::as_str),
            Some(group_id.as_str()),
            "expanding GroupTile projected focus onto a member"
        );
        // Ensure focused member does not have SQL CTEs before testing group re-fold.
        if let Some(member) = m
            .folded
            .bands
            .iter()
            .flat_map(|b| &b.groups)
            .find(|g| g.id == group_id)
            .and_then(|g| {
                g.node_ids.iter().find(|nid| {
                    m.displayed_graph()
                        .nodes
                        .get(*nid)
                        .is_some_and(|n| n.step.as_deref().is_none_or(|s| !m.step_has_ctes(s)))
                })
            })
            .cloned()
        {
            m.select_id(member);
        }
        assert!(za(&mut m), "za on focused member re-folded GroupBand");
        assert!(!m.fold_state.open_groups.contains(&group_id));
        assert_eq!(
            m.selected().map(String::as_str),
            Some(group_id.as_str()),
            "re-folding restored focus onto the starting GroupTile"
        );
    }

    /// `boot_layout` / `resting_folded_graph` and `ProtocolModel::new` derive
    /// the same resting folded graph and layout extent for an own-files
    /// Protocol folder when `inputs.source_steps` is empty and must fall back
    /// to `.sources.json` via `ProtocolInputs::effective_source_steps`
    /// (`boot_layout_matches_live_model_source_steps`).
    #[test]
    fn boot_layout_matches_live_model_source_steps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let models = dir.path().join("models");
        std::fs::create_dir_all(&models).expect("models dir");
        std::fs::write(
            models.join("01_load_orders.sql"),
            "CREATE OR REPLACE TABLE raw_orders AS SELECT 1 AS id, 10 AS customer_id;\n",
        )
        .expect("write load_orders");
        std::fs::write(
            models.join("02_silver_orders.sql"),
            "CREATE OR REPLACE TABLE orders AS SELECT id, customer_id FROM raw_orders;\n",
        )
        .expect("write silver_orders");
        std::fs::write(
            models.join("01_load_customers.sql"),
            "CREATE OR REPLACE TABLE raw_customers AS SELECT 10 AS id, 'Acme' AS name;\n",
        )
        .expect("write load_customers");
        std::fs::write(
            models.join("02_silver_customers.sql"),
            "CREATE OR REPLACE TABLE customers AS SELECT id, name FROM raw_customers;\n",
        )
        .expect("write silver_customers");
        std::fs::write(
            models.join("03_order_summary.sql"),
            "CREATE OR REPLACE TABLE order_summary AS SELECT o.id, c.name FROM orders o JOIN customers c ON o.customer_id = c.id;\n",
        )
        .expect("write order_summary");
        std::fs::write(
            dir.path().join("arcform.yaml"),
            concat!(
                "name: own_files_parity\n",
                "engine: duckdb\n",
                "steps:\n",
                "  - name: load_orders\n    sql: models/01_load_orders.sql\n",
                "  - name: silver_orders\n    sql: models/02_silver_orders.sql\n",
                "  - name: load_customers\n    sql: models/01_load_customers.sql\n",
                "  - name: silver_customers\n    sql: models/02_silver_customers.sql\n",
                "  - name: order_summary\n    sql: models/03_order_summary.sql\n",
            ),
        )
        .expect("write arcform.yaml");
        let canonical = dir
            .path()
            .canonicalize()
            .unwrap_or_else(|_| dir.path().to_path_buf());
        let sources_json = serde_json::json!({
            "dir": canonical.to_string_lossy(),
            "tables": [
                { "name": "orders", "file": "orders.csv", "part": null, "schema": null, "reader": "csv" },
                { "name": "customers", "file": "customers.csv", "part": null, "schema": null, "reader": "csv" }
            ],
            "skipped": []
        });
        std::fs::write(
            dir.path().join(".sources.json"),
            serde_json::to_string_pretty(&sources_json).expect("serialize sources"),
        )
        .expect("write .sources.json");

        let spec = dir.path().join("arcform.yaml");
        let mut inputs =
            load_protocol_offline(&spec.to_string_lossy()).expect("load own-files protocol");
        inputs.source_steps.clear();
        let effective = inputs.effective_source_steps();
        assert!(
            !effective.is_empty(),
            "own-files folder must derive non-empty source_steps from .sources.json"
        );
        assert!(effective.contains("load_orders"));
        assert!(effective.contains("silver_orders"));
        assert!(effective.contains("load_customers"));
        assert!(effective.contains("silver_customers"));

        let boot_folded = inputs.resting_folded_graph();
        let boot = ProtocolModel::boot_layout(&inputs, Flow::Horizontal);
        let (bw, bh) = ProtocolModel::boot_extent(&inputs, Flow::Horizontal);
        let live = ProtocolModel::new(inputs, Flow::Horizontal);
        assert_eq!(
            boot_folded.graph.nodes.keys().collect::<Vec<_>>(),
            live.displayed_graph().nodes.keys().collect::<Vec<_>>(),
            "boot resting fold and live ProtocolModel::new must expose the same nodes"
        );
        assert_eq!(boot.positions.len(), live.layout().positions.len());
        assert!((boot.width - live.layout().width).abs() < 0.01);
        assert!((boot.height - live.layout().height).abs() < 0.01);
        assert!((bw - live.layout().width).abs() < 0.01);
        assert!((bh - live.layout().height).abs() < 0.01);
    }

    /// The boot canvas draws no CTE nodes at rest.
    #[test]
    fn the_boot_canvas_draws_no_cte_nodes() {
        let m = model();
        assert!(!m.is_cte_expanded());
        assert!(!m.is_expanded());
        let boot: Vec<&AssetId> = m
            .displayed_graph()
            .nodes
            .keys()
            .filter(|id| id.starts_with("cte."))
            .collect();
        assert!(boot.is_empty(), "the boot canvas is CTE-free: {boot:?}");
        assert!(
            !m.layout().positions.keys().any(|id| id.starts_with("cte.")),
            "nothing exploded is laid out either"
        );
    }

    /// The flow toggle transposes the layout: vertical bounds the canvas's width
    /// strictly below the horizontal render's, and horizontal is wider than tall.
    #[test]
    fn flow_toggle_transposes_layout() {
        let mut m = model();
        assert_eq!(m.flow(), Flow::Vertical);
        let (vw, vh) = (m.layout().width, m.layout().height);
        m.toggle_flow();
        assert_eq!(m.flow(), Flow::Horizontal);
        let (hw, hh) = (m.layout().width, m.layout().height);
        assert!(hw > hh, "horizontal is wider than tall: {hw}x{hh}");
        assert!(
            vw < hw,
            "vertical does not bound the width below horizontal's: \
             {vw}x{vh} against {hw}x{hh}"
        );
        assert!(
            vh > hh,
            "the transpose did not move extent onto the scroll axis: \
             {vw}x{vh} against {hw}x{hh}"
        );
    }

    /// `t` transposes the reading axis — the keyboard twin of the flow-toggle
    /// click control — and re-seeds the layout each way.
    #[test]
    fn t_key_transposes_the_flow() {
        let mut m = model();
        assert_eq!(m.flow(), Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::T)], None),
            "t flipped the axis"
        );
        assert_eq!(m.flow(), Flow::Horizontal);
        assert!(m.feed_events(&[key(egui::Key::T)], None), "t flipped back");
        assert_eq!(m.flow(), Flow::Vertical);
    }

    /// Backspace unwinds like Escape (filters, then steps sheet).
    #[test]
    fn backspace_unwinds_like_esc() {
        let mut m = model();
        m.set_filter_query("gleif".to_string());
        assert!(m.has_active_filter());
        assert!(
            m.feed_events(&[key(egui::Key::Backspace)], None),
            "Backspace cleared active filter"
        );
        assert!(!m.has_active_filter());
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(m.show_sheet());
        assert!(
            m.feed_events(&[key(egui::Key::Backspace)], None),
            "Backspace closed the sheet"
        );
        assert!(!m.show_sheet());
    }

    /// A keyboard move bumps the reframe cue so the canvas keeps the freshly
    /// selected node in view.
    #[test]
    fn keyboard_move_requests_a_reframe() {
        let mut m = model_flow(Flow::Vertical);
        let before = m.frame_gen();
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j moved the selection"
        );
        assert!(
            m.frame_gen() > before,
            "a keyboard move asks the canvas to reframe"
        );
    }

    /// `y` requests a yank of the selected dotted address (never a screen
    /// position) and flashes it.
    #[test]
    fn yank_requests_the_dotted_address() {
        let mut m = model();
        let sel = m.selected().cloned().expect("a boot selection");
        m.feed_events(&[key(egui::Key::Y)], None);
        assert_eq!(m.take_yank_request(), Some(sel.clone()));
        assert_eq!(m.yank_flash(), Some(&sel));
    }

    #[test]
    fn za_toggles_stage_group_family_drawer_and_cte_and_syncs_spine_and_graph() {
        use brightfield_protocol::stage::ResolvedStage;

        // 1) StageTile -> GroupTile -> Family + multi-CTE SQL node on edgar_gleif.
        let mut m = model();
        let acquire_stage = m
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        assert!(m.displayed_graph().nodes.contains_key(&acquire_stage));
        m.select_id(acquire_stage.clone());
        assert!(za(&mut m), "za expands focused StageTile");
        assert!(m.fold_state.open_stages.contains(&acquire_stage));
        assert!(!m.displayed_graph().nodes.contains_key(&acquire_stage));
        assert!(
            m.spine().iter().any(|r| {
                r.role == crate::protocol::SpineRole::StageHeader
                    && r.id.as_deref() == Some(acquire_stage.as_str())
                    && r.fold.as_ref().is_some_and(|f| !f.folded)
            }),
            "Spine StageHeader stays synced (unfolded) after StageTile expansion"
        );

        let ncen_group = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::GroupTile && n.label == "sec_ncen")
            .map(|(id, _)| id.clone())
            .expect("sec_ncen GroupTile visible inside expanded Acquire");
        m.select_id(ncen_group.clone());
        assert!(za(&mut m), "za expands focused GroupTile");
        assert!(m.fold_state.open_groups.contains(&ncen_group));
        assert!(!m.displayed_graph().nodes.contains_key(&ncen_group));

        let family_tile = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("Family tile visible inside expanded sec_ncen group");
        m.select_id(family_tile.clone());
        assert!(za(&mut m), "za expands focused Family tile");
        assert!(m.fold_state.open_families.contains(&family_tile));
        assert!(!m.displayed_graph().nodes.contains_key(&family_tile));
        assert!(
            m.spine()
                .iter()
                .any(|r| r.step_id().is_some_and(|s| s.starts_with("fetch_ncen_"))),
            "Spine lists expanded family members in lockstep with Graph"
        );

        let shape_stage = m
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Shape)
            .expect("Shape band")
            .id
            .clone();
        m.toggle_stage_fold(&shape_stage);
        let sec_group = m
            .displayed_graph()
            .nodes
            .iter()
            .find(|(id, n)| {
                n.kind == AssetKind::GroupTile
                    && n.label == "sec_entities"
                    && id.contains(&shape_stage)
            })
            .map(|(id, _)| id.clone())
            .expect("sec_entities GroupTile inside Shape");
        m.toggle_group_fold(&sec_group);
        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "za expands multi-CTE SQL node");
        assert!(m.fold_state.cte_expanded.contains("build_sec_entities"));
        assert!(m.displayed_graph().nodes.contains_key(STEP_CTES[0]));
        assert!(za(&mut m), "second za collapses multi-CTE SQL node");
        assert!(!m.fold_state.cte_expanded.contains("build_sec_entities"));
        assert!(!m.displayed_graph().nodes.contains_key(STEP_CTES[0]));

        // 2) GroupTile + plumbing drawer anchor on a synthetic manifest.
        let yaml = r"
name: drawers_groups
steps:
  - name: load_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: failed_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/failed_orders.sql
  - name: s1
    stage: shape
    group: prep
    sql: models/s1.sql
  - name: s2
    stage: shape
    group: prep
    sql: models/s2.sql
";
        let models = [
            (
                "models/load_orders.sql",
                "CREATE TABLE raw_orders AS SELECT * FROM read_csv('data/orders.csv');",
            ),
            (
                "models/silver_orders.sql",
                "CREATE TABLE orders AS SELECT * FROM raw_orders;",
            ),
            (
                "models/failed_orders.sql",
                "CREATE TABLE orders__failed AS SELECT * FROM raw_orders WHERE false;",
            ),
            ("models/s1.sql", "CREATE TABLE t1 AS SELECT * FROM orders;"),
            ("models/s2.sql", "CREATE TABLE t2 AS SELECT * FROM t1;"),
        ];
        let inputs = load_protocol_str(yaml, &models).expect("load drawers_groups");
        let mut g = ProtocolModel::new(inputs, Flow::Vertical);
        let orders = "asset.drawers_groups.orders".to_string();
        assert!(
            g.displayed_graph().nodes[&orders].plumbing_drawer.is_some(),
            "ingest drawer starts collapsed"
        );
        g.select_id(orders.clone());
        assert!(za(&mut g), "za expands plumbing drawer on anchor");
        assert!(g.fold_state.open_drawers.contains(&orders));
        assert!(g.displayed_graph().nodes[&orders].plumbing_drawer.is_none());
        assert!(g
            .displayed_graph()
            .nodes
            .contains_key("asset.drawers_groups.raw_orders"));
        assert!(za(&mut g), "second za collapses plumbing drawer on anchor");
        assert!(!g.fold_state.open_drawers.contains(&orders));
        assert!(g.displayed_graph().nodes[&orders].plumbing_drawer.is_some());

        // Collapse the `prep` group and expand it with `za`.
        let prep_group = g
            .folded
            .bands
            .iter()
            .flat_map(|b| &b.groups)
            .find(|grp| grp.name == "prep")
            .expect("prep group")
            .id
            .clone();
        g.toggle_group_fold(&prep_group);
        assert!(g.displayed_graph().nodes.contains_key(&prep_group));
        g.select_id(prep_group.clone());
        assert!(za(&mut g), "za expands focused GroupTile");
        assert!(g.fold_state.open_groups.contains(&prep_group));
        assert!(!g.displayed_graph().nodes.contains_key(&prep_group));
    }

    #[test]
    fn enter_expands_folded_tile_or_opens_tabular_or_report_without_scope_relayout() {
        use brightfield_protocol::stage::ResolvedStage;

        let mut m = model();
        let acquire_stage = m
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        m.select_id(acquire_stage.clone());
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter expands focused folded StageTile"
        );
        assert!(m.fold_state.open_stages.contains(&acquire_stage));
        assert!(m.take_open_ask().is_none());

        // On a viewable tabular node, Enter requests opening its Grid with no re-layout.
        m.set_offers_views(true);
        let table_id = "asset.edgar_gleif.crosswalk_edges".to_string();
        assert!(m.displayed_graph().nodes.contains_key(&table_id));
        m.select_id(table_id.clone());
        let gen_before = m.layout_gen();
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter requests opening Grid for tabular node"
        );
        assert_eq!(
            m.layout_gen(),
            gen_before,
            "Enter on a table does not re-layout"
        );
        assert_eq!(
            m.take_open_ask(),
            Some(crate::window::CanvasHolds::View {
                node: table_id,
                view: crate::protocol::NodeView::Grid,
            })
        );
    }

    #[test]
    fn escape_unwinds_strictly_search_then_filters_then_sheet_then_outer() {
        use brightfield_protocol::filter::LineageDirection;
        use brightfield_protocol::stage::ResolvedStage;

        let mut m = model();
        m.set_filter_query("ncen".to_string());
        m.set_filter_stage(Some(ResolvedStage::Model));
        m.set_lineage_focus(
            Some("asset.edgar_gleif.crosswalk_edges".to_string()),
            Some(LineageDirection::Upstream),
        );
        m.filter_search_focused = true;

        // Step 1: blur and clear search input while keeping chips and lineage.
        assert!(m.escape_step());
        assert!(!m.filter_search_focused);
        assert!(m.filter.query.is_empty());
        assert_eq!(m.filter.stage, Some(ResolvedStage::Model));
        assert!(m.filter.lineage_anchor.is_some());

        // Opening the Steps sheet clears any search focus because the Graph
        // filter header is hidden while the sheet is shown.
        m.filter_search_focused = true;
        m.set_show_sheet(true);
        assert!(!m.filter_search_focused);
        assert!(m.show_sheet());

        // Step 2: clear active lineage focus and filter chips while keeping sheet.
        assert!(m.escape_step());
        assert_eq!(m.filter.stage, None);
        assert_eq!(m.filter.lineage_anchor, None);
        assert!(!m.filter_matches.active);
        assert!(m.show_sheet());

        // Step 3: close steps sheet.
        assert!(m.escape_step());
        assert!(!m.show_sheet());

        // Step 4: nothing left in model; returns false for outer window handler.
        assert!(!m.escape_step());
    }

    #[test]
    fn reload_same_dir_preserves_fold_and_auto_expands_failures_while_swap_resets() {
        use brightfield_protocol::contract_graph::SeamStatus;
        use brightfield_protocol::stage::ResolvedStage;

        let dir_a = tempfile::tempdir().expect("dir_a");
        let dir_b = tempfile::tempdir().expect("dir_b");

        let mut inputs_a = load_protocol_offline(EDGAR).expect("load edgar");
        inputs_a.manifest_dir = Some(dir_a.path().to_path_buf());
        let mut doc =
            super::super::ProtocolDoc::headless(ProtocolModel::new(inputs_a, Flow::Vertical));

        let acquire_stage = doc
            .model
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        let shape_stage = doc
            .model
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Shape)
            .expect("Shape band")
            .id
            .clone();
        doc.model.toggle_stage_fold(&acquire_stage);
        doc.model.set_filter_query("gleif".to_string());
        doc.model.spine_filter_open = true;
        doc.model.filter_search_focused = true;
        assert!(doc.model.dispatch(FIT_GRAPH, None));
        assert!(doc.model.fold_state.open_stages.contains(&acquire_stage));
        assert!(!doc.model.fold_state.open_stages.contains(&shape_stage));

        // Reload same Protocol dir with a failed step inside collapsed Shape stage.
        let mut inputs_a_failed = load_protocol_offline(EDGAR).expect("reload edgar");
        inputs_a_failed.manifest_dir = Some(dir_a.path().to_path_buf());
        inputs_a_failed
            .statuses
            .insert("build_sec_entities".to_string(), SeamStatus::Failed);
        doc.open_for_reload(inputs_a_failed, true);

        assert!(
            doc.model.fold_state.open_stages.contains(&acquire_stage),
            "same-dir reload preserves user's open Acquire stage"
        );
        assert!(
            doc.model.fold_state.open_stages.contains(&shape_stage),
            "failure auto-expand opens Shape stage containing failed build_sec_entities"
        );
        assert!(
            doc.model.displayed_graph().nodes.contains_key(SQL_PRODUCED),
            "failure auto-expand opens enclosing sec_entities group so failed node is visible"
        );
        assert_eq!(
            doc.model.filter.query, "gleif",
            "same-dir reload preserves FilterState"
        );
        assert!(
            doc.model.spine_filter_open,
            "same-dir reload preserves spine_filter_open alongside FilterState"
        );
        assert!(
            doc.model.filter_search_focused,
            "same-dir reload leaves the keyboard in the filter search"
        );
        assert!(doc.model.fits_graph(), "same-dir reload keeps the fit");

        // Switching to a different Protocol dir resets FoldState to default_for and clears FilterState.
        let mut inputs_b = load_protocol_offline(EDGAR).expect("load other");
        inputs_b.manifest_dir = Some(dir_b.path().to_path_buf());
        doc.open_for_reload(inputs_b, false);

        assert!(
            !doc.model.fold_state.open_stages.contains(&acquire_stage),
            "different Protocol resets Acquire stage back to resting default_for"
        );
        assert!(
            !doc.model.fold_state.open_stages.contains(&shape_stage),
            "different Protocol resets Shape stage back to resting default_for"
        );
        assert!(doc.model.filter.query.is_empty());
        assert!(!doc.model.filter_matches.active);
        assert!(!doc.model.filter_search_focused);
        assert!(!doc.model.fits_graph(), "another Protocol opens unfitted");
    }

    #[test]
    fn lineage_focus_survives_stage_unfold_and_cte_collapse() {
        use brightfield_protocol::filter::LineageDirection;
        use brightfield_protocol::stage::ResolvedStage;

        // 1. Anchoring on a collapsed StageTile and unfolding it must preserve
        //    lineage matches across its revealed members and downstream nodes.
        let mut m = model_flow(Flow::Vertical);
        let acquire_tile = m
            .folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        assert!(
            m.displayed_graph().nodes.contains_key(&acquire_tile),
            "Acquire starts collapsed as a StageTile"
        );
        m.select_id(acquire_tile.clone());
        m.set_lineage_focus(
            Some(acquire_tile.clone()),
            Some(LineageDirection::Downstream),
        );
        assert!(
            !m.filter.lineage_seed_nodes.is_empty(),
            "setting lineage focus on StageTile captures its full-graph seed nodes"
        );
        assert!(!m.filter_matches.visible_matches.is_empty());

        m.toggle_stage_fold(&acquire_tile);
        assert!(
            !m.displayed_graph().nodes.contains_key(&acquire_tile),
            "Acquire StageTile expanded into its constituent nodes"
        );
        assert!(
            m.filter_matches.active,
            "lineage filter stays active after expanding Acquire"
        );
        assert!(
            !m.filter_matches.visible_matches.is_empty(),
            "expanding an anchored StageTile must not dim the entire graph"
        );
        assert!(
            m.filter_matches
                .visible_matches
                .contains("file.edgar_gleif.build/edgar_gleif.parquet"),
            "downstream lineage from expanded Acquire still reaches terminal sink"
        );
        assert!(
            m.filter
                .lineage_anchor
                .as_ref()
                .is_some_and(|a| m.displayed_graph().nodes.contains_key(a)),
            "lineage anchor projects cleanly onto a visible node"
        );

        // Clearing lineage focus clears seed nodes too.
        m.set_lineage_focus(None, None);
        assert!(m.filter.lineage_seed_nodes.is_empty());
        assert!(!m.filter_matches.active);

        // 2. Anchoring on an expanded CTE node and closing CTE expansion must
        //    project onto its parent step's table rather than dimming the graph.
        let mut m = model_stages_open(Flow::Vertical);
        m.select_id(SQL_PRODUCED.to_string());
        m.feed_events(&[key(egui::Key::Z)], None);
        assert!(m.feed_events(&[key(egui::Key::A)], None));
        assert!(m.is_cte_expanded());

        let cte_node = m
            .displayed_graph()
            .nodes
            .keys()
            .find(|id| id.starts_with("cte."))
            .cloned()
            .expect("expanded CTE node");
        m.select_id(cte_node.clone());
        m.set_lineage_focus(Some(cte_node.clone()), Some(LineageDirection::Upstream));
        assert!(m.filter_matches.visible_matches.contains(&cte_node));

        // Close CTE expansion via `za` while focused on the CTE node.
        m.feed_events(&[key(egui::Key::Z)], None);
        assert!(m.feed_events(&[key(egui::Key::A)], None));
        assert!(!m.is_cte_expanded());
        assert!(
            m.filter_matches.active,
            "closing CTE expansion keeps lineage focus active on parent table"
        );
        assert!(
            !m.filter_matches.visible_matches.is_empty(),
            "closing an anchored CTE expansion must not dim the entire graph"
        );
        assert!(
            m.filter_matches.visible_matches.contains(SQL_PRODUCED),
            "closed CTE anchor projects onto sec_entities parent table"
        );
    }

    #[test]
    fn reveal_node_opens_nested_family_inside_collapsed_stage_and_ignores_visible_node() {
        let mut m = model_flow(Flow::Vertical);

        // Calling reveal_node on an already-visible node must leave fold_state unchanged.
        let visible_sink = "file.edgar_gleif.build/edgar_gleif.parquet";
        assert!(
            m.displayed_graph().nodes.contains_key(visible_sink),
            "terminal parquet sink is visible at resting state"
        );
        let resting_fold = m.fold_state.clone();
        m.reveal_node(visible_sink);
        assert_eq!(
            m.fold_state, resting_fold,
            "reveal_node on an already-visible node must not alter fold_state"
        );

        // Reveal an N-CEN output nested inside BOTH the collapsed parameterised
        // fetch_ncen+extract_ncen family AND the collapsed sec_ncen group / Acquire stage.
        let ncen_output = m
            .graph_full
            .nodes
            .keys()
            .find(|id| id.contains("build/ncen/2026q2"))
            .cloned()
            .expect("edgar_gleif full graph contains a 2026q2 N-CEN output node");
        assert!(
            !m.displayed_graph().nodes.contains_key(&ncen_output),
            "{ncen_output} starts hidden inside collapsed Acquire + sec_ncen + family"
        );

        m.reveal_node(&ncen_output);
        assert!(
            m.displayed_graph().nodes.contains_key(&ncen_output),
            "reveal_node must open inner family first and outer stage+group bands so {ncen_output} becomes visible"
        );
    }

    #[test]
    fn opening_large_protocol_with_failed_shape_step_auto_expands_enclosing_fold() {
        use brightfield_protocol::contract_graph::SeamStatus;

        let mut inputs = load_protocol_offline(EDGAR).expect("load edgar");
        inputs
            .statuses
            .insert("build_sec_entities".to_string(), SeamStatus::Failed);

        let m = ProtocolModel::new(inputs, Flow::Vertical);
        assert!(
            m.displayed_graph().nodes.contains_key(SQL_PRODUCED),
            "opening a >8-step Protocol with a failed Shape step must auto-expand its enclosing stage/group fold so {SQL_PRODUCED} is immediately visible"
        );
        assert!(
            m.fold_state
                .open_stages
                .iter()
                .any(|id| id.contains(".shape.")),
            "Shape stage band must be open at initial open when build_sec_entities is Failed: {:?}",
            m.fold_state.open_stages
        );
    }

    #[test]
    fn za_on_drawer_anchor_with_ctes_cycles_drawer_then_ctes_then_closes_both() {
        use std::collections::BTreeMap;

        use brightfield_protocol::graph::build_graph;
        use brightfield_protocol::manifest::parse_manifest_str;

        use crate::protocol::ProtocolInputs;

        let yaml = r"
name: cte_drawer
steps:
  - name: orders_clean_keys
    stage: join
    group: join/join_orders
    tags: [plumbing, pre-join]
    sql: models/01_orders_clean_keys.sql
  - name: join_orders
    stage: join
    group: join/join_orders
    sql: models/02_join_orders.sql
";
        let manifest = parse_manifest_str(yaml).expect("parse manifest");
        let mut sql_sources = BTreeMap::new();
        sql_sources.insert(
            "orders_clean_keys".to_string(),
            "CREATE OR REPLACE TABLE orders_clean_keys AS SELECT 1 AS id;".to_string(),
        );
        sql_sources.insert(
            "join_orders".to_string(),
            "CREATE OR REPLACE TABLE joined_orders AS WITH cleaned AS (SELECT id FROM orders_clean_keys) SELECT id FROM cleaned;"
                .to_string(),
        );
        let graph_sources: BTreeMap<String, Result<String, String>> = sql_sources
            .iter()
            .map(|(k, v)| (k.clone(), Ok(v.clone())))
            .collect();
        let graph_full = build_graph(&manifest, &graph_sources);
        let inputs = ProtocolInputs {
            protocol: "cte_drawer".to_string(),
            graph_full,
            sql_sources,
            ..ProtocolInputs::empty()
        };
        let mut m = ProtocolModel::new(inputs, Flow::Vertical);
        let anchor = "asset.cte_drawer.joined_orders".to_string();
        assert!(
            m.folded.classification.drawers.contains_key(&anchor),
            "joined_orders must anchor a pre-join plumbing drawer: {:?}",
            m.folded.classification.drawers
        );
        m.select_id(anchor.clone());

        // 1st `za`: opens plumbing drawer while CTE stays closed.
        assert!(m.toggle_fold());
        assert!(m.fold_state.open_drawers.contains(&anchor));
        assert!(!m.fold_state.cte_expanded.contains("join_orders"));

        // 2nd `za`: expands join_orders CTEs while drawer stays open.
        assert!(m.toggle_fold());
        assert!(m.fold_state.open_drawers.contains(&anchor));
        assert!(m.fold_state.cte_expanded.contains("join_orders"));

        // 3rd `za`: closes both drawer and CTEs.
        assert!(m.toggle_fold());
        assert!(!m.fold_state.open_drawers.contains(&anchor));
        assert!(!m.fold_state.cte_expanded.contains("join_orders"));
    }

    #[test]
    fn enter_and_za_are_noops_while_steps_sheet_is_open() {
        let mut m = model_flow(Flow::Vertical);
        m.set_offers_views(true);
        let tile = m
            .displayed_graph()
            .nodes
            .keys()
            .find(|id| id.contains(".acquire."))
            .cloned()
            .expect("collapsed Acquire tile");
        m.select_id(tile);
        let resting_fold = m.fold_state.clone();

        // Open Steps sheet via Shift-S without moving cursor onto a Pick::Step.
        assert!(m.feed_events(&[key_shift(egui::Key::S)], None));
        assert!(m.show_sheet());

        assert!(
            !m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter must not activate hidden Graph node while Steps sheet is open"
        );
        assert!(
            m.take_open_ask().is_none(),
            "Enter while Steps sheet is open must leave open_ask empty"
        );
        assert_eq!(
            m.fold_state, resting_fold,
            "Enter while Steps sheet is open must not change fold_state"
        );

        assert!(
            !m.feed_events(&[key(egui::Key::Z), key(egui::Key::A)], None),
            "za must not fold hidden Graph tile while Steps sheet is open"
        );
        assert_eq!(
            m.fold_state, resting_fold,
            "za while Steps sheet is open must leave fold_state unchanged"
        );
    }

    #[test]
    fn enter_on_hidden_asset_inside_folded_stage_tile_expands_tile() {
        let mut m = model_flow(Flow::Vertical);
        m.set_offers_views(true);
        let tile = m
            .displayed_graph()
            .nodes
            .keys()
            .find(|id| id.contains(".acquire."))
            .cloned()
            .expect("collapsed Acquire tile");
        let hidden = m
            .folded
            .full_to_visible
            .iter()
            .find(|(full_id, vis_id)| *vis_id == &tile && *full_id != &tile)
            .map(|(full_id, _)| full_id.clone())
            .expect("hidden asset inside collapsed Acquire tile");
        m.select_id(hidden);

        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter must expand the enclosing folded stage tile when a hidden asset is selected"
        );
        assert!(
            m.fold_state.open_stages.contains(&tile),
            "Acquire stage tile must be open after Enter"
        );
        assert!(
            m.take_open_ask().is_none(),
            "expanding a folded tile must not open a Grid view"
        );
    }
}

//! The model pane of an own-files Protocol: its document and spine, opening it, its keys and
//! actions, its rows opened in the grid and the way back, its draft, its run, and drawing the
//! pane and its navigator rail.

use brightfield_keys::Altitude;
use brightfield_protocol::layout::Flow;
use brightfield_workbench::arrangement::Region;
use brightfield_workbench::{chrome, ItemMap, PaneKey, Request};
use meridian_design::spacing;
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::design::Mode;
use crate::protocol::{ProtocolDoc, ProtocolModel, SpineRole};

use super::{
    agent_protocol_inputs, consume_token, declared_sentence, display_name, navigator_panel,
    rail_collapse, rail_frame_at, remembered_id, Boot, MeridianApp, Overlay, ProtocolOpenTelemetry,
};

/// The banner over rows from before the last run, kept for the unsaved edits they hold.
pub(super) const GRID_BEFORE_RUN: &str = "model-grid-before-run";
/// The notice that unsaved edits stopped the way back to the model.
pub(super) const GRID_UNSAVED: &str = "model-grid-unsaved";

/// The most characters of a folder's name the toast that it opened shows.
const OPENED_NAME_CHARS: usize = 40;

/// The model pane's document and its live item, while the window holds an own-files Protocol.
///
/// It is kept, as the panel tiles are, while the inspector's Open in grid puts rows on the
/// canvas: `in_grid` names what the grid holds then, and the canvas draws the dock with the way
/// back above it. Only an opener of a different document lets the pane go.
pub(super) struct ModelDoc {
    pub(super) doc: crate::model_pane::ModelPane,
    items: ItemMap<crate::model_pane::ModelPane>,
    /// What the grid holds while the pane waits behind it: `None` while the pane is on the canvas.
    pub(super) in_grid: Option<String>,
    /// The record of the last whole run Run started from the pane, read by the manifest's name.
    last_run: Option<brightfield_protocol::RunView>,
    /// The `(run_id, possible_copies)` from the newest observed run record for
    /// this Protocol folder (on open, after `run_model_protocol`, or when
    /// returning from an opened table grid), read by [`MeridianApp::say_possible_copies`].
    pub(super) observed_run_copies: Option<(String, Vec<brightfield_protocol::PossibleCopy>)>,
    /// What the toast said when that run landed, since the pane draws no strip to say it.
    last_run_said: Option<String>,
    /// The model table whose rows the grid holds while the pane waits behind it: `None` while the
    /// pane is on the canvas, and for a join's rows. Held beside [`Self::in_grid`], whose words
    /// are for the header, so the table's name is not read back out of them.
    pub(super) grid_table: Option<String>,
    /// The join whose joined rows the grid holds while the pane waits behind it: `None` while the
    /// pane is on the canvas, and for a table's rows.
    grid_join: Option<String>,
    /// What the canvas last held over the grid's document other than a step, for the way back
    /// from one. `None` again when that document goes.
    behind_step: Option<super::CanvasHolds>,
    /// The step the canvas held on the last frame drawn over the grid's document, by which the
    /// frame that leaves it knows it did ([`MeridianApp::settle_canvas_behind_step`]).
    step_in_front: Option<String>,
    /// Whether a run landed since the grid's document was opened, so its rows may be from before
    /// it.
    pub(super) grid_before_run: bool,
    /// The places the reader has been while the window holds the model, listed above its spine:
    /// the pane, and each table's or join's rows it opened in the grid. Kept with the pane, so
    /// they go when it does.
    pub(super) places: crate::spine::OpenPlaces<crate::spine::ModelPlace>,
    /// The Protocol's resting spine as the pane's model makes it, built on a
    /// frame and kept until the model, the run, the shared fold state, or the
    /// manifest's modification time moves on.
    spine: Option<ModelSpine>,
    /// What the window has read of the steps to say what each lost.
    step_readings: crate::step_loss::StepReadings,
    /// Separate cached spine built while a `SpinePick` temporarily reveals
    /// candidate tables inside collapsed bands, kept apart from [`Self::spine`]
    /// so `sync_places` and `frame.rs` never evict each other within a frame
    /// (`spine_pick_over_model_grid_does_not_thrash_model_spine_cache`).
    reveal_spine: Option<ModelSpine>,
    /// Cached `ProtocolModel` loaded from disk for [`ModelBaseKey`], shared
    /// between [`Self::spine`] and [`Self::reveal_spine`] so alternating
    /// between resting and pick-revealed spines skips redundant
    /// `agent_protocol_inputs` loads
    /// (`spine_pick_over_model_grid_does_not_thrash_model_spine_cache`).
    spine_model: Option<(ModelBaseKey, ProtocolModel, brightfield_protocol::FoldState)>,
    /// Count of `agent_protocol_inputs` loads performed for this `ModelDoc`
    /// (test hook for verifying cache stability).
    spine_load_count: u64,
    /// Stage and group ids already observed on disk so brand-new bands added by
    /// a manifest edit or save can inherit their resting default visibility
    /// without overriding explicit user folds.
    known_stages: std::collections::BTreeSet<String>,
    known_groups: std::collections::BTreeSet<String>,
    /// Cached Spine warning messages for committed join steps, keyed by
    /// lowercase step name.
    join_warnings: std::collections::BTreeMap<String, String>,
    /// Run id for which failed-step fold auto-expansion has already been
    /// applied to the shared [`brightfield_protocol::FoldState`], so user
    /// manual folds stay closed on subsequent frames for the same run while
    /// any newly failing run auto-expands enclosing drawers/groups/stages once.
    last_auto_expanded_run_id: Option<String>,
}

/// Disk-backed cache key shared across resting and pick-revealed Model spines.
type ModelBaseKey = (
    u64,
    Option<String>,
    Option<std::time::SystemTime>,
    Option<std::time::SystemTime>,
);

/// The Protocol's spine kept for the model pane, with the key it was built for.
pub(super) struct ModelSpine {
    pub(super) spine: crate::protocol::Spine,
    /// The words the spine's rail captions it with, read by the rail beside the pane.
    pub(super) caption: String,
    /// Which row stands for each of the model's tables, the rows a click opens a table from.
    pub(super) tables: crate::protocol::SpineTables,
    /// The Protocol's graph, statuses and step marks, used when the navigator
    /// rail is in [`crate::spine::SpineWidth::Graph`] width.
    pub(super) graph: brightfield_protocol::graph::AssetGraph,
    pub(super) statuses: std::collections::BTreeMap<
        brightfield_protocol::graph::StepId,
        brightfield_protocol::contract_graph::SeamStatus,
    >,
    pub(super) marks:
        std::collections::BTreeMap<brightfield_protocol::graph::StepId, meridian_egui::StepMark>,
    /// Measured row counts per asset for [`Self::graph`].
    pub(super) row_counts: std::collections::BTreeMap<brightfield_protocol::graph::AssetId, u64>,
    /// Rolled-up quarantine, warning, and step-failure badges for [`Self::graph`].
    pub(super) warning_badges:
        std::collections::BTreeMap<brightfield_protocol::graph::AssetId, String>,
    /// Compact resting fold state for this Protocol (`Compact` chip target).
    pub(super) compact_fold: brightfield_protocol::FoldState,
    /// Fully expanded fold state for this Protocol (`Expand all` chip target).
    pub(super) expand_all_fold: brightfield_protocol::FoldState,
    /// Fold-independent spine used by [`crate::spine::SpineWidth::Thin`] so
    /// folded stages, groups, families, and drawers keep their marks visible.
    pub(super) thin_spine: crate::protocol::Spine,
    /// Table row mapping for [`Self::thin_spine`].
    pub(super) thin_tables: crate::protocol::SpineTables,
    /// Every materialised dataset and non-plumbing derived tabular label from
    /// `model.full_graph()`, independent of fold state, so folding a stage or
    /// group never drops a valid derived table from Open Places
    /// (`folding_stage_in_model_spine_keeps_derived_table_open_place`).
    pub(super) all_tables: Vec<String>,
    /// The raw and failed-rows tables of the steps the Protocol was made with, which no row opens
    /// but a step's Grid does, so their open places stand while the Protocol makes them.
    plumbing_tables: Vec<String>,
    /// The Protocol's steps by name, with the tables of [`Self::all_tables`] a step makes and
    /// then those it reads. Independent of fold state, as that is.
    pub(super) step_tables:
        std::collections::BTreeMap<brightfield_protocol::graph::StepId, Vec<String>>,
    /// Cache key: model generation, last run id, manifest mtime, runs dir mtime,
    /// the shared [`brightfield_protocol::FoldState`], and any temporarily
    /// revealed pick tables.
    key: (
        u64,
        Option<String>,
        Option<std::time::SystemTime>,
        Option<std::time::SystemTime>,
        brightfield_protocol::FoldState,
        Vec<String>,
    ),
}

impl ModelDoc {
    /// Drop cached spines and the cached `ProtocolModel` so the next frame
    /// rebuilds from disk (for example right after a save or run lands within
    /// filesystem timestamp granularity).
    pub(super) fn invalidate_spine(&mut self) {
        self.spine = None;
        self.reveal_spine = None;
        self.spine_model = None;
    }

    /// The id of the last run recorded on this model pane, if any.
    pub(super) fn last_run_id(&self) -> Option<&str> {
        self.last_run.as_ref().map(|run| run.run_id.as_str())
    }

    /// Update the cached Spine warning marks for committed join steps,
    /// invalidating the cached spine only when the warning map changed.
    pub(super) fn set_join_warnings(
        &mut self,
        warnings: std::collections::BTreeMap<String, String>,
    ) {
        if self.join_warnings != warnings {
            self.join_warnings = warnings;
            self.spine = None;
            self.reveal_spine = None;
            self.spine_model = None;
        }
    }

    /// Take what the window has read of the steps, building the spine again
    /// when it says something new.
    pub(super) fn set_step_readings(&mut self, readings: &crate::step_loss::StepReadings) {
        if self.step_readings == *readings {
            return;
        }
        self.step_readings.clone_from(readings);
        if let Some((_, model, _)) = &mut self.spine_model {
            model.set_step_readings(readings);
        }
        self.spine = None;
        self.reveal_spine = None;
    }

    /// The Protocol the pane's spine was last built from.
    pub(super) fn spine_protocol(&self) -> Option<&ProtocolModel> {
        self.spine_model.as_ref().map(|(_, model, _)| model)
    }

    /// The spine of the Protocol the pane opened, built again whenever the
    /// model's generation, the last run's id, the manifest's modification time,
    /// the runs folder's modification time, or the shared
    /// [`brightfield_protocol::FoldState`] differs from the one it was built
    /// for. Shares `fold_state` with [`ProtocolDoc`]'s [`ProtocolModel`] so
    /// folding a stage, group, family, or plumbing drawer stays synced across
    /// Spine, Model view, Grid override, and Graph width.
    ///
    /// Resting (`reveal_tables.is_empty()`) and pick-revealed spines occupy
    /// separate cache slots over a shared disk-backed `ProtocolModel` so
    /// `sync_places` and `frame.rs` never evict each other within a frame
    /// (`spine_pick_over_model_grid_does_not_thrash_model_spine_cache`).
    pub(super) fn spine(
        &mut self,
        fold_state: &mut brightfield_protocol::FoldState,
        reveal_tables: &[String],
    ) -> &ModelSpine {
        let manifest = self.doc.protocol.dir.join(arc::spec::MANIFEST_FILENAME);
        let runs = crate::run::runs_dir(&self.doc.protocol.dir);
        let base_key: ModelBaseKey = (
            self.doc.generation(),
            self.last_run.as_ref().map(|r| r.run_id.clone()),
            std::fs::metadata(manifest).and_then(|m| m.modified()).ok(),
            std::fs::metadata(runs).and_then(|m| m.modified()).ok(),
        );
        let key = (
            base_key.0,
            base_key.1.clone(),
            base_key.2,
            base_key.3,
            fold_state.clone(),
            reveal_tables.to_vec(),
        );
        let is_reveal = !reveal_tables.is_empty();
        let cache_hit = if is_reveal {
            self.reveal_spine.as_ref().is_some_and(|s| s.key == key)
        } else {
            self.spine.as_ref().is_some_and(|s| s.key == key)
        };
        if !cache_hit {
            if self
                .spine_model
                .as_ref()
                .is_none_or(|(k, ..)| *k != base_key)
            {
                let mut inputs = agent_protocol_inputs(&self.doc.protocol.dir);
                inputs.model_joins = Some(crate::protocol::ModelJoins::of(&self.doc.model));
                let mut model = ProtocolModel::new(inputs, Flow::Vertical);
                let compact_fold = model.compact_fold_state();
                if !self.join_warnings.is_empty() {
                    let mut keyed = std::collections::BTreeMap::new();
                    for step in model.step_names() {
                        if let Some(msg) = self.join_warnings.get(&step.to_ascii_lowercase()) {
                            keyed.insert(step, msg.clone());
                        }
                    }
                    for (lower, msg) in &self.join_warnings {
                        keyed.entry(lower.clone()).or_insert_with(|| msg.clone());
                    }
                    model.set_join_warnings(keyed);
                }
                model.set_step_readings(&self.step_readings);
                self.spine_load_count = self.spine_load_count.saturating_add(1);
                self.spine_model = Some((base_key.clone(), model, compact_fold));
                self.spine = None;
                self.reveal_spine = None;
            }
            let (_, model, compact_fold_ref) = self.spine_model.as_mut().expect("loaded above");
            let compact_fold = compact_fold_ref.clone();
            let expand_all_fold = brightfield_protocol::FoldState::expand_all(&model.folded);

            // Seed newly appearing stage/group bands with their resting default
            // visibility so manifest edits or first opens start unfolded where
            // expected without undoing explicit user folds.
            for band in &model.folded.bands {
                if self.known_stages.insert(band.id.clone())
                    && compact_fold.open_stages.contains(&band.id)
                {
                    fold_state.open_stages.insert(band.id.clone());
                }
                for group in &band.groups {
                    if self.known_groups.insert(group.id.clone())
                        && compact_fold.open_groups.contains(&group.id)
                    {
                        fold_state.open_groups.insert(group.id.clone());
                    }
                }
            }

            // Auto-expand any collapsed drawer, group, stage, or family holding
            // a failed step once per newly observed run id, leaving manual
            // folds untouched on subsequent frames for the same run.
            let current_run_id = model
                .run()
                .map(|r| r.run_id.clone())
                .or_else(|| self.last_run.as_ref().map(|r| r.run_id.clone()));
            if let Some(run_id) = current_run_id {
                if self.last_auto_expanded_run_id.as_deref() != Some(run_id.as_str()) {
                    self.last_auto_expanded_run_id = Some(run_id);
                    model.auto_expand_failed_into(fold_state);
                }
            }

            if model.fold_state != *fold_state {
                model.fold_state = fold_state.clone();
                model.rebuild_folded();
            }
            let spine = if reveal_tables.is_empty() {
                model.spine_with_joins()
            } else {
                let target_refs: Vec<&str> = reveal_tables.iter().map(String::as_str).collect();
                model.spine_revealing_tables(&target_refs)
            };
            let thin_spine = model.spine_for_thin();
            let marks = model.step_marks();
            let row_counts = model.graph_row_counts();
            let warning_badges = model.graph_warning_badges();
            let graph = model.displayed_graph().clone();
            let statuses = model.statuses().clone();
            let made_with = crate::own_files::folder_made_with_steps(&self.doc.protocol.dir)
                .unwrap_or_default();
            let mut tables: Vec<String> = self
                .doc
                .model
                .datasets
                .iter()
                .map(|d| d.name.clone())
                .filter(|name| crate::model_inspector::materialised(&self.doc.model, name))
                .collect();
            // Any derived tabular step recorded after the model's own load/silver/failed steps
            // (for example a `join-tables` step) also opens its grid view when clicked on the
            // spine and stays valid in Open Places even when its stage or group is folded.
            let mut plumbing_tables: Vec<String> = Vec::new();
            for node in model.full_graph().nodes.values() {
                if node.kind == brightfield_protocol::graph::AssetKind::Source
                    || !node.kind.is_tabular()
                {
                    continue;
                }
                let is_made_with = node
                    .step
                    .as_deref()
                    .is_some_and(|step| made_with.contains(step));
                if tables.iter().any(|t| t.eq_ignore_ascii_case(&node.label)) {
                    continue;
                }
                if is_made_with {
                    plumbing_tables.push(node.label.clone());
                } else {
                    tables.push(node.label.clone());
                }
            }
            let full = model.full_graph();
            let listed = |id: &brightfield_protocol::graph::AssetId| {
                let label = &full.nodes.get(id)?.label;
                tables.iter().find(|t| *t == label).cloned()
            };
            let step_tables = full
                .seams
                .keys()
                .map(|step| {
                    let made = full
                        .nodes
                        .iter()
                        .filter(|(_, n)| n.step.as_ref() == Some(step))
                        .map(|(id, _)| id);
                    let read = full
                        .edges
                        .iter()
                        .filter(|e| e.via.as_ref() == Some(step))
                        .map(|e| &e.from);
                    (step.clone(), made.chain(read).filter_map(listed).collect())
                })
                .collect();
            let updated_key = (
                base_key.0,
                base_key.1,
                base_key.2,
                base_key.3,
                fold_state.clone(),
                reveal_tables.to_vec(),
            );
            let built = ModelSpine {
                tables: crate::protocol::SpineTables::of(&spine, &tables),
                thin_tables: crate::protocol::SpineTables::of(&thin_spine, &tables),
                all_tables: tables,
                plumbing_tables,
                step_tables,
                spine,
                thin_spine,
                caption: model.spine_caption(),
                graph,
                statuses,
                marks,
                row_counts,
                warning_badges,
                compact_fold,
                expand_all_fold,
                key: updated_key,
            };
            if is_reveal {
                self.reveal_spine = Some(built);
            } else {
                self.spine = Some(built);
            }
        }
        if is_reveal {
            self.reveal_spine.as_ref().expect("built above")
        } else {
            self.spine.as_ref().expect("built above")
        }
    }

    /// Each step's mark on the Protocol's spine, as last built on a frame: `None` before one
    /// has been. Falls back to the pick-revealed spine when only that slot holds a build.
    pub(super) fn spine_marks(
        &self,
    ) -> Option<
        &std::collections::BTreeMap<brightfield_protocol::graph::StepId, meridian_egui::StepMark>,
    > {
        self.spine
            .as_ref()
            .or(self.reveal_spine.as_ref())
            .map(|spine| &spine.marks)
    }

    /// Whether the pane is on the canvas, rather than waiting behind the grid.
    pub(super) fn shown(&self) -> bool {
        self.in_grid.is_none()
    }

    /// The place the canvas shows: the pane, or, behind the grid, the step `canvas` holds or the
    /// rows the pane opened.
    pub(super) fn place_shown(&self, canvas: &super::CanvasHolds) -> crate::spine::ModelPlace {
        use crate::spine::ModelPlace;
        if let (Some(_), super::CanvasHolds::Step { step }) = (&self.in_grid, canvas) {
            return ModelPlace::Step(step.clone());
        }
        self.place_behind_a_step()
    }

    /// The place a step on the canvas stands in front of: the rows in the grid, or the pane when
    /// it opened none.
    pub(super) fn place_behind_a_step(&self) -> crate::spine::ModelPlace {
        use crate::spine::ModelPlace;
        match (&self.in_grid, &self.grid_table, &self.grid_join) {
            (None, _, _) => ModelPlace::Model,
            (Some(_), Some(table), _) => ModelPlace::Table(table.clone()),
            (Some(_), None, Some(join)) => ModelPlace::Join(join.clone()),
            (Some(_), None, None) => ModelPlace::Model,
        }
    }

    /// Whether the model still has what `place` shows: its table (including a derived step table
    /// listed on its spine, and a raw or failed-rows table), or its join.
    pub(super) fn has_place(&self, place: &crate::spine::ModelPlace) -> bool {
        use crate::spine::ModelPlace;
        let model = &self.doc.model;
        match place {
            ModelPlace::Model => true,
            ModelPlace::Table(name) => {
                model.datasets.iter().any(|d| d.name == *name)
                    || self.grid_table.as_deref() == Some(name.as_str())
                    || self.spine.as_ref().is_some_and(|s| {
                        s.all_tables
                            .iter()
                            .chain(&s.plumbing_tables)
                            .any(|t| t.eq_ignore_ascii_case(name))
                    })
            }
            ModelPlace::Join(name) => model.relationships.iter().any(|r| r.name == *name),
            ModelPlace::Step(name) => self.knows_step(name),
        }
    }

    /// Whether the Protocol has a step named `step`, by the spine last built and whatever is
    /// folded on it. A spine not built yet, or one of a manifest that would not read, lists no
    /// step to judge by, and drops none.
    pub(super) fn knows_step(&self, step: &str) -> bool {
        self.spine
            .as_ref()
            .is_none_or(|s| s.step_tables.is_empty() || s.step_tables.contains_key(step))
    }

    /// The tables whose rows the grid could hold while `step` is on the canvas, first choice
    /// first: those `step` makes, those it reads, then any the model or a step makes, so a step
    /// that makes no table, or whose table no run has made, opens too. Only tables the
    /// Protocol's database holds are listed.
    fn tables_beside_step(
        &mut self,
        step: &str,
        fold_state: &mut brightfield_protocol::FoldState,
    ) -> Vec<String> {
        let dir = self.doc.protocol.dir.clone();
        let held = self.spine(fold_state, &[]);
        let mut tables: Vec<String> = Vec::new();
        for table in held
            .step_tables
            .get(step)
            .into_iter()
            .flatten()
            .chain(&held.all_tables)
        {
            if !tables.contains(table)
                && crate::model_inspector::table_exists(&dir, table).unwrap_or(false)
            {
                tables.push(table.clone());
            }
        }
        tables
    }
}

/// Draw the navigator rail beside the model pane in Thin, List, or Graph width.
///
/// Kept out of `MeridianApp::draw`'s stack frame (`#[inline(never)]`) so the
/// model branch's graph and map clones stay off `draw`'s frame on other
/// branches.
#[inline(never)]
pub(super) fn draw_model_navigator_rail(
    ui: &mut egui::Ui,
    navigator: &Region,
    spine_width: crate::spine::SpineWidth,
    model: &mut ModelDoc,
    protocol_doc: &mut ProtocolDoc,
    mode: Mode,
) -> (
    Option<chrome::StripDrawn>,
    egui::Rect,
    Option<crate::protocol::SpineAsk>,
) {
    use crate::protocol::SpineAsk;
    let navigator_collapsed = spine_width == crate::spine::SpineWidth::Thin;
    let navigator_widget = navigator_panel(navigator, spine_width);
    let (
        mut spine,
        thin_spine,
        caption,
        tables,
        thin_tables,
        model_graph,
        model_statuses,
        model_marks,
        model_row_counts,
        model_warning_badges,
        compact_fold,
        expand_all_fold,
    ) = {
        let held = model.spine(&mut protocol_doc.model.fold_state, &[]);
        (
            held.spine.clone(),
            held.thin_spine.clone(),
            held.caption.clone(),
            held.tables.clone(),
            held.thin_tables.clone(),
            held.graph.clone(),
            held.statuses.clone(),
            held.marks.clone(),
            held.row_counts.clone(),
            held.warning_badges.clone(),
            held.compact_fold.clone(),
            held.expand_all_fold.clone(),
        )
    };
    for row in &mut spine.rows {
        row.selected = row.role == SpineRole::Model;
    }
    let spine = crate::protocol::with_dirty_steps(spine, &protocol_doc.dirty_steps);
    let mut rail_strip = None;
    let mut rail_clicked: Option<SpineAsk> = None;
    let mut fold_clicked: Option<crate::spine::SpineFold> = None;
    let mut compact_picked = false;
    let mut expand_all_picked = false;
    let drawn = navigator_widget
        .frame(rail_frame_at(
            navigator,
            navigator_collapsed,
            chrome::WindowSides::LEFT,
            mode,
        ))
        .show(ui, |ui| {
            let collapse = rail_collapse(navigator, navigator_collapsed);
            if navigator_collapsed {
                let (strip, body) = chrome::rail_thin_head(ui, ui.max_rect(), collapse, mode);
                rail_strip = Some(strip);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(body)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.shrink_clip_rect(body);
                let focused_model = thin_spine
                    .rows
                    .iter()
                    .position(|r| r.role == SpineRole::Model);
                let (marks, clicked_idx) = crate::protocol::spine_thin_ui(
                    &mut child,
                    &thin_spine,
                    focused_model,
                    &[],
                    mode,
                );
                protocol_doc.thin_marks = marks;
                // A mark opens its step's table, and a step that makes none opens itself.
                rail_clicked = clicked_idx.and_then(|idx| {
                    crate::protocol::step_target_table(&thin_spine, idx, &thin_tables)
                        .map(SpineAsk::Table)
                        .or_else(|| {
                            let step = thin_spine.rows.get(idx)?.step_id()?;
                            Some(SpineAsk::Step(step.to_string()))
                        })
                });
                return;
            }
            ui.set_min_width(ui.available_width());
            chrome::sheet(ui.painter(), ui.max_rect(), mode);
            let (strip, body) = chrome::rail_split(ui.max_rect());
            rail_strip = Some(chrome::rail_selector(
                ui,
                strip,
                &["Protocol"],
                0,
                Some(collapse),
                chrome::Trailing::default(),
                mode,
            ));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(body)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.shrink_clip_rect(body);
            // The model's open places stand above its spine once more than one
            // place is open, matching a Protocol's spine.
            if protocol_doc.places.len() <= 1 {
                protocol_doc.spine_body = Some(body);
                protocol_doc.places_drawn.clear();
            } else {
                let (drawn, ask) = crate::protocol::places_ui(&mut child, &protocol_doc.places);
                protocol_doc.spine_body = Some(child.available_rect_before_wrap());
                protocol_doc.places_drawn = drawn;
                if let Some(ask) = ask {
                    protocol_doc.ask_place(ask);
                }
            }
            if spine_width == crate::spine::SpineWidth::Graph {
                let empty_cte = std::collections::BTreeMap::new();
                let input = crate::protocol::RailGraphInput {
                    graph: &model_graph,
                    statuses: &model_statuses,
                    marks: &model_marks,
                    row_counts: &model_row_counts,
                    cte_measurements: &empty_cte,
                    warning_badges: &model_warning_badges,
                    picked_step: None,
                    override_hash: crate::protocol::hash_graph(&model_graph),
                };
                let clicked = protocol_doc.draw_rail_graph_over(&mut child, &input, None, mode);
                match clicked {
                    Some(crate::protocol::CanvasHit::Drawer(anchor)) => {
                        protocol_doc.model.fold_state.toggle_drawer(&anchor);
                        child.ctx().request_repaint();
                    }
                    Some(crate::protocol::CanvasHit::Node(id)) => {
                        use brightfield_protocol::graph::AssetKind;
                        match model_graph.nodes.get(&id).map(|n| n.kind) {
                            Some(AssetKind::StageTile) => {
                                protocol_doc.model.fold_state.toggle_stage(&id);
                                child.ctx().request_repaint();
                            }
                            Some(AssetKind::GroupTile) => {
                                protocol_doc.model.fold_state.toggle_group(&id);
                                child.ctx().request_repaint();
                            }
                            Some(AssetKind::Family) => {
                                protocol_doc.model.fold_state.toggle_family(&id);
                                child.ctx().request_repaint();
                            }
                            _ => {
                                rail_clicked = model_graph
                                    .nodes
                                    .get(&id)
                                    .and_then(|n| {
                                        spine.rows.iter().find_map(|r| {
                                            (r.id.as_ref() == Some(&id) || r.label == n.label)
                                                .then(|| tables.table(r))
                                                .flatten()
                                        })
                                    })
                                    .map(|table| SpineAsk::Table(table.to_string()));
                            }
                        }
                    }
                    Some(crate::protocol::CanvasHit::Chip(..)) | None => {}
                }
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        ui.add_space(spacing::SPACE_1);
                        let style = crate::protocol::SpineListStyle {
                            caption: &caption,
                            holds_graph: false,
                            chip_live: false,
                            new_chart: None,
                            filter: None,
                            shows: &|row| row.role == SpineRole::Model,
                            senses_click: &|row| {
                                row.role != SpineRole::Model
                                    && crate::protocol::row_ask(&tables, row, false).is_some()
                            },
                            muted: &|_| false,
                            folds: true,
                            step_menu: &|_| None,
                        };
                        let listed = crate::protocol::spine_list_ui(ui, &spine, &style, mode);
                        protocol_doc.spine_drawn = listed.rows;
                        protocol_doc.list_menu = listed.list_menu;
                        protocol_doc.compact_chip = listed.compact_chip;
                        protocol_doc.expand_all_chip = listed.expand_all_chip;
                        compact_picked = listed.compact_picked;
                        expand_all_picked = listed.expand_all_picked;
                        fold_clicked = listed
                            .fold_clicked
                            .and_then(|i| spine.rows.get(i))
                            .and_then(|row| row.fold.clone());
                        rail_clicked = listed.clicked.or(listed.step_clicked).and_then(|i| {
                            let row = spine.rows.get(i)?;
                            crate::protocol::row_ask(&tables, row, listed.step_clicked.is_some())
                        });
                    });
            }
        });
    if compact_picked {
        protocol_doc.model.fold_state = compact_fold;
        ui.ctx().request_repaint();
    } else if expand_all_picked {
        protocol_doc.model.fold_state = expand_all_fold;
        ui.ctx().request_repaint();
    } else if let Some(fold) = fold_clicked {
        crate::protocol::apply_fold_to_state(&mut protocol_doc.model.fold_state, &fold);
        ui.ctx().request_repaint();
    }
    (rail_strip, drawn.response.rect, rail_clicked)
}

/// The model pane, framed with its header band, into the whole of `ui`: its empty state when
/// the model names no table, its item's body otherwise. While `adding` says sources are being added
/// to its Protocol, the pane is drawn but writes nothing.
///
/// Returns `true` when a file edit pause or discovery pass fired and may have run silver steps.
pub(super) fn draw_model_pane(
    ui: &mut egui::Ui,
    model: &mut ModelDoc,
    mode: Mode,
    adding: bool,
    requests: &mut Vec<Request>,
) -> bool {
    let key = PaneKey::new(crate::model_pane::MODEL);
    let ModelDoc { doc, items, .. } = model;
    let Some(pane) = items.get_mut(&key) else {
        chrome::orphan_pane(ui, key, mode);
        return false;
    };
    let subject = pane.subject(&*doc);
    let mut body = chrome::pane_frame(ui, &subject, true, mode);
    if let Some(empty) = &subject.empty_state {
        chrome::empty_state(&mut body, empty, mode);
    } else {
        // The pane is not a tile of the workspace's tree, so its widget ids hang off a fixed one.
        let tile = egui_tiles::TileId::from_u64(0);
        let mut cx = brightfield_workbench::ItemCtx::new(mode, key, tile, true, requests);
        pane.ui(doc, &mut body, &mut cx);
    }
    // An add rewrites the model file and the silver steps on its own worker, and this pane still
    // holds the model from before it, so an edit read or a pass folded in now would write over the
    // add's files. Both wait: an add that lands opens a new pane, and one that fails leaves this
    // one to take them up (`a_discovery_pass_waits_for_an_add_to_its_protocol`).
    if adding {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(DISCOVERY_POLL_MS));
        return false;
    }
    // The file view's pause, on the frame clock: a read that changed the model draws again at
    // once, and a pause still running draws again when it is out.
    let now_ms = (ui.input(|i| i.time) * 1000.0) as u64;
    let mut silver_maybe_ran = false;
    if doc.tick_file_edit(now_ms).is_some() {
        silver_maybe_ran = true;
        ui.ctx().request_repaint();
    }
    if doc.file_edit_armed() {
        let pause = std::time::Duration::from_millis(crate::model_pane::FILE_PAUSE_MS);
        ui.ctx().request_repaint_after(pause);
    }
    // Discovery's running pass, on its worker: a fold draws again at once, and a pass still running
    // is looked for again shortly.
    if doc.poll_discovery(now_ms).is_some() {
        silver_maybe_ran = true;
        ui.ctx().request_repaint();
    }
    if doc.discovering() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(DISCOVERY_POLL_MS));
    }
    silver_maybe_ran
}

/// How often a frame looks for discovery's running pass, in milliseconds.
const DISCOVERY_POLL_MS: u64 = 100;

impl MeridianApp {
    /// Whether the model pane holds what its file and the Protocol's tables do not yet: an edit
    /// in its file view not yet read or refused when it was, or a model read from one that no run
    /// has followed.
    pub(super) fn model_draft_unsaved(&self) -> bool {
        self.model
            .as_ref()
            .is_some_and(|m| m.doc.file_edit_unsaved() || m.doc.run_waiting())
    }

    /// Settle the model pane's draft, as Save does ([`crate::model_pane::ModelPane::save_draft`]),
    /// answering whether it was settled. A draft that does not read, or a run that fails, is said
    /// in a banner.
    pub(super) fn save_model_draft(&mut self, ctx: &egui::Context) -> bool {
        if !self.model_draft_unsaved() {
            return true;
        }
        let Some(dir) = self.model.as_ref().map(|m| m.doc.protocol.dir.clone()) else {
            return true;
        };
        if self.reference_joins.preview_runs_in(&dir) {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("save-model"),
                    Severity::Warning,
                    "Could not save the model yet",
                )
                .body("A reference-join preview is running in this Protocol. Try again once it finishes."),
            );
            ctx.request_repaint();
            return false;
        }
        self.join_workbench.worker.drain_dir(&dir);
        self.reference_joins.drain_dir(&dir);
        let Some(model) = self.model.as_mut() else {
            return true;
        };
        match model.doc.save_draft() {
            Ok(()) => {
                self.refresh_model_possible_copies();
                true
            }
            Err(why) => {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new("save-model"),
                        Severity::Error,
                        "Could not save the model",
                    )
                    .body(why),
                );
                ctx.request_repaint();
                false
            }
        }
    }

    /// Keep the model pane's file-view edit, not yet read or refused, as a version of the model
    /// file, in arcform's unsaved kind, writing no file: the model pane's half of a close without
    /// saving.
    /// A model already read, whose run is all that is owed, is in its file, and keeps itself.
    ///
    /// # Errors
    ///
    /// A window given no store, and a store that does not take the version.
    pub(super) fn keep_model_draft(&self) -> Result<(), String> {
        let Some(model) = self.model.as_ref().filter(|m| m.doc.file_edit_unsaved()) else {
            return Ok(());
        };
        let store = self
            .history
            .as_ref()
            .ok_or_else(|| crate::app::NO_STORE.to_string())?;
        let file = model.doc.protocol.dir.join(crate::discovery::MODEL_FILE);
        brightfield_protocol::record_unsaved(store, &file, model.doc.file_draft(), &[])
            .map_err(|e| e.reason().to_string())
    }

    /// The model pane's keys, while it is open: each binding the registry declares for a verb at
    /// the model altitude, gated exactly as [`Self::home_key`] is. Only those keys are taken, so
    /// `h`, `j`, `k` and `l` go on to the window's own handlers.
    pub(super) fn model_keys(&mut self, ctx: &egui::Context) {
        if !self.model.as_deref().is_some_and(ModelDoc::shown)
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
        {
            return;
        }
        let mut pressed = Vec::new();
        for verb in brightfield_keys::registry()
            .iter()
            .filter(|v| v.applies_at(Altitude::Model))
        {
            for spec in &verb.binding_specs {
                if consume_token(ctx, spec.keystrokes) {
                    pressed.push(verb.longname);
                }
            }
        }
        for longname in pressed {
            // A key whose pick is missing says so as a Global key does, and
            // performs nothing; a refusal that is not a missing need is the
            // reshape's own, said in its toast.
            if self.refuse_key(ctx, longname) {
                continue;
            }
            self.answered(longname);
            self.perform_model_verb(ctx, longname);
        }
    }

    /// Perform one of the model pane's verbs: a view verb changes the view, and a reshape verb
    /// acts on the selection and says what came of it in a toast.
    pub(super) fn perform_model_verb(&mut self, ctx: &egui::Context, longname: &str) {
        let Some(model) = self.model.as_mut() else {
            return;
        };
        ctx.request_repaint();
        if model.doc.perform(longname) {
            return;
        }
        let drain_dir = model
            .doc
            .reshape_writes_protocol_db(longname)
            .then(|| model.doc.protocol.dir.clone());
        let writes_db = drain_dir.is_some();
        if let Some(dir) = drain_dir {
            if self.reference_joins.preview_runs_in(&dir) {
                self.toasts.push(Toast::new(
                    Severity::Info,
                    "Wait for the reference-join preview to finish, then try again.",
                ));
                return;
            }
            self.join_workbench.worker.drain_dir(&dir);
            self.reference_joins.drain_dir(&dir);
        }
        let Some(model) = self.model.as_mut() else {
            return;
        };
        if let Some(dispatched) = model.doc.perform_reshape(longname) {
            self.report_model_dispatch(ctx, dispatched);
            if writes_db {
                self.refresh_model_possible_copies();
            }
        }
    }

    /// **Open the organise sheet over the model's joins**, as `o` and the palette do. Over a
    /// Protocol of fewer than two tables, or with no model, a toast says organising joins needs
    /// two sources, and nothing opens.
    pub fn open_organise_joins(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            return;
        }
        match self.model_pane().and_then(|pane| {
            crate::organise_joins::Organise::over_with_dir(&pane.model, Some(&pane.protocol.dir))
        }) {
            Some(sheet) => self.overlay = Some(Overlay::OrganiseJoins(Box::new(sheet))),
            None => self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    crate::protocol::ORGANISE_JOINS,
                    brightfield_keys::Need::Sources(2),
                ),
            )),
        }
        ctx.request_repaint();
    }

    /// The organise sheet's drawn button geometry while it is open: a test hook.
    #[must_use]
    pub fn organise_joins_drawn(&self) -> Option<&crate::organise_joins::OrganiseDrawn> {
        match &self.overlay {
            Some(Overlay::OrganiseJoins(sheet)) => Some(&sheet.drawn),
            _ => None,
        }
    }

    /// The organise sheet's rows while it is open, each as it reads and whether it is ticked: a
    /// test hook.
    #[must_use]
    pub fn organise_joins_rows(&self) -> Option<Vec<(String, bool)>> {
        match &self.overlay {
            Some(Overlay::OrganiseJoins(sheet)) => Some(
                sheet
                    .rows
                    .iter()
                    .map(|r| (r.label.clone(), r.kept))
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Open the own-files Protocol in `dir` again into the model pane, with the model its folder
    /// holds: the Protocol is run for that model ([`crate::own_files::reopen`]) and its joins are
    /// measured again as the pane opens. No folder is made, and no discovery pass runs.
    pub(super) fn reopen_model_pane(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        runner: crate::run::Runner,
        telemetry: ProtocolOpenTelemetry,
    ) {
        let read = crate::own_files::reopen(dir, &runner);
        self.land_model_pane(ctx, dir, read, runner, telemetry);
    }

    /// Take the own-files Protocol in `dir` that [`crate::own_files::reopen`] ran, on whichever
    /// thread, into the model pane, or say why it did not open.
    pub(super) fn land_model_pane(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        read: Result<crate::own_files::Reopened, String>,
        runner: crate::run::Runner,
        telemetry: ProtocolOpenTelemetry,
    ) {
        match read {
            Ok(crate::own_files::Reopened { protocol, refused }) => {
                let record_open = match telemetry {
                    ProtocolOpenTelemetry::User(how) => {
                        self.telemetry_open_how = how;
                        true
                    }
                    ProtocolOpenTelemetry::Internal => false,
                };
                let opened = self.open_model_pane_with(ctx, protocol, runner, false, record_open);
                // The pane holds the Protocol only when it opened; a failed open says why itself.
                if let (Some(path), true) = (refused, opened) {
                    self.note_refused_step_file(path);
                }
            }
            Err(e) => self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e),
        }
    }

    /// Open the model pane over an own-files Protocol, in place of whatever the window held: both
    /// documents are emptied and the pane takes the canvas. `runner` is the one the open ran the
    /// Protocol with, and the pane runs it again when the model is saved. `full_pass` starts
    /// discovery's full pass, for a model the open has just found from the sample.
    pub(super) fn open_model_pane(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
        runner: crate::run::Runner,
        full_pass: bool,
    ) {
        self.open_model_pane_with(ctx, protocol, runner, full_pass, true);
    }

    /// Open the model pane over `protocol`, returning `true` when [`crate::model_pane::ModelPane::open`]
    /// put the new pane in place and `false` when it failed and raised the error banner, leaving
    /// the window's existing document and restriction state untouched.
    pub(super) fn open_model_pane_with(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
        runner: crate::run::Runner,
        full_pass: bool,
        record_open: bool,
    ) -> bool {
        let dir = protocol.dir.clone();
        match crate::model_pane::ModelPane::open(protocol, runner) {
            Ok(doc) => {
                self.adopt_model_pane(ctx, doc, full_pass, record_open);
                true
            }
            Err(e) => {
                self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e);
                false
            }
        }
    }

    /// Take the model pane `doc`, read on whichever thread, into the window in place of what it
    /// held: the half of [`Self::open_model_pane_with`] after the read.
    pub(super) fn adopt_model_pane(
        &mut self,
        ctx: &egui::Context,
        mut doc: crate::model_pane::ModelPane,
        full_pass: bool,
        record_open: bool,
    ) {
        self.restricted = None;
        // A pane read afresh, as after a step back, may hold other tables than the last run made,
        // and no preview may have run to say so.
        self.run_changes = None;
        let dir = doc.protocol.dir.clone();
        doc.set_before_run(self.join_workbench.worker.drain_handle());
        doc.set_before_run_reference(self.reference_joins.drain_handle());
        // The open wrote the sample pass's model; the full pass lands while it shows.
        if full_pass {
            let discoverer = crate::discovery::Dovetail::new(doc.runner());
            doc.start_full_pass(discoverer);
        }
        self.notifications
            .dismiss(NotificationId::new("open-data-file"));
        let prev_staged = self.staged_protocol_dir();
        let same_dir = self
            .model
            .as_ref()
            .is_some_and(|m| m.doc.protocol.dir == dir)
            || self.own_protocol().is_some_and(|p| p.dir == dir);
        let preserved = same_dir.then(|| {
            let known = if let Some(model) = self.model.as_ref() {
                (model.known_stages.clone(), model.known_groups.clone())
            } else {
                let mut stages = std::collections::BTreeSet::new();
                let mut groups = std::collections::BTreeSet::new();
                for band in &self.protocol.doc.model.folded.bands {
                    stages.insert(band.id.clone());
                    for group in &band.groups {
                        groups.insert(group.id.clone());
                    }
                }
                (stages, groups)
            };
            (self.protocol.doc.model.fold_state.clone(), known)
        });
        if same_dir {
            self.keeping_same_protocol_tests_state(|window| window.adopt_boot(Boot::empty()));
        } else {
            self.adopt_boot(Boot::empty());
        }
        let (known_stages, known_groups) = if let Some((fold_state, known)) = preserved {
            self.protocol.doc.model.fold_state = fold_state;
            known
        } else {
            Default::default()
        };
        let first_source = doc.protocol.sources.tables.first().map(|t| t.file.clone());
        let tables = doc.protocol.sources.tables.len();
        let observed_run_copies = arc::spec::Manifest::load(&dir)
            .ok()
            .and_then(|manifest| crate::run::records_newest_first(&dir, &manifest.name).next())
            .map(|view| (view.run.run_id, view.run.possible_copies));
        self.model = Some(Box::new(ModelDoc {
            doc,
            items: crate::model_pane::model_registry().instantiate(),
            in_grid: None,
            last_run: None,
            observed_run_copies,
            last_run_said: None,
            grid_table: None,
            grid_join: None,
            behind_step: None,
            step_in_front: None,
            grid_before_run: false,
            places: crate::spine::OpenPlaces::default(),
            spine: None,
            reveal_spine: None,
            spine_model: None,
            step_readings: crate::step_loss::StepReadings::default(),
            spine_load_count: 0,
            known_stages,
            known_groups,
            join_warnings: std::collections::BTreeMap::new(),
            last_auto_expanded_run_id: None,
        }));
        // The canvas shows the model, so the ribbon shows the Model stage's commands rather
        // than Shape's, which a model with no grid open cannot take.
        self.ribbon
            .show_stage(brightfield_keys::ribbon::Stage::Model);
        self.say_possible_copies();
        self.discard_replaced_staged(prev_staged);
        self.remember_own_protocol(&dir, false);
        if record_open {
            if let Some(src) = first_source {
                self.record_telemetry_file_opened(&src);
            }
            self.note_first_file_opened();
        }
        if !self.suppress_open_toast {
            // The folder's name and not its path: even though toasts cap their width with wrapping
            // and let clicks pass through, a long path would still visually cover the workbench's
            // Quick Normalise buttons.
            self.toasts.push(Toast::new(
                Severity::Success,
                format!(
                    "Opened {} table{} as a Protocol in {}",
                    tables,
                    if tables == 1 { "" } else { "s" },
                    crate::data_grid::truncate(&display_name(&dir), OPENED_NAME_CHARS)
                ),
            ));
        }
        ctx.request_repaint();
    }

    /// Reload the open multi-table own-files Protocol's source files from disk,
    /// re-run its silver and downstream steps, and return to the same view
    /// (Model pane, table grid, or join grid) with all source tables, model
    /// diagram, and downstream steps preserved.
    pub(super) fn reload_model_protocol(&mut self, ctx: &egui::Context) {
        use brightfield_render::model_scene::Selection;
        let Some((dir, prev_view, prev_selected, prev_places, prev_grid_target, was_discovering)) =
            self.model.as_ref().map(|m| {
                let target = match (&m.grid_table, &m.grid_join) {
                    (Some(table), _) => Some(Selection::Dataset(table.clone())),
                    (_, Some(join)) => Some(Selection::Relationship(join.clone())),
                    (None, None) => None,
                };
                (
                    m.doc.protocol.dir.clone(),
                    m.doc.view,
                    m.doc.focus.selected.clone(),
                    m.places.clone(),
                    target,
                    m.doc.discovering(),
                )
            })
        else {
            return;
        };
        if self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        if self.runs_folder(&dir) {
            self.say_protocol_open_failed(
                ctx,
                &dir.to_string_lossy(),
                "A run is writing into this Protocol's folder. Reload once it finishes."
                    .to_string(),
            );
            return;
        }
        if crate::own_files::reopen_running(&dir) {
            self.say_protocol_open_failed(
                ctx,
                &dir.to_string_lossy(),
                "This Protocol is still opening from an earlier ask. Reload once that finishes."
                    .to_string(),
            );
            return;
        }
        let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary) else {
            self.say_protocol_open_failed(
                ctx,
                &dir.to_string_lossy(),
                "Brightfield cannot run Protocols in this window.".to_string(),
            );
            return;
        };
        let preserved_chrome = (
            self.collapsed.clone(),
            self.spine_width,
            self.inspector_open.clone(),
            self.grid_sort,
            self.open_doc_id.clone(),
            self.canvas_holds.clone(),
        );
        let preserved_fold = self.protocol.doc.model.fold_state.clone();
        let preserved_known = self
            .model
            .as_ref()
            .map(|m| (m.known_stages.clone(), m.known_groups.clone()));
        self.join_workbench.worker.drain_dir(&dir);
        self.reference_joins.drain_dir(&dir);
        // A reload is no new open: the ribbon keeps the tab the analyst left it on.
        let ribbon = self.ribbon;
        let reloaded = match crate::own_files::reload_multi_table(&dir, &runner) {
            Ok(reloaded) => reloaded,
            Err(e) => {
                self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e);
                return;
            }
        };
        if !self.open_model_pane_with(ctx, reloaded.protocol, runner, was_discovering, false) {
            return;
        }
        self.protocol.doc.model.fold_state = preserved_fold;
        if let (Some(model), Some((known_stages, known_groups))) =
            (self.model.as_mut(), preserved_known)
        {
            model.known_stages = known_stages;
            model.known_groups = known_groups;
        }
        if let Some(path) = reloaded.refused {
            self.note_refused_step_file(path);
        }
        let restore_grid = if let Some(model) = self.model.as_mut() {
            model.doc.view = prev_view;
            if let Some(sel) = prev_selected {
                let exists = match &sel {
                    Selection::Dataset(name) => {
                        model.doc.model.datasets.iter().any(|d| d.name == *name)
                    }
                    Selection::Relationship(name) => model
                        .doc
                        .model
                        .relationships
                        .iter()
                        .any(|r| r.name == *name),
                };
                if exists {
                    model.doc.focus.selected = Some(sel);
                }
            }
            for place in prev_places.places() {
                if model.has_place(place) {
                    model.places.open(place.clone());
                }
            }
            if let Some(cur) = prev_places
                .current_place()
                .filter(|place| model.has_place(place))
            {
                model.places.open(cur.clone());
            }
            prev_grid_target.filter(|target| match target {
                Selection::Dataset(name) => {
                    crate::model_inspector::materialised(&model.doc.model, name)
                        || crate::model_inspector::table_exists(&model.doc.protocol.dir, name)
                            .unwrap_or(false)
                }
                Selection::Relationship(name) => model
                    .doc
                    .model
                    .relationships
                    .iter()
                    .any(|r| r.name == *name),
            })
        } else {
            None
        };
        if let Some(target) = restore_grid {
            if self.open_model_in_grid(ctx, &target) {
                self.grid_sort = preserved_chrome.3;
                self.open_doc_id = preserved_chrome.4;
                match preserved_chrome.5 {
                    super::CanvasHolds::View { view, .. } => {
                        if let Some(node) = self.protocol.doc.model.table().cloned() {
                            self.canvas_holds = super::CanvasHolds::View { node, view };
                        }
                    }
                    super::CanvasHolds::Chart => {
                        self.canvas_holds = super::CanvasHolds::Chart;
                    }
                    super::CanvasHolds::Dashboard { node, .. } => {
                        if let Some(table) = self.protocol.doc.model.table().cloned() {
                            self.canvas_holds = super::CanvasHolds::Dashboard { node, table };
                        }
                    }
                    super::CanvasHolds::Step { step } => {
                        self.open_model_step(ctx, &step);
                    }
                    _ => {}
                }
                self.settled_canvas = self.canvas_holds.clone();
            }
        }
        self.ribbon = ribbon;
        self.collapsed = preserved_chrome.0;
        self.spine_width = preserved_chrome.1;
        self.inspector_open = preserved_chrome.2;
        self.sync_places();
        if let Some(err) = reloaded.run_error {
            self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), err);
        }
        self.retitle(ctx);
        ctx.request_repaint();
    }

    /// Whether the model pane is waiting behind the grid, which holds rows opened from it.
    pub(super) fn model_behind_grid(&self) -> bool {
        self.model.as_ref().is_some_and(|m| m.in_grid.is_some())
    }

    /// Whether the model pane is waiting behind the grid. A test hook.
    #[must_use]
    pub fn is_model_behind_grid(&self) -> bool {
        self.model_behind_grid()
    }

    /// The model's table whose rows the grid holds over the waiting model pane, if one does. A
    /// test hook.
    #[must_use]
    pub fn model_grid_table(&self) -> Option<&str> {
        self.model.as_ref()?.grid_table.as_deref()
    }

    /// Carry out one of the model inspector's actions: the pane takes the edits and the view
    /// change, and the window opens rows in the grid and says what came of it in a toast.
    pub fn perform_model_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::model_inspector::ModelAction,
    ) {
        if self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        let writes_db = action.writes_protocol_db();
        if writes_db {
            if let Some(dir) = self.model.as_ref().map(|m| m.doc.protocol.dir.clone()) {
                if self.reference_joins.preview_runs_in(&dir) {
                    self.toasts.push(Toast::new(
                        Severity::Info,
                        "Wait for the reference-join preview to finish, then try again.",
                    ));
                    ctx.request_repaint();
                    return;
                }
                self.join_workbench.worker.drain_dir(&dir);
                self.reference_joins.drain_dir(&dir);
            }
        }
        let Some(model) = self.model.as_mut() else {
            return;
        };
        let dispatched = model.doc.dispatch(action);
        self.report_model_dispatch(ctx, dispatched);
        if writes_db {
            self.refresh_model_possible_copies();
        }
    }

    /// Carry out the organise sheet's changes: the model pane's own Keep and Drop, applied in
    /// order with one save and one run ([`crate::model_pane::ModelPane::apply_joins`]), each
    /// reported as the pane reports it; one the model refuses leaves the others.
    pub(super) fn apply_organised_joins(
        &mut self,
        ctx: &egui::Context,
        actions: &[crate::model_inspector::ModelAction],
    ) {
        if actions.is_empty() || self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        let writes_db = actions
            .iter()
            .any(crate::model_inspector::ModelAction::writes_protocol_db);
        if writes_db {
            if let Some(dir) = self.model.as_ref().map(|m| m.doc.protocol.dir.clone()) {
                if self.reference_joins.preview_runs_in(&dir) {
                    self.toasts.push(Toast::new(
                        Severity::Info,
                        "Wait for the reference-join preview to finish, then try again.",
                    ));
                    ctx.request_repaint();
                    return;
                }
                self.join_workbench.worker.drain_dir(&dir);
                self.reference_joins.drain_dir(&dir);
            }
        }
        let Some(model) = self.model.as_mut() else {
            return;
        };
        for answer in model.doc.apply_joins(actions) {
            self.report_model_dispatch(ctx, answer);
        }
        if writes_db {
            self.refresh_model_possible_copies();
        }
    }

    /// Refresh the open model pane's observed possible copies from the newest
    /// run record in its folder and sync the warning banner, leaving a
    /// dismissed banner dismissed when the run id and file list have not
    /// changed. When a table grid is open over the same folder (with the model
    /// pane waiting behind it), updates the grid's protocol model as well so
    /// the banner reflects the new run immediately and after `back_to_model`.
    pub(super) fn refresh_model_possible_copies(&mut self) {
        let Some(model) = self.model.as_mut() else {
            return;
        };
        let dir = model.doc.protocol.dir.clone();
        let observed = arc::spec::Manifest::load(&dir)
            .ok()
            .and_then(|manifest| crate::run::records_newest_first(&dir, &manifest.name).next())
            .map(|view| (view.run.run_id, view.run.possible_copies));
        model.observed_run_copies.clone_from(&observed);
        let same_dir = self
            .protocol
            .doc
            .model
            .manifest_dir()
            .is_some_and(|held| held == dir)
            || self
                .protocol
                .doc
                .model
                .source()
                .is_some_and(|source| source.dir == dir);
        if same_dir {
            self.protocol.doc.model.set_observed_run_copies(observed);
        }
        self.say_possible_copies();
    }

    /// Say what came of a model action in a toast, or open the rows it names in the grid. A picker
    /// that opened is drawn in the inspector, and needs no toast.
    pub(super) fn report_model_dispatch(
        &mut self,
        ctx: &egui::Context,
        dispatched: crate::model_pane::Dispatched,
    ) {
        let (severity, said) = match dispatched {
            crate::model_pane::Dispatched::Done(said) => (Severity::Success, said),
            crate::model_pane::Dispatched::Picking(_) => {
                ctx.request_repaint();
                return;
            }
            crate::model_pane::Dispatched::Failed(said) => (Severity::Error, said),
            crate::model_pane::Dispatched::OpenInGrid(target) => {
                self.open_model_in_grid(ctx, &target);
                return;
            }
            crate::model_pane::Dispatched::MaterialiseJoin(name) => {
                self.open_model_in_grid(
                    ctx,
                    &brightfield_render::model_scene::Selection::Relationship(name),
                );
                return;
            }
            crate::model_pane::Dispatched::AcceptReferenceJoin(req) => {
                if let Some(dir) = self.model.as_ref().map(|m| m.doc.protocol.dir.clone()) {
                    self.request_reference_join(ctx, dir, *req);
                }
                return;
            }
            crate::model_pane::Dispatched::UndoReferenceJoin => {
                self.undo_last_reference_join(ctx);
                return;
            }
        };
        self.toasts.push(Toast::new(severity, said));
        ctx.request_repaint();
    }

    /// Reload `self.model` from `model.ossie.yaml` on disk when the open model
    /// pane holds the Protocol in `dir`, invalidating its cached spine so the
    /// navigator rail reflects synced join relationships and materialised steps.
    pub(super) fn reload_open_model_from_disk(&mut self, dir: &std::path::Path) {
        let Some(model_doc) = self.model.as_mut() else {
            return;
        };
        if model_doc.doc.protocol.dir != dir {
            return;
        }
        if model_doc.doc.reload_from_disk().is_ok() {
            model_doc.invalidate_spine();
        }
    }

    /// **Open the rows `target` names in the grid**, with the model pane kept behind it: a
    /// table's silver rows, or a join materialised as a first-class Spine step, opened as an
    /// opened Parquet file is, so its dashboard, charts, filters, and downstream operations are
    /// recorded directly into the Protocol manifest. The canvas draws the way back to the model
    /// above it ([`Self::back_to_model`]).
    ///
    /// Answers whether the rows opened. When they cannot be, a banner says why and the pane stays.
    pub fn open_model_in_grid(
        &mut self,
        ctx: &egui::Context,
        target: &brightfield_render::model_scene::Selection,
    ) -> bool {
        if matches!(
            target,
            brightfield_render::model_scene::Selection::Relationship(_)
        ) && self
            .model
            .as_ref()
            .is_some_and(|m| self.reference_joins.preview_runs_in(&m.doc.protocol.dir))
        {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Wait for the reference-join preview to finish, then try again.",
            ));
            ctx.request_repaint();
            return false;
        }
        let Some(mut model) = self.model.take() else {
            return false;
        };
        if matches!(
            target,
            brightfield_render::model_scene::Selection::Relationship(_)
        ) {
            self.join_workbench
                .worker
                .drain_dir(&model.doc.protocol.dir);
            self.reference_joins.drain_dir(&model.doc.protocol.dir);
        }
        let resolved_table: Result<String, String> = match target {
            brightfield_render::model_scene::Selection::Dataset(name) => Ok(name.clone()),
            brightfield_render::model_scene::Selection::Relationship(rel_name) => {
                let dir = model.doc.protocol.dir.clone();
                let runner = self
                    .runner
                    .clone()
                    .unwrap_or_else(|| model.doc.runner().clone());
                match model
                    .doc
                    .model
                    .relationships
                    .iter()
                    .find(|r| r.name == *rel_name)
                    .cloned()
                {
                    None => Err(format!("The model has no join named {rel_name}.")),
                    Some(rel) => {
                        let existing_step_in_manifest =
                            rel.meta.materialised_step.as_deref().and_then(|s| {
                                let in_manifest =
                                    arc::spec::Manifest::load(&dir).ok().is_some_and(|m| {
                                        m.leaves()
                                            .into_iter()
                                            .any(|st| st.name.eq_ignore_ascii_case(s))
                                    });
                                in_manifest.then(|| s.to_string())
                            });
                        let reusable_step = existing_step_in_manifest.as_deref().and_then(|s| {
                            crate::join_sync::recorded_step_matches_relationship(&dir, s, &rel)
                                .then(|| s.to_string())
                        });
                        if let Some(step_name) = reusable_step {
                            let ensure_table =
                                if crate::model_inspector::table_exists(&dir, &step_name)
                                    .unwrap_or(false)
                                {
                                    Ok(())
                                } else {
                                    let res = crate::own_files::run_preview(&dir, &runner);
                                    self.step_pane.snap_revision =
                                        self.step_pane.snap_revision.wrapping_add(1);
                                    res
                                };
                            ensure_table.map(|()| step_name)
                        } else {
                            let cfg = crate::join_sync::JoinCommitConfig::from_relationship(&rel);
                            if let Some(existing_step) = existing_step_in_manifest.as_deref() {
                                match crate::join_sync::check_rewrite_schema_guard(
                                    &dir,
                                    existing_step,
                                    &cfg,
                                ) {
                                    Ok(
                                        crate::join_sync::SchemaGuardResult::NeedsConfirmation {
                                            removed_columns,
                                            affected_steps,
                                            affected_charts,
                                        },
                                    ) => {
                                        let warning =
                                            super::join_workbench::format_schema_guard_warning(
                                                &removed_columns,
                                                &affected_steps,
                                                &affected_charts,
                                            );
                                        model.doc.focus.selected = Some(
                                            brightfield_render::model_scene::Selection::Relationship(
                                                rel_name.clone(),
                                            ),
                                        );
                                        self.model = Some(model);
                                        self.set_pending_model_rewrite_warning(
                                            rel_name.clone(),
                                            existing_step.to_string(),
                                            cfg,
                                            warning,
                                        );
                                        ctx.request_repaint();
                                        return false;
                                    }
                                    Ok(crate::join_sync::SchemaGuardResult::Ok) => {}
                                    Err(err) => {
                                        self.model = Some(model);
                                        self.notifications.raise(
                                            Notification::new(
                                                NotificationId::new("open-model-grid"),
                                                Severity::Error,
                                                "Could not check this join before rewriting it",
                                            )
                                            .body(crate::app::banner_error(&err)),
                                        );
                                        ctx.request_repaint();
                                        return false;
                                    }
                                }
                            }
                            crate::join_sync::materialise_model_join(
                                &runner,
                                &dir,
                                &model.doc.model,
                                rel_name,
                                &cfg,
                            )
                            .and_then(|(updated, res)| {
                                model.doc.adopt_model_update(updated)?;
                                model.invalidate_spine();
                                Ok(res.step_name)
                            })
                        }
                    }
                }
            }
        };
        let opened = resolved_table.and_then(|table_name| {
            let selection = brightfield_render::model_scene::Selection::Dataset(table_name.clone());
            model
                .doc
                .grid_snapshot(&selection)
                .and_then(|path| crate::data_file::open_in_mode(&path.to_string_lossy(), self.mode))
                .map(|opened| (table_name, opened))
        });
        match opened {
            Ok((table_name, mut opened)) => {
                // The grid is the Protocol's own, as the grid of a Protocol of one source is:
                // what a Save writes for it goes into the Protocol's folder, never into the
                // folder its rows were copied to, which holds data only. Both model tables and
                // materialised join steps are first-class manifest steps, so views and operations
                // kept on them record into the Protocol's manifest.
                opened.protocol.dir.clone_from(&model.doc.protocol.dir);
                opened.protocol.model_grid = Some(crate::one_step::ModelGrid::Table);
                // The chart saved for these rows, when one was, from the file a Save writes. One
                // that will not be read does not keep the rows from opening: they open on their grid,
                // with their generated chart under Chart, and a warning names the file. The document remembers it was
                // not adopted, so a Save replaces it with what is shown, keeping its text as a
                // version, and nothing is placed into it.
                let chart = opened.protocol.chart_file();
                let legacy_join_charts = match target {
                    brightfield_render::model_scene::Selection::Relationship(rel_name) => vec![
                        brightfield_model::panel_capture::join_dashboard_file(
                            &model.doc.protocol.dir,
                            rel_name,
                        ),
                        brightfield_model::panel_capture::join_panel_file(
                            &model.doc.protocol.dir,
                            rel_name,
                        ),
                    ],
                    brightfield_render::model_scene::Selection::Dataset(_) => Vec::new(),
                };
                let (has_saved_chart, unread) = match Boot::read_saved_chart_tried_with_fallbacks(
                    &mut opened,
                    &legacy_join_charts,
                    self.mode,
                ) {
                    Ok(saved) => (saved, None),
                    Err(err) => (false, Some(err)),
                };
                let dismissed_possible_copies = self.last_possible_copies.clone().filter(|_| {
                    !self.notifications.iter().any(|n| {
                        n.id == NotificationId::new(super::notices::POSSIBLE_COPIES_BANNER)
                    })
                });
                let preserved_fold = self.protocol.doc.model.fold_state.clone();
                let mut boot = Boot::of_opened_file(opened);
                if has_saved_chart {
                    boot.opening = super::OpeningSurface::AuthoredDashboard;
                }
                self.keeping_same_protocol_tests_state(|window| window.adopt_boot(boot));
                self.protocol.doc.model.fold_state = preserved_fold;
                // The rows open in the grid, as the status band and the crumbs name them, with
                // the generated chart a press of Chart away. A chart saved for them is what the
                // analyst last made of them, and opens instead.
                if !has_saved_chart {
                    if let Some(node) = self.protocol.doc.model.table().cloned() {
                        self.canvas_holds = super::CanvasHolds::View {
                            node,
                            view: crate::protocol::NodeView::Grid,
                        };
                        self.settled_canvas = self.canvas_holds.clone();
                    }
                }
                let id = remembered_id(
                    &model
                        .doc
                        .protocol
                        .dir
                        .join(arc::spec::MANIFEST_FILENAME)
                        .to_string_lossy(),
                );
                self.restore_grid_view(&id);
                let unread_banner = NotificationId::new("model-grid-chart-unread");
                match unread {
                    Some((tried, e)) => {
                        // A Save writes `chart`; the file that would not read may be the older
                        // `panels/` one, and the banner names that.
                        self.charts.doc.set_unread_chart(chart.clone());
                        self.notifications.raise(
                            Notification::new(
                                unread_banner,
                                Severity::Warning,
                                "Could not read the saved chart for these rows",
                            )
                            .body(format!(
                                "These rows open on their grid, with a generated chart under Chart, \
                                 in place of {}. Saving replaces that file, and the old chart is kept in \
                                 Versions. {e}",
                                tried.display()
                            )),
                        );
                    }
                    None => {
                        self.notifications.dismiss(unread_banner);
                    }
                }
                self.charts.doc.set_views_are_steps(true);
                let showing = format!("Table {table_name}");
                model.grid_table = Some(table_name);
                model.grid_join = None;
                model.behind_step = None;
                model.step_in_front = None;
                model.grid_before_run = false;
                if let Some((run_id, copies)) = self.protocol.doc.model.observed_run_copies() {
                    model.observed_run_copies = Some((run_id.to_string(), copies.to_vec()));
                }
                model.in_grid = Some(showing);
                self.model = Some(model);
                let current_possible_copies = self.current_possible_copies();
                if dismissed_possible_copies.is_some()
                    && current_possible_copies == dismissed_possible_copies
                {
                    self.notifications
                        .dismiss(NotificationId::new(super::notices::POSSIBLE_COPIES_BANNER));
                    self.last_possible_copies = dismissed_possible_copies;
                } else {
                    self.say_possible_copies();
                }
                self.notifications
                    .dismiss(NotificationId::new("open-model-grid"));
                self.dismiss_last_run_banners();
                ctx.request_repaint();
                true
            }
            Err(e) => {
                self.model = Some(model);
                eprintln!("could not open these rows in the grid: {e}");
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new("open-model-grid"),
                        Severity::Error,
                        "Could not open these rows in the grid",
                    )
                    .body(crate::app::banner_error(&e)),
                );
                ctx.request_repaint();
                false
            }
        }
    }

    /// **Open `step` of the model's Protocol on the canvas**, its SQL beside its output, with the
    /// pane waiting behind it as it waits behind a table's rows. The grid of a table the step
    /// makes or reads is opened first when none is, since its document is what lays the
    /// Protocol's steps out; over a grid already open the canvas moves alone, and unsaved chart
    /// edits stay where they are. Answers whether the step is on the canvas.
    pub(super) fn open_model_step(&mut self, ctx: &egui::Context, step: &str) -> bool {
        if self.model_behind_grid()
            && !self.protocol.doc.model.knows_step(step)
            && !self.back_to_model()
        {
            return false;
        }
        let banner = NotificationId::new("open-model-step");
        if !self.model_behind_grid() {
            let Some(model) = self.model.as_mut() else {
                return false;
            };
            let tables = model.tables_beside_step(step, &mut self.protocol.doc.model.fold_state);
            if tables.is_empty() {
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not open this step").body(
                        format!(
                            "This Protocol has no tables to show {step} beside yet. Run the \
                             Protocol, then open the step again."
                        ),
                    ),
                );
                ctx.request_repaint();
                return false;
            }
            // The grid refuses a table it cannot draw, which is no reason to refuse the step: the
            // next one stands behind it instead.
            let opened = tables.into_iter().any(|table| {
                self.open_model_in_grid(
                    ctx,
                    &brightfield_render::model_scene::Selection::Dataset(table),
                )
            });
            if !opened {
                return false;
            }
        }
        if !self.protocol.doc.model.knows_step(step) {
            return false;
        }
        self.notifications.dismiss(banner);
        self.protocol.doc.model.select_step(step.to_string());
        self.graph_reached_from = None;
        if !matches!(self.canvas_holds, super::CanvasHolds::Step { .. }) {
            if let Some(model) = self.model.as_mut() {
                model.behind_step = Some(self.canvas_holds.clone());
            }
        }
        self.canvas_holds = super::CanvasHolds::Step {
            step: step.to_string(),
        };
        ctx.request_repaint();
        true
    }

    /// **Go back from a step to the rows it opened over**, when `place` is those rows: the grid's
    /// document stayed in place behind the step, so the canvas moves alone, to the grid or the chart
    /// it held, and unsaved edits there are as they were left. Answers `false`, moving nothing,
    /// for any other place, and once the grid has moved on to a derived table, whose rows are not
    /// the place's. [`Self::settle_canvas_behind_step`] then reads the rows again if a run landed.
    pub(super) fn back_to_rows_behind_step(
        &mut self,
        ctx: &egui::Context,
        place: &crate::spine::ModelPlace,
    ) -> bool {
        let over_them = self.model_behind_grid()
            && matches!(self.canvas_holds, super::CanvasHolds::Step { .. })
            && !self.holds_a_moved_node()
            && self
                .model
                .as_ref()
                .is_some_and(|m| m.place_behind_a_step() == *place);
        let Some(node) = self
            .protocol
            .doc
            .model
            .table()
            .filter(|_| over_them)
            .cloned()
        else {
            return false;
        };
        self.graph_reached_from = None;
        let held = self.model.as_ref().and_then(|m| m.behind_step.clone());
        self.canvas_holds = held
            .filter(|holds| {
                matches!(
                    holds,
                    super::CanvasHolds::View { .. }
                        | super::CanvasHolds::Dashboard { .. }
                        | super::CanvasHolds::Draft { .. }
                        | super::CanvasHolds::Chart
                ) && self.canvas_is_held(holds)
            })
            .unwrap_or(super::CanvasHolds::View {
                node,
                view: crate::protocol::NodeView::Grid,
            });
        ctx.request_repaint();
        true
    }

    /// Say that `table` keeps what `kept` names over rows from before the last run, and how to
    /// see the new ones: from the Model where the Protocol has one, by Reload data over a single
    /// file, and by another run for a table neither of them reads.
    pub(super) fn say_rows_before_run(
        &mut self,
        table: &str,
        kept: super::node_move::KeptOverOldRows,
    ) {
        use super::node_move::KeptOverOldRows;
        let (holds, first) = match kept {
            KeptOverOldRows::Edits => ("It holds unsaved edits", "Save or undo the edits"),
            KeptOverOldRows::Selection => (
                "It holds a selection made on a chart",
                "Clear or keep the selection",
            ),
            KeptOverOldRows::Marks => ("It shows its marked rows alone", "Show every row"),
            KeptOverOldRows::Control => {
                ("One of its controls has been changed", "Note how it is set")
            }
        };
        if kept == KeptOverOldRows::Control {
            self.charts.doc.note_control_told();
        }
        let source = self.protocol.doc.model.source();
        let how = if self.moved.is_some() || source.is_some_and(|source| source.through_arc) {
            "run the Protocol again"
        } else if self.model.is_some() {
            "open the table again from the Model"
        } else {
            "choose Reload data"
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(GRID_BEFORE_RUN),
                Severity::Warning,
                format!("{table} shows rows from before the last run"),
            )
            .body(format!(
                "{holds}, so its rows were not read again. {first}, then {how} to see the new \
                 rows."
            )),
        );
    }

    /// Say that the open `panel` still draws the rows from before the last run.
    pub(super) fn say_panel_before_run(&mut self, panel: &str) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(GRID_BEFORE_RUN),
                Severity::Warning,
                format!("{panel} shows rows from before the last run"),
            )
            .body("Go back to the gallery and open it again to see the new rows."),
        );
    }

    /// **Settle what a step was left for**, once a frame and before the canvas is followed, so it
    /// holds for each way out of a step: its row, its place, its close, and its header's Grid and
    /// Chart.
    ///
    /// After a run the table behind the step is opened again for its new rows, on the grid or
    /// chart asked for. One with unsaved edits keeps them, over the rows from before the run, and
    /// a banner says so. The grid of another table a run has made is opened from the model, as
    /// a row opens one, so the places and the status band name it; when unsaved edits hold the
    /// table behind, or the grid cannot draw the other, the step stays.
    pub(super) fn settle_canvas_behind_step(&mut self, ctx: &egui::Context) {
        use super::CanvasHolds;
        use brightfield_render::model_scene::Selection;
        if self.closing || !self.model_behind_grid() {
            return;
        }
        let wanted = self.canvas_holds.clone();
        let Some(model) = self.model.as_mut() else {
            return;
        };
        match &wanted {
            CanvasHolds::Step { step } => {
                model.step_in_front = Some(step.clone());
                return;
            }
            // The graph and a report show no rows, and are left for them later.
            CanvasHolds::Graph | CanvasHolds::Report { .. } => return,
            CanvasHolds::View { .. }
            | CanvasHolds::Dashboard { .. }
            | CanvasHolds::Draft { .. }
            | CanvasHolds::Chart => {}
        }
        model.behind_step = Some(wanted.clone());
        let Some(step) = model.step_in_front.take() else {
            return;
        };
        let model_before_run = model.grid_before_run;
        let behind = model.grid_table.clone();
        let dir = model.doc.protocol.dir.clone();
        let moved = self.holds_a_moved_node();
        let before_run = self.moved_rows_before_run().unwrap_or(model_before_run);
        let graph = &self.protocol.doc.model;
        let (table, held) = match &wanted {
            CanvasHolds::View { node, .. } if moved || graph.table() != Some(node) => (
                Some(graph.label_of(node).unwrap_or(node).to_string()),
                graph.table() == Some(node),
            ),
            _ if moved => return,
            _ => (behind.clone(), true),
        };
        // The canvas moves alone to what the window holds, and to a table no run has made, whose
        // preview is the grid's own to show.
        let Some(table) = table.filter(|table| {
            (before_run || !held)
                && crate::model_inspector::table_exists(&dir, table).unwrap_or(false)
        }) else {
            return;
        };
        if let Some(kept) = held.then(|| self.kept_over_old_rows()).flatten() {
            self.say_rows_before_run(&table, kept);
            return;
        }
        let view = held.then(|| self.view_to_carry(self.protocol.doc.model.columns()));
        let asked = self.step_loss.take_ask();
        if !self.back_to_model() {
            self.protocol.doc.model.select_step(step.clone());
            self.canvas_holds = CanvasHolds::Step { step };
            return;
        }
        if !self.open_model_in_grid(ctx, &Selection::Dataset(table)) {
            // The step goes back over the rows it was over, whose opening clears the banner that
            // says why the grid cannot show these, so the banner is put up again after.
            let id = NotificationId::new("open-model-grid");
            let why = self.notifications.iter().find(|n| n.id == id).cloned();
            if let Some(behind) = behind {
                self.open_model_in_grid(ctx, &Selection::Dataset(behind));
            }
            self.open_model_step(ctx, &step);
            if let Some(why) = why {
                self.notifications.raise(why);
            }
            return;
        }
        if let Some(view) = view {
            self.put_view_back(view);
        }
        if matches!(wanted, CanvasHolds::View { .. }) {
            if let Some(node) = self.protocol.doc.model.table().cloned() {
                self.step_loss.ask_again(asked, &node);
                self.canvas_holds = CanvasHolds::View {
                    node,
                    view: crate::protocol::NodeView::Grid,
                };
            }
        } else if self.canvas_is_held(&wanted) {
            self.canvas_holds = wanted;
        }
        self.settled_canvas = self.canvas_holds.clone();
    }

    /// **Go back from the grid to the model pane** it was opened from: the grid's document goes,
    /// and the pane is on the canvas again as it was left, over the same Protocol folder. Evicted
    /// uncommitted edits are quietly preserved in Versions history rather than blocking navigation.
    pub fn back_to_model(&mut self) -> bool {
        if !self.model_behind_grid() {
            return false;
        }
        let banner = NotificationId::new(GRID_UNSAVED);
        if self.has_evictable_chart_or_editor_work() {
            if let Err(why) = self.keep_unsaved_chart_and_editor() {
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Warning,
                        "Could not keep unsaved edits in Versions",
                    )
                    .body(super::closing::unsaved_not_kept_words(
                        &why,
                        "returning to the model",
                    ))
                    .actions(super::closing::unsaved_actions()),
                );
                return false;
            }
            self.drop_evictable_editor_buffer();
        }
        self.notifications.dismiss(banner);
        self.dismiss_last_run_banners();
        let Some(mut model) = self.model.take() else {
            return false;
        };
        if let Some((run_id, copies)) = self.protocol.doc.model.observed_run_copies() {
            model.observed_run_copies = Some((run_id.to_string(), copies.to_vec()));
        }
        let dismissed_possible_copies = self.last_possible_copies.clone().filter(|_| {
            !self
                .notifications
                .iter()
                .any(|n| n.id == NotificationId::new(super::notices::POSSIBLE_COPIES_BANNER))
        });
        let preserved_fold = self.protocol.doc.model.fold_state.clone();
        let preserved_ref_undo = self.reference_joins.take_undo_for(&model.doc.protocol.dir);
        self.keeping_same_protocol_tests_state(|window| {
            window.keeping_step_sql(|window| window.adopt_boot(Boot::empty()))
        });
        self.protocol.doc.model.fold_state = preserved_fold;
        self.join_workbench.clear_grid_state();
        self.charts.doc.ephemeral_grid_condition = None;
        model.in_grid = None;
        model.grid_table = None;
        model.grid_join = None;
        model.behind_step = None;
        model.step_in_front = None;
        model.grid_before_run = false;
        model.doc.forget_raster();
        self.model = Some(model);
        self.reference_joins.restore_undo(preserved_ref_undo);
        self.last_possible_copies = dismissed_possible_copies;
        self.say_possible_copies();
        self.ribbon
            .show_stage(brightfield_keys::ribbon::Stage::Model);
        true
    }

    /// The model pane's document, while the window holds one.
    #[must_use]
    pub fn model_pane(&self) -> Option<&crate::model_pane::ModelPane> {
        self.model.as_ref().map(|model| &model.doc)
    }

    /// The rows of the spine the model pane holds, as last built on a frame: `None` before one
    /// has been, or while the window holds no model pane. A test hook; it reads what is held,
    /// not what was drawn.
    #[must_use]
    pub fn model_spine_rows(&self) -> Option<Vec<crate::protocol::SpineRow>> {
        let spine = self.model.as_ref()?.spine.as_ref()?;
        Some(spine.spine.rows.clone())
    }

    /// Number of times `ModelDoc::spine` loaded `agent_protocol_inputs` from
    /// disk for the current model pane (a test hook verifying cache stability).
    #[must_use]
    pub fn model_spine_load_count(&self) -> u64 {
        self.model.as_ref().map_or(0, |m| m.spine_load_count)
    }

    /// The model pane's document, mutably — the seam a test or a later verb saves a model
    /// through.
    pub fn model_pane_mut(&mut self) -> Option<&mut crate::model_pane::ModelPane> {
        self.model.as_mut().map(|model| &mut model.doc)
    }

    /// Run the whole Protocol the model pane is over, from Run in its window: through arc, as a
    /// run the analyst asked for, and waited on as the pane's own runs are. Its record, found by
    /// the manifest's name, is kept on the pane ([`Self::model_pane_run`]), and a toast or a
    /// banner says how it went.
    pub(super) fn run_model_protocol(&mut self, ctx: &egui::Context) -> bool {
        let banner = NotificationId::new("run-protocol");
        let Some(dir) = self.model.as_ref().map(|m| m.doc.protocol.dir.clone()) else {
            return false;
        };
        if self.reference_joins.preview_runs_in(&dir) {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Wait for the reference-join preview to finish, then try again.",
            ));
            ctx.request_repaint();
            return true;
        }
        self.join_workbench.worker.drain_dir(&dir);
        self.reference_joins.drain_dir(&dir);
        self.cancel_model_run_secrets();
        self.refresh_saved_databases();
        let loaded_manifest = arc::spec::Manifest::load(&dir).ok();
        let read_only = loaded_manifest
            .as_ref()
            .map(|manifest| self.read_only_connections_for(&dir, manifest))
            .unwrap_or_default();
        let name = loaded_manifest
            .as_ref()
            .map_or_else(|| display_name(&dir), |m| m.name.clone());
        let Some(model) = self.model.as_mut() else {
            return false;
        };
        let finished = match model.doc.run_whole_with_read_only(read_only) {
            Ok(finished) => finished,
            Err(why) => {
                self.note_run_not_started();
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not run this Protocol")
                        .body(why),
                );
                ctx.request_repaint();
                return false;
            }
        };
        // The Model screen draws no sheet, and the one held is of the run before this.
        self.run_changes = None;
        model.last_run = finished
            .record
            .as_deref()
            .and_then(|record| brightfield_protocol::load_contract(record).ok())
            .filter(|view| view.run.protocol == name)
            .map(|view| view.run);
        if let Some(run) = model.last_run.as_ref() {
            model.observed_run_copies = Some((run.run_id.clone(), run.possible_copies.clone()));
        }
        let succeeded = finished.succeeded
            && model
                .last_run
                .as_ref()
                .is_some_and(|run| run.outcome == brightfield_protocol::contract::Outcome::Success);
        // The pane draws no strip, so the toast is where the run's outcome is said.
        let (severity, said) = if succeeded {
            (Severity::Success, format!("Ran {name}"))
        } else {
            (
                Severity::Error,
                format!(
                    "The run of {name} failed: {}",
                    super::error_words(&finished.log)
                ),
            )
        };
        model.last_run_said = Some(said.clone());
        model.invalidate_spine();
        let landed = model.last_run.is_some();
        self.note_run_landed(&dir, finished.record.is_some());
        self.step_pane.snap_revision = self.step_pane.snap_revision.wrapping_add(1);
        self.join_workbench.invalidate_dir(&dir);
        // The door reads this Protocol's rows afresh.
        self.door_runs.clear();
        if succeeded {
            self.notifications.dismiss(banner);
        } else {
            eprintln!("the run of {name} did not finish:\n{}", finished.log);
            self.notifications.raise(
                // The Run log cannot be opened from this pane, so the banner does not point to it.
                Notification::new(banner, Severity::Error, "The run did not finish")
                    .body(super::run::summarise_run_failure(&finished.log, None)),
            );
        }
        self.note_run_refusal(&finished);
        self.say_possible_copies();
        self.record_telemetry_protocol_run(&dir, &finished);
        self.toasts.push(Toast::new(severity, said));
        self.refresh_share_dialog(&dir);
        ctx.request_repaint();
        landed
    }

    /// What the toast said when the last run Run started from the model pane landed — a test
    /// hook.
    #[must_use]
    pub fn model_pane_run_said(&self) -> Option<&str> {
        self.model.as_ref().and_then(|m| m.last_run_said.as_deref())
    }

    /// The record of the last whole run Run started from the model pane, while the window holds
    /// the pane — a test hook, and what a run strip over the pane would read.
    #[must_use]
    pub fn model_pane_run(&self) -> Option<&brightfield_protocol::RunView> {
        self.model.as_ref().and_then(|m| m.last_run.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::window::REFUSED_TITLE;

    const MINIMAL_MODEL: &str = "\
version: 0.2.0.dev0
name: shop
datasets:
- name: customers
  source: customers.csv
  fields:
  - name: id
    expression:
      sql: id
";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "brightfield_model_pane_{label}_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp protocol dir");
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn empty_own_protocol(dir: &std::path::Path) -> crate::own_files::OwnProtocol {
        crate::own_files::OwnProtocol {
            dir: dir.to_path_buf(),
            sources: Default::default(),
            profiles: Vec::new(),
        }
    }

    #[test]
    fn failed_model_pane_reopen_over_same_folder_does_not_raise_refused_step_banner() {
        let temp = TempDir::new("reopen_refused_fail");
        let dir = temp.path().to_path_buf();
        let model_path = dir.join(crate::discovery::MODEL_FILE);
        std::fs::write(&model_path, MINIMAL_MODEL).expect("write initial model");

        let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
        let ctx = egui::Context::default();
        let runner = crate::run::Runner::at("/nonexistent/arc");

        assert!(
            app.open_model_pane_with(&ctx, empty_own_protocol(&dir), runner.clone(), false, false),
            "initial model pane open succeeds"
        );
        assert_eq!(
            app.model_pane().map(|p| p.protocol.dir.clone()),
            Some(dir.clone())
        );

        // Remove the model file on disk so the reopen fails inside `ModelPane::open` even though
        // the old pane for the exact same folder is still open in the window.
        std::fs::remove_file(&model_path).expect("remove model file");

        let refused_step = dir.join("models/01_load_customers.sql");
        app.land_model_pane(
            &ctx,
            &dir,
            Ok(crate::own_files::Reopened {
                protocol: empty_own_protocol(&dir),
                refused: Some(refused_step),
            }),
            runner,
            ProtocolOpenTelemetry::Internal,
        );

        assert_eq!(
            app.model_pane().map(|p| p.protocol.dir.clone()),
            Some(dir),
            "failed reopen leaves the existing model pane in place"
        );
        assert!(
            app.notifications()
                .iter()
                .any(|n| n.title == "Could not open that Protocol"),
            "failed reopen raises the Protocol open error banner"
        );
        assert!(
            app.refused().is_empty(),
            "failed reopen must not record a refused step file: {:?}",
            app.refused()
        );
        assert!(
            !app.notifications().iter().any(|n| n.title == REFUSED_TITLE),
            "failed reopen must not raise the refused-access banner beside the open error"
        );
    }

    #[test]
    fn failed_model_pane_open_preserves_existing_restricted_state() {
        let temp = TempDir::new("open_fail_restricted");
        let dir = temp.path();
        let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
        let ctx = egui::Context::default();
        let runner = crate::run::Runner::at("/nonexistent/arc");

        let kept = crate::window::Restricted {
            dir: dir.join("other"),
            origin: "example.com".to_string(),
            beyond: None,
        };
        app.restricted = Some(kept.clone());

        assert!(
            !app.open_model_pane_with(&ctx, empty_own_protocol(dir), runner, false, false),
            "missing model.ossie.yaml fails ModelPane::open"
        );
        assert_eq!(
            app.restricted,
            Some(kept),
            "a failed model-pane open must not clear the existing document's restriction state"
        );
    }
}

//! The window's side of the Inspector's Change section
//! ([`crate::change_pane`]): opening it on the part of the chart that was
//! clicked, reading what that part could become, and drawing, keeping and
//! putting back what is asked for.

use std::collections::BTreeSet;

use brightfield_spec::analysis::ComponentPath;
use brightfield_workbench::PaneKey;

use super::keys::consume_token;
use super::shelf_host::{page_axis_settings, page_shelf_channels_for_layer, HERO_PLOT};
use super::MeridianApp;
use crate::app::{PartRequest, CHART};
use crate::change_pane::{Asked, ChangePane};
use crate::design::Mode;
use crate::four_square::StepThumbnail;
use crate::outcomes::{every_outcome, outcomes, Change, Facts, Part};

/// The verb that opens the Change section from the keyboard.
pub(super) const CHANGE_CHART: &str = "change-chart";

impl MeridianApp {
    /// The Change section, while it is open (a test hook).
    #[must_use]
    pub fn change_section(&self) -> Option<&ChangePane> {
        self.charts.change.as_ref()
    }

    /// **Open the Change section on a part of the chart**, or turn the open
    /// one to it. The shelf lets go of the keys, and the rail opens on the
    /// Inspector, to be put back as it stood when the section closes.
    pub(super) fn open_change(&mut self, request: PartRequest) {
        let PartRequest { part, lead, keys } = request;
        self.charts.doc.drop_shelf_preview();
        self.shelf_release();
        match self.charts.change.as_mut() {
            Some(change) => change.go_to(part, lead, keys),
            None => self.charts.change = Some(ChangePane::new(part, lead, keys)),
        }
        self.open_rail_for_ask(crate::inspector::Section::Change);
    }

    /// Close the Change section: what it was drawing and nobody kept goes, and
    /// the rail and the keys go back.
    pub(super) fn close_change(&mut self) {
        if self.end_change() {
            self.ws_mut().set_focus(PaneKey::new(CHART));
        }
    }

    /// Close the section and put the rail back, leaving the keys where they
    /// are. Returns whether it was open.
    fn end_change(&mut self) -> bool {
        if self.charts.change.take().is_none() {
            return false;
        }
        self.charts.change_worker.withdraw();
        self.charts.doc.drop_shelf_preview();
        self.restore_rail_after_ask();
        true
    }

    /// Close the section when the canvas has left the chart it changes, for a
    /// grid, a report, the graph or a new chart not yet picked, so that nothing
    /// is done to a chart out of sight. Run before the rail picks its tab for
    /// what the canvas now holds, which an open section would hold it from.
    pub(super) fn end_change_off_the_chart(&mut self) {
        if self.charts.change.is_none() {
            return;
        }
        if !self.chart_on_canvas() || !self.charts.shelf.enabled {
            self.end_change();
        }
    }

    /// Whether the canvas holds a chart, in place of a grid, a report, the
    /// graph or a new chart not yet picked.
    fn chart_on_canvas(&self) -> bool {
        self.window_situation()
            .selected
            .contains(&brightfield_keys::Selected::Chart)
    }

    /// The Change section's keys, ahead of the shelf's and the frame's, and the
    /// key that opens it.
    pub(super) fn change_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if self.overlay.is_some() {
            return;
        }
        let token = brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == CHANGE_CHART)
            .and_then(brightfield_keys::VerbEntry::primary_key);
        // Over anything but a chart the key says nothing and passes on, as the
        // shelf's own does.
        if !graph_on_canvas
            && self.hero_has_focus()
            && !self.charts.shelf.holds
            && !ctx.egui_wants_keyboard_input()
            && self.chart_on_canvas()
            && token.is_some_and(|t| consume_token(ctx, t))
        {
            if self.change_chart() {
                self.answered(CHANGE_CHART);
            } else {
                self.refuse_key(ctx, CHANGE_CHART);
            }
            return;
        }
        // A section out of view takes no key, Esc included.
        let Some(change) = self.charts.change.as_mut().filter(|c| c.in_view()) else {
            return;
        };
        change.keys(ctx);
        // With the keys on the chart, Esc clears its selection first and closes
        // the section when there is none.
        let bare = !change.has_keys(ctx) && !ctx.egui_wants_keyboard_input();
        if bare
            && !self.charts.doc.selection_active()
            && !self.charts.shelf.holds
            && self.hero_has_focus()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.close_change();
        }
    }

    /// Open the Change section on the marks, from the keyboard or a menu, or
    /// give an open one the keys on the part it is on.
    /// Returns whether there is a chart on the canvas that takes changes.
    pub(super) fn change_chart(&mut self) -> bool {
        if !matches!(
            self.availability_of(CHANGE_CHART),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        if self.charts.change.is_some() {
            // The shelf's list closes, and a column it was drawing goes.
            self.shelf_release();
        }
        if let Some(change) = self.charts.change.as_mut() {
            change.take_keys();
            self.open_rail_for_ask(crate::inspector::Section::Change);
            return true;
        }
        self.open_change(PartRequest {
            part: Part::Marks,
            lead: None,
            keys: true,
        });
        true
    }

    /// Why an outcome that adds a Protocol step is refused on the current
    /// document (panel tile, untrusted, restricted, read-only, or standalone
    /// chart with no Protocol), or `None` when new steps can be added.
    pub(super) fn step_outcome_refusal(&self) -> Option<String> {
        if self.open_tile_path().is_some() {
            return Some(
                "Panel tiles save to their own panel file, so adding a step is not available here."
                    .to_string(),
            );
        }
        if let Some(dir) = self.editable_protocol_dir() {
            if super::situation::is_writable_protocol_dir(&dir) {
                return None;
            }
            return Some(
                "This Protocol is open read-only, so its steps cannot be edited here.".to_string(),
            );
        }
        let model = &self.protocol.doc.model;
        if model.source().is_none() && model.manifest_dir().is_none() {
            return Some(
                "Adding a step needs a Protocol. Open a data file or a Protocol first.".to_string(),
            );
        }
        self.edit_step_refusal()
    }

    /// Step and table names already taken in this Protocol (saved, kept, or
    /// waiting), so outcomes that add a step pick a fresh name.
    pub(super) fn change_taken_step_names(&self) -> BTreeSet<String> {
        let mut taken = self.taken_step_names();
        for (_, label, _) in self.protocol.doc.model.tables() {
            taken.insert(label);
        }
        for step in self.charts.doc.waiting_steps() {
            taken.insert(step.name.clone());
        }
        taken
    }

    /// Protocol table names (saved, kept, or waiting) that `arc operation
    /// record --on` can read.
    pub(super) fn change_protocol_tables(&self) -> BTreeSet<String> {
        let mut tables = BTreeSet::new();
        for (_, label, _) in self.protocol.doc.model.tables() {
            tables.insert(label);
        }
        if let Some(held) = self.held_label() {
            tables.insert(held.to_string());
        }
        for step in self.charts.doc.waiting_steps() {
            tables.insert(step.name.clone());
        }
        tables
    }

    /// Read `answer` from what the chart is, as it is kept.
    pub(super) fn with_change_facts<R>(
        &mut self,
        answer: impl FnOnce(&Facts<'_>) -> R,
    ) -> Option<R> {
        let (table, _) = self.active_layer_profiles();
        let prefs = self
            .active_layer_reads_held_table()
            .then(|| self.cached_column_preferences())
            .flatten();
        let protocol_table = self.held_label().map(str::to_string);
        let has_protocol = self.protocol.doc.model.source().is_some()
            || self.protocol.doc.model.manifest_dir().is_some();
        let taken_steps = self.change_taken_step_names();
        let protocol_tables = self.change_protocol_tables();
        let layer = self.charts.shelf.active_layer;
        let doc = &self.charts.doc;
        let (live, composed) = doc.shelf_kept_page()?;
        let channels = page_shelf_channels_for_layer(live, composed, layer)?;
        let settings = page_axis_settings(
            doc,
            live,
            composed,
            layer,
            &channels,
            &table,
            prefs.as_deref(),
        )?;
        let path = ComponentPath(composed.plots.get(HERO_PLOT)?.path.clone());
        Some(answer(&Facts {
            spec: live.spec(),
            path: &path,
            layer,
            channels: &channels,
            settings: &settings,
            table: &table,
            protocol_table: protocol_table.as_deref(),
            taken_steps: &taken_steps,
            protocol_tables: has_protocol.then_some(&protocol_tables),
        }))
    }

    /// **Bring the open section up to date before it is drawn**: act on what
    /// was asked for in the last frame, read what the part could become where
    /// the chart or the part changed, and ask for the pictures in view.
    pub(super) fn sync_change(&mut self, ctx: &egui::Context, mode: Mode) {
        let layer = self.charts.shelf.active_layer;
        let step_refusal = self.step_outcome_refusal();
        let Some(change) = self.charts.change.as_mut() else {
            return;
        };
        change.set_step_refusal(step_refusal);
        change.on_layer(layer);
        let asked = change.take_asked();
        for asked in asked {
            self.answer_change(asked);
            ctx.request_repaint();
        }
        if self.charts.change.is_none() {
            return;
        }
        if self.read_outcomes() {
            self.picture_changes(ctx, mode);
        } else {
            self.close_change();
        }
    }

    /// Read what the part could become, where the list is of another chart or
    /// part. Returns whether the section has a list of the chart as it is kept.
    fn read_outcomes(&mut self) -> bool {
        let layer = self.charts.shelf.active_layer;
        let Some(change) = self.charts.change.as_ref() else {
            return false;
        };
        let part = change.part();
        let Some((live, _)) = self.charts.doc.shelf_kept_page() else {
            return false;
        };
        if change.reads(live.spec(), layer) {
            return true;
        }
        let read = self.with_change_facts(|facts| {
            (
                facts.spec.clone(),
                outcomes(facts, part),
                every_outcome(facts),
                facts.table.to_vec(),
            )
        });
        let (Some((spec, listed, everything, table)), Some(change)) =
            (read, self.charts.change.as_mut())
        else {
            return false;
        };
        change.take_outcomes(spec, layer, listed, everything, table);
        true
    }

    /// Whether `name` can be answered from the list. While an earlier keep's
    /// page loads, the list is of the chart before it, and an edit made from it
    /// would be written to the wrong chart: the keep is waited for and the list
    /// read again. Asking for that same keep again is not a second one.
    fn list_is_current(&mut self, name: &str) -> bool {
        if !self.charts.doc.has_shelf_keep_in_flight() {
            return true;
        }
        let layer = self.charts.shelf.active_layer;
        if self.charts.doc.shelf_keep_is(name, layer) {
            return false;
        }
        self.charts.doc.settle_shelf_keep();
        self.read_outcomes()
    }

    /// Say whether the section is in view this frame. Out of view, with the
    /// rail folded, its other tab picked or the section closed at its header,
    /// what it was drawing on the chart goes. The part stays, for when it is
    /// opened again.
    pub(super) fn change_in_view(&mut self, ctx: &egui::Context, in_view: bool) {
        let held = self.charts.change.as_mut();
        if held.is_some_and(|change| change.set_in_view(ctx, in_view)) {
            self.charts.doc.drop_shelf_preview();
        }
    }

    /// Ask the worker for the pictures of the rows in view that have none.
    fn picture_changes(&mut self, ctx: &egui::Context, mode: Mode) {
        let layer = self.charts.shelf.active_layer;
        let live_pictures = self
            .charts
            .doc
            .shelf_kept_page()
            .map(|(live, _)| live.pictures().clone());
        let Some(change) = self.charts.change.as_mut() else {
            return;
        };
        if let Some(store) = live_pictures.as_ref() {
            change.on_pictures_store(store, ctx);
        }
        let missing = change.unpictured();
        if missing.is_empty() {
            return;
        }
        let doc = &self.charts.doc;
        let kept_spec = doc.shelf_kept_page().map(|(live, _)| live.spec().clone());
        let charts = missing
            .into_iter()
            .map(|id| {
                let entry = change
                    .outcome(&id)
                    .filter(|o| change.outcome_refused(o).is_none())
                    .and_then(|o| o.change())
                    .and_then(|c| match c {
                        Change::WithStep { step, edits } => {
                            let base = kept_spec.clone()?;
                            let source_alias = (!base.data.contains_key(&step.on)
                                && base.data.contains_key(crate::data_file::SOURCE))
                            .then(|| (crate::data_file::SOURCE.to_string(), step.on.clone()));
                            Some((
                                base,
                                Some(Box::new(StepThumbnail {
                                    step: step.clone(),
                                    edits: edits.clone(),
                                    source_alias,
                                })),
                            ))
                        }
                        other => doc
                            .changed_spec(HERO_PLOT, layer, other, change.table())
                            .map(|spec| (spec, None)),
                    });
                let (spec, waiting_step) = match entry {
                    Some((spec, waiting_step)) => (Some(spec), waiting_step),
                    None => (None, None),
                };
                crate::change_pane::OutcomePictureInput {
                    id,
                    spec,
                    waiting_step,
                }
            })
            .collect();
        let dir = doc
            .shelf_kept_page()
            .and_then(|(live, _)| live.base_dir().map(std::path::Path::to_path_buf));
        // A page made for a data file draws its hero and leaves its column tiles
        // out, and so do its pictures.
        let placements = doc
            .shelf_kept_page()
            .and_then(|(live, _)| doc.opening_placements_for(live.spec()));
        let (pictures, snap_rev) = match live_pictures.as_ref().map(|s| s.read_only_snapshot()) {
            Some((store, rev)) => (Some(store), rev),
            None => (None, 0),
        };
        let page = (dir, placements, pictures, snap_rev);
        change.make_pictures(charts, page, mode, &self.charts.change_worker, ctx);
    }

    fn answer_change(&mut self, asked: Asked) {
        let current = match &asked {
            Asked::Close | Asked::PutBack => true,
            Asked::Preview(id) | Asked::Keep(id) => self.list_is_current(id),
            Asked::PreviewTyped(id, text) | Asked::KeepTyped(id, text) => {
                self.list_is_current(&format!("{id} {text}"))
            }
        };
        let Some(change) = self.charts.change.as_ref().filter(|_| current) else {
            return;
        };
        match asked {
            Asked::Close => self.close_change(),
            Asked::PutBack => {
                self.charts.doc.drop_shelf_preview();
            }
            Asked::Preview(id) => {
                if let Some(to) = change
                    .outcome(&id)
                    .filter(|o| change.outcome_refused(o).is_none())
                    .and_then(|o| o.change())
                    .cloned()
                {
                    self.preview_change(&id, &to);
                }
            }
            Asked::PreviewTyped(id, text) => match self.typed_change(&id, &text) {
                Some(Ok(to)) => self.preview_change(&format!("{id} {text}"), &to),
                // Half a number is not yet wrong: it is refused on Enter.
                Some(Err(_)) | None => {
                    self.charts.doc.drop_shelf_preview();
                }
            },
            Asked::Keep(id) => {
                if let Some(to) = change
                    .outcome(&id)
                    .filter(|o| change.outcome_refused(o).is_none())
                    .and_then(|o| o.change())
                    .cloned()
                {
                    self.keep_change(&id, &id, &to);
                }
            }
            Asked::KeepTyped(id, text) => match self.typed_change(&id, &text) {
                Some(Ok(to)) => self.keep_change(&id, &format!("{id} {text}"), &to),
                Some(Err(why)) => {
                    if let Some(change) = self.charts.change.as_mut() {
                        change.refuse(why);
                    }
                }
                None => {}
            },
        }
    }

    /// The change `text` makes of the outcome `id`, or why it makes none.
    fn typed_change(&mut self, id: &str, text: &str) -> Option<Result<Change, String>> {
        let outcome = self.charts.change.as_ref()?.outcome(id)?.clone();
        self.with_change_facts(|facts| outcome.answered(facts, text))
    }

    fn preview_change(&mut self, name: &str, to: &Change) {
        let layer = self.charts.shelf.active_layer;
        let (table, _) = self.active_layer_profiles();
        self.charts
            .doc
            .preview_change(HERO_PLOT, layer, name, to, &table);
    }

    fn keep_change(&mut self, id: &str, name: &str, to: &Change) {
        let layer = self.charts.shelf.active_layer;
        let (table, _) = self.active_layer_profiles();
        let label = self
            .charts
            .change
            .as_ref()
            .and_then(|c| c.outcome(id))
            .map_or_else(|| id.to_string(), |o| o.label.clone());
        let fault = self.charts.doc.chart_fault();
        if self
            .charts
            .doc
            .keep_change(HERO_PLOT, layer, name, &label, to, &table)
        {
            self.charts.doc.name_shelf_keep(name, layer);
            if let Some(change) = self.charts.change.as_mut() {
                change.kept();
            }
            self.rebind_shelf();
            return;
        }
        // Nothing was kept: the chart refused it, or it is what the chart holds
        // already, which closes the field as keeping it would.
        let refused = self
            .charts
            .doc
            .chart_fault()
            .filter(|f| Some(f) != fault.as_ref());
        if let Some(change) = self.charts.change.as_mut() {
            match refused {
                Some(why) => change.refuse(why.detail),
                None => change.close_field(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::ast::{Component, SpecValue, ValueOrParamRef};
    use brightfield_spec::edit::plot_at_path;
    use brightfield_spec::vocab::MarkKind;

    /// The kind of the hero's bars, and the channel their sort orders.
    fn bars(app: &MeridianApp) -> (MarkKind, Option<String>) {
        let (live, composed) = app.charts.doc.shelf_kept_page().expect("a chart");
        let plot = plot_at_path(live.spec(), &composed.plots[HERO_PLOT].path).expect("a plot");
        let mark = plot.items.iter().find_map(|item| match item {
            Component::Mark(mark) => Some(mark),
            _ => None,
        });
        let mark = mark.expect("bars");
        let sort = match mark.options.get("sort") {
            Some(ValueOrParamRef::Value(SpecValue::Sort { channel, .. })) => Some(channel.clone()),
            _ => None,
        };
        (mark.kind, sort)
    }

    /// A choice made while the last one's page loads is made of the chart that
    /// one leaves, and the same choice made again while it loads is one choice.
    /// Nothing polls the worker here, so the load is standing at each step.
    #[test]
    fn a_choice_made_while_another_loads_is_of_the_chart_it_leaves() {
        let dir = tempfile::tempdir().expect("a folder");
        let csv = dir.path().join("sales.csv");
        let rows: String = (0..40)
            .map(|i| format!("{},{}.5\n", ["north", "south", "east"][i % 3], i % 7))
            .collect();
        std::fs::write(&csv, format!("region,price\n{rows}")).expect("a file");
        let boot =
            crate::window::Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens");
        let mut app = MeridianApp::headless(boot, Mode::Light);
        let ctx = egui::Context::default();
        let table = app.protocol_model().table().cloned().expect("a table");
        assert!(app.open_draft(&ctx, &table));
        let cell = app
            .four_square_specs()
            .expect("suggestions")
            .iter()
            .position(|spec| {
                spec.as_deref()
                    .is_some_and(|s| s.contains("mark: bar") && !s.contains("vconcat:"))
            })
            .expect("a suggestion of bars");
        assert!(app.pick_suggestion(&ctx, cell));
        app.open_change(PartRequest {
            part: Part::Marks,
            lead: None,
            keys: false,
        });
        app.sync_change(&ctx, Mode::Light);
        let (was, _) = bars(&app);
        let (turned, band) = match was {
            MarkKind::BarY => (MarkKind::BarX, "y"),
            _ => (MarkKind::BarY, "x"),
        };

        app.charts.doc.set_shelf_pages_on_a_worker(true);
        let begun = app.charts.doc.shelf_pages_begun();
        app.answer_change(Asked::Keep("turn".to_string()));
        // Made again both before and after the worker takes the page up.
        app.answer_change(Asked::Keep("turn".to_string()));
        while app.charts.doc.shelf_pages_begun() == begun {
            std::thread::yield_now();
        }
        app.answer_change(Asked::Keep("turn".to_string()));
        assert!(app.charts.doc.has_shelf_keep_in_flight());
        assert_eq!(bars(&app).0, was, "still the one keep, not yet landed");
        app.answer_change(Asked::Keep("sort-smallest".to_string()));
        app.charts.doc.settle_shelf_keep();
        assert_eq!(bars(&app), (turned, Some(band.to_string())));

        // The same choice made later is another one, while a keep the shelf
        // asked for loads.
        app.answer_change(Asked::Keep("turn".to_string()));
        app.charts.doc.settle_shelf_keep();
        assert_eq!(bars(&app).0, was);
        assert!(app.read_outcomes());
        let shelf = app.change_section().and_then(|c| c.outcome("see-through"));
        let shelf = shelf
            .and_then(|o| o.change())
            .expect("it is offered")
            .clone();
        let kept = app
            .charts
            .doc
            .keep_change(HERO_PLOT, 0, "shelf", "shelf", &shelf, &[]);
        assert!(kept && app.charts.doc.has_shelf_keep_in_flight());
        app.answer_change(Asked::Keep("turn".to_string()));
        app.charts.doc.settle_shelf_keep();
        assert_eq!(bars(&app).0, turned, "it is not taken for a repeat");
    }
}

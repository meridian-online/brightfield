//! **A new chart opens on the suggestion four-square under a live shelf.**
//!
//! [`MeridianApp::open_draft`] puts a draft chart in the chart document's
//! place: [`crate::draft::EMPTY_DRAFT`] over the node's table, one plot of one
//! mark with no column on any channel. The shelf over it reads *add a column*
//! three times and is usable at once; the chart pane under it draws the
//! four-square ([`crate::four_square`]) until a cell is picked or a column
//! lands. The chart the document held is kept aside, and put back when a
//! draft nothing was done to is left.
//!
//! A pick ([`MeridianApp::pick_suggestion`]) loads the cell's spec as the
//! draft and names the draft for it. A picked draft, or one a column was put
//! on, is unsaved work. A way out of it inside the window keeps that work in
//! Versions first, as switching views does, and so does opening a draft over
//! a chart that holds edits; a way out of the Protocol asks the close
//! question. No edit is dropped unkept.

use crate::draft::{
    draft_name, empty_draft, with_node_rows, ChartDraft, DraftKind, DASHBOARD_SUFFIX,
    UNPICKED_SUFFIX,
};
use crate::four_square::{suggestions, Cell, FourSquare, MoreFrom};
use crate::node_activity::NodeActivity;
use crate::outcomes::{outcomes, Change, Part};

use super::{
    wire_columns, AssetId, CanvasHolds, Leaving, MeridianApp, PaneKey, Severity, Toast, CHART,
};

/// The change a picked entry makes to the chart it starts from.
enum StartsWith {
    /// The outcome of that name, which adds a step.
    Outcome(String),
    /// Another mark, with its plain name.
    Mark(brightfield_spec::vocab::MarkKind, String),
}

/// What is said when an unsaved map's countries could not all be taken back.
pub(super) fn choropleth_kept_sentence(why: &str) -> String {
    format!("Could not undo all map changes: {why}")
}

impl MeridianApp {
    /// The draft chart the chart document holds, when it holds one.
    #[must_use]
    pub fn draft(&self) -> Option<&ChartDraft> {
        self.charts.draft.as_ref()
    }

    /// **Each cell of the four-square the chart pane shows**, by its title or
    /// its reason line, while it shows one: over a draft nothing was picked or
    /// put on. A test hook.
    #[must_use]
    pub fn four_square_cells(&self) -> Option<[String; 4]> {
        let square = self.four_square_shown()?;
        Some(std::array::from_fn(|i| {
            square
                .cell(i)
                .map_or_else(String::new, |cell| cell.says().to_string())
        }))
    }

    /// **Each cell's Mosaic YAML spec in the four-square**, when the cell carries
    /// one (`Chart` or `Dashboard`), while the four-square shows. A test hook.
    #[must_use]
    pub fn four_square_specs(&self) -> Option<[Option<String>; 4]> {
        let square = self.four_square_shown()?;
        Some(std::array::from_fn(|i| {
            square.cell(i)?.spec().map(str::to_owned)
        }))
    }

    /// The list a new chart starts from, while the canvas shows the draft it is
    /// over.
    #[must_use]
    pub fn start_list(&self) -> Option<&crate::four_square::FourSquare> {
        self.four_square_shown()
    }

    /// The four-square, while the canvas shows the draft it is over.
    pub(super) fn four_square_shown(&self) -> Option<&crate::four_square::FourSquare> {
        matches!(self.canvas_holds, CanvasHolds::Draft { .. })
            .then_some(())
            .and(self.charts.four_square.as_ref())
    }

    /// Whether the suggestion four-square has cell previews composing on its
    /// background worker.
    #[must_use]
    pub fn four_square_pending(&self) -> bool {
        self.four_square_shown()
            .is_some_and(crate::four_square::FourSquare::is_composing)
    }

    /// Where the list drew entry `cell` on the last frame, in window points,
    /// while it is on the canvas and the entry is in view.
    #[must_use]
    pub fn four_square_cell_rect(&self, cell: usize) -> Option<egui::Rect> {
        self.four_square_shown()?
            .drawn(cell)
            .filter(|rect| rect.is_positive())
    }

    /// How many suggestion four-square cells have a composed picture ready.
    /// A test hook.
    #[must_use]
    pub fn four_square_pictures_ready(&self) -> usize {
        self.four_square_shown()
            .map_or(0, crate::four_square::FourSquare::ready_pictures)
    }

    /// The composed picture of four-square cell `cell`, if ready. A test hook.
    #[must_use]
    pub fn four_square_picture(&self, cell: usize) -> Option<&crate::pipeline::Composed> {
        self.four_square_shown()?.picture(cell)
    }

    /// The file the held node's rows are read from, and their profiles: the
    /// copy a move made, or the data file the Protocol opened as.
    pub(super) fn held_rows(
        &self,
    ) -> Option<(std::path::PathBuf, Vec<brightfield_engine::ColumnProfile>)> {
        if let Some((file, profiles)) = self.moved_rows() {
            return Some((file.to_path_buf(), profiles.to_vec()));
        }
        let source = self.protocol.doc.model.source()?;
        let file = std::path::absolute(&source.data).unwrap_or_else(|_| source.data.clone());
        Some((file, source.profiles.clone()))
    }

    /// The name a draft over the held node takes for `suffix`.
    fn draft_name_for(&self, suffix: &str, kind: DraftKind) -> Option<String> {
        let model = &self.protocol.doc.model;
        let table = model.table()?;
        let label = model.label_of(table).unwrap_or(table);
        let dir = &model.source()?.dir;
        let tables = model.tables();
        let labels: Vec<&str> = tables.iter().map(|(_, label, _)| label.as_str()).collect();
        Some(draft_name(dir, &labels, label, suffix, kind))
    }

    /// **Open a draft chart over `table`**, showing the four-square under a
    /// live shelf, and answer whether the canvas holds it.
    ///
    /// The window moves to `table` first when it holds another node, so a
    /// draft works over a moved-to node as over the table the file opened as.
    /// A draft already open over the table is the one shown. The chart
    /// document's own chart is kept aside. Work the document or the YAML
    /// editor holds and no file does is kept in Versions first, as switching
    /// views keeps it, and the draft is refused when Versions cannot record
    /// it (`keep_work_a_draft_replaces`,
    /// `new_chart_over_an_edit_versions_cannot_keep_stays_on_the_chart_and_says_why`).
    pub fn open_draft(&mut self, ctx: &egui::Context, table: &AssetId) -> bool {
        if self.refuse_if_join_subgrid_readonly(ctx, "create a chart") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the chart uses the full joined table.",
            );
        }
        self.auto_collapse_committed_join_for_chart_or_split();
        if self.front_door_is_live() || self.model.is_some() || self.tiles.is_some() {
            return false;
        }
        // New chart is greyed over a step that writes a file, which makes no
        // table; no other way in opens a draft over one.
        if self.protocol.doc.model.exporting_step(table).is_some() {
            return false;
        }
        if self.protocol.doc.model.table() != Some(table)
            && !self.move_to_node(ctx, table, NodeActivity::Chart)
        {
            return false;
        }
        if self
            .charts
            .draft
            .as_ref()
            .is_some_and(|d| &d.table == table)
        {
            self.show_draft(table);
            ctx.request_repaint();
            return true;
        }
        let Some((file, profiles)) = self.held_rows() else {
            return false;
        };
        let model = &self.protocol.doc.model;
        let label = model.label_of(table).unwrap_or(table).to_string();
        let Some(name) = self.draft_name_for(UNPICKED_SUFFIX, DraftKind::Chart) else {
            return false;
        };
        let text = match with_node_rows(&empty_draft(&label), &label, &file) {
            Ok(text) => text,
            Err(e) => {
                self.say_draft_unopened(&e);
                return false;
            }
        };
        // The draft's inputs are worked out before the work it replaces is
        // kept, and the YAML editor's buffer goes only once the draft opens,
        // so a New chart that cannot open leaves the editor as it was.
        let editor_work = self.has_evictable_editor_work();
        if !self.keep_work_a_draft_replaces() {
            ctx.request_repaint();
            return false;
        }
        let stash = match self.charts.draft_stash.take() {
            Some(stash) => stash,
            None => self.charts.doc.stash(),
        };
        self.charts.draft_stash = Some(stash);
        if let Err(e) = self.load_draft_page(&text, None, &file, &profiles, None) {
            self.put_back_the_stashed_chart();
            self.say_draft_unopened(&e);
            return false;
        }
        if editor_work {
            self.drop_editor_buffer();
        }
        self.charts.draft = Some(ChartDraft {
            kind: DraftKind::Chart,
            name,
            table: table.clone(),
            picked: false,
            started_changed: false,
            wrote: None,
        });
        let protocol = self
            .protocol
            .doc
            .model
            .source()
            .map(|source| source.dir.clone());
        let first = suggestions(&profiles, &label, &file, protocol.as_deref());
        let more = MoreFrom {
            columns: profiles,
            protocol,
            taken: self.change_taken_step_names(),
            tables: self.change_protocol_tables(),
            step_refusal: self.step_outcome_refusal(),
        };
        self.charts.four_square = Some(FourSquare::new(table, first, &label, &file, more));
        self.show_draft(table);
        ctx.request_repaint();
        true
    }

    /// Put the draft over `table` on the canvas, with the chart pane's keys.
    fn show_draft(&mut self, table: &AssetId) {
        self.canvas_holds = CanvasHolds::Draft {
            table: table.clone(),
        };
        self.graph_reached_from = None;
        self.split_focus = NodeActivity::Chart;
        self.ws_mut().set_focus(PaneKey::new(CHART));
    }

    /// A draft that could not be opened, said.
    fn say_draft_unopened(&mut self, why: &str) {
        self.toasts.push(Toast::new(
            Severity::Error,
            format!("Could not display the new chart: {why}"),
        ));
    }

    /// **Pick the four-square's cell `cell`**: its plot goes on the shelf as
    /// the draft, or its dashboard becomes a draft dashboard drawn as the
    /// page, and the draft is named for it and marked edited. Answers whether
    /// it was picked: a cell no kind could fill, or a draft already picked,
    /// is not.
    ///
    /// An entry that needs a step, and a mark, start from a chart and change
    /// it: the chart is drawn and the change kept over it, as the Change
    /// section keeps it, and one Step back takes back both.
    pub fn pick_suggestion(&mut self, ctx: &egui::Context, cell: usize) -> bool {
        if self.charts.draft.as_ref().is_none_or(|d| d.picked) {
            return false;
        }
        let Some(square) = self.charts.four_square.as_ref() else {
            return false;
        };
        let Some(chosen) = square.cell(cell) else {
            return false;
        };
        let mut then = None;
        let (kind, suffix) = match chosen {
            Cell::Chart { kind, .. } => (DraftKind::Chart, kind.to_string()),
            Cell::Step { kind, outcome, .. } => {
                if let Some(why) = self.step_outcome_refusal() {
                    self.toasts.push(Toast::new(Severity::Info, why));
                    ctx.request_repaint();
                    return false;
                }
                then = Some(StartsWith::Outcome(outcome.clone()));
                (DraftKind::Chart, kind.to_string())
            }
            Cell::Mark { mark, name, on, .. } => {
                if let Err(why) = on {
                    let line = format!("Cannot draw {name} yet: {why}.");
                    self.toasts.push(Toast::new(Severity::Info, line));
                    ctx.request_repaint();
                    return false;
                }
                then = Some(StartsWith::Mark(*mark, name.clone()));
                (DraftKind::Chart, mark.wire_name().to_string())
            }
            Cell::Dashboard { .. } => (DraftKind::Dashboard, DASHBOARD_SUFFIX.to_string()),
            Cell::Choropleth { offer } => {
                let offer = offer.clone();
                return self.pick_choropleth(ctx, &offer);
            }
            Cell::Reason { line } => {
                self.toasts.push(Toast::new(Severity::Info, line.clone()));
                ctx.request_repaint();
                return false;
            }
        };
        let Some(text) = square.source(cell) else {
            return false;
        };
        let Some((file, profiles)) = self.held_rows() else {
            return false;
        };
        if let Err(e) = self.load_draft_page(&text, Some(kind), &file, &profiles, None) {
            self.say_draft_unopened(&e);
            return false;
        }
        let name = self.draft_name_for(&suffix, kind);
        if let Some(draft) = self.charts.draft.as_mut() {
            draft.kind = kind;
            if let Some(name) = name {
                draft.name = name;
            }
        }
        self.mark_draft_edited();
        if let Some(then) = then {
            self.start_changed(then);
        }
        ctx.request_repaint();
        true
    }

    /// Make the change a picked entry starts with to the chart it starts from.
    /// Where it cannot be made that chart stays, and what stopped it is said.
    fn start_changed(&mut self, then: StartsWith) {
        self.charts.shelf.active_layer = 0;
        let (name, label, change) = match then {
            StartsWith::Mark(mark, name) => (
                format!("mark-{}", mark.wire_name()),
                format!("Show as {name}"),
                Change::Mark(mark),
            ),
            StartsWith::Outcome(id) => {
                // Read from the chart as it now stands, so the step takes a
                // name nothing has taken since the list was made.
                let found = self
                    .with_change_facts(|facts| {
                        outcomes(facts, Part::Marks)
                            .into_iter()
                            .find(|o| o.id == id)
                    })
                    .flatten();
                let Some((label, change)) =
                    found.and_then(|o| Some((o.label.clone(), o.change()?.clone())))
                else {
                    self.toasts.push(Toast::new(
                        Severity::Error,
                        "Could not add the step this chart needs. The chart shown reads the table as it is."
                            .to_string(),
                    ));
                    return;
                };
                (id, label, change)
            }
        };
        let (table, _) = self.active_layer_profiles();
        // A mark the chart already has is no change, and nothing is kept.
        let kept = self.charts.doc.keep_change(
            super::shelf_host::HERO_PLOT,
            0,
            &name,
            &label,
            &change,
            &table,
        );
        if kept {
            if let Some(draft) = self.charts.draft.as_mut() {
                draft.started_changed = true;
            }
            self.rebind_shelf();
        }
    }

    /// Forget the change the draft started with once it is gone, taken back from
    /// the shelf or never drawn, so a later change over the same chart is a move
    /// of its own.
    pub(super) fn settle_started_change(&mut self) {
        use crate::app::ExploratoryMove as Move;
        if self.charts.doc.has_shelf_keep_in_flight() {
            return;
        }
        let Some(draft) = self.charts.draft.as_mut().filter(|d| d.started_changed) else {
            return;
        };
        draft.started_changed = self
            .charts
            .doc
            .exploratory_moves()
            .iter()
            .rev()
            .take_while(|mv| !matches!(mv, Move::DraftPicked { .. }))
            .any(|mv| matches!(mv, Move::ChartTweak { .. } | Move::ChartWithStep { .. }));
    }

    /// Whether the move just stepped back is the change the draft started with,
    /// so the draft goes with it.
    pub(super) fn stepped_back_to_the_start(&self) -> bool {
        self.charts
            .draft
            .as_ref()
            .is_some_and(|d| d.started_changed)
            && matches!(
                self.charts.doc.top_exploratory_move(),
                Some(crate::app::ExploratoryMove::DraftPicked { .. })
            )
    }

    /// **Pick the choropleth's cell**: add the world's countries and the join
    /// of `offer`'s column to them to the Protocol
    /// ([`crate::chart_kinds::choose_choropleth`]), then draw the map over
    /// the tables that run made as the draft, named for the kind and marked
    /// edited. The draft holds what was written, so leaving it unsaved takes
    /// that back ([`Self::take_back_an_unsaved_choropleth`]). Answers whether
    /// it was picked: a greyed offer says why on a toast, and a write or a
    /// draw that fails says why and leaves the Protocol as it was.
    fn pick_choropleth(
        &mut self,
        ctx: &egui::Context,
        offer: &crate::chart_kinds::ChoroplethOffer,
    ) -> bool {
        ctx.request_repaint();
        if let Some(why) = &offer.greyed {
            self.toasts.push(Toast::new(Severity::Info, why.clone()));
            return false;
        }
        let Some(runner) = self.runner.clone() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Could not add country boundaries: Brightfield cannot run Protocols in this window."
                    .to_string(),
            ));
            return false;
        };
        // A second writer of a folder a run or an open's worker writes into
        // could fail it, and a take-back waiting for either would remove what
        // this pick finds already there.
        if self.work_outstanding() {
            let why = if self.run_outstanding() || self.node_preview_running() {
                "A run is still going. Pick the map once it finishes."
            } else {
                "A Protocol is still being opened. Pick the map once it is open."
            };
            self.toasts
                .push(Toast::new(Severity::Info, why.to_string()));
            return false;
        }
        // A take-back whose wait ended since this frame's check goes first, so
        // the pick reads the folder without what an unsaved map left in it.
        if !self.choropleth_take_backs.is_empty() {
            if let Err(e) = self.take_back_now() {
                self.say_choropleth_kept(&e);
                return false;
            }
        }
        let model = &self.protocol.doc.model;
        let (Some(table), Some(dir)) = (model.table(), model.source().map(|s| s.dir.clone()))
        else {
            return false;
        };
        let label = model.label_of(table).unwrap_or(table).to_string();
        // A data file not yet saved has no manifest to add the countries to:
        // the Protocol is saved first, as a draft's own Save saves it.
        if !crate::one_step::OneStepProtocol::manifest_path_in(&dir).exists() {
            match self.save_protocol(ctx) {
                Some(Ok(_)) => {}
                Some(Err(why)) => {
                    self.say_draft_unopened(&why);
                    return false;
                }
                None => return false,
            }
        }
        let Some((file, profiles)) = self.held_rows() else {
            return false;
        };
        let choice = match crate::chart_kinds::choose_choropleth(
            &runner,
            Some(&dir),
            &label,
            &profiles,
            None,
        ) {
            Ok(choice) => choice,
            Err(why) => {
                self.say_draft_unopened(&why);
                return false;
            }
        };
        let take_back = |app: &mut Self, why: String| {
            let why = match crate::boundaries::undo(&runner, &dir, &choice.written) {
                Ok(()) => why,
                Err(e) => format!("{why} What it wrote could not all be taken back: {e}"),
            };
            app.say_draft_unopened(&why);
            false
        };
        let reads = vec![
            crate::boundaries::COUNTRIES.to_string(),
            choice.join.step.clone(),
        ];
        let text = match self.rows_of_other_tables(&dir, &reads).and_then(|rows| {
            rows.iter()
                .try_fold(choice.block.clone(), |text, (table, rows)| {
                    with_node_rows(&text, table, rows)
                })
        }) {
            Ok(text) => text,
            Err(why) => return take_back(self, why),
        };
        let kind = DraftKind::Chart;
        if let Err(why) =
            self.load_draft_page(&text, Some(kind), &file, &profiles, Some((&dir, &reads)))
        {
            return take_back(self, why);
        }
        let name = self.draft_name_for(&crate::chart_kinds::CHOROPLETH.to_string(), kind);
        if let Some(draft) = self.charts.draft.as_mut() {
            draft.kind = kind;
            if let Some(name) = name {
                draft.name = name;
            }
            // No take-back waits here: a pick waits for the runs and open
            // workers, and takes back what an earlier unsaved map left first.
            draft.wrote = (!choice.written.is_empty()).then(|| (dir, vec![choice.written.clone()]));
        }
        self.mark_draft_edited();
        true
    }

    /// **Take back what an unsaved choropleth draft wrote** into the
    /// Protocol, as the draft goes: the countries and the join its pick added,
    /// which only its Save keeps. While a run, or an open's worker, may write
    /// into the folder, the folder is left alone and the take-back waits for
    /// it to finish ([`Self::take_back_once_runs_land`]). Answers why, when not all of it
    /// could be taken back.
    pub(super) fn take_back_an_unsaved_choropleth(&mut self) -> Result<(), String> {
        let Some((dir, wrote)) = self.charts.draft.as_mut().and_then(|d| d.wrote.take()) else {
            return Ok(());
        };
        self.choropleth_take_backs
            .extend(wrote.into_iter().map(|written| (dir.clone(), written)));
        if self.work_outstanding() {
            return Ok(());
        }
        self.take_back_now()
    }

    /// **Take back what unsaved maps added**, once no run or open's worker
    /// may write into the folders, saying on a toast what could not be.
    ///
    /// A worker's thread can wake the window before it reads as finished, so
    /// while one is waited for the window draws again shortly, as a close
    /// waiting for one does.
    pub(super) fn take_back_once_runs_land(&mut self, ctx: &egui::Context) {
        if self.choropleth_take_backs.is_empty() {
            return;
        }
        if self.work_outstanding() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if let Err(e) = self.take_back_now() {
            self.say_choropleth_kept(&e);
        }
    }

    /// Every take-back waiting, done now.
    fn take_back_now(&mut self) -> Result<(), String> {
        let waiting = std::mem::take(&mut self.choropleth_take_backs);
        let Some(runner) = self.runner.clone() else {
            return Err("Brightfield has no arc to remove the steps with".to_string());
        };
        let mut failed = Vec::new();
        let open = self
            .protocol
            .doc
            .model
            .source()
            .map(|source| source.dir.clone());
        let mut shown = false;
        // Newest first: a later map's join reads the countries an earlier one
        // added.
        for (dir, written) in waiting.into_iter().rev() {
            match crate::boundaries::undo(&runner, &dir, &written) {
                Ok(()) => shown |= open.as_ref() == Some(&dir) && self.shows_any(&written.steps),
                Err(e) => failed.push(e),
            }
        }
        // A run that landed since the pick read the steps in from the folder:
        // the window reads the Protocol again, so it no longer shows them.
        if shown {
            self.adopt_saved_protocol();
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(failed.join("; "))
        }
    }

    /// Whether the window's Protocol shows a table one of `steps` makes.
    fn shows_any(&self, steps: &[String]) -> bool {
        self.protocol
            .doc
            .model
            .tables()
            .iter()
            .any(|(_, label, _)| steps.contains(label))
    }

    /// Say on a toast that an unsaved map's countries stayed in the Protocol.
    pub(super) fn say_choropleth_kept(&mut self, why: &str) {
        self.toasts
            .push(Toast::new(Severity::Error, choropleth_kept_sentence(why)));
    }

    /// The draft is edited: a cell was picked or a column landed. The
    /// four-square gives way to the chart, and the draft is unsaved.
    fn mark_draft_edited(&mut self) {
        let newly_made = self.charts.draft.as_ref().is_some_and(|d| !d.picked);
        let draft_name = self.charts.draft.as_ref().map(|d| d.name.clone());
        if let Some(draft) = self.charts.draft.as_mut() {
            draft.picked = true;
        }
        self.charts.four_square = None;
        self.charts.four_square_worker.withdraw();
        self.charts.doc.mark_draft_edited();
        if newly_made && !self.charts.doc.has_unsaved_edit() {
            if let Some(name) = draft_name {
                self.charts
                    .doc
                    .push_draft_picked_move(format!("draft \u{b7} {name}"));
            }
        }
        if newly_made {
            self.record_telemetry_chart_made_current();
        }
    }

    /// **Load `text` as the draft's page**, drawn in the chart pane as its
    /// saved file is when opened, one plot for a chart and the whole page for
    /// a dashboard, keeping the draft, the four-square and the chart kept
    /// aside across the document's swap.
    ///
    /// `picked` is `None` for the empty draft, a chart whose one mark has no
    /// column to draw until one lands: the load's notes, which say so, are
    /// not raised over the four-square that stands in its place
    /// (`a_draft_shows_the_shelf_and_the_four_square_with_no_typing`).
    ///
    /// `protocol` is, for a page that reads tables of the Protocol besides the
    /// node's own, its folder, whose model the page is drawn with, and those
    /// tables, which a Save leaves to be read by name.
    fn load_draft_page(
        &mut self,
        text: &str,
        picked: Option<DraftKind>,
        file: &std::path::Path,
        profiles: &[brightfield_engine::ColumnProfile],
        protocol: Option<(&std::path::Path, &[String])>,
    ) -> Result<(), String> {
        let mut loaded =
            crate::pipeline::LiveDashboard::load_str_unsampled(text, protocol.map(|(dir, _)| dir))?;
        loaded.materialise_small_files();
        let mut live = loaded.sampled();
        let dashboard = crate::dashboard::Dashboard::of(file, profiles);
        live.set_region_columns(
            profiles
                .iter()
                .map(|profile| crate::regions::KnownColumn {
                    profile: profile.clone(),
                    representation: dashboard.representation(&profile.name),
                })
                .collect(),
        );
        let _ = live.set_mode(self.mode);
        let mut composed = live.present()?;
        if picked.is_none() {
            composed.diagnostics.diagnostics.clear();
        }
        let draft = self.charts.draft.take();
        let square = self.charts.four_square.take();
        let stash = self.charts.draft_stash.take();
        // The draft is over the same table, so the table's work stays live
        // under it rather than going with the replaced chart.
        let work = self.charts.doc.take_protocol_work();
        let behind = self.charts.doc.take_behind_draft();
        self.open_chart(composed);
        self.charts.doc.put_behind_draft(behind);
        self.charts.draft = draft;
        self.charts.four_square = square;
        self.charts.draft_stash = stash;
        let has_countries_backdrop = brightfield_sql::emit::collect_marks(live.spec())
            .into_iter()
            .any(crate::pipeline::is_countries_backdrop);
        self.charts.doc.attach_live(live);
        self.charts.doc.put_protocol_work(work);
        // A Save writes the text the draft was loaded from, without the entry
        // that gave it the node's rows: the file reads the table by name.
        self.charts.doc.draft_text = Some(text.to_string());
        let model = &self.protocol.doc.model;
        let mut protocol_tables: Vec<String> = model
            .table()
            .map(|table| model.label_of(table).unwrap_or(table).to_string())
            .into_iter()
            .chain(
                protocol
                    .into_iter()
                    .flat_map(|(_, reads)| reads.iter().cloned()),
            )
            .collect();
        if has_countries_backdrop
            && !protocol_tables
                .iter()
                .any(|t| t.eq_ignore_ascii_case(crate::boundaries::COUNTRIES))
        {
            protocol_tables.push(crate::boundaries::COUNTRIES.to_string());
        }
        self.charts.doc.protocol_tables = protocol_tables;
        // A draft draws as its saved file does when opened: in the chart pane
        // over a few of the node's rows, or beside them while Split is open, a
        // dashboard's whole page in it.
        self.charts.doc.set_stacked_tiles(Some(0));
        self.charts.doc.wire_watch();
        wire_columns(
            &mut self.charts.doc,
            &self.protocol.doc.model,
            &self.charts.inspector_table,
        );
        // A draft's plots are no tiles of the table's dashboard: with no tile
        // column the page is no generated tile grid
        // (`ChartDoc::supports_plot_placements`), so it composes its whole
        // page as the saved file does
        // (`a_dashboard_draft_keeps_its_whole_page_and_closing_it_puts_back_the_hero_alone`).
        self.charts.doc.set_tile_columns(Vec::new());
        Ok(())
    }

    /// Put back the chart the draft took the place of, and hold no draft.
    fn put_back_the_stashed_chart(&mut self) {
        if let Err(e) = self.take_back_an_unsaved_choropleth() {
            self.say_choropleth_kept(&e);
        }
        self.charts.draft = None;
        self.charts.four_square = None;
        self.charts.four_square_worker.withdraw();
        if let Some(stash) = self.charts.draft_stash.take() {
            let work = self.charts.doc.take_protocol_work();
            self.charts.doc.unstash(stash);
            self.charts.doc.put_protocol_work(work);
            self.wire_chart_columns();
            self.reset_status_count_transition();
        }
    }

    /// **Hand the chart document the held table's columns**, as each document
    /// swap and each fresh layout of the Protocol does, keeping a draft's plots
    /// clear of the table's dashboard tiles: a draft has no tile column, so a
    /// dashboard draft composes its whole page.
    pub(super) fn wire_chart_columns(&mut self) {
        wire_columns(
            &mut self.charts.doc,
            &self.protocol.doc.model,
            &self.charts.inspector_table,
        );
        if self.charts.draft.is_some() || self.charts.doc.drawn_over.is_some() {
            self.charts.doc.set_tile_columns(Vec::new());
        }
    }

    /// **Close the draft**, as its place is closed: the chart it took the
    /// place of comes back. The draft's own work (a picked cell, a column put
    /// on the shelf) and an edited YAML buffer, which putting the chart back
    /// drops, are kept in Versions first; the table's own work (a grid view, a
    /// kept statement, a step being removed) stays live on the chart put back.
    /// The draft stays only when Versions cannot record what would be dropped,
    /// and a banner says why. Answers whether it went.
    pub(super) fn close_draft(&mut self) -> bool {
        if self.charts.draft.is_none() {
            return true;
        }
        let editor_work = self.has_evictable_editor_work();
        if !self.keep_work_a_draft_replaces() {
            return false;
        }
        if editor_work {
            self.drop_editor_buffer();
        }
        self.put_back_the_stashed_chart();
        true
    }

    /// **Keep the work a draft is about to replace in Versions**, as switching
    /// views does: the chart's edits, a picked draft, and the YAML editor's
    /// buffer, which the swap drops, are recorded as an unsaved version. The
    /// table's own work (a grid view, kept statements, steps being removed)
    /// stays live across the swap ([`crate::app::ChartDoc::take_protocol_work`])
    /// and is not what this keeps. The caller drops the editor's buffer once the
    /// swap has gone through. Nothing is kept when nothing would be dropped.
    /// When Versions cannot record it, the banner switching views raises says
    /// why, the work stays held, and the answer is false.
    fn keep_work_a_draft_replaces(&mut self) -> bool {
        if self.charts.doc.has_unsaved_chart_edit() || self.has_evictable_editor_work() {
            if let Err(why) = self.keep_unsaved_chart_and_editor() {
                self.say_unsaved_not_kept(&why);
                return false;
            }
        }
        self.unsaved_kept();
        true
    }

    /// Whether leaving the draft would drop work no file holds: a cell was
    /// picked or a column put on it, or the YAML editor holds unsaved edits.
    /// The table's own work (a grid view, kept statements, steps being
    /// removed) is not counted, since it stays live on the chart put back
    /// (`the_tables_own_work_stays_live_under_the_draft_and_after_it`).
    /// Leaving such a draft routes through [`MeridianApp::leave`] so the work
    /// is kept in Versions before the draft is dropped.
    pub(super) fn draft_holds_work(&self) -> bool {
        self.charts.draft.is_some()
            && (self.charts.doc.has_unsaved_chart_edit() || self.editor_unsaved())
    }

    /// **Drop the draft**, as a way out of it goes once the close question is
    /// answered: the chart it took the place of comes back, and the draft's
    /// edits, kept as a version by the question, go. Nothing while there is
    /// no draft, as after a Save wrote it.
    pub(super) fn drop_the_draft(&mut self) {
        if self.charts.draft.is_some() {
            self.put_back_the_stashed_chart();
        }
    }

    /// Whether the open draft's live presenting mark reads `table` itself
    /// (directly, via [`crate::data_file::SOURCE`], or via `<table>_derived`),
    /// so showing `table`'s Grid over the draft shows `table`'s rows rather
    /// than a joined table such as a choropleth's `<table>_countries`.
    fn draft_reads_table(&self, table: &AssetId) -> bool {
        let Some(source) = self.charts.doc.presenting_source_name() else {
            return true;
        };
        let Some(label) = self
            .protocol
            .doc
            .model
            .tabular_label_of(table)
            .or_else(|| self.protocol.doc.model.label_of(table))
        else {
            return true;
        };
        source == crate::data_file::SOURCE
            || source.eq_ignore_ascii_case(label)
            || crate::chart_kinds::is_derived_source_of(&source, label)
            || self.charts.doc.waiting_step_reads_table(&source, label)
    }

    /// **Keep the draft in line with the canvas**, at the head of each frame,
    /// before a move is made.
    ///
    /// A column kept on the draft's shelf edits it. A cell the last frame's
    /// four-square picked is picked. A canvas that has gone to another chart or
    /// another node leaves the draft: one that holds no work goes at once, and
    /// otherwise the way out routes through [`MeridianApp::leave`] to keep
    /// evicted edits in Versions (raising a warning banner and putting the
    /// canvas back if Versions cannot record them). A chart or dashboard on the
    /// canvas, over the draft's table or another one, is opened through
    /// [`Leaving::OpenChart`]; a report goes through [`Leaving::OpenReport`];
    /// and a grid of another node is left to the move, which goes through
    /// [`Leaving::Focus`]. The graph keeps the draft; the grid of the draft's
    /// own table keeps it while the grid is drawing its own operation form or
    /// preview (`grid_draws_own_rows`), or while the draft reads that table
    /// (`draft_reads_table`: directly, through [`crate::data_file::SOURCE`], or
    /// through `<table>_derived`). A draft whose presenting mark reads another
    /// table (such as a choropleth reading `<table>_countries`) routes through
    /// [`Leaving::Focus`] before showing its table's grid.
    pub(super) fn follow_the_draft(&mut self, ctx: &egui::Context) {
        if let Some(cell) = self.charts.cell_picked.take() {
            self.pick_suggestion(ctx, cell);
        }
        let Some(draft) = self.charts.draft.as_ref() else {
            return;
        };
        if !draft.picked && self.charts.doc.has_unsaved_edit() {
            self.mark_draft_edited();
        }
        let Some(draft) = self.charts.draft.as_ref() else {
            return;
        };
        let keeps = match &self.canvas_holds {
            CanvasHolds::Draft { table } => *table == draft.table,
            CanvasHolds::View { node: table, .. } => {
                *table == draft.table
                    && (self.grid_draws_own_rows() || self.draft_reads_table(table))
            }
            CanvasHolds::Graph | CanvasHolds::Step { .. } => true,
            CanvasHolds::Dashboard { .. } | CanvasHolds::Report { .. } | CanvasHolds::Chart => {
                false
            }
        };
        if keeps {
            return;
        }
        let table = draft.table.clone();
        if !self.draft_holds_work() {
            self.close_draft();
            return;
        }
        match self.canvas_holds.clone() {
            CanvasHolds::Dashboard { node, table: over } => {
                self.canvas_holds = CanvasHolds::Draft { table };
                self.leave(
                    ctx,
                    Leaving::OpenChart {
                        chart: node,
                        table: over,
                    },
                );
                ctx.request_repaint();
            }
            CanvasHolds::Report { node } => {
                self.canvas_holds = CanvasHolds::Draft { table };
                self.leave(ctx, Leaving::OpenReport { node });
                ctx.request_repaint();
            }
            CanvasHolds::Chart => {
                // A chart of no node is nothing the close question can open,
                // so the draft's work is kept in Versions here and the draft
                // goes, putting back the chart it took the place of. It stays,
                // under the banner, only when Versions cannot keep the work.
                let editor_work = self.has_evictable_editor_work();
                if self.keep_work_a_draft_replaces() {
                    if editor_work {
                        self.drop_editor_buffer();
                    }
                    self.drop_the_draft();
                } else {
                    self.canvas_holds = CanvasHolds::Draft { table };
                }
                ctx.request_repaint();
            }
            CanvasHolds::View {
                node,
                view: crate::protocol::NodeView::Grid,
            } if node == table => {
                self.canvas_holds = CanvasHolds::Draft { table };
                self.leave(
                    ctx,
                    Leaving::Focus {
                        node,
                        then: NodeActivity::Grid,
                    },
                );
                ctx.request_repaint();
            }
            // Another node: the move asks, and the draft goes with it.
            _ => {}
        }
    }

    /// **The four-square's keys**, while it shows and the chart pane has them:
    /// an arrow moves between its cells and Enter picks the one it is on.
    pub(super) fn four_square_keys(&mut self, ctx: &egui::Context) {
        let has_keys = self.four_square_shown().is_some()
            && self.hero_has_focus()
            && self.split_focus == NodeActivity::Chart
            && !self.charts.shelf.holds
            && self.protocol.doc.model.column_list().is_none();
        let step_refusal = self
            .four_square_shown()
            .and_then(|_| self.step_outcome_refusal());
        if let Some(square) = self.charts.four_square.as_mut() {
            square.set_step_refusal(step_refusal);
            square.set_focused(has_keys);
        }
        if !has_keys || self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        // Esc is the list's only while it has something to go back from.
        if let Some(square) = self.charts.four_square.as_mut() {
            if square.scrolls()
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                square.key(egui::Key::Escape);
                ctx.request_repaint();
            }
        }
        for key in [
            egui::Key::ArrowLeft,
            egui::Key::ArrowRight,
            egui::Key::ArrowUp,
            egui::Key::ArrowDown,
            egui::Key::Enter,
        ] {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                // egui would move its own focus on an arrow too, off the words
                // box the key may be giving it to.
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                if let Some(square) = self.charts.four_square.as_mut() {
                    square.key(key);
                }
                ctx.request_repaint();
            }
        }
    }

    /// What the last frame left of the change a draft started with, and the
    /// words box's keys, ahead of the shelf's and the frame's, while the
    /// list shows.
    pub(super) fn start_words_keys(&mut self, ctx: &egui::Context) {
        self.settle_started_change();
        // The canvas draws the chart in the list's place while the shelf
        // previews a column. egui leaves the keys with a box no longer drawn,
        // and the window's own keys wait for it.
        if self.four_square_shown().is_none() || self.charts.doc.shelf_preview().is_some() {
            ctx.memory_mut(|m| m.surrender_focus(crate::four_square::words_id()));
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        if let Some(square) = self.charts.four_square.as_mut() {
            square.words_keys(ctx);
        }
    }

    /// The crumbs a draft is named with: the table it reads, then its name.
    pub(super) fn draft_crumbs(&self, table: &AssetId) -> Vec<String> {
        let label = self
            .protocol
            .doc
            .model
            .label_of(table)
            .unwrap_or(table)
            .to_string();
        let name = self
            .charts
            .draft
            .as_ref()
            .map_or_else(String::new, |d| d.name.clone());
        vec![label, name]
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Boot, MeridianApp};
    use crate::design::Mode;

    #[test]
    fn put_back_the_stashed_chart_resets_status_count_transition() {
        let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
        let stash = app.charts.doc.stash();
        app.charts.draft_stash = Some(stash);
        app.last_status_count_displayed = Some("10 of 36 rows".to_string());
        let epoch_before = app.status_count_epoch;

        app.put_back_the_stashed_chart();

        assert_eq!(
            app.status_count_epoch,
            epoch_before.wrapping_add(1),
            "restoring a stashed chart must advance status_count_epoch so counts snap"
        );
        assert_eq!(app.last_status_count_displayed, None);
    }
}

//! The model pane: the tables an own-files open found and the joins between them, shown three
//! ways — a diagram, a list, or the Ossie file the model is written as.
//!
//! The pane reads one document, [`ModelPane`]: the Protocol folder the open made, the model
//! written beside it, which of the three views is showing and what is selected. A summary line
//! heads every view, and when the open passed over files, a second line names each one with its
//! reason. `v` steps through the views (`cycle-model-view` in the keyboard registry), and the
//! palette names each view on its own.
//!
//! The diagram is the model scene ([`brightfield_render::model_scene::render_model`]) rastered
//! through Vello into a slot of the window's canvas host, as an arc Protocol's panel tiles are;
//! a click on it selects what [`brightfield_render::model_scene::hit_test`] finds under the
//! pointer. [`ModelPane::save_model`] is how a changed model reaches the folder: it writes the
//! Ossie file, rewrites the silver steps for it and runs the Protocol again. After each run, and
//! when the pane opens over a Protocol already run, each join's evidence is measured again over the
//! silver tables ([`measure_joins`]); a join the data no longer bears out carries a warning, which
//! its pill and its inspector show. Rediscover ([`REDISCOVER_MODEL`]) runs discovery again and
//! folds what it proposes around what the analyst decided.
//!
//! Discovery's passes run on a worker while the analyst works on the model the pane shows: the
//! full pass after the open, and the sample pass then the full pass after each Rediscover. The
//! window polls the running pass each frame ([`ModelPane::poll_discovery`]); when it lands, it is
//! folded into the model as it stands then, once any hand edit waiting in the file view has been
//! read, and saved when that changes it.
//!
//! What is selected belongs to the pane, not to a view: a click on a card or a join on the
//! diagram, or on a row of the list, selects it, and in either view what is not connected to the
//! selection dims. While something is selected the inspector ([`crate::model_inspector`]) stands
//! beside the view, and the actions it offers come back to [`ModelPane::dispatch`].
//!
//! The reshape verbs ([`RESHAPE_VERBS`]) change the model from the keyboard and the palette as the
//! inspector's buttons do from the pointer: each one names the selection to
//! [`ModelPane::reshape_action`], and the action it answers goes through the same dispatch, which
//! applies the edit, writes the file, rewrites silver and runs the Protocol before the next frame
//! draws. A drag from one card to another on the diagram opens the add-join picker between them.
//! What came of the last action stands in a status line under the summary.
//!
//! The file view is an editor over the Ossie file. Each pause in typing, [`FILE_PAUSE_MS`] after
//! the last change, reads the text through [`crate::model_file::read_hand_edit`]: a text
//! Brightfield reads becomes the model, the diagram and the file, with what the edit changed
//! marked as the analyst's; one it cannot read leaves the model standing and says why, at its
//! line, under the editor. A pause neither rewrites silver nor runs the Protocol, since the text
//! is still being typed: that happens once, when the editor lets go of the keyboard or the file
//! view is left, as a save from an action would have done it. Under it too stands a warning for each thing the file
//! holds that Brightfield does not act on. The window drives the pause with
//! [`ModelPane::tick_file_edit`]. Shown with something selected, the file scrolls to it.
//!
//! The editor's text is the analyst's while the editor holds the keyboard: an applied edit writes
//! the file as the writer emits it, and the editor takes that text only once it lets go of the
//! keyboard with no refused edit in it. A reshape reads a waiting edit first, and is refused while
//! the editor holds one that does not read; Discard edit puts the file back in the editor.

use std::path::{Path, PathBuf};

use brightfield_engine::semantic::SchemaCatalogue;
use brightfield_keys::{Altitude, BindingContext};
use brightfield_ossie::{merge_discovery, Edit, Evidence, ListRow, Model, ModelLayout};
use brightfield_render::canvas_host::{Color, PixelSize};
use brightfield_render::model_scene::{
    card_port_point, dataset_lit, hit_test_detailed, relationship_lit, render_model_interactive,
    DragWire, ModelFocus, ModelHit, ModelHover, Selection,
};
use brightfield_workbench::registry::Slot;
use brightfield_workbench::{
    chrome, EmptyState, Handled, Icon, Item, ItemCtx, ItemId, ItemRegistry, ItemSpec, PaneKey,
    Subject, Verb,
};
use meridian_design::{semantic, spacing};

use crate::canvas::EguiCanvasHost;
use crate::design::Mode;
use crate::discovery::{
    write_model_file, Answer, Discovery, Dovetail, Pass, RunningPass, MODEL_FILE,
};
use crate::editor::Access;
use crate::model_file::{self, Kept};
use crate::model_inspector::{self, Inspected, InspectorDrawn, ModelAction, ModelPicker};
use crate::own_files::{self, OwnProtocol};
use crate::run::Runner;

/// The model pane's item id.
pub const MODEL: ItemId = ItemId::new("model-pane");

/// The slot the diagram's raster is filed under in the canvas host.
const DIAGRAM_SLOT: PaneKey = PaneKey::new(MODEL);

const ICON_MODEL: Icon = Icon("model");

/// The verb that steps through the three views.
pub const CYCLE_MODEL_VIEW: &str = "cycle-model-view";

/// Why the model window's Run does not run a Protocol whose steps read a secret.
pub const MODEL_RUN_NEEDS_SECRETS: &str = "A step of this Protocol reads a secret. Run it from \
     its Protocol window, which asks for the secrets it is missing first.";
/// The verbs that show one view each, in the order `v` steps through them.
const SHOW_VIEW: [(&str, ModelView); 3] = [
    ("show-model-diagram", ModelView::Diagram),
    ("show-model-list", ModelView::List),
    ("show-model-file", ModelView::File),
];

/// How long the file view's text must rest after an edit before it is read, in milliseconds.
/// Longer than [`crate::typed_sql::TYPED_PAUSE`], whose reads run on data already loaded.
pub const FILE_PAUSE_MS: u64 = 300;

/// The width of the Discard edit control at the end of a refused edit's error line.
const DISCARD_WIDTH: f32 = 96.0;

/// Which way the model is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModelView {
    /// The tables as cards in role bands, with the joins drawn between them.
    #[default]
    Diagram,
    /// One row per table, grouped by role, with a gutter naming its joins.
    List,
    /// The Ossie file, in an editor the analyst can change it in.
    File,
}

impl ModelView {
    /// The view `v` steps to from this one: diagram, list, file, and round again.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            ModelView::Diagram => ModelView::List,
            ModelView::List => ModelView::File,
            ModelView::File => ModelView::Diagram,
        }
    }

    /// The name the pane's view switch shows.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            ModelView::Diagram => "Diagram",
            ModelView::List => "List",
            ModelView::File => "Ossie file",
        }
    }
}

/// The verbs the model pane's palette offers: every verb the registry scopes to the model
/// altitude, in the registry's order. Each of the pane's own changes the view or
/// the model when chosen; the ribbon's, which the window offers wherever the
/// ribbon is drawn, move the ribbon.
#[must_use]
pub fn model_palette_verbs() -> Vec<&'static str> {
    brightfield_keys::registry()
        .iter()
        .filter(|v| v.applies_at(Altitude::Model))
        .map(|v| v.longname)
        .collect()
}

/// The verbs that change the model, each acting on the selection.
pub const RESHAPE_VERBS: [&str; 11] = [
    "keep-join",
    "drop-join",
    "add-join",
    "change-join-keys",
    "set-role",
    "fold-table",
    "unfold-table",
    "split-combined-table",
    "leave-out-table",
    "include-table",
    "retype-column",
];

/// The verb that runs discovery again and folds what it proposes around the analyst's decisions.
pub const REDISCOVER_MODEL: &str = "rediscover-model";

/// How long a discovery pass held for an edit whose file could not be written waits before it tries
/// the write again, in milliseconds.
pub const WRITE_RETRY_MS: u64 = 2_000;

/// Whether `longname` is one of the model pane's verbs.
#[must_use]
pub fn is_model_verb(longname: &str) -> bool {
    longname == CYCLE_MODEL_VIEW
        || longname == REDISCOVER_MODEL
        || SHOW_VIEW.iter().any(|(verb, _)| *verb == longname)
        || RESHAPE_VERBS.contains(&longname)
}

/// The model pane's registry: its one pane, the centre of the model document.
#[must_use]
pub fn model_registry() -> ItemRegistry<ModelPane> {
    ItemRegistry::new(vec![ItemSpec {
        id: MODEL,
        slot: Slot::Centre,
        toggle: None,
        make: || Box::new(ModelItem),
    }])
}

/// A header action button drawn beside the view switch (`+ Add join`, `Rediscover`).
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderButtonDrawn {
    /// The label on the button.
    pub label: String,
    /// Where the button was laid out.
    pub rect: egui::Rect,
    /// Whether the button was styled dimmed (still clickable so clicks report why).
    pub dimmed: bool,
    /// Optional tooltip / refusal reason when dimmed.
    pub tooltip: Option<String>,
}

/// Inline action buttons drawn on one row of the List view.
#[derive(Debug, Clone, PartialEq)]
pub struct ListRowActionsDrawn {
    /// The join or table the row represents.
    pub subject: Selection,
    /// Each inline button's label and rect, in visual left-to-right order.
    pub buttons: Vec<(String, egui::Rect)>,
}

/// What the pane drew in the last frame it was drawn in: the view, and the text of each line it
/// handed the painter, in order. Recorded so a test reads what was drawn rather than what the
/// document holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelDrawn {
    /// The view the body was drawn as.
    pub view: Option<ModelView>,
    /// The summary line; what the model was found from, when discovery recorded it; when files
    /// were passed over, the line naming them; and what came of the last action.
    pub header: Vec<String>,
    /// The header action buttons beside the view switch (`+ Add join`, `Rediscover`).
    pub header_buttons: Vec<HeaderButtonDrawn>,
    /// The section headings drawn in List view (`Joins (N)`, `Tables (N)`).
    pub list_sections: Vec<String>,
    /// Inline buttons drawn on each List view row.
    pub list_actions: Vec<ListRowActionsDrawn>,
    /// The body's lines: the list's rows or the file's lines. Empty for the diagram.
    pub body: Vec<String>,
    /// Where the diagram's raster was laid out, in window-space logical points.
    pub diagram: Option<egui::Rect>,
    /// Where each list row was laid out, in the order of [`ModelDrawn::body`].
    pub list_rows: Vec<egui::Rect>,
    /// The joins the list's gutter routed between its rows.
    pub routes: Vec<RouteDrawn>,
    /// Whether each list row was drawn lit, in the order of [`ModelDrawn::body`]: with a
    /// selection, a row not connected to it is drawn dimmed
    /// (`a_list_row_selects_and_the_rest_dims` in `tests/model_inspector.rs`).
    pub list_lit: Vec<bool>,
    /// What the inspector drew, when something was selected.
    pub inspector: Option<InspectorDrawn>,
    /// Where the file view's editor was laid out, when the file view was drawn.
    pub file_editor: Option<egui::Rect>,
    /// Where the Discard edit control beside a refused edit's error line was laid out.
    pub file_discard: Option<egui::Rect>,
    /// The line the file view scrolled to this frame, 1-based: the selection's, the first frame
    /// the file view shows it.
    pub file_scrolled_to: Option<usize>,
    /// The lines under the file view's editor: why the last text could not be read, then each
    /// warning.
    pub file_notes: Vec<String>,
}

/// What the diagram's raster depends on: when any of it changes, the scene is drawn again.
#[derive(Debug, Clone, PartialEq)]
struct DiagramKey {
    generation: u64,
    dev: PixelSize,
    dark: bool,
    selected: Option<Selection>,
    hover: ModelHover,
    drag: Option<DragWire>,
}

/// The model document: the Protocol folder an open made, its model, and how it is shown.
pub struct ModelPane {
    /// The Protocol folder the model belongs to.
    pub protocol: OwnProtocol,
    /// The model as last read or written.
    pub model: Model,
    /// Which way the model is shown.
    pub view: ModelView,
    /// What is selected on the diagram.
    pub focus: ModelFocus,
    runner: Runner,
    layout: ModelLayout,
    /// The Ossie file's text, as it is on disk.
    file_text: String,
    /// The file view's text, as the analyst is editing it.
    file_draft: String,
    /// The text the pause last read, so each text is read once.
    file_read: String,
    /// The model of the text a hand edit starts from: the one the editor last took from disk, or
    /// its own text as last read, so only what that held counts as deleted when the edit lacks it.
    file_base: Model,
    /// The draft as it stood when the pause was armed, and when the pause is out.
    file_pause: Option<(String, u64)>,
    /// Why the last text read did not become the model.
    file_error: Option<String>,
    /// What the file holds that Brightfield does not act on, written back with each save.
    kept: Kept,
    /// The selection the file view last scrolled to, while the file view shows.
    file_scrolled_for: Option<Selection>,
    /// Whether the file view's editor held the keyboard when the pane was last drawn.
    file_focused: bool,
    /// Whether the last text read was refused, so it stays in the editor until put right or
    /// discarded.
    draft_refused: bool,
    /// Whether the last text read was a model whose file could not be written, so it stays in
    /// the editor, and is read again by the next Save, rather than the file's text taking its
    /// place.
    draft_unwritten: bool,
    /// Whether a text the editor read was written as the model without the Protocol run for it,
    /// which happens once the editor lets go of the keyboard or the file view is left.
    run_owed: bool,
    /// Whether a run for the model was started without its joins then being measured, because it
    /// failed or the measurement did, so the next Run that succeeds measures them.
    joins_unmeasured: bool,
    /// Bumped whenever the model changes, so the diagram is drawn again.
    generation: u64,
    raster: Option<(DiagramKey, egui::TextureId)>,
    drawn: ModelDrawn,
    /// The FineType catalogue the inspector names column types from, when a bundle is staged.
    catalogue: Option<SchemaCatalogue>,
    /// What the inspector shows for the selection, read for the model generation beside it.
    inspected: Option<(Selection, u64, Option<Inspected>)>,
    /// Reference-dataset join suggestions computed by the window for the
    /// currently inspected table.
    reference_joins: crate::reference_joins::TableReferenceSuggestions,
    /// The actions the inspector's buttons chose in the last frame, for the window to dispatch.
    actions: Vec<ModelAction>,
    /// The choice the inspector is asking for, while one is open.
    picker: Option<ModelPicker>,
    /// When the host docks the Join Profile workbench below the Model canvas,
    /// relationship selections hide the right-side [`model_inspector`] panel
    /// (unless an explicit inspector picker is open).
    pub(crate) suppress_join_inspector: bool,
    /// What came of the last action, for the status line.
    status: Option<String>,
    /// Current pointer hover target on the diagram.
    hover: ModelHover,
    /// Active drag wire on the diagram, while a card or connector port drag lasts.
    drag_wire: Option<DragWire>,
    /// Whether the active drag started from a `+` connector port (column-port-to-column drops
    /// immediately create a join; card-body drags open the add-join picker).
    drag_from_port: bool,
    /// Relationship whose edge pill was right-clicked on the diagram, while its context menu lasts.
    context_edge: Option<String>,
    /// Discovery's pass, while it runs on its worker.
    running_pass: Option<RunningPass>,
    /// A pass's answer once it has landed, while it waits for the file view's edit to be settled
    /// before it is folded in.
    landed: Option<(Pass, Answer)>,
    /// When a held pass next tries the write of an edit whose file could not be written, on
    /// the frame clock, so a folder that refuses it is not written to on every poll.
    write_retry_due: Option<u64>,
    /// Optional pre-run drain handle invoked before any `arc` subprocess opens
    /// the Protocol database for writing (including the runs after an editor pause
    /// and after a discovery pass lands).
    before_run: Option<crate::join_profile_worker::JoinProfileDrainHandle>,
    /// Optional pre-run drain handle for [`crate::reference_joins::ReferenceMatchWorker`].
    before_run_reference: Option<crate::reference_joins::ReferenceMatchDrainHandle>,
}

/// What became of a [`ModelAction`] the pane dispatched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatched {
    /// The action was taken; the words say what changed.
    Done(String),
    /// The action opened a picker in the inspector; the words say what it asks.
    Picking(String),
    /// The action was refused or failed; the words say why.
    Failed(String),
    /// The action opens rows in the grid, which is the window's to do.
    OpenInGrid(Selection),
    /// The action materialises a join into a Protocol step (or opens its existing step).
    MaterialiseJoin(String),
    /// The action accepts a suggested reference-dataset join.
    AcceptReferenceJoin(Box<crate::reference_joins::ReferenceJoinRequest>),
    /// The action undoes the most recently accepted reference join.
    UndoReferenceJoin,
}

/// Partition `model.relationships` into relationships whose endpoints are both
/// in `model.datasets` (acted on by the pane) and foreign-table relationships
/// set aside into [`Kept`].
fn partition_kept_relationships(model: &mut Model) -> Vec<brightfield_ossie::Relationship> {
    let tables: Vec<String> = model.datasets.iter().map(|d| d.name.clone()).collect();
    let (acted, set_aside): (Vec<_>, Vec<_>) = std::mem::take(&mut model.relationships)
        .into_iter()
        .partition(|r| tables.contains(&r.from) && tables.contains(&r.to));
    model.relationships = acted;
    set_aside
}

impl ModelPane {
    /// Open the model written in `protocol`'s folder. `runner` runs the Protocol when
    /// [`Self::save_model`] changes it.
    ///
    /// # Errors
    ///
    /// When the model file cannot be read or is not an Ossie document Brightfield reads.
    pub fn open(protocol: OwnProtocol, runner: Runner) -> Result<Self, String> {
        let path = protocol.dir.join(MODEL_FILE);
        let file_text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut model =
            brightfield_ossie::read(&file_text).map_err(|e| format!("{}: {e}", path.display()))?;
        // A join the file holds between tables the model does not, as choosing a choropleth
        // records one from its join step to the bundled countries, is set aside as the file view
        // sets one aside: left out of the diagram and the silver steps, and written back with the
        // model at each Save.
        let file_base = model.clone();
        let set_aside = partition_kept_relationships(&mut model);
        let mut pane = Self {
            protocol,
            layout: brightfield_render::model_scene::lay_out(&model),
            file_base,
            model,
            view: ModelView::default(),
            focus: ModelFocus::default(),
            runner,
            file_draft: file_text.clone(),
            file_read: file_text.clone(),
            file_text,
            file_pause: None,
            file_error: None,
            kept: Kept {
                relationships: set_aside,
                roles: Vec::new(),
            },
            file_scrolled_for: None,
            file_focused: false,
            draft_refused: false,
            draft_unwritten: false,
            run_owed: false,
            joins_unmeasured: false,
            generation: 0,
            raster: None,
            drawn: ModelDrawn::default(),
            catalogue: match brightfield_engine::LoadOptions::packaged().type_source {
                Some(brightfield_engine::semantic::TypeSourceSpec::Bundle(dir)) => {
                    brightfield_engine::semantic::catalogue_in(&dir)
                }
                _ => None,
            },
            inspected: None,
            reference_joins: crate::reference_joins::TableReferenceSuggestions::default(),
            actions: Vec::new(),
            picker: None,
            suppress_join_inspector: false,
            status: None,
            hover: ModelHover::default(),
            drag_wire: None,
            drag_from_port: false,
            context_edge: None,
            running_pass: None,
            landed: None,
            write_retry_due: None,
            before_run: None,
            before_run_reference: None,
        };
        // A Protocol already run has silver tables to measure the joins over; one not yet run
        // has none, and nothing is measured.
        if let Err(e) = pane.reverify(false) {
            pane.status = Some(format!("The joins could not be measured again: {e}"));
        }
        Ok(pane)
    }

    /// Step to the next view.
    pub fn cycle_view(&mut self) {
        self.view = self.view.next();
    }

    /// Perform one of the pane's verbs, and say whether `longname` was one.
    pub fn perform(&mut self, longname: &str) -> bool {
        if longname == CYCLE_MODEL_VIEW {
            self.cycle_view();
            return true;
        }
        match SHOW_VIEW.iter().find(|(verb, _)| *verb == longname) {
            Some((_, view)) => {
                self.view = *view;
                true
            }
            None => false,
        }
    }

    /// `7 tables · 6 joins · 1 possible · 1 unclear`.
    #[must_use]
    pub fn summary_line(&self) -> String {
        brightfield_ossie::summary(&self.model)
    }

    /// The files the open passed over, each with the first line of its reason:
    /// `2 files skipped: notes.txt (not a kind of file Brightfield reads), …`. `None` when the
    /// open skipped no file.
    #[must_use]
    pub fn skipped_line(&self) -> Option<String> {
        skipped_line_of(&self.protocol.sources.skipped)
    }

    /// The Ossie file's text as it is on disk.
    #[must_use]
    pub fn file_text(&self) -> &str {
        &self.file_text
    }

    /// The file view's text, as the analyst is editing it.
    #[must_use]
    pub fn file_draft(&self) -> &str {
        &self.file_draft
    }

    /// Put `text` in the file view's editor, as typing there does. It is read once the pause
    /// after it is out ([`Self::tick_file_edit`]).
    pub fn set_file_draft(&mut self, text: String) {
        self.file_draft = text;
    }

    /// Tick the file view's pause at `now_ms`: an edit since the last read arms it, a further
    /// edit arms it again, and once the text has rested [`FILE_PAUSE_MS`] it is read. Answers
    /// what came of a read when one was made: `Err` with why the text was refused or its run
    /// failed, which [`Self::file_error`] then says too.
    ///
    /// An editor that has let go of the keyboard, with no refused edit in it, takes the file's
    /// text here. A read writes the model and the file without running the Protocol for it while
    /// the editor holds the keyboard in the file view; the run comes on the first tick after the
    /// editor lets go or the file view is left, and its outcome is answered as a read's is.
    pub fn tick_file_edit(&mut self, now_ms: u64) -> Option<Result<(), String>> {
        let ran = self.run_if_owed();
        if !self.file_focused
            && !self.draft_refused
            && !self.draft_unwritten
            && self.file_draft == self.file_read
            && self.file_draft != self.file_text
        {
            self.resync_draft();
        }
        if self.file_draft == self.file_read {
            self.file_pause = None;
            return ran;
        }
        match &self.file_pause {
            Some((armed, due)) if *armed == self.file_draft && now_ms >= *due => {
                self.file_pause = None;
                let read = self.read_file_draft();
                Some(match (read, self.run_if_owed()) {
                    (Ok(()), Some(run)) => run,
                    (read, _) => read,
                })
            }
            Some((armed, _)) if *armed == self.file_draft => ran,
            _ => {
                self.file_pause = Some((self.file_draft.clone(), now_ms + FILE_PAUSE_MS));
                ran
            }
        }
    }

    /// Settle what the pane holds and no run has followed, as Save does before the window leaves
    /// it: the file view's edit is settled (`settle_file_edit`), and a run it owes, or an
    /// earlier read owed, is made, as Run settles them ([`Self::run_whole`]).
    ///
    /// # Errors
    ///
    /// An edit that does not read, a file that could not be written, or the run's failure.
    pub fn save_draft(&mut self) -> Result<(), String> {
        self.settle_file_edit()?;
        // A Protocol the analyst stopped trusting while it was open is saved without its run: the
        // save is not refused for a run it cannot make, and nothing is left unsaved for the close
        // question to ask about again. The next Run, once it is trusted, measures the joins.
        if self.run_owed && crate::trust::refuses_run(&self.protocol.dir) {
            self.run_owed = false;
            self.joins_unmeasured = true;
            own_files::write_silver(&self.protocol, &self.model)?;
            return own_files::drop_unmade_silver(&self.protocol, &self.model);
        }
        if self.run_owed {
            self.run_silver(true)?;
        }
        Ok(())
    }

    /// Whether the file view holds text its file does not: an edit waiting out its pause, or one
    /// that was read and refused, or whose file could not be written, which stays in the editor as
    /// typed until it is fixed or discarded.
    #[must_use]
    pub fn file_edit_unsaved(&self) -> bool {
        self.file_draft != self.file_read
            || ((self.draft_refused || self.draft_unwritten) && self.file_draft != self.file_text)
    }

    /// Whether a text the editor read is the model without the Protocol having run for it yet.
    #[must_use]
    pub fn run_waiting(&self) -> bool {
        self.run_owed
    }

    /// Run the Protocol for a model the editor's text made, once the editor no longer holds the
    /// keyboard in the file view; `None` when no run is owed or the editor still holds it.
    fn run_if_owed(&mut self) -> Option<Result<(), String>> {
        if !self.run_owed || (self.file_focused && self.view == ModelView::File) {
            return None;
        }
        let ran = self.run_silver(true);
        self.file_error = ran.as_ref().err().cloned();
        Some(ran)
    }

    /// Whether an edit in the file view is waiting out its pause, so the window draws again to
    /// read it.
    #[must_use]
    pub fn file_edit_armed(&self) -> bool {
        self.file_draft != self.file_read
    }

    /// Why the last text the file view read did not become the model: `Line 3: …`.
    #[must_use]
    pub fn file_error(&self) -> Option<&str> {
        self.file_error.as_deref()
    }

    /// A line for each thing the file holds that Brightfield does not act on.
    #[must_use]
    pub fn file_warnings(&self) -> Vec<String> {
        model_file::warnings(&self.model, &self.kept)
    }

    /// Put the file back in the editor, dropping the edit in it: what Discard edit does.
    pub fn discard_file_edit(&mut self) {
        self.resync_draft();
        self.file_error = None;
    }

    /// The editor takes the file's text, and what an earlier text held but the file does not
    /// is let go.
    fn resync_draft(&mut self) {
        self.file_draft.clone_from(&self.file_text);
        self.file_read.clone_from(&self.file_text);
        // The file is the one Brightfield last wrote, which it reads.
        self.file_base =
            brightfield_ossie::read(&self.file_text).unwrap_or_else(|_| self.model.clone());
        self.file_pause = None;
        self.draft_refused = false;
        self.draft_unwritten = false;
        self.kept.roles.clear();
    }

    /// Read the file view's text and, when Brightfield reads it and it changes the model, make it
    /// the model and write the file, with the Protocol's run owed ([`Self::run_if_owed`]). The
    /// editor keeps the text as typed.
    fn read_file_draft(&mut self) -> Result<(), String> {
        self.file_read = self.file_draft.clone();
        self.draft_unwritten = false;
        self.file_pause = None;
        // The tables a discovery pass could propose, which is what a hand deletion holds.
        let names: Vec<String> = self
            .protocol
            .sources
            .tables
            .iter()
            .map(|t| t.name.clone())
            .collect();
        let sources: Vec<&str> = names.iter().map(String::as_str).collect();
        let result = match model_file::read_hand_edit(
            &self.model,
            &self.file_base,
            &self.kept.relationships,
            &sources,
            &self.file_draft,
        ) {
            // Nothing the file holds changed, only the text's layout or a role it ignores:
            // nothing to write or run.
            Ok(edit)
                if edit.model == self.model
                    && edit.kept.relationships == self.kept.relationships =>
            {
                self.file_base = edit.typed;
                self.kept = edit.kept;
                self.draft_refused = false;
                Ok(())
            }
            Ok(edit) => {
                // The text reads, so whatever came of its write, it is no longer a refused one.
                self.draft_refused = false;
                // The next edit of this text starts from it, as typed, once it is written.
                let base = std::mem::replace(&mut self.file_base, edit.typed);
                // The run waits until the typing is done ([`Self::run_if_owed`]).
                let saved = self.write_model(edit.model, edit.kept, true);
                if saved.is_ok() {
                    self.run_owed = true;
                } else {
                    self.file_base = base;
                    self.draft_unwritten = true;
                }
                self.let_go_of_what_is_gone();
                saved
            }
            Err(e) => {
                self.draft_refused = true;
                Err(e)
            }
        };
        self.file_error = result.as_ref().err().cloned();
        result
    }

    /// Settle the file view's edit before anything writes the model, runs it or folds discovery
    /// into it, so none of them works from the model before the edit or puts the file's text over
    /// it: Save, a reshape or an inspector action, Rediscover, Run, and a discovery pass landing all
    /// come through here. An edit still waiting out its pause is read, and so is one read before
    /// that was refused or whose file could not be written, which may read or write now.
    ///
    /// # Errors
    ///
    /// An edit that does not read, or the reason its file could not be written; either way the
    /// edit stays in the file view as typed, and the caller stops.
    fn settle_file_edit(&mut self) -> Result<(), String> {
        if self.file_draft == self.file_read && !self.draft_refused && !self.draft_unwritten {
            return Ok(());
        }
        // What the read made of the text stands in the file view either way. A text that does
        // not read is named by its first line, as the file view names it; one that reads but
        // could not be written answers the write's own error.
        match self.read_file_draft() {
            Err(e) if self.draft_refused => Err(format!(
                "The file has an edit that cannot be read. Fix or discard it first. {}",
                e.lines().next().unwrap_or_default()
            )),
            read => read,
        }
    }

    /// Let the selection and the open picker go when the model no longer holds their subject.
    fn let_go_of_what_is_gone(&mut self) {
        let held = match &self.focus.selected {
            Some(Selection::Dataset(name)) => self.model.datasets.iter().any(|d| d.name == *name),
            Some(Selection::Relationship(name)) => {
                self.model.relationships.iter().any(|r| r.name == *name)
            }
            None => true,
        };
        if !held {
            self.focus.selected = None;
        }
        // A picker asks about a table or join, which may have gone while it was open.
        let asks_of_what_is_gone = self.picker.as_ref().is_some_and(|p| match p.subject() {
            Selection::Dataset(name) => !self.model.datasets.iter().any(|d| d.name == name),
            Selection::Relationship(name) => {
                !self.model.relationships.iter().any(|r| r.name == name)
            }
        });
        if asks_of_what_is_gone {
            self.picker = None;
        }
    }

    /// The diagram's layout, as last laid out from the model.
    #[must_use]
    pub fn layout(&self) -> &ModelLayout {
        &self.layout
    }

    /// The choice the inspector is asking for, while one is open.
    #[must_use]
    pub fn picker(&self) -> Option<&ModelPicker> {
        self.picker.as_ref()
    }

    /// The open picker, to change what it has chosen.
    pub fn picker_mut(&mut self) -> Option<&mut ModelPicker> {
        self.picker.as_mut()
    }

    /// What came of the last action: what changed, what a picker asks, or why it was refused.
    #[must_use]
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    /// The action reshape verb `longname` takes on the selection, or why it takes none: a join's
    /// verb with no join selected, say. `None` when `longname` is not a reshape verb.
    #[must_use]
    pub fn reshape_action(&self, longname: &str) -> Option<Result<ModelAction, String>> {
        use brightfield_keys::{Condition, Need, Selected};
        if !RESHAPE_VERBS.contains(&longname) {
            return None;
        }
        // The sentence the verb declares for the selection it acts on
        // (`the_refusals_the_window_says_are_declared`).
        let declared = |selected: Selected| {
            brightfield_keys::sentence(longname, Need::Selected(selected)).unwrap_or_default()
        };
        let join = || match &self.focus.selected {
            Some(Selection::Relationship(name)) => Ok(name.clone()),
            _ => Err(declared(Selected::ModelJoin)),
        };
        let table = || match &self.focus.selected {
            Some(Selection::Dataset(name)) => Ok(name.clone()),
            _ => Err(declared(Selected::ModelTable)),
        };
        let add_join_table = || {
            let mut materialised = self
                .model
                .datasets
                .iter()
                .filter(|d| model_inspector::materialised(&self.model, &d.name))
                .map(|d| d.name.as_str());
            let first = materialised.next();
            let second = materialised.next();
            if first.is_none() || second.is_none() {
                return Err(brightfield_keys::sentence(
                    "add-join",
                    Need::Condition(Condition::TwoModelTables),
                )
                .unwrap_or_default());
            }
            match &self.focus.selected {
                Some(Selection::Dataset(name)) => Ok(name.clone()),
                None | Some(Selection::Relationship(_)) => {
                    Ok(first.unwrap_or_default().to_string())
                }
            }
        };
        Some(match longname {
            "keep-join" => join().map(ModelAction::Keep),
            "drop-join" => join().map(ModelAction::Drop),
            "change-join-keys" => join().map(ModelAction::ChangeKeys),
            "add-join" => add_join_table().map(ModelAction::AddJoin),
            "set-role" => table().map(ModelAction::PickRole),
            "fold-table" => table().map(ModelAction::FoldInto),
            "unfold-table" => table().and_then(|name| {
                let folded = self
                    .model
                    .datasets
                    .iter()
                    .any(|d| d.name == name && d.meta.folded_into.is_some());
                if folded {
                    Ok(ModelAction::Unfold(name))
                } else {
                    Err(format!("{name} is not folded into another table"))
                }
            }),
            "split-combined-table" => table().and_then(|name| {
                let combined = self
                    .model
                    .datasets
                    .iter()
                    .any(|d| d.name == name && d.meta.combination.is_some());
                if combined {
                    Ok(ModelAction::Split(name))
                } else {
                    Err(format!("{name} is not combined from other tables"))
                }
            }),
            // Each of these two refuses a table already as it would leave it, so a stray key
            // changes nothing and marks nothing the analyst's.
            "leave-out-table" => table().and_then(|name| {
                if self.is_excluded(&name) {
                    Err(format!("{name} is already left out of the model"))
                } else {
                    Ok(ModelAction::LeaveOut(name))
                }
            }),
            "include-table" => table().and_then(|name| {
                if self.is_excluded(&name) {
                    Ok(ModelAction::Include(name))
                } else {
                    Err(format!("{name} is not left out of the model"))
                }
            }),
            _ => table().map(ModelAction::RetypeColumn),
        })
    }

    /// Whether the model leaves the table `name` out.
    fn is_excluded(&self, name: &str) -> bool {
        self.model
            .datasets
            .iter()
            .any(|d| d.name == name && d.meta.excluded)
    }

    /// Whether performing reshape verb `longname` on the current selection can
    /// open the Protocol database for writing.
    #[must_use]
    pub fn reshape_writes_protocol_db(&self, longname: &str) -> bool {
        if longname == REDISCOVER_MODEL {
            return true;
        }
        matches!(
            self.reshape_action(longname),
            Some(Ok(action)) if action.writes_protocol_db()
        )
    }

    /// Perform reshape verb `longname` on the selection, or Rediscover on the whole model, and
    /// answer what came of it; `None` when `longname` is neither.
    pub fn perform_reshape(&mut self, longname: &str) -> Option<Dispatched> {
        if longname == REDISCOVER_MODEL {
            // The same discoverer the open uses ([`crate::data_file::open_any`]).
            let dovetail = Dovetail::new(&self.runner);
            return Some(self.rediscover(dovetail));
        }
        Some(match self.reshape_action(longname)? {
            Ok(action) => self.dispatch(action),
            Err(e) => {
                self.status = Some(e.clone());
                Dispatched::Failed(e)
            }
        })
    }

    /// What the pane drew in the last frame it was drawn in.
    #[must_use]
    pub fn drawn(&self) -> &ModelDrawn {
        &self.drawn
    }

    /// Provide the latest background reference-join suggestions for the
    /// currently selected table so the Model inspector renders them.
    pub fn set_reference_joins(
        &mut self,
        suggestions: crate::reference_joins::TableReferenceSuggestions,
    ) {
        self.reference_joins = suggestions;
    }

    /// What the inspector shows for the selection, read from the model and the Protocol's
    /// database once for each selection and model, and kept until either changes. `None` with
    /// no selection, or a selection the model no longer holds.
    pub fn inspected(&mut self) -> Option<&Inspected> {
        let selected = self.focus.selected.clone()?;
        let fresh = self
            .inspected
            .as_ref()
            .is_some_and(|(s, generation, _)| *s == selected && *generation == self.generation);
        if !fresh {
            let found = model_inspector::inspect(
                &self.protocol.dir,
                &self.model,
                &selected,
                self.catalogue.as_ref(),
            );
            self.inspected = Some((selected, self.generation, found));
        }
        self.inspected.as_ref()?.2.as_ref()
    }

    /// The actions the inspector offers for the selection, in the order its buttons stand.
    #[must_use]
    pub fn offered_actions(&self) -> Vec<ModelAction> {
        match &self.focus.selected {
            Some(Selection::Relationship(name)) => model_inspector::join_actions(&self.model, name),
            Some(Selection::Dataset(name)) => model_inspector::table_actions(&self.model, name),
            None => Vec::new(),
        }
    }

    /// Take the actions the inspector's buttons chose since the last call.
    pub fn take_actions(&mut self) -> Vec<ModelAction> {
        std::mem::take(&mut self.actions)
    }

    /// Carry out `action`: an edit goes through [`brightfield_ossie::apply`] and then
    /// [`Self::save_model`], Show in file switches to the file view, and Open in grid is handed
    /// back for the window to open. The actions that need a choice first open a picker in the
    /// inspector, whose answer comes back here as [`ModelAction::Edit`]. What came of it stands in
    /// the status line.
    pub fn dispatch(&mut self, action: ModelAction) -> Dispatched {
        let dispatched = self.carry_out(action);
        self.say(&dispatched);
        dispatched
    }

    /// **Keep and drop several joins with one save**, as the organise sheet's `Enter` asks: each
    /// Keep or Drop in `actions` is applied to the model in order, one the model refuses is
    /// answered as refused and the rest still apply, and the model is then saved and the
    /// Protocol run once, not once per join. Answers what came of each, in order; a save that
    /// fails answers in place of every change that would have been saved. An action other than
    /// Keep or Drop is refused.
    pub fn apply_joins(&mut self, actions: &[ModelAction]) -> Vec<Dispatched> {
        if let Err(e) = self.settle_file_edit() {
            let refused = Dispatched::Failed(e);
            self.say(&refused);
            return vec![refused];
        }
        let mut model = self.model.clone();
        let mut answers = Vec::new();
        let mut drop_plans = Vec::new();
        for action in actions {
            let edit = match action {
                ModelAction::Keep(relationship) => Edit::KeepJoin {
                    relationship: relationship.clone(),
                },
                ModelAction::Drop(relationship) => Edit::DropJoin {
                    relationship: relationship.clone(),
                },
                other => {
                    answers.push(Dispatched::Failed(format!(
                        "{other:?} is not a join kept or dropped"
                    )));
                    continue;
                }
            };
            let drop_plan = match &edit {
                Edit::DropJoin { relationship } => Some(crate::join_sync::drop_model_join_plan(
                    &self.protocol.dir,
                    &model,
                    relationship,
                )),
                _ => None,
            };
            match brightfield_ossie::apply(&model, &edit) {
                Ok(next) => {
                    model = next;
                    if let Some(plan) = drop_plan {
                        drop_plans.push(plan);
                    }
                    answers.push(Dispatched::Done(edit_said(&edit)));
                }
                Err(e) => answers.push(Dispatched::Failed(e.0)),
            }
        }
        if model != self.model {
            self.picker = None;
            if let Err(e) = self.save_model(model) {
                answers.retain(|a| !matches!(a, Dispatched::Done(_)));
                answers.push(Dispatched::Failed(e));
            } else {
                for plan in &drop_plans {
                    if let Some(step) = plan.materialised_step.as_deref() {
                        answers.push(Dispatched::Done(format!(
                            "kept step {step} in the Protocol"
                        )));
                    }
                }
            }
            // A dropped join is gone from the model, and so is anything selected on it.
            if let Some(Selection::Relationship(name)) = &self.focus.selected {
                if !self.model.relationships.iter().any(|r| r.name == *name) {
                    self.focus.selected = None;
                }
            }
        }
        for answer in &answers {
            self.say(answer);
        }
        answers
    }

    /// Rank the best default `(from_column, to_column)` join keys between `from` and `to` using
    /// bounded distinct-value overlap, parent uniqueness, and semantic-type agreement over the
    /// Protocol's DuckDB database. Returns `None` when the database does not exist or no candidate
    /// pair achieves meaningful overlap.
    #[must_use]
    pub fn sample_best_join_keys(&self, from: &str, to: &str) -> Option<(String, String)> {
        sample_best_join_keys_in(&self.protocol.dir, &self.model, from, to)
    }

    fn materialised_datasets(&self) -> Vec<String> {
        self.model
            .datasets
            .iter()
            .filter(|d| model_inspector::materialised(&self.model, &d.name))
            .map(|d| d.name.clone())
            .collect()
    }

    fn open_add_join_picker_ranked(
        &mut self,
        from: &str,
        to: Option<&str>,
        prefill: Option<(Option<String>, Option<String>)>,
    ) -> Dispatched {
        let target = to.map(str::to_string).or_else(|| {
            self.materialised_datasets()
                .into_iter()
                .find(|name| name != from)
        });
        let default_keys = match prefill {
            Some((Some(fc), Some(tc))) => Some((Some(fc), Some(tc))),
            Some((Some(fc), None)) => {
                let sampled_partner = target
                    .as_deref()
                    .and_then(|t| self.sample_best_join_keys(from, t))
                    .and_then(|(sf, st)| (sf == fc).then_some(st));
                Some((Some(fc), sampled_partner))
            }
            Some((None, Some(tc))) => {
                let sampled_partner = target
                    .as_deref()
                    .and_then(|t| self.sample_best_join_keys(from, t))
                    .and_then(|(sf, st)| (st == tc).then_some(sf))
                    .or_else(|| {
                        model_inspector::columns(&self.model, from)
                            .into_iter()
                            .find(|c| c.eq_ignore_ascii_case(&tc))
                    });
                Some((sampled_partner, Some(tc)))
            }
            Some((None, None)) | None => target
                .as_deref()
                .and_then(|t| self.sample_best_join_keys(from, t))
                .map(|(fc, tc)| (Some(fc), Some(tc))),
        };
        let picker = model_inspector::add_join_picker_with_default(
            &self.model,
            from,
            target.as_deref(),
            default_keys,
        );
        self.open_picker(picker)
    }

    fn carry_out(&mut self, action: ModelAction) -> Dispatched {
        let edit = match action {
            ModelAction::Keep(relationship) => Edit::KeepJoin { relationship },
            ModelAction::Drop(relationship) => Edit::DropJoin { relationship },
            ModelAction::ChangeRole { dataset, role } => Edit::SetRole { dataset, role },
            ModelAction::Unfold(dataset) => Edit::Unfold { dataset },
            ModelAction::Split(dataset) => Edit::Split { dataset },
            ModelAction::LeaveOut(dataset) => Edit::Exclude { dataset },
            ModelAction::Include(dataset) => Edit::Include { dataset },
            ModelAction::Edit(edit) => edit,
            ModelAction::ShowInFile => {
                self.view = ModelView::File;
                return Dispatched::Done("Showing the Ossie file".to_string());
            }
            ModelAction::OpenInGrid(selection) => return Dispatched::OpenInGrid(selection),
            ModelAction::MaterialiseJoin(relationship) => {
                if !self
                    .model
                    .relationships
                    .iter()
                    .any(|r| r.name == relationship)
                {
                    return Dispatched::Failed(format!(
                        "the model has no join named {relationship}"
                    ));
                }
                self.focus.selected = Some(Selection::Relationship(relationship.clone()));
                self.picker = None;
                return Dispatched::MaterialiseJoin(relationship);
            }
            ModelAction::InspectJoin(relationship) => {
                if !self
                    .model
                    .relationships
                    .iter()
                    .any(|r| r.name == relationship)
                {
                    return Dispatched::Failed(format!(
                        "the model has no join named {relationship}"
                    ));
                }
                self.focus.selected = Some(Selection::Relationship(relationship.clone()));
                self.picker = None;
                return Dispatched::Picking(format!("Inspecting join {relationship}"));
            }
            ModelAction::OpenAddJoin { from, to } => {
                let materialised = self.materialised_datasets();
                if materialised.len() < 2 {
                    let sentence = brightfield_keys::sentence(
                        "add-join",
                        brightfield_keys::Need::Condition(
                            brightfield_keys::Condition::TwoModelTables,
                        ),
                    )
                    .unwrap_or_else(|| {
                        "Add join needs at least two loaded tables in the model.".to_string()
                    });
                    return Dispatched::Failed(sentence);
                }
                let start = from
                    .or_else(|| match &self.focus.selected {
                        Some(Selection::Dataset(name))
                            if model_inspector::materialised(&self.model, name) =>
                        {
                            Some(name.clone())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| materialised[0].clone());
                return self.open_add_join_picker_ranked(&start, to.as_deref(), None);
            }
            ModelAction::Rediscover => {
                let dovetail = Dovetail::new(&self.runner);
                return self.rediscovered(Box::new(dovetail));
            }
            ModelAction::ChangeKeys(relationship) => {
                let picker = model_inspector::keys_picker(&self.model, &relationship);
                return self.open_picker(picker);
            }
            ModelAction::FoldInto(dataset) => {
                let picker = model_inspector::fold_picker(&self.model, &dataset);
                return self.open_picker(picker);
            }
            ModelAction::RetypeColumn(dataset) => {
                let picker = model_inspector::retype_picker(&self.model, &dataset);
                return self.open_picker(picker);
            }
            ModelAction::AddJoin(dataset) => {
                return self.open_add_join_picker_ranked(&dataset, None, None);
            }
            ModelAction::PickRole(dataset) => {
                let picker = model_inspector::role_picker_for(&self.model, &dataset);
                return self.open_picker(picker);
            }
            ModelAction::AcceptReferenceJoin(req) => {
                return Dispatched::AcceptReferenceJoin(req);
            }
            ModelAction::UndoReferenceJoin => {
                return Dispatched::UndoReferenceJoin;
            }
        };
        if let Err(e) = self.settle_file_edit() {
            return Dispatched::Failed(e);
        }
        let said = edit_said(&edit);
        let is_add_join = matches!(edit, Edit::AddJoin { .. });
        let drop_plan = match &edit {
            Edit::DropJoin { relationship } => Some(crate::join_sync::drop_model_join_plan(
                &self.protocol.dir,
                &self.model,
                relationship,
            )),
            _ => None,
        };
        let model = match brightfield_ossie::apply(&self.model, &edit) {
            Ok(model) => model,
            Err(e) => return Dispatched::Failed(e.0),
        };
        let added_rel = is_add_join
            .then(|| model.relationships.last().map(|r| r.name.clone()))
            .flatten();
        self.picker = None;
        let saved = self.save_model(model);
        if let Some(rel_name) = added_rel {
            if self.model.relationships.iter().any(|r| r.name == rel_name) {
                self.focus.selected = Some(Selection::Relationship(rel_name));
            }
        }
        // A dropped join or a split table is gone from the model, and so is its selection.
        self.let_go_of_what_is_gone();
        match saved {
            Ok(()) => {
                if let Some(step) = drop_plan
                    .as_ref()
                    .and_then(|plan| plan.materialised_step.as_deref())
                {
                    Dispatched::Done(format!("{said}; kept step {step} in the Protocol"))
                } else {
                    Dispatched::Done(said)
                }
            }
            Err(e) => Dispatched::Failed(e),
        }
    }

    /// Run `discovery` over the Protocol again and fold what it proposes into the model: what the
    /// analyst decided stays as it is, and what Dovetail decided takes the fresh pass. The sample
    /// pass runs on a worker, in place of any pass still running, which is told to stop, and this
    /// answers at once. It lands through [`Self::poll_discovery`], which folds it in, saves it as
    /// an action's model is, and then starts the full pass, so the full pass reads the folder as
    /// the save left it. What came of the sample stands in the status line.
    pub fn rediscover(&mut self, discovery: impl Discovery + Send + 'static) -> Dispatched {
        let dispatched = self.rediscovered(Box::new(discovery));
        self.say(&dispatched);
        dispatched
    }

    fn rediscovered(&mut self, discovery: Box<dyn Discovery + Send>) -> Dispatched {
        if let Err(e) = self.settle_file_edit() {
            return Dispatched::Failed(e);
        }
        // It takes the place of a pass still running, or landed and waiting, which answers for a
        // model this one replaces.
        self.start_pass(discovery, Pass::Sample);
        Dispatched::Done("Discovering the model again from a sample".to_string())
    }

    /// Run `discovery`'s full pass over the Protocol on a worker, in place of any still running,
    /// which is told to stop, to land through [`Self::poll_discovery`]. The window starts one when
    /// the pane opens, whose model is the sample pass's.
    pub fn start_full_pass(&mut self, discovery: impl Discovery + Send + 'static) {
        self.start_pass(Box::new(discovery), Pass::Full);
    }

    fn start_pass(&mut self, discovery: Box<dyn Discovery + Send>, pass: Pass) {
        self.landed = None;
        self.write_retry_due = None;
        // The old pass is told to stop before the new one starts, so one whose worker is slow to
        // begin never takes itself for the newer.
        self.running_pass = None;
        self.running_pass = Some(RunningPass::start(discovery, &self.protocol, pass));
    }

    /// Whether a discovery pass is still to land, or has landed and waits for the file view's
    /// edit to be settled, so the window keeps polling.
    #[must_use]
    pub fn discovering(&self) -> bool {
        self.running_pass.is_some() || self.landed.is_some()
    }

    /// Fold discovery's running pass into the model once it has landed, and answer what came of
    /// it; a sample pass that lands is followed by the full pass, started once the sample's save
    /// is written.
    ///
    /// Answers `None` while the pass runs, while a hand edit in the file view waits out its
    /// pause, or while the edit does not settle (`settle_file_edit`): one that does not read, or whose
    /// file cannot be written. The fold then sees the model the edit made. A fold that changes the
    /// model saves it, as an action's model is, and says so in the status line, as a failed pass
    /// does; what the analyst decided stays as it is.
    ///
    /// `now_ms` is the frame clock. While the edit is one whose file could not be written, its
    /// write is tried again at most every [`WRITE_RETRY_MS`], rather than on every poll
    /// (`a_held_full_pass_retries_an_unwritten_edit_only_every_so_often`).
    pub fn poll_discovery(&mut self, now_ms: u64) -> Option<Dispatched> {
        // The pane's tick reads an edit once its pause is out; the fold waits for that read.
        if self.file_edit_armed() {
            return None;
        }
        if self.landed.is_none() {
            let running = self.running_pass.as_ref()?;
            let landed = (running.pass(), running.try_take()?);
            self.running_pass = None;
            self.landed = Some(landed);
        }
        if self.draft_unwritten && self.write_retry_due.is_some_and(|due| now_ms < due) {
            return None;
        }
        if self.settle_file_edit().is_err() {
            self.write_retry_due = self
                .draft_unwritten
                .then_some(now_ms.saturating_add(WRITE_RETRY_MS));
            return None;
        }
        self.write_retry_due = None;
        let (pass, answer) = self.landed.take()?;
        Some(self.fold_pass(pass, answer))
    }

    /// [`Self::poll_discovery`], waiting for the running pass to land, and for the full pass when
    /// that was a sample pass, and reading an edit still waiting out its pause rather than waiting for it.
    /// Answers what came of the last pass folded in: `None` when no pass is out, or the edit does
    /// not settle.
    pub fn finish_discovery(&mut self) -> Option<Dispatched> {
        let mut last = None;
        while self.discovering() && self.settle_file_edit().is_ok() {
            let (pass, answer) = match self.landed.take() {
                Some(landed) => landed,
                None => {
                    let running = self.running_pass.take()?;
                    (running.pass(), running.wait())
                }
            };
            last = Some(self.fold_pass(pass, answer));
        }
        last
    }

    /// Fold what `pass` answered into the model as it stands, and start the full pass after a
    /// sample pass that answered.
    fn fold_pass(&mut self, pass: Pass, answer: Answer) -> Dispatched {
        let (proposed, discovery) = match answer {
            Ok(answered) => answered,
            Err(e) => {
                let failed = Dispatched::Failed(match pass {
                    Pass::Sample => format!("Discovery failed: {e}"),
                    Pass::Full => format!("The full discovery pass failed: {e}"),
                });
                self.say(&failed);
                return failed;
            }
        };
        let model = merge_discovery(&self.model, &proposed);
        let changed = model != self.model;
        let dispatched = if changed {
            let saved = self.save_model(model);
            self.let_go_of_what_is_gone();
            match (saved, pass) {
                (Ok(()), Pass::Sample) => Dispatched::Done(
                    "Discovered the model again from a sample, around what you decided".into(),
                ),
                (Ok(()), Pass::Full) => {
                    Dispatched::Done("Folded in the full pass, around what you decided".into())
                }
                (Err(e), _) => Dispatched::Failed(e),
            }
        } else {
            Dispatched::Done(match pass {
                Pass::Sample => "The sample pass found nothing to change".to_string(),
                Pass::Full => "The full pass found nothing to change".to_string(),
            })
        };
        // A full pass that changes nothing leaves the status line with what the analyst last did.
        if changed || pass == Pass::Sample {
            self.say(&dispatched);
        }
        if pass == Pass::Sample {
            // Started after the save, so it reads the folder as the save left it, and after a
            // failed save too: it folds into the model as that left it.
            self.start_pass(discovery, Pass::Full);
        }
        dispatched
    }

    /// Put what came of `dispatched` in the status line.
    fn say(&mut self, dispatched: &Dispatched) {
        match dispatched {
            Dispatched::Done(said) | Dispatched::Picking(said) | Dispatched::Failed(said) => {
                self.status = Some(said.clone());
            }
            Dispatched::OpenInGrid(_)
            | Dispatched::MaterialiseJoin(_)
            | Dispatched::AcceptReferenceJoin(_)
            | Dispatched::UndoReferenceJoin => {}
        }
    }

    /// Open `picker` over its subject, selecting it so the inspector shows it, or say why it
    /// cannot open.
    fn open_picker(&mut self, picker: Result<ModelPicker, String>) -> Dispatched {
        match picker {
            Ok(picker) => {
                let said = picker.prompt();
                self.focus.selected = Some(picker.subject());
                self.picker = Some(picker);
                Dispatched::Picking(said)
            }
            Err(e) => Dispatched::Failed(e),
        }
    }

    /// Write the rows `target` names to a Parquet file in the Protocol folder for the grid to
    /// open, and answer its path: a table's silver rows, or every joined row of a join, each
    /// without their lineage columns.
    ///
    /// # Errors
    ///
    /// The reason when the target has no rows of its own in the database, or the copy fails.
    pub fn grid_snapshot(&self, target: &Selection) -> Result<PathBuf, String> {
        let (name, sql) = match target {
            Selection::Dataset(name) => {
                if self.model.datasets.iter().any(|d| d.name == *name) {
                    if !model_inspector::materialised(&self.model, name) {
                        return Err(format!(
                            "{name} has no table of its own: it is left out, folded into another or a part of a combination"
                        ));
                    }
                    (name.clone(), model_inspector::silver_rows_sql(name))
                } else {
                    if !model_inspector::table_exists(&self.protocol.dir, name)? {
                        return Err(format!(
                            "No run has made {name} yet. Run the Protocol first."
                        ));
                    }
                    return model_inspector::snapshot_table(&self.protocol.dir, name);
                }
            }
            Selection::Relationship(name) => {
                let sql = brightfield_protocol::preview::join_rows_sql(&self.model, name);
                if sql.is_empty() {
                    return Err(format!("the model has no join named {name}"));
                }
                (name.clone(), sql)
            }
        };
        model_inspector::snapshot(&self.protocol.dir, &name, &sql)
    }

    /// Forget the diagram's raster, so the next frame that shows the diagram draws it again: the
    /// window calls this when the pane comes back from the grid, whose document replaced the
    /// canvas host's textures.
    pub fn forget_raster(&mut self) {
        self.raster = None;
    }

    /// The canvas-host slot the diagram rasters into, for the window's sweep.
    #[must_use]
    pub fn raster_key(&self) -> PaneKey {
        DIAGRAM_SLOT
    }

    /// Make `model` the Protocol's model: write it as the Ossie file, rewrite the silver steps
    /// for it, and run the Protocol. What the file holds that Brightfield does not act on is
    /// written back with it, while it still stands beside `model` ([`model_file::still_kept`]),
    /// and the file view's text becomes the file's.
    ///
    /// The run executes only the steps whose SQL changed, which are the silver and failed-value
    /// steps: arc skips a step whose SQL file and inputs hash as they did after its last success,
    /// and the load steps' are untouched. A table left out or folded into another loses its
    /// silver tables from the database before the run ([`own_files::drop_unmade_silver`]). The
    /// pane takes `model` once the file is written, so a failed run leaves it showing what the
    /// folder holds.
    ///
    /// After a run that succeeds, each join's evidence is measured again over the silver tables
    /// ([`measure_joins`]), and when that changes the model it is written again, without a run:
    /// evidence is what the file says about the data, not a step of the Protocol.
    ///
    /// The file view's edit is settled first (`settle_file_edit`), so a save never puts
    /// the file's text over an edit that is still to be read, refused or unwritten
    /// (`save_model_settles_the_file_view_first`).
    ///
    /// # Errors
    ///
    /// An edit in the file view that does not settle, the reason the file or the silver steps
    /// could not be written, or what arc printed when the run failed.
    pub fn save_model(&mut self, model: Model) -> Result<(), String> {
        self.settle_file_edit()?;
        let kept = model_file::still_kept(&model, &self.kept);
        self.save_with(model, kept, false)
    }

    /// Write `model` with `kept`, as [`Self::save_model`] says. A save from the editor's own
    /// text (`from_editor`), or one while the editor holds the keyboard, leaves the editor's text
    /// as it stands, to take the file's once the editor lets go of the keyboard.
    fn save_with(&mut self, model: Model, kept: Kept, from_editor: bool) -> Result<(), String> {
        self.write_model(model, kept, from_editor)?;
        self.run_silver(from_editor)
    }

    /// Run the whole Protocol through arc and wait for it, as Run does in any window: a run the
    /// analyst asked for, so it is not marked as a preview, and the door reads it as the
    /// Protocol's run.
    ///
    /// What the pane owes the folder is paid first, so the run is of the model the pane shows: the
    /// file view's edit is settled (`settle_file_edit`), and the silver steps are
    /// rewritten for the model, which settles a run an earlier edit left owed. An edit that does
    /// not read, or whose file cannot be written, refuses the run, rather than running the steps
    /// of the model before it.
    ///
    /// It holds the database while it runs, as the pane's own runs do, so discovery's pass does
    /// not copy a database arc is writing. When an edit owed the run, a run that succeeds measures
    /// each join's evidence again over the new tables and writes the model when that changed it,
    /// as does one after a run that failed before it measured them; otherwise the model is left as
    /// it is.
    ///
    /// # Errors
    ///
    /// Why the run was not started: an edit that does not read, a file or silver steps that could
    /// not be written.
    pub fn run_whole(&mut self) -> Result<crate::run::Finished, String> {
        self.run_whole_with_read_only(Vec::new())
    }

    /// Like [`Self::run_whole`], also passing `--read-only <name>` to `arc run`
    /// for each connection in `read_only_connections`.
    pub fn run_whole_with_read_only(
        &mut self,
        read_only_connections: Vec<String>,
    ) -> Result<crate::run::Finished, String> {
        self.settle_file_edit()?;
        self.drain_before_run();
        own_files::write_silver(&self.protocol, &self.model)?;
        own_files::drop_unmade_silver(&self.protocol, &self.model)?;
        // The model window's run hands `arc` no secret, so a step that reads one waits for the
        // Protocol window's Run, which asks for it. Asked after the silver steps are written, so
        // it reads the steps this run would execute.
        if crate::secret_check::whole_run_needs_secrets(&self.runner, &self.protocol.dir) {
            return Err(MODEL_RUN_NEEDS_SECRETS.to_string());
        }
        // This run is the one the edit was owed, so it measures the joins afterwards as that run
        // would have, and so does a run after one that stopped short of measuring them. With
        // neither, the joins were measured over the model's last run, and the model is not
        // written again.
        if std::mem::take(&mut self.run_owed) {
            self.joins_unmeasured = true;
        }
        let finished = {
            let db = arc::spec::protocol_db_path(&self.protocol.dir)
                .unwrap_or_else(|_| self.protocol.dir.clone());
            let _run_guard = brightfield_engine::ProtocolDbGate::for_db(&db).begin_run_guard();
            let _writing = own_files::protocol_database_lock(&self.protocol.dir);
            crate::run::Run::begin_with_secrets_and_read_only(
                &self.runner,
                &self.protocol.dir,
                std::collections::BTreeMap::new(),
                read_only_connections,
                || {},
            )
            .wait()
        };
        // The run changed the tables under the model the inspector last read.
        self.inspected = None;
        if self.joins_unmeasured && finished.succeeded {
            // The run's outcome stands either way; a measurement that fails is said in the file
            // view, as the owed run's own failure would have been.
            if let Err(e) = self.reverify(true) {
                self.file_error = Some(e);
            }
        }
        Ok(finished)
    }

    /// Register a pre-run drain handle invoked before any `arc` subprocess
    /// opens this Protocol's database for writing (including `tick_file_edit`
    /// and `poll_discovery` silver runs).
    pub fn set_before_run(&mut self, handle: crate::join_profile_worker::JoinProfileDrainHandle) {
        self.before_run = Some(handle);
    }

    /// Register a pre-run drain handle for background reference-join scans.
    pub fn set_before_run_reference(
        &mut self,
        handle: crate::reference_joins::ReferenceMatchDrainHandle,
    ) {
        self.before_run_reference = Some(handle);
    }

    fn drain_before_run(&self) {
        if let Some(handle) = &self.before_run {
            handle.drain_dir(&self.protocol.dir);
        }
        if let Some(handle) = &self.before_run_reference {
            handle.drain_dir(&self.protocol.dir);
        }
    }

    /// Rewrite the silver steps for the pane's model, run the Protocol and measure the joins
    /// again, as [`Self::save_model`] does after writing the file. A run the editor's text owed is
    /// paid by it, whether it succeeds or not, so a failed run is said once and not retried each
    /// frame.
    fn run_silver(&mut self, from_editor: bool) -> Result<(), String> {
        self.run_owed = false;
        // Until the measurement below succeeds, the next Run owes it.
        self.joins_unmeasured = true;
        self.drain_before_run();
        own_files::write_silver(&self.protocol, &self.model)?;
        own_files::drop_unmade_silver(&self.protocol, &self.model)?;
        own_files::run_loads(&self.protocol, &self.runner)?;
        // The inspector's cache is keyed by the model, and a run changes the database under an
        // unchanged model: a typing pause writes the model first and the run follows it.
        self.inspected = None;
        self.reverify(from_editor)
    }

    /// Write `model` with `kept` as the Ossie file and make it the pane's model, without touching
    /// the Protocol's steps or running it.
    fn write_model(&mut self, model: Model, kept: Kept, from_editor: bool) -> Result<(), String> {
        let text = model_file::written(&model, &kept);
        write_model_file(&self.protocol.dir, &text)?;
        self.layout = brightfield_render::model_scene::lay_out(&model);
        self.model = model;
        self.kept = kept;
        self.file_text = text;
        if !(from_editor || self.file_focused) {
            self.resync_draft();
        }
        self.draft_refused = false;
        self.file_pause = None;
        self.file_error = None;
        self.hover = ModelHover::default();
        self.drag_wire = None;
        self.drag_from_port = false;
        self.context_edge = None;
        self.generation += 1;
        Ok(())
    }

    /// The runner this model pane executes `arc` steps with.
    #[must_use]
    pub fn runner(&self) -> &Runner {
        &self.runner
    }

    /// Adopt an updated [`Model`] produced by synced join materialisation or
    /// rewrite, writing it back with any preserved [`Kept`] entries, bumping
    /// the model generation, and clearing the inspector cache.
    ///
    /// # Errors
    ///
    /// Returns an error if writing `model.ossie.yaml` fails.
    pub fn adopt_model_update(&mut self, model: Model) -> Result<(), String> {
        let kept = model_file::still_kept(&model, &self.kept);
        self.write_model(model, kept, false)?;
        self.inspected = None;
        Ok(())
    }

    /// Project a live [`brightfield_engine::join_profile::JoinProfile`] onto
    /// `relationship`'s in-memory evidence, cardinality, verification scope,
    /// and warning without writing `model.ossie.yaml`, invalidating the cached
    /// diagram raster when any displayed metric changes
    /// (`selecting_model_edge_docks_workbench_below_canvas_and_hides_right_model_inspector`).
    pub fn project_live_join_profile(
        &mut self,
        relationship: &str,
        profile: &brightfield_engine::join_profile::JoinProfile,
    ) -> bool {
        let Some(existing) = self
            .model
            .relationships
            .iter()
            .find(|r| r.name == relationship)
            .cloned()
        else {
            return false;
        };
        // Preserve `Evidence::value_overlap`'s distinct-key semantics (matching
        // `brightfield_ossie::verify`): compute exact distinct-key overlap when
        // `matched_keys` sums to `left_matched_rows`, keep existing verified
        // `value_overlap` when truncated, and fall back to row overlap when
        // unmeasured.
        let matched_rows_covered: u64 = profile.matched_keys.iter().map(|k| k.left_rows).sum();
        let exact_distinct =
            !profile.is_custom_condition && matched_rows_covered == profile.left_matched_rows;
        let value_overlap = if exact_distinct {
            let matched_distinct = profile.matched_keys.len() as u64;
            let total_distinct = matched_distinct.saturating_add(profile.left_unmatched_distinct);
            if total_distinct > 0 {
                (matched_distinct as f64 / total_distinct as f64).clamp(0.0, 1.0)
            } else {
                0.0
            }
        } else if existing.meta.verified != brightfield_ossie::Verified::Unmeasured
            && existing.meta.evidence.value_overlap > 0.0
        {
            existing.meta.evidence.value_overlap
        } else if profile.left_total_rows > 0 {
            (profile.left_matched_rows as f64 / profile.left_total_rows as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let measured = Evidence {
            value_overlap,
            orphans: profile.left_unmatched_rows,
            child_rows: profile.left_total_rows,
            parent_duplicates: profile.right_duplicate_keys,
            ..existing.meta.evidence.clone()
        };
        let mut updated = brightfield_ossie::apply_evidence(&self.model, relationship, measured);
        if let Some(rel) = updated
            .relationships
            .iter_mut()
            .find(|r| r.name == relationship)
        {
            rel.meta.cardinality = profile.cardinality.label().to_string();
            rel.meta.verified = match profile.scope {
                brightfield_engine::join_profile::ProfileScope::VerifiedFullData => {
                    brightfield_ossie::Verified::Full
                }
                brightfield_engine::join_profile::ProfileScope::DraftPreview => {
                    brightfield_ossie::Verified::Sample
                }
            };
            if rel.meta.warning.is_none() {
                if let Some(mark) = crate::join_profile_worker::join_profile_warning_mark(profile) {
                    rel.meta.warning = Some(mark);
                }
            }
        }
        if updated == self.model {
            return false;
        }
        self.layout = brightfield_render::model_scene::lay_out(&updated);
        self.model = updated;
        self.inspected = None;
        self.generation += 1;
        self.forget_raster();
        true
    }

    /// Reload `model.ossie.yaml` from disk after an external or Grid-side sync
    /// updated it, partitioning foreign-table relationships into [`Kept`],
    /// updating layout and draft text, clearing stale editor error state and
    /// inspector cache, and bumping generation.
    ///
    /// # Errors
    ///
    /// Returns an error if `model.ossie.yaml` cannot be read or parsed.
    pub fn reload_from_disk(&mut self) -> Result<(), String> {
        let path = self.protocol.dir.join(MODEL_FILE);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut model =
            brightfield_ossie::read(&text).map_err(|e| format!("{}: {e:?}", path.display()))?;
        let file_base = model.clone();
        let set_aside = partition_kept_relationships(&mut model);
        self.layout = brightfield_render::model_scene::lay_out(&model);
        self.model = model;
        self.file_base = file_base;
        self.kept = Kept {
            relationships: set_aside,
            roles: Vec::new(),
        };
        self.file_text = text;
        if !self.file_focused {
            self.resync_draft();
        }
        self.file_pause = None;
        self.file_error = None;
        self.draft_refused = false;
        self.draft_unwritten = false;
        self.inspected = None;
        self.generation += 1;
        Ok(())
    }

    /// How many times the model has been written: what a reader of the model keeps to know its
    /// copy is stale.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Measure each join's evidence again over the Protocol's silver tables, and write the model
    /// when that changed it. `from_editor` is as [`Self::save_with`] takes it.
    fn reverify(&mut self, from_editor: bool) -> Result<(), String> {
        let measured = measure_joins(&self.protocol.dir, &self.model)?;
        if measured != self.model {
            // Measuring renames and removes nothing, so what the file kept beside the model stands.
            let kept = self.kept.clone();
            self.write_model(measured, kept, from_editor)?;
        }
        self.joins_unmeasured = false;
        Ok(())
    }

    /// Raster the diagram through `host` when it is showing and what it depends on changed.
    /// A window with no device passes `None`, and the pane lays out the same without a raster.
    pub fn present(&mut self, host: Option<&mut EguiCanvasHost>, ppp: f32, mode: Mode) {
        if self.view != ModelView::Diagram {
            return;
        }
        let Some(host) = host else {
            return;
        };
        let key = DiagramKey {
            generation: self.generation,
            dev: PixelSize {
                width: ((self.layout.width as f32) * ppp).round().max(1.0) as u32,
                height: ((self.layout.height as f32) * ppp).round().max(1.0) as u32,
            },
            dark: mode.is_dark(),
            selected: self.focus.selected.clone(),
            hover: self.hover.clone(),
            drag: self.drag_wire.clone(),
        };
        if self.raster.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let mut scene = vello::Scene::new();
        render_model_interactive(
            &mut scene,
            &self.model,
            &self.layout,
            &self.focus,
            &self.hover,
            self.drag_wire.as_ref(),
            mode.is_dark(),
        );
        let mut scaled = vello::Scene::new();
        scaled.append(&scene, Some(kurbo::Affine::scale(f64::from(ppp))));
        let base = Color::from_token(semantic(mode.is_dark()).surfaces.app);
        let id = host.present_keyed(DIAGRAM_SLOT, &scaled, key.dev, base);
        self.raster = Some((key, id));
    }

    /// Draw the pane's body: the summary, the skipped files, the view switch and the view.
    pub fn ui(&mut self, ui: &mut egui::Ui, mode: Mode) {
        let sem = semantic(mode.is_dark());
        let primary = chrome::colour(sem.text.primary);
        let secondary = chrome::colour(sem.text.secondary);
        let mut drawn = ModelDrawn {
            view: Some(self.view),
            ..ModelDrawn::default()
        };

        let summary = self.summary_line();
        ui.label(egui::RichText::new(&summary).color(primary));
        drawn.header.push(summary);
        if let Some(provenance) = model_inspector::provenance_line(&self.model) {
            ui.label(egui::RichText::new(&provenance).color(secondary));
            drawn.header.push(provenance);
        }
        if let Some(skipped) = self.skipped_line() {
            ui.label(egui::RichText::new(&skipped).color(secondary));
            drawn.header.push(skipped);
        }
        if let Some(status) = &self.status {
            ui.label(egui::RichText::new(status).color(secondary));
            drawn.header.push(status.clone());
        }
        let can_add_join = self.materialised_datasets().len() >= 2;
        ui.horizontal(|ui| {
            for (_, view) in SHOW_VIEW {
                if ui
                    .selectable_label(self.view == view, view.label())
                    .clicked()
                {
                    self.view = view;
                }
            }
            ui.add_space(spacing::SPACE_3);
            if can_add_join {
                let resp = ui.button("+ Add join");
                if resp.clicked() {
                    self.actions.push(ModelAction::OpenAddJoin {
                        from: None,
                        to: None,
                    });
                }
                drawn.header_buttons.push(HeaderButtonDrawn {
                    label: "+ Add join".to_string(),
                    rect: resp.rect,
                    dimmed: false,
                    tooltip: None,
                });
            } else {
                let reason = brightfield_keys::sentence(
                    "add-join",
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::TwoModelTables),
                )
                .unwrap_or_else(|| {
                    "Add join needs at least two loaded tables in the model.".to_string()
                });
                let btn = egui::Button::new(
                    egui::RichText::new("+ Add join").color(chrome::colour(sem.text.disabled)),
                )
                .fill(chrome::colour(sem.surfaces.sunken))
                .stroke(egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)));
                let resp = ui.add(btn).on_hover_text(&reason);
                if resp.clicked() {
                    self.status = Some(reason.clone());
                    self.actions.push(ModelAction::OpenAddJoin {
                        from: None,
                        to: None,
                    });
                }
                drawn.header_buttons.push(HeaderButtonDrawn {
                    label: "+ Add join".to_string(),
                    rect: resp.rect,
                    dimmed: true,
                    tooltip: Some(reason),
                });
            }
            let rediscover = ui.button("Rediscover");
            if rediscover.clicked() {
                self.actions.push(ModelAction::Rediscover);
            }
            drawn.header_buttons.push(HeaderButtonDrawn {
                label: "Rediscover".to_string(),
                rect: rediscover.rect,
                dimmed: false,
                tooltip: None,
            });
        });
        ui.add_space(spacing::SPACE_2);

        // With a selection the inspector stands to the right of the view, and the view has what
        // is left.
        let area = ui.available_rect_before_wrap();
        // A picker asks about what was selected when it opened, and closes once that is let go.
        if self
            .picker
            .as_ref()
            .is_some_and(|p| self.focus.selected.as_ref() != Some(&p.subject()))
        {
            self.picker = None;
        }
        let hide_join_inspector = self.suppress_join_inspector
            && matches!(self.focus.selected, Some(Selection::Relationship(_)))
            && self.picker.is_none();
        let inspector = (!hide_join_inspector)
            .then(|| self.inspected().cloned())
            .flatten()
            .map(|inspected| {
                let rect = egui::Rect::from_min_max(
                    egui::pos2(
                        (area.right() - model_inspector::INSPECTOR_WIDTH).max(area.left()),
                        area.top(),
                    ),
                    area.max,
                );
                (rect, inspected)
            });
        let view_rect = match &inspector {
            Some((rect, _)) => egui::Rect::from_min_max(
                area.min,
                egui::pos2(rect.left() - spacing::SPACE_2, area.bottom()),
            ),
            None => area,
        };
        let mut view_ui = ui.new_child(egui::UiBuilder::new().max_rect(view_rect));
        if self.view != ModelView::File {
            self.file_scrolled_for = None;
            self.file_focused = false;
        }
        if self.view != ModelView::Diagram {
            self.hover = ModelHover::default();
            self.drag_wire = None;
            self.drag_from_port = false;
            self.context_edge = None;
        }
        match self.view {
            ModelView::Diagram => self.diagram_ui(&mut view_ui, &mut drawn),
            ModelView::List => self.list_ui(&mut view_ui, mode, &mut drawn),
            ModelView::File => self.file_ui(&mut view_ui, mode, &mut drawn),
        }
        if let Some((rect, mut inspected)) = inspector {
            if let Inspected::Table(table) = &mut inspected {
                table.reference_joins = self.reference_joins.clone();
            }
            let sem = semantic(mode.is_dark());
            ui.painter().line_segment(
                [rect.left_top(), rect.left_bottom()],
                egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
            );
            let mut inspector_ui = ui.new_child(
                egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(spacing::SPACE_2, 0.0))),
            );
            let actions = self.offered_actions();
            let mut said = InspectorDrawn::default();
            model_inspector::ui(
                &mut inspector_ui,
                &inspected,
                &actions,
                &mut self.picker,
                mode,
                &mut self.actions,
                &mut said,
            );
            drawn.inspector = Some(said);
        }
        ui.allocate_rect(area, egui::Sense::hover());
        self.drawn = drawn;
    }

    /// The file view: the Ossie file in the code editor, and under it why the last text could not
    /// be read and what the file holds that Brightfield does not act on, a line each. The first
    /// frame it shows a selection, it scrolls to the selection's `name:` line.
    fn file_ui(&mut self, ui: &mut egui::Ui, mode: Mode, drawn: &mut ModelDrawn) {
        let sem = semantic(mode.is_dark());
        let danger = chrome::colour(sem.role(meridian_design::Role::Danger).foreground.base);
        let warning = chrome::colour(sem.role(meridian_design::Role::Warning).foreground.base);
        let notes: Vec<(String, egui::Color32)> = self
            .file_error
            .iter()
            .map(|e| (e.clone(), danger))
            .chain(self.file_warnings().into_iter().map(|w| (w, warning)))
            .collect();
        let area = ui.available_rect_before_wrap();
        let note_h = ui.text_style_height(&egui::TextStyle::Body) + spacing::SPACE_1;
        let notes_h = note_h * notes.len() as f32;
        let editor_rect = egui::Rect::from_min_max(
            area.min,
            egui::pos2(area.max.x, (area.max.y - notes_h).max(area.min.y)),
        );
        let scroll_to = match &self.focus.selected {
            Some(selected) if self.file_scrolled_for.as_ref() != Some(selected) => {
                model_file::selection_line(&self.file_draft, selected)
            }
            _ => None,
        };
        self.file_scrolled_for.clone_from(&self.focus.selected);
        let mut editor_ui = ui.new_child(egui::UiBuilder::new().max_rect(editor_rect));
        let surface = crate::editor::code_surface_at(
            &mut editor_ui,
            "model-file",
            &mut self.file_draft,
            Access::Editable,
            mode,
            crate::editor::Language::Yaml,
            scroll_to,
        );
        self.file_focused = surface.focused;
        for (i, (note, ink)) in notes.iter().enumerate() {
            let y = editor_rect.bottom() + note_h * (i as f32 + 0.5);
            ui.painter().text(
                egui::pos2(area.left(), y),
                egui::Align2::LEFT_CENTER,
                note,
                crate::protocol::ui_font(),
                *ink,
            );
        }
        // A refused edit's error line ends in the way back to the file.
        if self.draft_refused && self.file_error.is_some() {
            let row = egui::Rect::from_min_max(
                egui::pos2(area.left(), editor_rect.bottom()),
                egui::pos2(area.right(), editor_rect.bottom() + note_h),
            );
            let rect = egui::Rect::from_min_max(
                egui::pos2((row.right() - DISCARD_WIDTH).max(row.left()), row.top()),
                row.max,
            );
            if ui
                .put(rect, egui::Button::new("Discard edit").small())
                .clicked()
            {
                self.discard_file_edit();
            }
            drawn.file_discard = Some(rect);
        }
        drawn.file_editor = Some(editor_rect);
        drawn.file_scrolled_to = scroll_to;
        drawn.file_notes = notes.into_iter().map(|(note, _)| note).collect();
        drawn.body = self.file_draft.lines().map(str::to_string).collect();
    }

    fn diagram_ui(&mut self, ui: &mut egui::Ui, drawn: &mut ModelDrawn) {
        let size = egui::vec2(self.layout.width as f32, self.layout.height as f32);
        let mut clicked_hit: Option<Option<ModelHit>> = None;
        let mut drag_wire = self.drag_wire.clone();
        let mut drag_from_port = self.drag_from_port;
        let mut drop_direct: Option<(String, String, String, String)> = None;
        let mut drop_picker: Option<(String, String, Option<String>, Option<String>)> = None;
        let mut next_hover = self.hover.clone();
        let mut context_edge = self.context_edge.clone();
        let mut context_actions = Vec::new();
        let mut needs_repaint = false;

        egui::ScrollArea::both()
            .id_salt("model-diagram")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                drawn.diagram = Some(rect);
                if let Some((_, texture)) = &self.raster {
                    ui.painter().image(
                        *texture,
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }
                let hit_at = |at: egui::Pos2, hover: &ModelHover, drag: Option<&DragWire>| {
                    let local = at - rect.min;
                    hit_test_detailed(
                        &self.model,
                        &self.layout,
                        &self.focus,
                        hover,
                        drag,
                        f64::from(local.x),
                        f64::from(local.y),
                    )
                };

                // Start a drag before updating hover, so a port visible on press still hit-tests
                // cleanly on the first drag motion frame.
                if response.drag_started_by(egui::PointerButton::Primary) {
                    if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                        let local = origin - rect.min;
                        match hit_at(origin, &next_hover, None) {
                            Some(ModelHit::CardPort {
                                dataset,
                                column,
                                side,
                            }) => {
                                let from_pos = self
                                    .layout
                                    .cards
                                    .iter()
                                    .find(|c| c.dataset == dataset)
                                    .map_or((f64::from(local.x), f64::from(local.y)), |c| {
                                        card_port_point(c, column.as_deref(), side)
                                    });
                                drag_from_port = true;
                                drag_wire = Some(DragWire {
                                    from_dataset: dataset,
                                    from_column: column,
                                    from_pos,
                                    cursor_pos: (f64::from(local.x), f64::from(local.y)),
                                    hover_target: None,
                                });
                                needs_repaint = true;
                            }
                            Some(
                                ModelHit::CardColumn { dataset, .. } | ModelHit::Dataset(dataset),
                            ) => {
                                drag_from_port = false;
                                drag_wire = Some(DragWire {
                                    from_dataset: dataset,
                                    from_column: None,
                                    from_pos: (f64::from(local.x), f64::from(local.y)),
                                    cursor_pos: (f64::from(local.x), f64::from(local.y)),
                                    hover_target: None,
                                });
                                needs_repaint = true;
                            }
                            _ => {}
                        }
                    }
                }

                // Track the live drag wire and drop target while dragging.
                if let Some(wire) = drag_wire.as_mut() {
                    if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
                        let local = pos - rect.min;
                        wire.cursor_pos = (f64::from(local.x), f64::from(local.y));
                        let target = match hit_at(pos, &next_hover, Some(wire)) {
                            Some(
                                ModelHit::CardColumn { dataset, column }
                                | ModelHit::CardPort {
                                    dataset,
                                    column: Some(column),
                                    ..
                                },
                            ) if dataset != wire.from_dataset => Some((dataset, Some(column))),
                            Some(
                                ModelHit::Dataset(dataset)
                                | ModelHit::CardOpenGrid(dataset)
                                | ModelHit::CardPort {
                                    dataset,
                                    column: None,
                                    ..
                                },
                            ) if dataset != wire.from_dataset => Some((dataset, None)),
                            _ => None,
                        };
                        wire.hover_target = target;
                        needs_repaint = true;
                    }
                }

                if response.drag_stopped() {
                    let dropped_hit = ui
                        .input(|i| i.pointer.latest_pos())
                        .and_then(|pos| hit_at(pos, &next_hover, drag_wire.as_ref()));
                    if let Some(wire) = drag_wire.take() {
                        let target = match dropped_hit {
                            Some(
                                ModelHit::CardColumn { dataset, column }
                                | ModelHit::CardPort {
                                    dataset,
                                    column: Some(column),
                                    ..
                                },
                            ) if dataset != wire.from_dataset => Some((dataset, Some(column))),
                            Some(
                                ModelHit::Dataset(dataset)
                                | ModelHit::CardOpenGrid(dataset)
                                | ModelHit::CardPort {
                                    dataset,
                                    column: None,
                                    ..
                                },
                            ) if dataset != wire.from_dataset => Some((dataset, None)),
                            _ => wire.hover_target.clone(),
                        };
                        if let Some((to_ds, to_col)) = target {
                            if drag_from_port {
                                if let (Some(from_col), Some(to_col)) =
                                    (wire.from_column.clone(), to_col.clone())
                                {
                                    drop_direct =
                                        Some((wire.from_dataset, from_col, to_ds, to_col));
                                } else {
                                    drop_picker =
                                        Some((wire.from_dataset, to_ds, wire.from_column, to_col));
                                }
                            } else {
                                drop_picker = Some((wire.from_dataset, to_ds, None, None));
                            }
                        }
                        drag_from_port = false;
                        needs_repaint = true;
                    }
                }

                if response.clicked() {
                    if let Some(at) = response.interact_pointer_pos() {
                        clicked_hit = Some(hit_at(at, &next_hover, drag_wire.as_ref()));
                    }
                }

                if response.secondary_clicked() {
                    context_edge = response
                        .interact_pointer_pos()
                        .and_then(|at| hit_at(at, &next_hover, drag_wire.as_ref()))
                        .and_then(|hit| match hit {
                            ModelHit::Relationship(name) => Some(name),
                            _ => None,
                        });
                }

                if let Some(rel_name) = context_edge.clone() {
                    if let Some(rel) = self.model.relationships.iter().find(|r| r.name == rel_name)
                    {
                        let is_prop = brightfield_ossie::is_proposal(rel);
                        let step_label = if rel.meta.materialised_step.is_some() {
                            "Open step"
                        } else {
                            "Materialise step \u{2192}"
                        };
                        response.context_menu(|ui| {
                            if ui.button("Inspect profile").clicked() {
                                context_actions.push(ModelAction::InspectJoin(rel_name.clone()));
                                ui.close();
                            }
                            if ui.button(step_label).clicked() {
                                context_actions
                                    .push(ModelAction::MaterialiseJoin(rel_name.clone()));
                                ui.close();
                            }
                            if ui.button("Change keys\u{2026}").clicked() {
                                context_actions.push(ModelAction::ChangeKeys(rel_name.clone()));
                                ui.close();
                            }
                            if is_prop && ui.button("Keep").clicked() {
                                context_actions.push(ModelAction::Keep(rel_name.clone()));
                                ui.close();
                            }
                            if ui.button("Drop").clicked() {
                                context_actions.push(ModelAction::Drop(rel_name.clone()));
                                ui.close();
                            }
                            if ui.button("Open joined rows in grid").clicked() {
                                context_actions.push(ModelAction::OpenInGrid(
                                    Selection::Relationship(rel_name.clone()),
                                ));
                                ui.close();
                            }
                        });
                    } else {
                        context_edge = None;
                    }
                }

                if drag_wire.is_none() {
                    let hovered = if response.hovered() {
                        response
                            .hover_pos()
                            .and_then(|at| hit_at(at, &next_hover, None))
                    } else {
                        None
                    };
                    if hovered != next_hover.hovered {
                        next_hover.hovered = hovered;
                        needs_repaint = true;
                    }
                }
            });

        self.hover = next_hover;
        self.drag_wire = drag_wire;
        self.drag_from_port = drag_from_port;
        self.context_edge = context_edge;
        self.actions.extend(context_actions);

        if let Some(hit) = clicked_hit {
            match hit {
                Some(ModelHit::CardOpenGrid(dataset)) => {
                    self.actions
                        .push(ModelAction::OpenInGrid(Selection::Dataset(dataset)));
                }
                Some(ModelHit::CardPort {
                    dataset, column, ..
                }) => {
                    let dispatched =
                        self.open_add_join_picker_ranked(&dataset, None, Some((column, None)));
                    if let Dispatched::Picking(said) | Dispatched::Failed(said) = dispatched {
                        self.status = Some(said);
                    }
                }
                Some(ModelHit::Relationship(name)) => {
                    self.focus.selected = Some(Selection::Relationship(name));
                }
                Some(ModelHit::CardColumn { dataset, .. } | ModelHit::Dataset(dataset)) => {
                    self.focus.selected = Some(Selection::Dataset(dataset));
                }
                None => {
                    self.focus.selected = None;
                }
            }
            needs_repaint = true;
        }

        if let Some((from, from_col, to, to_col)) = drop_direct {
            self.actions.push(ModelAction::Edit(Edit::AddJoin {
                from,
                from_columns: vec![from_col],
                to,
                to_columns: vec![to_col],
            }));
            needs_repaint = true;
        } else if let Some((from, to, from_col, to_col)) = drop_picker {
            let prefill = (from_col.is_some() || to_col.is_some()).then_some((from_col, to_col));
            let dispatched = self.open_add_join_picker_ranked(&from, Some(&to), prefill);
            if let Dispatched::Picking(said) | Dispatched::Failed(said) = dispatched {
                self.status = Some(said);
            }
            needs_repaint = true;
        }

        if needs_repaint {
            ui.ctx().request_repaint();
        }
    }

    /// The list view: `Joins (N)` at the top with inline step/edit/keep/drop actions, then
    /// `Tables (N)` below with gutter routes and inline `+ Join` and `Open grid` actions.
    fn list_ui(&mut self, ui: &mut egui::Ui, mode: Mode, drawn: &mut ModelDrawn) {
        let sem = semantic(mode.is_dark());
        let primary = chrome::colour(sem.text.primary);
        let secondary = chrome::colour(sem.text.secondary);
        let likely = chrome::colour(sem.borders.default_);
        let proposal = chrome::colour(sem.role(meridian_design::Role::Neutral).foreground.base);
        let warning_ink = chrome::colour(sem.role(meridian_design::Role::Warning).foreground.base);
        let dimmed = chrome::colour(sem.text.disabled);
        let chosen_fill = chrome::colour(sem.rows.selected_background);
        let can_add_join = self.materialised_datasets().len() >= 2;
        let selected = self.focus.selected.clone();

        let table_rows: Vec<ListRow> = brightfield_ossie::list_rows(&self.model)
            .into_iter()
            .filter(|r| !matches!(r, ListRow::Review { .. }))
            .collect();
        let routes = gutter_routes(&self.model, &table_rows);
        let lanes = routes.iter().map(|r| r.lane + 1).max().unwrap_or(0);
        let gutter = GUTTER_PAD * 2.0 + LANE * lanes as f32;

        let mut clicked_selection: Option<Option<Selection>> = None;
        let mut clicked_actions: Vec<ModelAction> = Vec::new();
        let mut clicked_status: Option<String> = None;

        let joins_heading = format!("Joins ({})", self.model.relationships.len());
        let tables_heading = format!("Tables ({})", self.model.datasets.len());
        drawn.list_sections.push(joins_heading.clone());
        drawn.list_sections.push(tables_heading.clone());

        egui::ScrollArea::vertical()
            .id_salt("model-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(&joins_heading)
                        .font(crate::protocol::ui_font())
                        .strong()
                        .color(primary),
                );
                ui.add_space(spacing::SPACE_1);

                if self.model.relationships.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "No joins yet. Use + Add join or drag between cards in Diagram view.",
                        )
                        .font(crate::protocol::ui_font())
                        .color(secondary),
                    );
                } else {
                    let width = ui.available_width();
                    for (i, rel) in self.model.relationships.iter().enumerate() {
                        let (rect, _) = ui
                            .allocate_exact_size(egui::vec2(width, LIST_ROW), egui::Sense::hover());
                        let this = Selection::Relationship(rel.name.clone());
                        let lit = relationship_lit(&self.model, selected.as_ref(), &rel.name);
                        if selected.as_ref() == Some(&this) {
                            ui.painter().rect_filled(rect, 0.0, chosen_fill);
                        }

                        // Inline buttons on the right, placed right-to-left so visual order is
                        // `Materialise step ->` (or `Open step`), `Edit`, `Keep` (if proposal), `Drop`.
                        let is_prop = brightfield_ossie::is_proposal(rel);
                        let step_label = if rel.meta.materialised_step.is_some() {
                            "Open step"
                        } else {
                            "Materialise step \u{2192}"
                        };
                        let mut buttons_spec: Vec<(&str, ModelAction)> = vec![
                            (step_label, ModelAction::MaterialiseJoin(rel.name.clone())),
                            ("Edit", ModelAction::InspectJoin(rel.name.clone())),
                        ];
                        if is_prop {
                            buttons_spec.push(("Keep", ModelAction::Keep(rel.name.clone())));
                        }
                        buttons_spec.push(("Drop", ModelAction::Drop(rel.name.clone())));

                        let mut btn_left = rect.right();
                        let mut drawn_btns: Vec<(String, egui::Rect)> = Vec::new();
                        let mut right_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        right_ui.spacing_mut().item_spacing.x = spacing::SPACE_1;
                        for (label, action) in buttons_spec.into_iter().rev() {
                            let resp = right_ui.add(egui::Button::new(label).small());
                            if resp.clicked() {
                                clicked_actions.push(action);
                            }
                            btn_left = btn_left.min(resp.rect.left());
                            drawn_btns.push((label.to_string(), resp.rect));
                        }
                        drawn_btns.reverse();
                        drawn.list_actions.push(ListRowActionsDrawn {
                            subject: this.clone(),
                            buttons: drawn_btns,
                        });

                        let click_rect = egui::Rect::from_min_max(
                            rect.min,
                            egui::pos2(
                                (btn_left - spacing::SPACE_2).max(rect.left()),
                                rect.bottom(),
                            ),
                        );
                        if ui
                            .interact(
                                click_rect,
                                ui.id().with(("model-list-join", i)),
                                egui::Sense::click(),
                            )
                            .clicked()
                        {
                            clicked_selection =
                                Some((selected.as_ref() != Some(&this)).then(|| this.clone()));
                        }

                        let text = join_list_line(rel);
                        let base_ink = if rel.meta.warning.is_some() {
                            warning_ink
                        } else if is_prop {
                            proposal
                        } else {
                            primary
                        };
                        let ink = if lit { base_ink } else { dimmed };
                        let clipped = ui
                            .painter()
                            .with_clip_rect(ui.clip_rect().intersect(click_rect));
                        clipped.text(
                            egui::pos2(rect.left() + spacing::SPACE_2, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &text,
                            crate::protocol::ui_font(),
                            ink,
                        );
                        drawn.list_rows.push(click_rect);
                        drawn.list_lit.push(lit);
                        drawn.body.push(text);
                    }
                }

                ui.add_space(spacing::SPACE_3);
                ui.label(
                    egui::RichText::new(&tables_heading)
                        .font(crate::protocol::ui_font())
                        .strong()
                        .color(primary),
                );
                ui.add_space(spacing::SPACE_1);

                let join_row_offset = drawn.list_rows.len();
                let width = ui.available_width();
                let (area, _) = ui.allocate_exact_size(
                    egui::vec2(width, LIST_ROW * table_rows.len() as f32),
                    egui::Sense::hover(),
                );
                let row_rect = |i: usize| {
                    egui::Rect::from_min_size(
                        area.min + egui::vec2(0.0, LIST_ROW * i as f32),
                        egui::vec2(width, LIST_ROW),
                    )
                };
                for (i, row) in table_rows.iter().enumerate() {
                    let rect = row_rect(i);
                    let this = row_selection(row);
                    let lit = row_lit(&self.model, selected.as_ref(), row);
                    if selected.as_ref() == Some(&this) {
                        ui.painter().rect_filled(rect, 0.0, chosen_fill);
                    }

                    let mut btn_left = rect.right();
                    if let ListRow::Table { name, .. } = row {
                        let mut drawn_btns: Vec<(String, egui::Rect)> = Vec::new();
                        let mut right_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        right_ui.spacing_mut().item_spacing.x = spacing::SPACE_1;

                        let open_resp = right_ui.add(egui::Button::new("Open grid").small());
                        if open_resp.clicked() {
                            clicked_actions
                                .push(ModelAction::OpenInGrid(Selection::Dataset(name.clone())));
                        }
                        btn_left = btn_left.min(open_resp.rect.left());
                        drawn_btns.push(("Open grid".to_string(), open_resp.rect));

                        if can_add_join {
                            let join_resp = right_ui.add(egui::Button::new("+ Join").small());
                            if join_resp.clicked() {
                                clicked_actions.push(ModelAction::OpenAddJoin {
                                    from: Some(name.clone()),
                                    to: None,
                                });
                            }
                            btn_left = btn_left.min(join_resp.rect.left());
                            drawn_btns.push(("+ Join".to_string(), join_resp.rect));
                        } else {
                            let reason = brightfield_keys::sentence(
                                "add-join",
                                brightfield_keys::Need::Condition(
                                    brightfield_keys::Condition::TwoModelTables,
                                ),
                            )
                            .unwrap_or_else(|| {
                                "Add join needs at least two loaded tables in the model."
                                    .to_string()
                            });
                            let btn =
                                egui::Button::new(egui::RichText::new("+ Join").color(dimmed))
                                    .small()
                                    .fill(chrome::colour(sem.surfaces.sunken))
                                    .stroke(egui::Stroke::new(
                                        1.0,
                                        chrome::colour(sem.borders.subtle),
                                    ));
                            let join_resp = right_ui.add(btn).on_hover_text(&reason);
                            if join_resp.clicked() {
                                clicked_status = Some(reason);
                                clicked_actions.push(ModelAction::OpenAddJoin {
                                    from: Some(name.clone()),
                                    to: None,
                                });
                            }
                            btn_left = btn_left.min(join_resp.rect.left());
                            drawn_btns.push(("+ Join".to_string(), join_resp.rect));
                        }
                        drawn_btns.reverse();
                        drawn.list_actions.push(ListRowActionsDrawn {
                            subject: this.clone(),
                            buttons: drawn_btns,
                        });
                    }

                    let click_rect = egui::Rect::from_min_max(
                        rect.min,
                        egui::pos2(
                            (btn_left - spacing::SPACE_2).max(rect.left()),
                            rect.bottom(),
                        ),
                    );
                    if ui
                        .interact(
                            click_rect,
                            ui.id().with(("model-list-row", i)),
                            egui::Sense::click(),
                        )
                        .clicked()
                    {
                        clicked_selection =
                            Some((selected.as_ref() != Some(&this)).then(|| this.clone()));
                    }

                    let (text, ink) = match row {
                        ListRow::Review { .. } => (list_line(row), proposal),
                        ListRow::Table { .. } => (list_line(row), primary),
                        ListRow::Folded { .. } | ListRow::LeftOut { .. } => {
                            (list_line(row), secondary)
                        }
                    };
                    let ink = if lit { ink } else { dimmed };
                    // A folded table stands indented under its host's row.
                    let indent = if matches!(row, ListRow::Folded { .. }) {
                        spacing::SPACE_6
                    } else {
                        0.0
                    };
                    let clipped = ui
                        .painter()
                        .with_clip_rect(ui.clip_rect().intersect(click_rect));
                    clipped.text(
                        egui::pos2(
                            rect.left() + gutter + spacing::SPACE_2 + indent,
                            rect.center().y,
                        ),
                        egui::Align2::LEFT_CENTER,
                        &text,
                        crate::protocol::ui_font(),
                        ink,
                    );
                    drawn.list_rows.push(click_rect);
                    drawn.list_lit.push(lit);
                    drawn.body.push(text);
                }

                let painter = ui.painter();
                let tick_end = area.left() + gutter - GUTTER_PAD / 2.0;
                for mut route in routes {
                    let x = area.left() + GUTTER_PAD + LANE * (route.lane as f32 + 0.5);
                    let ticks = (
                        row_rect(route.from_row).center().y,
                        row_rect(route.to_row).center().y,
                    );
                    let ink =
                        if !relationship_lit(&self.model, selected.as_ref(), &route.relationship) {
                            dimmed
                        } else if route.possible {
                            proposal
                        } else {
                            likely
                        };
                    let stroke = egui::Stroke::new(1.5, ink);
                    let path = [
                        egui::pos2(tick_end, ticks.0),
                        egui::pos2(x, ticks.0),
                        egui::pos2(x, ticks.1),
                        egui::pos2(tick_end, ticks.1),
                    ];
                    if route.possible {
                        painter.extend(egui::Shape::dashed_line(
                            &path,
                            stroke,
                            GUTTER_DASH.0,
                            GUTTER_DASH.1,
                        ));
                    } else {
                        painter.add(egui::Shape::line(path.to_vec(), stroke));
                    }
                    route.from_row += join_row_offset;
                    route.to_row += join_row_offset;
                    drawn.routes.push(RouteDrawn {
                        route,
                        x,
                        ticks,
                        tick_end,
                    });
                }
            });

        if let Some(selected) = clicked_selection {
            self.focus.selected = selected;
        }
        if let Some(said) = clicked_status {
            self.status = Some(said);
        }
        self.actions.extend(clicked_actions);
    }
}

/// Format a percentage (`0.0..=100.0`) using the same rounding rule as diagram edge pills:
/// incomplete matches (`!complete`) cap at `99.9%` rather than falsely rounding up to `100%`.
#[must_use]
pub(crate) fn format_overlap_pct(pct: f64, complete: bool) -> String {
    let clamped = pct.clamp(0.0, 100.0);
    let rounded = if complete {
        (clamped * 10.0).round() / 10.0
    } else {
        ((clamped * 10.0).round() / 10.0).min(99.9)
    };
    if (rounded - rounded.round()).abs() < 0.05 {
        format!("{rounded:.0}%")
    } else {
        format!("{rounded:.1}%")
    }
}

/// Format a relationship's measured match percentage using the same rounding rule as diagram edge
/// pills: never falsely rounds up to `100%` when orphans exist or `value_overlap < 1.0`.
#[must_use]
pub(crate) fn format_relationship_match_pct(r: &brightfield_ossie::Relationship) -> Option<String> {
    let measured = r.meta.verified != brightfield_ossie::Verified::Unmeasured
        || r.meta.evidence.child_rows > 0;
    if !measured {
        return None;
    }
    let pct = (r.meta.evidence.value_overlap * 100.0).clamp(0.0, 100.0);
    let complete = r.meta.evidence.value_overlap >= 1.0 && r.meta.evidence.orphans == 0;
    Some(format_overlap_pct(pct, complete))
}

/// One join row's text in the List view's `Joins (N)` section.
fn join_list_line(r: &brightfield_ossie::Relationship) -> String {
    let mut text = format!(
        "{}.{} = {}.{} \u{b7} {}",
        r.from,
        r.from_columns.join(", "),
        r.to,
        r.to_columns.join(", "),
        r.meta.cardinality
    );
    if let Some(pct) = format_relationship_match_pct(r) {
        text.push_str(&format!(" \u{b7} {pct}"));
    }
    if brightfield_ossie::is_proposal(r) {
        text.push_str(" \u{b7} possible");
    }
    if let Some(step) = &r.meta.materialised_step {
        text.push_str(&format!(" \u{b7} step {step}"));
    }
    if let Some(w) = &r.meta.warning {
        text.push_str(&format!(" \u{b7} {w}"));
    }
    text
}

/// Rank the best default `(from_column, to_column)` join keys between `from` and `to` over the
/// Protocol database in `dir`, reusing `brightfield_engine::sample_join_candidates_in_db` and
/// [`crate::operation_ui::join_tables::rank_join_key_pair`].
pub(crate) fn sample_best_join_keys_in(
    dir: &Path,
    model: &Model,
    from: &str,
    to: &str,
) -> Option<(String, String)> {
    use crate::operation_ui::join_tables::{rank_join_key_pair, JoinColumnMeta, JoinKeySeed};

    let db_path = arc::spec::protocol_db_path(dir).ok()?;
    if !db_path.is_file() {
        return None;
    }
    let meta_for = |dataset: &str| -> Option<Vec<JoinColumnMeta>> {
        let d = model.datasets.iter().find(|d| d.name == dataset)?;
        Some(
            d.fields
                .iter()
                .filter(|f| !brightfield_ossie::LINEAGE.contains(&f.name.as_str()))
                .map(|f| JoinColumnMeta {
                    name: f.name.clone(),
                    finetype: f.meta.finetype.clone(),
                    is_primary_key: d.primary_key.len() == 1 && d.primary_key[0] == f.name,
                })
                .collect(),
        )
    };
    let seed = JoinKeySeed {
        left_table: from.to_string(),
        right_table: to.to_string(),
        cursor_column: None,
        left_columns: meta_for(from)?,
        right_columns: meta_for(to)?,
        spelled: std::collections::BTreeMap::new(),
    };
    let left_names = seed.left_column_names();
    let right_names = seed.right_column_names();
    let left_priority = seed.left_priority_columns();
    let right_priority = seed.right_priority_columns();
    let semantic_pairs = seed.semantic_pairs();
    let req = brightfield_engine::JoinSampleRequest {
        left_table: from,
        right_table: to,
        left_columns: &left_names,
        right_columns: &right_names,
        left_priority: &left_priority,
        right_priority: &right_priority,
        semantic_pairs: &semantic_pairs,
        cursor_column: None,
    };
    let sampled = brightfield_engine::sample_join_candidates_in_db(&db_path, &req).ok()?;
    rank_join_key_pair(&seed, &sampled)
}

/// Sample the distinct-value overlap percentage (`0.0..=100.0`) of `from.from_col` values present
/// in `to.to_col` over the Protocol database in `dir`. Returns `None` when the database does not
/// exist or sampling fails.
pub(crate) fn sample_pair_overlap_pct(
    dir: &Path,
    from: &str,
    from_col: &str,
    to: &str,
    to_col: &str,
) -> Option<f64> {
    let db_path = arc::spec::protocol_db_path(dir).ok()?;
    if !db_path.is_file() {
        return None;
    }
    let left_cols = [from_col.to_string()];
    let right_cols = [to_col.to_string()];
    let req = brightfield_engine::JoinSampleRequest {
        left_table: from,
        right_table: to,
        left_columns: &left_cols,
        right_columns: &right_cols,
        left_priority: &left_cols,
        right_priority: &right_cols,
        semantic_pairs: &[],
        cursor_column: None,
    };
    let sampled = brightfield_engine::sample_join_candidates_in_db(&db_path, &req).ok()?;
    let pair = sampled.pairs.iter().find(|p| {
        p.left_column.eq_ignore_ascii_case(from_col) && p.right_column.eq_ignore_ascii_case(to_col)
    });
    match pair {
        Some(p) if p.left_sampled > 0 => {
            Some(((p.left_in_right as f64 / p.left_sampled as f64) * 100.0).clamp(0.0, 100.0))
        }
        _ => Some(0.0),
    }
}

/// One join in the list's gutter: a run down its own lane from one table's row to the other's,
/// with a tick into each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GutterRoute {
    /// The relationship's name.
    pub relationship: String,
    /// The list row of the relationship's `from` table.
    pub from_row: usize,
    /// The list row of its `to` table.
    pub to_row: usize,
    /// Its lane, counted from the gutter's left edge.
    pub lane: usize,
    /// Whether the join is only possible, drawn dashed in the proposal ink.
    pub possible: bool,
}

/// The gutter's routes for `rows` (the model's [`brightfield_ossie::list_rows`]): one per join
/// between two placed tables, each on the leftmost lane no other route overlapping it holds. Two
/// routes share a lane only when the rows they span do not meet, so no tick lands on another
/// route's run.
#[must_use]
pub fn gutter_routes(model: &Model, rows: &[ListRow]) -> Vec<GutterRoute> {
    let row_of = |table: &str| {
        rows.iter()
            .position(|r| matches!(r, ListRow::Table { name, .. } if name == table))
    };
    let mut joins: Vec<&str> = rows
        .iter()
        .filter_map(|r| match r {
            ListRow::Table { joins, .. } => Some(joins.iter().map(String::as_str)),
            ListRow::Review { .. } | ListRow::Folded { .. } | ListRow::LeftOut { .. } => None,
        })
        .flatten()
        .collect();
    joins.sort_unstable();
    joins.dedup();
    let mut routes: Vec<GutterRoute> = joins
        .into_iter()
        .filter_map(|name| {
            let r = model.relationships.iter().find(|r| r.name == name)?;
            Some(GutterRoute {
                relationship: r.name.clone(),
                from_row: row_of(&r.from)?,
                to_row: row_of(&r.to)?,
                lane: 0,
                possible: brightfield_ossie::is_proposal(r),
            })
        })
        .collect();
    let span = |r: &GutterRoute| (r.from_row.min(r.to_row), r.from_row.max(r.to_row));
    routes.sort_by(|a, b| {
        span(a)
            .cmp(&span(b))
            .then(a.relationship.cmp(&b.relationship))
    });
    // The last row each lane's routes reach.
    let mut lane_ends: Vec<usize> = Vec::new();
    for route in &mut routes {
        let (top, bottom) = span(route);
        route.lane = match lane_ends.iter().position(|&end| end < top) {
            Some(lane) => lane,
            None => {
                lane_ends.push(0);
                lane_ends.len() - 1
            }
        };
        lane_ends[route.lane] = bottom;
    }
    routes
}

/// A route as the list drew it, in window-space logical points.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteDrawn {
    /// The route it draws.
    pub route: GutterRoute,
    /// Where its run stands.
    pub x: f32,
    /// The heights of its ticks: into the `from` row, then into the `to` row.
    pub ticks: (f32, f32),
    /// Where its ticks end, at the gutter's right edge.
    pub tick_end: f32,
}

/// The height of one list row, in logical points.
const LIST_ROW: f32 = 28.0;
/// The width of one gutter lane.
const LANE: f32 = 8.0;
/// Space either side of the gutter's lanes.
const GUTTER_PAD: f32 = 6.0;
/// The gutter's dashes, for a possible join: the dash and the gap.
const GUTTER_DASH: (f32, f32) = (4.0, 3.0);

/// The selection a list row stands for: its table, or the possible join it asks about.
fn row_selection(row: &ListRow) -> Selection {
    match row {
        ListRow::Review { relationship, .. } => Selection::Relationship(relationship.clone()),
        ListRow::Table { name, .. }
        | ListRow::Folded { name, .. }
        | ListRow::LeftOut { name, .. } => Selection::Dataset(name.clone()),
    }
}

/// Whether `selected` leaves a list row lit, by the rule the diagram dims by.
fn row_lit(model: &Model, selected: Option<&Selection>, row: &ListRow) -> bool {
    match row {
        ListRow::Review { relationship, .. } => relationship_lit(model, selected, relationship),
        ListRow::Table { name, .. }
        | ListRow::Folded { name, .. }
        | ListRow::LeftOut { name, .. } => dataset_lit(model, selected, name),
    }
}

/// One list row's text: a possible join's review line, a table's metadata, a folded table under
/// its host, or a table left out.
fn list_line(row: &ListRow) -> String {
    match row {
        ListRow::Folded { name, into } => format!("\u{21b3} {name} · folded into {into}"),
        ListRow::LeftOut { name, role } => {
            format!("left out · {name} · {}", model_inspector::role_label(*role))
        }
        ListRow::Review {
            relationship,
            edge_text,
        } => format!("Possible join {relationship}: {edge_text}"),
        ListRow::Table {
            role,
            marginal,
            name,
            parts,
            combined_into,
            rows,
            key,
            fields,
            folded,
            joins,
        } => {
            let mut text = format!(
                "{}{} · {name}",
                model_inspector::role_label(*role),
                if *marginal { " (marginal)" } else { "" }
            );
            if let Some(combined) = combined_into {
                text.push_str(&format!(" · part of {combined}"));
            }
            if !parts.is_empty() {
                text.push_str(&format!(" · combines {}", parts.join(", ")));
            }
            if let Some(rows) = rows {
                text.push_str(&format!(
                    " · {} rows",
                    brightfield_model::profile_model::thousands(*rows)
                ));
            }
            if !key.is_empty() {
                text.push_str(&format!(" · key {}", key.join(", ")));
            }
            text.push_str(&format!(
                " · {fields} {}",
                if *fields == 1 { "field" } else { "fields" }
            ));
            if !folded.is_empty() {
                text.push_str(&format!(" · + {}", folded.join(", ")));
            }
            if !joins.is_empty() {
                text.push_str(&format!(" · joins {}", joins.join(", ")));
            }
            text
        }
    }
}

/// `model` with each join's evidence measured again over the silver tables of the Protocol in
/// `dir` ([`brightfield_ossie::evidence_sql`]) and written onto it with whatever warning that
/// calls for ([`brightfield_ossie::apply_evidence`]).
///
/// A join is measured when both its tables are in the model and each has a silver table in the
/// database; a folded table has none, and its join is left as it is. A join whose statement
/// fails, keys whose types do not compare, say, is left as it is too. The evidence a statement
/// does not measure (the key types and how alike the names are) stays as it was. A Protocol that
/// has not been run has no database, and `model` comes back as it is.
///
/// # Errors
///
/// The reason when the database cannot be opened.
pub fn measure_joins(dir: &Path, model: &Model) -> Result<Model, String> {
    let db = arc::spec::protocol_db_path(dir).map_err(|e| e.to_string())?;
    if !db.is_file() || model.relationships.is_empty() {
        return Ok(model.clone());
    }
    let tables = model_inspector::query(dir, "SELECT table_name FROM duckdb_tables()")?;
    let has_table = |name: &str| {
        tables
            .rows
            .iter()
            .any(|row| row.first().and_then(Option::as_deref) == Some(name))
    };
    let included = |name: &str| {
        model
            .datasets
            .iter()
            .any(|d| d.name == name && !d.meta.excluded)
    };
    let mut out = model.clone();
    for r in &model.relationships {
        if !(included(&r.from) && included(&r.to) && has_table(&r.from) && has_table(&r.to)) {
            continue;
        }
        let sql = brightfield_ossie::evidence_sql(model, &r.name);
        if sql.is_empty() {
            continue;
        }
        let Ok(rows) = model_inspector::query(dir, &sql) else {
            continue;
        };
        let count = |column: &str| rows.value(0, column).and_then(|v| v.parse::<u64>().ok());
        let overlap = rows
            .value(0, "value_overlap")
            .and_then(|v| v.parse::<f64>().ok());
        let (Some(value_overlap), Some(orphans), Some(child_rows), Some(parent_duplicates)) = (
            overlap,
            count("orphans"),
            count("child_rows"),
            count("parent_duplicates"),
        ) else {
            continue;
        };
        let measured = Evidence {
            value_overlap,
            orphans,
            child_rows,
            parent_duplicates,
            ..r.meta.evidence.clone()
        };
        out = brightfield_ossie::apply_evidence(&out, &r.name, measured);
    }
    Ok(out)
}

/// What a toast says once `edit` is saved.
fn edit_said(edit: &Edit) -> String {
    match edit {
        Edit::KeepJoin { relationship } => format!("Kept {relationship}"),
        Edit::DropJoin { relationship } => format!("Dropped {relationship}"),
        Edit::SetRole { dataset, role } => {
            format!("{dataset} is now {}", model_inspector::role_label(*role))
        }
        Edit::Unfold { dataset } => format!("Unfolded {dataset}"),
        Edit::Split { dataset } => format!("Split {dataset} into its tables"),
        Edit::Exclude { dataset } => format!("Left {dataset} out of the model"),
        Edit::Include { dataset } => format!("Brought {dataset} back into the model"),
        Edit::AddJoin {
            from,
            from_columns,
            to,
            to_columns,
        } => format!(
            "Joined {from} ({}) to {to} ({})",
            from_columns.join(", "),
            to_columns.join(", ")
        ),
        Edit::ChangeKeys {
            relationship,
            from_columns,
            to_columns,
        } => format!(
            "{relationship} now matches {} to {}",
            from_columns.join(", "),
            to_columns.join(", ")
        ),
        Edit::Fold { dataset, into } => format!("Folded {dataset} into {into}"),
        Edit::Retype {
            dataset,
            field,
            finetype,
        } => format!("{dataset}.{field} is now {finetype}"),
        Edit::UpdateJoinMeta(update) => format!("Updated join {}", update.relationship),
        Edit::SyncJoin(sync) => format!("Synced join {} to {}", sync.from, sync.to),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The one pane of the model document.
struct ModelItem;

impl Item<ModelPane> for ModelItem {
    fn item_id(&self) -> ItemId {
        MODEL
    }

    fn empty_state(&self, doc: &ModelPane) -> Option<EmptyState> {
        doc.model.datasets.is_empty().then(|| {
            EmptyState::new(
                ICON_MODEL,
                "No tables in this model",
                "The model names no tables, so there is nothing to draw. \
                 Open a folder, workbook or database that holds at least one.",
            )
        })
    }

    fn describe(&self, _doc: &ModelPane) -> Subject {
        Subject::new("Model", ICON_MODEL, BindingContext::Workspace)
    }

    fn ui(&mut self, doc: &mut ModelPane, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        doc.ui(ui, cx.mode);
    }

    fn perform(&mut self, doc: &mut ModelPane, verb: Verb, _cx: &mut ItemCtx<'_>) -> Handled {
        if doc.perform(verb.as_str()) || doc.perform_reshape(verb.as_str()).is_some() {
            Handled::Yes
        } else {
            Handled::No
        }
    }
}

/// The line that names the files an open passed over, each with the first line of its reason, as
/// [`ModelPane::skipped_line`] says it. `None` when `skipped` is empty.
#[must_use]
pub fn skipped_line_of(skipped: &[(std::path::PathBuf, String)]) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let named: Vec<String> = skipped
        .iter()
        .map(|(path, reason)| {
            let reason = reason.lines().next().unwrap_or("").trim();
            format!("{} ({reason})", file_name(path))
        })
        .collect();
    Some(format!(
        "{} {} skipped: {}",
        skipped.len(),
        if skipped.len() == 1 { "file" } else { "files" },
        named.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_pane() -> (ModelPane, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir =
            std::env::temp_dir().join(format!("bf-model-pane-test-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp model dir");
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");
        std::fs::copy(&fixture, dir.join(MODEL_FILE)).expect("copy model fixture");
        let protocol = OwnProtocol {
            dir: dir.clone(),
            sources: brightfield_engine::sources::SourceSet {
                tables: Vec::new(),
                skipped: Vec::new(),
            },
            profiles: Vec::new(),
        };
        let pane = ModelPane::open(protocol, Runner::at("arc")).expect("open model pane");
        (pane, dir)
    }

    #[test]
    fn reshape_action_add_join_works_without_selected_card_and_refuses_single_table() {
        let (mut pane, dir) = test_pane();
        let first_materialised = pane
            .model
            .datasets
            .iter()
            .find(|d| model_inspector::materialised(&pane.model, &d.name))
            .expect("first materialised dataset")
            .name
            .clone();

        // With nothing selected, add-join falls back to the first materialised dataset.
        pane.focus.selected = None;
        assert_eq!(
            pane.reshape_action("add-join"),
            Some(Ok(ModelAction::AddJoin(first_materialised.clone())))
        );

        // With a relationship selected, add-join still falls back cleanly.
        pane.focus.selected = Some(Selection::Relationship("transactions_customers".into()));
        assert_eq!(
            pane.reshape_action("add-join"),
            Some(Ok(ModelAction::AddJoin(first_materialised.clone())))
        );

        // With a materialised table selected, add-join uses that table.
        pane.focus.selected = Some(Selection::Dataset("stores".into()));
        assert_eq!(
            pane.reshape_action("add-join"),
            Some(Ok(ModelAction::AddJoin("stores".into())))
        );

        // With an explicitly selected non-materialised (folded) dataset, preserve that target so
        // `add_join_picker` refuses cleanly instead of silently jumping to another table.
        pane.focus.selected = Some(Selection::Dataset("categories".into()));
        assert_eq!(
            pane.reshape_action("add-join"),
            Some(Ok(ModelAction::AddJoin("categories".into())))
        );

        // With fewer than two materialised tables, add-join refuses with the declared sentence.
        for d in pane.model.datasets.iter_mut().skip(1) {
            d.meta.excluded = true;
        }
        pane.focus.selected = None;
        assert_eq!(
            pane.reshape_action("add-join"),
            Some(Err(
                "Add join needs at least two loaded tables in the model.".into()
            ))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_overlap_pct_caps_incomplete_values_below_hundred() {
        assert_eq!(format_overlap_pct(99.8, false), "99.8%");
        assert_eq!(format_overlap_pct(99.96, false), "99.9%");
        assert_eq!(format_overlap_pct(100.0, false), "99.9%");
        assert_eq!(format_overlap_pct(100.0, true), "100%");
        assert_eq!(format_overlap_pct(0.0, false), "0%");
    }

    #[test]
    fn reload_from_disk_preserves_foreign_table_relationships_in_kept() {
        let dir = std::env::temp_dir().join(format!(
            "brightfield-model-pane-reload-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let yaml = "\
version: 0.2.0.dev0
name: reload_test
datasets:
  - name: cities
    source: cities.csv
    primary_key: [id]
    fields:
      - name: id
        expression:
          sql: id
        custom_extensions:
          - vendor_name: MERIDIAN
            data: '{\"decided_by\":\"analyst\"}'
      - name: country
        expression:
          sql: country
        custom_extensions:
          - vendor_name: MERIDIAN
            data: '{\"decided_by\":\"analyst\"}'
    custom_extensions:
      - vendor_name: MERIDIAN
        data: '{\"role\":\"event\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"cities.csv\"}'
  - name: countries
    source: countries.csv
    primary_key: [name]
    fields:
      - name: name
        expression:
          sql: name
        custom_extensions:
          - vendor_name: MERIDIAN
            data: '{\"decided_by\":\"analyst\"}'
    custom_extensions:
      - vendor_name: MERIDIAN
        data: '{\"role\":\"reference\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"countries.csv\"}'
relationships:
  - name: cities_countries
    from: cities
    to: countries
    from_columns: [country]
    to_columns: [name]
    custom_extensions:
      - vendor_name: MERIDIAN
        data: '{\"grade\":\"likely\",\"evidence\":{\"value_overlap\":1.0,\"orphans\":0,\"child_rows\":10,\"types_agree\":true,\"name_similarity\":0.5},\"cardinality\":\"N:1\",\"verified\":\"full\",\"decided_by\":\"analyst\"}'
  - name: cities_boundaries
    from: cities
    to: natural_earth_countries
    from_columns: [country]
    to_columns: [name]
    custom_extensions:
      - vendor_name: MERIDIAN
        data: '{\"grade\":\"likely\",\"evidence\":{\"value_overlap\":1.0,\"orphans\":0,\"child_rows\":10,\"types_agree\":true,\"name_similarity\":0.5},\"cardinality\":\"N:1\",\"verified\":\"full\",\"decided_by\":\"analyst\"}'
";
        std::fs::write(dir.join(MODEL_FILE), yaml).expect("write model file");
        let protocol = OwnProtocol {
            dir: dir.clone(),
            sources: brightfield_engine::sources::SourceSet::default(),
            profiles: Vec::new(),
        };
        let mut pane = ModelPane::open(protocol, Runner::at("arc")).expect("open model pane");
        assert_eq!(pane.model.relationships.len(), 1);
        assert_eq!(pane.kept.relationships.len(), 1);
        assert_eq!(pane.kept.relationships[0].name, "cities_boundaries");

        // Simulate stale editor error state before a disk sync reload.
        pane.file_error = Some("stale error".to_string());
        pane.draft_refused = true;
        pane.file_pause = Some(("stale".to_string(), 100));

        pane.reload_from_disk().expect("reload from disk");
        assert_eq!(
            pane.model.relationships.len(),
            1,
            "in-model relationship stays in model.relationships"
        );
        assert_eq!(
            pane.kept.relationships.len(),
            1,
            "foreign-table relationship stays in kept"
        );
        assert_eq!(pane.kept.relationships[0].name, "cities_boundaries");
        assert!(pane.file_error.is_none());
        assert!(!pane.draft_refused);
        assert!(pane.file_pause.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

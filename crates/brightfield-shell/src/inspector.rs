//! The inspector — the right-hand column that replaces the old "Controls"
//! rail: it says what is selected, and what can be done with it.
//!
//! # Why this is not `app/controls.rs::ControlsPane`, edited in place
//!
//! `ControlsPane` — its id, its `describe`, its `ui` — is declared inside
//! `app/controls.rs`'s `chart_registry_with`, and `app.rs` was a concurrent lane's file
//! this sprint (the chart canvas taking the mode the shell is in). So the
//! swap happens one level up, in `window.rs::MeridianApp::assemble`: the
//! registry goes on constructing that same `ControlsPane`, unedited, and
//! `chart_contract.rs`'s assertions about it keep passing unmodified — and the
//! window overwrites that one map entry with an [`InspectorPane`] before the
//! first frame draws. Slot geometry (the rail's side, its share, its toggle
//! verb) stays the registry's, because those come from `ItemSpec`, not from
//! the boxed `Item` — what changed is what fills the slot.
//!
//! # Why "what is focused" arrives through a shared cell rather than through
//! `ItemCtx`
//!
//! `Item::ui` is handed `&mut D` and an [`ItemCtx`], and neither carries a
//! sibling pane's [`Subject`] — an item is not meant to reach past its own
//! pane (see `brightfield_workbench::item`'s module docs on the aliasing
//! decision this crate is built on). The window already computes "the focused
//! pane's `Subject`" once a frame, for the status rail
//! (`window::MeridianApp::status_rail_ui`); this pane reads that same
//! computed value through a [`Selection`] handle the window writes into
//! immediately before the dock draws, rather than recomputing its own answer.
//! Focusing the inspector's own pane (clicking the checkbox, say) leaves the
//! last real selection standing rather than blanking it — see
//! [`Selection::set`]'s caller in `crates/brightfield-shell/src/window/frame.rs`
//! for the guard.
//!
//! # What still lives here from `ControlsPane`
//!
//! The param sliders and the interval sliders are ported verbatim — same
//! document methods, same fields, same widget code — because
//! `tests/interval_slider.rs` drives them through a real window and would
//! silently stop finding them if this pane drew something else in their place.
//!
//! The *hover overlay* checkbox that stood beside them is gone: the chart
//! answers the pointer with no control to arm, so there is nothing to draw.

use std::cell::RefCell;
use std::rc::Rc;

use brightfield_keys::BindingContext;
use brightfield_workbench::{
    chrome, EmptyState, Icon, Item, ItemCtx, ItemId, Subject, ToolbarEntry, Verb,
};
use meridian_design::{semantic, spacing};

use crate::app::{ChartDoc, CONTROLS};
use crate::design::Mode;
use crate::one_step::ColumnFacts;
use crate::overlays::CHART_PALETTE_VERBS;
use crate::protocol::ui_font;

/// The rail's icon — unchanged from the pane it replaces, so the Meridian
/// icon set landing later is one change, not two.
const ICON_INSPECTOR: Icon = Icon("sliders");

/// What "nothing selected" says. Distinct from [`InspectorPane::empty_state`]'s
/// own text below: that one answers "no dashboard is open" (the pane is
/// empty, so the shell skips calling `ui` for the frame); this one answers "a
/// dashboard is open, but no pane in it has been clicked on yet" — drawn
/// *inside* `ui`, alongside the live document controls, which have to stay
/// reachable either way.
const NOTHING_SELECTED_HEADLINE: &str = "Nothing selected";
const NOTHING_SELECTED_BODY: &str = "Click the chart, the data grid or the editor \
     to see its name and what you can do with it.";

// ---------------------------------------------------------------------------
// Selection — the frame-fresh handle from the window
// ---------------------------------------------------------------------------

/// A frame-fresh snapshot of the focused pane's [`Subject`] — set by
/// `MeridianApp::draw` right before the dock draws, read by
/// [`InspectorPane::ui`] the moment after.
///
/// `Rc<RefCell<_>>` rather than a field on [`ChartDoc`]: the value belongs to
/// the *window* (it is `Workspace::focus`'s cousin, not engine state), and
/// `ChartDoc` is declared in `app.rs`, out of this lane's reach. Two clones
/// exist for the app's life — one on `MeridianApp`'s `ChartView`, one moved
/// into the boxed `InspectorPane` at construction — both aliasing the same
/// cell, read and written on the same thread, within the one frame that set
/// it.
#[derive(Clone, Default)]
pub struct Selection(Rc<RefCell<Option<Subject>>>);

impl Selection {
    /// Overwrite this frame's focused-pane subject. `None` means no pane in
    /// this view is focused right now — not "leave whatever was there".
    pub fn set(&self, subject: Option<Subject>) {
        *self.0.borrow_mut() = subject;
    }

    /// This frame's focused-pane subject, if any pane has been focused.
    ///
    /// `pub(crate)` rather than private: `window.rs`'s `MeridianApp::
    /// inspector_selection` reads the same cell to hand a test the current
    /// answer without simulating a pointer event.
    pub(crate) fn get(&self) -> Option<Subject> {
        self.0.borrow().clone()
    }
}

// ---------------------------------------------------------------------------
// The shared body — what the shipping pane and the gallery specimen both draw
// ---------------------------------------------------------------------------

/// The subset of `entries` this rail may draw: an entry passes when its verb
/// is one `MeridianApp::apply` dispatches over a chart, per
/// [`CHART_PALETTE_VERBS`].
///
/// Both saves pass. The YAML editor declares a button for each, and each has a
/// verb of its own: `save-spec` writes the editor's file and `save-protocol`
/// the Protocol, so what a click writes is what its button names.
///
/// This is the pane's whole answer to "what can be done with it": a
/// declared-but-undispatchable entry would look live while doing nothing if
/// drawn here unfiltered, which is worse than the checkbox this rail replaced.
/// So an entry not on the allow list is dropped rather than shown disabled —
/// see `tests/inspector_contract.rs`'s
/// `every_declared_toolbar_verb_either_dispatches_or_is_filtered_out` for the
/// sweep that keeps this from widening in silence.
pub fn dispatchable(entries: &[ToolbarEntry]) -> Vec<ToolbarEntry> {
    entries
        .iter()
        .filter(|entry| CHART_PALETTE_VERBS.contains(&entry.verb.as_str()))
        .cloned()
        .collect()
}

/// Draw what is selected — `subject`'s title and toolbar — or, when nothing
/// is, the empty state naming what selecting something would show.
///
/// Shared between [`InspectorPane::ui`] (fed the workspace's real focused-pane
/// subject) and the gallery's specimen in `gallery.rs` (fed a standing
/// example), so a change to the demo's drawing is a change to the shipping
/// panel's too: the gallery's whole argument is that it "cannot disagree with
/// the app about what a primitive looks like, because it is the app."
///
/// Returns the verbs any drawn toolbar button activated this frame — the
/// caller's to act on ([`ItemCtx::request`] in the shipping pane; the gallery
/// specimen only checks it fired).
pub fn render_selection(ui: &mut egui::Ui, subject: Option<&Subject>, mode: Mode) -> Vec<Verb> {
    match subject {
        Some(subject) => {
            ui.label(egui::RichText::new(&subject.title).strong());
            chrome::breadcrumb(ui, &subject.breadcrumb, mode);
            let entries = dispatchable(&subject.toolbar);
            let toolbar = chrome::Toolbar::new(&entries);
            if toolbar.has_something_to_say() {
                ui.add_space(spacing::CONTROL_GAP);
            }
            toolbar.show(ui, mode).activated
        }
        None => {
            let empty = EmptyState::new(
                ICON_INSPECTOR,
                NOTHING_SELECTED_HEADLINE,
                NOTHING_SELECTED_BODY,
            );
            chrome::empty_state(ui, &empty, mode);
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------------------
// The pane
// ---------------------------------------------------------------------------

/// The inspector: what is selected, and what can be done with it — plus the
/// live document controls that used to be the whole of "Controls" (the param
/// sliders and the interval sliders), unchanged.
pub struct InspectorPane {
    selection: Selection,
    /// The table a selected column belongs to, and the step that produced it —
    /// the two lines the column block draws under the column's name.
    ///
    /// A shared cell rather than a field, for the reason this module's header
    /// gives about [`Selection`]: an `Item` is handed its own document and no
    /// other, and this one's is the chart's, while the table is the protocol
    /// document's. It is a cell rather than a value fixed at construction
    /// because a window outlives the document in it — opening a second data
    /// file into a window that already exists has to move this too, and by
    /// then the pane is boxed behind `dyn Item`.
    table: TableHandle,
    /// The table a later step makes, while the canvas holds it: what makes it
    /// and its columns as far as they have been read. Written by the window
    /// each frame before the dock draws, as [`Selection`] is.
    inspected: InspectedHandle,
    /// The verb rows the Column section lists, with what the window says of
    /// each. Written by the window each frame before the dock draws.
    commands: CommandsHandle,
    /// Which section the window is drawing this pane's body for, and what the
    /// chart's sections drew. See [`SectionHandle`].
    sections: SectionHandle,
    /// The retype picker the Column section draws under its commands, while
    /// the window has opened one. See [`RetypeHandle`].
    retype: RetypeHandle,
    /// The format drop-down the Column section draws for the selected column, while the window offers
    /// one. See [`crate::column_format`].
    format: crate::column_format::FormatHandle,
    /// Suggested reference-dataset joins for the selected column, written by
    /// the window each frame before the dock draws.
    reference_joins: ReferenceSuggestionsHandle,
    /// The rows the chart's presenting mark draws, with the session and the
    /// generation they were counted at, so the Reads section counts once per
    /// change rather than once per frame.
    rows_drawn: Option<(u64, u64, Option<u64>)>,
}

/// The window's handle on which of the inspector's sections it is drawing the
/// pane's body for, and on what the chart's sections drew.
///
/// One pane draws the Column, Reads and Parameters sections, each under its
/// own header, so the window says which one before each body.
#[derive(Clone, Default)]
pub struct SectionHandle(Rc<RefCell<SectionState>>);

#[derive(Default)]
struct SectionState {
    drawing: Option<Section>,
    reads: Option<String>,
    /// The tables the Reads line may open, in lower case.
    links: std::collections::BTreeSet<String>,
    /// The table the Reads line drew as a link on the last frame, and where.
    link: Option<(String, egui::Rect)>,
    asked: Option<String>,
}

impl SectionHandle {
    /// Begin a frame of the inspector: forget what the chart's sections drew
    /// on the last one.
    pub fn begin(&self) {
        let mut state = self.0.borrow_mut();
        state.drawing = None;
        state.reads = None;
        state.link = None;
    }

    /// Say which tables the Reads line may open: those whose grid the window
    /// can put on the canvas.
    pub(crate) fn set_links(&self, tables: std::collections::BTreeSet<String>) {
        self.0.borrow_mut().links = tables;
    }

    /// The table the Reads line drew as a link on the last frame, and where.
    #[must_use]
    pub fn reads_link(&self) -> Option<(String, egui::Rect)> {
        self.0.borrow().link.clone()
    }

    /// Take the table whose link was clicked.
    pub(crate) fn take_reads_ask(&self) -> Option<String> {
        self.0.borrow_mut().asked.take()
    }

    /// Say which section the pane's body is drawn for next.
    pub fn drawing(&self, section: Option<Section>) {
        self.0.borrow_mut().drawing = section;
    }

    fn current(&self) -> Option<Section> {
        self.0.borrow().drawing
    }

    /// The line the Reads section drew on the last frame.
    #[must_use]
    pub fn reads(&self) -> Option<String> {
        self.0.borrow().reads.clone()
    }
}

/// The window's handle on the table the canvas holds, when a step after the
/// load makes it — written each frame before the dock draws, read by
/// [`InspectorPane::ui`].
///
/// It also carries the inspector's ask back: the pane notes when it drew the
/// table, and the window starts reading the table's columns only then, so a
/// table on the canvas with the inspector shut or on another pane is not read
/// for nobody.
#[derive(Clone, Default)]
pub struct InspectedHandle {
    table: Rc<RefCell<Option<InspectedTable>>>,
    asked: Rc<std::cell::Cell<bool>>,
}

impl InspectedHandle {
    /// Declare this frame's table. `None` when the canvas holds no such table.
    pub fn set(&self, table: Option<InspectedTable>) {
        *self.table.borrow_mut() = table;
    }

    /// What was last declared.
    #[must_use]
    pub fn get(&self) -> Option<InspectedTable> {
        self.table.borrow().clone()
    }

    /// Note that the inspector drew the declared table this frame.
    pub fn ask(&self) {
        self.asked.set(true);
    }

    /// Whether the inspector drew the declared table since this was last
    /// taken.
    pub fn take_asked(&self) -> bool {
        self.asked.replace(false)
    }
}

/// A table a later step makes, as the inspector describes it: what makes it,
/// and its columns as far as they have been read.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectedTable {
    /// The table, the step that makes it, and where that step stands.
    pub table: ColumnTable,
    /// The table's columns, or that they are being read, or why they could
    /// not be.
    pub columns: crate::column_profiles::ProfileRead,
}

/// What the inspector says while a table's columns are being read: a line of
/// its own, so a read that takes a moment is not taken for a table with
/// nothing in it.
#[must_use]
pub fn reading_line(table: &str) -> String {
    format!("Reading the columns of {table}…")
}

/// The window's handle on which table a selected column belongs to — written
/// when a document is adopted, read by [`InspectorPane::ui`].
#[derive(Clone, Default)]
pub struct TableHandle(Rc<RefCell<Option<ColumnTable>>>);

impl TableHandle {
    /// Declare the table a selected column belongs to. `None` for a document
    /// with no Protocol behind it.
    pub fn set(&self, table: Option<ColumnTable>) {
        *self.0.borrow_mut() = table;
    }

    /// What was last declared.
    #[must_use]
    pub fn get(&self) -> Option<ColumnTable> {
        self.0.borrow().clone()
    }
}

/// What a column belongs to: the table's name, the step that makes it, and
/// where that step stands. Read from the Protocol's model
/// ([`crate::protocol::ProtocolModel::column_table`]), so a table a later step
/// makes names that step and not the load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnTable {
    /// The table the column is in.
    pub table: String,
    /// The step that produces it.
    pub step: String,
    /// That step's transform class, in the steps sheet's words: `sql`, `op`
    /// or `command`.
    pub kind: &'static str,
    /// The state the run record gives the step, in the steps sheet's words:
    /// [`NOT_RUN`] until a run records it.
    pub state: &'static str,
}

impl InspectorPane {
    /// An inspector reading `selection` — the handle the window updates each
    /// frame before the dock draws. See the module docs for why this is a
    /// shared cell rather than a field `Item::ui` is handed directly.
    #[must_use]
    pub fn new(selection: Selection, table: TableHandle) -> Self {
        Self {
            selection,
            table,
            inspected: InspectedHandle::default(),
            commands: CommandsHandle::default(),
            sections: SectionHandle::default(),
            retype: RetypeHandle::default(),
            format: crate::column_format::FormatHandle::default(),
            reference_joins: ReferenceSuggestionsHandle::default(),
            rows_drawn: None,
        }
    }

    /// This inspector, listing the verb rows the window declares through
    /// `commands` under a selected column.
    #[must_use]
    pub fn with_commands(mut self, commands: CommandsHandle) -> Self {
        self.commands = commands;
        self
    }

    /// This inspector, told through `sections` which section it draws.
    #[must_use]
    pub fn with_sections(mut self, sections: SectionHandle) -> Self {
        self.sections = sections;
        self
    }

    /// This inspector, drawing the retype picker the window opens through
    /// `retype`.
    #[must_use]
    pub fn with_retype(mut self, retype: RetypeHandle) -> Self {
        self.retype = retype;
        self
    }

    /// This inspector, drawing the format drop-down the window offers through `format`.
    #[must_use]
    pub fn with_format(mut self, format: crate::column_format::FormatHandle) -> Self {
        self.format = format;
        self
    }

    /// This inspector, drawing suggested reference-dataset joins through
    /// `reference_joins` in the Column section.
    #[must_use]
    pub fn with_reference_joins(mut self, reference_joins: ReferenceSuggestionsHandle) -> Self {
        self.reference_joins = reference_joins;
        self
    }

    /// This inspector, describing the table the window declares through
    /// `inspected` while the canvas holds one a later step makes.
    #[must_use]
    pub fn with_inspected(mut self, inspected: InspectedHandle) -> Self {
        self.inspected = inspected;
        self
    }
}

/// One command the Column section lists under what can be done with the
/// column: its words, its key and, when it cannot act now, the sentence that
/// says what it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnCommand {
    /// The verb it runs.
    pub verb: &'static str,
    /// Its words, as the row draws them.
    pub label: String,
    /// Its key, as a keycap draws it (`⇧H`).
    pub key: Option<String>,
    /// What it needs, when it cannot act now.
    pub unavailable: Option<String>,
    /// Whether it is an operation, started on the column as a choice from its
    /// header's menu is, rather than a verb the window applies.
    pub operation: bool,
}

/// The commands a column offers that are not operations: putting it on a
/// channel of the chart. Each acts on the selected column, picked in the
/// Columns tab or on the dashboard.
///
/// [`RETYPE_COLUMN`] is not here: the window lists it on its own while the
/// grid shows rows the model pane opened, since it retypes the column in the
/// model, and a window with no model behind its grid lists no retype row
/// (`what_can_be_done_lists_the_columns_commands_with_their_keys`).
pub const COLUMN_VERBS: [&str; 3] = ["put-column-on-x", "put-column-on-y", "put-column-on-colour"];

/// The verb that gives a column of a model's table another type. Listed in
/// the Column section while the grid shows rows the model pane opened, where
/// it opens a [`RetypeHandle`] picker on the selected column.
pub const RETYPE_COLUMN: &str = "retype-column";

/// The window's handle on the retype picker the Column section draws: opened
/// by the window on the selected column of the model's table in the grid,
/// drawn under the section's commands, and closed when it is answered or
/// cancelled. The edit it makes waits here for the window to take after the
/// dock draws, since the model it changes is the window's and not the chart
/// document's.
#[derive(Clone, Default)]
pub struct RetypeHandle(Rc<RefCell<RetypeState>>);

/// How many frames the retype picker has to scroll itself into view.
const REVEAL_FRAMES: u8 = 8;

#[derive(Default)]
struct RetypeState {
    picker: Option<crate::model_inspector::ModelPicker>,
    /// The column selected in the grid when the picker opened, which the
    /// window closes it for selecting another of.
    column: Option<String>,
    chosen: Vec<crate::model_inspector::ModelAction>,
    drawn: crate::model_inspector::InspectorDrawn,
    /// How many more frames the picker may scroll itself into view: it draws
    /// under the section's commands, which can leave it below the rail's
    /// bottom edge, out of sight of the row that opened it. The section's
    /// scroll area measures its content a frame late, so the first frame's
    /// scroll can fall short; it keeps scrolling until the picker is in view
    /// or these run out.
    reveal: u8,
}

impl RetypeHandle {
    /// Open `picker` on `column`, the column selected in the grid, in place of
    /// any open one.
    pub fn open(&self, picker: crate::model_inspector::ModelPicker, column: &str) {
        let mut state = self.0.borrow_mut();
        state.picker = Some(picker);
        state.column = Some(column.to_string());
        state.drawn = crate::model_inspector::InspectorDrawn::default();
        state.reveal = REVEAL_FRAMES;
    }

    /// Close the open picker, choosing nothing.
    pub fn close(&self) {
        let mut state = self.0.borrow_mut();
        state.picker = None;
        state.column = None;
        state.drawn = crate::model_inspector::InspectorDrawn::default();
    }

    /// The column selected in the grid when the open picker opened.
    #[must_use]
    pub fn opened_on(&self) -> Option<String> {
        let state = self.0.borrow();
        state.picker.as_ref().and(state.column.clone())
    }

    /// The open picker, if one is.
    #[must_use]
    pub fn picker(&self) -> Option<crate::model_inspector::ModelPicker> {
        self.0.borrow().picker.clone()
    }

    /// Change what the open picker has chosen, as its drop-downs do.
    pub fn with_picker(&self, change: impl FnOnce(&mut crate::model_inspector::ModelPicker)) {
        if let Some(picker) = self.0.borrow_mut().picker.as_mut() {
            change(picker);
        }
    }

    /// What the picker drew the last time it drew: its prompt and its
    /// buttons with where they were laid out.
    #[must_use]
    pub fn drawn(&self) -> crate::model_inspector::InspectorDrawn {
        self.0.borrow().drawn.clone()
    }

    /// Add an edit chosen outside the picker, for the window to take as it
    /// takes the picker's own.
    pub(crate) fn choose(&self, action: crate::model_inspector::ModelAction) {
        self.0.borrow_mut().chosen.push(action);
    }

    /// The edits chosen since the last take.
    pub fn take_chosen(&self) -> Vec<crate::model_inspector::ModelAction> {
        std::mem::take(&mut self.0.borrow_mut().chosen)
    }

    /// Draw the open picker into `ui`, if one is open.
    fn ui(&self, ui: &mut egui::Ui) {
        let mut state = self.0.borrow_mut();
        let RetypeState {
            picker,
            chosen,
            drawn,
            reveal,
            ..
        } = &mut *state;
        let Some(open) = picker.as_mut() else {
            return;
        };
        *drawn = crate::model_inspector::InspectorDrawn::default();
        ui.add_space(spacing::SPACE_2);
        let shown = ui.scope(|ui| crate::model_inspector::picker_ui(ui, open, chosen, drawn));
        if *reveal > 0 {
            if ui.clip_rect().contains_rect(shown.response.rect) {
                *reveal = 0;
            } else {
                *reveal -= 1;
                // At once rather than animated: the picker is what was asked
                // for, and an animation's frames would be spent reaching it.
                ui.scroll_to_rect_animation(
                    shown.response.rect,
                    Some(egui::Align::Center),
                    egui::style::ScrollAnimation::none(),
                );
                ui.ctx().request_repaint();
            }
        }
        if !shown.inner {
            *picker = None;
        }
    }
}

/// A registry keystroke string (`shift-h`) as a keycap draws it on this host.
#[must_use]
pub fn key_label(keystrokes: &'static str) -> String {
    brightfield_keys::keys_label(keystrokes, brightfield_keys::KeyPlatform::host())
}

/// The first keystroke the registry binds to the command `longname`, as a keycap draws it on this
/// host. `None` when the registry has no such command or binds no key to it. The registry is
/// read once and its first keys kept, since a notice may ask on every frame.
#[must_use]
pub fn command_key(longname: &str) -> Option<String> {
    static FIRST_KEYS: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
        std::sync::OnceLock::new();
    FIRST_KEYS
        .get_or_init(|| {
            brightfield_keys::registry()
                .iter()
                .filter_map(|verb| Some((verb.longname, verb.primary_key()?)))
                .collect()
        })
        .iter()
        .find(|(name, _)| *name == longname)
        .map(|(_, keys)| key_label(keys))
}

/// A command as a notice names it: `word` and, in brackets, the key the registry binds to
/// `longname` as this host draws it (`Save (⌘S)` on a Mac), or `word` alone when it binds none.
#[must_use]
pub fn command_words(word: &str, longname: &str) -> String {
    match command_key(longname) {
        Some(key) => format!("{word} ({key})"),
        None => word.to_string(),
    }
}

/// The Save command as a notice names it: `Save (⌘S)` on a Mac, from the registry's
/// `save-protocol` key.
#[must_use]
pub fn save_words() -> String {
    command_words("Save", "save-protocol")
}

/// [`COLUMN_VERBS`] as rows, each greyed with the sentence `availability`
/// gives for it. A verb the registry lacks is left out.
pub fn verb_commands(
    availability: impl Fn(&str) -> Option<brightfield_keys::Availability>,
) -> Vec<ColumnCommand> {
    let registry = brightfield_keys::registry();
    COLUMN_VERBS
        .iter()
        .filter_map(|verb| {
            let entry = registry.iter().find(|entry| entry.longname == *verb)?;
            let unavailable = match availability(verb)? {
                brightfield_keys::Availability::Available => None,
                brightfield_keys::Availability::Missing(why) => Some(why),
            };
            Some(ColumnCommand {
                verb: entry.longname,
                label: entry.label.to_string(),
                key: entry.primary_key().map(key_label),
                unavailable,
                operation: false,
            })
        })
        .collect()
}

/// The window's handle on the verb rows the Column section lists, written each
/// frame a column is selected, before the dock draws: their availability is
/// the window's to say, from what it holds.
#[derive(Clone, Default)]
pub struct CommandsHandle(Rc<RefCell<Vec<ColumnCommand>>>);

impl CommandsHandle {
    /// Declare this frame's rows.
    pub fn set(&self, rows: Vec<ColumnCommand>) {
        *self.0.borrow_mut() = rows;
    }

    /// What was last declared.
    #[must_use]
    pub fn get(&self) -> Vec<ColumnCommand> {
        self.0.borrow().clone()
    }
}

/// How many of a category's values the distribution bar draws on their own,
/// most frequent first. The others are drawn as one bar after them.
pub const TOP_VALUES: usize = 10;

/// What a column's distribution bar draws, built from its counted shape.
#[derive(Clone, Debug, PartialEq)]
pub enum ColumnBars {
    /// Equal-width bins of a number, low to high: each bin's row count.
    Bins(Vec<u64>),
    /// The values of a column with few of them, most frequent first, each
    /// with its row count, and the rows of the values past [`TOP_VALUES`]
    /// as `rest` (`a_categorical_column_shows_its_top_values`).
    Top {
        /// Each value as the column prints it, and its row count.
        values: Vec<(String, u64)>,
        /// The rows of the values not drawn on their own.
        rest: u64,
    },
}

/// The bars of `column`: equal bins for a number with many values, its top
/// values for one with few, and `None` for a column the engine counts no shape
/// of (a text or a date column).
#[must_use]
pub fn column_bars(column: &ColumnFacts) -> Option<ColumnBars> {
    use brightfield_engine::Distribution;
    let moments = column.moments.as_ref()?;
    Some(match &moments.distribution {
        Distribution::Values(values) => {
            let mut sorted: Vec<(f64, u64)> = values.clone();
            sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.total_cmp(&b.0)));
            let rest = sorted.iter().skip(TOP_VALUES).map(|(_, n)| n).sum();
            ColumnBars::Top {
                values: sorted
                    .iter()
                    .take(TOP_VALUES)
                    .map(|(v, n)| (crate::column_header::format_value(*v), *n))
                    .collect(),
                rest,
            }
        }
        Distribution::Bins(_) => match moments.bars() {
            brightfield_engine::Bars::Binned(bins) => ColumnBars::Bins(bins),
            brightfield_engine::Bars::PerValue(_) => return None,
        },
    })
}

/// `n` rows, in words.
fn rows_of(n: u64) -> String {
    let count = crate::column_header::thousands(n);
    if n == 1 {
        format!("{count} row")
    } else {
        format!("{count} rows")
    }
}

/// What the line under the distribution bar says while the bar at `index` is
/// pointed at: a bin's range and its count, a value and its count, the rest's
/// count, or the missing count. The bar reports its bars in that order, the
/// missing one last.
#[must_use]
pub fn bar_line(column: &ColumnFacts, bars: &ColumnBars, index: usize) -> Option<String> {
    use crate::column_header::format_value;
    match bars {
        ColumnBars::Bins(bins) => {
            if index == bins.len() {
                return Some(format!("Missing · {}", rows_of(column.nulls)));
            }
            let count = *bins.get(index)?;
            let moments = column.moments.as_ref()?;
            let width = moments.span() / bins.len() as f64;
            let low = moments.min + width * index as f64;
            let high = if index + 1 == bins.len() {
                moments.max
            } else {
                low + width
            };
            Some(format!(
                "{} to {} · {}",
                format_value(low),
                format_value(high),
                rows_of(count)
            ))
        }
        ColumnBars::Top { values, rest } => match index {
            i if i < values.len() => {
                let (value, count) = &values[i];
                Some(format!("{value} · {}", rows_of(*count)))
            }
            i if i == values.len() => Some(format!("Other values · {}", rows_of(*rest))),
            i if i == values.len() + 1 => Some(format!("Missing · {}", rows_of(column.nulls))),
            _ => None,
        },
    }
}

/// The figures the Column section states under the bar: the rows, then for a
/// number its minimum, median, upper quartile and maximum, or for any other
/// column the bounds the engine printed, then the missing count. Each is a
/// label and its value.
#[must_use]
pub fn column_figures(column: &ColumnFacts) -> Vec<(&'static str, String)> {
    use crate::column_header::{format_statistic, thousands};
    let mut figures = vec![("rows", thousands(column.rows))];
    if let Some(min) = &column.min {
        figures.push(("minimum", min.clone()));
    }
    if let Some(moments) = &column.moments {
        figures.push(("median", format_statistic(moments.median)));
        if let Some(upper) = moments.upper_quartile {
            figures.push(("upper quartile", format_statistic(upper)));
        }
    }
    if let Some(max) = &column.max {
        figures.push(("maximum", max.clone()));
    }
    figures.push(("missing", thousands(column.nulls)));
    figures
}

/// What the Column section did on a frame: the command chosen from it, and
/// where its distribution bar was drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnDrawn {
    /// The command a click chose.
    pub chosen: Option<ColumnCommand>,
    /// The row of the format drop-down a click chose.
    pub format: Option<crate::column_format::FormatChoice>,
    /// The distribution bar's box, while one is drawn.
    pub bar: Option<egui::Rect>,
}

/// **The Column section**: what the selected column is, its values, and what
/// can be done with it.
///
/// What it is: its name and the table it is in, then its FineType type, the
/// type DuckDB stores it as, the step that made the table and where that step
/// stands, and the tile it was given and why. The **whole** semantic label is
/// here, not its leaf: the navigator draws the leaf because 248 points do not
/// hold `representation.numeric.decimal_number` beside a long column name.
///
/// Its values: the distribution bar, with a line under it saying what the bar
/// under the pointer counts, then the figures [`column_figures`] gives. The
/// grid's header band answers *what shape is this column* for every column at
/// once; this answers it at length for the one a click selected.
///
/// How its values are printed: `format`, the window's offer, drawn as one drop-down whose rows
/// are formats printed on the column's own greatest value. A column stored as text has none.
///
/// What can be done with it: `commands`, each a menu row with its key, greyed
/// with its sentence when it cannot act now.
fn column_body(
    ui: &mut egui::Ui,
    column: &ColumnFacts,
    table: Option<&ColumnTable>,
    commands: &[ColumnCommand],
    format: Option<&crate::column_format::FormatOffer>,
    mode: Mode,
) -> ColumnDrawn {
    let sem = semantic(mode.is_dark());
    let mut drawn = ColumnDrawn::default();
    ui.label(
        egui::RichText::new(&column.column)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    let belongs = table.map_or_else(|| "column".to_string(), |t| format!("column · {}", t.table));
    ui.label(
        egui::RichText::new(belongs)
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );

    meridian_egui::align::align_scope(ui, "inspector-column", |ui| {
        let field = |ui: &mut egui::Ui, label: &str, value: &str| {
            meridian_egui::widgets::field_row(ui, label, value, None, false);
        };
        field(ui, "finetype", column.full_type());
        field(ui, "storage", &column.storage);
        if let Some(t) = table {
            field(ui, "step", &format!("{} · {}", t.step, t.kind));
            // The run record's word for the step, which is `not run` until arc
            // records a run: a state derived from anything else would be a
            // claim about a run that did not happen.
            field(ui, "status", t.state);
        }
        match &column.tile {
            Some(kind) => {
                field(ui, "tile", kind);
                field(ui, "chosen by", &column.because);
                if let Some(other) = &column.paired {
                    // A point map is one picture of two columns, so the rail
                    // says which other column is in it.
                    field(ui, "drawn with", other);
                }
            }
            None => field(ui, "tile", &column.because),
        }
    });

    if let Some(offer) = format.filter(|o| o.column == column.column) {
        drawn.format = format_row(ui, offer, mode);
    }

    ui.add_space(spacing::SPACE_4);
    subheading(ui, "Values", mode);
    if let Some(bars) = column_bars(column) {
        let top: Vec<(&str, u64)>;
        let shape = match &bars {
            ColumnBars::Bins(bins) => meridian_egui::Bars::Bins(bins),
            ColumnBars::Top { values, rest } => {
                top = values.iter().map(|(v, n)| (v.as_str(), *n)).collect();
                meridian_egui::Bars::Top {
                    values: &top,
                    rest: *rest,
                }
            }
        };
        let bar = meridian_egui::distribution_bar(
            ui,
            meridian_egui::DistributionBar::new(shape, column.nulls, column.rows),
        );
        drawn.bar = Some(bar.response.rect);
        // The line is drawn whether or not a bar is pointed at, so pointing at
        // one does not move the figures under it.
        let line = bar
            .hovered
            .and_then(|i| bar_line(column, &bars, i))
            .unwrap_or_default();
        ui.label(
            egui::RichText::new(line)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
    }
    meridian_egui::align::align_scope(ui, "inspector-values", |ui| {
        for (label, value) in column_figures(column) {
            meridian_egui::widgets::field_row(ui, label, &value, None, false);
        }
    });

    if !commands.is_empty() {
        ui.add_space(spacing::SPACE_4);
        subheading(ui, "What can be done", mode);
        for command in commands {
            let mut row = meridian_egui::MenuItem::new(&command.label);
            if let Some(key) = &command.key {
                row = row.keystroke(key);
            }
            if let Some(why) = &command.unavailable {
                row = row.unavailable(why);
            }
            let response = meridian_egui::menu_item(ui, row);
            if let Some(why) = &command.unavailable {
                response.response.clone().on_hover_text(why);
            }
            if response.clicked {
                drawn.chosen = Some(command.clone());
            }
        }
    }
    drawn
}

/// Shared handle feeding suggested reference-dataset joins into the Column
/// section of [`InspectorPane`] and returning any clicked action to the window.
#[derive(Clone, Default)]
pub struct ReferenceSuggestionsHandle(Rc<RefCell<ReferenceSuggestionsState>>);

#[derive(Default)]
struct ReferenceSuggestionsState {
    items: Vec<crate::reference_joins::ReferenceSuggestionItem>,
    undo_label: Option<String>,
    chosen: Option<crate::reference_joins::ReferenceJoinAction>,
    drawn_lines: Vec<String>,
}

impl ReferenceSuggestionsHandle {
    /// Update this frame's suggestions for the selected column.
    pub fn set(
        &self,
        items: Vec<crate::reference_joins::ReferenceSuggestionItem>,
        undo_label: Option<String>,
    ) {
        let mut state = self.0.borrow_mut();
        state.items = items;
        state.undo_label = undo_label;
        state.drawn_lines.clear();
    }

    /// Record a click on a Join or Undo button during this frame.
    pub fn choose(&self, action: crate::reference_joins::ReferenceJoinAction) {
        self.0.borrow_mut().chosen = Some(action);
    }

    /// Consume the action clicked in the Column section this frame, if any.
    pub fn take_chosen(&self) -> Option<crate::reference_joins::ReferenceJoinAction> {
        self.0.borrow_mut().chosen.take()
    }

    /// Snapshot of the reference-join lines drawn on the last frame (for tests).
    #[must_use]
    pub fn drawn_lines(&self) -> Vec<String> {
        self.0.borrow().drawn_lines.clone()
    }
}

/// The caption the Column section's format drop-down is drawn beside.
pub const FORMAT_CAPTION: &str = "format";

/// The Column section's format row: [`FORMAT_CAPTION`], then a drop-down showing the row of
/// `offer` in use, which opens on the offer's rows. Answers the row a click chose, when it is not the one in
/// use.
fn format_row(
    ui: &mut egui::Ui,
    offer: &crate::column_format::FormatOffer,
    mode: Mode,
) -> Option<crate::column_format::FormatChoice> {
    let sem = semantic(mode.is_dark());
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(FORMAT_CAPTION)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        );
        let current = offer
            .choices
            .iter()
            .find(|c| c.current)
            .map_or(crate::column_format::DEFAULT_WORDS, |c| c.words.as_str());
        egui::ComboBox::from_id_salt(("inspector-column-format", &offer.column))
            .selected_text(egui::RichText::new(current).font(ui_font()))
            .show_ui(ui, |ui| {
                for choice in &offer.choices {
                    if chrome::selectable_row(ui, choice.current, choice.words.as_str()).clicked()
                        && !choice.current
                    {
                        chosen = Some(choice.clone());
                    }
                }
            });
    });
    chosen
}

/// What the Column section lists for `column` of `doc`: the operations started
/// on it from the grid, then `verbs`, the rows the window declared.
#[must_use]
pub fn column_commands(
    doc: &ChartDoc,
    column: &str,
    verbs: Vec<ColumnCommand>,
) -> Vec<ColumnCommand> {
    let mut commands: Vec<ColumnCommand> = doc
        .column_operations(column)
        .into_iter()
        .map(|(op, row)| ColumnCommand {
            verb: op.verb,
            label: row.words,
            key: crate::operation_ui::header::primary_key_of(op.verb).map(key_label),
            unavailable: row.sentence,
            operation: true,
        })
        .collect();
    commands.extend(verbs);
    commands
}

/// A muted heading over one part of a section.
fn subheading(ui: &mut egui::Ui, text: &str, mode: Mode) {
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// A table a later step makes, as the inspector draws it: its name, the step
/// that makes it and where that step stands, then its columns, each with what
/// it is, once they have been read.
///
/// While the columns are being read the block says so, in [`reading_line`]'s
/// words, rather than drawing an empty list a reader would take for a table
/// with no columns.
fn table_body(ui: &mut egui::Ui, inspected: &InspectedTable, mode: Mode) {
    use crate::column_profiles::ProfileRead;
    let sem = semantic(mode.is_dark());
    let t = &inspected.table;
    ui.label(
        egui::RichText::new(&t.table)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    ui.label(
        egui::RichText::new("table")
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(spacing::SPACE_4);
    ui.label(
        egui::RichText::new("PRODUCED BY")
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
    column_field(ui, mode, "step", &format!("{} · {}", t.step, t.kind));
    column_field(ui, mode, "status", t.state);

    ui.add_space(spacing::SPACE_4);
    ui.label(
        egui::RichText::new("COLUMNS · FROM THE ENGINE")
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
    match &inspected.columns {
        ProfileRead::Reading => {
            ui.label(
                egui::RichText::new(reading_line(&t.table))
                    .font(ui_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
            // The worker wakes no one, so the rail looks again until the
            // answer is in.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        ProfileRead::Failed(reason) => {
            ui.label(
                egui::RichText::new(reason)
                    .font(ui_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
        }
        ProfileRead::Read(columns) => {
            for column in columns.iter() {
                column_field(ui, mode, &column.column, column.full_type());
            }
        }
    }
}

/// What a step brightfield declared and nobody ran reads as: the protocol
/// view's own word for `SeamStatus::NotRun`, so the two rails cannot disagree
/// about it.
pub const NOT_RUN: &str = crate::protocol::NOT_RUN;

/// What the Reads section says over a chart drawn with no live session behind
/// it, as a still picture is.
pub const NOT_LIVE: &str =
    "This chart was drawn without a live session, so there is nothing to read.";

/// What the Reads section says for a chart with no table behind it.
pub const NO_READS: &str = "This chart reads no table: its data is written in the spec.";

/// One line in the muted ink, for a section with nothing to show.
fn muted_line(ui: &mut egui::Ui, mode: Mode, text: &str) {
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new(text)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// One caption-and-value line of the column block.
fn column_field(ui: &mut egui::Ui, mode: Mode, label: &str, value: &str) {
    let sem = semantic(mode.is_dark());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        );
        ui.label(
            egui::RichText::new(value)
                .font(ui_font())
                .color(chrome::colour(sem.text.primary)),
        );
    });
}

impl Item<ChartDoc> for InspectorPane {
    fn item_id(&self) -> ItemId {
        CONTROLS
    }

    /// Empty under the same condition the pane it replaces used: no dashboard
    /// open. An open dashboard with an empty selection is a *narrower* case,
    /// drawn inside [`Self::ui`] instead of here — an `Item::empty_state`
    /// answer of `Some` skips the call to `ui` for the frame, and the live
    /// document controls have to stay reachable whether or not the user has
    /// clicked on a pane yet.
    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        doc.is_empty().then(|| {
            EmptyState::new(
                ICON_INSPECTOR,
                "No dashboard to inspect",
                "This panel names what is selected in a composed dashboard. \
                 Open one from the chart pane.",
            )
        })
    }

    fn describe(&self, _doc: &ChartDoc) -> Subject {
        Subject::new("Inspector", ICON_INSPECTOR, BindingContext::Workspace)
    }

    fn ui(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        match self.sections.current() {
            Some(Section::Column) => self.column_section(doc, ui, cx),
            Some(Section::Reads) => self.reads_section(doc, ui, cx.mode),
            // Parameters, and a pane drawn with no section named: its live
            // controls.
            _ => self.parameters_section(doc, ui, cx),
        }
    }
}

impl InspectorPane {
    /// The Column section: the selected column, or the table a later step
    /// makes while the canvas holds it.
    fn column_section(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        if let Some(column) = doc.selected_column().cloned() {
            let commands = column_commands(doc, &column.column, self.commands.get());
            let offer = self.format.get();
            let drawn = column_body(
                ui,
                &column,
                self.table.get().as_ref(),
                &commands,
                offer.as_ref(),
                cx.mode,
            );
            doc.column_bar = drawn.bar;
            self.retype.ui(ui);
            self.draw_reference_joins(ui, cx.mode);
            if let Some(choice) = &drawn.format {
                self.format.choose(&column.column, choice);
            }
            match drawn.chosen {
                Some(command) if command.operation => {
                    doc.choose_column_operation(&column.column, command.verb);
                }
                Some(command) => cx.request_by_pointer(Verb::new(command.verb)),
                None => {}
            }
        } else if let Some(inspected) = self.inspected.get() {
            // A table a later step makes, on the canvas: the dashboard's tiles
            // are of the file's table, so no tile can be selected for it, and
            // the table is what there is to describe.
            self.inspected.ask();
            table_body(ui, &inspected, cx.mode);
        }
    }

    /// Draw the bounded Reference joins section under the selected column when
    /// hosted/bundled reference suggestions or an active Undo exist.
    fn draw_reference_joins(&self, ui: &mut egui::Ui, mode: Mode) {
        let (items, undo_label) = {
            let state = self.reference_joins.0.borrow();
            (state.items.clone(), state.undo_label.clone())
        };
        if items.is_empty() && undo_label.is_none() {
            return;
        }
        let sem = semantic(mode.is_dark());
        let primary = chrome::colour(sem.text.primary);
        let secondary = chrome::colour(sem.text.secondary);
        let muted = chrome::colour(sem.text.muted);
        let mut drawn_lines = Vec::new();
        let mut chosen = None;

        ui.add_space(spacing::SPACE_4);
        subheading(ui, "Reference joins", mode);
        drawn_lines.push("Reference joins".to_string());

        if let Some(label) = &undo_label {
            let btn_text = format!("Undo {label}");
            if ui.button(&btn_text).clicked() {
                chosen = Some(crate::reference_joins::ReferenceJoinAction::Undo);
            }
            drawn_lines.push(btn_text);
            ui.add_space(spacing::SPACE_1);
        }

        egui::ScrollArea::vertical()
            .id_salt("column-inspector-reference-joins")
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        ui.add_space(spacing::SPACE_2);
                        ui.separator();
                        ui.add_space(spacing::SPACE_1);
                    }
                    let s = &item.suggestion;
                    let title_line = format!(
                        "{} ({}) \u{b7} {}",
                        s.dataset_title,
                        s.dataset_id,
                        s.grade.label()
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&title_line)
                                .font(ui_font())
                                .strong()
                                .color(primary),
                        )
                        .wrap(),
                    );
                    drawn_lines.push(title_line);

                    let matched = item.matched_column_line();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&matched)
                                .font(crate::protocol::mono_font())
                                .color(primary),
                        )
                        .wrap(),
                    );
                    drawn_lines.push(matched);

                    let share = s.match_share_line();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&share).font(ui_font()).color(secondary),
                        )
                        .wrap(),
                    )
                    .on_hover_text(s.verification.tooltip());
                    drawn_lines.push(share);

                    let gained = s.columns_gained_line(4);
                    let full_cols = s.enrichment_columns.join(", ");
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&gained)
                                .font(ui_font())
                                .color(secondary),
                        )
                        .wrap(),
                    )
                    .on_hover_text(full_cols);
                    drawn_lines.push(gained);

                    let lic_size = item.licence_and_size_line();
                    let lic_resp = ui.add(
                        egui::Label::new(
                            egui::RichText::new(&lic_size).font(ui_font()).color(muted),
                        )
                        .wrap(),
                    );
                    if !s.attribution.is_empty() {
                        lic_resp.on_hover_text(&s.attribution);
                    }
                    drawn_lines.push(lic_size);

                    if item.already_joined {
                        ui.label(
                            egui::RichText::new("Already joined")
                                .font(ui_font())
                                .color(muted),
                        );
                        drawn_lines.push("Already joined".to_string());
                    } else {
                        let btn_label = if crate::reference_joins::needs_download_confirmation(s) {
                            "Download & join"
                        } else {
                            "Join"
                        };
                        let enabled = item.unavailable.is_none();
                        let btn = ui.add_enabled(enabled, egui::Button::new(btn_label));
                        let btn = if let Some(why) = &item.unavailable {
                            btn.on_disabled_hover_text(why.as_str())
                        } else {
                            btn
                        };
                        if btn.clicked() {
                            chosen = Some(crate::reference_joins::ReferenceJoinAction::Accept(
                                Box::new(item.into_request()),
                            ));
                        }
                    }
                }
            });

        self.reference_joins.0.borrow_mut().drawn_lines = drawn_lines;
        if let Some(action) = chosen {
            self.reference_joins.choose(action);
        }
    }

    /// The Reads section: the table the chart reads and the rows it draws,
    /// `ranking · 19,028 of 19,028 rows`.
    fn reads_section(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, mode: Mode) {
        let line = self.reads_line(doc);
        self.sections.0.borrow_mut().reads.clone_from(&line);
        match line {
            Some(line) => {
                let sem = semantic(mode.is_dark());
                let text = egui::RichText::new(&line)
                    .font(ui_font())
                    .color(chrome::colour(sem.text.primary));
                let table = line.split(" \u{b7} ").next().unwrap_or_default();
                let mut state = self.sections.0.borrow_mut();
                if state.links.contains(&table.to_lowercase()) {
                    let link = ui
                        .add(egui::Link::new(text.underline()))
                        .on_hover_text(format!("Go to the step that made {table}"));
                    state.link = Some((table.to_string(), link.rect));
                    if link.clicked() {
                        state.asked = Some(table.to_string());
                        ui.ctx().request_repaint();
                    }
                } else {
                    ui.label(text);
                }
            }
            None if doc.live_spec().is_none() => muted_line(ui, mode, NOT_LIVE),
            None => muted_line(ui, mode, NO_READS),
        }
    }

    /// What the Reads section says, or `None` for a chart with no live
    /// session or no mark that reads a table.
    ///
    /// A generated page reads its table under [`crate::data_file::SOURCE`],
    /// and a chart with derived columns reads it under `<table>_derived`
    /// ([`crate::chart_kinds::is_derived_source_of`]). Both synthetic names
    /// are replaced by the Protocol's own name for the held table so it agrees
    /// with the Columns section. A chart whose presenting mark reads a
    /// different table directly (such as a choropleth reading
    /// `<table>_countries`) keeps that table's own name so the label matches
    /// the rows counted.
    ///
    /// The rows are the presenting mark's, as the grid reads them, or the
    /// first mark's that reads a table where the presenting mark's rows are
    /// written in the spec. Where the spec draws a faded layer of every row
    /// under the selected ones, the window already counts both, and the line
    /// says how many of the table's rows are drawn; otherwise it counts the
    /// mark's rows once per change of the session.
    fn reads_line(&mut self, doc: &mut ChartDoc) -> Option<String> {
        use crate::column_header::thousands;
        let spec = doc.live_spec()?;
        let (mark, source) = crate::pipeline::reads_source(spec)?;
        // A generated page reads its table under the synthetic `opened` source
        // name, and a derived-column chart reads `<table>_derived`; substitute
        // the Protocol's own table name for those, while keeping the
        // presenting mark's real source name when a chart reads another table
        // (such as a choropleth reading `<table>_countries`).
        let table = match self.table.get() {
            Some(t)
                if source == crate::data_file::SOURCE
                    || crate::chart_kinds::is_derived_source_of(&source, &t.table) =>
            {
                t.table
            }
            _ => source,
        };
        if let Some(rows) = doc.composed.rows {
            return Some(format!(
                "{table} \u{b7} {} of {} rows",
                thousands(rows.selected),
                thousands(rows.total)
            ));
        }
        let coordinator = doc.live_coordinator()?;
        let at = (coordinator.serial(), coordinator.generation());
        let rows = match self.rows_drawn {
            Some((serial, generation, rows)) if (serial, generation) == at => rows,
            _ => {
                let rows = coordinator
                    .session()
                    .step_rows_count(mark, brightfield_engine::RowsAudience::Reader)
                    .ok();
                self.rows_drawn = Some((at.0, at.1, rows));
                rows
            }
        };
        Some(match rows {
            Some(rows) => format!("{table} \u{b7} {} rows", thousands(rows)),
            None => table,
        })
    }

    /// The Parameters section: the chart's live controls, under what the
    /// focused pane offers when no column is selected.
    fn parameters_section(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        if doc.selected_column().is_none() && self.inspected.get().is_none() {
            let subject = self.selection.get();
            let activated = render_selection(ui, subject.as_ref(), cx.mode);
            for verb in activated {
                cx.request_by_pointer(verb);
            }
            ui.add_space(spacing::SECTION_GAP);
        }
        self.sliders(doc, ui, cx);
    }

    /// The param sliders and the interval sliders.
    fn sliders(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // This is `ControlsPane::ui`, ported verbatim — see the module docs
        // for why it has to stay exactly this code.

        // The legend that used to sit above these controls is gone for good:
        // a hardcoded "Series A/B/C" swatch block duplicated the chart's own
        // legend and, being fixed at three series, mislabelled a single-series
        // bar chart. The one legend is [`crate::legend`]'s margin panel,
        // drawn by the chart pane from each chart's real series.
        //
        // The slider is two things depending on what the spec declared. A
        // spec with a slider-backed scalar param gets one slider **per
        // declared param**, labelled with the param's name, spanning the
        // widget's own range, and wired through the coordinator seam — a drag
        // is an `Interaction::SetParam`, a pushed value and a re-query rather
        // than a Rust-side filter. A spec with no declared params draws no
        // slider.
        // Whether any slider here is under the pointer's drag this frame,
        // which holds the region runs until it lets go.
        crate::inputs::sync_page_inputs(doc);
        let mut dragging = false;
        let params = doc.composed.params.clone();
        if doc.is_live() && !params.is_empty() {
            for control in params {
                ui.label(&control.name);
                let mut value = control.value;
                let mut slider = egui::Slider::new(&mut value, control.min..=control.max);
                if let Some(step) = control.step {
                    slider = slider.step_by(step);
                }
                let response = ui.add(slider);
                dragging |= response.dragged();
                if response.changed() && (value - control.value).abs() > f64::EPSILON {
                    doc.set_param(&control.name, value);
                }
            }
        }
        // The other slider: an interval slider writes a SELECTION, not a
        // param, so it dispatches an `Interaction::Select` carrying the same
        // structured interval clause a plot brush pushes — which is what puts
        // a sustained drag on the pre-aggregated path.
        //
        // Three things separate it from the param slider above. Its handle is
        // read out of the document's own drag state rather than re-seeded from
        // the composition, so under a drag it shows the POINTER's value and
        // not the last completed query's. It records rather than dispatches:
        // the pump below sends at most one value per slider per frame, newest
        // only. And it never touches the spec — no buffer, no file, no dirty
        // flag moves, because a selection is live state and not an edit.
        let intervals = doc.composed.intervals.clone();
        doc.interval_slider_rects.clear();
        if doc.is_live() && !intervals.is_empty() {
            for control in &intervals {
                ui.label(control.label.as_deref().unwrap_or(&control.selection));
                let mut value = doc.interval_drags.shown(control.key(), control.value);
                let mut slider = egui::Slider::new(&mut value, control.min..=control.max);
                if let Some(step) = control.step {
                    slider = slider.step_by(step);
                }
                let response = ui.add(slider);
                dragging |= response.dragged();
                doc.interval_slider_rects
                    .push((control.key().to_string(), response.rect));
                if response.changed() {
                    doc.note_interval_drag(control, value);
                }
            }
            if doc.pump_interval_drags(&intervals) > 0 || doc.interval_drags.any_pending() {
                // A drag that outran its queries has work left; keep frames
                // coming so the next one goes out without waiting on a
                // pointer event that may never arrive.
                ui.ctx().request_repaint();
            }
        }
        doc.set_input_dragging(dragging || doc.page_inputs.dragging);
        if crate::devtools::enabled() {
            ui.add_space(spacing::CONTROL_GAP);
            let sem = semantic(cx.mode.is_dark());
            ui.label(
                egui::RichText::new(format!(
                    "{}×{} logical",
                    doc.composed.width, doc.composed.height
                ))
                .monospace()
                .color(chrome::colour(sem.text.muted)),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The one inspector's sections
// ---------------------------------------------------------------------------

/// A section of the one inspector: a titled, collapsible part of the right
/// rail that describes one aspect of the selection.
///
/// The rail draws the sections [`sections_for`] gives, most specific first,
/// each with the design system's section header over its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Section {
    /// The operation a foot field or an operation form is asking.
    Operation,
    /// What the part of the chart that was clicked could become.
    Change,
    /// The selected column: what it is, its values, and what can be done
    /// with it.
    Column,
    /// The table a chart reads and the rows it draws.
    Reads,
    /// A chart's live controls: its sliders.
    Parameters,
    /// The parameters the Protocol declares, with a field for the value its
    /// next run is given ([`crate::run_params`]).
    RunParameters,
    /// The focused node's facts. Always last.
    Step,
}

impl Section {
    /// The section's title, as its header names it. The header draws it in
    /// capitals; the accessible name is this, as written.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Operation => "Operation",
            Self::Change => "Change",
            Self::Column => "Column",
            Self::Reads => "Reads",
            Self::Parameters => "Parameters",
            Self::RunParameters => "Run parameters",
            Self::Step => "Step",
        }
    }
}

/// What the window holds that decides which sections the inspector draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InspectorSelection {
    /// An operation is being asked: a foot field or an operation form is open.
    pub operation: bool,
    /// A part of the chart was clicked, or the key for changing it was pressed.
    pub change: bool,
    /// A column is selected, or a table a later step makes is on the canvas.
    pub column: bool,
    /// A chart document is open.
    pub chart: bool,
    /// The Protocol declares parameters, and this window may run it.
    pub run_parameters: bool,
}

/// The sections the inspector draws for `selection`, in the order they stack:
/// Operation, then Change, then the column's, then the chart's Reads and Parameters, then
/// the Protocol's Run parameters, then Step, which is always there and always last.
#[must_use]
pub fn sections_for(selection: &InspectorSelection) -> Vec<Section> {
    let mut sections = Vec::new();
    if selection.operation {
        sections.push(Section::Operation);
    }
    if selection.change {
        sections.push(Section::Change);
    }
    if selection.chart {
        if selection.column {
            sections.push(Section::Column);
        }
        sections.extend([Section::Reads, Section::Parameters]);
    }
    if selection.run_parameters {
        sections.push(Section::RunParameters);
    }
    sections.push(Section::Step);
    sections
}

/// Whether Step closes while `section` is open.
fn gives_way_to(section: Section) -> bool {
    !matches!(section, Section::RunParameters | Section::Step)
}

/// Whether each of `sections` is open, from what the reader set in `open`.
///
/// Every section is open until the reader closes it, except Step: it is open
/// only while no section above it is, so the focused node's facts give way to
/// whatever is more specific about the selection. Run parameters is about the
/// Protocol and not the selection, so it closes nothing.
#[must_use]
pub fn sections_open(
    sections: &[Section],
    open: &std::collections::BTreeMap<Section, bool>,
) -> Vec<(Section, bool)> {
    let set = |s: Section| open.get(&s).copied().unwrap_or(true);
    let above_open = sections.iter().any(|s| gives_way_to(*s) && set(*s));
    sections
        .iter()
        .map(|s| {
            let is_open = if *s == Section::Step {
                set(Section::Step) && !above_open
            } else {
                set(*s)
            };
            (*s, is_open)
        })
        .collect()
}

/// Flip `section`, as a click or Enter on its header does, given how the
/// sections stood when it was drawn.
///
/// Opening Step closes the sections above it, since Step is open only while
/// none of them is.
pub fn toggle_section(
    section: Section,
    drawn: &[(Section, bool)],
    open: &mut std::collections::BTreeMap<Section, bool>,
) {
    let was_open = drawn
        .iter()
        .find(|(s, _)| *s == section)
        .is_some_and(|(_, o)| *o);
    open.insert(section, !was_open);
    if section == Section::Step && !was_open {
        for (s, _) in drawn {
            if gives_way_to(*s) {
                open.insert(*s, false);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// A dispatchable verb (drawn on the real chart pane's toolbar) and one
    /// that is not: `toggle-presentation` is a real registry verb that
    /// `MeridianApp::apply`'s Charts branch has no arm for, so it is what an
    /// entry the rail must drop looks like.
    fn sample_entries() -> (ToolbarEntry, ToolbarEntry) {
        (
            ToolbarEntry::button(
                "clear-selection",
                "Clear selection",
                Verb::new("clear-selection"),
            ),
            ToolbarEntry::button(
                "toggle-presentation",
                "Present",
                Verb::new("toggle-presentation"),
            ),
        )
    }

    /// The filter's whole job: keep the verb the Charts view can run, drop
    /// the one it cannot — not the reverse, and not both or neither.
    #[test]
    fn dispatchable_keeps_only_verbs_the_charts_view_can_run() {
        let (keep, drop) = sample_entries();
        let filtered = dispatchable(&[keep.clone(), drop]);
        assert_eq!(
            filtered,
            vec![keep],
            "dispatchable() let an undispatchable verb through, or dropped a \
             real one — either way the inspector would draw a button that \
             lies about what it does"
        );
    }

    /// The rail draws the editor's save and the Protocol's, each under its own
    /// verb.
    #[test]
    fn dispatchable_keeps_each_save_under_its_own_verb() {
        let saves = [
            ToolbarEntry::button(
                "editor-save",
                "Save file",
                Verb::new(crate::window::SAVE_SPEC),
            ),
            ToolbarEntry::button(
                "protocol-save",
                "Save Protocol",
                Verb::new(crate::window::SAVE_PROTOCOL),
            ),
        ];
        assert_eq!(dispatchable(&saves), saves);
    }

    #[test]
    fn the_sections_stack_most_specific_first_with_step_last() {
        let all = InspectorSelection {
            operation: true,
            change: true,
            column: true,
            chart: true,
            run_parameters: true,
        };
        assert_eq!(
            sections_for(&all),
            [
                Section::Operation,
                Section::Change,
                Section::Column,
                Section::Reads,
                Section::Parameters,
                Section::RunParameters,
                Section::Step
            ]
        );
        assert_eq!(
            sections_for(&InspectorSelection {
                chart: true,
                ..Default::default()
            }),
            [Section::Reads, Section::Parameters, Section::Step]
        );
        assert_eq!(
            sections_for(&InspectorSelection::default()),
            [Section::Step]
        );
    }

    #[test]
    fn step_is_open_only_while_no_section_above_it_is() {
        let mut open = std::collections::BTreeMap::new();
        let sections = [Section::Parameters, Section::Step];
        let drawn = sections_open(&sections, &open);
        assert_eq!(drawn, [(Section::Parameters, true), (Section::Step, false)]);
        assert_eq!(
            sections_open(&[Section::Step], &open),
            [(Section::Step, true)]
        );

        // Opening Step closes the section above it.
        toggle_section(Section::Step, &drawn, &mut open);
        let drawn = sections_open(&sections, &open);
        assert_eq!(drawn, [(Section::Parameters, false), (Section::Step, true)]);

        // Opening the section above again folds Step away.
        toggle_section(Section::Parameters, &drawn, &mut open);
        assert_eq!(
            sections_open(&sections, &open),
            [(Section::Parameters, true), (Section::Step, false)]
        );
    }

    #[test]
    fn run_parameters_stay_open_beside_step() {
        let mut open = std::collections::BTreeMap::new();
        let sections = [Section::RunParameters, Section::Step];
        let drawn = sections_open(&sections, &open);
        assert_eq!(
            drawn,
            [(Section::RunParameters, true), (Section::Step, true)]
        );

        // Closing Step and opening it again leaves them open.
        toggle_section(Section::Step, &drawn, &mut open);
        let closed = sections_open(&sections, &open);
        assert_eq!(
            closed,
            [(Section::RunParameters, true), (Section::Step, false)]
        );
        toggle_section(Section::Step, &closed, &mut open);
        assert_eq!(sections_open(&sections, &open), drawn);
    }

    /// `dispatchable`'s promise is membership in `CHART_PALETTE_VERBS`, not
    /// the order that list happens to declare them in — the input's own
    /// declaration order survives the filter instead.
    #[test]
    fn dispatchable_preserves_declaration_order() {
        let (keep, _drop) = sample_entries();
        let reset = ToolbarEntry::button("reset-extent", "Reset view", Verb::new("reset-extent"));
        let filtered = dispatchable(&[reset.clone(), keep.clone()]);
        assert_eq!(filtered, vec![reset, keep]);
    }
}

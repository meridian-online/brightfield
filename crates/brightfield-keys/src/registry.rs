//! The command registry: every verb as data, the single source of truth
//! for the keymap-as-data vec, the palette corpus, and the help sheet.
//!
//! Framework-free by construction — no UI-framework type crosses this
//! boundary. A shell's keymap adapter turns a [`BindingSpec`] into its own
//! key-binding form and maps a `longname` to its action; nothing here knows
//! about the framework.

use crate::altitude::Altitude;
use crate::availability::{ColumnKind, Condition, Need, Requirement, Selected};

/// A framework-free keystroke descriptor. Carries NO framework types (the
/// standing framework-free rule): a shell adapter builds its own binding form
/// from this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingSpec {
    /// Space-separated keystrokes as plain data, e.g. `"p"`, `"cmd-e"`,
    /// `"g f"`.
    pub keystrokes: &'static str,
    /// The key-context this binding resolves in.
    pub context: BindingContext,
}

/// The key-context a binding resolves in. A shell adapter maps it to its own context
/// predicate: `Workspace` → `"BrightfieldWorkspace"`, `Editor` →
/// `"BrightfieldEditor"`, `Global` → `None` (fires regardless of focus).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingContext {
    /// Canvas-scoped: fires only while the canvas holds focus (bare verbs).
    Workspace,
    /// Editor-scoped: fires only while the YAML editor holds focus.
    Editor,
    /// Protocol-panel-scoped: fires only while the protocol asset-graph panel
    /// holds focus. A distinct context so the panel's topological
    /// `h`/`l`/`j`/`k` never collide with the chart grammar's nav bindings.
    Protocol,
    /// Shelf-scoped: fires only while a chart's shelf holds focus. A distinct
    /// context, as the Protocol panel's is, so the shelf's `h`/`l`/`m`/`x`/`y`/`c`
    /// (the cell or value beside, and a jump to a channel's cell) never collide
    /// with the chart grammar's axis-lock binding on `x`, or with the keys its
    /// reserved plot-focus, mark and colour verbs held.
    Shelf,
    /// Grid-scoped: fires only while the table's grid holds focus. A distinct
    /// context, as the shelf's is, so the grid's `h`/`j`/`k`/`l` and arrows
    /// (the cell beside the cursor) never collide with the chart grammar's
    /// pan bindings on the arrows.
    Grid,
    /// Versions-scoped: fires while the ledger's Versions panel holds focus. A
    /// distinct context, as the grid's is, so the panel's `j`/`k`, arrows,
    /// `Enter` and `Esc` (the cursor's row, the step back and the way back to
    /// now) are kept apart from the chart grammar's clear-selection binding on
    /// `Esc`
    /// (`the_versions_context_moves_the_cursor_steps_back_and_returns_to_now`).
    Versions,
    /// Browser-scoped: fires while the sources browser is open and none of its
    /// text fields holds the keys. A distinct context, as the grid's is, so the
    /// browser's yazi keys (`h` up a folder, `l` and `Enter` into it or add the
    /// file, `Space` to mark, `a` to add) never collide with the chart grammar's
    /// palette binding on `Space`
    /// (`the_browser_answers_its_yazi_keys_and_the_canvas_keeps_its_own`).
    Browser,
    /// Spine-pick-scoped: fires while the spine picks a table for an operation.
    /// A distinct context, as the Versions panel's is, so the pick's `j`/`k`,
    /// arrows, `Space`, `Enter` and `Esc` (the cursor's table, a table added to
    /// a list, the take and the way back to the grid) are kept apart from the
    /// Protocol panel's sibling focus, and from the Workspace's palette,
    /// dive-in and clear-selection on the same keys
    /// (`the_spine_pick_context_moves_adds_takes_and_backs_out`).
    SpinePick,
    /// Global (`context = None`): fires from any focus (palette twin, focus
    /// toggle, save/reload-from-anywhere).
    Global,
}

/// Recorded provenance for a bound key: the scores that DEFEND the key
/// choice, traced to `keymap-research.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scores {
    /// How often the verb is used (frequency tier, 1–5).
    pub frequency: u8,
    /// How well the key mnemonically fits the verb (1–5).
    pub mnemonic: u8,
    /// How well the key matches cross-tool convention (1–5).
    pub convention: u8,
    /// A short motor-cost / rationale note.
    pub motor_note: &'static str,
}

/// What a verb ultimately drives (mirrors the spec ontology's `drives` enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drives {
    /// A runtime engine effect (clear-selection, reload).
    RuntimeDispatch,
    /// Focus movement across the ComponentPath tree.
    Navigation,
    /// Presentation-mode toggle.
    Presentation,
    /// Palette / help meta-surfaces.
    PaletteMeta,
    /// A structural spec edit that writes the durable protocol document:
    /// set-channel, undo and the model's reshape verbs. NOT
    /// `g`-broadcast eligible (that is runtime-dispatch only, `scope::g_eligible`).
    SpecEdit,
    /// A deferred verb, shown but unbound.
    Reserved,
}

/// The command tier — the durability taxonomy, REQUIRED on every verb and
/// enforced from the first commit because it cannot be retrofitted.
///
/// Every verb declares which tier it is, and the split is about **durability**:
/// whether the verb writes the durable protocol document on disk. A **View**
/// command (navigation, folds, panes, palette/help) changes only what you look
/// at — it never touches the protocol. A **Data** command acts on an addressed
/// asset and writes the durable protocol document: it appends or amends a step
/// through arc's own write path, so a session's Data commands leave a protocol,
/// not a screen trace. The durable-write barrier this draws is load-bearing:
/// undo is a Data command precisely because it rewrites the durable document,
/// so it must never be misclassified as a mere view change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandTier {
    /// Changes only the view (nav / fold / pane / meta). Writes nothing durable.
    View,
    /// Acts on an addressed asset and writes the durable protocol document
    /// (append/amend a step through arc's write path).
    Data,
}

impl CommandTier {
    /// Whether commands at this tier write the durable protocol document — the
    /// durable-write barrier. `true` for [`CommandTier::Data`] and nothing
    /// else, so a View command can never be mistaken for one that writes.
    #[must_use]
    pub fn is_logged(self) -> bool {
        matches!(self, CommandTier::Data)
    }
}

/// Lifecycle status of a verb in this card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerbStatus {
    /// Wired: a live binding that a handler answers.
    Built,
    /// Unbound, and carried in the palette corpus with its reason, until the
    /// feature behind it is built.
    Reserved,
}

/// Why a reserved verb is not yet available — the named buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservedReason {
    /// Needs the durable spec-edit spine (the `ChartEdit` AST mutation API) to
    /// persist a structural change. Now an empty bucket: set-channel and undo
    /// are built, and the three mark verbs wait under `NeedsChartEditing`. The
    /// variant is kept for its `reason()` surface.
    NeedsCommandLog,
    /// `f` / `g f` / `t` / set-param — need a keyboard data-target: a way to
    /// name a predicate without a pointer-derived rectangle or point.
    NeedsKeyboardTarget,
    /// The pane toggles — need the one-app shell. A rail's show/hide verb is
    /// named by the item registry that declares the rail (every rail and tab
    /// must name one, because a pane a user can close and cannot reopen is a
    /// trap), but nothing can *perform* it until the workspace owns the window
    /// and its layout file. Declaring the verb here rather than inventing one
    /// at the call site is the point: the shell may not invent verbs, and a
    /// control with no registered command behind it is exactly how a palette
    /// and a keymap drift apart from what the UI offers.
    NeedsWorkspaceShell,
    /// The chart's mark verbs and its colour-scheme cycle — need a way to edit
    /// the chart from the keys. The shell answers none of them: the one chart
    /// edit it performs from the keys is the shelf's, reached by `set-channel`.
    NeedsChartEditing,
    /// The moves between a chart's plots (in, out, next, previous) — need a
    /// focus that sits on one plot. The shell keeps none.
    NeedsPlotFocus,
}

impl ReservedReason {
    /// A human-readable reason, surfaced in the palette flag and in a
    /// scope-resolver rejection.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            ReservedReason::NeedsCommandLog => "Needs command history, which is not built yet",
            ReservedReason::NeedsKeyboardTarget => {
                "Needs keyboard selection of data, which is not built yet"
            }
            ReservedReason::NeedsWorkspaceShell => {
                "Needs the workspace window, which is not built yet"
            }
            ReservedReason::NeedsChartEditing => {
                "Needs chart editing from the keyboard, which is not built yet"
            }
            ReservedReason::NeedsPlotFocus => {
                "Needs moving between charts from the keyboard, which is not built yet"
            }
        }
    }
}

/// One row of the command registry — the single verb-metadata record.
#[derive(Debug, Clone, PartialEq)]
pub struct VerbEntry {
    /// Stable kebab-case canonical name, e.g. `cycle-colour-scheme`.
    pub longname: &'static str,
    /// The command's name as a menu, the palette and a sentence write it:
    /// sentence case, the action in a few words, no trailing punctuation, and
    /// its own in the registry
    /// (`every_verb_has_a_unique_label_in_sentence_case`).
    pub label: &'static str,
    /// The inputs the command needs before it can act, in the order they are
    /// asked for, each with the sentence said when it is missing. Empty for a
    /// command that acts wherever its keys are held. Read by
    /// [`crate::availability::availability`].
    pub needs: &'static [Requirement],
    /// Framework-free keystroke descriptors; EMPTY for reserved (palette-only) verbs.
    pub binding_specs: Vec<BindingSpec>,
    /// The altitudes at which the verb is meaningful (`no mark in v1`). The SAME
    /// set governs bare-key resolution and palette candidacy.
    pub scope_applicability: Vec<Altitude>,
    /// What the verb drives.
    pub drives: Drives,
    /// The durability tier — REQUIRED on every verb. Governs whether the verb
    /// writes the durable protocol document, and, for `Data`, that it acts by
    /// dotted address (never a screen position). Enforced by [`registry`]'s
    /// construction, so a new verb cannot be added without a deliberate tier call.
    pub tier: CommandTier,
    /// Lifecycle status.
    pub status: VerbStatus,
    /// For reserved verbs: which bucket blocks it. `None` for active verbs.
    pub reserved_reason: Option<ReservedReason>,
    /// One-line description; part of the palette fuzzy corpus alongside the longname.
    pub help: &'static str,
    /// Provenance for a bound key. Present for every bound key; `None` for reserved.
    pub scores: Option<Scores>,
}

impl VerbEntry {
    /// Whether this verb has at least one live binding.
    #[must_use]
    pub fn is_bound(&self) -> bool {
        !self.binding_specs.is_empty()
    }

    /// Whether this verb is reserved (shown, unbound).
    #[must_use]
    pub fn is_reserved(&self) -> bool {
        matches!(self.status, VerbStatus::Reserved)
    }

    /// Whether the verb applies at `altitude`.
    #[must_use]
    pub fn applies_at(&self, altitude: Altitude) -> bool {
        self.scope_applicability.contains(&altitude)
    }

    /// The first bound keystroke, shown inline in the palette / help. `None` for reserved.
    #[must_use]
    pub fn primary_key(&self) -> Option<&'static str> {
        self.binding_specs.first().map(|b| b.keystrokes)
    }
}

// ---------------------------------------------------------------------------
// The v1 registry
// ---------------------------------------------------------------------------

const DASHBOARD_AND_VIEW: &[Altitude] = &[Altitude::Dashboard, Altitude::View];

// The needs the commands declare. A list shared by several commands is named
// once here, so the commands that share it say one sentence.

const A_PROTOCOL: Requirement = Requirement::of(Need::Selected(Selected::Protocol));
const A_CHART: Requirement = Requirement::of(Need::Selected(Selected::Chart));
const THE_SHELF: Requirement = Requirement::of(Need::Condition(Condition::ShelfDrawn));

const NEEDS_HOME: &[Requirement] = &[Requirement::new(
    Need::Selected(Selected::Protocol),
    "You are already on the Home screen.",
)];
const NEEDS_UNSAVED_WORK: &[Requirement] = &[
    Requirement::of(Need::Condition(Condition::UnsavedWork)),
    Requirement::of(Need::Condition(Condition::Trusted)),
];
const NEEDS_EDITOR_CHANGES: &[Requirement] =
    &[Requirement::of(Need::Condition(Condition::EditorChanges))];
const NEEDS_RUN: &[Requirement] = &[
    Requirement::of(Need::Condition(Condition::ProtocolToRun)),
    Requirement::of(Need::Condition(Condition::Trusted)),
    Requirement::new(
        Need::Condition(Condition::NotRunning),
        "The Protocol is running. Wait for the run to finish.",
    ),
    Requirement::of(Need::Condition(Condition::SecretsSupplied)),
];
const NEEDS_RENAME: &[Requirement] = &[
    A_PROTOCOL,
    Requirement::new(
        Need::Condition(Condition::TakesSources),
        "Only a Protocol made in Brightfield can be renamed. This one keeps the name it came with.",
    ),
];
const NEEDS_UNTRUST: &[Requirement] = &[
    A_PROTOCOL,
    Requirement::of(Need::Condition(Condition::ProtocolFolder)),
    Requirement::new(
        Need::Condition(Condition::Trusted),
        "This Protocol is not trusted.",
    ),
];
const NEEDS_PROTOCOL_FOLDER: &[Requirement] =
    &[Requirement::of(Need::Condition(Condition::ProtocolFolder))];
const NEEDS_FILE_TO_RELOAD: &[Requirement] =
    &[Requirement::of(Need::Condition(Condition::FileToReload))];
const NEEDS_PICTURE: &[Requirement] = &[Requirement::new(
    Need::Selected(Selected::Chart),
    "Open a chart to copy or export it as a picture.",
)];
const NEEDS_NODE_ROWS: &[Requirement] = &[Requirement::of(Need::Selected(Selected::NodeRows))];
const NEEDS_PROTOCOL: &[Requirement] = &[A_PROTOCOL];
const NEEDS_ROWS_TO_SHOW_STORED: &[Requirement] = &[Requirement::new(
    Need::Selected(Selected::Rows),
    "Stored values needs a table's rows. Open a table in the grid first.",
)];
const NEEDS_GRAPH: &[Requirement] = &[Requirement::of(Need::Selected(Selected::Graph))];
const NEEDS_GRAPH_DRAWN: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::Graph)),
    Requirement::of(Need::Condition(Condition::GraphFilterDrawn)),
];
const NEEDS_CHART: &[Requirement] = &[A_CHART];
const NEEDS_SELECTION: &[Requirement] = &[
    A_CHART,
    Requirement::of(Need::Condition(Condition::SelectionHeld)),
];
const NEEDS_BRUSH_TO_KEEP: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::Rows)),
    Requirement::of(Need::Condition(Condition::SelectionHeld)),
];
const NEEDS_SHELF: &[Requirement] = &[A_CHART, THE_SHELF];
const NEEDS_EDIT_TO_TAKE_BACK: &[Requirement] = &[
    A_CHART,
    Requirement::of(Need::Condition(Condition::EditToTakeBack)),
];
const NEEDS_ASSET: &[Requirement] = &[Requirement::of(Need::Selected(Selected::Asset))];
const NEEDS_STEP: &[Requirement] = &[Requirement::of(Need::Selected(Selected::Step))];
const NEEDS_TAKES_SOURCES: &[Requirement] = &[
    A_PROTOCOL,
    Requirement::of(Need::Condition(Condition::TakesSources)),
];
const NEEDS_TWO_SOURCES: &[Requirement] = &[Requirement::new(
    Need::Sources(2),
    "Organise joins needs two or more sources. Add another source first.",
)];
const NEEDS_COLUMN_FOR_SHELF: &[Requirement] = &[
    A_CHART,
    THE_SHELF,
    Requirement::of(Need::Column(ColumnKind::Any)),
];
// The foot row's fields act on a table's rows in the grid (pre-filling from
// the cursor's cell when one is on a cell, or opening the foot field ready for
// typing otherwise): a step's preview says how to load its table in its own
// words, and `where` is also unavailable while a recorded condition is held
// read-only alongside a pending `order by`.
const NEEDS_GRID_FILTER: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Condition(Condition::LoadedTable)),
    Requirement::of(Need::Condition(Condition::WhereEditable)),
];
const NEEDS_GRID_SORT: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Condition(Condition::LoadedTable)),
];
// The cell under the cursor, and the rows the grid shows, of a table or of a
// step's preview.
const NEEDS_GRID_CELL: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Selected(Selected::GridCell)),
];
const NEEDS_GRID_ROWS: &[Requirement] = &[Requirement::of(Need::Selected(Selected::GridRows))];
// A mark is kept against a saved table's row, in the Protocol's folder.
const NEEDS_MARK_ROW: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Selected(Selected::GridCell)),
    Requirement::of(Need::Condition(Condition::ProtocolFolder)),
    Requirement::of(Need::Condition(Condition::LoadedTable)),
];
const NEEDS_MARK_ROWS: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Condition(Condition::ProtocolFolder)),
    Requirement::of(Need::Condition(Condition::LoadedTable)),
];
const NEEDS_MARKED: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Condition(Condition::RowsMarked)),
];
// Recording a check step needs a Protocol of the analyst's own and a table's
// rows in the grid with no unrecorded view over them.
const NEEDS_CHECK: &[Requirement] = &[
    Requirement::of(Need::Condition(Condition::ProtocolSource)),
    Requirement::of(Need::Selected(Selected::GridRows)),
    Requirement::of(Need::Condition(Condition::ViewRecorded)),
];
const NEEDS_MODEL: &[Requirement] = &[Requirement::of(Need::Selected(Selected::Model))];
// The ribbon is drawn only over an open Protocol: the front door has none.
const NEEDS_RIBBON: &[Requirement] = &[A_PROTOCOL];
// Quick open lists the Protocol's tables: the front door has none.
const NEEDS_QUICK_OPEN: &[Requirement] = &[A_PROTOCOL];
// The place verbs walk and close a list the reader can see, so they wait while
// the panel tiles hold the canvas and the list is not drawn. Over the model
// they walk the model's own list.
const NEEDS_PLACES: &[Requirement] = &[
    A_PROTOCOL,
    Requirement::of(Need::Condition(Condition::PlacesShown)),
];
const NEEDS_MODEL_TABLE: &[Requirement] = &[Requirement::of(Need::Selected(Selected::ModelTable))];
const NEEDS_MODEL_TWO_TABLES: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::Model)),
    Requirement::of(Need::Condition(Condition::TwoModelTables)),
];
const NEEDS_MODEL_JOIN: &[Requirement] = &[Requirement::of(Need::Selected(Selected::ModelJoin))];
// The node's activities. Grid and Chart look at a table or view; Relate is the
// model's, and a model relates two sources or more. A node other than the held
// table has its rows read from a run of the Protocol's folder, which a data
// file opened and not yet saved does not have.
const NEEDS_GRID: &[Requirement] = &[
    Requirement::new(
        Need::Selected(Selected::NodeRows),
        "Grid needs a table or view. Select one in the sidebar first.",
    ),
    Requirement::new(
        Need::Condition(Condition::RowsReachable),
        "Save the Protocol to view rows for this step.",
    ),
];
const NEEDS_CHART_ACTIVITY: &[Requirement] = &[
    Requirement::new(
        Need::Selected(Selected::NodeRows),
        "Chart needs a table or view. Select one in the sidebar first.",
    ),
    Requirement::new(
        Need::Condition(Condition::RowsReachable),
        "Save the Protocol to chart this step.",
    ),
    // The model holds rows of its own and shows the one chart held over them;
    // panel tiles grey Chart on the gallery or an open panel, and return to
    // the panel when the canvas holds a standalone Grid or a Graph with a
    // table selected.
    Requirement::new(
        Need::Condition(Condition::ChartOpens),
        "Chart needs one of the Protocol's own tables. The model and the Protocol gallery open no other chart.",
    ),
];
// A new chart starts over the rows of the node in focus, as Chart does.
const NEEDS_NEW_CHART: &[Requirement] = &[
    Requirement::new(
        Need::Selected(Selected::NodeRows),
        "New chart needs a table or view. Select one in the sidebar first.",
    ),
    Requirement::new(
        Need::Condition(Condition::RowsReachable),
        "Save the Protocol to chart this step.",
    ),
    // A draft is drawn over a Protocol's own table, which neither the model
    // nor the panel tiles hold.
    Requirement::new(
        Need::Condition(Condition::DraftOpens),
        "New chart needs one of the Protocol's own tables. The model and the Protocol gallery start no new chart.",
    ),
];
// A chart is renamed by its file's name, or a draft's by the name its Save
// takes: the table's own generated dashboard is named for the table.
const NEEDS_RENAME_CHART: &[Requirement] = &[Requirement::new(
    Need::Condition(Condition::ChartToRename),
    "Rename chart needs a new or saved chart. Open one first.",
)];
// A dashboard names a chart by its file in `charts/`, so only a saved chart
// can be added to one: a draft has no name a dashboard could read yet.
const NEEDS_ADD_TO_DASHBOARD: &[Requirement] = &[Requirement::new(
    Need::Condition(Condition::ChartToPlace),
    "Add to dashboard needs a saved chart. Save this chart, or open a saved one.",
)];
// Split pairs a chart with the rows it reads, so it waits while the canvas
// holds nothing a second pane could show: the graph, the model, the panels, or
// a table no chart reads.
const NEEDS_SPLIT: &[Requirement] = &[
    A_PROTOCOL,
    Requirement::of(Need::Condition(Condition::CanvasSplits)),
];
const NEEDS_RELATE: &[Requirement] = &[Requirement::new(
    Need::Sources(2),
    "Relate needs two sources. Add another source first.",
)];
const NEEDS_SAVE_ROWS_CSV: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::NodeRows)),
    Requirement::of(Need::Condition(Condition::Trusted)),
    Requirement::of(Need::Condition(Condition::NodeRun)),
];
const NEEDS_SAVE_ROWS_EXCEL: &[Requirement] = &[
    Requirement::of(Need::Selected(Selected::NodeRows)),
    Requirement::of(Need::Condition(Condition::Trusted)),
    Requirement::of(Need::Condition(Condition::NodeRun)),
    Requirement::of(Need::Condition(Condition::RowsFitASheet)),
];
const NEEDS_EXPORT_REPORT_PDF: &[Requirement] =
    &[Requirement::of(Need::Condition(Condition::ReportToExport))];
const NEEDS_RUN_TESTS: &[Requirement] =
    &[Requirement::of(Need::Condition(Condition::ProtocolTests))];
const NEEDS_STEP_BACK: &[Requirement] =
    &[Requirement::of(Need::Condition(Condition::ExploratoryMove))];

/// Build the v1 command registry: each verb, built or reserved, as data.
///
/// This is the sole verb-metadata input to [`keymap_bindings`], [`palette_corpus`],
/// and [`help_sheet`].
#[must_use]
pub fn registry() -> Vec<VerbEntry> {
    use Altitude::{Browser, Dashboard, Model, Protocol, View};
    use BindingContext::{Editor, Global, Workspace};
    use Drives as D;

    let ws = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: Workspace,
    };
    let global = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: Global,
    };
    let editor = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: Editor,
    };
    let proto = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: BindingContext::Protocol,
    };
    let shelf = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: BindingContext::Shelf,
    };
    let grid = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: BindingContext::Grid,
    };
    let versions = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: BindingContext::Versions,
    };
    let browser = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: BindingContext::Browser,
    };
    let pick = |k: &'static str| BindingSpec {
        keystrokes: k,
        context: BindingContext::SpinePick,
    };

    let mut verbs = vec![
        // ---- navigation ----
        // The four moves between a chart's plots are reserved: the shell keeps
        // no focused plot for them to move.
        VerbEntry {
            longname: "dive-in",
            label: "Dive in",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsPlotFocus),
            help: "Dive into the focused container (stops at a view)",
            scores: None,
        },
        VerbEntry {
            longname: "pop-out",
            label: "Pop out",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsPlotFocus),
            help: "Pop focus out to the parent",
            scores: None,
        },
        VerbEntry {
            longname: "focus-next-sibling",
            label: "Next plot",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsPlotFocus),
            help: "Move focus to the next sibling view",
            scores: None,
        },
        VerbEntry {
            longname: "focus-prev-sibling",
            label: "Previous plot",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsPlotFocus),
            help: "Move focus to the previous sibling view",
            scores: None,
        },
        VerbEntry {
            longname: "toggle-focus",
            label: "Switch between canvas and editor",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsWorkspaceShell),
            help: "Toggle focus between the canvas and the editor",
            scores: None,
        },
        VerbEntry {
            longname: "focus-jump",
            label: "Find step or table",
            needs: NEEDS_GRAPH_DRAWN,
            tier: CommandTier::View,
            binding_specs: vec![ws("/")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Focus the Protocol search and filter input",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "/ = search/filter (vim, less)" }),
        },
        // ---- palette + help ----
        VerbEntry {
            longname: "open-palette",
            label: "Command palette",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![ws("space"), global("cmd-shift-p")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the command palette to find a verb by meaning",
            scores: Some(Scores { frequency: 5, mnemonic: 5, convention: 5, motor_note: "space = palette (helix, which-key); cmd-shift-p global twin (VS Code)" }),
        },
        VerbEntry {
            longname: "open-help",
            label: "Keys",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![ws("?")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the Keys sheet, with every keyboard shortcut",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 5, motor_note: "? = help (near-universal convention)" }),
        },
        // ---- runtime verbs ----
        VerbEntry {
            longname: "clear-selection",
            label: "Clear selection",
            needs: NEEDS_SELECTION,
            tier: CommandTier::View,
            binding_specs: vec![ws("escape")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Clear the focused view's selection",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "esc = cancel/clear (universal); terminal rung of the Esc ladder" }),
        },
        VerbEntry {
            longname: "keep-selection-as-filter",
            label: "Keep as a step",
            needs: NEEDS_BRUSH_TO_KEEP,
            tier: CommandTier::View,
            binding_specs: vec![ws("shift-w"), grid("shift-w")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Keep the brushed condition as the grid's where filter so Save records it as a filter-rows step",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 3, motor_note: "shift-w = promote the current brushed selection into the grid's where filter (pairs with w for where)" }),
        },
        // ---- navigating the frame: pan, zoom, axis lock, reset ----
        VerbEntry {
            longname: "pan-left",
            label: "Pan left",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("left")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Pan the focused plot left",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "arrow keys = pan (every map and canvas); free of the hjkl focus grammar" }),
        },
        VerbEntry {
            longname: "pan-right",
            label: "Pan right",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("right")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Pan the focused plot right",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "arrow keys = pan (every map and canvas); free of the hjkl focus grammar" }),
        },
        VerbEntry {
            longname: "pan-up",
            label: "Pan up",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("up")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Pan the focused plot up",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "arrow keys = pan (every map and canvas); free of the hjkl focus grammar" }),
        },
        VerbEntry {
            longname: "pan-down",
            label: "Pan down",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("down")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Pan the focused plot down",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "arrow keys = pan (every map and canvas); free of the hjkl focus grammar" }),
        },
        VerbEntry {
            longname: "zoom-in",
            label: "Zoom in",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("=")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Zoom the focused plot in",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "= is the unshifted + (browsers, maps, editors); no shift reach for the common direction" }),
        },
        VerbEntry {
            longname: "zoom-out",
            label: "Zoom out",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("-")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Zoom the focused plot out",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "- = zoom out, the universal twin of +; adjacent to = on every layout" }),
        },
        VerbEntry {
            longname: "cycle-axis-lock",
            label: "Cycle axis lock",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("x")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Cycle which axes pan and zoom move",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 3, motor_note: "x = axis (mnemonic); a view-scoped mode toggle, free of the shipped chart grammar" }),
        },
        VerbEntry {
            longname: "reset-extent",
            label: "Full extent",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: vec![ws("0")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Return every plot to its full extent",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "0 = reset zoom (browsers cmd-0, maps); bare here because the chart owns the digit row" }),
        },
        VerbEntry {
            longname: "reload-spec",
            label: "Reload spec",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsWorkspaceShell),
            help: "Reload the spec from disk (guards unsaved editor edits)",
            scores: None,
        },
        VerbEntry {
            longname: "reload-data",
            label: "Reload data",
            needs: NEEDS_FILE_TO_RELOAD,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-r")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Copy the open data file into the table again and recompose (picks up an edit on disk)",
            scores: Some(Scores { frequency: 1, mnemonic: 4, convention: 5, motor_note: "cmd-shift-r = hard reload (browser convention); distinct chord from cmd-r's spec reload, since this re-reads the DATA file rather than the YAML" }),
        },
        VerbEntry {
            longname: "open-home",
            label: "Home",
            needs: NEEDS_HOME,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-h")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Return to the front door (keeps your place under Continue)",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "cmd-shift-h = home; free of the editor chord set" }),
        },
        // The open picker, the door's Open button as a chord. Global, so it reaches from any pane
        // and from a focused text field, as Cmd+O does in every Mac app; no text field reads it.
        VerbEntry {
            longname: "open",
            label: "Open",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-o")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open a data file, folder or Protocol",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 5, motor_note: "cmd-o = open (universal Mac convention); free of the editor chord set" }),
        },
        // New Protocol, the door's button as a chord: it asks where, then makes an empty
        // Protocol there. Global, as Cmd+N is in every Mac app; no text field reads it. Making a
        // Protocol is kept at once and writes no step, so View, as open is.
        VerbEntry {
            longname: "new-protocol",
            label: "New Protocol",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-n")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Make a new, empty Protocol, choosing where it goes",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 5, motor_note: "cmd-n = new (universal Mac convention); global, asks where first" }),
        },
        // Preferences, where the Protocols folder is chosen. Global, as Cmd+, is in every Mac app;
        // no text field reads it. It writes no step, so View, as open is.
        VerbEntry {
            longname: "open-preferences",
            label: "Preferences",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-,")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open Preferences, where the Protocols folder is chosen",
            scores: Some(Scores { frequency: 1, mnemonic: 3, convention: 5, motor_note: "cmd-, = preferences (universal Mac convention); global" }),
        },
        // Downloaded assets: manage machine-level operator packs, cached datasets and runtime
        // artefacts. Unbound; reached from the command palettes, Preferences and the app menu.
        VerbEntry {
            longname: "open-downloaded-assets",
            label: "Downloaded assets",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Manage downloaded assets: operator packs, cached datasets and runtime artefacts",
            scores: None,
        },
        // Credentials: manage saved Keychain secrets and explicit per-Protocol bindings. Unbound;
        // reached from the command palettes, Preferences and the app menu.
        VerbEntry {
            longname: "open-credentials",
            label: "Credentials",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Manage saved secrets and per-Protocol credential bindings",
            scores: None,
        },
        // Quit, asking the close question first over a draft. Global, as Cmd+Q is in every Mac
        // app. On the Mac the app menu's Quit item takes the chord before the window does and
        // reaches the window's same handler; the binding is the route where no menu takes it.
        VerbEntry {
            longname: "quit",
            label: "Quit Brightfield",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-q")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Quit Brightfield, asking first about anything not saved",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 5, motor_note: "cmd-q = quit (universal Mac convention); global, asks the close question over a draft" }),
        },
        // ---- presentation + save: sourced here so the registry is the
        //      single binding source. Presentation is reserved until the
        //      workspace shell can perform it. ----
        VerbEntry {
            longname: "toggle-presentation",
            label: "Presentation mode",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsWorkspaceShell),
            help: "Toggle presentation mode (hide authoring chrome)",
            scores: None,
        },
        // The YAML editor's save: its text to its file, and nothing else, from wherever it is
        // chosen. The Protocol's save is save-protocol, below.
        VerbEntry {
            longname: "save-spec",
            label: "Save editor changes",
            needs: NEEDS_EDITOR_CHANGES,
            tier: CommandTier::View,
            binding_specs: vec![editor("cmd-s")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Save the YAML editor's text to its file",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 5, motor_note: "cmd-s = save (universal; shipped, editor-scoped)" }),
        },
        // The window's Save, on the same chord everywhere else. The editor's `save-spec` layers
        // over it while the YAML editor holds the keys, and raises this after saving its buffer,
        // so one press saves both there. Global, so it reaches from any pane and from a text
        // field that does not read the chord, as Cmd+S does in every Mac app.
        VerbEntry {
            longname: "save-protocol",
            label: "Save",
            needs: NEEDS_UNSAVED_WORK,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-s")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Save the Protocol: record its draft steps and write its chart",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 5, motor_note: "cmd-s = save (universal Mac convention); global, with the editor's save-spec layered over it while the editor holds the keys" }),
        },
        // Rename the open Protocol, its folder and its name together: the title band's name
        // field, opened from the keyboard. F2 is rename in the Finder's neighbours (Windows
        // Explorer, VS Code and most file managers); cmd-r, the other candidate, is reload-spec.
        // Global, so it reaches from any pane; no text field reads a function key. A rename is
        // kept at once and writes no step, so View, as save-protocol is.
        VerbEntry {
            longname: "rename-protocol",
            label: "Rename",
            needs: NEEDS_RENAME,
            tier: CommandTier::View,
            binding_specs: vec![global("f2")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Rename the Protocol and its folder",
            scores: Some(Scores { frequency: 1, mnemonic: 2, convention: 4, motor_note: "f2 = rename (Windows Explorer, VS Code, file managers); cmd-r is taken by reload-spec" }),
        },
        // Stop trusting the open Protocol: its own trust record goes, and it opens again
        // restricted, as Trust on the restricted band opens it again trusted. Every Protocol
        // Brightfield makes is trusted, so Preferences does not list them; this verb is where a
        // Protocol's own trust is taken away. Rare and undone by the band's Trust, so a chord no
        // finger lands on by accident: cmd-shift-u, u for untrust. Global, as rename-protocol is.
        VerbEntry {
            longname: "untrust-protocol",
            label: "Stop trusting",
            needs: NEEDS_UNTRUST,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-u")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Stop trusting this Protocol, so it opens restricted until it is trusted again",
            scores: Some(Scores { frequency: 1, mnemonic: 3, convention: 2, motor_note: "cmd-shift-u = untrust; no convention to follow, so a three-key chord nobody presses by accident" }),
        },
        // The run: the verb behind the ledger strip's Run control. It writes
        // the Protocol as save-protocol does and asks `arc` to run it, and what it
        // leaves is `arc`'s run record rather than a change to the document —
        // so View, beside save-protocol, not Data. Global, so it reaches from the
        // canvas as well as from the strip.
        VerbEntry {
            longname: "run-protocol",
            label: "Run",
            needs: NEEDS_RUN,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-enter")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Run the Protocol",
            scores: Some(Scores { frequency: 3, mnemonic: 3, convention: 5, motor_note: "cmd-enter = run (notebook cells, SQL consoles); cmd-r is taken by reload-spec" }),
        },
        VerbEntry {
            longname: "run-protocol-tests",
            label: "Run tests",
            needs: NEEDS_RUN_TESTS,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Run the Protocol's tests in tests.yaml against their fixtures",
            scores: None,
        },
        // The picture: the chart under the pointer handed over as a PNG, on the
        // clipboard or in a file. It writes nothing of the Protocol, so View.
        // Global, as run-protocol is, so a chord reaches it from any pane.
        VerbEntry {
            longname: "copy-chart-picture",
            label: "Copy chart as picture",
            needs: NEEDS_PICTURE,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-c")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Copy the chart under the pointer to the clipboard as a picture",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 4, motor_note: "cmd-shift-c = copy as PNG (Figma); cmd-c stays the text fields'" }),
        },
        VerbEntry {
            longname: "export-chart-picture",
            label: "Export chart as picture",
            needs: NEEDS_PICTURE,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-e")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Export the chart under the pointer as a PNG picture",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 4, motor_note: "cmd-shift-e = export (Figma); cmd-e is taken by toggle-focus" }),
        },
        // The Share menu: below the Share button beside Run, it lists what the
        // selected chart or table hands over and then the Protocol's own
        // rows. It writes nothing itself, so View; Global, as run-protocol
        // is, so the chord opens it from any pane.
        VerbEntry {
            longname: "share",
            label: "Share",
            needs: NEEDS_PROTOCOL,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-s")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the Share menu for what is selected and the Protocol",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 2, motor_note: "cmd-alt-s = share; cmd-s is save-protocol's and cmd-shift-s stays the platform's Save As" }),
        },
        // The rows of the focused table or view, saved from the last run's
        // database as an Excel workbook or CSV. Unbound; reached from the
        // command palettes.
        VerbEntry {
            longname: "save-rows-excel",
            label: "Save as Excel",
            needs: NEEDS_SAVE_ROWS_EXCEL,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Save the selected table's rows from the last run as an Excel workbook",
            scores: None,
        },
        VerbEntry {
            longname: "save-rows-csv",
            label: "Save as CSV",
            needs: NEEDS_SAVE_ROWS_CSV,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Save the selected table's rows from the last run as a CSV file",
            scores: None,
        },
        VerbEntry {
            longname: "share-protocol",
            label: "Save a copy to share",
            needs: NEEDS_PROTOCOL,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Save the Protocol as a zip archive to share on another Mac",
            scores: None,
        },
        VerbEntry {
            longname: "export-report-pdf",
            label: "Export report as PDF",
            needs: NEEDS_EXPORT_REPORT_PDF,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Export the Protocol's bound report as a PDF document",
            scores: None,
        },
        // Early-access door commands: each opens meridian.online's early-access
        // page in the browser tagged with what the analyst asked for.
        // Brightfield sends nothing itself and writes nothing of the Protocol,
        // so View with no key binding. The two Protocol-level commands also
        // apply at Protocol so the graph palette reaches them.
        VerbEntry {
            longname: "early-access-publish",
            label: "Keep it published",
            needs: NEEDS_CHART,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the early-access page for keeping a chart published",
            scores: None,
        },
        VerbEntry {
            longname: "early-access-schedule",
            label: "Send it on a schedule",
            needs: NEEDS_NODE_ROWS,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the early-access page for sending rows on a schedule",
            scores: None,
        },
        VerbEntry {
            longname: "early-access-collaborate",
            label: "Hosted protocols",
            needs: NEEDS_PROTOCOL,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the early-access page for hosted Protocols",
            scores: None,
        },
        VerbEntry {
            longname: "early-access-dataset",
            label: "Managed datasets",
            needs: NEEDS_PROTOCOL,
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the early-access page for managed datasets",
            scores: None,
        },
        // ---- colour preview: transient, view-scoped, and reserved until the
        //      chart can be edited from the keys ----
        VerbEntry {
            longname: "cycle-colour-scheme",
            label: "Cycle colour scheme",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![View],
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsChartEditing),
            help: "Cycle the focused view's sequential colour scheme (transient preview)",
            scores: None,
        },
        // ---- reserved: needs a keyboard data-target (f / g f / t / set-param) ----
        reserved("filter-view", "Filter view", vec![View], ReservedReason::NeedsKeyboardTarget, "Filter to the focused view's selection"),
        reserved("cross-filter-all", "Cross-filter all", vec![Dashboard], ReservedReason::NeedsKeyboardTarget, "Broadcast a cross-filter to every view"),
        reserved("toggle-point-select", "Point select", vec![View], ReservedReason::NeedsKeyboardTarget, "Toggle a point selection"),
        reserved("set-param", "Set parameter", DASHBOARD_AND_VIEW.to_vec(), ReservedReason::NeedsKeyboardTarget, "Set a parameter's value"),
        // ---- durable structural edits: set-channel at View, undo at
        //      Dashboard+View, both built. The mark verbs (change, add, remove)
        //      are reserved until the chart can be edited from the keys. All
        //      Data-tier: each writes the durable protocol document. ----
        VerbEntry {
            longname: "change-mark-type",
            label: "Change mark type",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: Vec::new(),
            scope_applicability: vec![View],
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsChartEditing),
            help: "Change the focused view's mark type (dot -> bar), applied live",
            scores: None,
        },
        VerbEntry {
            longname: "add-mark",
            label: "Add mark",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: Vec::new(),
            scope_applicability: vec![View],
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsChartEditing),
            help: "Add a mark to the focused view (prompts for a kind), applied live",
            scores: None,
        },
        VerbEntry {
            longname: "set-channel",
            label: "Go to shelf",
            needs: NEEDS_SHELF,
            tier: CommandTier::Data,
            binding_specs: vec![ws("e")],
            scope_applicability: vec![View],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the focused view's shelf and put a column on a channel, applied live",
            scores: Some(Scores { frequency: 3, mnemonic: 3, convention: 3, motor_note: "e = encode/edit-channel; opens the shelf, whose cells pick the channel and whose list picks the column" }),
        },
        VerbEntry {
            longname: "change-chart",
            label: "Change chart",
            needs: NEEDS_SHELF,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-e")],
            scope_applicability: vec![View],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "List what each part of the chart could become, each with a picture, and search everything that can be changed",
            scores: Some(Scores { frequency: 4, mnemonic: 3, convention: 2, motor_note: "shift-e = the wider edit beside e, which goes to the shelf" }),
        },
        VerbEntry {
            longname: "remove-mark",
            label: "Remove mark",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: Vec::new(),
            scope_applicability: vec![View],
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsChartEditing),
            help: "Remove the focused view's primary mark, applied live",
            scores: None,
        },
        VerbEntry {
            // Data-tier: undo rewrites the durable protocol document (it pops the
            // spec-edit stack back over durable writes), so it sits on the
            // durable side of the barrier. Tagging it View would let it be
            // mistaken for a mere view change and cross a durable-write barrier —
            // exactly the misclassification the tier taxonomy exists to prevent.
            longname: "undo",
            label: "Undo",
            needs: NEEDS_EDIT_TO_TAKE_BACK,
            tier: CommandTier::Data,
            binding_specs: vec![ws("u"), shelf("u"), shelf("cmd-z")],
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Undo the last uncommitted edit (cannot cross a commit)",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 5, motor_note: "u = undo (vim); snapshot-stack pop, stops at a commit barrier; in the shelf u works from any state and cmd-z from the query, where a letter is typed" }),
        },
        VerbEntry {
            longname: "step-back",
            label: "Step back",
            needs: NEEDS_STEP_BACK,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-z")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Peel off the last uncommitted exploratory move without changing the saved Protocol",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 4, motor_note: "cmd-alt-z = step back over uncommitted exploratory moves (filters, sorts, kept steps, chart tweaks) without stealing cmd-z from text fields or the shelf" }),
        },
        // ---- protocol altitude: the asset-graph grammar. All the
        //      motion/fold/drill verbs are View-tier (never logged); the object
        //      verb that names an asset is Data-tier (logged by dotted address). ----
        VerbEntry {
            longname: "protocol-producer",
            label: "Go to producer",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("h")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Vim h (left): the producer when the flow runs left-to-right, else the sibling to the left, resolved by the drawn layout",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "h = left; producer along a horizontal flow, sibling-left across a vertical one — follows the rendered axis" }),
        },
        VerbEntry {
            longname: "protocol-consumer",
            label: "Go to consumer",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("l")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Vim l (right): the consumer when the flow runs left-to-right, else the sibling to the right, resolved by the drawn layout",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "l = right; consumer along a horizontal flow, sibling-right across a vertical one — follows the rendered axis" }),
        },
        VerbEntry {
            longname: "protocol-sibling-next",
            label: "Next sibling",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("j")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Vim j (down): the consumer when the flow runs top-to-bottom, else the next sibling below, resolved by the drawn layout",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "j = down; consumer along a vertical flow, next sibling across a horizontal one — nearest in the pressed direction" }),
        },
        VerbEntry {
            longname: "protocol-sibling-prev",
            label: "Previous sibling",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("k")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Vim k (up): the producer when the flow runs top-to-bottom, else the previous sibling above, resolved by the drawn layout",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "k = up; producer along a vertical flow, previous sibling across a horizontal one — nearest in the pressed direction" }),
        },
        VerbEntry {
            longname: "toggle-fold",
            label: "Fold or unfold",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("z a")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Fold or unfold the focused stage, group, parameterised family, plumbing drawer, or SQL step CTEs",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "za = toggle fold (vim fold family); one verb resolved by what the cursor is on; a fold is a view change, never logged" }),
        },
        VerbEntry {
            longname: "protocol-drill-in",
            label: "Expand or open",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("enter")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Expand the focused folded tile or open the focused table or report",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "enter = expand focused tile or open table/report view" }),
        },
        VerbEntry {
            longname: "protocol-drill-out",
            label: "Unwind focus",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![proto("escape")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Unwind search focus, then graph filters or lineage focus, then the steps sheet, then the choice the graph is drawn round",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "esc = unwind one level (Esc ladder): search -> filters/lineage -> steps sheet -> the graph's choice" }),
        },
        VerbEntry {
            longname: "open-steps-sheet",
            label: "Steps sheet",
            needs: NEEDS_GRAPH,
            tier: CommandTier::View,
            binding_specs: vec![proto("shift-s")],
            scope_applicability: vec![Protocol],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the S steps sheet: the flat step list as a grid",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "S = steps sheet (VisiData sheet family); answers 'where is my step list'" }),
        },
        VerbEntry {
            longname: "fit-graph",
            label: "Fit graph",
            needs: NEEDS_GRAPH_DRAWN,
            tier: CommandTier::View,
            binding_specs: vec![proto("f")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the whole graph in the canvas, or go back to full size",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "f = fit, and frame in 3D and node editors; left-hand home row, and the chart keeps = - 0 for its own zoom" }),
        },
        VerbEntry {
            longname: "flip-flow",
            label: "Flip graph flow",
            needs: NEEDS_GRAPH_DRAWN,
            tier: CommandTier::View,
            binding_specs: vec![proto("t")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Lay the graph out top to bottom, or left to right",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 3, motor_note: "t = transpose; left-hand top row, and the shelf keeps its own t for the label cell" }),
        },
        VerbEntry {
            longname: "yank-address",
            label: "Copy address",
            needs: NEEDS_ASSET,
            tier: CommandTier::Data,
            binding_specs: vec![proto("y")],
            scope_applicability: vec![Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Yank the focused asset's dotted address to the clipboard",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "y = yank (vim); a Data verb — logged by longname + dotted address" }),
        },
        // Remove the step that makes the selected asset, or put back one removed. A removal is a
        // draft until Save, as every step edit is, and Save writes it into `arcform.yaml`, so Data.
        // The window decides whether it may go: a load or a step later steps read is refused.
        VerbEntry {
            longname: "remove-step",
            label: "Remove step",
            needs: NEEDS_STEP,
            tier: CommandTier::Data,
            binding_specs: vec![proto("d d")],
            scope_applicability: vec![Protocol],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Remove the step that makes the selected asset, or put back one removed; kept as a draft until Save",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 5, motor_note: "d d = delete the line (vim); doubled so a stray d removes nothing; d d again puts the step back" }),
        },
        VerbEntry {
            longname: "pick-step",
            label: "Pick step",
            needs: NEEDS_ASSET,
            tier: CommandTier::View,
            binding_specs: vec![proto("s")],
            scope_applicability: vec![Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Pick the selected asset's step",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "s = step (mnemonic); left-hand home row, Protocol-only so it does not collide with Grid split-column" }),
        },
        // Open the sources browser over the Protocol, on its first source. Opening it writes
        // nothing, so View; the add the browser then makes is its own Data verb. It is how
        // `read-file` is made, so it applies over a grid or a chart as well, where the chart
        // palette lists it with the other operations.
        VerbEntry {
            longname: "open-sources-browser",
            label: "Add sources",
            needs: NEEDS_TAKES_SOURCES,
            tier: CommandTier::View,
            binding_specs: vec![proto("shift-a")],
            scope_applicability: vec![Protocol, View],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the sources browser to add files, folders and databases to the Protocol",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "A = add sources (vim A appends); the browser's bare a adds what is highlighted, so the shift opens the sheet the a works in" }),
        },
        // Read a table from the clipboard and show it before it is added. The
        // sheet's Add writes the file and the source, as the sources browser's
        // does; opening it writes nothing, so View. Global: a paste is asked
        // for wherever the explorer comes back from the copy.
        VerbEntry {
            longname: "paste-table",
            label: "Paste a table",
            needs: NEEDS_TAKES_SOURCES,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-v")],
            scope_applicability: vec![Protocol, View],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Read a table from the clipboard, check it, and add it to the Protocol as a file of its own",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 5, motor_note: "cmd-v = paste (universal); a text field with the keyboard keeps it" }),
        },
        // Organise the Protocol's joins: a sheet over the model's joins, where the analyst
        // ticks the ones to keep and unticks the ones to drop. Opening it writes nothing,
        // so View; the Keep and Drop it applies are the model's own edits.
        VerbEntry {
            longname: "organise-joins",
            label: "Organise joins",
            needs: NEEDS_TWO_SOURCES,
            tier: CommandTier::View,
            binding_specs: vec![proto("o")],
            scope_applicability: vec![Protocol],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Organise the Protocol's joins: tick the ones to keep and untick the ones to drop",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 3, motor_note: "o = organise; the grid's o sorts in its own context, so the Protocol's o never meets it" }),
        },
        // ---- put the selected column on a channel. `z` opens a chord beside
        //      `z a`, answered in the Protocol context while the Outline holds
        //      the keys. Each acts on the column selected in the Columns tab or
        //      on the dashboard, and does nothing once a spine row is selected;
        //      a column has nothing to fold, so `z a` is left as it is.
        //      Data-tier: each sets a channel, as `set-channel` does. ----
        VerbEntry {
            longname: "put-column-on-x",
            label: "Put column on x",
            needs: NEEDS_COLUMN_FOR_SHELF,
            tier: CommandTier::Data,
            binding_specs: vec![proto("z x")],
            scope_applicability: vec![Protocol],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Put the selected column on the x channel of the focused view's shelf",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 3, motor_note: "z x = column to x; the z chord sits beside z a, and the channel's own letter is the second key; acts on the selected column and does nothing once a spine row is selected" }),
        },
        VerbEntry {
            longname: "put-column-on-y",
            label: "Put column on y",
            needs: NEEDS_COLUMN_FOR_SHELF,
            tier: CommandTier::Data,
            binding_specs: vec![proto("z y")],
            scope_applicability: vec![Protocol],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Put the selected column on the y channel of the focused view's shelf",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 3, motor_note: "z y = column to y; the z chord sits beside z a, and the channel's own letter is the second key; acts on the selected column and does nothing once a spine row is selected" }),
        },
        VerbEntry {
            longname: "put-column-on-colour",
            label: "Put column on colour",
            needs: NEEDS_COLUMN_FOR_SHELF,
            tier: CommandTier::Data,
            binding_specs: vec![proto("z c")],
            scope_applicability: vec![Protocol],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Put the selected column on the colour channel of the focused view's shelf",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 3, motor_note: "z c = column to colour; the z chord sits beside z a, and vim's zc, which closes a fold, has nothing to close on a column; u takes it back" }),
        },
        // ---- the shelf: a band of one cell per channel at the head of a chart's
        //      tile, and an open list of columns or settings under a cell. An open
        //      list takes letters as verbs and `/` gives the query the keys. These
        //      resolve in the Shelf context, apart from the Workspace's and the
        //      Protocol panel's bindings on the same keys. Motion and back-out are
        //      View-tier; keeping a choice sets a channel, so it is Data-tier. ----
        VerbEntry {
            longname: "go-to-mark-cell",
            label: "Go to mark cell",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("m")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the shelf's mark cell, keeping the list's tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "m = mark, printed on the cell; the Shelf context keeps it apart from the Workspace's change-mark-type" }),
        },
        VerbEntry {
            longname: "go-to-x-cell",
            label: "Go to x cell",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("x")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the shelf's x cell, keeping the list's tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "x = the x channel, printed on the cell; the Shelf context keeps it apart from the Workspace's cycle-axis-lock" }),
        },
        VerbEntry {
            longname: "go-to-y-cell",
            label: "Go to y cell",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("y")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the shelf's y cell, keeping the list's tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "y = the y channel, printed on the cell; the Shelf context keeps it apart from the Protocol panel's yank-address" }),
        },
        VerbEntry {
            longname: "go-to-colour-cell",
            label: "Go to colour cell",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("c")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the shelf's colour cell, keeping the list's tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "c = colour, printed on the cell; the Shelf context keeps it apart from the Workspace's cycle-colour-scheme" }),
        },
        VerbEntry {
            longname: "go-to-label-cell",
            label: "Go to label cell",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("t")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the shelf's label cell, which a text mark has",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 3, motor_note: "t = the text a label prints, printed on the cell; l is the cell to the right, and the Shelf context keeps t apart from the other contexts' t" }),
        },
        VerbEntry {
            longname: "go-to-size-cell",
            label: "Go to size cell",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("s")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the shelf's size cell, which a dot has",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 3, motor_note: "s = size, printed on the cell; the Shelf context keeps it apart from the other contexts' s" }),
        },
        VerbEntry {
            longname: "add-shelf-layer",
            label: "Add layer",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: vec![shelf("a")],
            scope_applicability: vec![View],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Draw another mark over the chart, from its own table or another",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "a = add, as the button's own word; the Shelf context keeps it apart from the other contexts' a" }),
        },
        VerbEntry {
            longname: "move-shelf-next-row",
            label: "Next shelf row",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("j"), shelf("down")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move to the next row of the shelf's open list",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row j = down/next (vim, lazygit); the arrow is its twin, and both agree with the Workspace's j and the Protocol panel's j" }),
        },
        VerbEntry {
            longname: "move-shelf-prev-row",
            label: "Previous shelf row",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("k"), shelf("up")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move to the previous row of the shelf's open list",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row k = up/prev (vim, lazygit); the arrow is its twin, and both agree with the Workspace's k and the Protocol panel's k" }),
        },
        VerbEntry {
            longname: "move-shelf-left",
            label: "Shelf cell left",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("h"), shelf("left")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "On the band and on the columns, the cell to the left, stopping at the mark's cell; on a settings row, step its value back and draw the chart at once: scale from symlog to log to linear, format from custom back through its presets to auto, colour's scheme from meridian back through turbo and blues to viridis, a switch the other way, a row that does not apply left as it is",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row h = left (vim), as drawn: mark, x, y, colour run left to right; stops at the mark rather than popping out, because Esc is the way out" }),
        },
        VerbEntry {
            longname: "move-shelf-right",
            label: "Shelf cell right",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("l"), shelf("right")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "On the band and on the columns, the cell to the right, stopping at the last; on a settings row, step its value forward and draw the chart at once: scale from linear to log to symlog, format from auto through its presets to custom, which opens a field, colour's scheme from viridis through blues and turbo to meridian, a switch the other way, a row that does not apply left as it is",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row l = right (vim), as drawn: mark, x, y, colour run left to right; the Protocol panel's l is likewise the node drawn to the right" }),
        },
        VerbEntry {
            longname: "set-shelf-setting-to-auto",
            label: "Set to auto",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: vec![shelf("backspace")],
            scope_applicability: vec![View],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Put the settings row under the cursor back to auto: its key comes out of the file and the chart draws brightfield's own; on colour's scheme row it names viridis instead, since a file names the scheme the chart draws in, and is no edit where the plot names none",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 4, motor_note: "backspace = take the value back out (the key that deletes in every text field); the query takes it as an edit while it has the keys, so the row answers only when the rows hold them" }),
        },
        VerbEntry {
            longname: "narrow-shelf-list",
            label: "Narrow the list",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("/")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Narrow the shelf's open list to the rows matching what is typed; Esc clears",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "/ = search/narrow (vim, less, lazygit); the query takes letters as text until Esc, and the Workspace's / is focus-jump, a search by name" }),
        },
        VerbEntry {
            longname: "turn-shelf-list",
            label: "Turn the list",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("tab")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Turn the open list between its columns (its marks, on the mark's list), its settings and what is set on the chart",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 4, motor_note: "Tab = the next tab of the open list (browser tabs, IDE panes, lazygit's panels); the Shelf context keeps it apart from the Workspace's focus-next-sibling, and the list's tab strip prints the word it turns to" }),
        },
        VerbEntry {
            longname: "keep-shelf-choice",
            label: "Keep choice",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: vec![shelf("enter")],
            scope_applicability: vec![View],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Keep the row under the cursor: the previewed column goes on the channel, or the value is set",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "enter = keep the row under the cursor, in the list and in the query (telescope, fzf); a Data verb, since it sets a channel" }),
        },
        VerbEntry {
            longname: "back-out-of-shelf",
            label: "Back out of shelf",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![shelf("escape")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Back out one level: a value not kept, then the query, then the list, then the shelf",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "esc = back out one level (the Esc ladder); the same steps down as clear-selection and protocol-drill-out" }),
        },
        // ---- the grid's cursor: one cell of the table, so a row and a column at
        //      once, moved a cell at a time. These resolve in the Grid context,
        //      apart from the Workspace's pan bindings on the arrows.
        //      View-tier: the cursor is where the analyst is
        //      looking, and moving it changes no data. ----
        VerbEntry {
            longname: "move-cursor-down",
            label: "Cursor down",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![grid("j"), grid("down")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move the grid's cursor to the cell below; stops at the table's last row",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row j = down (vim, VisiData); the arrow is its twin, as in every spreadsheet; agrees with the shelf's and the Protocol panel's j" }),
        },
        VerbEntry {
            longname: "move-cursor-up",
            label: "Cursor up",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![grid("k"), grid("up")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move the grid's cursor to the cell above; stops at the table's first row",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row k = up (vim, VisiData); the arrow is its twin, as in every spreadsheet; agrees with the shelf's and the Protocol panel's k" }),
        },
        VerbEntry {
            longname: "move-cursor-left",
            label: "Cursor left",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![grid("h"), grid("left")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move the grid's cursor to the cell on the left; stops at the first column",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row h = left (vim, VisiData); the arrow is its twin; the Grid context keeps it apart from the Workspace's pop-out and pan-left" }),
        },
        VerbEntry {
            longname: "move-cursor-right",
            label: "Cursor right",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![grid("l"), grid("right")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move the grid's cursor to the cell on the right; stops at the last column",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "home-row l = right (vim, VisiData); the arrow is its twin; the Grid context keeps it apart from the Workspace's dive-in and pan-right" }),
        },
        // ---- the row at the grid's foot: a key on the cursor's cell opens one
        //      of its two fields filled in from that cell. View-tier: the field
        //      changes which rows the grid shows, and no file is written until
        //      a Save records it. ----
        VerbEntry {
            longname: "filter-rows-at-cursor",
            label: "Filter rows",
            needs: NEEDS_GRID_FILTER,
            tier: CommandTier::View,
            binding_specs: vec![grid("w")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Ask the grid's rows a condition: the where field opens with the cursor's column equal to its value",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 3, motor_note: "w = where, the clause the field writes; o beside it for order by" }),
        },
        VerbEntry {
            longname: "sort-rows-at-cursor",
            label: "Sort rows",
            needs: NEEDS_GRID_SORT,
            tier: CommandTier::View,
            binding_specs: vec![grid("o")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Sort the grid's rows: the order by field opens with the cursor's column",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 3, motor_note: "o = order by, the clause the field writes; w beside it for where" }),
        },
        // ---- the grid's cells on the clipboard. View-tier: a copy writes
        //      nothing. ----
        VerbEntry {
            longname: "copy-cell",
            label: "Copy cell",
            needs: NEEDS_GRID_CELL,
            tier: CommandTier::View,
            binding_specs: vec![grid("cmd-c")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Copy the stored value of the cell under the cursor",
            scores: Some(Scores { frequency: 5, mnemonic: 5, convention: 5, motor_note: "cmd-c = copy (universal); a text field with the keyboard keeps it, and shift and alt make it the chart's" }),
        },
        VerbEntry {
            longname: "copy-row",
            label: "Copy row",
            needs: NEEDS_GRID_CELL,
            tier: CommandTier::View,
            binding_specs: vec![grid(",")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Copy the row under the cursor as tab-separated text",
            scores: Some(Scores { frequency: 4, mnemonic: 3, convention: 4, motor_note: ", = values side by side with commas between, which is a row; every bare and shifted letter on the grid is an operation's" }),
        },
        VerbEntry {
            longname: "copy-column",
            label: "Copy column",
            needs: NEEDS_GRID_CELL,
            tier: CommandTier::View,
            binding_specs: vec![grid("|")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Copy the column under the cursor, its name first, for every row the grid shows",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 3, motor_note: "| = the upright line a column is; read from the text typed, whichever key a layout puts it on" }),
        },
        VerbEntry {
            longname: "copy-rows",
            label: "Copy rows shown",
            needs: NEEDS_GRID_ROWS,
            tier: CommandTier::View,
            binding_specs: vec![grid("*")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Copy every row the grid shows as tab-separated text, the column names first",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 4, motor_note: "* = every row, as in SQL's select; read from the text typed, whichever key a layout puts it on" }),
        },
        // ---- marks on the grid's rows. View-tier: a mark is a note in a file
        //      of its own, and no step is recorded. Presentation-driven: none
        //      moves focus across surfaces (a digit may act on content, not
        //      address a surface). ----
        VerbEntry {
            longname: "mark-row-selected",
            label: "Mark row selected",
            needs: NEEDS_MARK_ROW,
            tier: CommandTier::View,
            binding_specs: vec![grid("1")],
            scope_applicability: vec![View],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Mark the row under the cursor as selected, or take that mark off",
            scores: Some(Scores { frequency: 4, mnemonic: 3, convention: 4, motor_note: "1 = the first of the three marks, in the order the row draws them; digits mark in photo libraries" }),
        },
        VerbEntry {
            longname: "mark-row-flagged",
            label: "Mark row flagged",
            needs: NEEDS_MARK_ROW,
            tier: CommandTier::View,
            binding_specs: vec![grid("2")],
            scope_applicability: vec![View],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Mark the row under the cursor as flagged, or take that mark off",
            scores: Some(Scores { frequency: 4, mnemonic: 3, convention: 4, motor_note: "2 = the second of the three marks, beside 1 and 3" }),
        },
        VerbEntry {
            longname: "mark-row-starred",
            label: "Mark row starred",
            needs: NEEDS_MARK_ROW,
            tier: CommandTier::View,
            binding_specs: vec![grid("3")],
            scope_applicability: vec![View],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Mark the row under the cursor as starred, or take that mark off",
            scores: Some(Scores { frequency: 3, mnemonic: 3, convention: 4, motor_note: "3 = the third of the three marks, beside 1 and 2" }),
        },
        VerbEntry {
            longname: "mark-rows-shown",
            label: "Mark the rows shown",
            needs: NEEDS_MARK_ROWS,
            tier: CommandTier::View,
            binding_specs: vec![grid("4")],
            scope_applicability: vec![View],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Choose a mark for every row the grid shows, on screen or not",
            scores: Some(Scores { frequency: 3, mnemonic: 2, convention: 2, motor_note: "4 = beside the three marks; it asks which of them every row shown takes" }),
        },
        VerbEntry {
            longname: "show-marked-rows",
            label: "Show marked rows",
            needs: NEEDS_MARKED,
            tier: CommandTier::View,
            binding_specs: vec![grid("5")],
            scope_applicability: vec![View],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show only the rows that carry a mark, or every row again",
            scores: Some(Scores { frequency: 3, mnemonic: 2, convention: 2, motor_note: "5 = beside 4, which marks the rows this shows" }),
        },
        VerbEntry {
            longname: "add-check",
            label: "Add a check",
            needs: NEEDS_CHECK,
            tier: CommandTier::View,
            binding_specs: vec![grid("shift-c")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Validate a table with a SQL check step that returns failing rows, with a risk line and severity",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 2, motor_note: "C = check; bare c is free and Workspace shift-c is change-join-keys in its own context" }),
        },
        VerbEntry {
            longname: "derive-by-example",
            label: "Derive column by example",
            needs: NEEDS_CHECK,
            tier: CommandTier::View,
            binding_specs: vec![grid("shift-b")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Propose a derive-column SQL expression from typed output examples for sample rows",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 3, motor_note: "B = by example; proposes a derive-column SQL expression from typed examples" }),
        },
        // A step that runs a line of shell. It has no key: it is reached from
        // the palette and the Shape tab, and it starts a program from outside
        // the app, so it needs the full edition as a script's operator does.
        // The palette matches a verb like this one on its long name and its
        // help, so the help opens with the words the ribbon shows.
        VerbEntry {
            longname: "add-command-step",
            label: "Run a command",
            needs: crate::operations::OPERATOR_NEEDS_PROTOCOL_FULL_EDITION,
            tier: CommandTier::View,
            binding_specs: vec![],
            scope_applicability: vec![Protocol, Dashboard, View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Run a command: add a step that runs a line of shell, with what it reads, what it produces and the programs it uses",
            scores: None,
        },
        // ---- the Versions panel's cursor: one row of the ledger's list of a
        //      chart's saved versions. The chart is drawn as the version under
        //      the cursor; Enter steps the chart back to it as an unsaved edit,
        //      and Esc draws the chart as it was. These resolve in the Versions
        //      context, apart from the Workspace's clear-selection on Esc. ----
        VerbEntry {
            longname: "move-version-cursor-down",
            label: "Older version",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![versions("j"), versions("down")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Draw the chart as the next older version in the Versions panel; stops at the oldest",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "home-row j = down (vim, lazygit's commit list); the arrow is its twin; agrees with the grid's, the shelf's and the Protocol panel's j" }),
        },
        VerbEntry {
            longname: "move-version-cursor-up",
            label: "Newer version",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![versions("k"), versions("up")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Draw the chart as the next newer version in the Versions panel; stops at the newest",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "home-row k = up (vim, lazygit's commit list); the arrow is its twin; agrees with the grid's, the shelf's and the Protocol panel's k" }),
        },
        VerbEntry {
            longname: "step-back-to-version",
            label: "Step back to version",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: vec![versions("enter")],
            scope_applicability: vec![View],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Step the chart back to the version under the cursor, as an unsaved edit that Save writes",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "enter = take the row under the cursor (the shelf's keep, telescope, fzf); a Data verb, since Save writes it; u takes it back" }),
        },
        VerbEntry {
            longname: "return-to-now",
            label: "Return to now",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![versions("escape")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Draw the chart as it was before the Versions panel's cursor moved",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "esc = back out one level (the Esc ladder), as the shelf's back-out-of-shelf; writes nothing" }),
        },
        // ---- the spine's pick: while an operation asks for a second table,
        //      the spine lists the tables it can read, with a cursor on one.
        //      Enter takes the table under the cursor, or the tables Space
        //      added when the operation reads a list, and Esc gives the keys
        //      back to the grid. These resolve in the SpinePick context, apart
        //      from the Protocol panel's and the Workspace's verbs on the same
        //      keys. ----
        VerbEntry {
            longname: "pick-next-table",
            label: "Next table",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![pick("j"), pick("down")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move to the next table the operation can read, while the spine picks one; stops at the last",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "home-row j = down (vim, lazygit); the arrow is its twin; agrees with the grid's, the Versions panel's and the Protocol panel's j" }),
        },
        VerbEntry {
            longname: "pick-previous-table",
            label: "Previous table",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![pick("k"), pick("up")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move to the previous table the operation can read, while the spine picks one; stops at the first",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "home-row k = up (vim, lazygit); the arrow is its twin; agrees with the grid's, the Versions panel's and the Protocol panel's k" }),
        },
        VerbEntry {
            longname: "add-table-to-pick",
            label: "Add table to the pick",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![pick("space")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Add the table under the cursor to the tables an operation reads as a list, or take it off; an operation that reads one table says so",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 5, motor_note: "space = mark the row under the cursor (yazi, ranger, the sources browser's mark); writes nothing" }),
        },
        VerbEntry {
            longname: "take-picked-table",
            label: "Take the picked table",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![pick("enter")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Begin the operation with the table under the cursor, or with the tables added, in the order they were added",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "enter = take the row under the cursor (the Versions panel's step back, telescope, fzf); a View verb, since the operation it begins is kept by its own Enter" }),
        },
        VerbEntry {
            longname: "back-out-of-pick",
            label: "Back out of the pick",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![pick("escape")],
            scope_applicability: vec![View],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Give the keys back to the grid and begin no operation",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "esc = back out one level (the Esc ladder), as the Versions panel's return-to-now; writes nothing" }),
        },
        // ---- pane toggles: the show/hide verbs the item registries name.
        //      Reserved rather than bound: the pane toggles cannot be performed
        //      until the workspace shell owns the window and its layout, and a
        //      keystroke that silently does nothing is worse than no keystroke.
        //      They are here because a rail must NAME its toggle (a pane the
        //      user can close and cannot reopen is a trap) and the shell may not
        //      invent a verb to name it with. View-tier: showing a rail changes
        //      what you look at, never the data, so it is never logged. They
        //      take the general `reserved` bucket's shape but not its helper,
        //      which builds Data-tier entries. ----
        // The navigator rail's toggle, and the one pane toggle that is BOUND.
        // The protocol is the container the work sits inside rather than a
        // peer surface, so reaching it is a dock focus toggle with a round
        // trip — press once for the spine, press again for the work — and it
        // is a mnemonic binding rather than a positional numeric because the
        // surfaces it addresses are not a bounded set of peers.
        VerbEntry {
            longname: "toggle-outline-rail",
            label: "Go to spine",
            needs: NEEDS_PROTOCOL,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-b")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move focus to the protocol spine, or back where it came from",
            scores: Some(Scores { frequency: 4, mnemonic: 2, convention: 5, motor_note: "cmd-b = the left dock (Zed workspace::ToggleLeftDock, VS Code toggleSidebarVisibility); round-trip focus, never a numeric" }),
        },
        VerbEntry {
            longname: "cycle-spine-width",
            label: "Spine width",
            needs: NEEDS_PROTOCOL,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-b")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Cycle the spine between thin marks, the step list, and the graph",
            scores: Some(Scores { frequency: 4, mnemonic: 3, convention: 4, motor_note: "cmd-shift-b = Shift over cmd-b's left-rail key, cycling the spine's three widths" }),
        },
        // The ribbon's tabs and its collapse. Each is ⌥ and the tab's initial,
        // so the keys are learnt as the tabs are read. The contextual tab, whose
        // name changes with the canvas, takes X, and the collapse R. A tab is a
        // motion, so only the collapse is on a menu.
        VerbEntry {
            longname: "show-connect-tab",
            label: "Connect tab",
            needs: NEEDS_RIBBON,
            tier: CommandTier::View,
            binding_specs: vec![global("alt-c")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the ribbon's Connect tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "⌥ and the tab's initial, the Office KeyTip move" }),
        },
        VerbEntry {
            longname: "show-shape-tab",
            label: "Shape tab",
            needs: NEEDS_RIBBON,
            tier: CommandTier::View,
            binding_specs: vec![global("alt-s")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the ribbon's Shape tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "⌥ and the tab's initial, the Office KeyTip move" }),
        },
        VerbEntry {
            longname: "show-model-tab",
            label: "Model tab",
            needs: NEEDS_RIBBON,
            tier: CommandTier::View,
            binding_specs: vec![global("alt-m")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the ribbon's Model tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "⌥ and the tab's initial, the Office KeyTip move" }),
        },
        VerbEntry {
            longname: "show-publish-tab",
            label: "Publish tab",
            needs: NEEDS_RIBBON,
            tier: CommandTier::View,
            binding_specs: vec![global("alt-p")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the ribbon's Publish tab",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "⌥ and the tab's initial, the Office KeyTip move" }),
        },
        VerbEntry {
            longname: "show-context-tab",
            label: "Contextual tab",
            needs: NEEDS_RIBBON,
            tier: CommandTier::View,
            binding_specs: vec![global("alt-x")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the ribbon's tab for what the canvas holds",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "⌥ and X, since the contextual tab's name changes with the canvas" }),
        },
        VerbEntry {
            longname: "toggle-ribbon",
            label: "Toggle ribbon",
            needs: NEEDS_RIBBON,
            tier: CommandTier::View,
            binding_specs: vec![global("alt-r")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::PaletteMeta,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Collapse the ribbon to its tabs, or open it again",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "⌥ and the tab's initial, the Office KeyTip move" }),
        },
        // The grid's cells as they are stored, in place of the text each
        // column's type formats them as: a view of every column at once, so it
        // writes nothing and the tiles are drawn as they were.
        VerbEntry {
            longname: "show-stored-values",
            label: "Stored values",
            needs: NEEDS_ROWS_TO_SHOW_STORED,
            tier: CommandTier::View,
            binding_specs: vec![global("ctrl-`")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show each cell's stored value in place of its formatted one, or go back",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 5, motor_note: "ctrl-backtick is the key spreadsheets on the Mac show each cell's underlying value on; ctrl leaves cmd-backtick to the system's window cycling" }),
        },
        // The activities of the node in focus: its rows, the chart that reads
        // it, and the model it is related in. Each is ⌘⌥ and the activity's
        // initial, since the chart grammar answers a bare C and the ribbon's
        // tabs take ⌥ alone. Switching what the canvas shows writes nothing.
        VerbEntry {
            longname: "show-grid",
            label: "Grid",
            needs: NEEDS_GRID,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-g")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the rows of the table or view in focus",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 3, motor_note: "⌘⌥ and G for grid; a bare g is the chart grammar's broadcast" }),
        },
        VerbEntry {
            longname: "show-chart",
            label: "Chart",
            needs: NEEDS_CHART_ACTIVITY,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-c")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the chart that reads the table or view in focus",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 3, motor_note: "⌘⌥ and C for chart; a bare c is the chart grammar's, and ⌥C the Connect tab" }),
        },
        // A new chart over the node in focus, on the suggestion four-square,
        // whatever charts already read it. It writes nothing until a Save.
        VerbEntry {
            longname: "new-chart",
            label: "New chart",
            needs: NEEDS_NEW_CHART,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-n")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Start a new chart over the table or view in focus",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 3, motor_note: "⌘⌥ and N for a new chart beside ⌘⌥C's Chart; ⌘N alone is New Protocol" }),
        },
        // Rename the chart on the canvas: a saved chart's file, and the
        // dashboards that arrange it, or a new chart's name before its Save.
        // F2 renames the Protocol, so the chart's rename is ⇧F2 beside it;
        // global, as rename-protocol is, since no text field reads a function
        // key. A rename writes no step, so View, as rename-protocol is.
        VerbEntry {
            longname: "rename-chart",
            label: "Rename chart",
            needs: NEEDS_RENAME_CHART,
            tier: CommandTier::View,
            binding_specs: vec![global("shift-f2")],
            scope_applicability: vec![Dashboard, View],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Rename the chart on the canvas, and the dashboards that arrange it follow",
            scores: Some(Scores { frequency: 1, mnemonic: 2, convention: 3, motor_note: "shift-f2, beside f2's rename of the Protocol" }),
        },
        // Add the saved chart on the canvas to a dashboard: one the window has
        // open, another of the Protocol's, or a new one. It writes a chart or
        // dashboard file and no step, so View, as rename-chart is. Global, as
        // the chart's other window keys are; ⇧⌘D is a browser's add of the
        // open tabs to its bookmarks, and ⌥⌘D the Mac's Dock.
        VerbEntry {
            longname: "add-chart-to-dashboard",
            label: "Add to dashboard",
            needs: NEEDS_ADD_TO_DASHBOARD,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-d")],
            scope_applicability: vec![Dashboard, View],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Add the saved chart on the canvas to a dashboard, as a row at the foot of its page",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 2, motor_note: "cmd-shift-d, d for dashboard; cmd-alt-d is the Mac's Dock" }),
        },
        VerbEntry {
            longname: "relate",
            label: "Relate",
            needs: NEEDS_RELATE,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-m")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the model that relates the Protocol's sources",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 3, motor_note: "⌘⌥ and M for model; ⌥M alone is the Model tab" }),
        },
        // Quick open finds a table or view by its DuckDB name from wherever the
        // canvas is, where `/` focuses the Graph filter search on the graph alone.
        VerbEntry {
            longname: "quick-open",
            label: "Quick open",
            needs: NEEDS_QUICK_OPEN,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-p")],
            scope_applicability: vec![Dashboard, View, Protocol, Model],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open any table or view of the Protocol by its name",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "⌘P, the editors' quick open" }),
        },
        VerbEntry {
            longname: "toggle-inspector-rail",
            label: "Inspector rail",
            needs: &[A_PROTOCOL],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-alt-b")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Hide the inspector, or bring it back",
            scores: Some(Scores { frequency: 3, mnemonic: 3, convention: 4, motor_note: "cmd-b is the left rail, so cmd-alt-b is the right one, as VS Code's secondary side bar is" }),
        },
        // The canvas splits in two: the node in focus in one pane, its other
        // activity in the pane beside it. Pressed again it closes the pane
        // without focus. It writes nothing.
        VerbEntry {
            longname: "split-canvas",
            label: "Split",
            needs: NEEDS_SPLIT,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-\\")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Split the canvas in two, or close the pane without focus",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "cmd-backslash splits an editor in two in VS Code and Zed" }),
        },
        // The console, the bottom rail: the run log, the problems, the chart's
        // versions and its editor. Closed, it draws nothing; cmd-j opens it
        // and puts it away again. It writes nothing.
        VerbEntry {
            longname: "toggle-console",
            label: "Console",
            needs: &[A_PROTOCOL],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-j")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the console, or put it away",
            scores: Some(Scores { frequency: 4, mnemonic: 2, convention: 5, motor_note: "cmd-j is the bottom panel in VS Code (workbench.action.togglePanel) and Zed" }),
        },
        // The open places above the spine. A browser's keys for its tabs: the
        // brackets walk the list, and cmd-w closes the current place, never
        // the window, since the last place is kept.
        VerbEntry {
            longname: "next-place",
            label: "Next place",
            needs: NEEDS_PLACES,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-]")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the open place below this one",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "cmd-shift-], a browser's next tab" }),
        },
        VerbEntry {
            longname: "prev-place",
            label: "Previous place",
            needs: NEEDS_PLACES,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-[")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go to the open place above this one",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "cmd-shift-[, a browser's previous tab" }),
        },
        VerbEntry {
            longname: "close-place",
            label: "Close place",
            needs: NEEDS_PLACES,
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-w")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Close the current place, keeping the last one open",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "cmd-w, a browser's close tab" }),
        },
        // The console's tabs, each opened on its own key. cmd-j opens the
        // console on the tab it last showed; these open it on theirs. A tab is
        // a motion, so none is on a menu. Each reports on the Protocol (its
        // run, and the chart file it keeps), and the console is the window's,
        // so they sit wherever cmd-j does: over the graph, a chart and a grid.
        VerbEntry {
            longname: "open-chart-versions",
            label: "Versions",
            needs: &[A_PROTOCOL],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-y")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the console on the chart's versions, what the store keeps of it",
            scores: Some(Scores { frequency: 2, mnemonic: 2, convention: 3, motor_note: "cmd-y is history in Safari and Chrome; shift keeps it off redo" }),
        },
        VerbEntry {
            longname: "open-protocol-versions",
            label: "Protocol versions",
            needs: NEEDS_PROTOCOL_FOLDER,
            tier: CommandTier::View,
            binding_specs: vec![versions("p")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "List the Protocol's own versions in the console, to step back to one; again lists the chart's",
            scores: Some(Scores { frequency: 2, mnemonic: 5, convention: 3, motor_note: "p = Protocol, in the Versions panel's own context" }),
        },
        VerbEntry {
            longname: "open-run-log",
            label: "Run log",
            needs: &[A_PROTOCOL],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-l")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the console on the last run's log",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 2, motor_note: "l for log" }),
        },
        VerbEntry {
            longname: "open-run-quality",
            label: "Problems",
            needs: &[A_PROTOCOL],
            tier: CommandTier::View,
            binding_specs: vec![global("cmd-shift-m")],
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the console on the problems of the last run: each failed step and why",
            scores: Some(Scores { frequency: 3, mnemonic: 2, convention: 5, motor_note: "cmd-shift-m is Problems in VS Code (workbench.actions.view.problems)" }),
        },
        VerbEntry {
            longname: "open-protocol-tests",
            label: "Tests",
            needs: &[A_PROTOCOL],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: vec![Dashboard, View, Protocol],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Open the console on the Protocol's tests",
            scores: None,
        },
        // The dev-flagged design gallery tab, on the same terms as the pane
        // toggles above: a centre tab must name its show/hide verb (the
        // item-registry audit enforces it) and the shell may not invent one.
        // Unbound until the workspace shell performs pane toggles; the tab
        // itself stays reachable by pointer when the gallery flag is set.
        VerbEntry {
            longname: "toggle-gallery",
            label: "Design gallery",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: Vec::new(),
            scope_applicability: DASHBOARD_AND_VIEW.to_vec(),
            drives: D::Reserved,
            status: VerbStatus::Reserved,
            reserved_reason: Some(ReservedReason::NeedsWorkspaceShell),
            help: "Show or hide the design gallery: the component vocabulary, drawn live",
            scores: None,
        },
        // ---- the model pane: the tables an open found and the joins between
        //      them, shown three ways. `v` steps through the three, and each
        //      has a key of its own so the palette can name it: 1, 2 and 3,
        //      the views' places in that one closed set of three. All are
        //      View-tier: which way the model is drawn is never written
        //      anywhere, and none moves focus. They apply at the model altitude
        //      and nowhere else, so `v` and the digits mean nothing to the chart
        //      or the graph. ----
        VerbEntry {
            longname: "cycle-model-view",
            label: "Next model view",
            needs: NEEDS_MODEL,
            tier: CommandTier::View,
            binding_specs: vec![ws("v")],
            scope_applicability: vec![Model],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the model the next way: the diagram, then the list, then the Ossie file",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 4, motor_note: "v = view; one key steps through the three, as a viewer's view key does; h j k l stay motion" }),
        },
        VerbEntry {
            longname: "show-model-diagram",
            label: "Model as diagram",
            needs: NEEDS_MODEL,
            tier: CommandTier::View,
            binding_specs: vec![ws("1")],
            scope_applicability: vec![Model],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the model as a diagram",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 4, motor_note: "1 = the first of the three views, the one the pane opens on; Finder numbers its views the same way (with cmd, which this window keeps off digits)" }),
        },
        VerbEntry {
            longname: "show-model-list",
            label: "Model as list",
            needs: NEEDS_MODEL,
            tier: CommandTier::View,
            binding_specs: vec![ws("2")],
            scope_applicability: vec![Model],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the model as a list",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 4, motor_note: "2 = the second of the three views; Finder's list view is its second" }),
        },
        VerbEntry {
            longname: "show-model-file",
            label: "Model as Ossie file",
            needs: NEEDS_MODEL,
            tier: CommandTier::View,
            binding_specs: vec![ws("3")],
            scope_applicability: vec![Model],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Show the model as the Ossie file",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 3, motor_note: "3 = the third of the three views; the file is the model as written" }),
        },
        // ---- the model pane's reshape verbs: each changes the model the
        //      analyst is looking at and writes it as the Ossie file, so all
        //      are Data-tier spec edits. Each acts on what is selected, a join
        //      or a table, addressed by its name in the model
        //      (`relationship.<name>`, `dataset.<name>`), never by where it is
        //      drawn. The keys keep off h j k l, v and the digits, and off
        //      every bare letter the chart already binds in this context; the
        //      shifted forms are the heavier sibling of a bare letter the
        //      chart holds (d, a, c, x) or of the verb beside it (z). ----
        VerbEntry {
            longname: "keep-join",
            label: "Keep join",
            needs: NEEDS_MODEL_JOIN,
            tier: CommandTier::Data,
            binding_specs: vec![ws("y")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Keep the selected possible join, settled by the explorer",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 3, motor_note: "y = yes to a proposal, the accept key of a y/n prompt; one bare key for the commonest review answer" }),
        },
        VerbEntry {
            longname: "drop-join",
            label: "Drop join",
            needs: NEEDS_MODEL_JOIN,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-d")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Drop the selected join, keeping it as rejected so discovery does not add it back",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 4, motor_note: "shift-d = delete (vim D); bare d is the chart's remove-mark, and the shift makes a durable drop deliberate" }),
        },
        VerbEntry {
            longname: "add-join",
            label: "Add join",
            needs: NEEDS_MODEL_TWO_TABLES,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-a")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Add a join between two tables in the model, choosing the columns on each side",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 3, motor_note: "shift-a = add (vim A appends); bare a is the chart's add-mark; a drag from one card to another opens the same picker" }),
        },
        VerbEntry {
            longname: "change-join-keys",
            label: "Change join keys",
            needs: NEEDS_MODEL_JOIN,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-c")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Change the columns the selected join matches on",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 3, motor_note: "shift-c = change (vim C); bare c is the chart's colour scheme" }),
        },
        VerbEntry {
            longname: "set-role",
            label: "Set role",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("r")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Give the selected table another role: entity, event, reference, bridge, snapshot or unclear",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 2, motor_note: "r = role; bare r is free here, reload keeps cmd-r" }),
        },
        VerbEntry {
            longname: "fold-table",
            label: "Fold table",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("z")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Fold the selected table into a table it joins, as columns of that table",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 4, motor_note: "z = fold (vim's z fold family); f and t stay with the deferred filter verbs" }),
        },
        VerbEntry {
            longname: "unfold-table",
            label: "Unfold table",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-z")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Unfold the selected table from the table it is folded into",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 3, motor_note: "shift-z = the undoing sibling of z, one shift away from the fold it reverses" }),
        },
        VerbEntry {
            longname: "split-combined-table",
            label: "Split combined table",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-s")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Split the selected combined table back into the tables it was made from",
            scores: Some(Scores { frequency: 1, mnemonic: 4, convention: 2, motor_note: "shift-s = split; the shift makes taking a table apart deliberate, as it does for leave out" }),
        },
        VerbEntry {
            longname: "leave-out-table",
            label: "Leave table out",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-x")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Leave the selected table out of the model; its silver tables are dropped",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 3, motor_note: "shift-x = cut it out (vim X deletes); bare x is the chart's axis lock" }),
        },
        VerbEntry {
            longname: "include-table",
            label: "Include table",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("i")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Bring the selected table, left out of the model, back into it",
            scores: Some(Scores { frequency: 1, mnemonic: 4, convention: 2, motor_note: "i = include (vim's insert); bare i is free here" }),
        },
        VerbEntry {
            longname: "retype-column",
            label: "Retype column",
            needs: NEEDS_MODEL_TABLE,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-t")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Give one of the selected table's columns another FineType type, and cast it again",
            scores: Some(Scores { frequency: 2, mnemonic: 4, convention: 2, motor_note: "shift-t = type; bare t stays with the deferred point-select verb" }),
        },
        // Rediscover runs discovery again over the whole model and folds what it
        // proposes around the analyst's decisions, rewriting the Ossie file: a
        // Data-tier spec edit like the reshape verbs, on the shifted form of the
        // role key beside it.
        VerbEntry {
            longname: "rediscover-model",
            label: "Rediscover",
            needs: NEEDS_MODEL,
            tier: CommandTier::Data,
            binding_specs: vec![ws("shift-r")],
            scope_applicability: vec![Model],
            drives: D::SpecEdit,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Run discovery again and fold what it finds around what you have decided",
            scores: Some(Scores { frequency: 1, mnemonic: 4, convention: 3, motor_note: "shift-r = run again (vim R replaces, a rerun key in many tools); bare r is set-role, and the shift makes a rewrite of the whole model deliberate; cmd-shift-r stays the data reload" }),
        },
        // ---- the sources browser: yazi's keys over three columns, the places,
        //      a folder's list and the preview of what is under the cursor,
        //      which for a folder is the canvas of the joins dovetail proposes
        //      between its tables. Each key also has a click, and the keys that
        //      apply in the focused column are shown along the browser's foot.
        //      They resolve in the Browser context alone, at the browser's
        //      altitude, so the chart's `Space`, `a` and `v` keep their meanings
        //      on the canvas. The two that add a source are Data: an add is kept
        //      in the Protocol at once, with no Save. ----
        VerbEntry {
            longname: "move-browser-cursor-down",
            label: "Browser cursor down",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("j"), browser("down")],
            scope_applicability: vec![Browser],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move to the next row of the focused column, or to the next join on a folder's canvas",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "j = down (vim, yazi); the arrow is the same verb for a stranger who has not learnt j" }),
        },
        VerbEntry {
            longname: "move-browser-cursor-up",
            label: "Browser cursor up",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("k"), browser("up")],
            scope_applicability: vec![Browser],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move to the row above in the focused column, or to the join before on a folder's canvas",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "k = up (vim, yazi); the arrow is the same verb" }),
        },
        VerbEntry {
            longname: "go-up-a-folder",
            label: "Up a folder",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("h"), browser("left")],
            scope_applicability: vec![Browser],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go up a folder, or clear the file filter; on a folder's canvas, go back to the list",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "h = left, the parent column (yazi, ranger, miller columns)" }),
        },
        VerbEntry {
            longname: "go-in-or-add",
            label: "Go in or add",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: vec![browser("l"), browser("right"), browser("enter")],
            scope_applicability: vec![Browser],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Go into the folder under the cursor, or add the file to the Protocol; on a folder's canvas, add the folder with the joins accepted on it",
            scores: Some(Scores { frequency: 5, mnemonic: 4, convention: 5, motor_note: "l and enter are one action, as yazi's smart-enter binds l: into a folder, or open the file, which here adds it" }),
        },
        VerbEntry {
            longname: "add-sources",
            label: "Add what is highlighted",
            needs: &[],
            tier: CommandTier::Data,
            binding_specs: vec![browser("a")],
            scope_applicability: vec![Browser],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Add what is highlighted to the Protocol: the folder with the joins accepted on its canvas, the file, or the marked files",
            scores: Some(Scores { frequency: 4, mnemonic: 5, convention: 3, motor_note: "a = add; the browser's purpose on one bare key, and a whole folder without going into it" }),
        },
        VerbEntry {
            longname: "mark-or-accept",
            label: "Mark or accept",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("space")],
            scope_applicability: vec![Browser],
            drives: D::RuntimeDispatch,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Mark the file under the cursor, or unmark it; on a folder's canvas, accept or drop the highlighted join",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "space = toggle the selection (yazi, ranger); accepting a join is the same gesture as marking a file" }),
        },
        VerbEntry {
            longname: "next-browser-pane",
            label: "Next browser pane",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("tab")],
            scope_applicability: vec![Browser],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Move between the places, the folder's list and a folder's canvas",
            scores: Some(Scores { frequency: 3, mnemonic: 3, convention: 4, motor_note: "tab = the next pane (dual-pane file managers, a dialog's next control)" }),
        },
        VerbEntry {
            longname: "type-glob",
            label: "Filter files",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("/")],
            scope_applicability: vec![Browser],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Filter files in this folder by name, or match across subfolders with patterns such as *.csv",
            scores: Some(Scores { frequency: 3, mnemonic: 4, convention: 5, motor_note: "/ = search and filter (vim, less, yazi's filter)" }),
        },
        VerbEntry {
            longname: "sort-browser-list",
            label: "Sort the list",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("s")],
            scope_applicability: vec![Browser],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Sort the folder's list with the newest first, or by name again",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "s = sort, as the grid's sort is named; ranger and lf also lead their sort keys with s" }),
        },
        VerbEntry {
            longname: "fill-browser-with-preview",
            label: "Fill with preview",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("g t")],
            scope_applicability: vec![Browser],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Fill the browser with the preview, or give the three columns back",
            scores: Some(Scores { frequency: 2, mnemonic: 3, convention: 3, motor_note: "g t = a two-key chord in vim's g family, so a stray g changes nothing; a filled canvas has room for a folder's joins" }),
        },
        VerbEntry {
            longname: "switch-folder-preview",
            label: "Switch folder preview",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("v")],
            scope_applicability: vec![Browser],
            drives: D::Presentation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Preview a folder as the canvas of its joins, or as its list of files",
            scores: Some(Scores { frequency: 3, mnemonic: 5, convention: 4, motor_note: "v = view, as the model pane's v steps through its views" }),
        },
        VerbEntry {
            longname: "close-sources-browser",
            label: "Close the browser",
            needs: &[],
            tier: CommandTier::View,
            binding_specs: vec![browser("escape")],
            scope_applicability: vec![Browser],
            drives: D::Navigation,
            status: VerbStatus::Built,
            reserved_reason: None,
            help: "Close the sources browser, adding nothing more",
            scores: Some(Scores { frequency: 4, mnemonic: 4, convention: 5, motor_note: "esc = close the sheet (macOS sheets, the Esc ladder)" }),
        },
    ];
    // Each of arc's operations that is built, after the verbs above: an
    // operation joins when the window can perform it
    // (`only_built_operations_join_the_registry`).
    verbs.extend(crate::operations::operation_verbs());
    verbs.extend(crate::operations::operator_verbs());
    verbs
}

/// Construct a reserved (unbound, palette-visible) verb entry.
fn reserved(
    longname: &'static str,
    label: &'static str,
    scope_applicability: Vec<Altitude>,
    reason: ReservedReason,
    help: &'static str,
) -> VerbEntry {
    VerbEntry {
        longname,
        label,
        needs: &[],
        // Every reserved verb here needs a keyboard data-target — i.e. a dotted
        // address to act on — so each is a Data-tier command by construction.
        tier: CommandTier::Data,
        binding_specs: Vec::new(),
        scope_applicability,
        drives: Drives::Reserved,
        status: VerbStatus::Reserved,
        reserved_reason: Some(reason),
        help,
        scores: None,
    }
}

// ---------------------------------------------------------------------------
// Producers: each takes the registry as its sole verb-metadata input
// ---------------------------------------------------------------------------

/// One bound key in the keymap-as-data vec: the projection a shell's keymap
/// adapter consumes to build its own bindings, and the input to the
/// dispatch-resolution table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundKey {
    /// The verb this key runs.
    pub longname: &'static str,
    /// Space-separated keystrokes.
    pub keystrokes: &'static str,
    /// The context this binding resolves in.
    pub context: BindingContext,
}

/// The keymap-as-data vec: the SINGLE binding source. A shell adapter maps
/// `longname` → action and `context` → predicate to build its bindings.
#[must_use]
pub fn keymap_bindings(reg: &[VerbEntry]) -> Vec<BoundKey> {
    reg.iter()
        .flat_map(|v| {
            v.binding_specs.iter().map(move |b| BoundKey {
                longname: v.longname,
                keystrokes: b.keystrokes,
                context: b.context,
            })
        })
        .collect()
}

/// One palette row derived from the registry.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteEntry {
    /// The verb.
    pub longname: &'static str,
    /// One-line help (part of the fuzzy corpus).
    pub help: &'static str,
    /// The bound key shown inline; `None` for reserved.
    pub primary_key: Option<&'static str>,
    /// If reserved, the bucket it is flagged with.
    pub reserved_reason: Option<ReservedReason>,
    /// Frequency tier for empty-query ordering (0 if unscored).
    pub frequency: u8,
    /// The altitudes the verb applies at (for scope filtering downstream).
    pub scope_applicability: Vec<Altitude>,
}

/// The full palette corpus: one row per verb, reserved included. The
/// scope filtering / fuzzy ranking is [`crate::palette::palette_filter`].
#[must_use]
pub fn palette_corpus(reg: &[VerbEntry]) -> Vec<PaletteEntry> {
    reg.iter()
        .map(|v| PaletteEntry {
            longname: v.longname,
            help: v.help,
            primary_key: v.primary_key(),
            reserved_reason: v.reserved_reason,
            frequency: v.scores.as_ref().map_or(0, |s| s.frequency),
            scope_applicability: v.scope_applicability.clone(),
        })
        .collect()
}

/// One row of the help sheet, grouped by scope in the overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct HelpRow {
    /// The verb.
    pub longname: &'static str,
    /// The command's name, as a menu and the palette write it.
    pub label: &'static str,
    /// The verb's bound keystrokes, its primary key first.
    pub keys: Vec<&'static str>,
    /// One-line help.
    pub help: &'static str,
    /// The altitudes the verb applies at (the grouping key).
    pub altitudes: Vec<Altitude>,
    /// The bucket a reserved verb is flagged with. The sheet lists built verbs,
    /// so its rows carry none (`the_help_sheet_lists_built_verbs_only`).
    pub reserved_reason: Option<ReservedReason>,
}

/// The help sheet: each built, bound verb with its keys, help and scope. A
/// reserved or unbound verb has no key to show, so the sheet leaves it out;
/// [`palette_corpus`] still carries it for the palette.
#[must_use]
pub fn help_sheet(reg: &[VerbEntry]) -> Vec<HelpRow> {
    reg.iter()
        .filter(|v| !v.is_reserved() && v.is_bound())
        .map(|v| HelpRow {
            longname: v.longname,
            label: v.label,
            keys: v.binding_specs.iter().map(|b| b.keystrokes).collect(),
            help: v.help,
            altitudes: v.scope_applicability.clone(),
            reserved_reason: v.reserved_reason,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a binding in `a` and one in `b` can both fire on one press: the same context, or
    /// either of them global, since a global binding fires from every focus.
    fn contexts_overlap(a: BindingContext, b: BindingContext) -> bool {
        a == b || a == BindingContext::Global || b == BindingContext::Global
    }

    /// No two verbs share a chord where both could fire, so a new key cannot quietly take one an
    /// older verb holds. The one sharing allowed is a deliberate layer of an editor binding over a
    /// global one, named here: the editor's `save-spec` over the window's `save-protocol`, which
    /// saves the buffer and then raises the window's Save.
    #[test]
    fn no_two_verbs_share_a_chord_in_overlapping_contexts() {
        const LAYERED_OVER_GLOBAL: &[(&str, &str)] = &[("save-spec", "save-protocol")];
        let bound = keymap_bindings(&registry());
        let mut clashes = Vec::new();
        for (i, a) in bound.iter().enumerate() {
            for b in &bound[i + 1..] {
                if a.keystrokes != b.keystrokes
                    || a.longname == b.longname
                    || !contexts_overlap(a.context, b.context)
                {
                    continue;
                }
                let layered = |editor: &BoundKey, global: &BoundKey| {
                    editor.context == BindingContext::Editor
                        && global.context == BindingContext::Global
                        && LAYERED_OVER_GLOBAL.contains(&(editor.longname, global.longname))
                };
                if layered(a, b) || layered(b, a) {
                    continue;
                }
                clashes.push(format!(
                    "{} ({:?}) and {} ({:?}) on {}",
                    a.longname, a.context, b.longname, b.context, a.keystrokes
                ));
            }
        }
        assert!(clashes.is_empty(), "chords shared: {clashes:#?}");
    }

    #[test]
    fn rename_protocol_has_a_chord_of_its_own() {
        let reg = registry();
        let verb = reg
            .iter()
            .find(|v| v.longname == "rename-protocol")
            .expect("rename-protocol is in the registry");
        assert_eq!(verb.primary_key(), Some("f2"));
        assert_eq!(verb.binding_specs[0].context, BindingContext::Global);
    }

    /// `cmd-j` moved the grid between the canvas and the ledger. The grid now lives on the canvas,
    /// shown and hidden by the split, and the chord opens and closes the console, and nothing else.
    #[test]
    fn cmd_j_is_the_consoles_alone() {
        let bound: Vec<&str> = keymap_bindings(&registry())
            .into_iter()
            .filter(|b| b.keystrokes == "cmd-j")
            .map(|b| b.longname)
            .collect();
        assert_eq!(bound, ["toggle-console"], "cmd-j is bound to {bound:?}");
        assert!(
            !registry().iter().any(|v| v.longname == "move-grid"),
            "move-grid is still in the registry"
        );
    }

    fn is_kebab_case(s: &str) -> bool {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !s.starts_with('-')
            && !s.ends_with('-')
    }

    #[test]
    fn longnames_unique_and_kebab_case() {
        let reg = registry();
        let mut seen = std::collections::HashSet::new();
        for v in &reg {
            assert!(is_kebab_case(v.longname), "not kebab-case: {}", v.longname);
            assert!(
                seen.insert(v.longname),
                "duplicate longname: {}",
                v.longname
            );
        }
    }

    #[test]
    fn reserved_buckets_present_with_reasons() {
        let reg = registry();
        // The two named reserved vocab sets, exactly.
        let mut needs_log: Vec<&str> = reg
            .iter()
            .filter(|v| v.reserved_reason == Some(ReservedReason::NeedsCommandLog))
            .map(|v| v.longname)
            .collect();
        let mut needs_target: Vec<&str> = reg
            .iter()
            .filter(|v| v.reserved_reason == Some(ReservedReason::NeedsKeyboardTarget))
            .map(|v| v.longname)
            .collect();
        needs_log.sort_unstable();
        needs_target.sort_unstable();
        // The command log built set-channel and undo, and the three mark
        // verbs moved to NeedsChartEditing, so the NeedsCommandLog bucket is
        // now EMPTY (the enum variant + its reason() surface are retained).
        // NeedsKeyboardTarget is unchanged.
        assert!(
            needs_log.is_empty(),
            "NeedsCommandLog bucket is now empty: {needs_log:?}"
        );
        assert_eq!(
            needs_target,
            [
                "cross-filter-all",
                "filter-view",
                "set-param",
                "toggle-point-select"
            ]
        );
        // The pane toggles: named by each view's item registry, which requires
        // every rail to name the verb that shows and hides it, and unbound
        // until the workspace shell can perform one.
        let mut needs_shell: Vec<&str> = reg
            .iter()
            .filter(|v| v.reserved_reason == Some(ReservedReason::NeedsWorkspaceShell))
            .map(|v| v.longname)
            .collect();
        needs_shell.sort_unstable();
        // `toggle-outline-rail` left this bucket when the navigator rail
        // landed: it is bound, performed and scored. The rest stay reserved.
        assert_eq!(
            needs_shell,
            [
                "reload-spec",
                "toggle-focus",
                "toggle-gallery",
                "toggle-presentation"
            ]
        );
        // The chart verbs the window has no handler for: the mark edits and the
        // colour cycle wait on editing the chart from the keys, and the moves
        // between plots on a focus that sits on one.
        let bucket = |reason: ReservedReason| {
            let mut names: Vec<&str> = reg
                .iter()
                .filter(|v| v.reserved_reason == Some(reason))
                .map(|v| v.longname)
                .collect();
            names.sort_unstable();
            names
        };
        assert_eq!(
            bucket(ReservedReason::NeedsChartEditing),
            [
                "add-mark",
                "change-mark-type",
                "cycle-colour-scheme",
                "remove-mark"
            ]
        );
        assert_eq!(
            bucket(ReservedReason::NeedsPlotFocus),
            [
                "dive-in",
                "focus-next-sibling",
                "focus-prev-sibling",
                "pop-out"
            ]
        );
        assert_eq!(
            ReservedReason::NeedsChartEditing.reason(),
            "Needs chart editing from the keyboard, which is not built yet"
        );
        assert_eq!(
            ReservedReason::NeedsPlotFocus.reason(),
            "Needs moving between charts from the keyboard, which is not built yet"
        );
        // Every reserved verb is unbound and unscored; every bound verb is scored.
        for v in &reg {
            if v.is_reserved() {
                assert!(
                    v.binding_specs.is_empty(),
                    "reserved {} is bound",
                    v.longname
                );
                assert!(v.scores.is_none(), "reserved {} is scored", v.longname);
                assert!(
                    v.reserved_reason.is_some(),
                    "reserved {} has no reason",
                    v.longname
                );
            } else {
                assert_eq!(
                    v.is_bound(),
                    v.scores.is_some(),
                    "active {} must be scored iff bound",
                    v.longname
                );
                assert!(
                    v.reserved_reason.is_none(),
                    "active {} has a reserved reason",
                    v.longname
                );
            }
        }
    }

    #[test]
    fn longname_snapshot_is_stable() {
        // A committed snapshot of longnames: any add/remove/rename is a deliberate
        // change that must update this list (stability guard).
        // The operations' verbs are left out: each joins the registry when its
        // operation is built, and `operations.rs` is the list of them.
        let got: Vec<&str> = registry()
            .iter()
            .map(|v| v.longname)
            .filter(|name| {
                !crate::operations::is_operation_verb(name)
                    && !crate::operations::is_operator_verb(name)
            })
            .collect();
        let expected = [
            "dive-in",
            "pop-out",
            "focus-next-sibling",
            "focus-prev-sibling",
            "toggle-focus",
            "focus-jump",
            "open-palette",
            "open-help",
            "clear-selection",
            "keep-selection-as-filter",
            "pan-left",
            "pan-right",
            "pan-up",
            "pan-down",
            "zoom-in",
            "zoom-out",
            "cycle-axis-lock",
            "reset-extent",
            "reload-spec",
            "reload-data",
            "open-home",
            "open",
            "new-protocol",
            "open-preferences",
            "open-downloaded-assets",
            "open-credentials",
            "quit",
            "toggle-presentation",
            "save-spec",
            "save-protocol",
            "rename-protocol",
            "untrust-protocol",
            "run-protocol",
            "run-protocol-tests",
            "copy-chart-picture",
            "export-chart-picture",
            "share",
            "save-rows-excel",
            "save-rows-csv",
            "share-protocol",
            "export-report-pdf",
            "early-access-publish",
            "early-access-schedule",
            "early-access-collaborate",
            "early-access-dataset",
            "cycle-colour-scheme",
            "filter-view",
            "cross-filter-all",
            "toggle-point-select",
            "set-param",
            "change-mark-type",
            "add-mark",
            "set-channel",
            "change-chart",
            "remove-mark",
            "undo",
            "step-back",
            "protocol-producer",
            "protocol-consumer",
            "protocol-sibling-next",
            "protocol-sibling-prev",
            "toggle-fold",
            "protocol-drill-in",
            "protocol-drill-out",
            "open-steps-sheet",
            "fit-graph",
            "flip-flow",
            "yank-address",
            "remove-step",
            "pick-step",
            "open-sources-browser",
            "paste-table",
            "organise-joins",
            "put-column-on-x",
            "put-column-on-y",
            "put-column-on-colour",
            "go-to-mark-cell",
            "go-to-x-cell",
            "go-to-y-cell",
            "go-to-colour-cell",
            "go-to-label-cell",
            "go-to-size-cell",
            "add-shelf-layer",
            "move-shelf-next-row",
            "move-shelf-prev-row",
            "move-shelf-left",
            "move-shelf-right",
            "set-shelf-setting-to-auto",
            "narrow-shelf-list",
            "turn-shelf-list",
            "keep-shelf-choice",
            "back-out-of-shelf",
            "move-cursor-down",
            "move-cursor-up",
            "move-cursor-left",
            "move-cursor-right",
            "filter-rows-at-cursor",
            "sort-rows-at-cursor",
            "copy-cell",
            "copy-row",
            "copy-column",
            "copy-rows",
            "mark-row-selected",
            "mark-row-flagged",
            "mark-row-starred",
            "mark-rows-shown",
            "show-marked-rows",
            "add-check",
            "derive-by-example",
            "add-command-step",
            "move-version-cursor-down",
            "move-version-cursor-up",
            "step-back-to-version",
            "return-to-now",
            "pick-next-table",
            "pick-previous-table",
            "add-table-to-pick",
            "take-picked-table",
            "back-out-of-pick",
            "toggle-outline-rail",
            "cycle-spine-width",
            "show-connect-tab",
            "show-shape-tab",
            "show-model-tab",
            "show-publish-tab",
            "show-context-tab",
            "toggle-ribbon",
            "show-stored-values",
            "show-grid",
            "show-chart",
            "new-chart",
            "rename-chart",
            "add-chart-to-dashboard",
            "relate",
            "quick-open",
            "toggle-inspector-rail",
            "split-canvas",
            "toggle-console",
            "next-place",
            "prev-place",
            "close-place",
            "open-chart-versions",
            "open-protocol-versions",
            "open-run-log",
            "open-run-quality",
            "open-protocol-tests",
            "toggle-gallery",
            "cycle-model-view",
            "show-model-diagram",
            "show-model-list",
            "show-model-file",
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
            "rediscover-model",
            "move-browser-cursor-down",
            "move-browser-cursor-up",
            "go-up-a-folder",
            "go-in-or-add",
            "add-sources",
            "mark-or-accept",
            "next-browser-pane",
            "type-glob",
            "sort-browser-list",
            "fill-browser-with-preview",
            "switch-folder-preview",
            "close-sources-browser",
        ];
        assert_eq!(got, expected);
    }

    #[test]
    fn every_verb_declares_a_tier_and_only_data_writes_durably() {
        // The durability taxonomy's REQUIRED field: every verb carries a tier,
        // and exactly the Data tier writes the durable protocol document.
        // Navigation/fold/pane/meta verbs are View; the spec-edit + object verbs
        // that name a dotted address (and undo, which rewrites the document) are
        // Data.
        let reg = registry();
        let durable: Vec<&str> = reg
            .iter()
            .filter(|v| v.tier.is_logged())
            .map(|v| v.longname)
            .collect();
        // The Data-tier set is exactly the addressed spec-edit verbs plus undo,
        // the put-a-column-on-a-channel verbs, the shelf's keep and added layer, the
        // Versions panel's step back and the spine's step removal, which Save
        // writes, the model pane's reshape verbs, which write the Ossie file,
        // and the sources browser's two adds, which write the source into the
        // Protocol at once.
        let mut got = durable.clone();
        got.sort_unstable();
        let mut expected = vec![
            "change-mark-type",
            "add-mark",
            "set-channel",
            "change-chart",
            "remove-mark",
            "undo",
            "filter-view",
            "cross-filter-all",
            "toggle-point-select",
            "set-param",
            "yank-address",
            "put-column-on-x",
            "put-column-on-y",
            "put-column-on-colour",
            "add-shelf-layer",
            "keep-shelf-choice",
            "set-shelf-setting-to-auto",
            "step-back-to-version",
            "remove-step",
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
            "rediscover-model",
            "go-in-or-add",
            "add-sources",
        ];
        expected.sort_unstable();
        assert_eq!(got, expected, "only durable-writing (Data) verbs write");
        // Every protocol MOTION verb is View-tier (a fold/nav is never logged).
        for name in [
            "protocol-producer",
            "protocol-consumer",
            "protocol-sibling-next",
            "protocol-sibling-prev",
            "toggle-fold",
            "protocol-drill-in",
            "protocol-drill-out",
            "open-steps-sheet",
            "pick-step",
            "fit-graph",
            "flip-flow",
        ] {
            let v = reg.iter().find(|v| v.longname == name).unwrap();
            assert_eq!(
                v.tier,
                CommandTier::View,
                "{name} is a view command, never logged"
            );
        }
    }

    #[test]
    fn undo_is_a_durable_write_never_a_view_change() {
        // The undo-barrier invariant. Undo carries a durable spec edit (it
        // rewrites the protocol document by popping the edit stack), so it must
        // sit on the durable side of the barrier — Data tier — and never be
        // tagged View. A View-tagged undo could be treated as a mere view change
        // and slip across a durable-write barrier, which is the bug this guards.
        let reg = registry();
        let undo = reg
            .iter()
            .find(|v| v.longname == "undo")
            .expect("undo is registered");
        assert_eq!(
            undo.drives,
            Drives::SpecEdit,
            "undo drives a structural spec edit"
        );
        assert_eq!(
            undo.tier,
            CommandTier::Data,
            "undo writes durably, so it is Data-tier, never View"
        );
        assert!(
            undo.tier.is_logged(),
            "a durable-write verb reports it writes the durable document"
        );
        // Cross-check the whole taxonomy: no verb that drives a structural spec
        // edit may be tagged View — a durable write is never a view change.
        for v in reg.iter().filter(|v| v.drives == Drives::SpecEdit) {
            assert_eq!(
                v.tier,
                CommandTier::Data,
                "{} drives a spec edit, so it must be Data-tier (durable)",
                v.longname
            );
        }
    }

    #[test]
    fn protocol_altitude_verbs_are_scoped_to_protocol_only() {
        // Protocol verbs never leak into the chart grammar: they apply at
        // Protocol and nowhere else.
        let reg = registry();
        for v in reg.iter().filter(|v| {
            v.longname.starts_with("protocol-")
                || v.longname == "toggle-fold"
                || v.longname == "open-steps-sheet"
                || v.longname == "pick-step"
                || v.longname == "fit-graph"
                || v.longname == "flip-flow"
                || v.longname == "yank-address"
                || v.longname == "organise-joins"
        }) {
            assert_eq!(
                v.scope_applicability,
                vec![Altitude::Protocol],
                "{} is protocol-only",
                v.longname
            );
            assert!(
                !v.applies_at(Altitude::View),
                "{} must not fire at View",
                v.longname
            );
            assert!(
                !v.applies_at(Altitude::Dashboard),
                "{} must not fire at Dashboard",
                v.longname
            );
        }
    }

    #[test]
    fn producers_take_only_the_registry() {
        // The three producers each derive purely from the registry.
        let reg = registry();
        let keys = keymap_bindings(&reg);
        let corpus = palette_corpus(&reg);
        let help = help_sheet(&reg);
        // The palette enumerates the whole registry, reserved verbs included;
        // the help sheet the built, bound ones.
        assert_eq!(corpus.len(), reg.len());
        assert_eq!(
            help.len(),
            reg.iter()
                .filter(|v| !v.is_reserved() && v.is_bound())
                .count()
        );
        // The keymap contains only bound verbs' keystrokes.
        let bound_count: usize = reg.iter().map(|v| v.binding_specs.len()).sum();
        assert_eq!(keys.len(), bound_count);
        // open-palette contributes its two-key twin (bare space + cmd-shift-p).
        let palette_keys: Vec<_> = keys
            .iter()
            .filter(|k| k.longname == "open-palette")
            .collect();
        assert_eq!(palette_keys.len(), 2);
    }

    #[test]
    fn the_shelf_context_carries_a_verb_for_each_of_the_shelfs_keys() {
        let reg = registry();
        let bound = keymap_bindings(&reg);
        let in_shelf = |keys: &str| -> Vec<&'static str> {
            bound
                .iter()
                .filter(|b| b.context == BindingContext::Shelf && b.keystrokes == keys)
                .map(|b| b.longname)
                .collect()
        };
        let expected = [
            // The mark, x, y and colour cells.
            ("m", "go-to-mark-cell"),
            ("x", "go-to-x-cell"),
            ("y", "go-to-y-cell"),
            ("c", "go-to-colour-cell"),
            ("t", "go-to-label-cell"),
            ("s", "go-to-size-cell"),
            // Another mark over the chart.
            ("a", "add-shelf-layer"),
            // The next and previous row.
            ("j", "move-shelf-next-row"),
            ("down", "move-shelf-next-row"),
            ("k", "move-shelf-prev-row"),
            ("up", "move-shelf-prev-row"),
            // The cell or value beside.
            ("h", "move-shelf-left"),
            ("left", "move-shelf-left"),
            ("l", "move-shelf-right"),
            ("right", "move-shelf-right"),
            // A settings row put back to auto.
            ("backspace", "set-shelf-setting-to-auto"),
            // Narrowing, keeping, and backing out one level.
            ("/", "narrow-shelf-list"),
            // The list turned: columns, settings.
            ("tab", "turn-shelf-list"),
            ("enter", "keep-shelf-choice"),
            ("escape", "back-out-of-shelf"),
        ];
        for (keys, longname) in expected {
            assert_eq!(in_shelf(keys), vec![longname], "Shelf context, `{keys}`");
            let verb = reg.iter().find(|v| v.longname == longname).unwrap();
            assert!(!verb.help.is_empty(), "{longname} has no help line");
            let scores = verb
                .scores
                .as_ref()
                .unwrap_or_else(|| panic!("{longname} has no scores"));
            for score in [scores.frequency, scores.mnemonic, scores.convention] {
                assert!((1..=5).contains(&score), "{longname} score {score}");
            }
            assert!(
                !scores.motor_note.is_empty(),
                "{longname} has no motor note"
            );
        }
        // The context holds these bindings and `undo`'s two; a stray binding
        // would be a key the help sheet lists that nothing here accounts for.
        let in_shelf_count = bound
            .iter()
            .filter(|b| b.context == BindingContext::Shelf)
            .count();
        assert_eq!(in_shelf_count, expected.len() + 2, "Shelf bindings");
    }

    #[test]
    fn the_grid_context_moves_the_cursor_a_cell_on_each_of_its_keys() {
        let reg = registry();
        let bound = keymap_bindings(&reg);
        let in_grid = |keys: &str| -> Vec<&'static str> {
            bound
                .iter()
                .filter(|b| b.context == BindingContext::Grid && b.keystrokes == keys)
                .map(|b| b.longname)
                .collect()
        };
        let expected = [
            ("j", "move-cursor-down"),
            ("down", "move-cursor-down"),
            ("k", "move-cursor-up"),
            ("up", "move-cursor-up"),
            ("h", "move-cursor-left"),
            ("left", "move-cursor-left"),
            ("l", "move-cursor-right"),
            ("right", "move-cursor-right"),
            ("w", "filter-rows-at-cursor"),
            ("shift-w", "keep-selection-as-filter"),
            ("o", "sort-rows-at-cursor"),
            ("cmd-c", "copy-cell"),
            (",", "copy-row"),
            ("|", "copy-column"),
            ("*", "copy-rows"),
            ("1", "mark-row-selected"),
            ("2", "mark-row-flagged"),
            ("3", "mark-row-starred"),
            ("4", "mark-rows-shown"),
            ("5", "show-marked-rows"),
            ("shift-c", "add-check"),
            ("shift-b", "derive-by-example"),
        ];
        // Each built operation's key in the grid, read from its own entry.
        let operations = crate::operations::operation_verbs();
        let mut expected: Vec<(&str, &str)> = expected.to_vec();
        for verb in &operations {
            for spec in &verb.binding_specs {
                if spec.context == BindingContext::Grid {
                    expected.push((spec.keystrokes, verb.longname));
                }
            }
        }
        for (keys, longname) in expected.iter().copied() {
            assert_eq!(in_grid(keys), vec![longname], "Grid context, `{keys}`");
            let verb = reg.iter().find(|v| v.longname == longname).unwrap();
            assert_eq!(verb.tier, CommandTier::View, "{longname} writes nothing");
            let scores = verb
                .scores
                .as_ref()
                .unwrap_or_else(|| panic!("{longname} has no scores"));
            for score in [scores.frequency, scores.mnemonic, scores.convention] {
                assert!((1..=5).contains(&score), "{longname} score {score}");
            }
        }
        // Exactly these: a stray binding in the context would be a key the
        // grid answers that nothing here accounts for.
        let in_grid_count = bound
            .iter()
            .filter(|b| b.context == BindingContext::Grid)
            .count();
        assert_eq!(in_grid_count, expected.len(), "Grid bindings");
    }

    #[test]
    fn the_versions_context_moves_the_cursor_steps_back_and_returns_to_now() {
        let reg = registry();
        let bound = keymap_bindings(&reg);
        let in_versions = |keys: &str| -> Vec<&'static str> {
            bound
                .iter()
                .filter(|b| b.context == BindingContext::Versions && b.keystrokes == keys)
                .map(|b| b.longname)
                .collect()
        };
        let expected = [
            ("j", "move-version-cursor-down"),
            ("down", "move-version-cursor-down"),
            ("k", "move-version-cursor-up"),
            ("up", "move-version-cursor-up"),
            ("enter", "step-back-to-version"),
            ("escape", "return-to-now"),
            ("p", "open-protocol-versions"),
        ];
        for (keys, longname) in expected {
            assert_eq!(
                in_versions(keys),
                vec![longname],
                "Versions context, `{keys}`"
            );
            let verb = reg.iter().find(|v| v.longname == longname).unwrap();
            assert!(!verb.help.is_empty(), "{longname} has no help line");
            let scores = verb
                .scores
                .as_ref()
                .unwrap_or_else(|| panic!("{longname} has no scores"));
            for score in [scores.frequency, scores.mnemonic, scores.convention] {
                assert!((1..=5).contains(&score), "{longname} score {score}");
            }
        }
        // The step back is written by Save, so it is a Data verb; the cursor and
        // the way back to now write nothing.
        for (longname, tier) in [
            ("move-version-cursor-down", CommandTier::View),
            ("move-version-cursor-up", CommandTier::View),
            ("step-back-to-version", CommandTier::Data),
            ("return-to-now", CommandTier::View),
        ] {
            let verb = reg.iter().find(|v| v.longname == longname).unwrap();
            assert_eq!(verb.tier, tier, "{longname}'s tier");
        }
        let in_versions_count = bound
            .iter()
            .filter(|b| b.context == BindingContext::Versions)
            .count();
        assert_eq!(in_versions_count, expected.len(), "Versions bindings");
    }

    #[test]
    fn the_spine_pick_context_moves_adds_takes_and_backs_out() {
        let reg = registry();
        let bound = keymap_bindings(&reg);
        let in_pick = |keys: &str| -> Vec<&'static str> {
            bound
                .iter()
                .filter(|b| b.context == BindingContext::SpinePick && b.keystrokes == keys)
                .map(|b| b.longname)
                .collect()
        };
        let expected = [
            ("j", "pick-next-table"),
            ("down", "pick-next-table"),
            ("k", "pick-previous-table"),
            ("up", "pick-previous-table"),
            ("space", "add-table-to-pick"),
            ("enter", "take-picked-table"),
            ("escape", "back-out-of-pick"),
        ];
        for (keys, longname) in expected {
            assert_eq!(in_pick(keys), vec![longname], "SpinePick context, `{keys}`");
            let verb = reg.iter().find(|v| v.longname == longname).unwrap();
            assert!(!verb.help.is_empty(), "{longname} has no help line");
            // The pick begins an operation and records nothing: the operation's
            // own Enter keeps its step, and Save writes it.
            assert_eq!(verb.tier, CommandTier::View, "{longname}'s tier");
            assert_eq!(verb.drives, Drives::Navigation, "{longname} drives");
            let scores = verb
                .scores
                .as_ref()
                .unwrap_or_else(|| panic!("{longname} has no scores"));
            for score in [scores.frequency, scores.mnemonic, scores.convention] {
                assert!((1..=5).contains(&score), "{longname} score {score}");
            }
        }
        let in_pick_count = bound
            .iter()
            .filter(|b| b.context == BindingContext::SpinePick)
            .count();
        assert_eq!(in_pick_count, expected.len(), "SpinePick bindings");
    }

    /// The sources browser's table of keys, each row bound in the Browser
    /// context to one verb at the browser's altitude, with the arrows as the
    /// twins of `h` `j` `k` `l`. `l` and `Enter` are one verb, since they are one
    /// action: into a folder, or add the file.
    #[test]
    fn the_browser_context_carries_a_verb_for_each_of_the_browsers_keys() {
        let reg = registry();
        let bound = keymap_bindings(&reg);
        let in_browser = |keys: &str| -> Vec<&'static str> {
            bound
                .iter()
                .filter(|b| b.context == BindingContext::Browser && b.keystrokes == keys)
                .map(|b| b.longname)
                .collect()
        };
        let expected = [
            ("j", "move-browser-cursor-down"),
            ("down", "move-browser-cursor-down"),
            ("k", "move-browser-cursor-up"),
            ("up", "move-browser-cursor-up"),
            ("h", "go-up-a-folder"),
            ("left", "go-up-a-folder"),
            ("l", "go-in-or-add"),
            ("right", "go-in-or-add"),
            ("enter", "go-in-or-add"),
            ("a", "add-sources"),
            ("space", "mark-or-accept"),
            ("tab", "next-browser-pane"),
            ("/", "type-glob"),
            ("s", "sort-browser-list"),
            ("g t", "fill-browser-with-preview"),
            ("v", "switch-folder-preview"),
            ("escape", "close-sources-browser"),
        ];
        for (keys, longname) in expected {
            assert_eq!(
                in_browser(keys),
                vec![longname],
                "Browser context, `{keys}`"
            );
            let verb = reg.iter().find(|v| v.longname == longname).unwrap();
            assert_eq!(
                verb.scope_applicability,
                vec![Altitude::Browser],
                "{longname} applies in the browser alone"
            );
            assert!(!verb.help.is_empty(), "{longname} has no help line");
            let scores = verb
                .scores
                .as_ref()
                .unwrap_or_else(|| panic!("{longname} has no scores"));
            for score in [scores.frequency, scores.mnemonic, scores.convention] {
                assert!((1..=5).contains(&score), "{longname} score {score}");
            }
        }
        // The two that add sources write the Protocol at once; the rest change
        // what the browser shows and write nothing.
        for (_, longname) in expected {
            let tier = reg.iter().find(|v| v.longname == longname).unwrap().tier;
            let adds = ["go-in-or-add", "add-sources"].contains(&longname);
            assert_eq!(tier.is_logged(), adds, "{longname}'s tier");
        }
        let in_browser_count = bound
            .iter()
            .filter(|b| b.context == BindingContext::Browser)
            .count();
        assert_eq!(in_browser_count, expected.len(), "Browser bindings");
        // And no verb outside the context applies at the browser's altitude.
        for v in reg.iter().filter(|v| v.applies_at(Altitude::Browser)) {
            assert!(
                v.binding_specs
                    .iter()
                    .all(|b| b.context == BindingContext::Browser),
                "{} applies in the browser but binds elsewhere",
                v.longname
            );
        }
    }

    #[test]
    fn set_channels_help_line_names_the_shelf_not_an_argument_overlay() {
        let reg = registry();
        let help = reg
            .iter()
            .find(|v| v.longname == "set-channel")
            .unwrap()
            .help;
        assert!(help.contains("shelf"), "set-channel help: {help}");
        assert!(
            !help.contains("overlay") && !help.contains("prompts"),
            "set-channel help still names an overlay: {help}"
        );
    }

    #[test]
    fn no_two_verbs_in_one_context_share_a_keystroke_sequence() {
        let bound = keymap_bindings(&registry());
        // `BindingContext` is not `Hash`, so this is a plain pairwise scan.
        for (i, a) in bound.iter().enumerate() {
            for b in &bound[i + 1..] {
                assert!(
                    !(a.context == b.context && a.keystrokes == b.keystrokes),
                    "{} and {} both bind `{}` in {:?}",
                    a.longname,
                    b.longname,
                    a.keystrokes,
                    a.context
                );
            }
        }
    }

    #[test]
    fn v_binding_is_unique_in_model_scope() {
        let reg = registry();
        let at_model: Vec<&VerbEntry> = reg
            .iter()
            .filter(|v| v.applies_at(Altitude::Model))
            .collect();
        let on_v: Vec<&str> = at_model
            .iter()
            .filter(|v| v.binding_specs.iter().any(|b| b.keystrokes == "v"))
            .map(|v| v.longname)
            .collect();
        assert_eq!(on_v, ["cycle-model-view"]);
        let cycle = reg
            .iter()
            .find(|v| v.longname == "cycle-model-view")
            .unwrap();
        assert_eq!(cycle.scope_applicability, vec![Altitude::Model]);
        assert_eq!(cycle.tier, CommandTier::View);
        assert_eq!(cycle.drives, Drives::Presentation);
        assert!(cycle.scores.is_some());
        // No other verb binds `v` in the context the model's verbs resolve in.
        let in_workspace: Vec<&str> = reg
            .iter()
            .filter(|v| {
                v.binding_specs
                    .iter()
                    .any(|b| b.keystrokes == "v" && b.context == BindingContext::Workspace)
            })
            .map(|v| v.longname)
            .collect();
        assert_eq!(in_workspace, ["cycle-model-view"]);
        // The model's verbs stay at the model altitude, and h j k l are not theirs.
        // The ribbon's verbs, the node's activities and quick open are the
        // window's, at every altitude the ribbon is drawn over, the model's
        // among them.
        for v in at_model.iter().filter(|v| {
            !crate::ribbon::RIBBON_VERBS.contains(&v.longname)
                && !crate::activity::ACTIVITY_VERBS.contains(&v.longname)
                && v.longname != "quick-open"
        }) {
            assert_eq!(
                v.scope_applicability,
                vec![Altitude::Model],
                "{}",
                v.longname
            );
            for b in &v.binding_specs {
                assert!(
                    !["h", "j", "k", "l"].contains(&b.keystrokes),
                    "{} rebinds {}",
                    v.longname,
                    b.keystrokes
                );
            }
        }
    }

    #[test]
    fn the_model_reshape_verbs_write_durably_on_keys_of_their_own() {
        let reg = registry();
        let reshape = [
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
            "rediscover-model",
        ];
        let mut keys: Vec<&str> = Vec::new();
        for name in reshape {
            let v = reg
                .iter()
                .find(|v| v.longname == name)
                .unwrap_or_else(|| panic!("{name} is registered"));
            assert_eq!(v.tier, CommandTier::Data, "{name} writes the Ossie file");
            assert_eq!(v.drives, Drives::SpecEdit, "{name}");
            assert_eq!(v.status, VerbStatus::Built, "{name}");
            assert_eq!(v.scope_applicability, vec![Altitude::Model], "{name}");
            assert!(v.scores.is_some(), "{name} is scored");
            assert!(!v.help.is_empty(), "{name} has a help line");
            for b in &v.binding_specs {
                assert_eq!(b.context, BindingContext::Workspace, "{name}");
                assert!(
                    !["h", "j", "k", "l", "v", "1", "2", "3"].contains(&b.keystrokes),
                    "{name} takes {}, which motion or the view verbs hold",
                    b.keystrokes
                );
                keys.push(b.keystrokes);
            }
        }
        // No two verbs at the model altitude share a key.
        let mut at_model: Vec<&str> = reg
            .iter()
            .filter(|v| v.applies_at(Altitude::Model))
            .flat_map(|v| v.binding_specs.iter().map(|b| b.keystrokes))
            .collect();
        let all = at_model.len();
        at_model.sort_unstable();
        at_model.dedup();
        assert_eq!(at_model.len(), all, "a key repeats at the model altitude");
        assert_eq!(keys.len(), reshape.len(), "one key each");
    }

    #[test]
    fn the_help_sheet_lists_built_verbs_only() {
        let reg = registry();
        let rows = help_sheet(&reg);
        assert!(rows
            .iter()
            .all(|r| r.reserved_reason.is_none() && !r.keys.is_empty()));
        assert_eq!(
            rows.len(),
            reg.iter()
                .filter(|v| !v.is_reserved() && v.is_bound())
                .count()
        );
        assert!(rows.len() < reg.len(), "the registry reserves no verb");
    }

    #[test]
    fn every_verb_has_a_unique_label_in_sentence_case() {
        let reg = registry();
        let mut seen = std::collections::HashSet::new();
        for v in &reg {
            let first = v.label.chars().next();
            assert!(
                first.is_some_and(char::is_uppercase),
                "{}'s label {:?} does not open with a capital",
                v.longname,
                v.label
            );
            assert!(
                !v.label.ends_with(['.', '…', ' ']) && !v.label.contains('{'),
                "{}'s label {:?} is punctuated",
                v.longname,
                v.label
            );
            // Sentence case: after the first word, a capital opens a name
            // (Protocol, Brightfield, Ossie, Excel, Splink, CSV, JSON, Parquet, PDF, XML,
            // HTML, RSS, Atom, YAML, US, a Google Sheet / Google Sheets, OpenDocument,
            // Data Package, SAS, SPSS, Stata, Windows, Python, JavaScript, TypeScript, R,
            // Surprise, YDF, SVM) and no other word.
            for word in v.label.split(' ').skip(1) {
                let word = word.trim_end_matches(',');
                assert!(
                    !word.starts_with(char::is_uppercase)
                        || [
                            "Protocol",
                            "Brightfield",
                            "Ossie",
                            "Excel",
                            "CSV",
                            "JSON",
                            "Parquet",
                            "PDF",
                            "XML",
                            "US",
                            "Splink",
                            "HTML",
                            "RSS",
                            "Atom",
                            "YAML",
                            "Google",
                            "Sheet",
                            "Sheets",
                            "OpenDocument",
                            "Data",
                            "Package",
                            "SAS",
                            "SPSS",
                            "Stata",
                            "Windows",
                            "HTTP",
                            "REST",
                            "API",
                            "Python",
                            "JavaScript",
                            "TypeScript",
                            "R",
                            "Surprise",
                            "YDF",
                            "SVM"
                        ]
                        .contains(&word),
                    "{}'s label {:?} is in title case",
                    v.longname,
                    v.label
                );
            }
            assert!(seen.insert(v.label), "two verbs are labelled {:?}", v.label);
        }
    }

    #[test]
    fn every_declared_sentence_reads_as_a_sentence() {
        let mut sentences = 0;
        for v in registry() {
            for requirement in v.needs {
                sentences += 1;
                let sentence = requirement.sentence(v.label);
                assert!(
                    sentence.ends_with('.') && !sentence.contains('{'),
                    "{} says {sentence:?}",
                    v.longname
                );
                assert!(
                    sentence.starts_with(char::is_uppercase),
                    "{} says {sentence:?}",
                    v.longname
                );
            }
        }
        assert!(sentences > 0, "no verb declares a need");
    }

    #[test]
    fn a_reserved_verb_declares_no_need() {
        // A reserved verb says its reason, the feature it waits on; a need is
        // an input a built command lacks.
        for v in registry().iter().filter(|v| v.is_reserved()) {
            assert!(
                v.needs.is_empty(),
                "reserved {} declares a need",
                v.longname
            );
        }
    }

    #[test]
    fn pick_step_binds_s_in_protocol_without_colliding_with_grid_split_column() {
        let reg = registry();
        let pick_step = reg
            .iter()
            .find(|v| v.longname == "pick-step")
            .expect("pick-step must be registered");
        assert_eq!(pick_step.binding_specs.len(), 1);
        assert_eq!(pick_step.binding_specs[0].keystrokes, "s");
        assert_eq!(pick_step.binding_specs[0].context, BindingContext::Protocol);
        assert_eq!(pick_step.scope_applicability, vec![Altitude::Protocol]);
        assert_eq!(pick_step.tier, CommandTier::View);
        assert_eq!(pick_step.needs, NEEDS_ASSET);
        assert_eq!(
            pick_step
                .scores
                .as_ref()
                .map(|s| (s.frequency, s.mnemonic, s.convention)),
            Some((3, 5, 3))
        );

        let split_column = reg
            .iter()
            .find(|v| v.longname == "split-column")
            .expect("split-column must remain registered");
        assert!(split_column
            .binding_specs
            .iter()
            .any(|b| b.keystrokes == "s" && b.context == BindingContext::Grid));

        let proto_s: Vec<&str> = reg
            .iter()
            .filter(|v| {
                v.binding_specs
                    .iter()
                    .any(|b| b.keystrokes == "s" && b.context == BindingContext::Protocol)
            })
            .map(|v| v.longname)
            .collect();
        assert_eq!(proto_s, vec!["pick-step"]);
    }
}

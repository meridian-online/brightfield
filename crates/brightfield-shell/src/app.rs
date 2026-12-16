//! The chart view — the composited Vello dashboard, expressed as two
//! [`Item`](brightfield_workbench::Item)s on the workbench shell contract.
//!
//! This file declares the view and nothing around it. The window, the top bar
//! and the frame loop belong to [`crate::window::MeridianApp`], which draws
//! this view and the protocol view from one `eframe::App`; what is here is the
//! document the two panes share, the registry that is the single declaration
//! of the view's shape, and the controls rail. The chart pane itself is
//! [`crate::chart_item::ChartItem`], in its own module — one implementation
//! parameterised by mark kind, with the gesture seam and the margin legend
//! beside it.
//!
//! # What this file no longer does
//!
//! - **It no longer draws a pane header.** The right-hand panel used to open
//!   with a hand-written `RichText::new("Controls").strong()` — a pane naming
//!   itself, in a treatment nothing else in the product used. The pane declares
//!   the name now and the shell draws the band.
//! - **It no longer hand-places a side panel.** `Panel::right(…).exact_size(180.0)`
//!   is a [`Slot::Rail`](brightfield_workbench::registry::Slot::Rail) with a share, so the dock lays it out, the user can
//!   resize it, and — once the workspace shell can perform the verb — close and
//!   reopen it.
//! - **It no longer declares its window's geometry at all.** `window_size` said
//!   the rail cost 214 logical points while `main.rs` said 200, and both were
//!   pixel constants beside a panel declared at 180. All three went when
//!   [`chart_window_size`](crate::window::chart_window_size) derived the window
//!   from the controls rail's declared share; the derivation itself now lives
//!   with the window it
//!   sizes, next to the protocol view's, because one window has one answer.
//! - **It no longer owns a shell.** `ShellState` and `draw_shell` were this
//!   view's half of a two-`eframe::App` fork that made it structurally
//!   impossible for the chart and the DAG to share a window. Both are gone.
//! - **It no longer spells its own spacing.** Two bare `add_space(6.0)` calls in
//!   the rail are gone — the pane frame's padding comes from the spacing ladder.
//!
//! Two categories the protocol increment deleted **do not exist here**, and
//! saying so is more useful than inventing a deletion to match its shape:
//!
//! - **No hardcoded light-mode ink.** Both colours this file resolves — the
//!   raster's base tone and the crosshair ink — were already `match mode` arms
//!   over `INK_LIGHT`/`INK_DARK`. (The chart *raster* is a different matter:
//!   `brightfield-render`'s `axis`, `grid`, `legend`, `scene`, `text` and `mark`
//!   name `INK_LIGHT` unconditionally, so the plotted chart is light ink in both
//!   modes. That is the chart-side twin of the DAG raster fix, it is fourteen
//!   call sites in another crate, and it is not this file.)
//! - **No bespoke selection or focus treatment.** The surface *is* selectable
//!   now — a brush is a selection — and the treatment is still nobody's own:
//!   the transient gesture wears the design system's overlay token group and
//!   keyboard focus wears `meridian-egui`'s one ring, both in
//!   [`crate::chart_item`], neither invented here.
//!
//! What this surface *did* lack entirely is an empty state — a spec that
//! composed nothing would have rendered chrome and a blank rectangle. Both panes
//! declare one now, and [`brightfield_workbench::audit`] is what makes that true
//! rather than remembered.

mod controls;
mod editor;
mod interact;
mod navigation;
mod panes;
mod save;
mod shelf_edit;

use std::collections::{BTreeMap, BTreeSet};

use brightfield_engine::ColumnProfile;
use brightfield_render::canvas_host::{ChartSurface, Color, PixelSize};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::edit::ChartEdit;
use brightfield_spec::layout::{plot_scale_key, Rect as SpecRect};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::item::ModuleHost;
use brightfield_workbench::registry::{ChartKindId, ChartKindRegistry, Field};
use brightfield_workbench::{Activity, ActivityLog, PaneKey};
use meridian_design::semantic;

use crate::canvas::{CanvasSlot, EguiCanvasHost, EguiChartFrame};
use crate::chart_kinds;
use crate::design::Mode;
use crate::interval_drag::IntervalDrags;
use crate::navigation::{AxisLock, NavGesture};
use crate::one_step::ColumnFacts;
use crate::pipeline::{Composed, LiveDashboard};
use crate::watch::FileWatcher;

use controls::CHART_PANE;
pub use controls::{chart_registry, chart_registry_with, publish_item_ids, CHART, CONTROLS};
pub use editor::{EditorDrawn, Making, PendingWork};
pub use interact::GRID_CONTRIBUTOR;
pub use panes::{
    page_offset, plot_window_rect, AxisChromeDrawn, AxisHoverDrawn, AxisRowValues, GridLayout,
    GridScale, GridScaleSwitchDrawn, GridSort, HoverReadout, LayoutSwitchDrawn,
    NormaliseSwitchDrawn, PaneSplit, PaneViews, RegionsSwitchDrawn, ScaleSwitchDrawn,
    ShelfListState, SortField, UnmatchedNoteDrawn, MIN_CHART_EXTENT,
};
pub use save::{ChartSaveError, NO_STORE, VERSION_REFUSED};
use save::{SteppedBack, VersionShown};
pub use shelf_edit::NAMED_CHARTS_REFUSAL;
use shelf_edit::{ShelfLoad, ShelfPreview, ShelfUndo, ShelfWorker};

// ---------------------------------------------------------------------------
// ChartDoc — the state every pane in this view shares.
// ---------------------------------------------------------------------------

/// The headline over a fault the engine itself reported — a mark it would not
/// run, or a re-composite that produced nothing and left the previous picture
/// standing.
const ENGINE_REFUSED: &str = "The chart is missing data the engine refused to query";

/// **What is wrong with the picture on screen** — one banner's worth of it.
///
/// A headline and the line under it, together, because they are read together
/// and a caller that could take one without the other would eventually put the
/// wrong headline over the right detail. See [`ChartDoc::chart_fault`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartFault {
    /// What happened, in the reader's terms — the banner's title.
    pub title: String,
    /// The supporting text, whole: the engine's own words where they help,
    /// the gesture's where they help more.
    pub detail: String,
    /// What the banner says under the title: `detail` where it is
    /// Brightfield's own words, kept whole, and the first line of the
    /// engine's words ([`banner_error`]) where it is theirs.
    pub said: String,
    /// The engine's whole text, written to the log once, when its banner is
    /// raised. `None` where `detail` is Brightfield's own words, or was
    /// written to the log where it was made.
    pub log: Option<String>,
}

impl ChartFault {
    /// A fault in Brightfield's own words: the banner says `detail` whole.
    #[must_use]
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self {
            title: title.into(),
            said: detail.clone(),
            detail,
            log: None,
        }
    }

    /// A fault in the engine's words: the banner says the first line of
    /// `error`, and the log takes it whole as the banner is raised.
    #[must_use]
    pub fn engine(title: impl Into<String>, error: impl Into<String>) -> Self {
        let detail = error.into();
        Self {
            title: title.into(),
            said: banner_error(&detail),
            log: Some(detail.clone()),
            detail,
        }
    }
}

/// The most characters of an engine's error a banner's body says.
pub const BANNER_ERROR_CHARS: usize = 200;

/// **An engine's error as a banner's body says it**: its first line, cut to
/// [`BANNER_ERROR_CHARS`] characters. A DuckDB error runs on past its first
/// line (the bindings it would take, the statement with its place marked),
/// and a banner drawn from all of it ran from the top of the window to below
/// its foot, over the rail, taking the clicks meant for the rail's rows. The
/// whole text stays where the window keeps it: the log, and for a node's rows
/// also that node's pane. Brightfield's own sentences are not passed through
/// this: they are said whole.
#[must_use]
pub fn banner_error(error: &str) -> String {
    let line = error
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.chars().count() <= BANNER_ERROR_CHARS {
        return line.to_owned();
    }
    let cut: String = line.chars().take(BANNER_ERROR_CHARS - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// How a document's picture was chosen, when **one chart kind** chose the whole
/// of it.
///
/// A table opened with no spec gets a tile per column out of
/// [`crate::dashboard`], each tile a kind the registry chose for that column.
/// Where the walk produced exactly **one** tile, that tile's picture is the
/// document's picture: this record carries the kind, the column bound to it and
/// the block that kind builds, which is what lets the chart pane re-make the
/// [`ChartModule`](brightfield_workbench::item::ChartModule) that draws it,
/// frame after frame, out of the registry rather than out of a branch.
///
/// `None` in the two cases where no single kind built the picture: a dashboard
/// of several tiles, and a document composed from a spec someone **wrote** —
/// for a written spec because no route that opens one asks the registry
/// anything. Which routes those are is enumerated by
/// `a_chart_kinds_picture_carries_its_kind_and_a_written_spec_carries_none` in
/// `tests/data_file.rs`, and that is where a new one gets ruled on.
///
/// The module route reaches exactly the documents carrying one of these:
/// `module_of` in [`crate::chart_item`] opens with `doc.authored()?` and the
/// chart pane presents directly on its `None`. Widening it is not a matter of
/// hosting the same picture differently — a
/// [`ChartModule`](brightfield_workbench::item::ChartModule) rebuilds its spec
/// from a kind and bound columns every frame, and a document nobody bound
/// columns for has nothing to rebuild it from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authored {
    /// The kind that chose the picture.
    pub kind: ChartKindId,
    /// The columns bound to that kind, in the order they were offered.
    pub fields: Vec<Field>,
    /// The spec block that kind built for those columns — the picture this
    /// document draws, in the kind's own standalone form. It is what
    /// [`ChartModule`](brightfield_workbench::item::ChartModule) rebuilds every
    /// frame and what [`ChartDoc::draw_module`] compares against, so it is the
    /// kind's block rather than the document's whole source.
    pub block: String,
}

/// A chart document's chart, taken out while a draft is drawn in its place:
/// what [`ChartDoc::unstash`] puts back.
pub(crate) struct ChartStash {
    composed: Composed,
    live: Option<LiveDashboard>,
    spec_path: Option<std::path::PathBuf>,
    authored: Option<Authored>,
    stacked_tiles: Option<usize>,
    unread_chart: Option<std::path::PathBuf>,
    protocol_tables: Vec<String>,
    drawn_over: Option<crate::dashboard_file::DrawnOver>,
    active_selections: Vec<(String, ComponentPath)>,
}

/// What the grid's band reads while a `where` holds: the condition, the
/// table's facts measured over the rows it keeps, and those rows' profiles.
type GridRowsFacts = (
    String,
    std::rc::Rc<crate::column_header::ColumnBandFacts>,
    std::sync::Arc<[brightfield_engine::ColumnProfile]>,
);

/// The chart view's **document**: the composited dashboard, the canvas it
/// rasters into, and the chart state the panes read.
///
/// No [`Item`](brightfield_workbench::Item) holds a handle to it — the shell hands out exactly one
/// `&mut ChartDoc`, for the duration of one pane's draw. That is why the canvas
/// host lives here rather than inside the canvas pane: the rail writes state
/// the chart pane reads, so that state belongs to the view rather than to
/// either pane.
pub struct ChartDoc {
    /// The verbs a key performed in one of the document's panes since the
    /// window last took them: the editor's Save.
    keys_answered: Vec<&'static str>,
    /// Whether a kept session was put back as the page drawn since the window
    /// last asked ([`Self::take_session_put_back`]).
    session_put_back: bool,
    /// The composited Vello dashboard and its logical size.
    pub composed: Composed,
    /// **What the pointer is resting on**, or `None` on a frame where it is
    /// moving, is over no plot, or came to rest with no mark inside the hit
    /// radius.
    ///
    /// Written by the chart pane's hover gate and read back by it one line
    /// later to draw the panel. It rides on the document rather than inside
    /// [`crate::chart_item::ChartItem`] for the reason [`Self::gesture_ink`]
    /// does: it is the *answer* a gesture produced, and an answer nothing
    /// outside the pane can see is one a GPU-free test has to infer from
    /// pixels. The gate's own edge detectors — where the pointer was last
    /// frame, where the last read was taken — stay view-local, because they
    /// are the pane's memory rather than the document's state.
    pub hover_readout: Option<HoverReadout>,
    /// The content box the chart pane was last handed, in window-space logical
    /// points — `None` until a frame has been laid out.
    ///
    /// Written by the chart pane before it looks for a texture, so it is
    /// observable on a *headless* document. That is what lets a GPU-free test
    /// hold [`chart_window_size`](crate::window::chart_window_size) to the box
    /// the dock actually produces, rather than to a second copy of the same
    /// arithmetic — which is the only kind of assertion that could have caught
    /// this window clipping its own raster.
    pub viewport: Option<egui::Rect>,
    /// **The boxes this document's page is drawn in**, when a canvas is
    /// drawing one page across two panes — see [`PaneViews`].
    ///
    /// `None` for a document drawn in one view, which is what an authored
    /// spec gets — `an_authored_spec_still_draws_one_pane`. Written by the
    /// canvas each frame *before* the pane draws, because it is a fact about
    /// the layout the frame chose rather than about the document.
    pub pane_views: Option<PaneViews>,
    /// **What the grid's table laid out**, as of the frame it drew in — see
    /// [`crate::data_grid::TableDrawn`].
    ///
    /// Written by the grid, read by whichever frame around it draws the
    /// readout of how much of the table is on screen. It lives on the document
    /// rather than on the pane for the reason [`Self::raster_rect`] does: the
    /// shell hands out one `&mut ChartDoc` for the duration of one pane's
    /// draw, so a fact one pane records and another reports has to pass
    /// through here.
    ///
    /// **One slot, because there is one grid.** The table is one
    /// [`crate::data_grid::DataGridItem`] under one id, drawn in one place per
    /// frame — beside the hero, or as the node's grid view — so there is one
    /// record to keep. [`Self::tables_filed`] counts the filings a
    /// frame made, which is how a second grid drawn in the same frame is seen
    /// rather than silently overwriting the first. Cleared at the start of each
    /// frame by [`Self::begin_grid_frame`], so a grid that drew nowhere this
    /// frame answers `None` rather than last frame's rect. Read it back
    /// through [`Self::grid_drawn`].
    pub table_drawn: Option<crate::data_grid::TableDrawn>,
    /// How many tables the grid filed into [`Self::table_drawn`] this frame —
    /// one when the grid drew, zero when it drew nowhere, and two when a frame
    /// drew the grid twice, which is the defect this exists to make visible.
    pub tables_filed: usize,
    /// **The grid pane's layout switch, as this frame drew it** — see
    /// [`LayoutSwitchDrawn`]. `None` on a frame whose canvas drew no grid
    /// pane: cleared by [`Self::begin_controls_frame`], which the window calls
    /// at the start of each frame, and written by each frame that draws the
    /// pane. A rect left standing from a previous frame aims a click at a
    /// control that is no longer there, and names one in
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls).
    pub grid_layout_switch: Option<LayoutSwitchDrawn>,
    /// The grid pane header's scale switch (`auto · linear · log · symlog`),
    /// drawn in columns views (`List` and `Charts`) and cleared at the head of
    /// each frame in [`Self::begin_controls_frame`].
    pub grid_scale_switch: Option<GridScaleSwitchDrawn>,
    /// **Sortable heading strip** drawn above the column list or chart rows on
    /// the last frame, in window-space logical points.
    pub column_heading_strip: Option<crate::column_rows::HeadingStripDrawn>,
    /// **What the transposed layout's rows stated**, in tile order, one entry
    /// per row the last frame drew.
    ///
    /// The cells are drawn by the band's own painter at
    /// [`GridDensity::Row`](crate::column_header::GridDensity::Row), so this
    /// is the same record the grid's header band leaves and carries the same
    /// numbers. Empty on a frame that drew the file's rows instead, and
    /// emptied rather than left standing for the reason above.
    pub transposed_rows: Vec<crate::column_header::ColumnBandDrawn>,
    /// **Full chart-row geometry** recorded by `column_rows` on the last frame,
    /// in the active sort order.
    pub column_rows_drawn: Vec<crate::column_rows::ChartRowDrawn>,
    /// **Column list geometry** recorded by `column_list` on the last frame
    /// when in List layout.
    pub column_list_drawn: Option<crate::column_list::ColumnListDrawn>,
    /// **Per-plot re-homed target rects** in window coordinates for plots drawn
    /// inside `pane_views.second` in sorted or custom row layouts. Indexed
    /// identically to `composed.plots`. When empty, `PaneViews::moved` applies
    /// uniformly as before.
    pub rehomed_plots: Vec<Option<egui::Rect>>,
    /// **Which density the grid pane's column header band draws at**, or
    /// `None` for the plain header this module drew before the band existed.
    ///
    /// The density follows where the pane is rather than what is in it, and
    /// the pane cannot see where it is: the item is handed the document and
    /// the workbench's per-draw context, and neither says whether this draw is
    /// the grid pane beneath the hero or the grid as the canvas's whole view. So
    /// the canvas writes it here before it draws, the way it writes
    /// [`Self::pane_views`] and [`Self::wheel_taken`], and the item reads it
    /// back.
    ///
    /// Written at **every** branch of the canvas that draws a chart body, not
    /// only at the two that draw the grid — a density left standing from a
    /// previous frame is a grid drawing full beneath the hero, or compact as
    /// the view. `the_grid_beneath_the_hero_draws_the_compact_band` and
    /// `the_grid_as_the_canvas_view_draws_the_full_band` read the two, and
    /// `a_table_with_no_column_facts_draws_the_plain_header` reads the third.
    pub grid_density: Option<crate::column_header::GridDensity>,
    /// **Where the grid's cursor is** — one cell of the table, so a row and a
    /// column at once — or `None` before a press has put it on a cell.
    ///
    /// On the document rather than in the grid pane because what reads the
    /// cursor's column and value is another pane, and the shell hands out one
    /// `&mut ChartDoc` per pane draw. Written by the grid on a press and by
    /// [`Self::move_grid_cursor`] on a key; cleared when the document is
    /// replaced, since it named a cell of the replaced document's table. It
    /// is not the selection — see [`crate::data_grid::GridCursor`].
    pub grid_cursor: Option<crate::data_grid::GridCursor>,
    /// Whether the grid's next draw scrolls so the cursor's cell is drawn. Set
    /// by a key's move and spent by that draw — see
    /// [`crate::data_grid::TableCursor::reveal`].
    pub grid_cursor_reveal: bool,
    /// **The view the data grid reads through** — a condition and an order
    /// over the step in front, applied to the grid's rows and to nothing else.
    /// The charts on the same step keep the rows the load gave them. Empty
    /// means the whole table. It is not in any file until a Save records it,
    /// so a non-empty view marks the document unsaved
    /// ([`Self::grid_view_unrecorded`]); cleared when the document is
    /// replaced, since it named rows of the replaced document's table. After
    /// a Save that recorded the condition and was refused the order, it keeps
    /// both: the condition is held as recorded ([`Self::grid_condition_held`])
    /// and the order waits for the next Save.
    grid_view: brightfield_engine::RowsView,
    /// **The step the view's condition was recorded as, while the order is
    /// not**: a Save recorded the condition and arc refused the order. The
    /// grid keeps showing both, the condition reads as recorded, and the order
    /// is recorded on this step's table by the next Save. `None` otherwise,
    /// since a view recorded whole leaves the row.
    grid_condition_held: Option<String>,
    /// Set when the applied view has just become fully recorded, or a kept
    /// statement has been recorded, so the window takes on the Protocol the
    /// folder now holds; see [`Self::take_pending_settled`].
    pending_settled: bool,
    /// **The statements kept from the palette and not yet saved**, in the
    /// order the Protocol lays them out after its recorded steps. No file
    /// holds them until a Save records them, so any marks the document
    /// unsaved ([`Self::has_unsaved_work`]); cleared when the document is
    /// replaced.
    typed: Vec<crate::typed_sql::TypedStep>,
    /// The order stamp each of [`Self::typed`] was kept with, index for index.
    typed_stamps: Vec<u64>,
    /// **The recorded steps removed from the spine and not yet saved**, each
    /// with the order stamp it was removed with. A removal is a draft like a
    /// kept statement: the step stays in `arcform.yaml`, struck through on the
    /// spine, until a Save takes it out, so any marks the document unsaved;
    /// cleared when the document is replaced.
    removing: Vec<(String, u64)>,
    /// The order stamp the grid view was last applied with.
    grid_view_stamp: u64,
    /// **The YAML editor's buffer, while it holds edits its file does not**:
    /// the file it edits and its text. The editor holds its buffer as pane
    /// state, which the window cannot reach, so the editor leaves it here
    /// whenever it changes, and a close without saving keeps it as a version
    /// ([`Self::editor_buffer`]).
    editor_buffer: Option<(std::path::PathBuf, String)>,
    /// **The SQL of the step in front**, for the Editor to show read-only: the
    /// step's name and its text. The window sets it each frame, since which
    /// step is in front is the window's to know and the editor holds no handle
    /// on the window ([`Self::step_sql`]).
    step_sql: Option<(String, String)>,
    /// What the Editor drew on its last frame, left here by the pane for a
    /// reader that cannot reach pane state ([`Self::editor_drawn`]).
    editor_drawn: Option<EditorDrawn>,
    /// Set whenever the editor writes its buffer so the status band resets the
    /// `"editor-saved"` transient clock on a repeated save within `SAVE_ACK_MS`.
    editor_saved_notice: bool,
    /// The operation being made, from its start until it is kept or dropped
    /// ([`Self::making`]).
    making: Option<Making>,
    /// The `check:` step being made in the inspector's Operation section, from
    /// its start until it is kept or dropped ([`Self::making_check`]).
    making_check: Option<crate::check_form::MakingCheck>,
    /// The derive-by-example session currently open in the inspector's
    /// Operation section ([`Self::making_by_example`]).
    making_by_example: Option<crate::by_example::MakingByExample>,
    /// What a column header's parts and the operations' in-place field did
    /// and drew ([`crate::operation_ui::header`]).
    pub(crate) header: crate::operation_ui::header::HeaderState,
    /// Whether the next `save-spec` the editor performs is the window's, made
    /// away from the editor, and what that save did once it has run: the
    /// window cannot reach the editor's report any other way.
    editor_save_ask: bool,
    editor_save_report: Option<crate::editor::SaveReport>,
    /// **Whether a view applied to the grid is a step of the Protocol**, a
    /// draft a Save records: true for a table's rows, false for rows no
    /// manifest step makes, such as a model's join, where a view only shows
    /// the rows and there is no table to record it on. Set again whenever the
    /// document is replaced.
    views_are_steps: bool,
    /// **The chart file this document was opened past without adopting it**, because it would
    /// not parse or load ([`Self::set_unread_chart`]): the document shows the generated dashboard
    /// instead. A Save to that file writes the generated text with the edits placed into it, and
    /// keeps the unread text as the version it replaces; nothing is placed into the unread text.
    /// Cleared by the Save that replaces it, and whenever the document is replaced.
    unread_chart: Option<std::path::PathBuf>,
    /// The next order stamp: one counter for kept statements and applied grid
    /// views, so what was made first can be recorded first.
    next_stamp: u64,
    /// **The row at the grid's foot**: the field being edited, the preview
    /// the grid reads while it is, and what the band drew. Cleared when the
    /// document is replaced, with the view it edits.
    pub(crate) grid_foot: crate::grid_foot::FootState,
    /// **The first page of a generated step nobody has run**, while the grid
    /// shows that step: the window sets it from what the canvas holds, and
    /// the grid draws it in place of the session's rows. See
    /// [`crate::data_grid::GridPreview`].
    pub(crate) grid_preview: Option<crate::data_grid::GridPreview>,
    /// The largest data file a preview reads, in bytes on disk.
    pub(crate) preview_file_limit: u64,
    /// The preview pages read so far and the read under way, kept across
    /// visits to a step's grid. See [`crate::data_grid::PreviewReads`].
    pub(crate) preview_reads: crate::data_grid::PreviewReads,
    /// **What the operation panel reads**: the table the node in view makes,
    /// and the description of the operation in hand as the window last handed
    /// it over. See [`crate::operation_panel`].
    pub(crate) operation: crate::operation_panel::OperationState,
    /// **Whether a pointer gesture is holding a page origin**, as of the last
    /// frame the chart pane drew.
    ///
    /// Written by the chart pane's gesture machine, read by the canvas before
    /// it applies the wheel, and the mirror of [`Self::wheel_taken`]: that one
    /// carries "the canvas has taken this wheel" inwards, this one carries "a
    /// gesture is in progress" outwards. A drag latches the origin the page
    /// was drawn at when the button went down and reads every later frame's
    /// pointer against it, so moving the page under a live gesture leaves the
    /// numbers pointing at tiles the hand never touched while the picture says
    /// otherwise — `a_wheel_during_a_drag_does_not_move_the_column`.
    ///
    /// It is one frame old where the canvas reads it, because the canvas
    /// decides the scroll before the pane it hands the page to has drawn.
    /// That is the right age: the frame a press lands on has already chosen
    /// its scroll, and the press latches the origin that frame drew.
    pub gesture_latched: bool,
    /// **Where the transient gesture's ink is**, in window-space logical
    /// points — `None` on a frame with no gesture in progress.
    ///
    /// The rect the brush rectangle is painted at, recorded on the frame the
    /// pane draws whether or not there is a device behind the document to
    /// paint it with. Recorded rather than re-derived: it comes from the same
    /// value the painter is handed, in one expression, so a test can hold the
    /// ink to the origin the gesture latched instead of holding a second copy
    /// of the arithmetic to itself — `the_brush_rectangle_stays_where_the_hand_is`.
    pub gesture_ink: Option<egui::Rect>,
    /// **Whether this frame's wheel travel already has a consumer.**
    ///
    /// The canvas takes the wheel when the pointer is over the pane that
    /// scrolls, and a wheel event with two consumers is one gesture doing two
    /// things — it scrolled the column and zoomed the plot under the cursor at
    /// the same time. Written by the canvas each frame, read by the chart
    /// pane's gesture machine, and false on every frame nobody claims it.
    pub wheel_taken: bool,
    /// **Whether the hero's axes are click targets this frame.** The window
    /// clears it at the head of every frame and sets it when it has drawn the
    /// shelf band: an axis is a way into its settings only where the band is
    /// drawn, because the band and the axes are authoring chrome and a capture,
    /// or a dashboard shown for reading, draws neither. False means a click on
    /// an axis is the canvas's, as it was before the axes were targets.
    pub axis_targets_live: bool,
    /// **Whether colour's list is open this frame**, on either of its tabs, so the
    /// chart rings the hero's legend in colour's hue. Cleared at the head of each
    /// frame with [`Self::axis_targets_live`] and set with it where the shelf band
    /// is carved: the ring is authoring chrome and a frame that draws no band
    /// draws no ring.
    pub colour_list_open: bool,
    /// **Which positional axis's shelf list is open this frame** (`Channel::X` or
    /// `Channel::Y`), on any of its tabs, so the chart marks that axis line's
    /// outer edge with a bar in the channel's hue. Cleared at the head of each
    /// frame with [`Self::axis_targets_live`] and set with it where the shelf band
    /// is carved.
    pub axis_list_open: Option<brightfield_render::channel::Channel>,
    /// Whether the shelf band currently holds keyboard focus (`e` pressed or a
    /// shelf list open), so axis action tooltips omit the `e` shelf-entry prefix
    /// once the shelf already owns `x` and `y`. Cleared at the head of each
    /// frame with [`Self::axis_targets_live`].
    pub shelf_holds_keys: bool,
    /// The open shelf list's channel, tab and typing state this frame, if any.
    /// Cleared at the head of each frame with [`Self::axis_targets_live`].
    pub shelf_list_state: Option<ShelfListState>,
    /// Current values of the three settings rows reachable from the hero's x and
    /// y axes (`title`, `format`, `range`), read from the shelf's settings on
    /// frames that draw the shelf band.
    pub axis_row_values: AxisRowValues,
    /// **What axis hover tint, bar, tooltip and open-list marker the hero drew
    /// this frame.** Cleared at the head of every frame and on document swaps,
    /// and populated by the chart pane from the exact rects it paints.
    pub axis_chrome: AxisChromeDrawn,
    /// The axis part a press landed on, waiting for the window, which opens that
    /// axis's settings on the part's row. Written by the chart pane's gesture
    /// machine, taken by [`Self::take_axis_request`].
    axis_request: Option<crate::pipeline::AxisHit>,
    /// The rect the raster was presented into last frame, in window-space
    /// logical points — the box the legend must never enter. Recorded for the
    /// reason [`Self::viewport`] is: the no-legend-overlaps-data exercise
    /// holds disjointness over rects a real layout pass produced.
    pub raster_rect: Option<egui::Rect>,
    /// The band the hero's legend at its right occupied last frame, in
    /// window-space logical points — `None` when the hero draws no legend
    /// there, which is itself an assertable fact. Inside the raster, beside
    /// the hero's rect: the hero gave the band up out of its own box.
    pub legend_rect: Option<egui::Rect>,
    /// **Each histogram tile's scale switch, as the last frame drew it** — see
    /// [`ScaleSwitchDrawn`].
    ///
    /// Rewritten on every frame the chart pane draws, whether or not there is
    /// a device behind the document to paint with, and empty for a document
    /// whose tiles the generator never named (an authored spec, a capture, a
    /// shipped start). A stale entry would aim a click at a control that is no
    /// longer there, which is the same failure [`Self::raster_rect`] clears
    /// itself against each frame.
    pub scale_switches: Vec<ScaleSwitchDrawn>,
    /// **Each grouped histogram's normalise control, as the last frame drew
    /// it** — the sibling list to [`Self::scale_switches`], written by the
    /// chart pane as it draws and read by a GPU-free test.
    pub normalise_switches: Vec<NormaliseSwitchDrawn>,
    /// **Each regions switch, as the last frame drew it**: one on every plot
    /// whose regions can be drawn, written by the chart pane as it draws.
    pub regions_switches: Vec<RegionsSwitchDrawn>,
    /// **Each note under a keyed map, as the last frame wrote it** — see
    /// [`UnmatchedNoteDrawn`]. Rewritten on every frame the chart pane draws.
    pub unmatched_notes: Vec<UnmatchedNoteDrawn>,
    /// **The controls the chart pane drew this frame, each with its name** —
    /// the toolbar's buttons by their labels, and each tile's scale and
    /// normalise states by their words, at what the pane's clip leaves of
    /// each state and not at all for a state it clips away.
    ///
    /// Cleared by [`Self::begin_controls_frame`], which the window calls at
    /// the start of each frame, rather than by the pane, because a frame whose
    /// canvas holds the graph does not draw this pane, and a list left
    /// standing would name controls that are not on the screen. Read into
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls).
    pub controls: Vec<brightfield_workbench::chrome::NamedControl>,
    /// Where the inspector's Column section drew the selected column's
    /// distribution bar on the last frame that drew it. Cleared by
    /// [`Self::begin_controls_frame`], as [`Self::controls`] is.
    pub(crate) column_bar: Option<egui::Rect>,
    /// Where each interval slider's track was drawn last frame, as
    /// `(control key, rect)` in window-space logical points — empty until a
    /// frame has laid the rail out, and empty for a spec that declares none.
    ///
    /// Recorded for the reason [`Self::viewport`] is, one level in: an
    /// assertion worth making about a drag is one that aims a real pointer at
    /// the widget a person would grab, and a coordinate typed by hand against
    /// a layout nothing derived it from stops landing the first time a row
    /// height moves, with no test going red.
    pub interval_slider_rects: Vec<(String, egui::Rect)>,
    /// **How many tiles stand in the column beside the hero**, when this
    /// document is a generated dashboard laid out as a hero and a column —
    /// `None` for a document that is one picture, which the canvas draws as
    /// one pane.
    ///
    /// It rides on the document because the canvas has to decide, before it
    /// draws anything, whether the region is one pane or a pane group, and the
    /// only body that knows is the generator that laid the page out. Deriving
    /// it from the composed plots' rects instead would be reading the answer
    /// off the geometry the answer produced.
    stacked_tiles: Option<usize>,
    /// **The declared widths the live page's hero and its column of tiles are
    /// laid out by**, in logical points.
    ///
    /// A constrained `hconcat` shares its residual out in proportion to its
    /// items' declared widths, so this pair is how the shell asks for a
    /// different split of one page without a second spec: the emitted values
    /// — [`crate::dashboard::HERO_WIDTH`] and
    /// [`crate::dashboard::COLUMN_TILE_WIDTH`] — are the default and are
    /// written back unchanged, so a document nobody transposed is laid out
    /// exactly as its own source says.
    page_widths: (f32, f32),
    /// The floor the composed page's height is held at, in logical points.
    ///
    /// Zero but for a dashboard drawn with its grid transposed, whose rows
    /// have a height floor: the page grows past the pane and the canvas
    /// scrolls it. See [`crate::dashboard::row_stack_extent`].
    min_page_height: f32,
    column_tile_height: Option<f32>,
    plot_placements: Option<Vec<crate::pipeline::PlotPlacement>>,
    /// How this document's picture was chosen, when a chart kind chose it —
    /// see [`Authored`]. Written by the open-a-data-file path, cleared by
    /// [`ChartDoc::open`] with the rest of the outgoing document's state.
    authored: Option<Authored>,
    /// The spec file this dashboard was composed from, when a named file
    /// composed it — what the spec editor opens beside the live chart.
    /// `None` for the shipped starts and the in-memory composes of the test
    /// and capture tiers, whose dashboards have no file behind them.
    pub spec_path: Option<std::path::PathBuf>,
    /// The tables an arc Protocol's panel reads from the Protocol's database,
    /// when this document is such a panel opened against a snapshot of them:
    /// the `data:` entries [`with_protocol_tables`](crate::protocol_panels::with_protocol_tables)
    /// added, which [`Self::save_chart_at`] takes out of what it writes. Empty
    /// for every other document; cleared by [`ChartDoc::open`].
    pub protocol_tables: Vec<String>,
    /// What this document is drawn over, when it is a chart or dashboard read
    /// from its own file in a Protocol's `charts/` or `dashboards/` folder:
    /// what its versions and an outside edit are read with. Set where such a
    /// file is opened; cleared by [`ChartDoc::open`].
    pub drawn_over: Option<crate::dashboard_file::DrawnOver>,
    /// The text a draft chart was loaded from, which no file holds yet: what
    /// the first Save of it places its edits into. Set by the window as it
    /// loads a draft; cleared by [`ChartDoc::open`].
    pub draft_text: Option<String>,
    /// Whether this document is a draft chart a cell was picked on, which no
    /// file holds: work [`Self::has_unsaved_work`] counts. Set by the window
    /// through [`Self::mark_draft_edited`]; cleared by [`ChartDoc::open`].
    draft_edited: bool,
    /// The work this document has in flight — engine queries mark themselves
    /// here, and the shell's one activity indicator reports from it. See
    /// `brightfield_workbench::activity` for why a synchronous query never
    /// draws a cue (and why that is the honest answer, not a gap).
    pub activity: ActivityLog,
    /// The mtime poll over this document's claimed files — the spec it was
    /// composed from and the `file:` data sources that spec names. Wired by
    /// [`ChartDoc::wire_watch`] when a named file composed the document;
    /// watches nothing otherwise.
    pub watch: FileWatcher,
    /// The live, session-holding dashboard behind this document, when the
    /// boot path loaded one. `None` for a one-shot composition (captures, the
    /// pixel tier, the shipped starts): every gesture entry point checks, so
    /// a still frame is still a still frame.
    live: Option<LiveDashboard>,
    /// Selections currently holding a committed gesture, as
    /// `(selection name, contributor)` — what `clear-selection` retracts.
    active_selections: Vec<(String, ComponentPath)>,
    /// Where each interval slider's handle is *right now*, and which of a
    /// drag's values are still owed a query. Public because the rail writes it
    /// and a headless test drives it; see [`crate::interval_drag`] for why the
    /// handle position cannot live in [`Self::composed`].
    pub interval_drags: IntervalDrags,
    /// Whether an input widget is being dragged on this frame — see
    /// [`Self::set_input_dragging`].
    input_dragging: bool,
    /// Why the last gesture failed to change the picture, if it did — read
    /// through [`Self::chart_fault`].
    ///
    /// Written by [`Self::apply_interaction`], which knows only that the
    /// engine refused, and RESTATED by [`Self::pump_navigation`], which knows
    /// what the refused gesture meant. A pan onto empty space fails as
    /// `no marks rendered successfully`; that is the mechanism, not the event,
    /// and the caller is the only place with enough context to say the event.
    interaction_fault: Option<ChartFault>,
    /// The sentence the status band says while an open settings field refuses
    /// its text. Derived each frame by the window from the open field's own
    /// refusal, and cleared as soon as the refusal clears or the list closes.
    shelf_refusal: Option<String>,
    /// The edits made to the live spec since the last Save, in the order they
    /// were made — what [`Self::has_unsaved_edit`] reads, and what
    /// [`Self::save_chart_at`] places into the text on disk.
    ///
    /// **The edits, and not the spec.** The live spec is what the picture was
    /// composed from and holds none of the comments in the file it came from;
    /// writing it out would lose them. Each edit is placed into the file's own
    /// text instead, as a change to one line.
    ///
    /// Pushed by [`Self::set_plot_attribute`] when a tile's switch rewrote the
    /// spec, and by [`Self::keep_shelf_column`] when the shelf's list kept a
    /// column; emptied by [`Self::open`], which replaces the document the
    /// edits were made to, and by a Save that wrote them. A column the shelf
    /// has previewed and not kept is not here: its edits are [`Self::shelf_preview`]'s
    /// until it is kept, and gone when it is backed out of.
    pending_edits: Vec<ChartEdit>,
    /// The ledger's Versions panel: what the store keeps of this chart file and
    /// what is not yet saved to it. See [`crate::versions`].
    versions: crate::versions::Versions,
    /// The saved version drawn while the Versions panel's cursor is on it, and
    /// the page it replaced. See [`VersionShown`].
    version_shown: Option<VersionShown>,
    /// The saved version the chart was stepped back to, whose text Save writes
    /// in place of the file's. See [`SteppedBack`].
    stepped_back: Option<SteppedBack>,
    /// The column the shelf's list is drawing on a channel and has not kept,
    /// and the page it replaced. See [`ShelfPreview`].
    shelf_preview: Option<ShelfPreview>,
    /// The shelf's page loading on a worker, when one is. See [`ShelfLoad`].
    shelf_load: Option<ShelfLoad>,
    /// Whether a keep asked for while its page loaded has landed since the
    /// window last rebound the shelf ([`Self::take_shelf_keep_landed`]).
    shelf_keep_landed: bool,
    /// Whether the shelf's pages load on a worker
    /// ([`Self::set_shelf_pages_on_a_worker`]).
    shelf_pages_on_a_worker: bool,
    /// The thread those pages load on. See [`ShelfWorker`].
    shelf_worker: ShelfWorker,
    /// The columns the shelf kept since the last Save, which `u` takes back one
    /// at a time. See [`ShelfUndo`].
    shelf_undo: ShelfUndo,
    /// The pan/zoom gesture in progress and the settle rule that decides when
    /// it becomes a query. Public because a headless test drives it through the
    /// same entry points the chart pane uses.
    pub nav: NavGesture,
    /// Which axes a navigation gesture may move — cycled from the keyboard, a
    /// property of the view rather than of the spec.
    pub axis_lock: AxisLock,
    /// Which plot the keyboard navigation verbs address. Follows the last plot
    /// a pointer gesture navigated, so `zoom-in` after a wheel zoom keeps
    /// working on the plot the hand was on; 0 until one has.
    nav_plot: usize,
    /// The last thing a navigation gesture REFUSED to do, and why — surfaced
    /// on the chart pane's subject so a categorical axis that will not pan says
    /// so instead of reading as a dead control. Cleared by the next gesture
    /// that does something.
    ///
    /// A **refusal**, never a failure: the gesture was understood and declined
    /// before anything was queried. A gesture that ran and could not be drawn
    /// is a different event with a different lifetime, and it goes to
    /// [`Self::interaction_fault`] and the window's banner instead.
    nav_notice: Option<String>,
    /// What each **tile** of a generated dashboard is of, in the composition's
    /// own plot order — one entry per plot, or empty for a document that was
    /// not generated from a data file.
    ///
    /// The order is the join. `Dashboard::to_spec` lays the tiles out in the
    /// order it chose them and the composition places its plots in the order
    /// the spec declares them, so plot *n* draws tile *n*'s column; this is
    /// that correspondence recorded once, at the point both are in scope,
    /// rather than re-derived from a plot's channel expression at click time.
    tile_columns: Vec<ColumnFacts>,
    /// What every column of the opened table is, in the file's own order —
    /// including the columns the dashboard declined, because the grid lists
    /// the table's columns rather than the dashboard's tiles.
    ///
    /// Set from the same `wire_columns` call [`Self::tile_columns`] is, so a
    /// window cannot move one without the other and the band cannot describe
    /// the previous file's table.
    column_facts: std::rc::Rc<crate::column_header::ColumnBandFacts>,
    /// [`Self::column_facts`] measured over the rows the grid's `where` keeps,
    /// with the condition they were measured under and the profiles they were
    /// measured from: the last answer the window's worker read, kept while a
    /// read of a newer condition is under way. See [`Self::grid_band_facts`].
    grid_rows_facts: Option<GridRowsFacts>,
    /// Cached FineType schema catalogue for the open document's bundle.
    catalogue: Option<std::sync::Arc<brightfield_engine::semantic::SchemaCatalogue>>,
    /// Which of them the inspector is showing, by index into
    /// [`Self::tile_columns`]. Set by a click on a tile, cleared with the
    /// document.
    selected_tile: Option<usize>,
    /// **The column picked by name that the dashboard draws no tile for**, so
    /// no index into [`Self::tile_columns`] can hold it: a free-text column or
    /// a key the generated dashboard declined. Held beside
    /// [`Self::selected_tile`], not with it: a tile selected takes the place of
    /// this one, and this one takes the place of a tile. A name that is a column
    /// of the table is held, which [`Self::column_facts`] answers, and a name
    /// the table has no column of is not.
    selected_untiled: Option<String>,
    canvas: CanvasSlot<CanvasKey>,
}

/// Everything the dashboard raster's pixels depend on.
///
/// The device size catches a resize or a HiDPI-scale change. `dark` catches a
/// theme switch: the base tone the scene is composited over is resolved for the
/// mode, so a raster held across a switch would keep the tone it was baked at.
/// Nothing switches mode mid-process today — the window takes a [`Mode`] at boot
/// and no code path changes it — so that field is correctness kept ahead of the
/// control that will exercise it, not a bug being fixed.
///
/// The scene itself is not in the key because it is composed once, before the
/// window opens, and never rebuilt.
///
/// **Deliberately not shared with the protocol view's key of the same name**,
/// though [`CanvasSlot`] itself now is. That one carries `expanded`, `flow` and
/// a layout `generation` as well, because a DAG re-lays-out under the user's
/// hands and a composed dashboard does not. Merging them would hand this view
/// three fields it has to remember to hold constant forever, and a cache-key
/// field nobody sets is a cache that silently never invalidates. The same note
/// is on the protocol side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanvasKey {
    dev_width: u32,
    dev_height: u32,
    dark: bool,
}

impl ChartDoc {
    /// A document over `composed`, rastering through `host`.
    #[must_use]
    pub fn new(composed: Composed, host: EguiCanvasHost) -> Self {
        Self {
            keys_answered: Vec::new(),
            session_put_back: false,
            composed,
            hover_readout: None,
            viewport: None,
            pane_views: None,
            table_drawn: None,
            tables_filed: 0,
            grid_density: None,
            grid_cursor: None,
            grid_cursor_reveal: false,
            grid_view: brightfield_engine::RowsView::default(),
            grid_condition_held: None,
            pending_settled: false,
            typed: Vec::new(),
            typed_stamps: Vec::new(),
            removing: Vec::new(),
            grid_view_stamp: 0,
            editor_buffer: None,
            step_sql: None,
            editor_drawn: None,
            editor_saved_notice: false,
            making: None,
            making_check: None,
            making_by_example: None,
            header: crate::operation_ui::header::HeaderState::default(),
            editor_save_ask: false,
            editor_save_report: None,
            views_are_steps: true,
            unread_chart: None,
            next_stamp: 0,
            grid_foot: crate::grid_foot::FootState::default(),
            grid_preview: None,
            preview_file_limit: brightfield_engine::PREVIEW_FILE_LIMIT_BYTES,
            preview_reads: crate::data_grid::PreviewReads::default(),
            operation: crate::operation_panel::OperationState::default(),
            grid_layout_switch: None,
            grid_scale_switch: None,
            column_heading_strip: None,
            transposed_rows: Vec::new(),
            column_rows_drawn: Vec::new(),
            column_list_drawn: None,
            rehomed_plots: Vec::new(),
            gesture_latched: false,
            gesture_ink: None,
            wheel_taken: false,
            axis_targets_live: false,
            colour_list_open: false,
            axis_list_open: None,
            shelf_holds_keys: false,
            shelf_list_state: None,
            axis_row_values: AxisRowValues::default(),
            axis_chrome: AxisChromeDrawn::default(),
            axis_request: None,
            raster_rect: None,
            legend_rect: None,
            scale_switches: Vec::new(),
            normalise_switches: Vec::new(),
            regions_switches: Vec::new(),
            unmatched_notes: Vec::new(),
            controls: Vec::new(),
            column_bar: None,
            interval_slider_rects: Vec::new(),
            stacked_tiles: None,
            min_page_height: 0.0,
            column_tile_height: None,
            plot_placements: None,
            page_widths: (
                crate::dashboard::HERO_WIDTH as f32,
                crate::dashboard::COLUMN_TILE_WIDTH as f32,
            ),
            authored: None,
            spec_path: None,
            protocol_tables: Vec::new(),
            drawn_over: None,
            draft_text: None,
            draft_edited: false,
            activity: ActivityLog::new(),
            watch: FileWatcher::new(),
            live: None,
            active_selections: Vec::new(),
            interval_drags: IntervalDrags::new(),
            input_dragging: false,
            interaction_fault: None,
            shelf_refusal: None,
            pending_edits: Vec::new(),
            versions: crate::versions::Versions::default(),
            version_shown: None,
            stepped_back: None,
            shelf_preview: None,
            shelf_load: None,
            shelf_keep_landed: false,
            shelf_pages_on_a_worker: false,
            shelf_worker: ShelfWorker::default(),
            shelf_undo: ShelfUndo::default(),
            nav: NavGesture::new(),
            axis_lock: AxisLock::default(),
            nav_plot: 0,
            nav_notice: None,
            tile_columns: Vec::new(),
            column_facts: std::rc::Rc::default(),
            grid_rows_facts: None,
            catalogue: None,
            selected_tile: None,
            selected_untiled: None,
            canvas: CanvasSlot::new(host),
        }
    }

    /// A document with no device behind it.
    #[must_use]
    pub fn headless(composed: Composed) -> Self {
        brightfield_render::screen_lock::require_unlocked("ChartDoc::headless");
        Self {
            keys_answered: Vec::new(),
            session_put_back: false,
            composed,
            hover_readout: None,
            viewport: None,
            pane_views: None,
            table_drawn: None,
            tables_filed: 0,
            grid_density: None,
            grid_cursor: None,
            grid_cursor_reveal: false,
            grid_view: brightfield_engine::RowsView::default(),
            grid_condition_held: None,
            pending_settled: false,
            typed: Vec::new(),
            typed_stamps: Vec::new(),
            removing: Vec::new(),
            grid_view_stamp: 0,
            editor_buffer: None,
            step_sql: None,
            editor_drawn: None,
            editor_saved_notice: false,
            making: None,
            making_check: None,
            making_by_example: None,
            header: crate::operation_ui::header::HeaderState::default(),
            editor_save_ask: false,
            editor_save_report: None,
            views_are_steps: true,
            unread_chart: None,
            next_stamp: 0,
            grid_foot: crate::grid_foot::FootState::default(),
            grid_preview: None,
            preview_file_limit: brightfield_engine::PREVIEW_FILE_LIMIT_BYTES,
            preview_reads: crate::data_grid::PreviewReads::default(),
            operation: crate::operation_panel::OperationState::default(),
            grid_layout_switch: None,
            grid_scale_switch: None,
            column_heading_strip: None,
            transposed_rows: Vec::new(),
            column_rows_drawn: Vec::new(),
            column_list_drawn: None,
            rehomed_plots: Vec::new(),
            gesture_latched: false,
            gesture_ink: None,
            wheel_taken: false,
            axis_targets_live: false,
            colour_list_open: false,
            axis_list_open: None,
            shelf_holds_keys: false,
            shelf_list_state: None,
            axis_row_values: AxisRowValues::default(),
            axis_chrome: AxisChromeDrawn::default(),
            axis_request: None,
            raster_rect: None,
            legend_rect: None,
            scale_switches: Vec::new(),
            normalise_switches: Vec::new(),
            regions_switches: Vec::new(),
            unmatched_notes: Vec::new(),
            controls: Vec::new(),
            column_bar: None,
            interval_slider_rects: Vec::new(),
            stacked_tiles: None,
            min_page_height: 0.0,
            column_tile_height: None,
            plot_placements: None,
            page_widths: (
                crate::dashboard::HERO_WIDTH as f32,
                crate::dashboard::COLUMN_TILE_WIDTH as f32,
            ),
            authored: None,
            spec_path: None,
            protocol_tables: Vec::new(),
            drawn_over: None,
            draft_text: None,
            draft_edited: false,
            activity: ActivityLog::new(),
            watch: FileWatcher::new(),
            live: None,
            active_selections: Vec::new(),
            interval_drags: IntervalDrags::new(),
            input_dragging: false,
            interaction_fault: None,
            shelf_refusal: None,
            pending_edits: Vec::new(),
            versions: crate::versions::Versions::default(),
            version_shown: None,
            stepped_back: None,
            shelf_preview: None,
            shelf_load: None,
            shelf_keep_landed: false,
            shelf_pages_on_a_worker: false,
            shelf_worker: ShelfWorker::default(),
            shelf_undo: ShelfUndo::default(),
            nav: NavGesture::new(),
            axis_lock: AxisLock::default(),
            nav_plot: 0,
            nav_notice: None,
            tile_columns: Vec::new(),
            column_facts: std::rc::Rc::default(),
            grid_rows_facts: None,
            catalogue: None,
            selected_tile: None,
            selected_untiled: None,
            canvas: CanvasSlot::headless(),
        }
    }

    /// An empty document: a dashboard with no plots on it, and no device.
    ///
    /// The value [`chart_registry`]'s audit runs against.
    #[must_use]
    pub fn empty() -> Self {
        Self::headless(Composed::empty())
    }

    /// Replace the dashboard with a freshly composed one.
    ///
    /// The `invalidate` is not belt and braces. This document's canvas key is
    /// `{dev_width, dev_height, dark}` and nothing else — the scene is not in
    /// it, because until this existed a dashboard was composed once before the
    /// window opened and never rebuilt. `CanvasSlot::present` returns early on
    /// an unchanged key, so a new dashboard that happens to be the same pixel
    /// size as the old one would leave the *old* raster on screen with no
    /// error anywhere: a stale picture that reads as a GPU fault. Dropping the
    /// presented key is what makes the next `present` actually raster.
    ///
    /// This is the **different-document** entry: it drops any live session,
    /// any committed selections, and the composing file's path, because all
    /// three belong to the spec that is being replaced. A caller holding a
    /// session for the *incoming* document puts it on afterwards, through
    /// [`ChartDoc::attach_live`] — `open_start` and `open_data_file` both do.
    /// A re-composite of the *same* live document goes through
    /// [`ChartDoc::apply_interaction`], which keeps them.
    pub fn open(&mut self, composed: Composed) {
        self.composed = composed;
        self.live = None;
        self.active_selections.clear();
        // The handle positions described the replaced document's sliders.
        self.interval_drags.clear();
        self.input_dragging = false;
        // …and the fault described the replaced document's gesture. Left
        // standing it would put the outgoing spec's banner over the incoming
        // spec's chart — the defect `open_chart` exists to prevent, re-made
        // one field down.
        self.interaction_fault = None;
        // …and an edit made to the replaced document is not this one's, nor
        // a column previewed on it.
        self.pending_edits.clear();
        self.versions.invalidate();
        self.versions.clear_cursor();
        self.version_shown = None;
        self.stepped_back = None;
        self.shelf_preview = None;
        self.forget_shelf_load();
        self.shelf_keep_landed = false;
        self.shelf_undo = ShelfUndo::default();
        // …and the extent described the replaced document's plots.
        self.nav.clear();
        self.nav_notice = None;
        self.nav_plot = 0;
        self.authored = None;
        self.spec_path = None;
        self.protocol_tables.clear();
        self.drawn_over = None;
        self.draft_text = None;
        self.draft_edited = false;
        // …and the columns described the replaced document's table.
        self.tile_columns = Vec::new();
        self.column_facts = std::rc::Rc::default();
        self.grid_rows_facts = None;
        self.selected_tile = None;
        self.selected_untiled = None;
        // …and the pane group described the replaced document's layout. A
        // document that arrives as one picture must not be drawn in the
        // outgoing dashboard's two panes.
        self.stacked_tiles = None;
        self.min_page_height = 0.0;
        self.column_tile_height = None;
        self.plot_placements = None;
        self.page_widths = (
            crate::dashboard::HERO_WIDTH as f32,
            crate::dashboard::COLUMN_TILE_WIDTH as f32,
        );
        self.pane_views = None;
        self.table_drawn = None;
        self.tables_filed = 0;
        self.grid_density = None;
        self.grid_cursor = None;
        self.grid_cursor_reveal = false;
        self.grid_view = brightfield_engine::RowsView::default();
        self.grid_condition_held = None;
        self.views_are_steps = true;
        self.unread_chart = None;
        self.pending_settled = false;
        self.typed.clear();
        self.typed_stamps.clear();
        self.removing.clear();
        self.grid_foot = crate::grid_foot::FootState::default();
        self.grid_preview = None;
        self.grid_layout_switch = None;
        self.grid_scale_switch = None;
        self.column_heading_strip = None;
        self.transposed_rows = Vec::new();
        self.column_rows_drawn = Vec::new();
        self.column_list_drawn = None;
        self.rehomed_plots = Vec::new();
        self.gesture_latched = false;
        self.gesture_ink = None;
        // …and the readout named a row of the replaced document's table. Left
        // standing it would sit over the incoming chart naming a house nobody
        // is pointing at.
        self.hover_readout = None;
        self.axis_targets_live = false;
        self.colour_list_open = false;
        self.axis_list_open = None;
        self.shelf_holds_keys = false;
        self.shelf_list_state = None;
        self.axis_row_values = AxisRowValues::default();
        self.axis_chrome = AxisChromeDrawn::default();
        // The watch list described the replaced document's files, and any
        // in-flight marks belonged to its session — both go with it.
        self.watch.watch(None, Vec::new());
        self.activity = ActivityLog::new();
        self.canvas.invalidate();
    }

    /// Point the file watcher at this document's claimed files: the spec it
    /// was composed from and the `file:` data sources that spec names. A
    /// document with no file behind it (a shipped start, an in-memory
    /// compose) watches nothing.
    ///
    /// Called by the boot path after [`Self::spec_path`] and the live session
    /// are in place — the two fields the list is derived from.
    pub fn wire_watch(&mut self) {
        let Some(spec) = self.spec_path.clone() else {
            self.watch.watch(None, Vec::new());
            return;
        };
        // The base the load used, for the reason `set_plot_scale` takes it
        // from there too: a data file named by a relative path does not sit
        // under the generated spec's scratch directory, so a watch list built
        // on that directory polls a path no file was written to.
        let data = self
            .live
            .as_ref()
            .map(|live| live.data_files(live.base_dir()))
            .unwrap_or_default();
        self.watch.watch(Some(spec), data);
    }

    /// Mark this document a draft chart a cell was picked on: no file holds
    /// it, so it is unsaved work until a document replaces it.
    pub fn mark_draft_edited(&mut self) {
        self.draft_edited = true;
    }

    /// **Take this document's chart out**, so a draft can be drawn in its place
    /// and the chart put back as it was by [`Self::unstash`]. The document is
    /// left empty, for [`ChartDoc::open`] to fill.
    pub(crate) fn stash(&mut self) -> ChartStash {
        // A column kept while its page loads is the stashed chart's edit.
        self.settle_shelf_keep();
        self.cancel_shelf_load();
        ChartStash {
            composed: std::mem::replace(&mut self.composed, Composed::empty()),
            live: self.live.take(),
            spec_path: self.spec_path.take(),
            authored: self.authored.take(),
            stacked_tiles: self.stacked_tiles.take(),
            unread_chart: self.unread_chart.take(),
            protocol_tables: std::mem::take(&mut self.protocol_tables),
            drawn_over: self.drawn_over.take(),
            active_selections: std::mem::take(&mut self.active_selections),
        }
    }

    /// Put back the chart [`Self::stash`] took out, as a document opened anew.
    pub(crate) fn unstash(&mut self, stash: ChartStash) {
        self.open(stash.composed);
        self.live = stash.live;
        self.spec_path = stash.spec_path;
        self.authored = stash.authored;
        self.stacked_tiles = stash.stacked_tiles;
        self.unread_chart = stash.unread_chart;
        self.protocol_tables = stash.protocol_tables;
        self.drawn_over = stash.drawn_over;
        self.active_selections = stash.active_selections;
        self.wire_watch();
    }

    /// Put a live, session-holding dashboard behind this document — the boot
    /// path calls this when it loaded one, and it is what arms every gesture.
    pub fn attach_live(&mut self, live: LiveDashboard) {
        self.forget_shelf_load();
        // A keep the replaced page settled was that page's, not this one's.
        self.shelf_keep_landed = false;
        self.plot_placements = live.plot_placements().map(<[_]>::to_vec);
        self.live = Some(live);
    }

    /// Take the live dashboard out of this document so it can be parked back in
    /// the session cache when moving between nodes.
    pub(crate) fn take_live(&mut self) -> Option<LiveDashboard> {
        self.settle_shelf_keep();
        self.cancel_shelf_load();
        self.live.take()
    }

    /// Take the document's active selection handles out for session parking.
    pub(crate) fn take_active_selections(&mut self) -> Vec<(String, ComponentPath)> {
        std::mem::take(&mut self.active_selections)
    }

    /// Restore previously parked active selection handles after attaching the
    /// session.
    pub(crate) fn restore_active_selections(&mut self, selections: Vec<(String, ComponentPath)>) {
        self.active_selections = selections;
    }

    /// Whether a live session is behind this document — whether gestures can
    /// re-query at all.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Whether a tile's switch, a column kept on the shelf or a step back to a
    /// saved version has changed this document's live spec since it was opened
    /// or last saved — a change the chart file does not carry, and one the
    /// window says is unsaved.
    ///
    /// A switch the chart refused is not one: the spec it left standing is the
    /// file's. Neither is a pick of the state the control already showed,
    /// which writes the value the spec holds, nor a column the shelf's list is
    /// previewing and has not kept ([`Self::preview_shelf_column`]), nor a
    /// version the Versions panel's cursor is drawing
    /// ([`Self::move_version_cursor`]). A column kept while its page loads on a
    /// worker is one from the keep. A Save that wrote the edits clears it
    /// ([`Self::save_chart_at`]); one that could not leaves it.
    #[must_use]
    pub fn has_unsaved_edit(&self) -> bool {
        !self.pending_edits.is_empty()
            || self.stepped_back.is_some()
            || self.shelf_load.as_ref().is_some_and(|l| l.keep.is_some())
    }

    /// The view the data grid reads through; see the field's note above.
    #[must_use]
    pub const fn grid_view(&self) -> &brightfield_engine::RowsView {
        &self.grid_view
    }

    /// Whether the document holds work no file does: an edit made since the
    /// last Save ([`Self::has_unsaved_edit`]), a draft chart a cell was picked
    /// on ([`Self::mark_draft_edited`]), an applied grid view not yet
    /// recorded ([`Self::grid_view_unrecorded`]), a statement kept from the
    /// palette ([`Self::typed_steps`]), or a step removed from the spine
    /// ([`Self::removing_steps`]). The one definition every reader of
    /// *unsaved* shares.
    #[must_use]
    pub fn has_unsaved_work(&self) -> bool {
        self.has_unsaved_edit()
            || self.draft_edited
            || self.grid_view_unrecorded()
            || !self.typed.is_empty()
            || !self.removing.is_empty()
    }

    /// Whether the chart itself has unsaved edits (chart spec edits or an
    /// edited draft), separate from Protocol manifest work such as a grid view
    /// or kept step.
    #[must_use]
    pub fn has_unsaved_chart_edit(&self) -> bool {
        self.has_unsaved_edit() || self.draft_edited
    }

    /// Whether this document holds work a Save records into the Protocol's
    /// manifest rather than into a chart's file: a grid view not recorded, a
    /// kept statement, or a step being removed.
    #[must_use]
    pub fn has_protocol_work(&self) -> bool {
        self.grid_view_unrecorded() || !self.typed.is_empty() || !self.removing.is_empty()
    }

    /// Lay the dashboard out into a box of `size` logical points and re-present
    /// it, returning whether the picture changed.
    ///
    /// `false` on a document with no live session, on a box this one is already
    /// composed into, and on a re-composite the engine refused — the previous
    /// picture stands in that last case, as it does for a refused gesture.
    ///
    /// The offered box is floored to whole points and held at or above
    /// [`MIN_CHART_EXTENT`] on each axis, so a pane reported at a fractional
    /// or vanishing size cannot re-query once per frame or ask for a scene
    /// with no range in it.
    ///
    /// **The page's height and the hero's are two numbers here, not one.** The
    /// box offered is the taller of the room and [`Self::set_min_page_height`]'s
    /// floor, because the column's tiles do not compress past their own; what
    /// the floor added is then handed to
    /// [`LiveDashboard::set_hero_bound`](crate::pipeline::LiveDashboard::set_hero_bound)
    /// so the hero is composed at the room it was offered and the growth is the
    /// column's alone. Both are written before the re-present, and either being
    /// news is what makes one happen.
    ///
    /// **And the hero's room is `size`'s height as offered.** The caller offers
    /// the height the first view has left after the chart's own toolbar, and
    /// the first view's body already stands below anything carved from the head
    /// of its pane, the shelf band. The second view's height does not enter: a
    /// sibling pane taller than the hero's, as the transposed layout's rows are
    /// beside a hero with a band above it, leaves the hero the room its own
    /// pane has, and the band is taken from that room once.
    /// `with_the_grid_transposed_the_rows_pane_and_the_page_are_as_before`
    /// reads the hero's plot against the foot of its pane, and
    /// `the_hero_is_composed_whole_inside_the_map_pane` holds it inside.
    pub fn reflow_to(&mut self, size: egui::Vec2) -> bool {
        let room = size.y.floor().max(MIN_CHART_EXTENT);
        let page = size
            .y
            .max(self.min_page_height)
            .floor()
            .max(MIN_CHART_EXTENT);
        let box_ = SpecRect::new(
            0.0,
            0.0,
            f64::from(size.x.floor().max(MIN_CHART_EXTENT)),
            f64::from(page),
        );
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let bound = live.set_hero_bound(f64::from((page - room).max(0.0)));
        let widths =
            live.set_page_widths(f64::from(self.page_widths.0), f64::from(self.page_widths.1));
        let tile_height = live.set_column_tile_height(self.column_tile_height.map(f64::from));
        let placements = live.set_plot_placements(self.plot_placements.clone());
        if !live.set_viewport(box_) && !bound && !widths && !tile_height && !placements {
            return false;
        }
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e.to_string()));
                false
            }
        }
    }

    /// The dashboard's presenting mark kind: the first mark of the first
    /// plot. `None` over an empty document.
    #[must_use]
    pub fn primary_mark(&self) -> Option<MarkKind> {
        self.composed
            .plots
            .first()
            .and_then(|p| p.marks.first())
            .copied()
    }

    /// How this document's picture was chosen, when a chart kind chose it.
    #[must_use]
    pub const fn authored(&self) -> Option<&Authored> {
        self.authored.as_ref()
    }

    /// Record that a chart kind chose this document's picture.
    ///
    /// Called by the open-a-data-file path after [`ChartDoc::open`] has taken
    /// the composed dashboard, for the reason [`ChartDoc::attach_live`] is
    /// called there: `open` is the different-document entry and clears
    /// everything that belonged to the outgoing spec, this included.
    pub fn set_authored(&mut self, authored: Authored) {
        self.authored = Some(authored);
    }

    /// Declare what each tile of this dashboard is of, in plot order — the
    /// open-a-data-file path's, and nothing else's.
    /// Declare that this document is a generated dashboard laid out as a hero
    /// beside a column of `tiles`, or (with `None`) that it is one picture.
    ///
    /// Set by the open-a-data-file path from
    /// [`Dashboard::hero_index`](crate::dashboard::Dashboard::hero_index),
    /// which is where the layout is decided, and to `Some(0)` by opening a
    /// Protocol's panel, which is drawn beside its grid with no column.
    pub fn set_stacked_tiles(&mut self, tiles: Option<usize>) {
        self.stacked_tiles = tiles;
    }

    /// How many tiles stand in the column beside the hero — see
    /// [`Self::set_stacked_tiles`].
    #[must_use]
    pub const fn stacked_tiles(&self) -> Option<usize> {
        self.stacked_tiles
    }

    /// Hold the composed page at `height` logical points or taller.
    ///
    /// The transposed layout's rows have a height floor, so a grid pane too
    /// short to give them one composes a page taller than the pane and is
    /// scrolled. See [`crate::dashboard::row_stack_extent`].
    pub fn set_min_page_height(&mut self, height: f32) {
        self.min_page_height = height;
    }

    /// The floor [`Self::set_min_page_height`] last set: the page is composed
    /// at the taller of this and the room it is offered.
    #[must_use]
    pub const fn min_page_height(&self) -> f32 {
        self.min_page_height
    }

    /// Hold each column tile at `height` during layout when `Some`, or restore
    /// proportional stretching when `None`.
    pub fn set_column_tile_height(&mut self, height: Option<f32>) {
        self.column_tile_height = height;
    }

    /// Whether this document is a live generated tile grid rather than a
    /// non-tile, saved `drawn_over`, or historical `version_shown` view.
    #[must_use]
    pub(crate) fn supports_plot_placements(&self) -> bool {
        !self.tile_columns.is_empty() && self.drawn_over.is_none() && self.version_shown.is_none()
    }

    /// Set partial/re-homed per-plot placements for scoped list/wide-grid
    /// compositions (`None` restores standard full composition).
    pub(crate) fn set_plot_placements(
        &mut self,
        placements: Option<Vec<crate::pipeline::PlotPlacement>>,
    ) {
        self.plot_placements = if self.supports_plot_placements() {
            placements
        } else {
            None
        };
    }

    /// Window-space rect where plot `index` is drawn, respecting per-plot
    /// re-homing in [`Self::rehomed_plots`] when active.
    #[must_use]
    pub fn plot_window_rect_at(
        &self,
        page: egui::Rect,
        index: usize,
        plot: &crate::pipeline::PlotHandle,
    ) -> egui::Rect {
        if let Some(Some(rect)) = self.rehomed_plots.get(index) {
            return *rect;
        }
        if plot.rect.width <= 0.0 || plot.rect.height <= 0.0 {
            return egui::Rect::NOTHING;
        }
        plot_window_rect(page, self.pane_views, plot)
    }

    /// Page-to-window translation for pointer position `at`, accounting for
    /// per-plot re-homing in [`Self::rehomed_plots`] when active.
    #[must_use]
    pub fn page_offset_at(
        &self,
        page: egui::Rect,
        latched: Option<egui::Vec2>,
        at: Option<egui::Pos2>,
    ) -> Option<egui::Vec2> {
        if let Some(by) = latched {
            return Some(by);
        }
        if !self.rehomed_plots.is_empty() {
            if let Some(views) = self.pane_views {
                let at = at?;
                if views.second.contains(at) {
                    for (i, target) in self.rehomed_plots.iter().enumerate() {
                        let Some(target_rect) = target else {
                            continue;
                        };
                        if target_rect.contains(at) {
                            let plot = self.composed.plots.get(i)?;
                            #[allow(clippy::cast_possible_truncation)]
                            let raster_plot_min =
                                page.min + egui::vec2(plot.rect.x as f32, plot.rect.y as f32);
                            return Some(target_rect.min - raster_plot_min);
                        }
                    }
                    return None;
                }
                return views.first.contains(at).then_some(egui::Vec2::ZERO);
            }
        }
        page_offset(self.pane_views, page, latched, at)
    }

    /// Lay the page's hero out `hero` points wide and its tiles `tile` points
    /// wide, as declared widths a constrained `hconcat` shares its residual by
    /// — the pair [`Self::reflow_to`] writes on the live spec.
    ///
    /// Written on the live spec by the next [`Self::reflow_to`], which is
    /// where the offered box that goes with them is set: the two are one
    /// layout and a frame that wrote the widths without the box would compose
    /// a hero at the wrong share of the page.
    pub fn set_page_widths(&mut self, hero: f32, tile: f32) {
        self.page_widths = (hero, tile);
    }

    /// Switch between stacking the tiles of a generated multi-tile dashboard
    /// vertically (including plot 0) and placing plot 0 beside the column,
    /// returning whether the composition changed.
    pub fn set_column_stack(&mut self, stack: bool) -> bool {
        if self.drawn_over.is_some() || self.tile_columns.is_empty() {
            return false;
        }
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.restacks_to(stack))
        {
            // A restack renames the plots a shelf load's edits were put on: a
            // kept load lands on the stacking it was made for first, and a
            // preview's is dropped.
            self.settle_shelf_keep();
            self.cancel_shelf_load();
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let Some(remap) = live.set_column_stack(stack) else {
            return false;
        };
        for (_, contrib) in &mut self.active_selections {
            if let Some(next) = remap.get(&contrib.0) {
                contrib.0.clone_from(next);
            }
        }
        let _ = live.set_plot_placements(self.plot_placements.clone());
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: column stack reshape re-composite failed: {e}");
                false
            }
        }
    }

    /// Synchronise ephemeral x-scale overrides and x-axis title suppression on
    /// column tiles drawn in the grid's columns view. Passing `None` restores
    /// any prior transient overrides without mutating saved specs or pending edits.
    pub fn sync_grid_scales(&mut self, view: Option<(GridScale, usize, &[ColumnProfile])>) -> bool {
        if self.drawn_over.is_some() || self.version_shown.is_some() {
            self.plot_placements = None;
            return false;
        }
        if view.is_none() && self.tile_columns.len() <= crate::pipeline::WIDE_GRID_TILE_LIMIT {
            self.plot_placements = None;
        } else if view.is_some() && self.tile_columns.is_empty() {
            self.plot_placements = None;
            return false;
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if live.names_charts() {
            return false;
        }
        let mut targets = BTreeMap::new();
        if let Some((chosen, skip, table)) = view {
            let moments_by_col: std::collections::HashMap<
                &str,
                Option<&brightfield_engine::ColumnMoments>,
            > = table
                .iter()
                .map(|p| (p.name.as_str(), p.moments.as_ref()))
                .collect();
            for (i, facts) in self.tile_columns.iter().enumerate().skip(skip) {
                let Some(plot) = self.composed.plots.get(i) else {
                    continue;
                };
                targets.insert(
                    (plot.path.clone(), "xLabel".to_string()),
                    crate::pipeline::GridAttrTarget::Value(Some(
                        brightfield_spec::ast::SpecValue::Null,
                    )),
                );
                if facts.tile.as_deref() != Some(crate::chart_kinds::BINNED_HISTOGRAM.as_str()) {
                    continue;
                }
                let Some(axis) = crate::chart_item::binned_axis(plot, &facts.column) else {
                    continue;
                };
                let Some(key) = plot_scale_key(axis) else {
                    continue;
                };
                let moments = moments_by_col
                    .get(facts.column.as_str())
                    .copied()
                    .flatten()
                    .or(facts.moments.as_ref());
                let resolved = crate::grid_scale::resolve(chosen, moments);
                targets.insert(
                    (plot.path.clone(), key.to_string()),
                    crate::pipeline::GridAttrTarget::Scale(resolved.scale),
                );
            }
        }
        let scales_changed = live.apply_grid_scales(&targets);
        let placements_changed = live.set_plot_placements(self.plot_placements.clone());
        if !scales_changed && !placements_changed {
            return false;
        }
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: grid scale re-composite failed: {e}");
                false
            }
        }
    }

    pub fn set_tile_columns(&mut self, columns: Vec<ColumnFacts>) {
        self.tile_columns = columns;
        self.selected_tile = None;
        self.selected_untiled = None;
    }

    /// What every column of the table is, for the grid pane's header band.
    pub fn set_column_facts(&mut self, columns: &[ColumnFacts]) {
        self.column_facts = std::rc::Rc::new(crate::column_header::ColumnBandFacts::new(columns));
        self.grid_rows_facts = None;
    }

    /// **What the grid's header band describes**: [`Self::column_facts`]
    /// while the grid holds no condition, and those facts measured over the rows
    /// the grid's `where` keeps while one holds, once the window has read
    /// them. Until the first read under a condition answers, the band keeps
    /// the whole table's figures; while a newer condition is read, the last
    /// answer stays, as the grid's row count does.
    #[must_use]
    pub fn grid_band_facts(&self) -> std::rc::Rc<crate::column_header::ColumnBandFacts> {
        match &self.grid_rows_facts {
            Some((_, facts, _)) if self.grid_condition().is_some() => std::rc::Rc::clone(facts),
            _ => self.column_facts(),
        }
    }

    /// **The profiles of the rows the grid's `where` keeps**, the ones
    /// [`Self::grid_band_facts`] were measured from, while the band describes
    /// them: `None` while it describes the whole table.
    #[must_use]
    pub fn grid_rows_profiles(
        &self,
    ) -> Option<std::sync::Arc<[brightfield_engine::ColumnProfile]>> {
        self.grid_rows_facts
            .as_ref()
            .filter(|_| self.grid_condition().is_some())
            .map(|(_, _, profiles)| std::sync::Arc::clone(profiles))
    }

    /// The condition the grid's band was last measured under, while the band
    /// describes filtered rows: `None` while it describes the whole table.
    #[must_use]
    pub fn grid_band_condition(&self) -> Option<&str> {
        self.grid_rows_facts
            .as_ref()
            .filter(|_| self.grid_condition().is_some())
            .map(|(condition, _, _)| condition.as_str())
    }

    /// Keep `profiles`, the columns of the rows `condition` keeps, as what the
    /// grid's band describes while that condition holds.
    pub(crate) fn set_grid_rows_profile(
        &mut self,
        condition: String,
        profiles: std::sync::Arc<[brightfield_engine::ColumnProfile]>,
    ) {
        let facts = std::rc::Rc::new(self.column_facts.narrowed(&profiles));
        self.grid_rows_facts = Some((condition, facts, profiles));
    }

    /// Let the band describe the whole table again.
    pub(crate) fn clear_grid_rows_facts(&mut self) {
        self.grid_rows_facts = None;
    }

    /// The band's facts about this document's columns.
    ///
    /// Handed back behind an [`std::rc::Rc`] rather than as a reference, and
    /// that is load-bearing at exactly one call site: the grid item reads the
    /// facts and the live coordinator off the one `&mut ChartDoc` a pane's
    /// draw is handed, and the coordinator's accessor needs `&mut`. A cheap
    /// handle satisfies both borrows; a reference satisfies neither, and a
    /// clone would copy a column profile — the distribution's counts included
    /// — once per frame.
    #[must_use]
    pub fn column_facts(&self) -> std::rc::Rc<crate::column_header::ColumnBandFacts> {
        std::rc::Rc::clone(&self.column_facts)
    }

    /// Cache the FineType schema catalogue for the open document's bundle.
    pub fn set_catalogue(
        &mut self,
        catalogue: Option<std::sync::Arc<brightfield_engine::semantic::SchemaCatalogue>>,
    ) {
        self.catalogue = catalogue;
    }

    /// The FineType schema catalogue for the open document's bundle, if loaded.
    #[must_use]
    pub fn catalogue(&self) -> Option<&brightfield_engine::semantic::SchemaCatalogue> {
        self.catalogue.as_deref()
    }

    /// What each tile is of, in plot order.
    #[must_use]
    pub fn tile_columns(&self) -> &[ColumnFacts] {
        &self.tile_columns
    }

    /// Ask the window to open the settings of the axis part `hit` names.
    pub fn request_axis(&mut self, hit: crate::pipeline::AxisHit) {
        self.axis_request = Some(hit);
    }

    /// The axis part a press landed on since the window last asked, once.
    pub fn take_axis_request(&mut self) -> Option<crate::pipeline::AxisHit> {
        self.axis_request.take()
    }

    /// Select the column tile `plot` draws. Out-of-range indices select
    /// nothing rather than panicking: a document with no declared tile columns
    /// is the ordinary case for every dashboard that came from a spec.
    pub fn select_tile(&mut self, plot: usize) {
        self.selected_tile = (plot < self.tile_columns.len()).then_some(plot);
        self.selected_untiled = None;
    }

    /// Select by column name — what an outline row's click resolves to.
    /// A column this document draws no tile for is still selected, by name
    /// ([`Self::selected_column_name`]): the Outline's cursor lands on its row
    /// and `z` puts it on a channel, as a chip on the row does. A name the
    /// table has no column of selects nothing.
    ///
    /// Prefers an entry that is **not** the other half's joint tile: of a
    /// coordinate pair's two columns, the one sharing its name with the
    /// joint map's own [`Tile::column`](crate::dashboard::Tile::column) names
    /// two entries in [`Self::tile_columns`] — the map's and its own
    /// histogram's — and [`crate::one_step::OneStepProtocol::tiles`] — what
    /// [`Self::tile_columns`] is set from — lists the map ahead of either
    /// coordinate's own histogram, so a plain forward search meets the map
    /// first for that column's row. The map's own entry is the one with
    /// [`ColumnFacts::paired`] set — the histogram entry a coordinate column
    /// also has is drawn on its own, so `paired` is `None` on it — so
    /// filtering that out first and falling back to an unfiltered search
    /// keeps the outline picking the map when a name has no separate entry of
    /// its own to fall back to.
    pub fn select_column(&mut self, column: &str) {
        self.selected_tile = self
            .tile_columns
            .iter()
            .position(|c| c.column == column && c.paired.is_none())
            .or_else(|| self.tile_columns.iter().position(|c| c.column == column));
        self.selected_untiled = match self.selected_tile {
            Some(_) => None,
            None => self.column_facts.get(column).map(|c| c.column.clone()),
        };
    }

    /// The name of the column selected, whether the dashboard draws a tile for
    /// it or not — what the Outline's cursor follows. [`Self::selected_column`]
    /// is the tile's facts and is `None` for a column with no tile.
    #[must_use]
    pub fn selected_column_name(&self) -> Option<&str> {
        self.selected_column()
            .map(|c| c.column.as_str())
            .or(self.selected_untiled.as_deref())
    }

    /// The column the inspector is showing, if one is selected.
    #[must_use]
    pub fn selected_column(&self) -> Option<&ColumnFacts> {
        self.selected_tile.and_then(|i| self.tile_columns.get(i))
    }

    /// Reserve the raster's rect in `ui` and paint the composited dashboard
    /// into it, returning the rect — `None` when the surface reserved nothing.
    ///
    /// **The one place the chart's picture reaches the screen**, reached the
    /// two ways the chart pane's `match module_of(doc)` has arms for: through
    /// [`ModuleHost::draw_module`] for a document carrying an [`Authored`]
    /// record, and directly for a document carrying none. One routine rather
    /// than two, so the two documents cannot drift into two pictures — what
    /// differs between them is which of them a registry gets to decide, not
    /// how the pixels arrive.
    ///
    /// With no device behind the document the raster is blank rather than
    /// apologetic — a headless document is a test fixture — but the *layout*
    /// still happens: the geometry the exercise tests hold is produced with
    /// and without a GPU alike.
    pub fn present_raster(&mut self, ui: &mut egui::Ui) -> Option<egui::Rect> {
        let (w, h) = (self.composed.width, self.composed.height);
        let rect = match self.canvas_texture() {
            Some(texture) => {
                let mut frame = EguiChartFrame::new(ui, texture);
                frame.present(PixelSize {
                    width: w,
                    height: h,
                });
                frame.reserved()
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(w as f32, h as f32),
                    egui::Sense::click_and_drag(),
                );
                Some(rect)
            }
        };
        self.raster_rect = rect;
        rect
    }

    /// The presented texture, if a device is behind this document and a frame
    /// has rastered. The chart pane's read — the canvas slot itself stays
    /// private to this module.
    #[must_use]
    pub(crate) fn canvas_texture(&self) -> Option<egui::TextureId> {
        self.canvas.texture()
    }

    /// The device this document rasters on, when there is one: what a
    /// Protocol's panel tiles raster into, each in a slot of its own, while
    /// the canvas shows them rather than this document.
    pub(crate) fn canvas_host(&mut self) -> Option<&mut EguiCanvasHost> {
        self.canvas.host_mut()
    }

    /// Whether there is a dashboard to draw.
    ///
    /// A composed dashboard's size is the union of its placed plots' rects, and
    /// [`crate::pipeline::compose_spec`] fails outright rather than returning a
    /// dashboard with none, so zero area means zero plots.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.composed.width == 0 || self.composed.height == 0
    }

    /// The dashboard's title, or the product's if the spec named none.
    #[must_use]
    pub fn title(&self) -> &str {
        self.composed.title.as_deref().unwrap_or("Brightfield")
    }

    /// Declare which panes the frame laid out, so the host can free the canvas
    /// slot of any pane that has gone. See [`crate::window::MeridianApp`]'s
    /// sweep, which is the only caller and which explains what it hands in.
    pub(crate) fn sweep(&mut self, visible: &BTreeSet<PaneKey>) {
        if let Some(host) = self.canvas.host_mut() {
            host.end_frame(visible);
        }
    }

    /// Draw this document's picture in `mode`, re-composing it if it was drawn
    /// in the other one — and say whether the picture changed.
    ///
    /// A composed scene is a finished list of drawing commands whose brushes
    /// are already resolved, so there is no in-place re-ink: a mode the picture
    /// does not agree with means composing again. That is only possible with a
    /// live session behind the document; a one-shot composition (the capture
    /// tiers, the shipped starts) keeps the mode it was composed at, which is
    /// why the compose entry points take one.
    ///
    /// `false` when the picture already agrees, when there is no session, and
    /// when the engine refused the re-composite — the previous picture stands
    /// in that last case, as it does for a refused gesture and a refused
    /// reflow.
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.composed.mode == mode {
            return false;
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if !live.set_mode(mode) {
            return false;
        }
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: re-composite for the {mode:?} theme failed: {e}");
                false
            }
        }
    }

    /// Rasterise the Vello dashboard onto a shared-device texture at the current
    /// HiDPI scale and register it for zero-copy egui sampling — only when
    /// [`CanvasKey`] actually changed.
    ///
    /// The composited scene is in logical coordinates, so it is scaled by `ppp`
    /// onto the device-resolution texture (the same scale-the-scene step the
    /// app's dump path uses) — otherwise the logical-sized scene would fill only
    /// the top-left corner of the larger texture.
    ///
    /// The mode reaches the SCENE here, through [`Self::set_mode`], rather than
    /// reaching the base tone under it and stopping. That ordering is the fix:
    /// the key below has carried `dark` since the theme work landed, so a dark
    /// window already re-rastered — over a scene whose colours were still
    /// resolved from light tokens, which is what put a white slab where the
    /// chart is. `the_generated_dashboard_dark_baseline` in
    /// `tests/dashboard_baseline.rs` holds it: remove this line and it counts
    /// 210639 light-surface pixels in a dark window.
    pub(crate) fn present(&mut self, ppp: f32, mode: Mode) {
        self.set_mode(mode);
        let dev = PixelSize {
            width: ((self.composed.width as f32) * ppp).round().max(1.0) as u32,
            height: ((self.composed.height as f32) * ppp).round().max(1.0) as u32,
        };
        let key = CanvasKey {
            dev_width: dev.width,
            dev_height: dev.height,
            dark: mode.is_dark(),
        };
        if self.canvas.presented(&key) {
            return;
        }
        let Some(host) = self.canvas.host_mut() else {
            return;
        };
        // The raster's base tone, under the composited scene. It used to be
        // `INK_LIGHT.page`/`INK_DARK.page` — the page behind a window. The
        // raster sits inside a pane now, so it takes the pane's surface: the
        // same token `chrome::pane_frame` fills the pane with, and the same one
        // the DAG raster resolves. `compose_dashboard` paints its own background
        // across the whole extent, so this shows through the scene's antialiased
        // edges rather than as an area of its own.
        let base = Color::from_token(semantic(mode.is_dark()).surfaces.raised);
        let mut scaled = vello::Scene::new();
        scaled.append(
            &self.composed.scene,
            Some(kurbo::Affine::scale(f64::from(ppp))),
        );
        let id = host.present_keyed(CHART_PANE, &scaled, dev, base);
        self.canvas.record(key, id);
    }
}

// ---------------------------------------------------------------------------
// The document as a chart-module host.
// ---------------------------------------------------------------------------

/// The chart document hosts the shell's chart kinds.
///
/// This is the seam [`brightfield_workbench`] draws between "a chart kind is
/// data" and "something has to rasterise it": a kind builds a spec and stops,
/// and the spec comes back to the document, which owns the composer, the canvas
/// host and the GPU handle that crate has none of.
impl ModuleHost for ChartDoc {
    /// Spec **source** — see [`crate::chart_kinds`] for why a chart kind in
    /// this shell builds a document rather than a structured intermediate.
    type Spec = String;

    fn chart_kinds(&self) -> &ChartKindRegistry<String> {
        chart_kinds::registry()
    }

    /// Present the picture this module's spec asked for.
    ///
    /// **What this checks, and what it does not.** The spec a module hands over
    /// is rebuilt from its kind and its columns every frame, and the block in
    /// [`Authored`] is what the kind built when the document was opened — so an
    /// equal pair means the module still names the picture on screen, over the
    /// same columns. It is not the source the raster was composed from: that is
    /// the whole generated dashboard, and the tile form of a kind is not its
    /// standalone form (`dashboard`'s header says why). Presenting under a
    /// module whose spec has changed would put one chart under another chart's
    /// module, so a disagreement draws nothing rather than something wrong. It
    /// does not compose the incoming spec — a document whose module has moved on
    /// stays blank until something re-opens it, and composing here is the
    /// follow-on that would fix that.
    ///
    /// No shipped kind can reach the disagreement today, and the two reasons
    /// are each checkable rather than remembered: no kind declares a control
    /// (`chart_kinds`'s
    /// `no_kind_declares_a_control_that_the_pane_would_have_to_remember`), and
    /// `ChartModule::set_fields` has no call site in the workspace, so a
    /// module's columns are whatever the document handed it. It is reachable
    /// from a test, which is where it is held.
    fn draw_module(&mut self, spec: &String, ui: &mut egui::Ui) {
        if self.authored.as_ref().map(|a| a.block.as_str()) != Some(spec.as_str()) {
            return;
        }
        self.present_raster(ui);
    }
}

// ---------------------------------------------------------------------------
// Unit tests — the document's live seam, which only this module can drive
// through the private fields.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::LiveDashboard;
    use crate::shelf::{Binding, RowEdit, ShelfChannels};
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::SqlPredicate;
    use brightfield_spec::ast::SpecValue;
    use brightfield_spec::edit;
    use brightfield_spec::layout::{PlotAxis, ScaleType};
    use brightfield_sql::ir::ScalarValue;
    use brightfield_workbench::channel::ShelfChannel;

    #[test]
    fn a_banner_says_an_errors_first_line_cut_short() {
        let error = "\nBinder Error: Referenced column \"x\" not found\n\
                     Candidate bindings: \"y\"\n\nLINE 1: SELECT ...";
        assert_eq!(
            banner_error(error),
            "Binder Error: Referenced column \"x\" not found"
        );
        let long = "e".repeat(BANNER_ERROR_CHARS * 3);
        let said = banner_error(&long);
        assert_eq!(said.chars().count(), BANNER_ERROR_CHARS);
        assert!(said.ends_with('\u{2026}'), "{said}");
        assert_eq!(banner_error("short"), "short");
    }

    #[test]
    fn a_fault_in_brightfields_words_is_said_whole_and_the_engines_cut() {
        let own = "x\n".repeat(150);
        let fault = ChartFault::new("t", own.clone());
        assert_eq!(
            (fault.said.as_str(), fault.log.as_ref()),
            (own.as_str(), None)
        );
        let engine = ChartFault::engine("t", "first\nsecond");
        assert_eq!(engine.said, "first");
        assert_eq!(engine.detail, "first\nsecond");
        assert_eq!(engine.log.as_deref(), Some("first\nsecond"));
    }

    /// A brushable spec with a slider-backed param — both live seams in one
    /// fixture.
    const SPEC: &str = r#"
params:
  brush:
    select: intersect
  threshold: 0
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush, filter: "x > $threshold" }
    x: x
    y: y
"#;

    fn live_doc() -> ChartDoc {
        let mut live = LiveDashboard::load_str(SPEC, None).expect("load");
        let composed = live.present().expect("first paint");
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc
    }

    /// The chart-side gesture path end to end: a STRUCTURED interval clause
    /// through `apply_interaction` re-queries and re-presents, the committed
    /// selection is tracked, and `clear_selection` retracts it — the
    /// clear-selection verb's whole arm, without a window anywhere.
    #[test]
    fn a_structured_interval_brush_applies_and_clears_through_the_document() {
        let mut doc = live_doc();
        assert!(doc.is_live());
        assert!(!doc.selection_active(), "nothing committed at boot");

        let applied = doc.apply_interaction(Interaction::Select {
            name: "brush".to_string(),
            contributor: ComponentPath("root/plot[9]".to_string()),
            predicate: SqlPredicate::Interval {
                column: "x".to_string(),
                lo: ScalarValue::Float(2.0),
                hi: ScalarValue::Float(3.0),
                meta: None,
            },
        });
        assert!(applied, "a live document applies");
        assert!(doc.selection_active(), "the commitment is tracked");
        assert!(
            doc.composed.width > 0 && doc.composed.height > 0,
            "the re-composite replaced the picture"
        );

        doc.clear_selection();
        assert!(!doc.selection_active(), "clear-selection retracts");
    }

    /// A one-shot document refuses every interaction — a still frame is a
    /// still frame, and the capture tiers depend on that.
    #[test]
    fn a_one_shot_document_applies_nothing() {
        let mut doc = ChartDoc::empty();
        assert!(!doc.apply_interaction(Interaction::SetParam {
            name: "threshold".to_string(),
            value: SpecValue::Float(2.0),
        }));
        assert!(!doc.set_param("threshold", 2.0));
        assert!(!doc.is_live());
    }

    /// The param seam over a spec with a real slider widget: `set_param`
    /// pushes the value into DuckDB, and the next composition's surfaced
    /// control carries the value the slider was dragged to — not the spec's
    /// boot value, which is what would make the control snap back under the
    /// user's pointer.
    #[test]
    fn set_param_re_queries_and_the_surfaced_control_keeps_the_new_value() {
        const SLIDER_SPEC: &str = r#"
params:
  threshold: 1
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
vconcat:
  - plot:
      - { mark: dot, data: { from: t, filter: "x > $threshold" }, x: x, y: y }
  - input: slider
    label: Threshold
    as: $threshold
    min: 0
    max: 3
    step: 1
"#;
        let mut live = LiveDashboard::load_str(SLIDER_SPEC, None).expect("load");
        let composed = live.present().expect("first paint");
        assert_eq!(
            composed.params,
            vec![crate::pipeline::ParamControl {
                name: "threshold".to_string(),
                value: 1.0,
                min: 0.0,
                max: 3.0,
                step: Some(1.0),
            }],
            "the widget's own range is what the rail binds"
        );
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);

        assert!(doc.set_param("threshold", 2.0));
        let control = doc
            .composed
            .params
            .iter()
            .find(|p| p.name == "threshold")
            .expect("the control survives the re-composite");
        assert!(
            (control.value - 2.0).abs() < f64::EPSILON,
            "the surfaced control snapped back to {}",
            control.value
        );
    }

    #[test]
    fn pending_edits_stay_canonical_across_column_stack_and_save_on_the_right_plot() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("metrics.csv");
        let mut body = String::from("age,income\n");
        for i in 1..=60 {
            body.push_str(&format!("{},{}.0\n", 10 + i * 2, i * 10));
        }
        std::fs::write(&csv, body).expect("csv writes");

        let profiles = crate::data_file::columns_of(
            &csv,
            &crate::data_file::OpenOptions {
                extension_directory: Some(dir.path().join("cold-ext")),
                ..crate::data_file::OpenOptions::default()
            },
        )
        .expect("profiles");
        let dash = crate::dashboard::Dashboard::of(&csv, &profiles);
        assert!(dash
            .tiles()
            .first()
            .is_some_and(|t| t.paired_column().is_none()));
        let spec_text = dash.to_spec();
        let chart_path = dir.path().join("chart.yaml");
        std::fs::write(&chart_path, &spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(&spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let tiles = crate::one_step::tiles_in_plot_order(&profiles, &dash);

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());
        doc.set_tile_columns(tiles);

        // (a) Edit tile 1 while unstacked, then switch to Columns stacking.
        assert!(doc.set_plot_scale(1, PlotAxis::X, ScaleType::Log));
        assert_eq!(doc.unsaved_edits().len(), 1);
        assert_eq!(
            doc.unsaved_edits()[0].plot_path(),
            "root/hconcat[2]/vconcat[0]"
        );

        assert!(doc.set_column_stack(true));
        assert!(doc.is_column_stacked());
        assert_eq!(
            doc.unsaved_edits()[0].plot_path(),
            "root/hconcat[2]/vconcat[0]",
            "set_column_stack must keep pending_edits in canonical unstacked paths"
        );
        assert!(
            !doc.unsaved_changes(&chart_path).is_empty(),
            "unsaved_changes must remain populated while stacked"
        );
        let save = doc
            .save_text(&chart_path)
            .expect("save_text while stacked succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        assert_eq!(
            edit::plot_at_path(&saved_spec, "root/hconcat[2]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
        assert!(
            edit::plot_at_path(&saved_spec, "root/hconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale"))
                .is_none()
        );

        // (b) Make an additional edit on tile 0 while in Columns stacked mode.
        assert!(doc.set_plot_scale(0, PlotAxis::X, ScaleType::Log));
        assert_eq!(doc.unsaved_edits().len(), 2);
        assert_eq!(
            doc.unsaved_edits()[1].plot_path(),
            "root/hconcat[0]/vconcat[0]",
            "edits recorded while stacked must canonicalize to the unstacked path"
        );
        assert!(
            !doc.unsaved_changes(&chart_path).is_empty(),
            "unsaved_changes must reflect edits made while stacked"
        );
        let save_both = doc
            .save_text(&chart_path)
            .expect("save_text after stacked edit succeeds")
            .expect("save_text yields text");
        let saved_both =
            brightfield_spec::parse_spec(&save_both.text, brightfield_spec::Format::Yaml)
                .expect("saved YAML parses")
                .spec;
        assert_eq!(
            edit::plot_at_path(&saved_both, "root/hconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
        assert_eq!(
            edit::plot_at_path(&saved_both, "root/hconcat[2]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );

        // `save_text_over_unread` and `keep_unsaved_at` also succeed while stacked.
        let history = brightfield_protocol::HistoryStore::At(dir.path().join("versions"));
        doc.keep_unsaved_at(&chart_path, Some(&history))
            .expect("keep_unsaved_at while stacked succeeds");

        let unread = dir.path().join("unread.yaml");
        std::fs::write(&unread, "plot:\n  - mark: dot\n").expect("unread chart writes");
        doc.set_unread_chart(unread.clone());
        let save_unread = doc
            .save_text(&unread)
            .expect("save_text_over_unread while stacked succeeds")
            .expect("save_text_over_unread yields text");
        let saved_unread =
            brightfield_spec::parse_spec(&save_unread.text, brightfield_spec::Format::Yaml)
                .expect("unread override YAML parses")
                .spec;
        assert_eq!(
            edit::plot_at_path(&saved_unread, "root/hconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
    }

    #[test]
    fn below_colour_legend_in_column_stack_saves_canonically_and_unstacks() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("metrics.csv");
        let mut body = String::from("age,income\n");
        for i in 1..=60 {
            body.push_str(&format!("{},{}.0\n", 10 + i * 2, i * 10));
        }
        std::fs::write(&csv, body).expect("csv writes");

        let profiles = crate::data_file::columns_of(
            &csv,
            &crate::data_file::OpenOptions {
                extension_directory: Some(dir.path().join("cold-ext")),
                ..crate::data_file::OpenOptions::default()
            },
        )
        .expect("profiles");
        let dash = crate::dashboard::Dashboard::of(&csv, &profiles);
        let spec_text = dash.to_spec();
        let chart_path = dir.path().join("chart.yaml");
        std::fs::write(&chart_path, &spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(&spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let tiles = crate::one_step::tiles_in_plot_order(&profiles, &dash);

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());
        doc.set_tile_columns(tiles);

        assert!(doc.set_column_stack(true));
        assert!(doc.is_column_stacked());

        // Put colour on tile 1, then move its colour legend below while stacked.
        assert!(doc.keep_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(doc.set_axis_row(
            1,
            &RowEdit {
                channel: ShelfChannel::Colour,
                row: crate::shelf::LEGEND_ROW,
                value: crate::shelf::SettingValue::Word("below".to_string()),
            },
        ));
        assert!(
            doc.is_column_stacked(),
            "wrapping a tile in a vconcat for a below legend must keep column_stacked true"
        );
        assert!(
            matches!(
                doc.unsaved_edits().last(),
                Some(ChartEdit::PlaceColourLegend {
                    plot,
                    at: edit::LegendPlacement::Below,
                }) if plot.0 == "root/hconcat[2]/vconcat[0]"
            ),
            "PlaceColourLegend must be stored on the canonical unstacked path: {:?}",
            doc.unsaved_edits()
        );
        assert_eq!(doc.composed.plots[1].path, "root/vconcat[1]/vconcat[0]");

        // A follow-up edit targets the nested path inside the stacked wrapper
        // and must also canonicalize to the matching nested unstacked path.
        assert!(doc.set_plot_scale(1, PlotAxis::X, ScaleType::Log));
        assert_eq!(
            doc.unsaved_edits().last().map(ChartEdit::plot_path),
            Some("root/hconcat[2]/vconcat[0]/vconcat[0]")
        );

        assert!(
            !doc.unsaved_changes(&chart_path).is_empty(),
            "unsaved_changes must remain populated with legend and nested edits"
        );
        let save = doc
            .save_text(&chart_path)
            .expect("save_text while stacked with below legend succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        assert_eq!(
            edit::colour_legend_placement(&saved_spec, "root/hconcat[2]/vconcat[0]/vconcat[0]"),
            edit::LegendPlacement::Below
        );
        assert_eq!(
            edit::plot_at_path(&saved_spec, "root/hconcat[2]/vconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );

        // Switching back to Rows cleanly unstacks the legend-wrapped tile.
        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());
        assert_eq!(
            doc.composed.plots[1].path,
            "root/hconcat[2]/vconcat[0]/vconcat[0]"
        );
        let save_unstacked = doc
            .save_text(&chart_path)
            .expect("save_text after unstacking succeeds")
            .expect("save_text yields text");
        let saved_unstacked =
            brightfield_spec::parse_spec(&save_unstacked.text, brightfield_spec::Format::Yaml)
                .expect("saved YAML after unstacking parses")
                .spec;
        assert_eq!(
            edit::colour_legend_placement(
                &saved_unstacked,
                "root/hconcat[2]/vconcat[0]/vconcat[0]"
            ),
            edit::LegendPlacement::Below
        );
    }

    #[test]
    fn authored_vconcat_chart_keeps_edit_paths_when_not_stacked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chart_path = dir.path().join("vconcat_chart.yaml");
        let spec_text = "\
data:
  t:
    - { a: 1, b: 10 }
    - { a: 2, b: 20 }
    - { a: 4, b: 40 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
    width: 300
    height: 180
  - plot:
      - mark: dot
        data: { from: t }
        x: b
        y: a
    width: 300
    height: 180
";
        std::fs::write(&chart_path, spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());

        assert!(
            doc.live_dashboard().is_some_and(|l| !l.is_column_stacked()),
            "an authored vconcat chart must not report column_stacked"
        );
        assert!(!doc.is_column_stacked());
        assert!(!doc.set_column_stack(false));
        assert!(!doc.set_column_stack(true));

        // Edits on an unstacked chart whose root is its own `vconcat` keep
        // their `root/vconcat[...]` paths unchanged.
        assert!(doc.set_plot_scale(1, PlotAxis::X, ScaleType::Log));
        assert_eq!(doc.unsaved_edits().len(), 1);
        assert_eq!(doc.unsaved_edits()[0].plot_path(), "root/vconcat[1]");

        let save = doc
            .save_text(&chart_path)
            .expect("save_text on authored vconcat succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        assert_eq!(
            edit::plot_at_path(&saved_spec, "root/vconcat[1]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
        assert!(edit::plot_at_path(&saved_spec, "root/vconcat[0]")
            .and_then(|p| p.attributes.get("xScale"))
            .is_none());
    }

    #[test]
    fn moving_shelf_preview_after_switching_to_rows_keeps_stack_flag_and_saves_canonically() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("metrics.csv");
        let mut body = String::from("age,income,score\n");
        for i in 1..=60 {
            body.push_str(&format!("{},{}.0,{}\n", 10 + i * 2, i * 10, i * 3));
        }
        std::fs::write(&csv, body).expect("csv writes");

        let profiles = crate::data_file::columns_of(
            &csv,
            &crate::data_file::OpenOptions {
                extension_directory: Some(dir.path().join("cold-ext")),
                ..crate::data_file::OpenOptions::default()
            },
        )
        .expect("profiles");
        let dash = crate::dashboard::Dashboard::of(&csv, &profiles);
        let spec_text = dash.to_spec();
        let chart_path = dir.path().join("chart.yaml");
        std::fs::write(&chart_path, &spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(&spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let tiles = crate::one_step::tiles_in_plot_order(&profiles, &dash);

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());
        doc.set_tile_columns(tiles);

        // Start in Columns, preview a shelf column, then switch the grid to Rows.
        assert!(doc.set_column_stack(true));
        assert!(doc.is_column_stacked());
        assert!(doc.preview_shelf_column(1, ShelfChannel::Colour, "age", &profiles));
        assert!(doc.is_column_stacked());

        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());

        // Moving the preview to another column rebuilds `preview.kept` (still
        // stacked), so the rebuilt live dashboard must keep `column_stacked`
        // true rather than copying `false` from the unstacked preview.
        assert!(doc.preview_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(doc.is_column_stacked());

        // Also check `preview_axis_row` against the stacked `preview.kept`
        // after switching to Rows, then move back to the column preview.
        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());
        assert!(doc.preview_axis_row(
            1,
            &RowEdit {
                channel: ShelfChannel::X,
                row: crate::shelf::TITLE_ROW,
                value: crate::shelf::SettingValue::Word("Preview X".to_string()),
            },
        ));
        assert!(doc.is_column_stacked());
        assert!(doc.preview_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(doc.is_column_stacked());

        // Switching back to Rows must unstack cleanly, and keeping the previewed
        // edit must store a canonical `root/hconcat[...]` path that saves.
        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());
        assert_eq!(doc.composed.plots[1].path, "root/hconcat[2]/vconcat[0]");

        assert!(doc.keep_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(!doc.unsaved_edits().is_empty());
        assert!(
            doc.unsaved_edits()
                .iter()
                .all(|e| e.plot_path() == "root/hconcat[2]/vconcat[0]"),
            "all kept edits must store canonical unstacked paths: {:?}",
            doc.unsaved_edits()
        );
        assert_eq!(doc.last_shelf_edit(), Some("colour: none \u{2192} income"));

        let save = doc
            .save_text(&chart_path)
            .expect("save_text after unstacked keep succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        let saved_plot = edit::plot_at_path(&saved_spec, "root/hconcat[2]/vconcat[0]")
            .expect("canonical plot exists in saved spec");
        assert_eq!(
            ShelfChannels::of_plot(saved_plot).map(|c| c.colour),
            Some(Binding::Column("income".to_string()))
        );
    }

    #[test]
    fn sync_grid_scales_clears_plot_placements_when_drawn_over_version_or_tiles_disallow() {
        let mut doc = ChartDoc::empty();
        doc.plot_placements = Some(vec![crate::pipeline::PlotPlacement::Hero]);
        assert!(!doc.supports_plot_placements());
        assert!(!doc.sync_grid_scales(None));
        assert!(doc.plot_placements.is_none());

        doc.tile_columns = vec![crate::one_step::facts_of_column(
            &brightfield_engine::ColumnProfile {
                name: "x".to_string(),
                type_name: "DOUBLE".to_string(),
                non_null: 10,
                nulls: 0,
                distinct: 5,
                min: None,
                max: None,
                semantic: brightfield_engine::SemanticType::NotAsked,
                temporal: None,
                top: None,
                example: None,
                moments: None,
                distinct_approximate: false,
                top_values: Vec::new(),
            },
        )];
        assert!(doc.supports_plot_placements());
        doc.set_plot_placements(Some(vec![crate::pipeline::PlotPlacement::Hero]));
        assert!(doc.plot_placements.is_some());

        doc.drawn_over = Some(crate::dashboard_file::DrawnOver {
            charts_dir: std::path::PathBuf::new(),
            rows: Vec::new(),
        });
        assert!(!doc.supports_plot_placements());
        assert!(!doc.sync_grid_scales(None));
        assert!(doc.plot_placements.is_none());

        doc.set_plot_placements(Some(vec![crate::pipeline::PlotPlacement::Hero]));
        assert!(doc.plot_placements.is_none());
    }
}

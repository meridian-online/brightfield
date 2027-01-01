//! One window, one arrangement, two documents behind it.
//!
//! [`MeridianApp`] is the whole of the product's UI: a [`Workspace`] holding
//! the window's one dock tree, the chart document and its items, the protocol
//! document and its items, and the one set of regions drawn over the lot.
//! [`MeridianApp::draw`] is the single frame source every tier shares — the
//! live `eframe` window, the headless `brightfield-shot` binary and the
//! `egui_kittest` pixel tier all call it, so what an agent sees in a PNG is
//! what ships.
//!
//! # What this replaces
//!
//! Two `eframe::App` implementations over two disjoint shells, chosen at boot
//! by sniffing the spec. A dashboard opened one window; a protocol manifest
//! opened a different one. The chart and the DAG could not be on screen
//! together, and the fork was load-bearing in four places at once — the live
//! binary, both halves of the capture path, and the shot binary — so no one of
//! them could be collapsed on its own.
//!
//! # Why two documents rather than one
//!
//! [`ChartDoc`] and [`ProtocolDoc`] are unrelated types and stay that way. The
//! workbench never asked them to meet: `Workspace` carries no document at all,
//! and `egui_tiles::Tree::ui` takes `&mut dyn Behavior<PaneKey>`, so a
//! `PaneChrome<'_, ChartDoc>` and a `PaneChrome<'_, ProtocolDoc>` are both
//! accepted by the same tree method with no shared type between them. This app
//! therefore holds the two `(document, items)` pairs as sibling fields, and a
//! region hands its pane to whichever of the two owns it.
//!
//! The alternatives were considered and rejected in the same breath. An
//! `enum Doc { Chart(..), Protocol(..) }` compiles, but every one of the six
//! `Item` impls would then have to match the enum and silently no-op on the
//! wrong variant — and `Item::subject` has no error channel, so a mismatch
//! would return a blank `Subject` rather than fail. A `dyn AnyDoc` compiles at
//! the workbench boundary (every bound there is `D: ?Sized` already) but means
//! rewriting all six impls to downcast through `Any`, which converts a
//! compile-time guarantee into a runtime panic. Both cost more than the eight
//! duplicated lines the match arms cost, and both give up the property that
//! makes the contract worth having: a pane is handed exactly one document, and
//! it is the document that pane reads.
//!
//! **Two documents is not two views.** The window is one Protocol: the spine
//! in the navigator rail, the step list in the ledger rail and a chart on the
//! canvas are regions of one arrangement, drawn in the same frame, and no
//! control moves between them. What the canvas holds is [`CanvasHolds`], a
//! latch reconciled each frame from the documents through
//! [`graph_takes_the_canvas`] — except where a reader has chosen it
//! directly, by clicking the graph chip, and the reconciliation holds that
//! choice rather than overriding it.
//!
//! # Both documents are always loaded
//!
//! The window holds both whether or not the spec on the command line described
//! them, so the one the spec did not describe boots *empty* —
//! `Composed::empty()` or `ProtocolInputs::empty()` — which every pane already
//! answers with a real empty state, gated by
//! [`brightfield_workbench::audit`] in the contract tests. It is a live
//! document with a canvas host behind it, not a headless one, so it can raster
//! the moment it gains content.

use std::collections::BTreeSet;
use std::path::PathBuf;

use egui_tiles::{Container, Tile};

use brightfield_keys::activity::SPLIT_CANVAS;
use brightfield_keys::Frecency;
use brightfield_protocol::graph::{AssetId, StepId};
use brightfield_workbench::arrangement::{self, Occupant, Projection, Region, RegionId};
use brightfield_workbench::workspace::{tabs_holding, tile_of};
use brightfield_workbench::{
    chrome, DirtyTracker, ItemId, ItemMap, PaneKey, SavedLayout, StatusEntry, Subject,
    ToolbarEntry, WindowGeometry, Workspace,
};
use meridian_egui::{Notification, NotificationId, NotificationLayer, Severity, Toast, ToastLayer};

use crate::app::{chart_registry, ChartDoc, ChartFault, CHART, CONTROLS};
use crate::canvas::EguiCanvasHost;
use crate::column_profiles::ColumnProfiles;
use crate::design::Mode;
use crate::inspector::{
    CommandsHandle, InspectedHandle, InspectorPane, RetypeHandle, SectionHandle, Selection,
    TableHandle,
};
use crate::panel_tiles::PanelTiles;
use crate::pipeline::Composed;
use crate::protocol::{protocol_registry, NodeView, ProtocolDoc, ProtocolModel, STEPS};
use crate::typed_sql::{TypedReads, TYPED_PAUSE};

// ---------------------------------------------------------------------------
// The window's own chrome budget.
// ---------------------------------------------------------------------------

/// The height of the window's top bar in logical points: a grid row for its
/// content, with the panel's own vertical padding above and below.
///
/// **Declared, not measured.** A content-sized `Panel` is a component that does
/// not expose its height until a frame has run, and the window size is computed
/// before any frame exists — `main.rs` sizes the window from it. The previous
/// answer to that on the chart side was to guess a spacing constant that
/// happened to look close, and the guess was 17 logical points short, so the
/// window clipped the bottom of its own chart. Pinning the band with
/// [`Panel::exact_size`](egui::containers::Panel::exact_size) turns the guess
/// into a fact.
///
/// **It has to be at least as tall as the band's content.** `exact_size` does
/// not shrink a band to fit: it clamps the rect the panel *reports*, while the
/// content goes on occupying what it wanted, so a band pinned shorter than its
/// content hands its sibling less than the number the window arithmetic
/// subtracted. A band whose content grows past this clips rather than pushing
/// the dock around.
///
/// One spelling of the number the arrangement declares for the title band,
/// re-exported here because callers outside this crate were reading it from
/// this path before the arrangement existed. The draw path does **not** read
/// this: it reads the region, so a band's height and this constant cannot
/// come apart.
pub const BAR_HEIGHT: f32 = arrangement::TITLE_BAND_HEIGHT;

/// The inset between the window edge and the dock.
///
/// The value `egui::Frame::central_panel` would have used anyway, said on the
/// spacing ladder and passed in explicitly, for the same reason as [`BAR_HEIGHT`]:
/// a term the window arithmetic has to subtract has to be a number this
/// workspace can name. It lives on the chrome token set beside the other region
/// measures — [`chrome::view_padding`] — and is re-exported here for the
/// callers that were reading it from this path.
pub const DOCK_INSET: f32 = chrome::view_padding();

/// The inspector rail's default width, outer — including its own frame.
///
/// One spelling of the number that lives in
/// [`brightfield_workbench::arrangement`], re-exported here because callers
/// outside this crate were reading it from this path before the arrangement
/// existed. The draw path does **not** read this: it reads the region.
pub const INSPECTOR_RAIL_WIDTH: f32 = arrangement::INSPECTOR_RAIL_WIDTH;

/// The inspector rail's minimum width, outer — the point past which
/// `Panel::resizable` refuses to narrow it further. As
/// [`INSPECTOR_RAIL_WIDTH`], one spelling of the arrangement's number.
pub const INSPECTOR_RAIL_MIN_WIDTH: f32 = arrangement::INSPECTOR_RAIL_MIN_WIDTH;

/// What [`MeridianApp::title`] appends when the window holds an edit its file
/// does not.
///
/// The window's one sign for unsaved work is the dot the editor pane's tab
/// draws; this is that dot as a title can carry it. It is the bullet
/// character rather than a drawn shape, because a title is text.
pub const UNSAVED_MARK: &str = "\u{2022}";

/// The `run-protocol` verb's longname — the registry's, spelled once here for
/// the window's dispatch, its key and the palette.
pub const RUN_PROTOCOL: &str = "run-protocol";

/// The `run-protocol-tests` verb's longname — runs `arc test` for the open
/// Protocol from the palette or the console's Tests pane.
pub const RUN_PROTOCOL_TESTS: &str = "run-protocol-tests";

/// The `open-protocol-tests` verb's longname — opens the console on the Tests tab.
pub const OPEN_PROTOCOL_TESTS: &str = "open-protocol-tests";

/// The `save-protocol` verb's longname — the registry's, spelled once here for the window's
/// dispatch, its key, and the editor, which raises it after saving its buffer.
pub const SAVE_PROTOCOL: &str = "save-protocol";

/// The `save-spec` verb's longname: the YAML editor's save of its own file.
pub const SAVE_SPEC: &str = "save-spec";

/// The `rename-protocol` verb's longname: the registry's, spelled once here for the window's key.
pub const RENAME_PROTOCOL: &str = "rename-protocol";

/// The `untrust-protocol` verb's longname: the registry's, spelled once here for the window.
pub const UNTRUST_PROTOCOL: &str = "untrust-protocol";
/// The verb that reads the open Protocol's data file again.
pub const RELOAD_DATA: &str = "reload-data";

/// The verb that lets go of the chart's selection.
pub const CLEAR_SELECTION: &str = "clear-selection";
/// The verb that promotes a brushed/selected chart condition into the grid's
/// footer `where` filter so Save records it as a `filter-rows` step.
pub const KEEP_SELECTION_AS_FILTER: &str = "keep-selection-as-filter";

/// The `copy-chart-picture` verb's longname — the registry's, spelled once here
/// for the window's dispatch, its key and the palette.
pub const COPY_CHART_PICTURE: &str = "copy-chart-picture";

/// The `export-chart-picture` verb's longname, spelled once as
/// [`COPY_CHART_PICTURE`] is.
pub const EXPORT_CHART_PICTURE: &str = "export-chart-picture";

/// The `save-rows-excel` verb's longname, spelled once for the window's
/// dispatch and the palette.
pub const SAVE_ROWS_EXCEL: &str = "save-rows-excel";

/// The `save-rows-csv` verb's longname, spelled once as [`SAVE_ROWS_EXCEL`] is.
pub const SAVE_ROWS_CSV: &str = "save-rows-csv";

/// The `share-protocol` verb's longname, spelled once for the window's
/// dispatch and the palette.
pub const SHARE_PROTOCOL: &str = "share-protocol";

/// The `export-report-pdf` verb's longname, spelled once for the window's
/// dispatch, ribbon, Report header bar and palette.
pub const EXPORT_REPORT_PDF: &str = "export-report-pdf";

// ---------------------------------------------------------------------------
// MeridianApp
// ---------------------------------------------------------------------------

/// Whether a reading of the open Protocol's refusals may ask for the refused folders: an open
/// or a run landing may, a lay-out again over the same Protocol may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// An open or a run: the moment the analyst asked for the Protocol.
    Now,
    /// A lay-out again, after a typed statement or a Save.
    Not,
}

/// The `open-preferences` verb's longname: the registry's, spelled once here for the window's key
/// and the palette.
pub const OPEN_PREFERENCES: &str = "open-preferences";

/// The `open-downloaded-assets` verb's longname: the registry's, spelled once here for the command
/// palette and the window's `apply` intercept.
pub const OPEN_DOWNLOADED_ASSETS: &str = "open-downloaded-assets";

/// The `open-credentials` verb's longname: the registry's, spelled once here for the command
/// palette and the window's `apply` intercept.
pub const OPEN_CREDENTIALS: &str = "open-credentials";

/// The `quit` verb's longname: the registry's, spelled once here for the
/// window's key and dispatch.
pub const QUIT: &str = "quit";

/// The `new-protocol` verb's longname: the registry's, spelled once here for the window's key and
/// the palette.
pub const NEW_PROTOCOL: &str = "new-protocol";

/// The registry verb that opens quick open, ⌘P.
pub const QUICK_OPEN: &str = "quick-open";

/// The verb that raises the open picker, Cmd+O by the registry.
pub(crate) const OPEN_VERB: &str = "open";

/// The name a banner calls `path` by: its last part, or the whole path when it has none.
fn display_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Stamp-validated cache of a data file's recorded column preferences, shared between the
/// inspector's format drop-down and the chart shelf's axis format offer without re-parsing JSON
/// or cloning the map on every frame.
pub(super) struct CachedPreferences {
    pub(super) file: PathBuf,
    pub(super) package: Option<(PathBuf, crate::data_file::PackageStamp)>,
    pub(super) prefs:
        Option<std::rc::Rc<std::collections::BTreeMap<String, crate::column_record::Prefer>>>,
}

/// The chart half of the window: its document and its live items.
struct ChartView {
    doc: ChartDoc,
    items: ItemMap<ChartDoc>,
    /// What the inspector rail says is selected — written by [`MeridianApp::draw`]
    /// from [`Workspace::focus`] right before the dock draws, read by the
    /// [`InspectorPane`] boxed inside `items` at the [`CONTROLS`] key. See
    /// `crate::inspector`'s module docs for why this is not a field on
    /// [`ChartDoc`].
    inspector_selection: Selection,
    /// Which table a selected column belongs to, and the step that produced
    /// it — the protocol document's answer, handed to the chart document's
    /// inspector. Written whenever a document is adopted; see
    /// [`wire_columns`].
    inspector_table: TableHandle,
    /// The table a later step makes, while the canvas holds it, as the
    /// inspector describes it — written by [`MeridianApp::draw`] beside
    /// [`Self::inspector_selection`].
    inspector_inspected: InspectedHandle,
    /// The verb rows the inspector's Column section lists, with what the
    /// window holds said of each: written by [`MeridianApp::draw`] beside
    /// [`Self::inspector_selection`] while a column is selected.
    inspector_commands: CommandsHandle,
    /// The retype picker the inspector's Column section draws, opened on the
    /// selected column of the model's table in the grid
    /// ([`MeridianApp::retype_selected_column`]).
    inspector_retype: RetypeHandle,
    /// The format drop-down the inspector's Column section draws for the selected column
    /// ([`MeridianApp::declare_format_offer`]), and the choice a click made there.
    inspector_format: crate::column_format::FormatHandle,
    /// Reference-dataset join suggestions drawn in the inspector's Column section.
    inspector_reference_joins: crate::inspector::ReferenceSuggestionsHandle,
    /// Cached column preferences for the file the dashboard or chart reads, validated against the
    /// backing `datapackage.json`'s `(modified, len)` metadata stamp and cleared on document swap
    /// or preference write.
    format_record: Option<CachedPreferences>,
    /// Which of the inspector's sections the chart's inspector draws, and what
    /// the chart's sections drew.
    inspector_sections: SectionHandle,
    /// The column profiles of the tables the inspector has been asked about;
    /// see [`MeridianApp::column_facts_for`].
    column_profiles: ColumnProfiles,
    /// The column profiles of the rows the grid's `where` keeps, which its
    /// header band draws while the condition holds; see
    /// [`MeridianApp::follow_grid_condition`]. Apart from
    /// [`Self::column_profiles`], so a read of the inspector's does not stop
    /// one of these, nor one of these the inspector's.
    grid_rows_profiles: crate::filter_profiles::FilterProfiles,
    /// The hero pane's shelf: the band carved under its header, and who holds
    /// the keys. See [`ShelfHold`].
    shelf: ShelfHold,
    /// The Inspector's Change section, while it is open.
    change: Option<crate::change_pane::ChangePane>,
    /// Draws the Change section's small pictures.
    change_worker: crate::four_square::FourSquareWorker,
    /// The draft chart the document holds, when it holds one: a chart no
    /// file holds yet, over the table [`crate::draft::ChartDraft::table`].
    draft: Option<crate::draft::ChartDraft>,
    /// The suggestion four-square the chart pane draws over a draft nothing
    /// was picked or put on yet.
    four_square: Option<crate::four_square::FourSquare>,
    /// Long-lived single-slot worker for four-square cell previews, outliving
    /// individual [`crate::four_square::FourSquare`] instances so picking or
    /// dismissing a draft does not block the UI thread on an in-progress cell.
    four_square_worker: crate::four_square::FourSquareWorker,
    /// Whether this window currently holds a
    /// [`brightfield_workbench::activity::Activity::EngineQuery`] token on
    /// `doc.activity` for an in-flight four-square preview batch.
    four_square_activity_live: bool,
    /// The chart the document held before the draft took its place, put back
    /// when an untouched draft is left.
    draft_stash: Option<crate::app::ChartStash>,
    /// The four-square's cell the last frame's click or Enter picked, picked
    /// at the head of the next.
    cell_picked: Option<usize>,
}

/// Hand the chart document the columns its **tiles** draw, and the inspector
/// the table those columns belong to.
///
/// The tile columns come off the dashboard's own tiles, in the order it laid
/// them out and therefore the order the composition placed its plots in — see
/// `one_step::tiles_in_plot_order`. Filtering the *column* list to the ones
/// that earned a picture is the same thing right up until a point map, which
/// is one tile over two columns and would put two entries where the
/// composition places one plot.
///
/// Both are set from one call because they are one fact split across two
/// documents, and a window that had moved one without the other would draw a
/// column block naming the previous file's table.
///
/// The grid pane's column header band is wired here for the same reason and in
/// the same breath, off `ProtocolModel::columns` rather than off the tiles:
/// the band draws the table's columns, tiles and declined columns alike, while
/// the tile list is one entry per plot. Two lists, one call, so a window
/// cannot move one without the other.
fn wire_columns(chart: &mut ChartDoc, model: &ProtocolModel, table: &TableHandle) {
    let tiles: Vec<crate::one_step::ColumnFacts> = model.tiles().to_vec();
    // The table and the step that makes it are the model's: the load, for a
    // table the file opened as, named and stated as the steps sheet names and
    // states it.
    table.set(
        (!tiles.is_empty())
            .then(|| model.table().and_then(|node| model.column_table(node)))
            .flatten(),
    );
    chart.set_column_facts(model.columns());
    if chart.drawn_over.is_some() {
        chart.set_tile_columns(Vec::new());
    } else {
        chart.set_tile_columns(tiles);
    }
    // The table the node in view makes, which the operation panel names: the
    // table's own label, not the name of the step that makes it.
    chart.set_operation_table(model.table_label().map(str::to_owned));
}

/// The protocol half of the window: its document and its live items.
struct ProtocolView {
    doc: ProtocolDoc,
    items: ItemMap<ProtocolDoc>,
}

/// Preview Parquet snapshot kept alive in memory for a waiting chart step
/// recorded by Save before a full Run writes the table to `build/db.duckdb`.
pub(super) struct RecordedStepParquet {
    pub(super) dir: PathBuf,
    pub(super) step_name: String,
    pub(super) parquet: PathBuf,
    pub(super) profiles: Vec<brightfield_engine::ColumnProfile>,
    pub(super) _temp_dir: Option<std::sync::Arc<tempfile::TempDir>>,
}

/// The window.
pub struct MeridianApp {
    /// The live layout — the arrangement, the window geometry, and what is
    /// open — alongside a clone of what is durably on disk.
    ///
    /// The workspace lives *inside* the tracker rather than beside it because
    /// the tracker's whole design is that `live` **is** the thing the UI
    /// mutates: the change signal is a plain `live != saved` compare, and a
    /// workspace held next to the tracker would have to be copied in and out
    /// every frame for that compare to mean anything.
    layout: Box<DirtyTracker>,
    charts: Box<ChartView>,
    protocol: Box<ProtocolView>,
    /// The model pane, when the window opened a folder, workbook or database: the tables it
    /// found and the joins between them, drawn across the canvas in place of both documents,
    /// which are empty beside it. `None` otherwise, and cleared whenever another document comes
    /// in ([`Self::documents_changed`]).
    model: Option<Box<ModelDoc>>,
    mode: Mode,
    /// User-selected appearance preference (`System`, `Light`, or `Dark`).
    appearance: crate::appearance::Appearance,
    /// Host OS appearance sampled at launch before a window existed, used while
    /// `appearance == System` until the window event loop reports `ctx.system_theme()`.
    initial_system_mode: Option<Mode>,
    /// Last host OS appearance observed while `appearance == System`.
    observed_system_mode: Option<Mode>,
    /// Last `ctx.system_theme()` value observed while `appearance == System`,
    /// so fresh `winit` `ThemeChanged` events are adopted directly.
    last_ctx_system_theme: Option<Option<egui::Theme>>,
    /// Set whenever an explicit `Light`/`Dark` override has been active and
    /// cleared once `ctx.system_theme()` agrees with the direct OS reader
    /// after returning to `Appearance::System`. While set, `sync_theme`
    /// consults `system_mode_reader` if `ctx.system_theme()` has not moved;
    /// once cleared, normal repaints perform zero OS defaults reads.
    system_override_dirty: bool,
    /// Optional reader that queries the OS's live appearance directly when
    /// returning from a `Light`/`Dark` override to `Appearance::System`.
    system_mode_reader: Option<Box<dyn Fn() -> Option<Mode>>>,
    /// Last resolved mode applied to the egui context's styles.
    applied_mode: Option<Mode>,
    /// Last native window theme sent via `ViewportCommand::SetTheme`.
    sent_viewport_theme: Option<egui::SystemTheme>,
    /// Whether changing Appearance in Preferences persists to `preferences.json`.
    persist_appearance: bool,
    /// Whether the optional ambient vector field is enabled behind the Protocol
    /// graph (off by default).
    ambient_field: bool,
    /// Optional reduced-motion override for deterministic captures and tests;
    /// `None` queries [`crate::appearance::reduce_motion`].
    reduce_motion_override: Option<bool>,
    /// Last effective [`meridian_egui::MotionSettings`] propagated to `egui` so
    /// reduced-motion toggles reset rolling count state cleanly.
    last_motion_settings: Option<meridian_egui::MotionSettings>,
    /// Monotonic epoch bumped on document swaps and motion-setting changes so
    /// rolling status-band counts snap rather than replaying a stale delta.
    status_count_epoch: u64,
    /// Last count line handed to the status band (carrying the rolling display
    /// count while animating).
    last_status_count_displayed: Option<String>,
    fonts_installed: bool,
    /// The last title this window sent the OS in a `ViewportCommand::Title`, so `draw` re-titles
    /// the OS window whenever [`Self::title`] moves away from it. `None` before the first send.
    sent_title: Option<String>,
    /// Whether the next close request is to pass without a question: the
    /// window has already decided to close (a save that wrote, or a discard)
    /// or its host is closing it on its own account (the screenshot
    /// countdown).
    ///
    /// Needed because the window's own `ViewportCommand::Close` comes back
    /// through the next frame's input as a close request like the operating
    /// system's, and a discarded edit is still pending on that frame: without
    /// the latch the question would be asked again by the close it answered.
    /// See [`Self::allow_close`].
    closing: bool,
    /// Where each region of the arrangement was drawn in the last frame this
    /// window drew, in window-space logical points — empty until a frame has
    /// been laid out, and holding only the regions that drew.
    ///
    /// Recorded because the assertion that a rail is the width it declares has
    /// to read the rect the rail was *drawn* at, and a test comparing the
    /// declared constant with itself is green whatever the window does. Read
    /// back through [`MeridianApp::region_rect`].
    regions: Vec<(RegionId, egui::Rect)>,
    /// The regions the user has put away this session, by the id the
    /// arrangement declares them under.
    ///
    /// # Why this is session state and not in the saved layout
    ///
    /// It joins [`Self::projection`], [`Self::ledger_panel`] and
    /// [`Self::inspector_open`] rather than [`SavedLayout`], and those three
    /// are the argument: a collapsed rail is set from the same strip, at the
    /// same granularity, by the same click as which pane that strip is
    /// showing, and the other three are dropped at the next launch. Restoring a
    /// collapsed ledger while the pane inside it came back at whatever this
    /// build defaults to would be a half-restored rail, which reads as a bug
    /// rather than as a restore. The day the window persists how a region is
    /// presented, it persists the four together, at one [`LAYOUT_VERSION`]
    /// bump — and because the collapsed extent is declared in
    /// [`brightfield_workbench::arrangement`], [`boot::chrome_budget`] gains a term
    /// that reads it rather than a number of its own.
    ///
    /// The comparison that settles it the other way is focus, which
    /// [`Workspace`] excludes from its own equality *because* it is
    /// transient. That is not this: a rail the user put away is visible, and
    /// they know they put it there.
    ///
    /// [`LAYOUT_VERSION`]: brightfield_workbench::persist::LAYOUT_VERSION
    collapsed: BTreeSet<RegionId>,
    /// The navigator spine's active width: Thin (the collapsed extent), List
    /// (the default), or Graph. Kept in lockstep with
    /// `self.collapsed.contains(&NAVIGATOR_RAIL)`.
    spine_width: crate::spine::SpineWidth,
    /// The last expanded width (`List` or `Graph`), so clicking the navigator's
    /// collapse caret and clicking it again restores whichever width was open.
    spine_open_width: crate::spine::SpineWidth,
    /// What each rail's strip drew in the last frame this window drew — the
    /// names and the collapse control, in window-space logical points.
    ///
    /// Recorded for the reason [`Self::regions`] is: the test that a collapsed
    /// rail can be reopened has to click the control where it was laid out,
    /// and the control is drawn by the chrome, so nothing else knows. Read
    /// back through [`MeridianApp::rail_collapse_rect`] and
    /// [`MeridianApp::rail_name_rect`].
    strips: Vec<(RegionId, chrome::StripDrawn)>,
    /// Which of the canvas's projections is showing — an index into the
    /// arrangement's declared projections.
    projection: usize,
    /// Which of the ledger rail's panes is showing.
    ledger_panel: usize,
    /// Which of the inspector's sections the reader has opened or closed. A
    /// section not named here is at its default, which
    /// [`crate::inspector::sections_open`] gives.
    inspector_open: std::collections::BTreeMap<crate::inspector::Section, bool>,
    /// The inspector's sections as the last frame drew them, each with whether
    /// it was open. Read back through [`MeridianApp::inspector_sections`].
    inspector_drawn: Vec<(crate::inspector::Section, bool)>,
    /// What the canvas's pane group drew last frame — empty on a frame the
    /// canvas drew one pane instead. Read back through
    /// [`MeridianApp::canvas_panes`]; recorded for the reason [`Self::regions`]
    /// is. No declaration can answer "did each pane draw its own header band";
    /// a laid-out frame can, and this is where it leaves the answer.
    canvas_panes: CanvasPanes,
    /// **Where the edge between the hero pane and the grid pane stands**, as
    /// the hero's share of the room the pane gap leaves.
    ///
    /// [`EVEN_CANVAS_SPLIT`] on a fresh open.
    canvas_split: f32,
    /// **Whether a chart's page is split in two**: the chart in one pane and
    /// the rows it reads in the pane beside it.
    ///
    /// `false` when a document opens, whatever it is: a chart takes the
    /// canvas's width with a few of its rows beneath
    /// ([`MeridianApp::rows_beneath`]). `split-canvas` toggles it
    /// (`split_again_closes_the_pane_without_focus`). The pair is drawn where
    /// [`MeridianApp::split_partner`] finds the other half, or beside an open
    /// panel tile or live standalone chart.
    split_open: bool,
    /// Explicit split toggle chosen by the user via Split (`⌘\`) in the current
    /// document (`Some(true)` opened, `Some(false)` closed, `None` untouched).
    /// Reset when another document opens, so a chart opens full-width unless
    /// the user asked for Split in this one.
    split_user_choice: Option<bool>,
    /// Whether the user explicitly collapsed the console (`LEDGER_RAIL`) in
    /// the current document, reset when a new document opens.
    ledger_closed_by_user: bool,
    /// Whether the user opened the console in the current document. A finished run puts away a
    /// Run log the document opened with, and leaves one that was asked for.
    ledger_opened_by_user: bool,
    /// Whether the right rail is shut because a dashboard of several charts
    /// took its width, and nobody has moved it since. Opening one chart with
    /// its rows from there opens the rail again.
    rail_shut_for_dashboard: bool,
    /// **Which pane of the split has focus**: the chart's or the grid's. The
    /// canvas's latch holds the dashboard either way, so that what reads the
    /// latch (the spine's mark, the Outline's chips, the inspector) reads the
    /// page the reader is on, not the pane they last pressed in. A press in a
    /// pane moves it, and a frame on the chart's page that draws no split, or
    /// any frame off that page, puts it back on the chart.
    split_focus: crate::node_activity::NodeActivity,
    /// **How the Columns tab orders its columns**, remembered per document.
    grid_sort: crate::app::GridSort,
    /// The remembered-layout id of the currently open document, when the
    /// route that opened or saved it has one, so view changes update its
    /// [`brightfield_workbench::Recent`] entry as well.
    open_doc_id: Option<String>,
    /// **What the canvas holds** — the graph, one view of one node, or a chart
    /// that is nobody's view.
    ///
    /// Latched rather than derived, because which of a node's views is on the
    /// canvas is a reader's choice and nothing in either document records it.
    /// [`MeridianApp::reconcile_canvas_holds`] writes it on a frame, and a
    /// click on a view row writes it between frames. See [`CanvasHolds`].
    canvas_holds: CanvasHolds,
    /// **Where the canvas goes when the graph chip gives it back**: the node
    /// whose view the chip took the canvas from, and which view that was.
    ///
    /// One field carrying three jobs, and they are one fact. It is what a
    /// second click on the chip returns to; it is the node identity
    /// [`MeridianApp::reconcile_canvas_holds`] tests a latched `Graph` against,
    /// which `CanvasHolds::Graph` cannot carry itself; and, mirrored onto the
    /// document each frame, it is the chip the raster draws filled in the
    /// node's foot.
    ///
    /// `None` on a window whose canvas has held no view — a Protocol read from
    /// a manifest — and cleared where the reconciliation refuses the latch, so
    /// it does not go on naming a table the documents have stopped holding;
    /// `opening_a_second_file_over_the_graph_comes_back_to_the_new_tables_dashboard`
    /// is what holds the clearing.
    graph_reached_from: Option<CanvasHolds>,
    /// The last `Pick::Step` observed by `draw`, so `Section::Step` unfolds
    /// once on transition into a new step without overriding manual collapse.
    last_picked_step: Option<StepId>,
    /// One-entry cache of `(full_path, run_id) -> (file_count, bytes)` for a
    /// directory sink's post-Run Inspector summary so `draw` never walks a
    /// directory tree on every frame.
    sink_output_dir_cache: Option<crate::protocol::SinkDirCache>,
    /// One-entry cache of `(db_path, mtime, len, table) -> Option<ModelSummary>`
    /// for trained linear model tables inspected in the Step section.
    model_summary_cache: crate::model_summary::ModelSummaryCache,
    /// Last local output path requested via the Step section's **Reveal in
    /// Finder** button (test hook and per-document state).
    last_revealed_path: Option<PathBuf>,
    /// Last remote URI copied via the Step section's **Copy URI** button
    /// (test hook and per-document state).
    last_copied_uri: Option<String>,
    /// Active output asset chosen for a multi-output step on `CanvasHolds::Step`.
    step_output_pick: Option<(StepId, AssetId)>,
    /// Live SQL editor and DuckDB preview state for `StepPane`.
    step_pane: Box<step_pane::StepPaneState>,
    /// The node the window moved to, while it holds one other than the table
    /// the file opened as: see [`MeridianApp::move_to_node`]. `None` while it
    /// holds that table, and whenever a document arrives.
    moved: Option<node_move::Moved>,
    /// What the canvas held on the last frame it held a node the window has:
    /// where a refused move puts the canvas back.
    settled_canvas: CanvasHolds,
    /// The node a move found no run had reached, so the window does not try
    /// it again on every frame the canvas stays on it.
    unreached: Option<AssetId>,
    /// Set when `Cmd+S` parked the canvas on a newly saved unrun step table, so
    /// a background Protocol run landing while the user has since started new
    /// unsaved edits does not spontaneously jump away and evict those edits.
    save_parked_node: Option<AssetId>,
    /// The node whose rows the last move could not read, with why: what its
    /// pane says while the canvas stays on it.
    rows_unread: Option<(AssetId, String)>,
    /// The node a move to was refused, so the window does not ask for it again
    /// on every frame until the canvas leaves it.
    move_refused: Option<AssetId>,
    /// The table and field the model retyped while unsaved edits kept the grid
    /// on the values from before, which the notice about it opens again.
    retyped_unsaved: Option<(String, String)>,
    /// The preview run of a node no run reached, and what its pane says: see
    /// [`MeridianApp::preview_unreached`].
    node_preview: preview_run::NodePreview,
    /// Cached per-table sessions for ran step tables and their temp snapshots.
    table_sessions: crate::table_session::TableSessions,
    /// Where focus was before the navigator rail's toggle took it, so pressing
    /// that toggle again puts it back. `None` when the rail does not hold
    /// focus — see [`MeridianApp::toggle_navigator_focus`].
    focus_return: Option<PaneKey>,
    /// Where the top bar drew the Home button in the last frame this window
    /// drew, in window-space logical points — recorded for the reason
    /// [`Self::regions`] is, and read back through [`MeridianApp::home_rect`].
    /// `None` on a frame the bar drew no Home button (the front door).
    home_button: Option<egui::Rect>,
    /// **The controls the last frame drew, with the name a stranger reads
    /// for each** — read back through [`MeridianApp::named_controls`].
    controls: Vec<chrome::NamedControl>,
    /// Where each empty pane drew the button that resolves it, in window-space
    /// logical points — recorded for exactly the reason [`Self::regions`] is,
    /// and read back through [`MeridianApp::affordance_rect`].
    ///
    /// On a frame the front door drew instead of the dock, the door records
    /// the view-filling starts' cards here under the pane keys those starts
    /// fill — see [`MeridianApp::front_door_ui`] — so "where is the way in
    /// that fills this pane" has one answer wherever it was drawn.
    affordances: Vec<(PaneKey, egui::Rect)>,
    /// The front door's gallery textures, decoded from the shipped thumbnail
    /// bytes for `door_thumbs_mode` and re-decoded whenever the window's theme
    /// mode changes.
    door_thumbs: Vec<(&'static str, egui::TextureHandle)>,
    /// The mode [`Self::door_thumbs`] were decoded for.
    door_thumbs_mode: Option<Mode>,
    /// The Meridian mark, loaded into this window's context once.
    ///
    /// Held here rather than in a `static` because a texture handle belongs to
    /// the context that loaded it — see [`crate::brand::image`]. `None` until
    /// the first frame, and `None` for the life of the window if the design
    /// system's path did not parse, in which case the door's greeting and the
    /// title band's home control each draw no mark.
    mark: Option<egui::TextureHandle>,
    /// Where the front door drew each start's gallery card, by start id —
    /// the test hook the door's clicks are aimed through, exactly as
    /// [`Self::affordances`] is for pane empty states. Cleared on frames the
    /// door did not draw.
    door_cards: Vec<(&'static str, egui::Rect)>,
    /// What a tile drew at its foot, by start id: that its start opens over the
    /// network, or, while its sources are being fetched,
    /// [`crate::remote::Fetch::readout`]. Both readings are held off a drawn
    /// frame by `the_card_reads_what_has_arrived_against_the_declared_length`
    /// in `tests/remote_start.rs`.
    ///
    /// Recorded off the galley's own glyphs for the reason [`DoorRow`]'s
    /// fields are. Cleared on frames the door did not draw.
    door_card_feet: Vec<(&'static str, String)>,
    /// The headings the front door drew over the analyst's own Protocols, and
    /// where each landed.
    door_sections: Vec<(&'static str, egui::Rect)>,
    /// The rows the front door's Protocols section drew, most recent first —
    /// each carrying the text of the galleys that row painted, so a test reads
    /// what was handed to the painter rather than what the layout holds.
    door_rows: Vec<DoorRow>,
    /// Where the front door drew the Start zone's keyboard-help control.
    door_help: Option<egui::Rect>,
    /// The remote start whose sources are being fetched right now, if any.
    ///
    /// A window in this state is still on the front door and still drawing:
    /// the click has been taken and nothing has been opened yet. That sentence
    /// is true because [`Self::documents_changed`] clears this — a window that
    /// has opened something is a window with no fetch outstanding, which is
    /// what stops a latch being read against a document it was not for, and
    /// what `a_fetch_the_reader_gave_up_on_does_not_arrive_and_take_the_window`
    /// in `tests/remote_start.rs` walks. The card the
    /// click landed on reads [`crate::remote::Fetch::readout`] at its foot in
    /// place of its resting words, and [`MeridianApp::draw`] polls this
    /// once a frame — see [`MeridianApp::open_start`] for why the fetch is not
    /// simply done inside the click.
    fetching: Option<PendingStart>,
    /// The saved Protocol opening on a worker, when one is: see [`OpeningProtocol`] and
    /// [`MeridianApp::poll_opening`]. Cleared when another document arrives first
    /// ([`Self::documents_changed`]), so an open the analyst moved on from does not land.
    opening: Option<OpeningProtocol>,
    /// Adds whose Protocol the window left before they landed: their workers still write it.
    adds_left: Vec<OpeningProtocol>,
    /// Worker state for off-UI-thread panel tile opens ([`Self::open_panel_with_grid`]).
    panel_tile_opener: panel_tiles::PanelTileOpener,
    /// A worker's open that landed over unsaved work, waiting on the close question
    /// ([`Leaving::Landed`]), and dropped with the question or when another document arrives.
    landed: Option<LandedOpen>,
    /// Whether a worker's finished open waits to land until a test lets it
    /// ([`Self::hold_worker_opens`]).
    holding_opens: bool,
    /// Whether a saved Protocol's open, asked for in a frame, runs on a worker
    /// ([`Self::opening_protocols_on_a_worker`]).
    opens_on_a_worker: bool,
    /// Whether the chart's shelf loads its pages on a worker
    /// ([`Self::loading_shelf_pages_on_a_worker`]).
    shelf_pages_on_a_worker: bool,
    /// The runs this window started and has not landed, at most one per
    /// Protocol folder — see [`PendingRun`] and [`MeridianApp::run_protocol`].
    running: Vec<PendingRun>,
    /// Background `arc test` runs started from this window, at most one per
    /// Protocol folder — see [`crate::protocol_tests::TestsRun`].
    running_tests: Vec<crate::protocol_tests::TestsRun>,
    /// Runs asked for and held back while the downloaded packs their steps read are checked,
    /// asked about or downloaded: at most one per Protocol folder. Each goes on to
    /// [`Self::running`] once the packs it needs are in ([`asset_gate`]).
    asset_runs: Vec<asset_gate::GatedRun>,
    /// The check, made when a Protocol with an operator step is opened, of the downloaded packs
    /// it needs: what the canvas banner reads ([`asset_gate`]).
    asset_check: asset_gate::OpenCheck,
    /// The large packs the Protocol in this folder needs and this machine lacks, as the last
    /// check found them: the canvas banner, drawn while the window holds that folder and no
    /// download for it is under way.
    missing_packs: Option<(PathBuf, Vec<crate::assets::PreflightPack>)>,
    /// Runs asked for and held back while the secrets their steps read are checked or asked for
    /// on Secrets for this run: at most one per Protocol folder. Each goes on to
    /// [`Self::asset_runs`] once its secrets are supplied ([`secret_gate`]).
    secret_runs: Vec<secret_gate::SecretGatedRun>,
    /// The open-time check of the secrets the Protocol this window holds needs and that are
    /// unsupplied: what the canvas banner names beside missing packs ([`secret_gate`]).
    open_secrets: secret_gate::OpenSecrets,
    /// The cached runnable-secrets check of the model pane's Protocol: what greys Run in the
    /// model window when a runnable step reads a secret, supplied or not ([`secret_gate`]).
    model_run_secrets: secret_gate::ModelRunSecrets,
    /// Heap-allocated Downloaded assets state (list/inspect/action jobs and sheet transfers).
    assets_manager: Option<Box<downloaded_assets_state::AssetsManager>>,
    /// Local credential metadata index and Keychain store (in-memory in headless tests; production
    /// `credentials.json` + macOS Keychain wired at app launch in `main.rs`).
    credentials_vault: crate::secrets::CredentialsVault,
    /// Load error captured when reading `credentials.json` at app launch, surfaced on the
    /// Credentials sheet instead of hiding a corrupt index as an empty vault.
    credentials_load_error: Option<String>,
    /// Machine-wide saved databases (`databases.json`; in-memory in headless tests, loaded at app
    /// launch in `main.rs`).
    saved_databases: crate::databases::SavedDatabases,
    /// Load error captured when reading `databases.json` at app launch.
    saved_databases_load_error: Option<String>,
    /// When the last run of each Protocol folder ended, for a folder whose last run ended without
    /// a record: refused before `arc` reached its steps, or not started. No record says it
    /// happened, so the window keeps it, for [`MeridianApp::last_run`] to say the run failed
    /// rather than show the record before it, until a run of that folder records one. Keyed by
    /// folder, since runs of two folders can be under way at once and each lands on its own.
    unrecorded_failures: std::collections::BTreeMap<PathBuf, chrono::DateTime<chrono::Local>>,
    /// The instant [`MeridianApp::last_run`] words a run's age from, when it is not the machine's
    /// clock: see [`MeridianApp::set_run_clock`].
    run_clock: Option<chrono::DateTime<chrono::FixedOffset>>,
    /// The shipped Protocol start waiting on its run in [`Self::running`] to
    /// open its first panel — see [`PendingLanding`]. Only the start on
    /// screen waits: a run whose start the reader left is settled when it
    /// finishes, and lands on nothing.
    landing: Option<PendingLanding>,
    /// The shipped Protocol start whose run has settled and whose panel tiles
    /// are now reloading on a worker before opening panel 0.
    landing_reload: Option<PendingLanding>,
    /// The program a run is handed to. `None` until [`MeridianApp::running_with`]
    /// gives one — see [`crate::run::Runner`] for why a window does not assume
    /// the process it is in.
    runner: Option<crate::run::Runner>,
    /// arc's descriptions of the operations, asked through [`Self::runner`]
    /// and kept for the session, past any one document. Made on the first
    /// frame that needs one, since its wake asks the frame's context to draw
    /// again when an answer lands.
    descriptions: Option<crate::operation::Descriptions>,
    /// arc's descriptions of operator steps' values, asked through
    /// [`Self::runner`] when the Step section shows a node an operator step
    /// made. Keyed by `(dir, step)` and invalidated whenever
    /// [`Self::step_values_revision`] bumps.
    step_descriptions: Option<crate::operation::StepDescriptions>,
    /// Revision passed to [`Self::step_descriptions`]; bumped when the open
    /// document changes, the manifest is re-read or edited on disk, or a run
    /// finishes.
    step_values_revision: u64,
    /// Last seen stat of the open Protocol's `arcform.yaml`, so external edits
    /// bump [`Self::step_values_revision`].
    step_values_manifest_mark: Option<ManifestMark>,
    /// What the inspector reads from the open Protocol's manifest, read again
    /// when the file changes ([`Self::sync_manifest_facts`]).
    manifest_facts: Option<step_settings_host::ManifestFacts>,
    /// `(dir, step, revision)` already mirrored into
    /// `self.protocol.doc.step_values` in a settled state, avoiding per-frame
    /// clones once an answer has landed.
    step_values_mirrored: Option<(PathBuf, String, u64)>,
    /// Read-only Report preview canvas state (rendered page textures, status, zoom).
    report_view: crate::report_view::ReportViewState,
    /// Single-slot background worker rendering Report preview pages with chart PNG caching.
    report_worker: crate::report_view::ReportPreviewWorker,
    /// Async Join Profile workbench state, diagnostic sub-grid worker, and Spine warnings.
    join_workbench: Box<join_workbench::JoinWorkbenchHost>,
    /// Local-first reference-dataset discovery index, background matcher, and
    /// accepted-join Undo state.
    reference_joins: Box<reference_joins::ReferenceJoinsHost>,
    /// Where the clickable failed-rows quarantine badge (or back link) drew in
    /// the Grid pane header on the last frame. Cleared at the head of each frame.
    quarantine_badge: Option<QuarantineBadgeDrawn>,
    /// Where the pane header's New chart and Step back buttons drew on the
    /// last frame. Cleared at the head of each frame.
    header_buttons_drawn: HeaderButtonsDrawn,
    /// What the last run this window took changed in the data, until the sheet that says it is
    /// closed, the Protocol runs again or another document opens
    /// ([`MeridianApp::run_changes`]).
    run_changes: Option<crate::run_changes::RunChanges>,
    /// Whether the rows of the table the file opened as were read before the last run that landed
    /// on its Protocol. A table opened from the Model keeps the same with the Model.
    opened_before_run: bool,
    /// The resolved folder of that run, and how many previews of it had started when the run
    /// landed ([`crate::preview_writes::started_in`]).
    run_changes_as_of: (PathBuf, u64),
    /// Where the last frame drew that sheet, if it did.
    run_changes_drawn: Option<crate::run_changes::RunChangesDrawn>,
    /// Whether the last frame's canvas was too short for that sheet, so that Share is filled
    /// only beside it.
    run_changes_left_out: bool,
    /// Revision bumped on run landings, trust changes, and document swaps to invalidate Report preview.
    report_view_revision: u64,
    /// Cached disk probe for `export-report-pdf` availability, keyed by directory, confinement,
    /// window revision, and cheap file-stat stamps so steady frames parse no YAML or JSON.
    report_export_cache: std::sync::Mutex<Option<CachedReportExport>>,
    /// Single-slot background worker preparing bound reports and compiling PDFs off the UI thread.
    report_export: ReportExportWorker,
    /// How the Inspector rail stood before the key that asked the field at the
    /// grid's foot moved it to the operation panel, so Esc from the field puts
    /// it back. `None` when no key moved it, or the asking it moved the rail
    /// for has ended, however it ended ([`Self::sync_operation`]).
    rail_before_ask: Option<RailBeforeAsk>,
    /// The right rail's tabs and its column explorer: which tab is shown, the
    /// explorer's state, and what it drew.
    explorer: Box<explorer_rail::ExplorerRail>,
    /// Where each Save of the chart records a version. `None` until
    /// [`MeridianApp::keeping_history`] gives one, so a window built without it,
    /// as a suite builds one, records no version — see [`brightfield_protocol::HistoryStore`].
    history: Option<brightfield_protocol::HistoryStore>,
    /// The files the **open document's** remote sources were fetched into.
    ///
    /// Held for the life of the document rather than the life of the open: the
    /// engine binds a view over each path, so a query re-reads the file and a
    /// guard dropped at the end of the open would delete the Parquet under the
    /// session. Replaced whenever a document is — dropping the old value is
    /// what removes the previous fetch's directory.
    remote_files: Option<crate::remote::Fetched>,
    /// Where the front door drew the Start zone's open-a-file control —
    /// recorded for the reason [`Self::door_cards`] is, so the test that proves
    /// the verb is reachable clicks it where it was actually laid out.
    door_open_file: Option<egui::Rect>,
    /// Whether this frame's front door asked for the file dialog.
    ///
    /// A flag rather than a call inside the door's closure: `pick` blocks on an
    /// operating-system modal, and blocking inside the layout pass would hold
    /// the `Ui` borrow across a window this process does not own. It is read
    /// after the frame's requests are applied — see [`MeridianApp::draw`].
    pick_requested: bool,
    /// Whether the dialog block of the latest frame took an ask for the picker, raised or not.
    picker_asked: bool,
    /// How many asks for the picker the dialog block has taken since the window was made, so a
    /// test can read an ask after the frame it was made in has passed.
    picker_asks: usize,
    /// What was chosen to open and waits one frame, so a notice that a DuckDB extension is being
    /// fetched is drawn before the open blocks the thread: one path, or the several one gesture
    /// handed over.
    pending_open: Option<PendingOpen>,
    /// The Protocol folder the last launch ended on, held aside until the app has finished
    /// launching ([`Self::restoring_at_launch`]), and `None` once a frame has decided on it.
    restore: Option<std::path::PathBuf>,
    /// Where the window goes once the close question is answered, while it is up: the way out
    /// that asked it, or the latest close, Home or quit asked since, which takes its place. An
    /// open asked for meanwhile is held behind it instead (`held_for_question`).
    leaving: Option<Leaving>,
    /// Arrival method carried alongside `leaving` when `leaving` is `Leaving::Open`.
    leaving_open_how: Option<crate::telemetry::events::OpenHow>,
    /// The opens asked for while the close question was up, oldest first: held until the
    /// question is answered, so the way out it was asked for (a quit, a move, a rename, a new
    /// Protocol, Home) stands, and then taken one at a time, a Which Protocol sheet at a time.
    /// `None` marks an internal reopen (launch restore, move, rename, refusal grant) so it stays
    /// internal when replayed.
    held_for_question: Vec<(
        crate::open_queue::OpenRequest,
        Option<crate::telemetry::events::OpenHow>,
    )>,
    /// Whether a close or quit already answered waits for the runs this window started, so no
    /// run's record is lost with the process. Unsaved work the window holds when it closes,
    /// once the runs land or at a second close or quit, is kept as a version first
    /// ([`Self::keep_what_changed_while_waiting`]).
    close_after_runs: bool,
    /// The workers making a Protocol or running one through arc for an open, kept until they
    /// finish, the dropped ones too: a close waits for them as it waits for a run, so the process
    /// does not end under a Protocol half made or a run half done ([`Self::work_outstanding`]).
    open_writers: Vec<OpenWorker>,
    /// Read-only `open-protocol` workers that run DuckDB while loading an existing file or
    /// Protocol, tracked so [`Drop`] cancels and joins them before process exit.
    open_readers: Vec<OpenWorker>,
    /// Preview workers spawned by the Sources browser sheet, joined in [`Drop`]
    /// rather than when the sheet closes so dismissing the sheet stays
    /// non-blocking while no DuckDB thread outlives the window.
    sources_preview_workers: crate::sources_browser_view::WorkerSink,
    /// What unsaved maps added to their Protocols and must give back once the
    /// runs and open workers that may write into those folders finish: a draft
    /// that went while one did leaves the folder alone until then.
    choropleth_take_backs: Vec<(PathBuf, crate::boundaries::Written)>,
    /// Preview Parquet snapshots (and their temp folder handles) kept alive for
    /// waiting chart steps freshly recorded at Save so the saved chart can be
    /// displayed immediately before the next Run materialises those tables.
    recorded_step_parquets: Vec<RecordedStepParquet>,
    /// Whether the close question for a quit was answered Close without saving after it said the
    /// work could not be kept: the analyst chose to lose it, so a close during that quit's run
    /// wait that cannot keep the work either closes rather than ask again. Any other way out
    /// clears it (`a_loss_chosen_going_home_is_not_carried_into_a_later_quit`).
    unkept_accepted: bool,
    /// Every request to open something, from whichever way in, taken at the start of each frame.
    open_queue: crate::open_queue::OpenQueue,
    /// The DuckDB extensions an open takes as installed, when a test names them; `None` asks
    /// DuckDB.
    installed_extensions: Option<Vec<String>>,
    /// The Protocol held restricted, while one is open: nothing in it runs until it is trusted.
    restricted: Option<Restricted>,
    /// The Protocol archive a link asked for, downloading and unpacking on a worker, or one
    /// chosen on this Mac, unpacking on one. One runs at a time.
    downloading: Option<ArchiveJob>,
    /// How a link's address, and each address it redirects to, is checked:
    /// [`crate::protocol_archive::check_address`] unless a test serves archives from this Mac.
    archive_hosts: crate::protocol_archive::Allowed,
    /// A lock a local archive's unpack waits on before it starts, when a test holds unpacks.
    archive_gate: Option<std::sync::Arc<std::sync::Mutex<()>>>,
    /// What to say once the Protocol an archive unpacked into opens, for each archive handed over
    /// with other files: its folder, what opened and why, and how many others were not opened.
    /// Said when that folder opens, and dropped when its open is cancelled or replaced by another
    /// way out, so it is never said of a later, unrelated open.
    rest_not_opened: Vec<(PathBuf, String, usize)>,
    /// Whether the restricted banner's "Trust a folder above it" popover menu is open. Cleared
    /// when a folder is picked, dismissed, an overlay opens, or the document changes.
    trust_folder_menu_open: bool,
    /// Where the restricted banner's "Trust a folder above it" button drew on the current frame,
    /// refreshed every frame so the popover tracks window resizes without detaching.
    trust_folder_menu_anchor: Option<egui::Rect>,
    /// The Protocol a lone table's grid and dashboard were opened from: the one-source Protocol
    /// an open made in the Protocols folder. `None` for any other document.
    own_protocol: Option<crate::own_files::OwnProtocol>,
    /// The Protocol New Protocol made, while it has no source: its canvas says how to add one.
    /// `None` for any other document.
    empty_protocol: Option<crate::own_files::OwnProtocol>,
    /// Whether the open Protocol asks for the sources browser: New Protocol made it with nothing
    /// in it, so the browser opened over its empty canvas, and the first source added lets it go.
    browser_requested: bool,
    /// What the sources browser's previews are read with: a test's, in place of reading files
    /// with DuckDB and asking dovetail about folders with this window's runner.
    browser_previews: Option<(
        crate::sources_browser_view::ReadPage,
        crate::sources_browser_view::ProposeJoins,
    )>,
    /// The registry's key for `open-sources-browser`, read here over a Protocol with no sources,
    /// whose canvas has no spine to answer it.
    browser_binding: Option<&'static str>,
    /// What the empty canvas said on the last frame, when it was drawn.
    empty_canvas_said: Option<String>,
    /// What the grid of a node the window does not hold said on the last
    /// frame, when it was drawn.
    unheld_grid_said: Option<String>,
    /// The copy of the held table's rows, while the window holds a table of a
    /// Protocol Brightfield did not make (`MeridianApp::take_run_table`).
    run_table_copy: Option<node_move::RunTableCopy>,
    /// Where the front door drew New Protocol on the last frame.
    door_new_protocol: Option<egui::Rect>,
    /// The New Protocol sheet's Other… was chosen: the folder picker is raised after the frame,
    /// and the Protocol is made in the folder it chooses.
    new_protocol_pick_requested: bool,
    /// Preferences' Choose… was pressed, and the folder picker is raised after the frame.
    preferences_pick_requested: bool,
    /// Whether the Preferences file has been checked for a setting it could not read.
    preferences_checked: bool,
    /// Where the first launch's default-app question stands in this launch.
    default_app_question: DefaultAppQuestion,
    /// macOS's answers to the default-app ask under way, until each kind has one.
    default_app_asking: Option<crate::default_app::Asking>,
    /// How many times this window has asked macOS to make Brightfield the default app, or would
    /// have where it may not raise the system's dialogs.
    default_app_asks: usize,
    /// What the last move of the old Protocols folder's Protocols did.
    move_report: Option<crate::protocols_dir::MoveReport>,
    /// A saved Protocol whose front-door row was clicked, latched for after the
    /// frame. Latched rather than acted on for the reason `pick_requested` is:
    /// the `Ui` borrow the door drew through is still live at the click, and
    /// reopening replaces both documents.
    door_open_protocol: Option<(String, crate::telemetry::events::OpenHow)>,
    /// The front-door row the pointer was over on the last frame, by its id and whether it is a
    /// row of the tree: what F2 renames while the door shows.
    door_hovered: Option<(String, bool)>,
    /// The tree of the Protocols folder the door draws, read on the first door frame after the
    /// door was hidden and kept while it stays shown. `None` until then.
    door_tree: Option<Vec<crate::door_tree::Node>>,
    /// What the door read of each Protocol folder it has drawn a row for, from its newest whole
    /// run's record: read the first time the row is drawn
    /// after the door is shown or after a run of this window's lands, so a frame reads no database
    /// or record it read on the frame before.
    door_runs: std::collections::HashMap<PathBuf, crate::door_tree::Reading>,
    /// The front door's live map: see [`crate::door_map`].
    door_map: crate::door_map::DoorMap,
    /// Whether the last frame drew the door, so the first frame that draws it again rereads what
    /// it lists.
    door_was_live: bool,
    /// Opt-in PostHog usage telemetry controller; inactive in harnesses unless attached via
    /// [`Self::with_telemetry`].
    telemetry: crate::telemetry::Telemetry,
    /// True once the first window frame has drawn and [`crate::telemetry::Telemetry::start_after_first_frame`] ran.
    telemetry_first_frame_done: bool,
    /// Button rectangles `(Send usage, Don't send)` of the front-door telemetry card when shown.
    door_telemetry_rects: Option<(egui::Rect, egui::Rect)>,
    /// How the next opened file arrived (picker, drop, finder, recent, cli).
    telemetry_open_how: crate::telemetry::events::OpenHow,
    /// A front-door row whose name is open for typing, by its id, with what the field holds.
    door_rename: Option<PlaceEdit>,
    /// The id of the front-door row whose rename field was opened for, kept beside it.
    door_rename_id: Option<String>,
    /// Whether that row is the tree's rather than Recents', since one Protocol can have a row in
    /// each and only the one renamed draws the field.
    door_rename_in_tree: bool,
    /// A front-door row's new name, typed and entered, latched for after the frame with the row's
    /// id, for the reason `door_open_protocol` is.
    door_renamed: Option<(String, String)>,
    /// The title band's place field open for typing, when one is.
    place_edit: Option<PlaceEdit>,
    /// Where the title band drew the Protocol's name and Location fields on the last frame.
    place_rects: Option<(Option<egui::Rect>, Option<egui::Rect>)>,
    /// A rename or move typed into a place field and entered, latched for after the frame.
    place_move: Option<Move>,
    /// Folders an open needs granted before it can go ahead, asked for after the frame, as the
    /// other panels are ([`GrantAsk`]).
    grant_ask: Option<GrantAsk>,
    /// What answers a grant ask in place of the panel: a test's stand-in. Without one the panel is
    /// raised, where dialogs are allowed.
    grant_asker: Option<Box<crate::ask_grant::Asker>>,
    /// What the Destination modal keeps while it is not on screen.
    destination: Box<destination::DestinationHost>,
    /// Background read-only DuckDB measurement cache and worker for expanded CTEs.
    cte_measure: cte_measure::CteMeasureHost,
    /// What each step of the Protocol lost, as far as it has been read.
    step_loss: step_loss::StepLossHost,
    /// What raises a grant ask's panel in place of the Mac's, whose answer arrives on a later
    /// frame: a test's stand-in.
    grant_panel: Option<Box<crate::ask_grant::PanelAsker>>,
    /// What answers the panel that asks where the Protocols folder is, in place of the panel: a
    /// test's stand-in. Without one the panel is raised, where dialogs are allowed.
    protocols_asker: Option<Box<crate::ask_grant::ProtocolsAsker>>,
    /// What raises the first launch's Protocols-folder panel in place of the Mac's, whose answer
    /// arrives on a later frame: a test's stand-in.
    protocols_panel_asker: Option<Box<crate::ask_grant::ProtocolsPanelAsker>>,
    /// Whether the door has checked for the Protocols folder this launch: it checks, and asks,
    /// once.
    protocols_folder_asked: bool,
    /// The Protocols folder to ask for after the frame, and what waits on it.
    protocols_folder_ask: Option<ProtocolsFolderThen>,
    /// The panel up for the Protocols-folder ask, while it is: its answer arrives on a later
    /// frame.
    protocols_panel: Option<ProtocolsPanel>,
    /// Container-staged Protocol folders abandoned while a background run was still writing into
    /// them, removed once their runs finish.
    abandoned_staged_dirs: Vec<PathBuf>,
    /// Whether the open under way is a launch's restore: a grant it needs is reported in the
    /// banner, not asked for.
    grant_report_only: bool,
    /// The folders the grant ask being carried out asked for, while what waited on it goes
    /// ahead: a folder it still needs among them (the analyst chose another) is reported rather
    /// than asked for again, and one found only now, such as a source folder read once the
    /// Protocol's folder was granted, is asked for.
    grant_round: Option<Vec<PathBuf>>,
    /// The paths the system refused this window: the open Protocol's unreadable models, and what
    /// its last run's log said was refused. While any stands, the refused-access banner names
    /// them and the Protocol's run state is not shown as fresh.
    refused: Vec<crate::refusal::Refusal>,
    /// The folders a refusal has already asked for, so a document swap does not ask again for a
    /// folder the analyst cancelled.
    refusal_asked: Vec<PathBuf>,
    /// Where the Location field's Choose… button was drawn on the last frame.
    choose_rect: Option<egui::Rect>,
    /// Where the title band drew Run on the last frame.
    run_rect: Option<egui::Rect>,
    /// Where the title band drew the document's name on the last frame.
    name_rect: Option<egui::Rect>,
    /// Where the title band drew the Share button on the last frame.
    share_rect: Option<egui::Rect>,
    /// The Share menu's rows as it drew them on the last frame it was open,
    /// each verb with its rect: a test hook, cleared when the menu closes.
    share_menu_drawn: Vec<(&'static str, egui::Rect)>,
    /// Where the title band drew the progress readout on the last frame, in Run's place or
    /// left of Run.
    activity_rect: Option<egui::Rect>,
    /// Choose… was clicked: the folder picker is raised after the frame, outside every borrow,
    /// as the open picker is, and only where dialogs are allowed.
    location_pick_requested: bool,
    /// Whether this app may raise an operating-system dialog at all.
    ///
    /// **Off unless the live window turns it on**, which is the safe default
    /// rather than the polite one. Three tiers build a `MeridianApp` and only
    /// one of them has a person in front of it: `capture_png` and the
    /// `brightfield-shot` binary drive real frames through real wgpu devices
    /// with no window and no user, and `brightfield-shot --script` feeds
    /// synthetic pointer events — so a scripted click that happened to land on
    /// the door's open control would raise a modal on a CI runner and block
    /// there until the job timed out. The headless test tiers are the same
    /// case one step further down.
    ///
    /// So the permission is granted at exactly one call site, by
    /// [`MeridianApp::allowing_dialogs`], and `main` is the only caller.
    dialogs_allowed: bool,
    /// The one modal slot — see [`Overlay`].
    overlay: Option<Overlay>,
    /// The reads of the statement on the statement form, while it is open:
    /// built when the chart palette becomes the form and dropped, which stops
    /// any read under way, when the form closes or turns back into the
    /// palette.
    typed: Option<Box<TypedReads>>,
    /// How long the statement must rest before it is read: [`TYPED_PAUSE`],
    /// unless a test set it.
    typed_pause: std::time::Duration,
    /// The text of the answer whose rows the grid shows, so the grid is handed
    /// a page only when a new one is read.
    typed_in_grid: Option<String>,
    /// The operation being made, on the window's side: its reads and what the status band says
    /// ([`operation_host`]).
    operation: Box<operation_host::OperationHost>,
    /// The recorded step whose model file was last read for the Editor, with the Protocol folder
    /// it was read from and its text, or `None` for a file that did not read
    /// ([`Self::step_sql_in_front`]). Dropped when the documents change and when a run lands,
    /// since either can put other text in the file.
    step_sql_read: Option<(String, std::path::PathBuf, Option<String>)>,
    /// The last step a Save or Run recorded the grid's view as, once the view is recorded whole:
    /// the table [`Self::adopt_saved_protocol`] puts in the grid, so the rows the view showed stay
    /// on screen as that step's.
    view_recorded_as: Option<String>,
    /// The text of the answer whose filter the grid previews on the loaded
    /// table ([`ChartDoc::preview_typed_where`]), so a frame hands the preview
    /// over when a new answer is read rather than each time it draws.
    typed_where_in_grid: Option<String>,
    /// The profile of the typed rows whose column band the grid draws, so a
    /// frame hands the band over when the profile lands, without handing the
    /// rows over again.
    typed_profile_in_grid: Option<crate::typed_sql::TypedProfile>,
    /// The counts of kept statements' rows under way, each landed on the chart
    /// document and the Protocol once it arrives.
    typed_counts: Vec<TypedCount>,
    /// The kept step whose grid was in front on the last frame, so a step
    /// whose count was refused is counted again when it comes back.
    typed_front: Option<String>,
    /// The keystrokes that open overlays, read off the registry at boot.
    overlay_keys: OverlayKeys,
    /// The `open-home` keystroke token, read off the registry at boot — the
    /// shell invents no binding, it only wires the one the registry declares.
    /// Kept out of [`OverlayKeys`] on purpose: open-home is a runtime
    /// dispatch, not an overlay opener, and that struct's contents are pinned
    /// by `the_overlay_keys_come_from_the_registry`.
    home_binding: Option<&'static str>,
    /// The `open` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`].
    open_binding: Option<&'static str>,
    /// The `save-protocol` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`].
    save_binding: Option<&'static str>,
    /// The `rename-protocol` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`].
    rename_binding: Option<&'static str>,
    /// The `quit` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`].
    quit_binding: Option<&'static str>,
    /// The `new-protocol` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`].
    new_protocol_binding: Option<&'static str>,
    /// The `open-preferences` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`].
    preferences_binding: Option<&'static str>,
    /// The `toggle-outline-rail` keystroke token, read off the registry at
    /// boot — same rule as [`Self::home_binding`]: the shell wires whichever
    /// binding the registry declares, and does not invent one of its own.
    navigator_binding: Option<&'static str>,
    /// The `cycle-spine-width` keystroke token, read off the registry at boot
    /// as the navigator's is.
    cycle_spine_width_binding: Option<&'static str>,
    /// The `toggle-inspector-rail` keystroke token, read off the registry at
    /// boot as the navigator's is.
    inspector_binding: Option<&'static str>,
    /// The `split-canvas` keystroke token, read off the registry at boot as
    /// the navigator's is.
    split_binding: Option<&'static str>,
    /// The `show-stored-values` keystroke token, read off the registry at boot
    /// as the navigator's is.
    stored_values_binding: Option<&'static str>,
    /// The `toggle-console` keystroke token, read off the registry at boot as
    /// the navigator's is.
    console_binding: Option<&'static str>,
    /// The console's tabs' keystroke tokens with their verbs, read off the
    /// registry at boot as the navigator's is.
    console_tab_bindings: Vec<(&'static str, &'static str)>,
    /// The `new-chart` keystroke token, read off the registry at boot as the
    /// navigator's is.
    new_chart_binding: Option<&'static str>,
    /// The `step-back` keystroke token, read off the registry at boot.
    step_back_binding: Option<&'static str>,
    /// The registry's `rename-chart` keystroke, read once.
    rename_chart_binding: Option<&'static str>,
    /// The registry's `add-chart-to-dashboard` keystroke, read once.
    add_to_dashboard_binding: Option<&'static str>,
    /// The registry's `paste-table` keystroke, read once.
    paste_table_binding: Option<&'static str>,
    /// How many more frames to wait for the clipboard text a click asked for;
    /// `None` when no paste is awaited.
    paste_awaited: Option<u8>,
    /// The `run-protocol` keystroke token, read off the registry at boot — same
    /// rule as [`Self::home_binding`].
    run_binding: Option<&'static str>,
    /// The `share` keystroke token, read off the registry at boot — same rule
    /// as [`Self::home_binding`].
    share_binding: Option<&'static str>,
    /// The `copy-chart-picture` and `export-chart-picture` keystroke tokens,
    /// read off the registry at boot — same rule as [`Self::home_binding`].
    picture_bindings: [(Option<&'static str>, &'static str); 2],
    /// The ribbon's tab and collapse, which its six verbs move.
    ribbon: crate::ribbon::RibbonState,
    /// A greyed command's sentence, up because its key was refused
    /// ([`Self::refuse_key`]), until its time runs out.
    ribbon_reason: Option<crate::ribbon::ReasonShown>,
    /// A command's label and keystroke shown in the status band's centre after
    /// a pointer use, until [`TEACH_FOR`] elapses.
    teaching: Option<TeachingShown>,
    /// Monotonic clock seam for tests; `None` reads [`std::time::Instant::now`].
    clock: Option<std::time::Instant>,
    /// Where the last frame drew each ribbon tab, in the title band.
    ribbon_tab_rects: Vec<(crate::ribbon::RibbonPick, egui::Rect)>,
    /// Whether the last frame's title band had less room than its tabs take.
    ribbon_tabs_cut: bool,
    /// Where the last frame drew each command of the ribbon's row.
    ribbon_command_rects: Vec<(&'static str, egui::Rect)>,
    /// Where the last frame drew a row dropped from a collapsed ribbon, over
    /// the top of the canvas.
    ribbon_dropdown_rect: Option<egui::Rect>,
    /// The ribbon tab whose `More (N)` overflow menu is currently open, or
    /// `None` while closed. Switching tabs, collapsing/closing the ribbon, or
    /// swapping documents clears it automatically.
    ribbon_overflow_tab: Option<crate::ribbon::RibbonPick>,
    /// Where the last frame drew the ribbon's `More (N)` overflow button, if
    /// the selected tab overflowed the band width.
    ribbon_overflow_rect: Option<egui::Rect>,
    /// Where the last frame drew the open ribbon overflow menu popover, if any.
    ribbon_overflow_menu_rect: Option<egui::Rect>,
    /// How many commands `meridian_egui::ribbon_row` drew without labels on the
    /// last frame (expected `0` once overflow moves excess commands to `More`).
    ribbon_icon_only_count: usize,
    /// What the tabs said and how wide they drew, on the frame that last drew them: the
    /// title band lays out the rest of its controls against that width.
    ribbon_tabs_width: Option<(String, f32)>,
    /// Where the last frame drew a greyed command's sentence, when it drew one.
    ribbon_reason_rect: Option<egui::Rect>,
    /// Whether this frame's ribbon shows each tab's and command's key as a key tip: while ⌥
    /// alone is held and nothing that takes typing has the keys.
    key_tips: bool,
    /// The ribbon verbs' keystroke tokens, read off the registry at boot, each
    /// with its verb.
    ribbon_bindings: [(Option<&'static str>, &'static str); 6],
    /// The node's activity verbs' keystroke tokens, read off the registry at
    /// boot, each with its verb.
    activity_bindings: [(Option<&'static str>, &'static str); 3],
    /// The place verbs' keystroke tokens, read off the registry at boot, each
    /// with its verb.
    place_bindings: [(Option<&'static str>, &'static str); 3],
    /// The places the canvas has shown, listed above the spine.
    places: crate::spine::OpenPlaces,
    /// A picture the export verb drew, waiting for the save dialog after the
    /// frame: the dialog blocks, so it may not run inside the layout pass. Raised
    /// where [`Self::dialogs_allowed`] says a person is there to answer it.
    picture_to_save: Option<PictureToSave>,
    /// A table's rows a save verb asked for, waiting for the save dialog after
    /// the frame on the same terms as [`Self::picture_to_save`].
    rows_to_save: Option<RowsToSave>,
    /// A Protocol archive the Share dialog asked to save, waiting for the save
    /// dialog after the frame on the same terms as [`Self::picture_to_save`].
    archive_to_save: Option<ArchiveToSave>,
    /// A bound report PDF export waiting for the save dialog after the frame on
    /// the same terms as [`Self::picture_to_save`].
    report_pdf_to_save: Option<ReportPdfToSave>,
    /// Where the Share dialog's controls landed on the last frame it was open:
    /// a test hook, cleared when the dialog closes.
    share_dialog_drawn: Option<crate::share_dialog::ShareDialogDrawn>,
    /// **Where the palette stood as it opened**: its card's rect on the last
    /// frame it drew with nothing typed on its query line, or on its first
    /// frame when no palette has drawn in this window with its line empty. The statement form stands here,
    /// so typing SQL leaves the card where the eye already is
    /// ([`Self::typed_card_place`]).
    palette_place: Option<egui::Rect>,
    /// The plot the pointer was on the last frame no overlay was open: what a
    /// picture verb is about, so one confirmed in the palette is about the plot
    /// the pointer was on before the palette opened over it.
    hovered_plot: Option<usize>,
    /// Where export verbs save without asking, when a suite set it with
    /// [`Self::exporting_files_to`]: one folder for pictures, rows and archives,
    /// with no dialog raised over it.
    exports_dir: Option<PathBuf>,
    /// The `undo` keystroke token, read off the registry at boot — same rule as
    /// [`Self::home_binding`]. The Workspace's: the shelf's own `u` and `⌘Z`
    /// are resolved by [`crate::shelf::undoes`] and the list.
    undo_binding: Option<&'static str>,
    /// The `keep-selection-as-filter` keystroke token, read off the registry at
    /// boot — same rule as [`Self::undo_binding`].
    keep_brush_binding: Option<&'static str>,
    /// The navigation family's keystroke tokens paired with their verb
    /// longnames, read off the registry at boot — same rule as
    /// [`Self::home_binding`]: the shell wires the binding the registry
    /// declares and invents none. Empty for a verb the registry leaves unbound.
    nav_bindings: Vec<(&'static str, &'static str)>,
    /// The grid's keystroke tokens paired with their verb longnames: the
    /// bindings the registry declares in its Grid context, read at boot — same
    /// rule as [`Self::nav_bindings`].
    grid_bindings: Vec<(&'static str, &'static str)>,
    /// Whether the ledger's Versions panel holds the keys: a press in it gave
    /// them to it, and no press elsewhere has taken them since.
    versions_hold: bool,
    /// Suppress `"Opened ..."` toasts while an internal reopen (such as
    /// stepping a Protocol back) is running, so the caller owns the single
    /// outcome notice.
    suppress_open_toast: bool,
    /// The palette's frecency: verbs run from the palette rank higher on its
    /// next empty-query open, by how often and how lately each was run. It is
    /// read from the config folder when the window is made and written back
    /// after each pick, so it carries from one session to the next.
    frecency: Frecency,
    /// Persistent, id-deduplicated banners. A source that re-fails raises
    /// under the same composite id and *replaces* its banner — never stacks.
    notifications: NotificationLayer,
    /// The chart fault the interaction banner was last raised for, so it is
    /// raised on the frame the fault appears and not on every frame after.
    ///
    /// `raise` replaces in place, so re-raising an unchanged fault every frame
    /// silently undoes the dismiss the user just clicked — the × works and the
    /// banner is back before the next paint. For a fault that cannot clear
    /// without editing the spec, which is exactly the mistyped column this
    /// banner exists to report, that makes it permanent furniture. A fault that
    /// *changes* still re-raises, because it is new information — and the
    /// headline counts as part of it, so a pan onto empty space still speaks
    /// after a mistyped column has been dismissed.
    last_chart_fault: Option<ChartFault>,
    /// The banner ids the CURRENT chart document's load diagnostics raised.
    ///
    /// Held so opening a different document can take the previous document's
    /// diagnostics down. Without it the banners would be sticky in the one way
    /// that matters: a user who opens a spec with an unrenderable mark, reads
    /// the banner, then opens a clean one would go on being warned about a
    /// document they are no longer looking at.
    diagnostic_banners: Vec<NotificationId>,
    /// The banner ids currently raised for chart-quality checks, tracked
    /// separately from `diagnostic_banners` so in-place shelf edits and undo
    /// refresh the check banners without re-raising a dismissed no-effect
    /// banner (`shelf_edits_and_undo_refresh_check_banners_without_reraising_dismissed_advisories`).
    check_banners: Vec<NotificationId>,
    /// Snapshot of the last check-banner rules and lines rendered, so
    /// [`Self::sync_check_banners`] skips unchanged frames (leaving a dismissed
    /// check banner dismissed) and updates live on shelf edits
    /// (`shelf_edits_and_undo_refresh_check_banners_without_reraising_dismissed_advisories`).
    last_check_state: Vec<(brightfield_conformance::CheckRule, Vec<String>)>,
    /// What the banner about undrawn pictures last said.
    last_pictures_note: Option<String>,
    /// The `(run_id, files)` the possible-copies warning banner was last raised
    /// for, so in-place reloads over the same run keep a dismissed banner
    /// dismissed while a newer run or newly opened Protocol raises it again.
    last_possible_copies: Option<(String, Vec<String>)>,
    /// Transient, self-expiring toasts — confirmations, not conditions.
    toasts: ToastLayer,
    /// The title the banner of the refusal [`Self::record_pending`] just answered is said under,
    /// when it is not the one its kind of pending work takes: taken by the Save that says it.
    refusal_title: Option<&'static str>,
    /// What the status rail drew last frame — the ids in draw order and any
    /// dismissals — recorded for the reason [`Self::regions`] is: a headless
    /// test that asks "did the rail say it?" reads this rather than a second
    /// copy of the composing logic. Empty on a frame the rail drew nothing,
    /// which is most frames — the rail is quiet when there is nothing to say.
    rail: chrome::StatusDrawn,
    /// The graph address last yanked while the graph stays on the canvas;
    /// cleared when leaving the graph or moving selection so returning later
    /// does not replay an expired transient notice.
    graph_yank: Option<String>,
    /// **An arc Protocol's own panels, as tiles**, when the window opened one
    /// — see [`Boot::agent_protocol`]. While no tile is open the canvas draws
    /// these and both documents stay empty; a tile opened is the chart
    /// document, under [`crate::panel_tiles::back_band`].
    tiles: Option<PanelTiles>,
    /// The panel tile index that was open before leaving a panel-tile Protocol
    /// for a standalone table Grid, so returning to panels restores it.
    panel_before_grid: Option<usize>,
    /// Whether [`Self::apply_rail_defaults`] shut the navigator for panel
    /// tiles or a raw single-file drop, so the next document restores the
    /// expanded spine width.
    rails_shut_for_tiles: bool,
    /// Which opening surface and chrome defaults the current document booted
    /// with.
    opening_surface: OpeningSurface,
    /// Whether the currently open document is an unsaved dropped raw file under
    /// casual exploration (not yet promoted into a saved Protocol via `⌘S` or
    /// `Run` with recorded steps, and not an already-saved Protocol or saved
    /// chart/dashboard file). Window close never prompts while this is `true`.
    casual_file_drop: bool,
    /// Where the canvas's pane header drew its linked first crumb, the way
    /// back to every panel tile or to the model, on the last frame that drew one.
    crumb_link_rect: Option<egui::Rect>,
    /// What the canvas's pane header drew on the last frame.
    pane_header: Option<chrome::HeaderDrawn>,
    /// What the canvas's foot said on the last frame. See
    /// [`Self::drag_invite`].
    drag_invite: Option<dashboard_page::InviteDrawn>,
    /// Whether a widget held the keyboard at the end of the last frame drawn:
    /// what tells an Esc that leaves a field from one that leaves a panel.
    keyboard_held: bool,
    /// The verbs a key performed on the frame being drawn, or the last one
    /// drawn: what [`Self::keys_answered`] hands a test that asks whether a key
    /// the help lists reached a handler.
    keys_answered: Vec<&'static str>,
    /// The verbs [`Self::apply`] performed on the frame being drawn, or the
    /// last one drawn.
    verbs_applied: Vec<&'static str>,
    /// The menu bar's rows as the last frame left them, shared with whatever
    /// draws the menus.
    menu_state: crate::menu_bar::MenuState,
    /// The sentence said for the last menu command the window refused.
    menu_said: Option<String>,
    /// Which menus this window's host draws.
    menu_host: crate::menu_bar::MenuHost,
    /// Where the title band drew the mark on the last frame that drew it.
    mark_rect: Option<egui::Rect>,
    /// What the menus the mark opens drew on the last frame.
    mark_menu_drawn: Vec<crate::menu_bar::DrawnRow>,
    /// `untrust-protocol`'s key, off the registry.
    untrust_binding: Option<&'static str>,
    /// `reload-data`'s key, off the registry.
    reload_binding: Option<&'static str>,
    /// A filter or sort asked on an unrun recorded step's preview, waiting for
    /// the Protocol run it started to land so the field opens on the run's
    /// real table.
    pending_foot_ask: Option<operation_host::PendingFootAsk>,
}

impl Drop for MeridianApp {
    /// Signal every preview and panel worker to stop before fields drop in
    /// order, so a worker queued behind the shared preview gate never waits
    /// out a sibling whose field drops later.
    fn drop(&mut self) {
        self.charts.doc.stop_preview_reads();
        self.charts.doc.stop_regions();
        if let Some(stash) = &mut self.charts.draft_stash {
            stash.stop_regions();
        }
        self.table_sessions.stop_regions();
        self.charts.column_profiles.stop_all();
        if let Some(typed) = &mut self.typed {
            typed.stop_all();
        }
        self.operation.stop_preview_workers();
        self.reference_joins.stop_all();
        self.step_pane.stop_preview_worker();
        if let Some(descriptions) = &mut self.descriptions {
            descriptions.cancel();
        }
        if let Some(step_descriptions) = &mut self.step_descriptions {
            step_descriptions.cancel();
        }
        for count in &self.typed_counts {
            count.answer.stop();
        }
        if let Some(tiles) = &mut self.tiles {
            tiles.cancel_reload();
        }
        self.report_export.cancel_all();
        self.model_run_secrets.cancel();
        // Cancel every in-flight open-protocol worker, repeatedly interrupting
        // any active DuckDB query or panel reload (since DuckDB clears its
        // interrupted flag at statement boundaries), and join them all to
        // completion so none remain inside DuckDB when the process tears down.
        let open_workers: Vec<_> = self
            .open_writers
            .drain(..)
            .chain(self.open_readers.drain(..))
            .collect();
        for worker in &open_workers {
            worker.cancel.cancel();
        }
        while open_workers.iter().any(|w| !w.handle.is_finished()) {
            for worker in &open_workers {
                if !worker.handle.is_finished() {
                    worker.cancel.interrupt_active();
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for worker in open_workers {
            let _ = worker.handle.join();
        }
        if let Ok(mut preview_workers) = self.sources_preview_workers.lock() {
            let workers: Vec<_> = preview_workers.drain(..).collect();
            drop(preview_workers);
            crate::data_grid::join_preview_workers(workers);
        }
    }
}

/// An `open-protocol` worker thread paired with its teardown cancellation token.
pub(super) struct OpenWorker {
    handle: std::thread::JoinHandle<()>,
    cancel: crate::own_files::OpenCancel,
}

/// How [`MeridianApp::documents_changed_inner`] updates rails and spine width.
#[derive(Clone, Copy)]
enum RailUpdate {
    /// Fresh document open: apply full rail and spine defaults.
    Defaults,
    /// Transition within the same document (such as panel gallery <-> tile):
    /// refresh inspector defaults while keeping the reader's spine width and
    /// never auto-reopening a collapsed console.
    Within,
    /// In-place reload of the open document: keep the reader's rails, spine
    /// width, and split state as they are.
    Preserve,
}

impl MeridianApp {
    /// Build the window over `boot`, rastering each view through its own host.
    ///
    /// Two hosts rather than one, one per document, because a document owns the
    /// canvas it rasters into — that is the rule the whole item contract hangs
    /// off. Both are built from the same wgpu device: `EguiCanvasHost` holds
    /// `Arc` handles, so a second one costs a `VelloRenderer` and nothing else.
    /// **Never reads the layout file.** The default arrangement is built here,
    /// which is what keeps the headless capture path — `capture_png`, and so
    /// `brightfield-shot` and the whole pixel tier — off the developer's real
    /// `workspace-layout.json`. The live window uses
    /// [`MeridianApp::with_layout`] and passes one in.
    #[must_use]
    pub fn new(
        boot: Boot,
        chart_host: EguiCanvasHost,
        protocol_host: EguiCanvasHost,
        mode: Mode,
    ) -> Self {
        Self::with_layout(
            boot,
            crate::startup::default_layout(),
            chart_host,
            protocol_host,
            mode,
        )
    }

    /// The window over `boot`, arranged as `layout` says.
    ///
    /// The one constructor that takes a restored layout, and the layout is a
    /// **parameter** rather than something read here: a constructor that read
    /// the file itself would read and write the developer's real config
    /// directory on every `cargo test`.
    #[must_use]
    pub fn with_layout(
        boot: Boot,
        layout: SavedLayout,
        chart_host: EguiCanvasHost,
        protocol_host: EguiCanvasHost,
        mode: Mode,
    ) -> Self {
        let opened_id = boot.opened_id.clone();
        let open_panel = boot.open_panel;
        let open_later = boot.open_later;
        let opening = boot.opening;
        let run_table_copy = boot.run_table_copy;
        let tiles = panel_tiles_of(boot.panels, boot.panels_problem);
        let mut doc = ChartDoc::new(boot.composed, chart_host);
        if let Some(live) = boot.live {
            doc.attach_live(live);
        }
        doc.spec_path = boot.spec_path;
        doc.drawn_over = boot.drawn_over;
        doc.wire_watch();
        if let Some(authored) = boot.authored {
            doc.set_authored(authored);
        }
        doc.set_stacked_tiles(boot.stacked_tiles);
        let mut model = ProtocolModel::new(boot.protocol, boot.flow);
        if let Some(id) = boot.focus {
            model.reveal_node(&id);
            model.select_id(id);
        }
        let mut app = Self::assemble(
            opened_id,
            layout,
            doc,
            ProtocolDoc::new(model, protocol_host),
            tiles,
            opening,
            mode,
        );
        app.run_table_copy = run_table_copy;
        if let Some(index) = open_panel {
            app.open_panel_with_grid_sync(index);
            app.apply_rail_defaults();
        }
        app.queue_open_later(open_later);
        app
    }

    /// The same window over documents with no device behind them.
    ///
    /// Everything except the two rasters is a pure function of the loaded
    /// documents, so this lays out identically to [`Self::new`] — each canvas
    /// pane reserves and paints nothing, and every rect around it is the same.
    /// That is what makes the window arithmetic assertable without a GPU: a
    /// test can run a real frame through `egui::Context::run_ui` and read the
    /// box the dock gave a canvas pane back out of the document.
    ///
    /// Like [`MeridianApp::new`], it never reads the layout file.
    #[must_use]
    pub fn headless(boot: Boot, mode: Mode) -> Self {
        Self::headless_with_layout(boot, crate::startup::default_layout(), mode)
    }

    /// The device-free window over a layout that was restored from somewhere.
    ///
    /// The GPU-free twin of [`MeridianApp::with_layout`], and the constructor
    /// the layout wiring is asserted through: it is the only way to ask what a
    /// restored arrangement does to a real frame without a device or a config
    /// directory.
    #[must_use]
    pub fn headless_with_layout(boot: Boot, layout: SavedLayout, mode: Mode) -> Self {
        brightfield_render::screen_lock::require_unlocked("MeridianApp::headless");
        let opened_id = boot.opened_id.clone();
        let open_panel = boot.open_panel;
        let open_later = boot.open_later;
        let opening = boot.opening;
        let run_table_copy = boot.run_table_copy;
        let tiles = panel_tiles_of(boot.panels, boot.panels_problem);
        let mut doc = ChartDoc::headless(boot.composed);
        if let Some(live) = boot.live {
            doc.attach_live(live);
        }
        doc.spec_path = boot.spec_path;
        doc.drawn_over = boot.drawn_over;
        doc.wire_watch();
        if let Some(authored) = boot.authored {
            doc.set_authored(authored);
        }
        doc.set_stacked_tiles(boot.stacked_tiles);
        let mut model = ProtocolModel::new(boot.protocol, boot.flow);
        if let Some(id) = boot.focus {
            model.reveal_node(&id);
            model.select_id(id);
        }
        let mut app = Self::assemble(
            opened_id,
            layout,
            doc,
            ProtocolDoc::headless(model),
            tiles,
            opening,
            mode,
        );
        app.run_table_copy = run_table_copy;
        if let Some(index) = open_panel {
            app.open_panel_with_grid_sync(index);
            app.apply_rail_defaults();
        }
        app.queue_open_later(open_later);
        app
    }

    /// Assemble a window from its parts. `opened_id` is
    /// [`Boot::opened_id`] — the id, if the route that built the boot knew
    /// one, `layout` is consulted under to seed the grid pane's opening
    /// state; see that field's own docs for who sets it and why.
    fn assemble(
        opened_id: Option<String>,
        mut layout: SavedLayout,
        mut chart_doc: ChartDoc,
        mut protocol_doc: ProtocolDoc,
        tiles: Option<PanelTiles>,
        opening_surface: OpeningSurface,
        mode: Mode,
    ) -> Self {
        // Both registries' vocabularies, published before any layout file
        // could be read. Idempotent, and both are needed whichever document
        // the boot filled: the window's one tree carries the panes of both,
        // so a `PaneKey` naming a pane of the empty one has to deserialise
        // too, or a saved layout loads as corrupt. `startup` publishes them
        // again ahead of the read that happens before this window exists;
        // these stay because the headless tiers never go through `startup` at
        // all.
        crate::app::publish_item_ids();
        crate::protocol::publish_item_ids();

        let charts = chart_registry();
        let protocol = protocol_registry();

        // The registry still lays CONTROLS out as a rail of the dock's own
        // `Slot::Rail` — that declaration stays `app/controls.rs`'s, untouched, so
        // `chart_contract.rs`'s registry-level assertions about it keep
        // passing (see `crate::inspector`'s module docs). What draws there
        // now is a genuine `Panel::right` (`Self::draw`), sized from
        // `INSPECTOR_RAIL_WIDTH` rather than from the dock's proportional
        // share — so the tile the tree still carries for it is hidden here
        // rather than removed: `egui_tiles::Tiles::set_visible` keeps its
        // place in the persisted tree (a saved arrangement still deserialises
        // against it) while excluding it from `Linear::layout`, so the centre
        // tile takes the whole of what the dock is given instead of sharing
        // it with an invisible sibling.
        //
        // On the raw `layout`, before `DirtyTracker::new` below starts
        // comparing: a launch that leaves this pane untouched must write
        // it back unchanged, for the same reason `steps_tab_is_active`'s
        // seeding a few lines down reads the document rather than the tree.
        if let Some(controls_tile) = layout.workspace.tile_of(charts.pane_key(CONTROLS)) {
            layout
                .workspace
                .tree_mut()
                .tiles
                .set_visible(controls_tile, false);
        }

        let layout = DirtyTracker::new(layout);
        // Read before the tracker is moved into the window below, and read
        // rather than defaulted: this is the edge the reader last dragged, and
        // a launch that opened at the even split would be the drag forgotten.
        let canvas_split = layout.live().canvas_split;
        // The ribbon comes back collapsed when the analyst left it so.
        let ribbon_collapsed = layout.live().ribbon_collapsed;
        // How the Columns tab orders this document's columns: the same
        // lookup `open_protocol_path` makes after `adopt_boot`, moved here so
        // a launch that boots straight onto a document (the args route, or a
        // remembered start with no spec named) restores it too, and not just
        // a click on the front door's own row. A boot with no id here (the
        // front door itself, a shipped fixture, a headless capture) opens in
        // source order; a document this file has no row for does the same,
        // because `grid_sort_of` answers `None` for one.
        let grid_sort = opened_id
            .as_deref()
            .map_or_else(Default::default, |id| read_grid_sort(layout.live(), id));

        // The restored tab strip is the authority over the model's default,
        // not the other way round. `ProtocolModel` boots with its sheet shut,
        // `draw` makes the strip authoritative from that flag on every frame
        // the graph holds the canvas, and the strip's active tab is part of
        // the serialised tree — so without this line a file that recorded the
        // Steps sheet is overwritten with Canvas before any frame can read it,
        // and the overwrite is a tile-tree mutation, so a launch nobody
        // touched goes dirty and the debounce writes the reverted arrangement
        // back. The restore was one-way lossy and it rewrote the file to say
        // so. Held by `a_restored_steps_tab_survives_the_first_frame`.
        if let Some(show) = steps_tab_is_active(layout.live().workspace.tree()) {
            protocol_doc.model.set_show_sheet(show);
        }

        // The registry still builds a `ControlsPane` at `CONTROLS` — that
        // declaration lives in `app/controls.rs` and stays untouched, so the
        // registry-level assertions in `chart_contract.rs` keep passing. What
        // actually draws is swapped here, one map entry, right after
        // construction: an `InspectorPane` sharing a `Selection` cell with
        // the `ChartView` it sits in. See `crate::inspector`'s module docs.
        let inspector_selection = Selection::default();
        let inspector_table = TableHandle::default();
        let inspector_inspected = InspectedHandle::default();
        let inspector_commands = CommandsHandle::default();
        let inspector_retype = RetypeHandle::default();
        let inspector_format = crate::column_format::FormatHandle::default();
        let inspector_reference_joins = crate::inspector::ReferenceSuggestionsHandle::default();
        let inspector_sections = SectionHandle::default();
        let mut chart_items = charts.instantiate();
        chart_items.insert(
            charts.pane_key(CONTROLS),
            Box::new(
                InspectorPane::new(inspector_selection.clone(), inspector_table.clone())
                    .with_inspected(inspector_inspected.clone())
                    .with_commands(inspector_commands.clone())
                    .with_retype(inspector_retype.clone())
                    .with_format(inspector_format.clone())
                    .with_reference_joins(inspector_reference_joins.clone())
                    .with_sections(inspector_sections.clone()),
            ),
        );
        // The two documents' one join: what each tile is of. Done here rather
        // than in each constructor because all four of them land here, and the
        // pair has to be set together — a chart document carrying tile columns
        // with no table declared beside them would draw a column block that
        // could not say what the column belongs to.
        wire_columns(&mut chart_doc, &protocol_doc.model, &inspector_table);
        let casual_file_drop = opening_surface == OpeningSurface::RawSingleFile
            && protocol_doc.model.source().is_some_and(|source| {
                !crate::one_step::OneStepProtocol::manifest_path_in(&source.dir).is_file()
            });

        let mut app = Self {
            layout: Box::new(layout),
            charts: Box::new(ChartView {
                doc: chart_doc,
                items: chart_items,
                inspector_selection,
                inspector_table,
                inspector_inspected,
                inspector_commands,
                inspector_retype,
                inspector_format,
                inspector_reference_joins,
                format_record: None,
                inspector_sections,
                column_profiles: ColumnProfiles::default(),
                grid_rows_profiles: crate::filter_profiles::FilterProfiles::default(),
                shelf: ShelfHold::new(),
                draft: None,
                four_square: None,
                four_square_worker: crate::four_square::FourSquareWorker::default(),
                change: None,
                change_worker: crate::four_square::FourSquareWorker::default(),
                four_square_activity_live: false,
                draft_stash: None,
                cell_picked: None,
            }),
            protocol: Box::new(ProtocolView {
                doc: protocol_doc,
                items: protocol.instantiate(),
            }),
            model: None,
            mode,
            appearance: crate::appearance::Appearance::from_mode(mode),
            initial_system_mode: None,
            observed_system_mode: None,
            last_ctx_system_theme: None,
            system_override_dirty: true,
            system_mode_reader: None,
            applied_mode: None,
            sent_viewport_theme: None,
            persist_appearance: false,
            ambient_field: false,
            reduce_motion_override: None,
            last_motion_settings: None,
            status_count_epoch: 0,
            last_status_count_displayed: None,
            fonts_installed: false,
            sent_title: None,
            closing: false,
            regions: Vec::new(),
            collapsed: BTreeSet::new(),
            spine_width: crate::spine::SpineWidth::List,
            spine_open_width: crate::spine::SpineWidth::List,
            strips: Vec::new(),
            // An index into the arrangement's declared projections, of which
            // there is one: the drawn reading. The tabular one is a pane of
            // the canvas's own group rather than a second projection of it.
            projection: 0,
            ledger_panel: 0,
            inspector_open: std::collections::BTreeMap::new(),
            inspector_drawn: Vec::new(),
            canvas_panes: CanvasPanes::default(),
            split_open: false,
            split_user_choice: None,
            ledger_closed_by_user: false,
            ledger_opened_by_user: false,
            rail_shut_for_dashboard: false,
            split_focus: crate::node_activity::NodeActivity::Chart,
            canvas_split,
            grid_sort,
            open_doc_id: opened_id,
            // Reconciled from the documents on the next line, so the latch is
            // right before the first frame — a test that asks what a fresh
            // window holds should not have to draw one first.
            canvas_holds: CanvasHolds::Graph,
            graph_reached_from: None,
            last_picked_step: None,
            sink_output_dir_cache: None,
            model_summary_cache: crate::model_summary::ModelSummaryCache::default(),
            last_revealed_path: None,
            last_copied_uri: None,
            step_output_pick: None,
            step_pane: Box::new(step_pane::StepPaneState::default()),
            moved: None,
            settled_canvas: CanvasHolds::Graph,
            unreached: None,
            save_parked_node: None,
            rows_unread: None,
            move_refused: None,
            retyped_unsaved: None,
            node_preview: preview_run::NodePreview::default(),
            table_sessions: crate::table_session::TableSessions::new(),
            focus_return: None,
            home_button: None,
            controls: Vec::new(),
            affordances: Vec::new(),
            door_thumbs: Vec::new(),
            door_thumbs_mode: None,
            mark: None,
            door_cards: Vec::new(),
            door_card_feet: Vec::new(),
            door_sections: Vec::new(),
            door_rows: Vec::new(),
            door_help: None,
            fetching: None,
            opening: None,
            adds_left: Vec::new(),
            panel_tile_opener: panel_tiles::PanelTileOpener::default(),
            landed: None,
            holding_opens: false,
            opens_on_a_worker: false,
            shelf_pages_on_a_worker: false,
            running: Vec::new(),
            running_tests: Vec::new(),
            asset_runs: Vec::new(),
            asset_check: asset_gate::OpenCheck::default(),
            missing_packs: None,
            secret_runs: Vec::new(),
            open_secrets: secret_gate::OpenSecrets::default(),
            model_run_secrets: secret_gate::ModelRunSecrets::default(),
            assets_manager: None,
            credentials_vault: credentials_state::default_headless_vault(),
            credentials_load_error: None,
            saved_databases: crate::databases::SavedDatabases::in_memory(),
            saved_databases_load_error: None,
            unrecorded_failures: std::collections::BTreeMap::new(),
            run_clock: None,
            landing: None,
            landing_reload: None,
            runner: None,
            descriptions: None,
            step_descriptions: None,
            step_values_revision: 0,
            step_values_manifest_mark: None,
            manifest_facts: None,
            step_values_mirrored: None,
            report_view: crate::report_view::ReportViewState::default(),
            report_worker: crate::report_view::ReportPreviewWorker::default(),
            join_workbench: Box::new(join_workbench::JoinWorkbenchHost::default()),
            reference_joins: Box::new(reference_joins::ReferenceJoinsHost::default()),
            quarantine_badge: None,
            header_buttons_drawn: HeaderButtonsDrawn::default(),
            run_changes: None,
            opened_before_run: false,
            run_changes_as_of: (PathBuf::new(), 0),
            run_changes_drawn: None,
            run_changes_left_out: false,
            report_view_revision: 0,
            report_export_cache: std::sync::Mutex::new(None),
            report_export: ReportExportWorker::default(),
            rail_before_ask: None,
            explorer: Box::new(explorer_rail::ExplorerRail::default()),
            history: None,
            remote_files: None,
            door_open_file: None,
            pick_requested: false,
            picker_asked: false,
            picker_asks: 0,
            pending_open: None,
            restore: None,
            leaving: None,
            leaving_open_how: None,
            held_for_question: Vec::new(),
            close_after_runs: false,
            open_writers: Vec::new(),
            open_readers: Vec::new(),
            sources_preview_workers: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            choropleth_take_backs: Vec::new(),
            recorded_step_parquets: Vec::new(),
            unkept_accepted: false,
            open_queue: crate::open_queue::OpenQueue::default(),
            installed_extensions: None,
            restricted: None,
            downloading: None,
            archive_hosts: crate::protocol_archive::check_address,
            archive_gate: None,
            rest_not_opened: Vec::new(),
            trust_folder_menu_open: false,
            trust_folder_menu_anchor: None,
            own_protocol: None,
            empty_protocol: None,
            browser_requested: false,
            browser_previews: None,
            browser_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == crate::protocol::OPEN_SOURCES_BROWSER)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            empty_canvas_said: None,
            unheld_grid_said: None,
            run_table_copy: None,
            door_new_protocol: None,
            new_protocol_pick_requested: false,
            preferences_pick_requested: false,
            preferences_checked: false,
            default_app_question: DefaultAppQuestion::Settled,
            default_app_asking: None,
            default_app_asks: 0,
            move_report: None,
            door_open_protocol: None,
            door_hovered: None,
            door_tree: None,
            door_runs: std::collections::HashMap::new(),
            door_map: crate::door_map::DoorMap::default(),
            door_was_live: false,
            telemetry: crate::telemetry::Telemetry::inactive(),
            telemetry_first_frame_done: false,
            door_telemetry_rects: None,
            telemetry_open_how: crate::telemetry::events::OpenHow::Finder,
            door_rename: None,
            door_rename_id: None,
            door_rename_in_tree: false,
            door_renamed: None,
            place_edit: None,
            place_rects: None,
            place_move: None,
            grant_ask: None,
            grant_asker: None,
            destination: Box::default(),
            cte_measure: cte_measure::CteMeasureHost::default(),
            step_loss: step_loss::StepLossHost::default(),
            grant_panel: None,
            protocols_asker: None,
            protocols_panel_asker: None,
            protocols_folder_asked: false,
            protocols_folder_ask: None,
            protocols_panel: None,
            abandoned_staged_dirs: Vec::new(),
            grant_report_only: false,
            grant_round: None,
            refused: Vec::new(),
            refusal_asked: Vec::new(),
            choose_rect: None,
            run_rect: None,
            name_rect: None,
            share_rect: None,
            share_menu_drawn: Vec::new(),
            activity_rect: None,
            location_pick_requested: false,
            dialogs_allowed: false,
            overlay: None,
            typed: None,
            typed_pause: TYPED_PAUSE,
            typed_in_grid: None,
            operation: Box::new(operation_host::OperationHost::new()),
            step_sql_read: None,
            view_recorded_as: None,
            typed_where_in_grid: None,
            typed_profile_in_grid: None,
            typed_counts: Vec::new(),
            typed_front: None,
            overlay_keys: OverlayKeys::from_registry(),
            home_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == "open-home")
                .and_then(brightfield_keys::VerbEntry::primary_key),
            open_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == OPEN_VERB)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            save_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == SAVE_PROTOCOL)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            rename_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == RENAME_PROTOCOL)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            new_protocol_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == NEW_PROTOCOL)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            preferences_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == OPEN_PREFERENCES)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            quit_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == QUIT)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            navigator_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == NAVIGATOR_TOGGLE)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            cycle_spine_width_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == CYCLE_SPINE_WIDTH)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            inspector_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == INSPECTOR_TOGGLE)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            split_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == SPLIT_CANVAS)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            stored_values_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == SHOW_STORED_VALUES)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            console_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == TOGGLE_CONSOLE)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            console_tab_bindings: brightfield_keys::registry()
                .iter()
                .filter(|v| console_tab_of(v.longname).is_some())
                .filter_map(|v| v.primary_key().map(|key| (key, v.longname)))
                .collect(),
            new_chart_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == brightfield_keys::activity::NEW_CHART)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            step_back_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == brightfield_keys::activity::STEP_BACK)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            rename_chart_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == chart_rename_sheet::RENAME_CHART)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            add_to_dashboard_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == dashboard_add_sheet::ADD_TO_DASHBOARD)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            paste_table_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == crate::paste_table::PASTE_TABLE)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            paste_awaited: None,
            run_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == RUN_PROTOCOL)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            share_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == crate::share_menu::SHARE)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            undo_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == crate::shelf::UNDO)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            keep_brush_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == KEEP_SELECTION_AS_FILTER)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            picture_bindings: [COPY_CHART_PICTURE, EXPORT_CHART_PICTURE].map(|longname| {
                let key = brightfield_keys::registry()
                    .iter()
                    .find(|v| v.longname == longname)
                    .and_then(brightfield_keys::VerbEntry::primary_key);
                (key, longname)
            }),
            ribbon: crate::ribbon::RibbonState {
                collapsed: ribbon_collapsed,
                ..crate::ribbon::RibbonState::default()
            },
            ribbon_reason: None,
            teaching: None,
            clock: None,
            ribbon_tab_rects: Vec::new(),
            ribbon_tabs_cut: false,
            ribbon_command_rects: Vec::new(),
            ribbon_dropdown_rect: None,
            ribbon_overflow_tab: None,
            ribbon_overflow_rect: None,
            ribbon_overflow_menu_rect: None,
            ribbon_icon_only_count: 0,
            ribbon_tabs_width: None,
            key_tips: false,
            ribbon_reason_rect: None,
            ribbon_bindings: brightfield_keys::ribbon::RIBBON_VERBS.map(|longname| {
                let key = brightfield_keys::registry()
                    .iter()
                    .find(|v| v.longname == longname)
                    .and_then(brightfield_keys::VerbEntry::primary_key);
                (key, longname)
            }),
            activity_bindings: brightfield_keys::activity::ACTIVITY_VERBS.map(|longname| {
                let key = brightfield_keys::registry()
                    .iter()
                    .find(|v| v.longname == longname)
                    .and_then(brightfield_keys::VerbEntry::primary_key);
                (key, longname)
            }),
            place_bindings: brightfield_keys::places::PLACE_VERBS.map(|longname| {
                let key = brightfield_keys::registry()
                    .iter()
                    .find(|v| v.longname == longname)
                    .and_then(brightfield_keys::VerbEntry::primary_key);
                (key, longname)
            }),
            places: crate::spine::OpenPlaces::default(),
            picture_to_save: None,
            rows_to_save: None,
            archive_to_save: None,
            report_pdf_to_save: None,
            share_dialog_drawn: None,
            palette_place: None,
            hovered_plot: None,
            exports_dir: None,
            nav_bindings: navigation_bindings(),
            grid_bindings: grid_bindings(),
            versions_hold: false,
            suppress_open_toast: false,
            frecency: crate::palette_history::load(),
            notifications: NotificationLayer::new(),
            last_chart_fault: None,
            diagnostic_banners: Vec::new(),
            check_banners: Vec::new(),
            last_check_state: Vec::new(),
            last_pictures_note: None,
            last_possible_copies: None,
            toasts: ToastLayer::new(),
            refusal_title: None,
            rail: chrome::StatusDrawn::default(),
            graph_yank: None,
            // In place before the reconcile and the rail defaults below, so
            // the one pass of each sees them.
            tiles,
            panel_before_grid: None,
            rails_shut_for_tiles: false,
            opening_surface,
            casual_file_drop,
            crumb_link_rect: None,
            pane_header: None,
            drag_invite: None,
            keyboard_held: false,
            keys_answered: Vec::new(),
            verbs_applied: Vec::new(),
            menu_state: crate::menu_bar::MenuState::default(),
            menu_said: None,
            // The host's own menus until the host says otherwise
            // (`set_menu_host`), so a headless window draws the same band on
            // each platform the suite is built for.
            menu_host: crate::menu_bar::MenuHost::Native,
            mark_rect: None,
            mark_menu_drawn: Vec::new(),
            untrust_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == UNTRUST_PROTOCOL)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            reload_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == RELOAD_DATA)
                .and_then(brightfield_keys::VerbEntry::primary_key),
            pending_foot_ask: None,
        };
        app.sync_table_sessions_type_source();
        // The Protocol this window starts on, so its first reload reads as the
        // same Protocol and leaving it as a change.
        app.step_pane.last_protocol_dir = app.step_protocol_dir();
        // What the canvas holds, before the first frame and from the same two
        // documents the arrangement above was derived from.
        app.reconcile_canvas_holds();
        // The two rails' state before the first frame, from the document this
        // window was built over — the same derivation `documents_changed`
        // runs on a later document swap.
        app.apply_rail_defaults();
        app.say_folder_refused();
        app.say_reading_refused();
        app.say_refused(Ask::Now);
        app.say_possible_copies();
        // Say what this document's load found, before its first frame. A
        // diagnostic that waits for the user to go looking is a diagnostic
        // that does not exist.
        app.say_load_diagnostics();
        app
    }

    /// Replace the chart document with `composed`, and say what its load
    /// found.
    ///
    /// **The only sanctioned way to swap the chart document at runtime.**
    /// `ChartDoc::open` alone cannot do it: the document does not own the
    /// banner layer, so a caller reaching past this to open a document
    /// directly inherits the previous spec's banners and publishes none of
    /// its own — the original defect, re-made one level down.
    ///
    /// That is not a hypothetical. `open_home` did exactly that: it emptied
    /// the chart document through `ChartDoc::open` and left the outgoing
    /// spec's `Cannot render …` banner standing on the front door, for a
    /// document nobody had open any more. A chart-document swap that reaches
    /// past this is the same bug again, so the reviewer's question about any
    /// new one is "does it call this".
    pub fn open_chart(&mut self, composed: Composed) {
        // A map drafted over countries it added goes unsaved with the draft.
        if let Err(e) = self.take_back_an_unsaved_choropleth() {
            self.say_choropleth_kept(&e);
        }
        self.charts.doc.open(composed);
        self.charts
            .doc
            .set_catalogue(self.table_sessions.catalogue_arc());
        // A draft is the document's, and goes with the document it replaced.
        self.charts.draft = None;
        self.charts.four_square = None;
        self.charts.four_square_worker.withdraw();
        self.charts.four_square_activity_live = false;
        self.charts.draft_stash = None;
        self.charts.cell_picked = None;
        self.charts.shelf.active_layer = 0;
        self.charts.shelf.layer_strip = None;
        self.reset_status_count_transition();
        self.say_load_diagnostics();
    }

    /// The arrangement the UI reads.
    fn ws(&self) -> &Workspace {
        &self.layout.live().workspace
    }

    /// The arrangement the UI mutates.
    fn ws_mut(&mut self) -> &mut Workspace {
        self.layout.workspace_mut()
    }

    /// Whether the canvas is drawing the asset graph rather than a chart
    /// projection — **the latch, read back**, and not a second derivation.
    ///
    /// It was [`graph_takes_the_canvas`] over this window's documents until the
    /// graph chip existed, and it could not stay that way: the chip puts the
    /// graph on a canvas whose documents include a chart, which is exactly the
    /// case that function answers `false` for. The two are still the same
    /// answer wherever no chip has been clicked, because the private
    /// `reconcile_canvas_holds` initialises the latch from the derived
    /// answer and holds it there — `a_windows_latched_canvas_agrees_with_the_derived_answer`
    /// reads both off one frame on a fresh window of each kind, and
    /// `clicking_the_graph_chip_puts_the_graph_on_the_canvas_and_a_second_click_brings_the_view_back`
    /// clicks the chip and holds the pair apart.
    ///
    /// Everything that follows the graph reads this and therefore follows the
    /// chip: the bare-key grammar feed, the status band's
    /// choice of which document's panes to report, the canvas head's counts,
    /// the window title and the title band's flow toggle. That is the point —
    /// the graph on the canvas is the graph on the canvas however it got there,
    /// and a band that answered the old question would be describing the
    /// document that is not being drawn.
    #[must_use]
    pub fn graph_on_canvas(&self) -> bool {
        matches!(self.canvas_holds, CanvasHolds::Graph)
    }

    /// Whether the Graph canvas filter header is currently visible on screen,
    /// matching the branch in [`Self::draw`] that mounts
    /// [`crate::protocol::draw_graph_filter_header`].
    #[must_use]
    pub(crate) fn graph_filter_header_visible(&self) -> bool {
        !self.front_door_is_live()
            && !self.model.as_deref().is_some_and(ModelDoc::shown)
            && self.empty_protocol.is_none()
            && self.graph_on_canvas()
            && !self.protocol.doc.model.show_sheet()
            && !matches!(
                self.canvas_holds,
                CanvasHolds::Report { .. } | CanvasHolds::Step { .. }
            )
    }

    /// **What the canvas holds** — the latch, read back.
    ///
    /// A test hook, for the reason [`Self::chart_viewport`] is one: proving
    /// that a click on a view row moved the canvas should not have to pay for a
    /// pixel capture per view. It is also what the navigator rail marks a row
    /// against, mirrored onto the document each frame.
    #[must_use]
    pub const fn canvas_holds(&self) -> &CanvasHolds {
        &self.canvas_holds
    }

    /// Bring the latch back into line with the documents.
    ///
    /// Run at the head of each frame and once in the constructor; it is where
    /// [`graph_takes_the_canvas`] reaches the latch. Three cases,
    /// and the third is the one worth naming: a latched view of a node the
    /// current documents no longer have is a view of nothing, so opening a
    /// second file while looking at the first one's grid comes back to the new
    /// table's dashboard rather than to a stale node id.
    ///
    /// What it deliberately does **not** touch is a view of a node that is
    /// still there: that is the reader's choice, and a reconciliation that
    /// reset it every frame would make a click on `grid` last exactly one
    /// frame. **A graph the chip put there is the same kind of choice**, and is
    /// held by the same identity test — against
    /// [`Self::graph_reached_from`], which is the only record of which table
    /// the reader left, because `Graph` names no node and so cannot answer for
    /// itself. Opening a second file therefore comes back to the new table's
    /// dashboard from the graph exactly as it does from a grid.
    fn reconcile_canvas_holds(&mut self) {
        if let CanvasHolds::Report { node } = &self.canvas_holds {
            if self.protocol.doc.model.is_report_node(node) {
                return;
            }
        }
        // Keep a picked step on the canvas across manifest-only opens, reloads,
        // and runs as long as the step still exists; restore its spine pick if
        // a reload rebuilt the model with no selection.
        if let CanvasHolds::Step { step } = &self.canvas_holds {
            if self.protocol.doc.model.knows_step(step) {
                if self.protocol.doc.model.pick().is_none() {
                    let model = &mut self.protocol.doc.model;
                    model.select_step(step.clone());
                    model.keep_choice(false);
                }
                return;
            }
        }
        // A Protocol's panel tiles, or the panel opened from one, hold the
        // canvas by default, while allowing the workflow graph, table grids,
        // steps, and bound reports of the same Protocol to take the canvas on demand.
        if self.tiles.is_some() {
            let model = &self.protocol.doc.model;
            let keep = match &self.canvas_holds {
                CanvasHolds::Graph => model.has_assets() && self.graph_reached_from.is_some(),
                CanvasHolds::View { node, .. } => model.is_viewable(node),
                CanvasHolds::Report { node } => model.is_report_node(node),
                CanvasHolds::Step { step } => model.knows_step(step),
                CanvasHolds::Chart => true,
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } => false,
            };
            if !keep {
                self.graph_reached_from = None;
                self.canvas_holds = CanvasHolds::Chart;
            }
            return;
        }
        // The grid of a table of a Protocol that holds none yet stays where a
        // click put it: its pane says why it lists no rows, and the graph
        // chip is the way back.
        if let CanvasHolds::View { node, .. } = &self.canvas_holds {
            let model = &self.protocol.doc.model;
            if model.table().is_none() && model.is_viewable(node) {
                return;
            }
        }
        // A saved chart or dashboard of a trusted hand-written Protocol clicked
        // before any table is held stays on the latch until `follow_the_canvas`
        // holds its table and opens its file on the next frame.
        if let CanvasHolds::Dashboard { node, table } = &self.canvas_holds {
            let model = &self.protocol.doc.model;
            if self.takes_run_tables() && model.is_chart_node(node) && model.is_viewable(table) {
                return;
            }
        }
        if graph_takes_the_canvas(
            self.protocol.doc.model.has_assets(),
            !self.charts.doc.is_empty(),
        ) {
            self.canvas_holds = CanvasHolds::Graph;
            return;
        }
        let Some(table) = self.protocol.doc.model.table().cloned() else {
            // A chart with no Protocol behind it: the picture is nobody's view.
            self.canvas_holds = CanvasHolds::Chart;
            return;
        };
        let model = &self.protocol.doc.model;
        let previewing = &self.node_preview;
        let draft = self.charts.draft.as_ref();
        let still_there = |holds: &CanvasHolds| match holds {
            CanvasHolds::View { node, .. } => model.is_viewable(node),
            // A draft stays while the chart document holds it, over the table
            // the window holds.
            CanvasHolds::Draft { table } => {
                model.table() == Some(table) && draft.is_some_and(|d| &d.table == table)
            }
            // A chart over a table the window is previewing stays on the
            // canvas, its pane saying so, until the move completes.
            CanvasHolds::Dashboard { node, table } => {
                model.held_chart() == Some(node)
                    || (model.is_chart_node(node) && previewing.pane_of(table).is_some())
            }
            CanvasHolds::Report { node } => model.is_report_node(node),
            CanvasHolds::Step { step } => model.knows_step(step),
            CanvasHolds::Graph | CanvasHolds::Chart => false,
        };
        let held = match &self.canvas_holds {
            CanvasHolds::Graph => self.graph_reached_from.as_ref().is_some_and(still_there),
            holds => still_there(holds),
        };
        if !held {
            self.graph_reached_from = None;
            self.canvas_holds = self.default_table_canvas(table);
        }
    }

    /// What the canvas opens on for `table` when no user choice is held:
    /// `NodeView::Grid` on a raw single-file drop (keeping the generated
    /// auto-chart ready for Chart and Split) and on a table with no chart, and
    /// the table's dashboard otherwise.
    pub(super) fn default_table_canvas(&self, table: AssetId) -> CanvasHolds {
        if self.opens_as_raw_single_file() || self.charts.doc.has_no_charts() {
            CanvasHolds::View {
                node: table,
                view: NodeView::Grid,
            }
        } else {
            opening_canvas(self.protocol.doc.model.held_chart().cloned(), table)
        }
    }

    /// **Both documents have just changed** — bring the latch into line with
    /// them here rather than waiting for the head of the next frame.
    ///
    /// Called at each document swap this window has, and it is not
    /// belt-and-braces over [`MeridianApp::draw`]'s own reconciliation.
    /// `open_start` reads the latch before a frame is drawn, through
    /// [`Self::subject_name`]; so do `open_data_file` and
    /// `open_protocol_path`, both of which re-title through [`Self::title`],
    /// which reads [`Self::graph_on_canvas`]. `open_home` does not: it
    /// empties both documents first, so its own call to [`Self::title`]
    /// returns at the front-door guard before that check ever runs. Without
    /// this the ones that do read it answer for the documents that were open
    /// a moment ago —
    /// `what_open_start_records_is_what_the_opened_document_says` caught
    /// exactly that, recording a crosswalk Protocol under the name
    /// `Brightfield`, and is the pin.
    ///
    /// The invariant it makes true is worth stating in one line, because
    /// `graph_on_canvas` being a latch rests on it: **the latch is reconciled
    /// where the documents change**, and the head of a frame is one such moment
    /// rather than the whole set of them.
    fn sync_table_sessions_type_source(&mut self) {
        if let Some(source) = self.protocol.doc.model.source() {
            self.table_sessions.set_type_source(
                source.type_source.clone(),
                source.extension_directory.clone(),
            );
        }
        let catalogue = self.table_sessions.catalogue_arc();
        self.charts.doc.set_catalogue(catalogue.clone());
        self.charts.column_profiles.set_catalogue(catalogue);
    }

    fn documents_changed(&mut self) {
        self.documents_changed_inner(true, RailUpdate::Defaults);
    }

    /// [`Self::documents_changed`] when reloading the already-open document in
    /// place: refreshes document state and reconciles the canvas latch without
    /// resetting the reader's rails, navigator spine width, or split state.
    pub(super) fn documents_changed_reloading(&mut self) {
        self.documents_changed_inner(true, RailUpdate::Preserve);
    }

    fn documents_changed_inner(&mut self, clear_report_cache: bool, rails: RailUpdate) {
        // The Change section is about a part of the chart that has gone. Its
        // rail is not put back: the ask below is another document's.
        self.charts.change = None;
        self.charts.change_worker.withdraw();
        self.step_sql_read = None;
        self.cte_measure.reset();
        self.step_loss.reset(matches!(rails, RailUpdate::Preserve));
        self.sink_output_dir_cache = None;
        self.model_summary_cache.clear();
        self.operation.clear_kept_schemas();
        self.last_revealed_path = None;
        self.last_copied_uri = None;
        self.versions_hold = false;
        let had_override = self.charts.doc.editor_file_override().is_some();
        let holding_tests_yaml = self.charts.doc.editor_open_path().is_some_and(|p| {
            p.file_name()
                .is_some_and(|n| n == crate::protocol_tests::TESTS_FILENAME)
        });
        if matches!(rails, RailUpdate::Defaults) {
            self.charts.doc.set_editor_file_override(None);
            if (had_override || holding_tests_yaml) && !self.editor_unsaved() {
                self.drop_editor_buffer();
            }
            self.protocol.doc.tests.reset();
        } else if (had_override || holding_tests_yaml) && !self.editor_unsaved() {
            self.charts.doc.set_editor_file_override(None);
            self.drop_editor_buffer();
        }
        // The title band's Name and Location fields are open over the document that was here:
        // what is typed in one names that Protocol, so another document arriving closes them. A
        // reload of the same document, or a move within it, leaves them as they are.
        if matches!(rails, RailUpdate::Defaults) {
            self.place_edit = None;
        }
        self.ribbon_overflow_tab = None;
        // **An outstanding fetch belongs to the document that was on its way
        // in, and this is the moment a different one arrived.** Cleared here
        // rather than at each opener, because a latch cleared at a list of call
        // sites is a hole waiting for the next route: the verifier reached it
        // by clicking the remote card and then taking a local start, and when
        // the abandoned fetch landed the window swapped to a chart the reader
        // had given up on, over a document they had begun reading. The three
        // openers this shell has meet here — `land_start`, `adopt_boot` (which
        // is the file picker, a dropped file and the palette) and `open_home` —
        // so closing it here closes it for the route added next.
        // `a_fetch_the_reader_gave_up_on_does_not_arrive_and_take_the_window`
        // is what walks it.
        //
        // Dropping the `PendingStart` drops its `Fetch`, which drops the
        // channel; the worker's send then fails and the `Fetched` it built is
        // dropped on that thread, taking its temporary directory with it. A
        // landed fetch with no latch is discarded, files and all.
        //
        // `self.remote_files` is deliberately NOT cleared here: `land_start`
        // assigns it immediately before this call, and the engine is reading
        // those files for the life of the document that just arrived.
        self.fetching = None;
        // The format drop-down's record is read again for the document that arrived: a reload or
        // reopen may bring a record changed since it was read.
        self.charts.format_record = None;
        // A Protocol opening on a worker is dropped the same way: its channel goes with it, and
        // the document the worker builds is dropped on that thread. So is one that landed and
        // waits on the close question: the window has moved on from the question it asked.
        self.drop_opening();
        self.drop_landed();
        self.drop_panel_tile_open();
        // The statement form has no scrim, so an opener can be clicked while
        // it stands, and what was typed was read against the old file. The
        // form closes and its reads and counts go with it
        // (`opening_another_document_closes_the_form_and_drops_what_was_typed`
        // in `tests/typed_sql_keep.rs`).
        if matches!(self.overlay, Some(Overlay::Statement(_))) {
            self.overlay = None;
        }
        // Add to dashboard's list names the chart and dashboards of the
        // document it opened over, so it goes with that document.
        if matches!(self.overlay, Some(Overlay::AddToDashboard(_))) {
            self.overlay = None;
        }
        self.drop_destination();
        self.refresh_credentials_protocol_context();
        self.reset_model_run_secrets();
        if matches!(self.overlay, Some(Overlay::ReferenceJoinConfirm(_))) {
            self.overlay = None;
        }
        let active_ref_dir = self.active_reference_protocol_dir();
        self.reference_joins
            .on_document_changed(active_ref_dir.as_deref());
        if clear_report_cache {
            if matches!(self.overlay, Some(Overlay::ExportReportConfirm(_))) {
                self.overlay = None;
            }
            self.report_pdf_to_save = None;
            self.report_export.cancel_all();
        }
        self.invalidate_report_export_cache();
        if let Some(typed) = &mut self.typed {
            typed.stop_all();
        }
        for count in &self.typed_counts {
            count.answer.stop();
        }
        self.typed = None;
        self.typed_in_grid = None;
        self.typed_where_in_grid = None;
        self.typed_counts.clear();
        self.typed_front = None;
        self.charts.doc.take_making_check();
        self.operation.clear_check_state();
        self.charts.doc.take_making_command();
        self.charts.doc.take_making_by_example();
        self.operation.clear_by_example_state();
        self.charts.doc.take_making_operator();
        self.charts.doc.take_making_settings();
        self.operation.clear_operator_state();
        self.operation.clear_patch_state();
        // The places were the document that left; the next frame's
        // `sync_places` opens the arriving one's from its canvas
        // (`opening_another_file_closes_the_places_of_the_one_before`).
        self.places.clear();
        self.protocol.doc.invalidate_rail_graph();
        self.charts.shelf.opened_this_frame = false;
        self.charts.shelf.active_layer = 0;
        self.charts.shelf.layer_strip = None;
        self.teaching = None;
        // A document arriving holds the table it opened as. A preview under
        // way runs on, and lands on nothing.
        self.moved = None;
        self.unreached = None;
        self.save_parked_node = None;
        self.move_refused = None;
        self.dismiss_unsaved_notices();
        self.notifications
            .dismiss(NotificationId::new(node_move::MOVE_BANNER));
        self.dismiss_last_run_banners();
        self.opened_before_run = false;
        self.trust_folder_menu_open = false;
        self.trust_folder_menu_anchor = None;
        self.pending_foot_ask = None;
        self.node_preview.document_changed();
        self.report_view.reset(&self.report_worker);
        if clear_report_cache {
            self.report_worker.clear_cache();
        }
        self.join_workbench
            .reset_for_document_change(clear_report_cache);
        self.charts.doc.ephemeral_grid_condition = None;
        self.reset_status_count_transition();
        self.report_view_revision = self.report_view_revision.wrapping_add(1);
        self.bump_step_values_revision();
        // The explorer's cards, filter and scales were the last document's; the
        // tab is chosen afresh unless the rails are kept as they stood.
        self.explorer
            .document_changed(matches!(rails, RailUpdate::Preserve));
        // The rows a filter kept were the last document's, and so is the
        // connection they were read on.
        self.charts.grid_rows_profiles.forget();
        // How the rail stood before an ask belongs to the document the ask was
        // on: another document's first frame must not put it back.
        self.forget_ask_of_another_document();
        self.table_sessions.drop_all();
        self.sync_table_sessions_type_source();
        self.sync_step_pane_on_documents_changed();
        self.reconcile_canvas_holds();
        // Each new document opens on its own page, full-width until Split is
        // asked for. An in-place reload keeps the reader's split state.
        if matches!(rails, RailUpdate::Defaults) {
            self.run_changes = None;
            self.last_possible_copies = None;
            self.ledger_closed_by_user = false;
            self.ledger_opened_by_user = false;
            self.last_picked_step = None;
            self.step_output_pick = None;
            self.protocol.doc.model.filter_search_focused = false;
            if self.protocol.doc.model.has_active_filter() {
                self.protocol.doc.model.clear_filters();
            }
        }
        if !matches!(rails, RailUpdate::Preserve) {
            self.split_open = false;
            self.split_user_choice = None;
            self.split_focus = crate::node_activity::NodeActivity::Chart;
        }
        // The ledger and inspector rails' collapsed default, and which
        // inspector pane the caret opens on — re-derived here so a document
        // swap through `land_start`, `adopt_boot` or `open_home` gives the
        // rails the same read a fresh construction does. Before this call
        // joined `documents_changed`, `open_home` skipped it: a window that
        // had opened a many-step Protocol and then went Home kept that
        // Protocol's open rail standing over an empty document it has no
        // step to summarise.
        match rails {
            RailUpdate::Defaults => self.apply_rail_defaults(),
            RailUpdate::Within => self.apply_rail_defaults_within(),
            RailUpdate::Preserve => {}
        }
        self.say_folder_refused();
        self.say_reading_refused();
        self.say_refused(Ask::Now);
        self.say_possible_copies();
    }

    /// The pane the window's chrome is reading from, if any.
    ///
    /// One record for the window, because both documents' panes are drawn in
    /// the same frame and two records would mean two panes wearing the focus
    /// ring. Read back by the tests that press the navigator rail's toggle.
    #[must_use]
    pub fn focused_pane(&self) -> Option<PaneKey> {
        self.ws().focus()
    }

    /// The window title: the subject of whatever the canvas holds.
    ///
    /// [`Boot::title`] is the same question answered before the window exists,
    /// and the two agree because both read [`graph_takes_the_canvas`] over the
    /// same documents. `MeridianApp::draw` sends `ViewportCommand::Title` from
    /// this method on frame 1 and whenever the title changes, so a restored
    /// session still sets the OS window title to `Boot::title`'s answer while
    /// `eframe::run_native` keeps `"Brightfield"` for the macOS application
    /// menu. `a_restored_session_is_titled_for_the_surface_it_draws` asserts
    /// both the agreement and the frame-1 `ViewportCommand::Title`.
    ///
    /// **It carries [`UNSAVED_MARK`] after the subject when the chart document
    /// holds an edit its file does not** — a tile's scale switch, shelf edit,
    /// or other recorded edit made since the file was opened. The mark follows
    /// the document, not the canvas: the graph on the canvas is another view of
    /// a window whose chart is still unsaved. The front door has no document to
    /// hold an edit, and going Home replaces the chart document, which clears
    /// it.
    #[must_use]
    pub fn title(&self) -> String {
        let subject = self.subject_title();
        if self.carries_unsaved_mark() {
            format!("{subject} {UNSAVED_MARK}")
        } else {
            subject
        }
    }

    /// Send the OS window [`Self::title`], and remember it as the one sent.
    fn retitle(&mut self, ctx: &egui::Context) {
        let title = self.title();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
        self.sent_title = Some(title);
    }

    /// Re-title the OS window when [`Self::title`] is no longer the title it was last sent.
    fn retitle_if_changed(&mut self, ctx: &egui::Context) {
        if self.sent_title.as_deref() != Some(self.title().as_str()) {
            self.retitle(ctx);
        }
    }

    /// Set the window's appearance preference (`System`, `Light`, or `Dark`).
    #[must_use]
    pub fn with_appearance(mut self, appearance: crate::appearance::Appearance) -> Self {
        self.set_appearance(appearance);
        if appearance == crate::appearance::Appearance::System {
            self.system_override_dirty = false;
        }
        self
    }

    /// Seed the host OS appearance sampled before the window opened, used when
    /// `appearance == System` until the frame input reports `system_theme`.
    #[must_use]
    pub fn with_initial_system_mode(mut self, system_mode: Option<Mode>) -> Self {
        self.initial_system_mode = system_mode;
        self.mode = self
            .appearance
            .resolve(self.observed_system_mode.or(self.initial_system_mode));
        self
    }

    /// Persist Appearance changes made in Preferences to `preferences.json`.
    #[must_use]
    pub fn persisting_appearance(mut self) -> Self {
        self.persist_appearance = true;
        self
    }

    /// Enable or disable the optional ambient vector field behind the Protocol
    /// graph (off by default).
    #[must_use]
    pub fn with_ambient_field(mut self, enabled: bool) -> Self {
        self.set_ambient_field(enabled);
        self
    }

    /// Toggle the optional ambient vector field behind the Protocol graph.
    pub fn set_ambient_field(&mut self, enabled: bool) {
        self.ambient_field = enabled;
        self.protocol.doc.ambient_field = enabled;
    }

    /// Whether the optional ambient vector field behind the Protocol graph is on.
    #[must_use]
    pub const fn ambient_field(&self) -> bool {
        self.ambient_field
    }

    /// Override the OS reduced-motion setting (`None` reads
    /// [`crate::appearance::reduce_motion`]) during window construction.
    #[must_use]
    pub fn with_reduce_motion_override(mut self, reduce_motion: Option<bool>) -> Self {
        self.set_reduce_motion_override(reduce_motion);
        self
    }

    /// Override the OS reduced-motion setting (`None` reads
    /// [`crate::appearance::reduce_motion`]).
    pub fn set_reduce_motion_override(&mut self, reduce_motion: Option<bool>) {
        self.reduce_motion_override = reduce_motion;
        self.protocol.doc.reduce_motion = self.effective_reduce_motion();
    }

    /// Resolved reduced-motion state used by chrome transitions and the
    /// Protocol canvas.
    #[must_use]
    pub fn effective_reduce_motion(&self) -> bool {
        self.reduce_motion_override
            .unwrap_or_else(crate::appearance::reduce_motion)
    }

    /// Resolve the active [`meridian_egui::MotionSettings`] for this frame.
    #[must_use]
    pub fn effective_motion_settings(&self) -> meridian_egui::MotionSettings {
        meridian_egui::MotionSettings {
            reduced_motion: self.effective_reduce_motion(),
        }
    }

    /// Invalidate any in-flight status-band rolling count transition so the
    /// next frame snaps to the active document's exact count.
    pub(super) fn reset_status_count_transition(&mut self) {
        self.status_count_epoch = self.status_count_epoch.wrapping_add(1);
        self.last_status_count_displayed = None;
    }

    /// Pin the Protocol canvas motion clock in seconds for deterministic tests
    /// and side-by-side renders (`None` reads `egui`'s frame clock).
    pub fn set_canvas_motion_time(&mut self, seconds: Option<f64>) {
        self.protocol.doc.motion_time_override = seconds;
    }

    /// Number of moving flow dots painted on the Protocol canvas in the last frame.
    #[must_use]
    pub const fn canvas_flow_dots_drawn(&self) -> usize {
        self.protocol.doc.last_flow_dots_drawn
    }

    /// Number of ambient-field segments painted behind the Protocol canvas in the last frame.
    #[must_use]
    pub const fn canvas_ambient_segments_drawn(&self) -> usize {
        self.protocol.doc.last_ambient_segments_drawn
    }

    /// Whether the Protocol canvas scheduled a follow-up animation frame on the last draw.
    #[must_use]
    pub const fn canvas_motion_requested_repaint(&self) -> bool {
        self.protocol.doc.last_motion_requested_repaint
    }

    /// How many times the Protocol canvas re-encoded its Vello node texture.
    #[must_use]
    pub const fn protocol_canvas_present_count(&self) -> u64 {
        self.protocol.doc.canvas_present_count
    }

    /// Supply a direct OS appearance reader (such as
    /// [`crate::appearance::system_mode`]) queried while `appearance == System`,
    /// so macOS appearance transitions are picked up even when `winit` omitted
    /// `ThemeChanged` across a `Light`/`Dark` override.
    #[must_use]
    pub fn with_system_mode_reader(mut self, reader: impl Fn() -> Option<Mode> + 'static) -> Self {
        self.system_mode_reader = Some(Box::new(reader));
        self
    }

    /// The active appearance preference (`System`, `Light`, or `Dark`).
    #[must_use]
    pub const fn appearance(&self) -> crate::appearance::Appearance {
        self.appearance
    }

    /// The resolved colour mode (`Light` or `Dark`) currently driving the UI.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Change the window's appearance preference at runtime.
    pub fn set_appearance(&mut self, appearance: crate::appearance::Appearance) {
        if appearance != crate::appearance::Appearance::System {
            self.system_override_dirty = true;
        }
        self.appearance = appearance;
        self.mode = self
            .appearance
            .resolve(self.observed_system_mode.or(self.initial_system_mode));
    }

    /// Change the window's appearance preference from an interactive control
    /// with access to `ctx`, refreshing the live OS appearance when switching
    /// to [`crate::appearance::Appearance::System`] and updating the native
    /// window theme via `ViewportCommand::SetTheme`.
    pub(super) fn switch_appearance(
        &mut self,
        ctx: &egui::Context,
        choice: crate::appearance::Appearance,
    ) {
        if choice == crate::appearance::Appearance::System {
            if let Some(fresh) = self.system_mode_reader.as_ref().and_then(|read| read()) {
                self.observed_system_mode = Some(fresh);
                let ctx_matches = ctx
                    .system_theme()
                    .map(crate::appearance::mode_from_egui_theme)
                    == Some(fresh);
                self.system_override_dirty = !ctx_matches;
                self.last_ctx_system_theme = Some(ctx.system_theme());
            } else {
                if let Some(theme) = ctx.system_theme() {
                    self.observed_system_mode =
                        Some(crate::appearance::mode_from_egui_theme(theme));
                }
                self.system_override_dirty = false;
                self.last_ctx_system_theme = None;
            }
        }
        self.set_appearance(choice);
        let viewport_theme = choice.viewport_theme();
        if self.sent_viewport_theme != Some(viewport_theme) {
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(viewport_theme));
            self.sent_viewport_theme = Some(viewport_theme);
        }
    }

    /// Synchronise `self.mode`, egui's styles, front-door thumbnails, and the
    /// native window theme with `self.appearance` and the host OS appearance.
    pub(super) fn sync_theme(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.appearance == crate::appearance::Appearance::System {
            let current = ctx.system_theme();
            let ctx_changed = self.last_ctx_system_theme != Some(current);
            self.last_ctx_system_theme = Some(current);
            if ctx_changed {
                if let Some(theme) = current {
                    self.observed_system_mode =
                        Some(crate::appearance::mode_from_egui_theme(theme));
                    self.system_override_dirty = false;
                }
            } else if self.system_override_dirty {
                if let Some(fresh) = self.system_mode_reader.as_ref().and_then(|read| read()) {
                    self.observed_system_mode = Some(fresh);
                    if current.map(crate::appearance::mode_from_egui_theme) == Some(fresh) {
                        self.system_override_dirty = false;
                    }
                }
            }
        }
        let resolved = self
            .appearance
            .resolve(self.observed_system_mode.or(self.initial_system_mode));
        if !self.fonts_installed {
            crate::apply_theme_without_unaligned_marker(&ctx, resolved);
            self.fonts_installed = true;
            ui.set_style(ctx.global_style());
            self.mode = resolved;
            self.applied_mode = Some(resolved);
        } else if self.applied_mode != Some(resolved) {
            crate::apply_mode_without_unaligned_marker(&ctx, resolved);
            ui.set_style(ctx.global_style());
            self.mode = resolved;
            self.door_thumbs.clear();
            self.door_thumbs_mode = None;
            self.applied_mode = Some(resolved);
            ctx.request_repaint();
        }
        let desired_viewport_theme = self.appearance.viewport_theme();
        if self.sent_viewport_theme != Some(desired_viewport_theme) {
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(desired_viewport_theme));
            self.sent_viewport_theme = Some(desired_viewport_theme);
        }
        let motion = self.effective_motion_settings();
        if self.last_motion_settings.is_some_and(|prev| prev != motion) {
            self.reset_status_count_transition();
        }
        self.last_motion_settings = Some(motion);
        meridian_egui::set_motion_settings(&ctx, motion);
        // After the theme above, whose styles carry the design system's usual time.
        if crate::apply_animation_time(&ctx, motion.reduced_motion) {
            ui.set_style(ctx.global_style());
        }
    }

    /// Whether this window's title carries [`UNSAVED_MARK`]: the chart document
    /// holds an edit its file does not, and the window is not on the front
    /// door, which has no document to hold one. The one definition of *unsaved*
    /// the title and the close request share, so a window that asks before it
    /// closes is exactly a window that says it has something to lose.
    #[must_use]
    pub fn carries_unsaved_mark(&self) -> bool {
        self.has_unsaved_work() && !self.front_door_is_live()
    }

    /// Whether this window holds work no file does: the chart document's
    /// ([`ChartDoc::has_unsaved_work`]), or a YAML editor buffer that differs
    /// from its file. What the title marks, Cmd+S saves and the close question
    /// asks about.
    #[must_use]
    pub fn has_unsaved_work(&self) -> bool {
        self.charts.doc.has_unsaved_work()
            || self.editor_unsaved()
            || self.model_draft_unsaved()
            || self.has_dirty_step_sql()
    }

    /// [`Self::title`] without the unsaved mark: the name of the subject, for
    /// the places that say what the window holds rather than what state it is
    /// in — the last crumb of a chart's pane header.
    fn subject_title(&self) -> String {
        // The front door replaces the regions, so it has no document subject
        // to name — and the top bar draws this unconditionally. Reaching the
        // door from a graph would otherwise show "Protocol · " (the emptied
        // graph's blank name) in the visible chrome for the whole visit. A
        // cold-boot door is already this string (an empty `ChartDoc` titles
        // "Brightfield"), so this fixes the reached-from-a-graph case.
        if self.front_door_is_live() {
            return "Brightfield".to_string();
        }
        if matches!(self.canvas_holds, CanvasHolds::Chart) && self.tiles.is_some() {
            // The Protocol, and the panel open from its tile when one is: the
            // crumbs of the open panel's pane header, joined.
            return self.crumb_line().join(" \u{203a} ");
        }
        // A Protocol of the analyst's own files, a folder's model or a Protocol New Protocol made
        // is named as the title band's Name field names it: its folder. The chart document's
        // title would name the data file the grid reads, which for a one-source Protocol is a copy
        // in its `.grid` folder, and that is not what the analyst opened or named.
        if let Some(dir) = self.open_protocol_dir() {
            return display_name(&dir);
        }
        if self.graph_on_canvas() {
            format!("Protocol · {}", self.protocol.doc.model.protocol)
        } else if !self.protocol.doc.model.protocol.is_empty() && self.page_leads_with_a_claim() {
            // The dashboard's own title is the claim its pane leads with, so the window is named
            // for the Protocol and the claim is said once.
            self.protocol.doc.model.protocol.clone()
        } else {
            self.charts.doc.title().to_string()
        }
    }

    /// The content box the chart pane was handed by the last frame this window
    /// drew, or `None` if it has not drawn one.
    #[must_use]
    pub fn chart_viewport(&self) -> Option<egui::Rect> {
        self.charts.doc.viewport
    }

    /// What the inspector currently says is selected — the focused pane's
    /// [`Subject`], recomputed each frame from [`Workspace::focus`]
    /// immediately before the dock draws. `None` before anything in the
    /// charts view has been focused, or once focus is cleared — never a
    /// stale previous answer. A test hook, for the reason
    /// [`Self::chart_viewport`] is one: proving the inspector tracks selection
    /// should not have to pay for a pixel capture per pane.
    #[must_use]
    pub fn inspector_selection(&self) -> Option<Subject> {
        self.charts.inspector_selection.get()
    }

    /// Move focus to `key` — the same effect the
    /// click-anywhere-in-a-pane rule in `PaneChrome::pane_ui` has, without
    /// simulating a pointer event. Returns whether the move was accepted
    /// (see [`Workspace::set_focus`]). A test hook, for the reason
    /// [`Self::inspector_selection`] is one.
    pub fn focus_pane(&mut self, key: PaneKey) -> bool {
        self.ws_mut().set_focus(key)
    }

    /// Drop the window's focus record, as if the focused pane had just closed.
    /// The other half of [`Self::focus_pane`] — proving the inspector reverts
    /// to its empty-selection state rather than holding a stale one.
    pub fn clear_focus(&mut self) {
        self.ws_mut().clear_focus();
    }

    /// What the item actually occupying `key` in the *live* item map declares
    /// about itself — as opposed to `chart_registry()`'s declared shape,
    /// which `chart_contract.rs` already covers and which `assemble` swaps
    /// one entry away from at boot. A test hook: this is how a test tells
    /// `InspectorPane` from the registry's dormant `ControlsPane` without a
    /// pixel capture — their titles differ ("Inspector" vs "Controls").
    #[must_use]
    pub fn chart_pane_title(&self, key: PaneKey) -> Option<String> {
        self.charts
            .items
            .get(&key)
            .map(|item| item.describe(&self.charts.doc).title)
    }

    /// The toolbar `key`'s live item declares right now — the other half of
    /// [`Self::chart_pane_title`], and for the same reason: a pane's
    /// declared toolbar (e.g. the editor's `save-spec`, once a file is open)
    /// only exists after `describe` has run against a document that has
    /// actually drawn a frame, so a test that wants it has to ask the live
    /// app rather than `chart_registry()`'s freshly constructed, never-drawn
    /// items.
    #[must_use]
    pub fn chart_pane_toolbar(&self, key: PaneKey) -> Vec<ToolbarEntry> {
        self.charts
            .items
            .get(&key)
            .map(|item| item.describe(&self.charts.doc).toolbar)
            .unwrap_or_default()
    }

    /// The status lines `key`'s live item raises right now — the other half
    /// of [`Self::chart_pane_toolbar`], and for the same reason: a status
    /// entry a pane raises from state it holds after a drawn frame (the
    /// editor's `editor-warning`, once a switch has abandoned a buffer)
    /// exists once `describe` has run against that state, so a test that
    /// wants it has to ask the live app rather than `chart_registry()`'s
    /// freshly constructed items, which no frame has drawn.
    #[must_use]
    pub fn chart_pane_status(&self, key: PaneKey) -> Vec<StatusEntry> {
        self.charts
            .items
            .get(&key)
            .map(|item| item.describe(&self.charts.doc).status)
            .unwrap_or_default()
    }

    /// One pane's own [`Subject`] title, whichever document owns it.
    ///
    /// The words a region's selector strip offers its panes under come from
    /// here rather than from a second table beside the arrangement, for the
    /// reason [`chrome::pane_frame`] takes its header from the subject: a
    /// strip and a pane header saying different things about one pane is the
    /// drift the workbench exists to end.
    fn pane_title_of(&self, item: ItemId) -> String {
        if item == arrangement::INSPECTOR {
            return crate::window::explorer_rail::DETAILS_TAB.to_string();
        }
        let key = PaneKey::new(item);
        if let Some(pane) = self.protocol.items.get(&key) {
            return pane.subject(&self.protocol.doc).title;
        }
        if let Some(pane) = self.charts.items.get(&key) {
            return pane.subject(&self.charts.doc).title;
        }
        item.to_string()
    }

    /// [`Self::pane_title_of`] over a region's declared panes, in declaration
    /// order.
    fn pane_titles(&self, items: &[ItemId]) -> Vec<String> {
        items.iter().map(|item| self.pane_title_of(*item)).collect()
    }

    /// **The console's latest entry**: the one line its strip carries at its
    /// trailing end while it is open, read through
    /// [`crate::protocol::ProtocolModel::latest_log_entry`].
    ///
    /// While a run is streaming step completions, this is the newest finished
    /// step's line. Once the run lands, it returns to the run's state (or, for
    /// a run that wrote no record, the log's last line). Put away, the console
    /// draws nothing, and the status band's run status says how the run went.
    #[must_use]
    pub fn latest_log_entry(&self) -> Option<String> {
        self.protocol.doc.model.latest_log_entry()
    }

    /// The rect region `id` was drawn at in the last frame this window drew,
    /// or `None` on a frame it did not draw.
    ///
    /// The *drawn* rect, which is the whole point: a resizable panel reports
    /// its content's extent rather than its declared one unless the content
    /// claims the space, and it persists the narrower number across frames.
    /// A test comparing a declared constant with itself cannot see that, and
    /// `the_drawn_regions_match_the_declared_arrangement` reads this instead.
    #[must_use]
    pub fn region_rect(&self, id: RegionId) -> Option<egui::Rect> {
        self.regions
            .iter()
            .find(|(r, _)| *r == id)
            .map(|(_, rect)| *rect)
    }

    /// Every region the last frame drew, in draw order.
    #[must_use]
    pub fn drawn_regions(&self) -> &[(RegionId, egui::Rect)] {
        &self.regions
    }

    /// Where each of the composed dashboard's plots landed **on the screen**,
    /// in the order the composition placed them.
    ///
    /// The plot rects the composition produced, placed at the page's origin,
    /// so a caller can ask where a plot was drawn without repeating the page
    /// arithmetic. Empty on a frame that presented no raster.
    ///
    /// Each plot is placed through [`crate::app::plot_window_rect`], which is
    /// the one expression the chrome drawn on a plot is placed by as well. A
    /// *pointer* is placed by [`crate::app::page_offset`] instead, which is a
    /// rect test against the hero pane and can answer that there is no page
    /// there at all. A skipped plot is a zero-sized rect.
    #[must_use]
    pub fn composed_plot_rects(&self) -> Vec<egui::Rect> {
        let Some(page) = self.charts.doc.raster_rect else {
            return Vec::new();
        };
        self.charts
            .doc
            .composed
            .plots
            .iter()
            .map(|plot| self.charts.doc.plot_window_rect_at(page, plot))
            .collect()
    }

    /// **The rows the navigator rail's Protocol pane drew in the last frame**,
    /// in draw order — the captions, the spine and the columns.
    ///
    /// Empty on a frame the pane drew its empty state, and on a frame the front
    /// door replaced the rails. Read off the frame rather than re-derived, for
    /// the reason [`Self::region_rect`] is: a test that asked
    /// [`crate::protocol::ProtocolModel::spine`] again would be comparing the
    /// derivation with itself and would stay green through a pane that drew
    /// none of it.
    #[must_use]
    pub fn spine_rows(&self) -> &[crate::protocol::SpineRowDrawn] {
        &self.protocol.doc.spine_drawn
    }

    /// Where the spine head's New chart chip was drawn on the last frame,
    /// when it was: only while `new-chart` can act and the head row has room.
    #[must_use]
    pub fn new_chart_chip(&self) -> Option<egui::Rect> {
        self.protocol.doc.new_chart_chip
    }

    /// Where a plain list's menu button was drawn on the last frame, when the
    /// Protocol is short enough to list plainly.
    #[must_use]
    pub fn list_menu(&self) -> Option<egui::Rect> {
        self.protocol.doc.list_menu
    }

    /// Where the Spine header's `Compact` fold-reset chip was drawn on the last
    /// frame, when visible.
    #[must_use]
    pub fn compact_chip(&self) -> Option<egui::Rect> {
        self.protocol.doc.compact_chip
    }

    /// Where the Spine header's `Expand all` chip was drawn on the last frame,
    /// when visible.
    #[must_use]
    pub fn expand_all_chip(&self) -> Option<egui::Rect> {
        self.protocol.doc.expand_all_chip
    }

    /// Drawn geometry and controls of the Graph canvas filter header on the
    /// last frame, when drawn.
    #[must_use]
    pub fn graph_filter_bar(&self) -> Option<&crate::protocol::FilterBarDrawn> {
        self.protocol.doc.filter_bar_drawn.as_ref()
    }

    /// Drawn geometry and controls of the compact Spine filter toggle/strip on
    /// the last frame, when drawn.
    #[must_use]
    pub fn spine_filter_bar(&self) -> Option<&crate::protocol::SpineFilterDrawn> {
        self.protocol.doc.spine_filter_drawn.as_ref()
    }

    /// Collapsed plumbing drawer footer rects drawn on the DAG canvas on the
    /// last frame, in screen coordinates.
    #[must_use]
    pub fn canvas_drawers(&self) -> &[crate::protocol::CanvasDrawerDrawn] {
        &self.protocol.doc.canvas_drawers
    }

    /// **The controls the last frame drew, each with the name a stranger
    /// reads for it** — in its label, or in its hover text, as
    /// [`chrome::NamedControl::by`] says.
    ///
    /// Assembled at the end of the frame out of the records the drawing
    /// already returns — the top bar's, each rail strip's, the spine's rows
    /// and its graph chip, the graph's view chips, the grid pane's switches,
    /// the chart pane's toolbar and tile switches, and the status rail's
    /// dismissable lines — rather than kept in a registry any drawing code
    /// could push into, so each entry's name is the value its control was
    /// drawn with. Each of those records is cleared or rebuilt by the window
    /// on every frame before it draws, so the list is that frame's and holds
    /// nothing a frame before it drew.
    /// `every_control_on_the_housing_baseline_carries_a_name` holds the list
    /// against the widgets egui itself registered as sensing a click, both
    /// ways: a control drawn without an entry is caught, and so is an entry
    /// no control was drawn under.
    #[must_use]
    pub fn named_controls(&self) -> &[chrome::NamedControl] {
        &self.controls
    }

    /// The content box the Protocol pane was handed by the last frame this
    /// window drew, or `None` if it has not drawn one — what the first caption
    /// row's clearance is measured from.
    #[must_use]
    pub const fn spine_body(&self) -> Option<egui::Rect> {
        self.protocol.doc.spine_body
    }

    /// The rect the empty state of `pane` drew its resolving button at, in the
    /// last frame this window drew.
    ///
    /// `None` for a pane that is not empty, or whose empty state offers no
    /// action. This is how the test that a front door is *reachable* aims its
    /// click — and the empty state is drawn by the chrome, not by the pane, so
    /// no `Item` can record it.
    #[must_use]
    pub fn affordance_rect(&self, pane: PaneKey) -> Option<egui::Rect> {
        self.affordances
            .iter()
            .find(|(k, _)| *k == pane)
            .map(|(_, r)| *r)
    }

    /// Whether the last frame asked for the file dialog, by the door's Open, Cmd+O or the
    /// palette — the test hook that proves the control is wired without opening a dialog on
    /// anyone's desktop.
    #[must_use]
    pub fn pick_requested(&self) -> bool {
        self.pick_requested || self.picker_asked
    }

    /// How many frames have asked for the file dialog since this window was made, by Cmd+O, the
    /// palette or the door's Open: [`Self::pick_requested`] for an ask some frames back.
    #[must_use]
    pub fn picker_asks(&self) -> usize {
        self.picker_asks
    }

    /// Permit this app to raise operating-system dialogs — the live window's
    /// declaration that there is a person in front of it.
    ///
    /// `main` is the only caller, and the default is off for the reason the
    /// `dialogs_allowed` field records: the capture tiers and the pixel tier
    /// drive the same frames with no window and no user, and a modal raised
    /// there blocks until something kills the process.
    #[must_use]
    pub fn allowing_dialogs(mut self) -> Self {
        self.dialogs_allowed = true;
        self
    }

    /// [`Self::documents_changed`] for a change that is not a newer document: a panel opened from
    /// its Protocol's tiles, the way back to them, or a start whose run failed leaving for the
    /// door. A Protocol opening on a worker was asked for after the document these belong to, so
    /// it is kept and lands over them, as it would have had it opened in the frame that asked.
    fn documents_changed_within(&mut self) {
        let opening = self.opening.take();
        let landed = self.landed.take();
        self.documents_changed_inner(false, RailUpdate::Within);
        self.opening = opening;
        self.landed = landed;
    }

    /// Save each exported file — picture, table rows or Protocol archive — into
    /// `dir` under the name the save dialog would offer, without raising the
    /// dialog: a suite's way to read back what an export verb wrote.
    #[must_use]
    pub fn exporting_files_to(mut self, dir: PathBuf) -> Self {
        self.exports_dir = Some(dir);
        self
    }

    /// Save each exported picture into `dir` under the name the dialog would
    /// offer, without raising the dialog: a suite's way to read back what the
    /// export verb wrote.
    #[must_use]
    pub fn exporting_pictures_to(self, dir: PathBuf) -> Self {
        self.exporting_files_to(dir)
    }

    /// Give this window the program its Run control hands a run to.
    ///
    /// `main` passes [`crate::run::Runner::this_binary`]; a suite passes the
    /// `brightfield-shell` binary cargo built for it. A window given `None`
    /// still draws the control, and taking it raises a banner saying the
    /// window has no runner — see [`Self::run_protocol`].
    #[must_use]
    pub fn running_with(mut self, runner: Option<crate::run::Runner>) -> Self {
        self.runner = runner;
        self
    }

    /// [`Self::running_with`] on a window already built, for a capture, which
    /// builds its own window and hands it to its caller by reference.
    pub fn set_runner(&mut self, runner: Option<crate::run::Runner>) {
        self.runner = runner;
    }

    /// Pre-populate the operation-description cache (for headless test
    /// harnesses that open many windows against the same pinned runner).
    #[must_use]
    pub fn with_descriptions(mut self, descriptions: crate::operation::Descriptions) -> Self {
        self.descriptions = Some(descriptions);
        self
    }

    /// Give this window the store each Save of the chart records a version in.
    ///
    /// `main` passes [`brightfield_protocol::HistoryStore::Arcform`], arcform's
    /// own store; a suite passes a root of its own, so no test writes under the
    /// home directory. A window given `None` records no version and raises no
    /// banner for it: the Save that says so is the one given a store it cannot
    /// open — see [`Self::save_protocol`].
    #[must_use]
    pub fn keeping_history(mut self, history: Option<brightfield_protocol::HistoryStore>) -> Self {
        self.history = history;
        self
    }

    /// [`Self::keeping_history`] for a window already built, which is what a
    /// capture's `prepare` step holds.
    pub fn set_history(&mut self, history: Option<brightfield_protocol::HistoryStore>) {
        self.history = history;
    }

    /// Give the Versions panel a clock and a home folder of its own in place of
    /// the machine's, so `today 14:02` and `~/.arcform/history` read the same on
    /// every run: what a baseline of the panel is drawn under.
    pub fn set_versions_env(&mut self, clock: crate::versions::Clock, home: Option<PathBuf>) {
        self.charts.doc.versions_mut().set_env(clock, home);
    }

    /// Word the last run from `now` in place of the machine's clock, and its day in `now`'s
    /// offset in place of the machine's time zone, so the title band reads the same on every day
    /// and every machine: what a picture of a window holding a run, such as a shipped start's
    /// thumbnail, is drawn under. The clock stands still, so a run recorded after `now`, as one
    /// the picture's own start took is, reads as having finished at `now`.
    pub fn set_run_clock(&mut self, now: chrono::DateTime<chrono::FixedOffset>) {
        self.run_clock = Some(now);
    }

    /// Pin the window's monotonic clock for tests (such as the status band's
    /// teaching-message expiry).
    pub fn set_clock(&mut self, now: std::time::Instant) {
        self.clock = Some(now);
    }

    /// The current monotonic instant: the test clock when pinned, else
    /// [`std::time::Instant::now`].
    fn now(&self) -> std::time::Instant {
        self.clock.unwrap_or_else(std::time::Instant::now)
    }

    /// Folder holding the open Protocol's `arcform.yaml`, including manifests
    /// opened directly offline without panels or a data-file source.
    fn step_values_dir(&self) -> Option<PathBuf> {
        self.held_protocol_dir().or_else(|| {
            self.protocol
                .doc
                .model
                .manifest_dir()
                .map(std::path::Path::to_path_buf)
        })
    }

    /// Bring the Versions panel's listing up to date for a frame in which it is,
    /// or is not, the panel the ledger rail shows.
    ///
    /// The file listed is the panel open from its tile when one is, since that
    /// is the file a Save writes ([`Self::save_panel_tile`]), the draft's
    /// target or the saved chart/dashboard's own file when one holds the
    /// canvas, and otherwise Brightfield's own chart file beside the Protocol.
    pub(super) fn sync_versions(&mut self, shown: bool) {
        let tile = self.open_tile_path().zip(
            self.tiles
                .as_ref()
                .and_then(PanelTiles::panels)
                .map(|panels| panels.dir.clone()),
        );
        let folder = self.held_protocol_dir();
        let asked = self.charts.doc.versions().protocol_asked();
        let own = self
            .history
            .clone()
            .zip(folder)
            .map(|(store, dir)| crate::versions::Source::protocol(store, dir));
        let source = self.history.as_ref().and_then(|store| {
            if let Some((file, dir)) = tile {
                return Some(crate::versions::Source {
                    store: store.clone(),
                    file,
                    older: None,
                    dir,
                });
            }
            let protocol = self.protocol.doc.model.source()?;
            if self.charts.draft.is_some() {
                let file = self.draft_target()?;
                return Some(crate::versions::Source {
                    store: store.clone(),
                    file,
                    older: None,
                    dir: protocol.dir.clone(),
                });
            }
            if let Some(file) = self.saved_chart_file() {
                return Some(crate::versions::Source {
                    store: store.clone(),
                    file,
                    older: None,
                    dir: protocol.dir.clone(),
                });
            }
            Some(crate::versions::Source {
                store: store.clone(),
                file: protocol.chart_file(),
                older: Some(protocol.older_chart_file()).filter(|file| file.is_file()),
                dir: protocol.dir.clone(),
            })
        });
        let both = own.is_some() && source.is_some();
        // The Protocol's own when they are asked for, or no chart has any to list.
        let source = if asked {
            own.or(source)
        } else {
            source.or(own)
        };
        // The chart's edits are no change to the Protocol, whose removed steps are.
        let of_protocol = source
            .as_ref()
            .is_some_and(crate::versions::Source::is_protocol);
        let tiles = self.charts.doc.tile_names();
        let tile_of = |plot: &str| {
            tiles
                .iter()
                .find(|(path, _)| path == plot)
                .map_or_else(|| plot.to_string(), |(_, name)| name.clone())
        };
        let target = source.as_ref().map(|s| s.file.clone());
        let mut versions = std::mem::take(self.charts.doc.versions_mut());
        versions.set_removed(self.charts.doc.removal_lines());
        versions.set_both(both);
        versions.sync(
            source,
            shown,
            &tile_of,
            if of_protocol {
                &[]
            } else {
                self.charts.doc.unsaved_edits()
            },
            self.charts.doc.stepped_back_to().filter(|_| !of_protocol),
            || {
                target
                    .as_deref()
                    .map_or_else(Vec::new, |file| self.charts.doc.unsaved_changes(file))
            },
        );
        *self.charts.doc.versions_mut() = versions;
    }

    /// The protocol view's interaction model, read-only.
    ///
    /// The window is the only thing that feeds it keys, and it feeds it keys
    /// only while the graph holds the canvas — so this is how a test asks
    /// whether a keystroke reached the DAG, which is the half of that gate that
    /// cannot be seen from outside.
    #[must_use]
    pub fn protocol_model(&self) -> &ProtocolModel {
        &self.protocol.doc.model
    }

    /// The protocol model, mutably — for tests and embedders adjusting fold or
    /// filter state between frames.
    pub fn protocol_model_mut(&mut self) -> &mut ProtocolModel {
        &mut self.protocol.doc.model
    }

    /// The chart document, read-only — what a test asks whether the front
    /// door's second click actually filled.
    #[must_use]
    pub fn chart_doc(&self) -> &ChartDoc {
        &self.charts.doc
    }

    /// The protocol document, read-only. The twin of [`Self::chart_doc`].
    #[must_use]
    pub fn protocol_doc(&self) -> &ProtocolDoc {
        &self.protocol.doc
    }

    /// The protocol document, mutably, for tests driving in-place reloads
    /// (`ProtocolDoc::open_for_reload`) between frames.
    pub fn protocol_doc_mut(&mut self) -> &mut ProtocolDoc {
        &mut self.protocol.doc
    }

    /// The chart document, mutably — the seam an embedder (or a test)
    /// reaches the document's own state through between frames: its activity
    /// log, its file watcher, a param. Never handed to an [`Item`] — the
    /// no-document-handle rule is about panes, and this is not one.
    ///
    /// [`Item`]: brightfield_workbench::Item
    pub fn chart_doc_mut(&mut self) -> &mut ChartDoc {
        &mut self.charts.doc
    }

    // -----------------------------------------------------------------------
    // The layout file
    // -----------------------------------------------------------------------

    /// The live layout: the arrangement, the window geometry, and what is open.
    #[must_use]
    pub fn layout(&self) -> &SavedLayout {
        self.layout.live()
    }

    /// Record the window's current size and position into the live layout.
    ///
    /// Called by the **host** and not from [`Self::draw`], so the headless
    /// tiers cannot accidentally write a test harness's screen rect into a
    /// layout: a headless context reports no viewport rect at all, and the
    /// fallback below would take the whole screen for the window.
    ///
    /// `inner_rect`/`outer_rect` are `Option` and are `None` on some platforms,
    /// so neither is unwrapped. A position that cannot be read simply is not
    /// recorded, which the layout file already permits.
    pub fn observe_window(&mut self, ctx: &egui::Context) {
        let (inner, outer, viewport_rect) = ctx.input(|i| {
            (
                i.viewport().inner_rect,
                i.viewport().outer_rect,
                i.viewport_rect(),
            )
        });
        let size = inner.map_or(viewport_rect, |r| r).size();
        self.layout.live_mut().window = WindowGeometry {
            size: [size.x, size.y],
            position: outer.map(|r| [r.min.x, r.min.y]),
        };
    }

    /// Tick the layout's debounced save at `now_ms`, writing to `path` when
    /// the layout has been changed and still long enough.
    ///
    /// Returns the write's result when one was attempted. Never a hard
    /// failure: a failed write leaves the tracker dirty so the next tick, or
    /// the exit flush, retries it.
    pub fn poll_layout(
        &mut self,
        now_ms: u64,
        path: &std::path::Path,
    ) -> Option<Result<(), String>> {
        self.layout.poll(now_ms, path)
    }

    /// Whether a debounced save is counting down.
    ///
    /// The host has to ask, because eframe paints on input rather than
    /// continuously: without a [`request_repaint_after`](egui::Context::request_repaint_after)
    /// while this is true, a user who drags a splitter and then leaves the
    /// window alone generates no further frames, the countdown never fires,
    /// and the change survives only as far as the exit flush.
    #[must_use]
    pub fn layout_armed(&self) -> bool {
        self.layout.is_armed()
    }

    /// Write the layout now if it has changed, debounce or not — the quit path.
    pub fn flush_layout(&mut self, path: &std::path::Path) -> Option<Result<(), String>> {
        self.layout.flush(path)
    }

    /// The persistent banner layer, read-only — what a test holds the
    /// replace-not-stack contract against.
    #[must_use]
    pub fn notifications(&self) -> &NotificationLayer {
        &self.notifications
    }

    /// Dismiss the chart-fault banner, as clicking its × does.
    ///
    /// Exists so the dismissal can be driven from outside a real pointer: the ×
    /// is handled inside the notification layer's own draw, and a banner that
    /// comes straight back is indistinguishable from one that was never
    /// dismissed unless a test can perform the gesture. Returns whether a
    /// banner was showing to dismiss.
    pub fn dismiss_chart_fault(&mut self) -> bool {
        self.notifications
            .dismiss(NotificationId::new("chart-interaction-fault"))
    }

    /// Dismiss the notification identified by `id`, as clicking its × does.
    pub fn dismiss_notification(&mut self, id: NotificationId) -> bool {
        self.notifications.dismiss(id)
    }

    /// The transient toast layer, read-only.
    #[must_use]
    pub fn toasts(&self) -> &ToastLayer {
        &self.toasts
    }

    /// The list [`Self::named_controls`] reads, from this frame's records:
    /// `top_bar` is the title band's, handed in because the band's record is
    /// a local of [`Self::draw`] rather than a field.
    ///
    /// Each record is read on each frame, the front door's included: the
    /// grid pane's switches and the chart pane's list are cleared at the top
    /// of [`Self::draw`] by [`ChartDoc::begin_controls_frame`], so a frame
    /// that drew neither pane reads no entry left from one that did.
    fn name_controls(&self, top_bar: Vec<chrome::NamedControl>) -> Vec<chrome::NamedControl> {
        let mut controls = top_bar;
        for (_, strip) in &self.strips {
            controls.extend(strip.controls.iter().cloned());
        }
        // An open place's tab senses a click on its whole cell, the close
        // control inside it included, so the cell is named by the place.
        for place in &self.protocol.doc.places_drawn {
            controls.push(chrome::NamedControl::labelled(place.rect, &place.label));
        }
        for mark in self
            .protocol
            .doc
            .thin_marks
            .iter()
            .filter(|m| m.visible && m.clickable)
        {
            controls.push(chrome::NamedControl::hovered(mark.rect, &mark.tooltip));
        }
        if let Some(badge) = &self.quarantine_badge {
            if badge.rect.is_positive() {
                controls.push(chrome::NamedControl::labelled(badge.rect, &badge.label));
            }
        }
        if let Some(changes) = &self.run_changes_drawn {
            controls.push(chrome::NamedControl::labelled(
                changes.close,
                crate::run_changes::CLOSE_LABEL,
            ));
        }
        for button in self.header_buttons_drawn.iter() {
            if button.rect.is_positive() {
                controls.push(chrome::NamedControl::labelled(button.rect, &button.label));
            }
        }
        for row in &self.protocol.doc.spine_drawn {
            // An interactive spine row senses a click on the whole row; an
            // inert row (`!row.control`) is a readout and registers no click
            // widget of its own, though its fold control and graph chip still
            // do when present.
            if row.control {
                controls.push(chrome::NamedControl::labelled(row.rect, &row.label));
            }
            if let Some(fold) = row.fold_rect {
                controls.push(chrome::NamedControl::labelled(fold, &row.label));
            }
            if let Some(chip) = row.chip {
                controls.push(chrome::NamedControl::hovered(chip.rect, chip.hint));
            }
        }
        if let Some(menu) = self.protocol.doc.list_menu {
            controls.push(chrome::NamedControl::labelled(
                menu,
                crate::protocol::LIST_MENU,
            ));
        }
        if let Some(chip) = self.protocol.doc.compact_chip {
            controls.push(chrome::NamedControl::labelled(
                chip,
                crate::protocol::COMPACT_CHIP,
            ));
        }
        if let Some(chip) = self.protocol.doc.expand_all_chip {
            controls.push(chrome::NamedControl::labelled(
                chip,
                crate::protocol::EXPAND_ALL_CHIP,
            ));
        }
        if let Some(chip) = self.protocol.doc.new_chart_chip {
            controls.push(chrome::NamedControl::labelled(chip, NEW_CHART_LABEL));
        }
        if let Some(bar) = &self.protocol.doc.filter_bar_drawn {
            controls.extend(bar.controls.iter().cloned());
        }
        if let Some(strip) = &self.protocol.doc.spine_filter_drawn {
            controls.extend(strip.controls.iter().cloned());
        }
        for chip in &self.protocol.doc.canvas_chips {
            controls.push(chrome::NamedControl::labelled(chip.rect, chip.view.label()));
        }
        let headers: Vec<&chrome::HeaderDrawn> = if self.canvas_panes.headers.is_empty() {
            self.pane_header.iter().collect()
        } else {
            self.canvas_panes.headers.iter().collect()
        };
        for header in headers {
            controls.extend(
                header
                    .options
                    .iter()
                    .map(|(label, rect)| chrome::NamedControl::labelled(*rect, label)),
            );
            let link = header.crumb_link.map(|(rect, _)| rect);
            controls.extend(
                header
                    .crumbs
                    .iter()
                    .filter(|(_, rect)| Some(*rect) == link)
                    .map(|(label, rect)| chrome::NamedControl::labelled(*rect, label)),
            );
        }
        let doc = &self.charts.doc;
        // The shelf band's cells sense a click, each named by the channel's
        // word it draws, and the layer strip's `+ Add layer` button when drawn.
        if let Some(strip) = &self.charts.shelf.layer_strip {
            if let Some(add_rect) = strip.add_layer {
                controls.push(chrome::NamedControl::labelled(add_rect, "Add layer"));
            }
        }
        if let Some(band) = &self.charts.shelf.drawn {
            controls.extend(
                band.channels
                    .iter()
                    .zip(&band.cells)
                    .map(|(channel, cell)| chrome::NamedControl::labelled(*cell, channel.word())),
            );
        }
        if let Some(foot) = doc.foot_drawn() {
            if foot.where_rect.is_positive() {
                controls.push(chrome::NamedControl::labelled(
                    foot.where_rect,
                    crate::grid_foot::FootField::Where.word(),
                ));
            }
            if foot.order_rect.is_positive() {
                controls.push(chrome::NamedControl::labelled(
                    foot.order_rect,
                    crate::grid_foot::FootField::OrderBy.word(),
                ));
            }
        }
        if let Some(mini_map) = &self.explorer.mini_map_drawn {
            controls.extend(mini_map.controls.iter().cloned());
        }
        if let Some(explorer) = &self.explorer.drawn {
            controls.extend(explorer.controls.iter().cloned());
        }
        controls.extend(doc.controls.iter().cloned());
        controls.extend(self.report_view.controls().iter().cloned());
        controls.extend(self.rail.controls.iter().cloned());
        controls
    }

    /// The clickable failed-rows quarantine badge (or back link) drawn in the
    /// Grid pane header on the last frame, when one was drawn.
    #[must_use]
    pub fn quarantine_badge_drawn(&self) -> Option<&QuarantineBadgeDrawn> {
        self.quarantine_badge.as_ref()
    }

    /// The visible exploratory `Step back` button drawn in the pane header on
    /// the last frame, when one was drawn.
    #[must_use]
    pub fn step_back_drawn(&self) -> Option<&StepBackDrawn> {
        self.header_buttons_drawn.step_back.as_ref()
    }

    /// The visible `New chart` button drawn in the pane header on the last
    /// frame, when one was drawn.
    #[must_use]
    pub fn new_chart_button_drawn(&self) -> Option<&HeaderButtonDrawn> {
        self.header_buttons_drawn.new_chart.as_ref()
    }

    /// Number of rendered preview pages currently held for the active Report canvas.
    #[must_use]
    pub fn report_page_count(&self) -> usize {
        self.report_view.page_count()
    }

    /// Pixel dimensions `[width, height]` of each rendered Report preview page texture.
    #[must_use]
    pub fn report_page_sizes(&self) -> Vec<[usize; 2]> {
        self.report_view.page_sizes()
    }

    /// Whether the Report preview worker is currently rendering pages in the background.
    #[must_use]
    pub const fn report_preview_loading(&self) -> bool {
        self.report_view.loading()
    }

    /// Whether a background bound-report PDF export or compile job is currently in flight.
    #[must_use]
    pub fn report_export_in_progress(&self) -> bool {
        self.report_export.in_progress()
    }

    /// Generation counter incremented each time a Report preview render lands.
    #[must_use]
    pub const fn report_preview_generation(&self) -> u64 {
        self.report_view.generation()
    }

    /// Deterministic hash over the currently held Report preview page RGBA bytes.
    #[must_use]
    pub fn report_page_pixel_hash(&self) -> u64 {
        self.report_view.pixel_hash()
    }

    /// Display title resolved by the last landed Report preview, if ready.
    #[must_use]
    pub fn report_preview_title(&self) -> Option<String> {
        self.report_view.title().map(str::to_string)
    }

    /// Cumulative `(cache_hits, gpu_captures)` of the Report chart PNG cache.
    #[must_use]
    pub fn report_chart_cache_stats(&self) -> (usize, usize) {
        self.report_worker.cache_stats()
    }

    /// What **this window** calls itself — the noun a Protocols row draws, and
    /// the same string [`MeridianApp::title`] builds the window title from,
    /// without its `Protocol · ` prefix.
    fn subject_name(&self) -> String {
        if self.graph_on_canvas() {
            self.protocol.doc.model.protocol.clone()
        } else {
            self.charts.doc.title().to_string()
        }
    }
}

/// Whether the window's persisted tab strip has the steps sheet in front, or
/// `None` when this tree has no such strip.
///
/// [`MeridianApp::assemble`] seeds the model from it before the first frame so
/// a layout saved with the Steps sheet open reopens on it.
fn steps_tab_is_active(tree: &egui_tiles::Tree<PaneKey>) -> Option<bool> {
    let steps = tile_of(tree, PaneKey::new(STEPS))?;
    let tabs_id = tabs_holding(tree, steps)?;
    let Some(Tile::Container(Container::Tabs(tabs))) = tree.tiles.get(tabs_id) else {
        return None;
    };
    Some(tabs.active? == steps)
}

/// `3 occurrences` / `1 occurrence`. A banner that says "1 occurrences" is a
/// banner the reader trusts a shade less than the one before it.
fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The sentence the command named `longname` declares for `need`, for a handler
/// that refuses for that need to say. Each pair the window passes is declared
/// (`the_refusals_the_window_says_are_declared`).
fn declared_sentence(longname: &str, need: brightfield_keys::Need) -> String {
    brightfield_keys::sentence(longname, need).unwrap_or_default()
}

/// The verb that reaches the navigator rail and returns from it.
///
/// The registry's longname, said once here rather than spelled at each of the
/// three sites that need it — the boot lookup, the request intercept and the
/// test that presses it.
pub const NAVIGATOR_TOGGLE: &str = "toggle-outline-rail";

/// The verb that cycles the navigator spine between Thin, List, and Graph.
pub const CYCLE_SPINE_WIDTH: &str = "cycle-spine-width";

/// The verb that hides the inspector rail and brings it back.
pub const INSPECTOR_TOGGLE: &str = "toggle-inspector-rail";

/// The console's verb: open it, or put it away.
pub const TOGGLE_CONSOLE: &str = "toggle-console";

/// The verb that shows the grid's stored values in place of its formatted
/// ones, and back.
pub const SHOW_STORED_VALUES: &str = "show-stored-values";

// ---------------------------------------------------------------------------
// Reading the arrangement
// ---------------------------------------------------------------------------

/// The egui id the window registers a region's panel under.
///
/// Derived from the region's own name rather than typed beside it, and that
/// is the point: egui keys a panel's remembered extent by this id, so an id
/// and a region that disagree are two records of one rail. A region renamed
/// in the arrangement while a literal here stayed put is exactly the drift
/// `brightfield_workbench::arrangement` exists to end, and a literal is also
/// how a panel gets drawn for a region the arrangement has never heard of —
/// `every_panel_this_shell_draws_is_addressed_by_a_declared_region` in
/// `tests/region_gate.rs` refuses one.
///
/// `state` names the panel's layout state (`"open"` / `"collapsed"` for other
/// rails, or `"thin"` / `"list"` / `"graph"` for the navigator), deliberately:
/// egui stores a panel's size per id, so giving each width its own id keeps
/// its dragged extent apart from the others.
fn panel_id(region: &Region, state: &str) -> egui::Id {
    egui::Id::new(format!("bf-{}-{state}", region.id))
}

/// The extent a band was declared at.
///
/// # Panics
///
/// If the region is not a band. A region the draw path lays out as a fixed
/// band while the arrangement calls it something else is a structural mistake,
/// and honouring it silently is how the two answers drift apart.
fn band_extent(region: &Region) -> f32 {
    match region.extent {
        arrangement::Extent::Band(size) => size,
        other => panic!("{} is drawn as a band but declared {other:?}", region.id),
    }
}

/// The canvas's declared projections and the graph behind them.
///
/// # Panics
///
/// If the region is not the canvas — as [`band_extent`].
fn canvas_occupants(region: &Region) -> (&'static [Projection], ItemId) {
    match region.occupant {
        Occupant::Canvas { projections, graph } => (projections, graph),
        other => panic!(
            "{} is drawn as the canvas but declared {other:?}",
            region.id
        ),
    }
}

// ---------------------------------------------------------------------------
// Unit tests — the notification wiring, which only this module can drive
// through its private entry points.
// ---------------------------------------------------------------------------

mod apply;
mod asset_gate;
mod boot;
mod canvas_panes;
mod change_host;
mod chart_choice;
mod chart_rename_sheet;
mod closing;
mod column_profiles;
mod command_host;
mod credentials_state;
mod cte_measure;
mod dashboard_add_sheet;
mod dashboard_page;
mod destination;
mod paste_sheet;
mod protocol_versions;
pub use credentials_state::load_production_credentials_vault;
mod downloaded_assets_state;
mod draft_chart;
mod draft_save;
mod explorer_rail;
pub use explorer_rail::{
    RightRailTab, COLUMNS_TAB, DETAILS_TAB, FILTER_READING, MAKING_BODY, NOT_PROFILED_TITLE,
    NO_TABLE_BODY, NO_TABLE_TITLE, STATEMENT_READING, UNRUN_NOTICE, WHOLE_TABLE_NOTICE,
};
mod export;
mod filled;
pub use filled::{filled, Filled, Screen};
mod filter_condition;
mod frame;
mod front_door;
mod grants;
mod grid_pane;
mod join_workbench;
mod keys;
mod marks_sheet;
mod menus;
mod model_pane;
mod node_move;
mod notices;
mod open;
mod operation_host;
mod overlay;
mod panel_tiles;
mod places;
mod preferences;
mod preview_run;
mod protocol_folder;
mod rails;
mod recents;
mod reference_joins;
mod ribbon;
mod run;
mod save;
mod secret_gate;
mod share;
mod shelf_host;
mod sink_edit;
mod situation;
mod sources;
mod start;
mod status;
mod step_loss;
mod step_pane;
mod step_settings_host;
mod title_band;
mod trust;
mod typed;
use apply::{named_list, not_put_back_sentence, readers_sentence};
pub use apply::{
    PUT_BACK_REFUSED, REMOVAL_NOT_PUT_BACK, REMOVE_STEP_REFUSED, SQL_FILE_LEFT_BEHIND,
};
#[cfg(feature = "bench-hooks")]
pub use boot::BenchProtocolBoot;
use boot::{boot_tile_body, opening_canvas};
pub use boot::{
    chart_toolbar_band, chart_window_size, fit_window_to_display, generated_window_size,
    graph_takes_the_canvas, names_a_data_file, protocol_window_size, protocol_window_size_for,
    window_size_on_display, Boot, CanvasHolds, DisplayFit, OpeningSurface,
};
pub(crate) use canvas_panes::canvas_condition_frame;
#[cfg(test)]
pub(crate) use canvas_panes::map_pane_title;
pub use canvas_panes::{
    canvas_pane_rects, rows_beneath_rects, CanvasPane, CanvasPaneRects, CanvasPanes,
    CANVAS_PANE_GAP, EVEN_CANVAS_SPLIT, NO_PROTOCOL_TO_KEEP_BESIDE, SPLIT_NEEDS,
};
pub use chart_choice::WHICH_CHART_NEW;
pub use closing::{
    Leaving, KEPT_WHILE_CLOSING_BANNER, KEPT_WHILE_CLOSING_TITLE, MENU_QUIT_UNROUTED_BANNER,
    MENU_QUIT_UNROUTED_TITLE, WAITING_FOR_RUN_BODY, WAITING_FOR_RUN_TITLE,
};
use column_profiles::PREVIEW_REQUIRES_DATA_FILE;
pub use dashboard_page::InviteDrawn;
pub use destination::RUN_NEEDS_FOLDER;
use export::{
    CachedReportExport, ExportReportConfirmSheet, PictureToSave, ReportExportReadiness,
    ReportExportWorker, ReportPdfToSave, RowsToSave,
};
use front_door::{door_row_dir, EMPTY_CANVAS_WIDTH, NAVIGATOR_NAME};
pub use front_door::{
    row_words, DoorRow, DROP_LINE, NOTHING_UPLOADED, OPEN_A_FILE, PROTOCOLS_EMPTY_BODY,
    PROTOCOLS_EMPTY_TITLE, PROTOCOLS_SECTION, PROTOCOLS_SECTION_EMPTY, TREE_HEADING,
};
use grants::{GrantAsk, GrantThen, ProtocolsFolderThen, ProtocolsPanel};
pub use grants::{
    GRANT_WAITING_BANNER, NEEDS_GRANT_BANNER, NEEDS_GRANT_TITLE, NO_PROTOCOLS_FOLDER_BANNER,
    PROTOCOLS_FOLDER_OUT_OF_REACH_BANNER,
};
use grid_pane::{draw_canvas_grid_pane, read_grid_sort, GridContent, GridPaneFrame};
pub use grid_pane::{
    unheld_grid_headline, HeaderButtonDrawn, HeaderButtonsDrawn, QuarantineBadgeDrawn,
    StepBackDrawn, NEW_CHART_LABEL, RUN_IN_FULL_REFUSED, UNHELD_BEYOND_EDITION, UNHELD_HELD_BACK,
    UNHELD_NEWER_BRIGHTFIELD, UNHELD_NOT_RUN, UNHELD_UNTRUSTED,
};
use keys::{
    clear_selection_egui_key, consume_token, grid_bindings, is_bare_tab, is_keyboard_event,
    navigation_bindings, shelf_entry_key, OverlayKeys,
};
use model_pane::{draw_model_navigator_rail, draw_model_pane, ModelDoc};
pub use node_move::RunTableCopy;
pub use notices::{POSSIBLE_COPIES_BANNER, REFUSED_BANNER, REFUSED_TITLE};
use open::{
    request_paths, AfterOpen, LandedOpen, MadeRead, OneSourceOpenKind, OneSourceRead, OpenRead,
    OpeningProtocol, PendingOpen, ProtocolOpenTelemetry,
};
pub(crate) use open::{spawn_worker, WORKER_STACK_BYTES};
pub use operation_host::{
    KEEPING_ONCE_READ, NO_DUPLICATE_ROWS, OPERATION_STATUS_ID, PICK_AFTER_THE_RUN,
};
use overlay::{
    BrowserOverlay, BrowserTarget, DefaultAppQuestion, NewProtocolPlace, NewProtocolSheet, Overlay,
    WhichProtocolSheet, NEW_PROTOCOL_ROOT,
};
pub use overlay::{DEFAULT_APP_NOT_NOW, KEYS_SHEET_TITLE, WHICH_PROTOCOL_NEW};
use panel_tiles::{agent_protocol_inputs, panel_tiles_of};
use places::{place_move_verb, PlaceEdit};
pub use places::{PlaceField, TitlePlaceRects};
use preferences::protocols_dir_override;
pub use preferences::{DEFAULT_APP_BANNER, MOVE_ALL_BANNER, PREFERENCES_BANNER};
pub use protocol_folder::{
    Move, DOOR_RENAME_UNDER_A_RUN, FINDER_MOVE_NOT_FOLLOWED_TITLE, FOLDER_GONE_BANNER,
    FOLDER_GONE_TITLE, MOVE_PROTOCOL_BANNER, NOT_FOLLOWED_BANNER, OPEN_WRITING,
};
use rails::{
    console_tab_of, draw_inspector_sections, navigator_panel, pane_labels, rail_collapse,
    rail_collapsed, rail_default, rail_frame_at, rail_min, region_panes, InspectorDocs,
    ManifestMark, RailBeforeAsk,
};
use recents::{now_secs, remembered_id};
use ribbon::{ribbon_overflow_menu_ui, ribbon_row_ui, RibbonRowDrawn};
pub use run::edit_waits_for_run;
pub(crate) use run::error_words;
use run::{classify_protocol_run_outcome, fetch_urls_in, PendingRun};
pub use save::BEYOND_EDITION_TITLE;
use share::{archive_file_name, ArchiveToSave};
use shelf_host::ShelfHold;
pub(crate) use shelf_host::{hero_shelf_channels, HERO_PLOT};
pub use situation::{RETYPE_NEEDS_A_COLUMN, RETYPE_NEEDS_A_TABLE};
pub use sources::{
    ADD_SOURCE_REFUSED, ADD_SOURCE_REFUSED_BANNER, DROP_REST_NOT_ADDED_BANNER,
    DROP_REST_NOT_ADDED_TITLE, NEW_PROTOCOL_BANNER, NOT_NAMED_BANNER,
};
use start::{ArchiveJob, PendingLanding, REST_NOT_OPENED_BANNER};
pub use start::{PendingStart, ARCHIVE_NOTICE_TITLE, LINK_NOTICE_TITLE};
use status::TeachingShown;
pub use status::{
    run_status_words, CLOSE_CONSOLE_CONTROL_NAME, CLOSE_CONSOLE_LABEL, COUNT_STATUS_ID,
    GRID_CURSOR_STATUS_ID, GRID_FOOT_STATUS_ID, KEEP_BRUSH_STATUS_ID, KEYS_HINT,
    KEYS_HINT_STATUS_ID, OPEN_CONSOLE_CONTROL_NAME, RUN_STATUS_CONSOLE, RUN_STATUS_ID,
    RUN_STATUS_RUNNING, SELECTED_ROWS_STATUS_ID, SHELF_EDIT_STATUS_ID, SHELF_REFUSAL_STATUS_ID,
    STATUS_LEAD_ID, TEACH_FOR, VERSION_SHOWN_STATUS_ID,
};
pub use step_loss::REPAIR_WAITS;
pub use step_pane::{StepPaneSnapshot, StepPreviewStatus, StepSqlBuffer, MODEL_WRITES_THIS_STEP};
use title_band::{TitleActivity, TopBar};
pub use title_band::{
    ACTIVITY_CONTROL_NAME, CANCEL_DOWNLOAD_LABEL, DOWNLOAD_ACTIVITY_CONTROL_NAME,
    HOME_CONTROL_NAME, MENUS_CONTROL_NAME, NAME_CONTROL_NAME, NOT_RUN_YET, RUN_LABEL,
};
use trust::{draw_inline_restricted_banner, InlineRestrictedResult, RESTRICTED_BANNER};
pub use trust::{Restricted, TrustScope, RESTRICTED_TITLE};
use typed::TypedCount;
pub use typed::{NOT_KEPT_ON_A_JOIN_BODY, NOT_KEPT_READS_REMOVED};

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> MeridianApp {
        MeridianApp::headless(Boot::empty(), Mode::Light)
    }

    /// A handler that refuses for a need its command declares says the
    /// declared sentence, so each pair it asks for has to be declared.
    #[test]
    fn the_refusals_the_window_says_are_declared() {
        use brightfield_keys::{Condition, Need, Selected};
        let mut pairs = vec![
            (crate::protocol::ORGANISE_JOINS, Need::Sources(2)),
            (COPY_CHART_PICTURE, Need::Selected(Selected::Chart)),
            (EXPORT_CHART_PICTURE, Need::Selected(Selected::Chart)),
            (SAVE_ROWS_CSV, Need::Selected(Selected::NodeRows)),
            (SAVE_ROWS_CSV, Need::Condition(Condition::Trusted)),
            (SAVE_ROWS_CSV, Need::Condition(Condition::NodeRun)),
            (SAVE_ROWS_EXCEL, Need::Selected(Selected::NodeRows)),
            (SAVE_ROWS_EXCEL, Need::Condition(Condition::Trusted)),
            (SAVE_ROWS_EXCEL, Need::Condition(Condition::NodeRun)),
            (SAVE_ROWS_EXCEL, Need::Condition(Condition::RowsFitASheet)),
            (
                crate::share_door::Want::Publish.verb(),
                Need::Selected(Selected::Chart),
            ),
            (
                crate::share_door::Want::Schedule.verb(),
                Need::Selected(Selected::NodeRows),
            ),
            (
                crate::share_door::Want::Collaborate.verb(),
                Need::Selected(Selected::Protocol),
            ),
            (
                crate::share_door::Want::Dataset.verb(),
                Need::Selected(Selected::Protocol),
            ),
            (SHARE_PROTOCOL, Need::Selected(Selected::Protocol)),
            (
                EXPORT_REPORT_PDF,
                Need::Condition(Condition::ReportToExport),
            ),
            (
                RUN_PROTOCOL_TESTS,
                Need::Condition(Condition::ProtocolTests),
            ),
            (crate::share_menu::SHARE, Need::Selected(Selected::Protocol)),
            (UNTRUST_PROTOCOL, Need::Condition(Condition::Trusted)),
            (UNTRUST_PROTOCOL, Need::Condition(Condition::ProtocolFolder)),
        ];
        // The model pane's reshape verbs: three act on a join, `add-join`
        // needs at least two materialised tables, and the rest act on a table.
        for verb in crate::model_pane::RESHAPE_VERBS {
            let need = if matches!(verb, "keep-join" | "drop-join" | "change-join-keys") {
                Need::Selected(Selected::ModelJoin)
            } else if verb == "add-join" {
                Need::Condition(Condition::TwoModelTables)
            } else {
                Need::Selected(Selected::ModelTable)
            };
            pairs.push((verb, need));
        }
        for (verb, need) in pairs {
            let said = declared_sentence(verb, need);
            assert!(
                said.ends_with('.') && !said.contains('{'),
                "{verb} declares no sentence for {need:?}: {said:?}"
            );
        }
    }

    /// The id-dedup contract at this shell's real raise site: the same start
    /// failing again replaces its banner; a different start is a different
    /// condition with its own.
    #[test]
    fn a_start_that_refails_replaces_its_banner_instead_of_stacking() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.open_start(&ctx, "no-such-start");
        app.open_start(&ctx, "no-such-start");
        assert_eq!(app.notifications().len(), 1, "one source, one banner");
        app.open_start(&ctx, "also-no-such-start");
        assert_eq!(
            app.notifications().len(),
            2,
            "a different start is a different condition"
        );
    }

    /// A success is a toast (a moment), never a banner (a condition) — and it
    /// clears only its own start's banner.
    #[test]
    fn a_successful_open_toasts_and_clears_only_its_own_banner() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.open_start(&ctx, "no-such-start");
        app.open_start(&ctx, crate::starts::DASHBOARD);
        assert!(!app.chart_doc().is_empty(), "the open did not land");
        assert_eq!(app.toasts().len(), 1, "a confirmation is a toast");
        assert_eq!(
            app.notifications().len(),
            1,
            "the unrelated failure banner is not swept up by someone else's success"
        );
    }

    /// The clicked-card path leaves the document able to re-lay-out.
    ///
    /// Driven through `open_start` rather than [`Boot::start`] because they are
    /// two openers: this one replaces the document in a running window, and it
    /// is the one a person reaches by clicking a card on the front door.
    #[test]
    fn a_start_opened_from_the_door_re_lays_out_into_a_box_it_is_handed() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.open_start(&ctx, crate::starts::DASHBOARD);
        let doc = app.chart_doc();
        let declared = (doc.composed.width, doc.composed.height);
        let half = egui::vec2(declared.0 as f32 / 2.0, declared.1 as f32 / 2.0);

        assert!(
            app.chart_doc_mut().reflow_to(half),
            "the start reports no re-layout for a box half its declared size"
        );
        let doc = app.chart_doc();
        assert_ne!(
            (doc.composed.width, doc.composed.height),
            declared,
            "the start held its declared size in a box half that wide"
        );
    }

    /// A protocol opened over a chart leaves the chart on the canvas.
    ///
    /// Reached by two direct `open_start` calls, not by two clicks: no
    /// shipped control opens a second document into a window already holding
    /// one — `Boot::open` takes exactly one spec, and every `Request::Open` a
    /// person can raise is gated behind the receiving document being empty
    /// first. This pins the order that used to trap the code handling that
    /// state regardless: `open_start` records the view its start fills, its
    /// `Opened::Protocol` arm leaves the chart document alone, and the frame
    /// then read `_ => view` for a window holding both — so the canvas went
    /// to the graph and stayed there. Nothing on the window moves it back.
    /// Measured before this test existed: a 12-point grid of clicks over the
    /// whole window, re-settling after each, found no control that returns
    /// the canvas to the chart, and the only exit was Home, which discards
    /// both documents.
    ///
    /// Asserted off a drawn frame rather than off `active()`: the chart pane
    /// records the box it was handed *before* it looks for a texture and it
    /// draws nowhere but the canvas, so a recorded box is the screen saying
    /// which document the canvas went to. This window has drawn no frame
    /// before the assertion, so there is no stale box for it to read.
    ///
    /// **What this used to also hold, and no longer can.** It clicked the head
    /// band's `Grid` segment and read the projection back, because a canvas
    /// that draws the chart and answers no pointer is the same dead end with a
    /// picture of the way out. The canvas declares one projection now and the
    /// band draws no toggle, so there is no such control to press and that
    /// half is lost rather than moved — saying so is better than a comment
    /// claiming a guard this cannot give.
    #[test]
    fn a_protocol_opened_over_a_chart_leaves_the_chart_on_the_canvas() {
        let mut app = app();
        let ctx = egui::Context::default();
        app.open_start(&ctx, crate::starts::DASHBOARD);
        app.open_start(&ctx, crate::starts::CROSSWALK);
        assert!(
            !app.chart_doc().is_empty(),
            "opening the protocol emptied the chart document, so this window \
             never reached the state under test"
        );
        assert!(
            app.protocol_doc().model.has_assets(),
            "the protocol start built no assets, so this window never reached \
             the state under test"
        );

        let (w, h) = chart_window_size(&app.chart_doc().composed);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w, h),
            )),
            ..Default::default()
        };
        // Three frames, for the reason `tests/arrangement.rs` gives: a
        // resizable panel's reported size is read back on the frame after.
        for _ in 0..3 {
            let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
        }

        let box_ = app.chart_viewport().unwrap_or_else(|| {
            panic!(
                "the chart pane recorded no box over a window holding both \
                 documents, so it did not draw — the graph took the canvas, \
                 and there is no control that gives it back"
            )
        });
        let canvas = app
            .region_rect(arrangement::CANVAS)
            .expect("the canvas region drew");
        assert!(
            canvas.contains_rect(box_),
            "the chart pane drew at {box_:?}, which is not inside the canvas \
             region {canvas:?} — it is being drawn somewhere other than the \
             region this test is about"
        );
    }

    /// A step's preview drawn in the grid pane clears what the chart surface
    /// drew on an earlier frame: no raster rect is left for a hit test to
    /// read, and the pane reports no page.
    #[test]
    fn a_preview_grid_pane_clears_the_live_chart_surface() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = Boot::data_file(&path.to_string_lossy()).expect("sample csv boots");
        let mut app = MeridianApp::headless(boot, Mode::Light);
        app.charts
            .doc
            .show_typed_preview(crate::data_grid::GridPreview::of_typed(
                "preview_step".to_owned(),
                crate::data_grid::GridPage {
                    window: 0..0,
                    columns: Vec::new(),
                    rows: Vec::new(),
                },
            ));
        let stale_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(60.0, 60.0));
        app.charts.doc.raster_rect = Some(stale_rect);

        let ws = app.layout.live().workspace.clone();
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut requests = Vec::new();
        let mut affordances = Vec::new();
        let mut panes_out = None;

        let _ = ctx.run_ui(raw, |ui| {
            let outcome = draw_canvas_grid_pane(
                ui,
                GridPaneFrame {
                    rect: ui.max_rect(),
                    title: "Grid \u{b7} preview_step",
                    head: None,
                },
                &mut app.charts,
                GridContent {
                    has_preview: true,
                    mini_map_active: false,
                    quarantine: None,
                    buttons: &grid_pane::HeaderButtons::default(),
                    join_overlay: None,
                },
                canvas_panes::PaneContext {
                    ws: &ws,
                    mode: Mode::Light,
                    focused: None,
                    requests: &mut requests,
                    affordances: &mut affordances,
                },
            );
            panes_out = Some(outcome.panes);
        });

        let panes = panes_out.expect("pane drawn");
        assert!(panes.page.is_none());
        assert!(app.charts.doc.raster_rect.is_none());
    }

    /// Keep `MeridianApp` and `OpenRead` compact on the stack so debug test
    /// threads (default 2 MiB stack) and worker opens do not overflow when
    /// chaining builder calls or descending through `Boot` and SQL parsing.
    #[test]
    fn meridian_app_and_open_read_stay_compact_on_the_stack() {
        let app_bytes = std::mem::size_of::<MeridianApp>();
        assert!(
            app_bytes <= 16 * 1024,
            "MeridianApp grew to {app_bytes} bytes (limit 16384); box large fields to keep stack frames bounded"
        );
        let read_bytes = std::mem::size_of::<open::OpenRead>();
        assert!(
            read_bytes <= 512,
            "OpenRead grew to {read_bytes} bytes (limit 512); box large variants so poll_opening stays small"
        );
    }
}

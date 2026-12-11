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
use std::path::{Component, Path, PathBuf};

use egui::containers::{CentralPanel, Panel};
use egui_tiles::{Behavior, Container, Tile};

use brightfield_keys::activity::SPLIT_CANVAS;
use brightfield_keys::{Altitude, Frecency};
use brightfield_protocol::graph::AssetId;
use brightfield_protocol::layout::Flow;
use brightfield_workbench::arrangement::{self, Occupant, Projection, Region, RegionId};
use brightfield_workbench::behavior::NodeHeader;
use brightfield_workbench::channel::{ShelfChannel, BAND_HEIGHT};
use brightfield_workbench::subject::{ActivityChoice, Crumb};
use brightfield_workbench::workspace::{tabs_holding, tile_of};
use brightfield_workbench::{
    chrome, DirtyTracker, ItemId, ItemMap, PaneChrome, PaneKey, Recent, Request, RunState,
    SavedLayout, StatusEntry, Subject, Tone, ToolbarEntry, Verb, WindowGeometry, Workspace,
};
use meridian_egui::{
    Notification, NotificationId, NotificationLayer, Picker, Severity, Toast, ToastLayer,
};

use meridian_design::{radius, semantic, spacing};

use crate::app::{chart_registry, ChartDoc, ChartFault, CHART, CONTROLS};
use crate::canvas::EguiCanvasHost;
use crate::column_header::GridDensity;
use crate::column_profiles::{
    ColumnProfiles, PreviewProfilesRead, PreviewTableProfile, ProfileKey, ProfileRead,
};
use crate::data_grid::DATA;
use crate::design::Mode;
use crate::editor::EDITOR;
use crate::inspector::{
    CommandsHandle, InspectedHandle, InspectedTable, InspectorPane, RetypeHandle, SectionHandle,
    Selection, TableHandle,
};
use crate::overlays::HelpSheet;
use crate::panel_tiles::{PanelTiles, TilesAction};
use crate::pipeline::Composed;
use crate::protocol::{
    mono_font, protocol_registry, ui_font, NodeView, ProtocolDoc, ProtocolInputs, ProtocolModel,
    SpineRole, CANVAS as PROTOCOL_CANVAS, INSPECTOR as PROTOCOL_INSPECTOR, LOG, OUTLINE, QUALITY,
    STEPS,
};
use crate::protocol_panels::{OpenProblem, ProtocolPanels};
use crate::shelf::{
    BandDrawn, Binding, CardDrawn, ChannelSettings, ListReport, ListTab, RowEdit, ShelfBand,
    ShelfChannels,
};
use crate::typed_sql::{TypedReads, TYPED_PAUSE};

// ---------------------------------------------------------------------------
// The window's own chrome budget.
// ---------------------------------------------------------------------------

/// The height of one of the window's own bands — the top bar, and the key-hint
/// bar the protocol view draws — in logical points: a grid row for its content,
/// with the panel's own vertical padding above and below.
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
/// **One measure for both bands, and it has to be at least as tall as either
/// band's content.** `exact_size` does not shrink a band to fit — it clamps the
/// rect the panel *reports*, while the content goes on occupying what it wanted,
/// so a band pinned shorter than its content hands its sibling one point less
/// than the number the window arithmetic subtracted. Measured: the hint row is
/// 29 logical points, so a 28-point pin left the dock a point taller than the
/// budget said and the DAG a point of unexplained slack. A band whose content
/// grows past this clips rather than pushing the dock around, which is the safe
/// direction for a row of key hints.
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

// ---------------------------------------------------------------------------
// The front door's own measures.
// ---------------------------------------------------------------------------

/// The line under the Welcome heading.
///
/// The product's own voice — chosen copy, no longer the neutral placeholder
/// this slot shipped with. Changing these words is a copy decision, not a
/// refactor.
pub const TAGLINE: &str = "Watch insight assemble.";

/// What [`MeridianApp::title`] appends when the window holds an edit its file
/// does not.
///
/// The window's one sign for unsaved work is the dot the editor pane's tab
/// draws; this is that dot as a title can carry it. It is the bullet
/// character rather than a drawn shape, because a title is text.
pub const UNSAVED_MARK: &str = "\u{2022}";

/// What the Start zone promises an opened data file becomes.
///
/// Every clause is a claim about behaviour, not a description of a screen: the
/// table is the Data pane reading the file's own rows, and *a chart for every
/// column it can draw one for* is [`crate::dashboard::Dashboard::of`]'s walk —
/// a tile per column, plus the columns it declines and why.
///
/// **The format names are copy, and nothing pins them to the list.** What this
/// build opens is [`crate::data_file::OPENABLE_EXTENSIONS`], and `--help` is
/// held to every spelling on it by
/// `the_help_names_every_extension_this_build_opens` — this sentence is not.
/// Whether the door should name each spelling or keep the format names a
/// reader recognises is the copy decision below, not a defect to close here.
///
/// It read *a first look drawn from it* until the generator shipped. That was
/// true of the single chart this route used to draw and understates a
/// dashboard of one tile per column, on the one screen that describes the
/// feature to a stranger. `the_door_promises_what_the_generator_draws` in
/// `tests/scripted_open.rs` runs the generator over a real table and holds
/// this sentence to what came back, so a build whose generator stopped
/// drawing a tile per column reddens rather than going on promising one.
///
/// Changing these words is a copy decision, not a refactor — as [`TAGLINE`].
pub const OPEN_FILE_PROMISE: &str = "A CSV, Parquet or Excel file, a folder of them, or a DuckDB \
                                     or SQLite database on this machine. One table opens as a \
                                     table you can read and a chart for every column it can draw \
                                     one for; several open as a model of how they relate — \
                                     nothing is uploaded.";

/// The front door's content column, in logical points: **every** shipped
/// start's card and the gaps between them, so the Datasets row sets the
/// measure and everything above it aligns to the gallery.
///
/// Derived from [`crate::starts::STARTS`] rather than written as a number,
/// because the number was four and the set is five: at a hard-coded
/// four-card column the fifth card wrapped to a second row, the Protocols
/// section below it fell past the bottom of the default window, and the
/// section that is empty on every first launch was invisible on every first
/// launch. `a_first_run_populates_datasets_and_states_what_protocols_will_hold`
/// is what holds it on screen — it fails if the set grows past what one row of
/// the default window can hold, which is a decision about the door rather than
/// something for this constant to absorb silently.
const DOOR_COLUMN_WIDTH: f32 = {
    let cards = crate::starts::on_door_count();
    let by_cards = cards as f32 * CARD_WIDTH + (cards - 1) as f32 * spacing::SECTION_GAP;
    // The other thing the column has to hold is a Protocols row, whose three
    // fields are placed against its two edges and a fixed measure between:
    // narrower than this and the run state runs into the time. Taking the
    // wider of the two is what lets the Datasets set shrink — which it did,
    // when the generated starts left the door — without the section below it
    // collapsing as a side effect nobody was looking at.
    let by_rows = PROTOCOL_ROW_NAME_WIDTH + DOOR_ROW_TAIL;
    if by_cards > by_rows {
        by_cards
    } else {
        by_rows
    }
};

/// What a Protocols row needs to the right of its name: the run state, the
/// gap between the two, and the relative time set against the column's right
/// edge.
///
/// The two measures are the widest string each field ever draws, in the mono
/// face they draw in: `RunState::label`'s longest is *stale · upstream
/// edited* and `relative_time`'s is a day count. They are stated here rather
/// than measured, because the door's column is a `const` read before any
/// frame exists and there is no painter to measure with — and
/// `the_longest_run_state_and_time_fit_the_doors_row` is the test that turns
/// a wrong figure red instead of leaving it to a reader of the screen.
const DOOR_ROW_TAIL: f32 = DOOR_ROW_STATE_WIDTH + spacing::SPACE_7 + DOOR_ROW_WHEN_WIDTH;

/// Room for the widest run-state label.
const DOOR_ROW_STATE_WIDTH: f32 = 180.0;

/// Room for the widest relative time.
const DOOR_ROW_WHEN_WIDTH: f32 = 84.0;

/// The mark's side on the front door, beside the greeting.
///
/// Set against the greeting and the tagline together rather than against the
/// heading alone — see the cluster in `MeridianApp::front_door_ui`.
const DOOR_MARK_SIDE: f32 = spacing::SPACE_9;

/// The curated section's heading: the datasets chosen for this build.
///
/// One of the door's two section names. The pair replaces the door's earlier
/// *Explore* and *Continue*, and the argument those had — verbs invite,
/// container nouns file, so spend the inviting verb on real data — stands as
/// reasoning and loses on the facts: these sections hold the product's own
/// primitives, Datasets and Protocols, and a screen naming one thing while the
/// product names another is the harder thing to unpick later.
pub const DATASETS_SECTION: &str = "Datasets";

/// The analyst's own section's heading — the other of the two.
pub const PROTOCOLS_SECTION: &str = "Protocols";

/// What the Datasets heading says about itself, beside it.
pub const DATASETS_NOTE: &str = "curated for this build";

/// What the Protocols heading says about itself on a **first run**, when the
/// section below it is empty and has to state what it will hold rather than
/// hold it.
pub const PROTOCOLS_NOTE_EMPTY: &str = "your own work, once there is some";

/// What the Protocols heading says once there is something under it.
pub const PROTOCOLS_NOTE: &str = "pick up where you left off";

/// What the door's navigator rail calls itself on its strip.
///
/// The region's own noun rather than a pane title: with no document open
/// there is no pane, and the rail is standing to say what will be in it.
pub const NAVIGATOR_DOOR_NAME: &str = "Protocol";

/// The door navigator's first line: that there is no Protocol yet.
pub const NAVIGATOR_DOOR_TITLE: &str = "No Protocol yet.";

/// The door navigator's second line: what will be in the rail, in the order
/// the rail will list it, so the shape is learned before there is one to read.
pub const NAVIGATOR_DOOR_BODY: &str =
    "Open a data file and its spine stands here: the file, the step that read it, \
     the table, and the table's views.";

/// The empty Protocols section's own words — the first-run half of the door,
/// and the case the whole front door exists for: a section that is empty on
/// every first launch has to say what will fill it, or it reads as a feature
/// that is broken rather than one you have not used.
pub const PROTOCOLS_EMPTY_TITLE: &str = "Nothing here yet.";

/// The line under [`PROTOCOLS_EMPTY_TITLE`]: what to do about it, and what
/// the thing it produces is called.
///
/// The first clause is what this build does — taking a Datasets card records
/// it and the row appears here — and the second is the model it is naming,
/// which [`the Protocol being the container of record`] settles. Both halves
/// matter: an empty state that only names the concept teaches nothing about
/// the next click.
///
/// [`the Protocol being the container of record`]: crate::starts
pub const PROTOCOLS_EMPTY_BODY: &str =
    "Opening a Dataset above puts it here — a Protocol is what an analysis is saved as.";

/// What a Datasets card promises its click lands on, at the card's foot: the
/// door's standing promise that a starter opens onto a rendered result rather
/// than onto an instrument to fill in.
///
/// It is on the cards and not on the Protocols rows, and the asymmetry is the
/// point: a card has to say what the thing becomes when you take it, and a row
/// already *is* the thing. The promise the two sections share is not a
/// sentence printed twice but the route — both raise the same
/// [`Request::Open`] into the same private `MeridianApp::open_start`, which is
/// what `either_route_to_the_same_subject_leaves_the_same_window` holds. That
/// test walks the shipped starts and skips the one
/// [`crate::starts::Start::remote`] declares — taking its card reads an
/// `https://` source, which a hermetic suite cannot do — so what carries the
/// claim is the starts this binary opens on its own, and the remote one is
/// outside it.
pub const DOOR_ENTRY_PROMISE: &str = "opens on a rendered result";

/// One Protocols row's height, in logical points — the preview row of the
/// density ladder, which is what a row carrying a name, a state and a time
/// needs to stay readable at the door's type size.
const PROTOCOL_ROW_HEIGHT: f32 = spacing::ROW_PREVIEW;

/// How much of a Protocols row the name gets before the run state starts.
///
/// A fixed measure rather than a proportion of the column, so the three
/// columns line up down the section whatever the names are; a name longer
/// than this is clipped by its own galley rather than pushing the state
/// sideways, which is the same trade [`CARD_HEIGHT`] makes for a card's
/// label.
const PROTOCOL_ROW_NAME_WIDTH: f32 = 260.0;

/// One row the front door's Protocols section drew, with the text it drew.
///
/// Read back through [`MeridianApp::front_door_rows`]. Each string here is
/// taken off the galley the row laid out at that position — the text that
/// galley was built from, so at the one site that builds a row it is not one
/// field while the paint at that position is another. The type does not
/// enforce that; the single call site is what makes it true. A row built from the right record and painted from the
/// wrong field differs here, which is the defect this type can see and the
/// record cannot.
/// `what_open_start_records_is_what_the_opened_document_says` reads the name
/// back this way.
///
/// What it deliberately does not carry is how much of a galley the row's clip
/// rect let through: that is a matter of pixels, and the door's committed
/// baselines are what hold it.
#[derive(Clone, Debug, PartialEq)]
pub struct DoorRow {
    /// The start id a click on this row reopens — the same id a Datasets card
    /// for the same subject raises, which is what makes the two routes one.
    pub id: String,
    /// The Protocol's name, as drawn.
    pub name: String,
    /// Its run state, as drawn — [`RunState::label`]'s words rather than a
    /// second vocabulary coined here.
    ///
    /// [`RunState::label`]: brightfield_workbench::RunState::label
    pub state: String,
    /// When it was last opened, as drawn: *2m ago*, *yesterday*, *4 days ago*.
    pub when: String,
    /// Where the row was laid out, in window-space logical points — where a
    /// test aims the click.
    pub rect: egui::Rect,
    /// Whether the row is in the tree of the Protocols folder rather than in Recents.
    pub in_tree: bool,
}

/// A run of a Protocol, started from this window and not yet finished.
///
/// **Which Protocol it is for is part of the latch**, and it is read every time
/// the latch is: the ledger strip's control reads *running* only over the
/// document the run is of, and a run that finishes after the window has moved
/// to another document lands on nothing. That is identity rather than a list
/// of call sites that clear the latch, for the reason `documents_changed`
/// gives about the fetch latch — and unlike a fetch, a run that is not landed
/// is not lost: `arc` wrote its record beside the spec, and the next open of
/// that file reads it.
///
/// The window keeps one per folder it is running, not one in all: a reader
/// who takes a second shipped start while the first runs leaves the first's
/// run going, and coming back to the first finds it rather than starting a
/// second `arc` over the folder it is writing.
struct PendingRun {
    /// The worker waiting on the runner.
    run: crate::run::Run,
    /// The name of the Protocol being run. With [`crate::run::Run::dir`], the
    /// identity a document is compared against.
    protocol: String,
    /// The URLs the Protocol's `http_fetch` steps fetch, read when the run
    /// began: what the panel tiles name while it runs.
    fetching: Vec<String>,
    /// Whether this is a shipped Protocol start's run, the only kind whose
    /// failure removes the database it left: a shipped folder is the
    /// binary's own and runs again from nothing, where a reader's Protocol
    /// keeps the tables its earlier runs made.
    shipped: bool,
    /// The live stream `arc` writes beside the record as each step finishes, once
    /// [`crate::run::live_stream`] has found it: what [`MeridianApp::run_progress`] reads.
    stream: Option<brightfield_protocol::stream::StreamReader>,
    /// The streams in the runs folder before the run began, so the stream found is this run's
    /// and not an earlier one's.
    earlier: BTreeSet<PathBuf>,
    /// Steps from [`Self::stream`] already turned into console lines.
    reported: BTreeSet<String>,
    /// Each step's console line, in the order the steps finished on the stream.
    step_lines: Vec<String>,
}

/// Read what `arc` has added to `pending`'s live stream since the last frame:
/// find the stream once it is there, read only what was appended, and turn any
/// step that reached a terminal state since the last poll into a console line.
/// Returns `true` when at least one new step line was recorded.
fn follow_stream(pending: &mut PendingRun) -> bool {
    if pending.stream.is_none() {
        pending.stream = crate::run::live_stream(pending.run.dir(), &pending.earlier)
            .map(brightfield_protocol::stream::StreamReader::open);
    }
    let Some(stream) = pending.stream.as_mut() else {
        return false;
    };
    if let Err(e) = stream.poll() {
        eprintln!(
            "could not read the run's stream {}: {e}",
            stream.path().display()
        );
        return false;
    }
    let state = stream.state();
    let mut added = false;
    for step in &state.finished {
        if pending.reported.contains(step) {
            continue;
        }
        let Some(entry) = state.steps.get(step) else {
            continue;
        };
        if let Some(line) = crate::protocol::format_step_line(step, entry) {
            pending.reported.insert(step.clone());
            pending.step_lines.push(line);
            added = true;
        }
    }
    added
}

/// The words on the title band's Run control.
pub const RUN_LABEL: &str = "Run";

/// The `run-protocol` verb's longname — the registry's, spelled once here for
/// the window's dispatch, its key and the palette.
pub const RUN_PROTOCOL: &str = "run-protocol";

/// The `save-protocol` verb's longname — the registry's, spelled once here for the window's
/// dispatch, its key, and the editor, which raises it after saving its buffer.
pub const SAVE_PROTOCOL: &str = "save-protocol";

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

/// A Protocol archive the Share dialog asked to save, held for the save dialog
/// that runs after the frame: the Protocol folder, the default `exports/`
/// folder the dialog opens in, and the `<name>.zip` file name it offers.
struct ArchiveToSave {
    dir: PathBuf,
    exports_dir: PathBuf,
    file_name: String,
}

/// The default archive file name offered when sharing a Protocol named `name`:
/// `<name>.zip`, with any path separator replaced so the name stays inside the
/// chosen folder.
fn archive_file_name(name: &str) -> String {
    let cleaned = name.trim().replace(['/', '\\'], "-");
    let stem = cleaned.trim_start_matches('.');
    let stem = if stem.is_empty() { "protocol" } else { stem };
    format!("{stem}.zip")
}

/// The Protocol folder's run state on disk, checking the manifest hash
/// (via [`crate::door_tree::run_state`]) and each SQL step's file on disk
/// against the newest finished whole run's recorded `sql_text`.
fn protocol_run_state_on_disk(dir: &Path) -> RunState {
    let state = crate::door_tree::run_state(dir);
    if !state.is_current() {
        return state;
    }
    let Ok(manifest) = arc::spec::Manifest::load(dir) else {
        return RunState::NeverRun;
    };
    let Some(view) = crate::run::whole_run_paths_newest_first(dir)
        .into_iter()
        .find_map(|path| {
            let bytes = std::fs::read(&path).ok()?;
            let view = brightfield_protocol::view_from_contract_bytes(&bytes).ok()?;
            (view.run.protocol == manifest.name && view.run.complete).then_some(view)
        })
    else {
        return RunState::NeverRun;
    };
    for step in &manifest.steps {
        let Some(sql_path) = step.sql.as_deref() else {
            continue;
        };
        let Ok(disk_text) = std::fs::read_to_string(dir.join(sql_path)) else {
            return RunState::StaleOwnEdit;
        };
        let Some(ran_step) = view.steps.get(&step.name) else {
            return RunState::StaleOwnEdit;
        };
        if let Some(ran_text) = ran_step.sql_text.as_deref() {
            let disk_norm = disk_text.replace("\r\n", "\n");
            let ran_norm = ran_text.replace("\r\n", "\n");
            if disk_norm.trim_end() != ran_norm.trim_end() {
                return RunState::StaleOwnEdit;
            }
        }
    }
    RunState::Fresh
}

/// A picture the export verb drew, held for the save dialog that runs after
/// the frame: the pixels, the folder the dialog opens in and the name it offers.
struct PictureToSave {
    image: image::RgbaImage,
    dir: Option<PathBuf>,
    stem: String,
}

/// A table's rows a save verb asked for, held for the save dialog that runs
/// after the frame: the last run's database, the table name, the format, the
/// folder the dialog opens in and the file name it offers.
struct RowsToSave {
    db: PathBuf,
    table: String,
    format: crate::export::DataFormat,
    dir: Option<PathBuf>,
    file_name: String,
}

/// The default file name offered when saving `table`'s rows in `format`: the
/// node's table name with the format's extension, with any path separator
/// replaced so the name stays inside the chosen folder.
fn rows_file_name(table: &str, format: crate::export::DataFormat) -> String {
    let cleaned = table.trim().replace(['/', '\\'], "-");
    let stem = cleaned.trim_start_matches('.');
    let stem = if stem.is_empty() { "table" } else { stem };
    format!("{stem}.{}", format.extension())
}

/// One gallery card's outer width.
///
/// Sized so the door's six cards and their five gaps lie on one row of the
/// door's content column at the default 1280-point window. That column is
/// not the window: the navigator rail and the panel margins come off it, and
/// `ui.available_width()` measured inside the door's scroll area at the
/// default size is 1024. `6 × 156 + 5 × 16 = 1016` fits it with 8 points
/// spare; 157 would be the widest whole width, and 158 and up wrap the sixth
/// card to a second row.
/// `the_doors_datasets_row_is_one_row_and_all_of_it_is_on_screen` is what
/// holds it.
const CARD_WIDTH: f32 = 156.0;

/// The thumbnail's drawn height: the card's width less its two insets, at the
/// shipped thumbnails' own 16:10. Derived from [`CARD_WIDTH`] so the ratio
/// holds whenever the width changes.
const CARD_IMAGE_HEIGHT: f32 = (CARD_WIDTH - 2.0 * spacing::SPACE_2) / 1.6;

/// One gallery card's outer height: the image and its insets, room for a
/// three-line label and a five-line summary, and two grid rows at the foot for
/// [`DOOR_ENTRY_PROMISE`], which wraps to two lines at the card's measure. A
/// label that wraps past that is clipped by the card's own rect rather than
/// pushing the gallery apart.
const CARD_HEIGHT: f32 = 220.0 + 2.0 * spacing::ROW_GRID;

/// The URLs the `http_fetch` steps of the Protocol in `dir` fetch, read off
/// its manifest, or an empty list for a folder whose manifest will not read.
fn fetch_urls_in(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).map_or_else(
        |_| Vec::new(),
        |manifest| crate::starts::fetch_urls(&manifest),
    )
}

/// The Protocol in `dir` as its rails read it: its steps and the tables they
/// make, read through arc ([`crate::protocol::load_protocol_through_arc`]),
/// with its newest run record adopted so its steps read as run. When arc
/// refuses the manifest, returns empty steps carrying arc's refusal in
/// [`ProtocolInputs::reading_refused`] so the window raises a warning banner
/// while keeping the panels open.
fn agent_protocol_inputs(dir: &std::path::Path) -> ProtocolInputs {
    let duckdb = crate::run::reading_duckdb();
    crate::protocol::load_protocol_through_arc(dir, duckdb.as_deref()).unwrap_or_else(|e| {
        eprintln!(
            "{}: the Protocol's steps could not be laid out: {e}",
            dir.join(arc::spec::MANIFEST_FILENAME).display()
        );
        let mut inputs = ProtocolInputs::empty();
        inputs.reading_refused = Some(e);
        inputs
    })
}

/// The window's hold on the panels a boot opened, when it opened any.
fn panel_tiles_of(
    panels: Option<ProtocolPanels>,
    problem: Option<(PathBuf, OpenProblem)>,
) -> Option<PanelTiles> {
    match (panels, problem) {
        (Some(panels), _) => {
            let body = boot_tile_body(panels.tiles.len());
            Some(PanelTiles::new(panels, body))
        }
        (None, Some((dir, problem))) => Some(PanelTiles::unopened(dir, problem)),
        (None, None) => None,
    }
}

// ---------------------------------------------------------------------------
// MeridianApp
// ---------------------------------------------------------------------------

/// What one frame's region controls were asked for: the canvas toggle and the
/// two rails' selector strips, answered after their closures have returned.
#[derive(Default)]
struct RegionPicks {
    /// The projection the canvas toggle was clicked to.
    projection: Option<usize>,
    /// The pane the ledger rail's strip was clicked to.
    ledger: Option<usize>,
    /// The pane the inspector rail's strip was clicked to.
    inspector: Option<usize>,
    /// The rails whose collapse control was clicked this frame.
    collapse: Vec<RegionId>,
}

/// What the canvas of a Protocol with no sources says, `name` being the Protocol's.
fn empty_canvas_words(name: &str) -> String {
    format!(
        "{name} has no sources yet. Drop a data file or a folder of them onto this window, or \
         choose one with Add source\u{2026}"
    )
}

/// Whether a reading of the open Protocol's refusals may ask for the refused folders: an open
/// or a run landing may, a lay-out again over the same Protocol may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// An open or a run: the moment the analyst asked for the Protocol.
    Now,
    /// A lay-out again, after a typed statement or a Save.
    Not,
}

/// **A change to where the open Protocol's folder is**: its name, or the folder it is in. Each is
/// kept at once, as adding a source is, and is not a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// Rename the Protocol and its folder to this name ([`crate::rename::rename`]).
    Rename(String),
    /// Move the folder into this one ([`crate::rename::relocate`]).
    Relocate(PathBuf),
}

/// The banner that says a rename or a move of the Protocol was refused, and why.
pub const MOVE_PROTOCOL_BANNER: &str = "move-protocol";

/// What that banner says of a front-door row renamed while a run is writing.
pub const DOOR_RENAME_UNDER_A_RUN: &str =
    "A run is writing into a Protocol's folder. Try again once it finishes.";

/// The banner a window raises when the folder of the Protocol it holds is no longer there.
pub const FOLDER_GONE_BANNER: &str = "protocol-folder-gone";

/// The title of that banner.
pub const FOLDER_GONE_TITLE: &str = "This Protocol's folder is no longer there";

/// What a rename, a move or a source added says while a worker makes or runs a Protocol for an
/// open: it writes into the Protocols folder, at a folder the window does not know until it lands.
pub const OPEN_WRITING: &str =
    "A Protocol is still being opened or made in the Protocols folder. Try again once it opens.";

/// The banner that names what is left of a Protocol's old folder after a move to another volume
/// could not remove all of it.
const LEFT_BEHIND_BANNER: &str = "move-protocol-left-behind";

/// The banner that says what did not follow a renamed or moved Protocol: its sources, its
/// recorded place, or its working database.
pub const NOT_FOLLOWED_BANNER: &str = "move-protocol-not-followed";

/// What that banner says when a Protocol moved in the Finder is opened and not everything
/// followed it.
pub const FINDER_MOVE_NOT_FOLLOWED_TITLE: &str =
    "Moved outside Brightfield, but not everything followed it";

/// The banner that says sources were not added to the Protocol open, because Brightfield did not
/// make it.
pub const ADD_SOURCE_REFUSED_BANNER: &str = "add-source-refused";

/// What that banner says.
pub const ADD_SOURCE_REFUSED: &str = "Sources are added to Protocols Brightfield made, and this \
     one was not. Open the file on its own to make a Protocol of it.";

/// The banner that says a Protocol New Protocol made kept its Untitled name, as its first
/// sources could not rename it after themselves.
pub const NOT_NAMED_BANNER: &str = "add-source-not-named";

/// The banner that says New Protocol could not make the Protocol, and why.
pub const NEW_PROTOCOL_BANNER: &str = "new-protocol";

/// The banner that says a folder chosen in Preferences was not taken as the Protocols folder,
/// and why.
pub const PREFERENCES_BANNER: &str = "preferences";

/// The banner that says what moving the old Protocols folder's Protocols did, when not all of
/// them moved or something did not follow one.
pub const MOVE_ALL_BANNER: &str = "move-all-protocols";

/// The banner that says Brightfield could not be made the default app, or which kinds of file
/// macOS left with the apps they had.
pub const DEFAULT_APP_BANNER: &str = "default-app";

/// The `open-preferences` verb's longname: the registry's, spelled once here for the window's key
/// and the palette.
pub const OPEN_PREFERENCES: &str = "open-preferences";

/// The `open-downloaded-assets` verb's longname: the registry's, spelled once here for the command
/// palette and the window's `apply` intercept.
pub const OPEN_DOWNLOADED_ASSETS: &str = "open-downloaded-assets";

/// The banner that says the YAML editor's buffer was not saved, and why.
const EDITOR_NOT_SAVED_BANNER: &str = "editor-not-saved";

/// The banner that says the files dropped onto an open Protocol beside a Protocol were not added.
/// It is raised with the drop, before any close question is answered, so it says nothing of the
/// dropped Protocol having opened.
pub const DROP_REST_NOT_ADDED_BANNER: &str = "drop-rest-not-added";
/// What it says.
pub const DROP_REST_NOT_ADDED_TITLE: &str = "The rest of the drop was not added";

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

/// The banner that says a restricted Protocol was not run, or could not be trusted.
const RESTRICTED_BANNER: &str = "restricted-protocol";

/// The headline of the band over a restricted Protocol's canvas.
pub const RESTRICTED_TITLE: &str = "This Protocol is restricted";

/// The headline of the banner that says a step this edition cannot run was not run, or was added.
pub const BEYOND_EDITION_TITLE: &str = crate::beyond_edition::EDITION_TITLE;

/// What an operation over a Protocol held for an operator this Brightfield does not know needs.
const NEEDS_NEWER_BRIGHTFIELD: &str =
    "{command} needs a newer Brightfield, one that knows every operator this Protocol uses.";

/// The banner that says a step just added is one this edition cannot run.
const BEYOND_EDITION_BANNER: &str = "beyond-edition";

/// A Protocol the window holds restricted: nothing in it runs until it is trusted, or, when it has
/// a step this edition cannot run, in this edition at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restricted {
    /// The Protocol folder.
    pub dir: PathBuf,
    /// Where it came from, as the band names it: the host of the link it was downloaded by, the
    /// archive it was unpacked from, or the folder it sits in.
    pub origin: String,
    /// The first step this edition cannot run, when there is one. Trust does not lift that
    /// restriction, so the band offers none and sends the analyst to the full edition instead.
    pub beyond: Option<crate::beyond_edition::BeyondEdition>,
}

impl Restricted {
    /// What the band says under its headline.
    #[must_use]
    pub fn said(&self) -> String {
        match &self.beyond {
            Some(beyond) if beyond.wants_newer() => format!(
                "{} Its steps do not run in this Brightfield, and its charts are pictures of the \
                 results it came with. A newer Brightfield may run it.",
                crate::beyond_edition::sentence(beyond)
            ),
            Some(beyond) => format!(
                "{} Its steps do not run in this edition, and its charts are pictures of the \
                 results it came with. The full edition runs it.",
                crate::beyond_edition::sentence(beyond)
            ),
            None => format!(
                "It came from {}. Its steps do not run, nothing it fetches is fetched, and its \
                 charts are pictures of the results it came with, until you trust it.",
                self.origin
            ),
        }
    }

    /// What a greyed Run says over this Protocol: the step that holds it back and why, or, when
    /// nothing but trust does, that it needs trusting. `{command}` stands for the command's label.
    #[must_use]
    pub fn run_refused(&self) -> String {
        match &self.beyond {
            Some(beyond) => {
                let why = crate::beyond_edition::sentence(beyond);
                let mut chars = why.chars();
                let why = chars.next().map_or_else(String::new, |first| {
                    first.to_lowercase().chain(chars).collect()
                });
                format!("This Protocol is restricted: {why}")
            }
            None => brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted)
                .default_sentence()
                .to_string(),
        }
    }

    /// Whether the band offers Trust: not when the Protocol is held for a step this edition cannot
    /// run, which trust would not let run.
    #[must_use]
    pub fn offers_trust(&self) -> bool {
        self.beyond.is_none()
    }

    /// The folders above the Protocol the band offers to trust with everything beneath them,
    /// nearest first, up to the home folder, or to the top of the disk below the root.
    #[must_use]
    pub fn folders_above(&self) -> Vec<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut out = Vec::new();
        for folder in self.dir.ancestors().skip(1) {
            if folder.parent().is_none() {
                break;
            }
            out.push(folder.to_path_buf());
            if home.as_deref() == Some(folder) {
                break;
            }
        }
        out
    }
}

/// How far a Trust from the restricted band reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustScope {
    /// The Protocol alone.
    Protocol,
    /// The folder at this path above it, with every Protocol beneath it, including later ones.
    Folder(PathBuf),
}

/// Whether the shelf takes `event` out of the frame's input when it holds the
/// keys: a bare key press, and the text a keystroke makes. With the query or a
/// typed row's field typing, a shifted key is text too, so a `?` typed in it is
/// not a help sheet, and so is a key held with ⌥, which types characters on
/// macOS: ⌥C typed there opens no ribbon tab. A key with the command or control
/// held is the window's and is left.
fn shelf_owns(event: &egui::Event, typing: bool) -> bool {
    match event {
        egui::Event::Key {
            pressed: true,
            modifiers,
            ..
        } => modifiers.is_none() || (typing && !modifiers.command && !modifiers.ctrl),
        egui::Event::Text(_) => true,
        _ => false,
    }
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
    grid_rows_profiles: ColumnProfiles,
    /// The hero pane's shelf: the band carved under its header, and who holds
    /// the keys. See [`ShelfHold`].
    shelf: ShelfHold,
    /// The draft chart the document holds, when it holds one: a chart no
    /// file holds yet, over the table [`crate::draft::ChartDraft::table`].
    draft: Option<crate::draft::ChartDraft>,
    /// The suggestion four-square the chart pane draws over a draft nothing
    /// was picked or put on yet.
    four_square: Option<crate::four_square::FourSquare>,
    /// The chart the document held before the draft took its place, put back
    /// when an untouched draft is left.
    draft_stash: Option<crate::app::ChartStash>,
    /// The four-square's cell the last frame's click or Enter picked, picked
    /// at the head of the next.
    cell_picked: Option<usize>,
}

/// **The hero pane's shelf, as the window holds it.**
///
/// The band's own state — which cell is open, which column is a preview — is
/// [`ShelfBand`]'s. What this adds is what only the window knows: whether the
/// band has the keys, the title the Outline's list is headed with, and what the
/// band drew on the last frame, so a click on a cell and a key that opens one
/// reach the same list.
///
/// **Three levels, and `Esc` takes one a press.** The pane holds the keys until
/// `e` hands them to the band; a cell opened from the band opens the Outline's
/// list, which then holds them; `Esc` leaves the list for the band, and the band
/// for the pane. `back-out-of-shelf` is the registry's verb for each step.
#[derive(Default)]
struct ShelfHold {
    /// The band over the hero's channels, built on the first frame that has a
    /// hero to read them from.
    band: Option<ShelfBand>,
    /// Whether the band has the keys: the first level, and the second while no
    /// list is open.
    holds: bool,
    /// The title the Outline's list is headed with: the hero pane's own.
    tile: String,
    /// What the band drew on the last frame. `None` on a frame that drew no band:
    /// cleared with the frame's other records and written by
    /// [`carve_shelf_band`].
    drawn: Option<BandDrawn>,
    /// Whether the window draws the band at all. A capture clears it: the band
    /// is authoring chrome, and a picture of the dashboard derives from the spec
    /// alone.
    enabled: bool,
    /// The column and channel of the Outline chip the pointer is on, while the
    /// hero is drawn with it as a preview. The preview is the chart document's
    /// one record; this says it is the chip's, so the band's list does not
    /// back out of it as its own and the chip's does not back out of the
    /// list's.
    chip_preview: Option<(ShelfChannel, String)>,
    /// The card the list was drawn as on the last frame, with the navigator rail
    /// shut. `None` on a frame that drew the list in the Outline, or had no list
    /// open: cleared with the frame's other records and written by
    /// [`MeridianApp::shelf_card`].
    card: Option<CardDrawn>,
    /// The channel, tab and typing state of the Outline's open list as the
    /// frame's canvas begins: [`carve_shelf_band`] reads it, since the list is
    /// the model's and the carving is not handed the model.
    list_state: Option<crate::app::ShelfListState>,
}

impl ShelfHold {
    /// A shelf that draws, with no cell open and the keys with the pane.
    fn new() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }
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
    chart.set_tile_columns(tiles);
    // The table the node in view makes, which the operation panel names: the
    // table's own label, not the name of the step that makes it.
    chart.set_operation_table(model.table_label().map(str::to_owned));
}

/// One `arc operation record` of `operation` on `on` as the step `name`, with
/// the operation's one argument.
fn record_one(
    runner: &crate::run::Runner,
    dir: &std::path::Path,
    operation: crate::generated::KnownOperation,
    on: &str,
    name: &str,
    argument: &str,
) -> Result<(), String> {
    crate::operation::record(
        runner,
        dir,
        operation.long_name(),
        on,
        name,
        &[(operation.argument_key(), argument)],
    )
    .map(|_| ())
}

/// Why a Save did not complete: the Protocol could not be written, or arc
/// refused to record an applied view.
enum Refused {
    Writing(String),
    Recording(String),
}

/// The protocol half of the window: its document and its live items.
struct ProtocolView {
    doc: ProtocolDoc,
    items: ItemMap<ProtocolDoc>,
}

/// The model pane's document and its live item, while the window holds an own-files Protocol.
///
/// It is kept, as the panel tiles are, while the inspector's Open in grid puts rows on the
/// canvas: `in_grid` names what the grid holds then, and the canvas draws the dock with the way
/// back above it. Only an opener of a different document lets the pane go.
struct ModelDoc {
    doc: crate::model_pane::ModelPane,
    items: ItemMap<crate::model_pane::ModelPane>,
    /// What the grid holds while the pane waits behind it: `None` while the pane is on the canvas.
    in_grid: Option<String>,
    /// The record of the last whole run Run started from the pane, read by the manifest's name.
    last_run: Option<brightfield_protocol::RunView>,
    /// What the toast said when that run landed, since the pane draws no strip to say it.
    last_run_said: Option<String>,
    /// The model table whose rows the grid holds while the pane waits behind it: `None` while the
    /// pane is on the canvas, and for a join's rows. Held beside [`Self::in_grid`], whose words
    /// are for the header, so the table's name is not read back out of them.
    grid_table: Option<String>,
    /// The join whose joined rows the grid holds while the pane waits behind it: `None` while the
    /// pane is on the canvas, and for a table's rows.
    grid_join: Option<String>,
    /// The places the reader has been while the window holds the model, listed above its spine:
    /// the pane, and each table's or join's rows it opened in the grid. Kept with the pane, so
    /// they go when it does.
    places: crate::spine::OpenPlaces<crate::spine::ModelPlace>,
    /// The Protocol's spine as the pane's model makes it, built on a frame and kept until the
    /// model, the run or the manifest's modification time moves on.
    spine: Option<ModelSpine>,
}

/// The Protocol's spine kept for the model pane, with the key it was built for.
struct ModelSpine {
    spine: crate::protocol::Spine,
    /// The words the spine's rail captions it with, read by the rail beside the pane.
    caption: String,
    /// Which row stands for each of the model's tables, the rows a click opens a table from.
    tables: crate::protocol::SpineTables,
    /// The Protocol's graph, statuses and step marks, used when the navigator
    /// rail is in [`crate::spine::SpineWidth::Graph`] width.
    graph: brightfield_protocol::graph::AssetGraph,
    statuses: std::collections::BTreeMap<
        brightfield_protocol::graph::StepId,
        brightfield_protocol::contract_graph::SeamStatus,
    >,
    marks: std::collections::BTreeMap<brightfield_protocol::graph::StepId, meridian_egui::StepMark>,
    /// The pane's model generation, the id of the last run the pane started when it has, and the
    /// manifest's modification time. A save from a table's grid writes a step into the manifest
    /// without moving either of the first two.
    key: (u64, Option<String>, Option<std::time::SystemTime>),
}

impl ModelDoc {
    /// The spine of the Protocol the pane opened, built again whenever the model's generation,
    /// the last run's id or the manifest's modification time differs from the one it was built
    /// for. The manifest is read afresh for each build, and one that cannot be read leaves the
    /// spine empty rather than the pane unusable. The model's own joins stand in for the ones the
    /// manifest's models declare, so the spine's order follows the pane.
    ///
    /// The spine lists every step of its own, with no family folded to one row. The silver and
    /// failed-value steps of tables with one-word names, such as `silver_stores` and
    /// `failed_stores`, have the shape of a parameterised family, and folded they would leave
    /// those tables with no row a click could open them from.
    fn spine(&mut self) -> &ModelSpine {
        let manifest = self.doc.protocol.dir.join(arc::spec::MANIFEST_FILENAME);
        let key = (
            self.doc.generation(),
            self.last_run.as_ref().map(|r| r.run_id.clone()),
            std::fs::metadata(manifest).and_then(|m| m.modified()).ok(),
        );
        if self.spine.as_ref().is_none_or(|s| s.key != key) {
            let mut inputs = agent_protocol_inputs(&self.doc.protocol.dir);
            inputs.graph_collapsed = inputs.graph_full.clone();
            inputs.model_joins = Some(crate::protocol::ModelJoins::of(&self.doc.model));
            let model = ProtocolModel::new(inputs, Flow::Vertical);
            let mut spine = model.spine_with_joins();
            // The pane always lists the model's step, which the spine leaves out while the model
            // joins no two tables it lists.
            if !spine.rows.iter().any(|r| r.role == SpineRole::Model) {
                spine.rows.push(crate::protocol::model_step_row(0));
            }
            let tables: Vec<String> = self
                .doc
                .model
                .datasets
                .iter()
                .map(|d| d.name.clone())
                .filter(|name| crate::model_inspector::materialised(&self.doc.model, name))
                .collect();
            let marks = model.step_marks();
            let graph = model.displayed_graph().clone();
            let statuses = model.statuses().clone();
            self.spine = Some(ModelSpine {
                tables: crate::protocol::SpineTables::of(&spine, &tables),
                spine,
                caption: model.spine_caption(),
                graph,
                statuses,
                marks,
                key,
            });
        }
        self.spine.as_ref().expect("built above")
    }

    /// Whether the pane is on the canvas, rather than waiting behind the grid.
    fn shown(&self) -> bool {
        self.in_grid.is_none()
    }

    /// The place the canvas shows: the pane, or the rows it opened in the grid.
    fn place_shown(&self) -> crate::spine::ModelPlace {
        use crate::spine::ModelPlace;
        match (&self.in_grid, &self.grid_table, &self.grid_join) {
            (None, _, _) => ModelPlace::Model,
            (Some(_), Some(table), _) => ModelPlace::Table(table.clone()),
            (Some(_), None, Some(join)) => ModelPlace::Join(join.clone()),
            (Some(_), None, None) => ModelPlace::Model,
        }
    }

    /// Whether the model still has what `place` shows: its table, or its join.
    fn has_place(&self, place: &crate::spine::ModelPlace) -> bool {
        use crate::spine::ModelPlace;
        let model = &self.doc.model;
        match place {
            ModelPlace::Model => true,
            ModelPlace::Table(name) => model.datasets.iter().any(|d| d.name == *name),
            ModelPlace::Join(name) => model.relationships.iter().any(|r| r.name == *name),
        }
    }
}

/// How a profile of a table is asked for.
#[derive(Clone, Copy)]
enum ProfileAsk {
    /// Say where it stands, and start nothing.
    Peek,
    /// Start its read when none is kept or under way.
    Read {
        /// Whether the inspector is asking, so the read stops when the canvas
        /// leaves the table.
        for_inspector: bool,
    },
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
    layout: DirtyTracker,
    charts: ChartView,
    protocol: ProtocolView,
    /// The model pane, when the window opened a folder, workbook or database: the tables it
    /// found and the joins between them, drawn across the canvas in place of both documents,
    /// which are empty beside it. `None` otherwise, and cleared whenever another document comes
    /// in ([`Self::documents_changed`]).
    model: Option<ModelDoc>,
    mode: Mode,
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
    /// How far the canvas's pane group is scrolled, in logical points.
    ///
    /// Zero until the transposed layout's rows reach their height floor and
    /// the page grows past the pane — see
    /// [`crate::dashboard::row_stack_extent`]. Untransposed there is nothing
    /// to scroll: the page is the hero and the hero is bounded to its pane.
    canvas_scroll: f32,
    /// Vertical scroll offset (in logical points) of the side column list drawn
    /// beside a wide `Rows` grid pane.
    side_list_scroll: f32,
    /// **Where the edge between the hero pane and the grid pane stands**, as
    /// the hero's share of the room the pane gap leaves.
    ///
    /// [`EVEN_CANVAS_SPLIT`] on a fresh open. One number for both of the
    /// grid's layouts, because they are one pane drawing two ways: a reader
    /// who has moved the edge keeps it where they put it across a throw of the
    /// switch.
    canvas_split: f32,
    /// **Whether a chart's page is split in two**: the chart in one pane and
    /// the rows it reads in the pane beside it.
    ///
    /// Open on each document, because that pair is the page a data file opens
    /// as, and the dashboard comes back as that page wherever it is reached
    /// from. `split-canvas` closes it, closing the pane without focus, and
    /// opens it again (`split_again_closes_the_pane_without_focus`). The pair
    /// is drawn where [`MeridianApp::split_partner`] finds the other half.
    split_open: bool,
    /// **Which pane of the split has focus**: the chart's or the grid's. The
    /// canvas's latch holds the dashboard either way, so that what reads the
    /// latch (the spine's mark, the Outline's chips, the inspector) reads the
    /// page the reader is on, not the pane they last pressed in. A press in a
    /// pane moves it, and a frame on the chart's page that draws no split, or
    /// any frame off that page, puts it back on the chart.
    split_focus: crate::node_activity::NodeActivity,
    /// **Which way the grid pane draws the file** — its rows, its column
    /// list, or its columns as chart rows. See [`crate::app::GridLayout`].
    ///
    /// Latched here rather than on the document for the reason
    /// [`Self::canvas_holds`] is: it is a reader's choice, thrown by a control
    /// on the pane's own header band, and no document records it. A file opens
    /// on its rows.
    grid_layout: crate::app::GridLayout,
    /// **How the columns view orders its columns**, shared across the list,
    /// the chart rows, and the side list, and remembered per document.
    grid_sort: crate::app::GridSort,
    /// **Which x scale the columns view applies**, shared across the columns
    /// view and the side list, and remembered per document.
    grid_scale: crate::app::GridScale,
    /// The remembered-layout id of the currently open document, when the
    /// route that opened or saved it has one, so view changes update its
    /// [`Recent`] entry as well.
    open_doc_id: Option<String>,
    /// Columns expanded into full chart rows in the dashboard's list pane
    /// (ephemeral per-pane session state, never saved to the layout file).
    dashboard_open_columns: BTreeSet<String>,
    /// Columns expanded into full chart rows in each spine node's grid pane
    /// (ephemeral per-pane session state, never saved to the layout file).
    node_grid_open_columns: std::collections::BTreeMap<String, BTreeSet<String>>,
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
    /// The node whose rows the last move could not read, with why: what its
    /// pane says while the canvas stays on it.
    rows_unread: Option<(AssetId, String)>,
    /// The node a move to was refused, so the window does not ask for it again
    /// on every frame until the canvas leaves it.
    move_refused: Option<AssetId>,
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
    /// The front door's gallery textures, decoded once from the shipped
    /// thumbnail bytes on the first frame the door draws. Kept for the app's
    /// life: a `TextureHandle` is an `Arc`, and four small thumbnails are not
    /// worth a re-decode if the user comes back to an emptied window.
    door_thumbs: Vec<(&'static str, egui::TextureHandle)>,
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
    /// What a gallery card drew at its **foot**, by start id — the resting
    /// promise, or, on the card of a start whose sources are being fetched,
    /// [`crate::remote::Fetch::readout`]. Both readings are held off a drawn
    /// frame by `the_card_reads_what_has_arrived_against_the_declared_length`
    /// in `tests/remote_start.rs`.
    ///
    /// Recorded off the galley's own glyphs for the reason [`DoorRow`]'s
    /// fields are: the foot is the one line on a card whose text depends on
    /// what the window is doing rather than on the start, so a card recording
    /// one string and painting another is exactly the defect worth being able
    /// to see. Cleared on frames the door did not draw.
    door_card_feet: Vec<(&'static str, String)>,
    /// Which sections the front door drew, in the order it drew them, and
    /// where each one's heading landed.
    ///
    /// The order is the morph: a first run leads with Datasets because there
    /// is nothing else to lead with, and a door with recents leads with
    /// Protocols. Recorded rather than re-derived so a test asks the door
    /// what it drew instead of asking the layout what it should have drawn.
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
    /// place of [`DOOR_ENTRY_PROMISE`], and [`MeridianApp::draw`] polls this
    /// once a frame — see [`MeridianApp::open_start`] for why the fetch is not
    /// simply done inside the click.
    fetching: Option<PendingStart>,
    /// The saved Protocol opening on a worker, when one is: see [`OpeningProtocol`] and
    /// [`MeridianApp::poll_opening`]. Cleared when another document arrives first
    /// ([`Self::documents_changed`]), so an open the analyst moved on from does not land.
    opening: Option<OpeningProtocol>,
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
    /// Heap-allocated Downloaded assets state (list/inspect/action jobs and sheet transfers).
    assets_manager: Option<Box<downloaded_assets_state::AssetsManager>>,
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
    /// `(dir, step, revision)` already mirrored into
    /// `self.protocol.doc.step_values` in a settled state, avoiding per-frame
    /// clones once an answer has landed.
    step_values_mirrored: Option<(PathBuf, String, u64)>,
    /// How the Inspector rail stood before the key that asked the field at the
    /// grid's foot moved it to the operation panel, so Esc from the field puts
    /// it back. `None` when no key moved it, or the asking it moved the rail
    /// for has ended, however it ended ([`Self::sync_operation`]).
    rail_before_ask: Option<RailBeforeAsk>,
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
    pending_open: Option<(Vec<std::path::PathBuf>, crate::telemetry::events::OpenHow)>,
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
    open_writers: Vec<std::thread::JoinHandle<()>>,
    /// What unsaved maps added to their Protocols and must give back once the
    /// runs and open workers that may write into those folders finish: a draft
    /// that went while one did leaves the folder alone until then.
    choropleth_take_backs: Vec<(PathBuf, crate::boundaries::Written)>,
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
    /// The run state of each Protocol folder the door has drawn a row for, read from its newest
    /// whole run's record, with when that run was recorded: read the first time the row is drawn
    /// after the door is shown or after a run of this window's lands, so a frame reads no database
    /// or record it read on the frame before.
    door_runs: std::collections::HashMap<PathBuf, (RunState, Option<u64>)>,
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
    /// What raises a grant ask's panel in place of the Mac's, whose answer arrives on a later
    /// frame: a test's stand-in.
    grant_panel: Option<Box<crate::ask_grant::PanelAsker>>,
    /// What answers the panel that asks where the Protocols folder is, in place of the panel: a
    /// test's stand-in. Without one the panel is raised, where dialogs are allowed.
    protocols_asker: Option<Box<crate::ask_grant::ProtocolsAsker>>,
    /// Whether the door has checked for the Protocols folder this launch: it checks, and asks,
    /// once.
    protocols_folder_asked: bool,
    /// The Protocols folder to ask for after the frame, and what waits on it.
    protocols_folder_ask: Option<ProtocolsFolderThen>,
    /// The panel up for the Protocols-folder ask, while it is: its answer arrives on a later
    /// frame.
    protocols_panel: Option<ProtocolsPanel>,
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
    /// Where the title band drew the Share button on the last frame.
    share_rect: Option<egui::Rect>,
    /// The Share menu's rows as it drew them on the last frame it was open,
    /// each verb with its rect: a test hook, cleared when the menu closes.
    share_menu_drawn: Vec<(&'static str, egui::Rect)>,
    /// Where the title band drew the activity area on the last frame.
    activity_rect: Option<egui::Rect>,
    /// What the activity area said the last time it was drawn, and how wide that drew. The band
    /// leaves that width for it while it says the same thing: the area lays its words out as it
    /// draws, so its width is known only after. Anything else it has to say is first drawn unseen
    /// to be measured, so an area hidden for words too wide comes back when shorter ones fit, and
    /// words too wide are never painted over the band's other controls.
    activity_measured: Option<(TitleActivity, f32)>,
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
    typed: Option<TypedReads>,
    /// How long the statement must rest before it is read: [`TYPED_PAUSE`],
    /// unless a test set it.
    typed_pause: std::time::Duration,
    /// The text of the answer whose rows the grid shows, so the grid is handed
    /// a page only when a new one is read.
    typed_in_grid: Option<String>,
    /// The operation being made, on the window's side: its reads and what the status band says
    /// ([`operation_host`]).
    operation: operation_host::OperationHost,
    /// The recorded step whose model file was last read for the Editor, with its text, or `None`
    /// for a file that did not read ([`Self::step_sql_in_front`]).
    step_sql_read: Option<(String, Option<String>)>,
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
    /// The registry's `rename-chart` keystroke, read once.
    rename_chart_binding: Option<&'static str>,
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
    /// Where the last frame drew each command of the ribbon's row.
    ribbon_command_rects: Vec<(&'static str, egui::Rect)>,
    /// Where the last frame drew a row dropped from a collapsed ribbon, over
    /// the top of the canvas.
    ribbon_dropdown_rect: Option<egui::Rect>,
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
    /// Whether [`Self::apply_rail_defaults`] shut the navigator for panel
    /// tiles, so the next document opens it again.
    rails_shut_for_tiles: bool,
    /// Where the canvas's pane header drew its linked first crumb, the way
    /// back to every panel tile or to the model, on the last frame that drew one.
    crumb_link_rect: Option<egui::Rect>,
    /// What the canvas's pane header drew on the last frame.
    pane_header: Option<chrome::HeaderDrawn>,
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
        self.charts.column_profiles.stop_all();
        if let Some(typed) = &mut self.typed {
            typed.stop_all();
        }
        self.operation.stop_preview_workers();
        for count in &self.typed_counts {
            count.answer.stop();
        }
        if let Some(tiles) = &mut self.tiles {
            tiles.cancel_reload();
        }
    }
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
        let tiles = panel_tiles_of(boot.panels, boot.panels_problem);
        let mut doc = ChartDoc::new(boot.composed, chart_host);
        if let Some(live) = boot.live {
            doc.attach_live(live);
        }
        doc.spec_path = boot.spec_path;
        doc.wire_watch();
        if let Some(authored) = boot.authored {
            doc.set_authored(authored);
        }
        doc.set_stacked_tiles(boot.stacked_tiles);
        let model = ProtocolModel::new(boot.protocol, boot.flow);
        let mut app = Self::assemble(
            boot.focus,
            opened_id,
            layout,
            doc,
            ProtocolDoc::new(model, protocol_host),
            tiles,
            mode,
        );
        if let Some(index) = open_panel {
            app.open_panel_with_grid(index);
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
        let tiles = panel_tiles_of(boot.panels, boot.panels_problem);
        let mut doc = ChartDoc::headless(boot.composed);
        if let Some(live) = boot.live {
            doc.attach_live(live);
        }
        doc.spec_path = boot.spec_path;
        doc.wire_watch();
        if let Some(authored) = boot.authored {
            doc.set_authored(authored);
        }
        doc.set_stacked_tiles(boot.stacked_tiles);
        let model = ProtocolModel::new(boot.protocol, boot.flow);
        let mut app = Self::assemble(
            boot.focus,
            opened_id,
            layout,
            doc,
            ProtocolDoc::headless(model),
            tiles,
            mode,
        );
        if let Some(index) = open_panel {
            app.open_panel_with_grid(index);
        }
        app.queue_open_later(open_later);
        app
    }

    /// Assemble a window from its parts. `opened_id` is
    /// [`Boot::opened_id`] — the id, if the route that built the boot knew
    /// one, `layout` is consulted under to seed the grid pane's opening
    /// state; see that field's own docs for who sets it and why.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        focus: Option<String>,
        opened_id: Option<String>,
        mut layout: SavedLayout,
        mut chart_doc: ChartDoc,
        mut protocol_doc: ProtocolDoc,
        tiles: Option<PanelTiles>,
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

        if let Some(id) = focus {
            protocol_doc.model.select_id(id);
        }

        let charts = chart_registry();
        let protocol = protocol_registry();

        // The registry still lays CONTROLS out as a rail of the dock's own
        // `Slot::Rail` — that declaration stays app.rs's, untouched, so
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
        // Which way the grid pane opens for this document — the same lookup
        // `open_protocol_path` makes after `adopt_boot`, moved here so a
        // launch that boots straight onto a document (the args route, or a
        // remembered start with no spec named) restores it too, and not just
        // a click on the front door's own row. A boot with no id here — the
        // front door itself, a shipped fixture, a headless capture — opens on
        // the default; a document this file has no row for does the same,
        // because `grid_layout_of` answers `None` for one.
        let (grid_layout, grid_sort, grid_scale) = opened_id
            .as_deref()
            .map_or_else(Default::default, |id| read_grid_view(layout.live(), id));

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
        // declaration lives in `app.rs` and stays untouched, so the
        // registry-level assertions in `chart_contract.rs` keep passing. What
        // actually draws is swapped here, one map entry, right after
        // construction: an `InspectorPane` sharing a `Selection` cell with
        // the `ChartView` it sits in. See `crate::inspector`'s module docs.
        let inspector_selection = Selection::default();
        let inspector_table = TableHandle::default();
        let inspector_inspected = InspectedHandle::default();
        let inspector_commands = CommandsHandle::default();
        let inspector_retype = RetypeHandle::default();
        let inspector_sections = SectionHandle::default();
        let mut chart_items = charts.instantiate();
        chart_items.insert(
            charts.pane_key(CONTROLS),
            Box::new(
                InspectorPane::new(inspector_selection.clone(), inspector_table.clone())
                    .with_inspected(inspector_inspected.clone())
                    .with_commands(inspector_commands.clone())
                    .with_retype(inspector_retype.clone())
                    .with_sections(inspector_sections.clone()),
            ),
        );
        // The two documents' one join: what each tile is of. Done here rather
        // than in each constructor because all four of them land here, and the
        // pair has to be set together — a chart document carrying tile columns
        // with no table declared beside them would draw a column block that
        // could not say what the column belongs to.
        wire_columns(&mut chart_doc, &protocol_doc.model, &inspector_table);

        let mut app = Self {
            layout,
            charts: ChartView {
                doc: chart_doc,
                items: chart_items,
                inspector_selection,
                inspector_table,
                inspector_inspected,
                inspector_commands,
                inspector_retype,
                inspector_sections,
                column_profiles: ColumnProfiles::default(),
                grid_rows_profiles: ColumnProfiles::default(),
                shelf: ShelfHold::new(),
                draft: None,
                four_square: None,
                draft_stash: None,
                cell_picked: None,
            },
            protocol: ProtocolView {
                doc: protocol_doc,
                items: protocol.instantiate(),
            },
            model: None,
            mode,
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
            split_open: true,
            split_focus: crate::node_activity::NodeActivity::Chart,
            canvas_scroll: 0.0,
            side_list_scroll: 0.0,
            canvas_split,
            grid_layout,
            grid_sort,
            grid_scale,
            open_doc_id: opened_id,
            dashboard_open_columns: BTreeSet::new(),
            node_grid_open_columns: std::collections::BTreeMap::new(),
            // Reconciled from the documents on the next line, so the latch is
            // right before the first frame — a test that asks what a fresh
            // window holds should not have to draw one first.
            canvas_holds: CanvasHolds::Graph,
            graph_reached_from: None,
            moved: None,
            settled_canvas: CanvasHolds::Graph,
            unreached: None,
            rows_unread: None,
            move_refused: None,
            node_preview: preview_run::NodePreview::default(),
            table_sessions: crate::table_session::TableSessions::new(),
            focus_return: None,
            home_button: None,
            controls: Vec::new(),
            affordances: Vec::new(),
            door_thumbs: Vec::new(),
            mark: None,
            door_cards: Vec::new(),
            door_card_feet: Vec::new(),
            door_sections: Vec::new(),
            door_rows: Vec::new(),
            door_help: None,
            fetching: None,
            opening: None,
            landed: None,
            holding_opens: false,
            opens_on_a_worker: false,
            shelf_pages_on_a_worker: false,
            running: Vec::new(),
            asset_runs: Vec::new(),
            asset_check: asset_gate::OpenCheck::default(),
            missing_packs: None,
            assets_manager: None,
            unrecorded_failures: std::collections::BTreeMap::new(),
            run_clock: None,
            landing: None,
            landing_reload: None,
            runner: None,
            descriptions: None,
            step_descriptions: None,
            step_values_revision: 0,
            step_values_manifest_mark: None,
            step_values_mirrored: None,
            rail_before_ask: None,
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
            choropleth_take_backs: Vec::new(),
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
            grant_panel: None,
            protocols_asker: None,
            protocols_folder_asked: false,
            protocols_folder_ask: None,
            protocols_panel: None,
            grant_report_only: false,
            grant_round: None,
            refused: Vec::new(),
            refusal_asked: Vec::new(),
            choose_rect: None,
            run_rect: None,
            share_rect: None,
            share_menu_drawn: Vec::new(),
            activity_rect: None,
            activity_measured: None,
            location_pick_requested: false,
            dialogs_allowed: false,
            overlay: None,
            typed: None,
            typed_pause: TYPED_PAUSE,
            typed_in_grid: None,
            operation: operation_host::OperationHost::new(),
            step_sql_read: None,
            view_recorded_as: None,
            typed_where_in_grid: None,
            typed_profile_in_grid: None,
            typed_counts: Vec::new(),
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
            rename_chart_binding: brightfield_keys::registry()
                .iter()
                .find(|v| v.longname == chart_rename_sheet::RENAME_CHART)
                .and_then(brightfield_keys::VerbEntry::primary_key),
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
            ribbon_command_rects: Vec::new(),
            ribbon_dropdown_rect: None,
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
            share_dialog_drawn: None,
            palette_place: None,
            hovered_plot: None,
            exports_dir: None,
            nav_bindings: navigation_bindings(),
            grid_bindings: grid_bindings(),
            versions_hold: false,
            frecency: crate::palette_history::load(),
            notifications: NotificationLayer::new(),
            last_chart_fault: None,
            diagnostic_banners: Vec::new(),
            toasts: ToastLayer::new(),
            refusal_title: None,
            rail: chrome::StatusDrawn::default(),
            graph_yank: None,
            // In place before the reconcile and the rail defaults below, so
            // the one pass of each sees them.
            tiles,
            rails_shut_for_tiles: false,
            crumb_link_rect: None,
            pane_header: None,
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
        // What the canvas holds, before the first frame and from the same two
        // documents the arrangement above was derived from.
        app.reconcile_canvas_holds();
        // A standalone chart opens as one pane; a Protocol opens split.
        app.split_open = !app.is_standalone_chart();
        // The two rails' state before the first frame, from the document this
        // window was built over — the same derivation `documents_changed`
        // runs on a later document swap.
        app.apply_rail_defaults();
        app.say_folder_refused();
        app.say_reading_refused();
        app.say_refused(Ask::Now);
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
        self.charts.draft_stash = None;
        self.charts.cell_picked = None;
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
    /// chip: the bare-key grammar feed, the status band's centre key line and
    /// choice of which document's panes to report, the canvas head's counts,
    /// the window title and the title band's flow toggle. That is the point —
    /// the graph on the canvas is the graph on the canvas however it got there,
    /// and a band that answered the old question would be describing the
    /// document that is not being drawn.
    #[must_use]
    pub fn graph_on_canvas(&self) -> bool {
        matches!(self.canvas_holds, CanvasHolds::Graph)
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
        // A Protocol's panel tiles, or the panel opened from one, hold the
        // canvas: the graph lists in the rail and is nobody's canvas here.
        if self.tiles.is_some() {
            self.canvas_holds = CanvasHolds::Chart;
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
            CanvasHolds::Graph | CanvasHolds::Chart => false,
        };
        let held = match &self.canvas_holds {
            CanvasHolds::Graph => self.graph_reached_from.as_ref().is_some_and(still_there),
            holds => still_there(holds),
        };
        if !held {
            self.graph_reached_from = None;
            self.canvas_holds = opening_canvas(model.held_chart().cloned(), table);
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
        // A Protocol opening on a worker is dropped the same way: its channel goes with it, and
        // the document the worker builds is dropped on that thread. So is one that landed and
        // waits on the close question: the window has moved on from the question it asked.
        self.drop_opening();
        self.drop_landed();
        // The statement form has no scrim, so an opener can be clicked while
        // it stands, and what was typed was read against the old file. The
        // form closes and its reads and counts go with it
        // (`opening_another_document_closes_the_form_and_drops_what_was_typed`
        // in `tests/typed_sql_keep.rs`).
        if matches!(self.overlay, Some(Overlay::Statement(_))) {
            self.overlay = None;
        }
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
        // The places were the document that left; the next frame's
        // `sync_places` opens the arriving one's from its canvas
        // (`opening_another_file_closes_the_places_of_the_one_before`).
        self.places.clear();
        self.protocol.doc.invalidate_rail_graph();
        self.teaching = None;
        // A document arriving holds the table it opened as. A preview under
        // way runs on, and lands on nothing.
        self.moved = None;
        self.unreached = None;
        self.move_refused = None;
        self.notifications
            .dismiss(NotificationId::new(node_move::MOVE_BANNER));
        self.trust_folder_menu_open = false;
        self.trust_folder_menu_anchor = None;
        self.pending_foot_ask = None;
        self.node_preview.document_changed();
        self.bump_step_values_revision();
        self.table_sessions.drop_all();
        self.sync_table_sessions_type_source();
        self.reconcile_canvas_holds();
        // Each document opens on its own page: a Protocol starts split, and a
        // standalone chart starts as one pane until Split is asked for.
        self.split_open = !self.is_standalone_chart();
        self.split_focus = crate::node_activity::NodeActivity::Chart;
        // The ledger and inspector rails' collapsed default, and which
        // inspector pane the caret opens on — re-derived here so a document
        // swap through `land_start`, `adopt_boot` or `open_home` gives the
        // rails the same read a fresh construction does. Before this call
        // joined `documents_changed`, `open_home` skipped it: a window that
        // had opened a many-step Protocol and then went Home kept that
        // Protocol's open rail standing over an empty document it has no
        // step to summarise.
        self.apply_rail_defaults();
        self.say_folder_refused();
        self.say_reading_refused();
        self.say_refused(Ask::Now);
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
    /// same documents. It matters that they agree: `main` hands `Boot::title`'s
    /// answer to `eframe::run_native`, and the runtime `ViewportCommand::Title`s
    /// in the workspace — in `open_start` and `open_home` — re-title from this
    /// same method, so a restored session that reaches neither keeps
    /// `Boot::title`'s answer.
    /// `a_restored_session_is_titled_for_the_surface_it_draws` asserts the
    /// agreement rather than either answer, because a literal on both sides
    /// would go on matching itself after either drifted.
    ///
    /// **It carries [`UNSAVED_MARK`] after the subject when the chart document
    /// holds an edit its file does not** — a tile's scale or normalise switch
    /// thrown since the file was opened. The mark follows the document, not
    /// the canvas: the graph on the canvas is another view of a window whose
    /// chart is still unsaved. The front door has no document to hold an
    /// edit, and going Home replaces the chart document, which clears it.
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
        self.charts.doc.has_unsaved_work() || self.editor_unsaved() || self.model_draft_unsaved()
    }

    /// Whether the model pane holds what its file and the Protocol's tables do not yet: an edit
    /// in its file view not yet read or refused when it was, or a model read from one that no run
    /// has followed.
    fn model_draft_unsaved(&self) -> bool {
        self.model
            .as_ref()
            .is_some_and(|m| m.doc.file_edit_unsaved() || m.doc.run_waiting())
    }

    /// Settle the model pane's draft, as Save does ([`crate::model_pane::ModelPane::save_draft`]),
    /// answering whether it was settled. A draft that does not read, or a run that fails, is said
    /// in a banner.
    fn save_model_draft(&mut self, ctx: &egui::Context) -> bool {
        if !self.model_draft_unsaved() {
            return true;
        }
        let Some(model) = self.model.as_mut() else {
            return true;
        };
        match model.doc.save_draft() {
            Ok(()) => true,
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
    fn keep_model_draft(&self) -> Result<(), String> {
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

    /// Whether the YAML editor's buffer holds edits its file does not, as the
    /// editor itself says it in its pane's subject.
    fn editor_unsaved(&self) -> bool {
        self.charts
            .items
            .get(&PaneKey::new(EDITOR))
            .is_some_and(|editor| {
                editor.describe(&self.charts.doc).dirty == brightfield_workbench::Dirty::Edited
            })
    }

    /// The YAML editor's file name, as its pane names it, while its buffer is
    /// unsaved.
    fn editor_unsaved_name(&self) -> Option<String> {
        self.editor_unsaved().then(|| {
            self.charts
                .items
                .get(&PaneKey::new(EDITOR))
                .map(|editor| editor.describe(&self.charts.doc).title)
                .unwrap_or_default()
        })
    }

    /// Perform `verb` on the YAML editor wherever it is, drawn or not, and
    /// drop what it asks of the window: the window is the caller, and does
    /// what follows itself.
    fn perform_on_editor(&mut self, verb: &'static str) {
        let key = PaneKey::new(EDITOR);
        let Some(editor) = self.charts.items.get_mut(&key) else {
            return;
        };
        let mut requests = Vec::new();
        // Not a tile's draw, so the widget ids hang off a fixed tile, as the model pane's do.
        let mut cx = brightfield_workbench::ItemCtx::new(
            self.mode,
            key,
            egui_tiles::TileId::from_u64(0),
            false,
            &mut requests,
        );
        let _ = editor.perform(&mut self.charts.doc, Verb::new(verb), &mut cx);
    }

    /// **Save the YAML editor's buffer when it holds edits its file does not,
    /// whether or not the editor has the keyboard**: the first half of Cmd+S,
    /// answering whether the save may go on to the Protocol.
    ///
    /// The save is the window's, made away from the editor, so it never
    /// confirms an overwrite of a change made to the file on disk: only the
    /// editor's own Cmd+S, with its warning in view, does that. A buffer that
    /// was not written, over such a change, a file the editor never read, or a
    /// write that failed, is said in a banner, and the save stops there.
    fn save_editor_buffer(&mut self) -> bool {
        use crate::editor::SaveReport;
        let banner = NotificationId::new(EDITOR_NOT_SAVED_BANNER);
        if !self.editor_unsaved() {
            return true;
        }
        let name = self.editor_unsaved_name().unwrap_or_default();
        self.charts.doc.ask_editor_save();
        self.perform_on_editor("save-spec");
        let why = match self.charts.doc.take_editor_save_report() {
            None
            | Some(
                SaveReport::Written
                | SaveReport::ForcedWrite
                | SaveReport::Unchanged
                | SaveReport::NoFile,
            ) => {
                self.notifications.dismiss(banner);
                return true;
            }
            Some(SaveReport::ConflictArmed) => format!(
                "{name} changed on disk since the editor read it. Save it from the editor to \
                 overwrite that change."
            ),
            Some(SaveReport::RefusedUnseeded) => format!(
                "{name} could not be read when the editor opened it, so the editor will not \
                 write over it."
            ),
            Some(SaveReport::Failed(e)) => format!("{name} could not be written: {e}."),
        };
        self.notifications.raise(
            Notification::new(
                banner,
                Severity::Error,
                "The YAML editor's buffer was not saved",
            )
            .body(why),
        );
        false
    }

    /// Put a fresh YAML editor in the old one's place, which drops its
    /// buffer: what a close without saving does to the buffer once it is kept,
    /// when the window then holds something else.
    fn drop_editor_buffer(&mut self) {
        if let Some(editor) = self.charts.items.get_mut(&PaneKey::new(EDITOR)) {
            *editor = Box::new(crate::editor::EditorPane::new());
        }
        self.charts.doc.set_editor_buffer(None);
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
        if self.tiles.is_some() {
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

    /// **The columns of `table`, profiled**: the file's own table's from its
    /// profile, and any other's once it has been read.
    ///
    /// A table a later step makes is profiled on a worker the first time it is
    /// asked about, and kept against its content hash and the steps it is made
    /// through ([`crate::column_profiles::ProfileKey`]); `None` until the read
    /// has an answer, and for a table whose columns could not be read.
    pub fn column_facts_for(&mut self, table: &str) -> Option<&[crate::one_step::ColumnFacts]> {
        let model = &self.protocol.doc.model;
        if model
            .source()
            .is_some_and(|source| source.name.eq_ignore_ascii_case(table))
        {
            return Some(self.protocol.doc.model.columns());
        }
        match self.column_profile_for(
            table,
            ProfileAsk::Read {
                for_inspector: false,
            },
        ) {
            ProfileRead::Read(columns) => self.charts.column_profiles.kept(&columns),
            ProfileRead::Reading | ProfileRead::Failed(_) => None,
        }
    }

    /// Where the profile of `table` stands, starting its read under `ask`
    /// unless a profile is kept for it or a read of it is under way. See [`Self::column_facts_for`].
    fn column_profile_for(&mut self, table: &str, ask: ProfileAsk) -> ProfileRead {
        let Some(source) = self.typed_source(None) else {
            return ProfileRead::Failed(PREVIEW_REQUIRES_DATA_FILE.to_string());
        };
        let model = &self.protocol.doc.model;
        let hash = model
            .node_of_step_table(table)
            .and_then(|node| model.content_hash_of(node));
        let key = ColumnProfiles::key(table, hash, &source);
        let profiles = &mut self.charts.column_profiles;
        match ask {
            // Until the inspector draws the table, nothing is read, and what
            // it will draw first is the reading line.
            ProfileAsk::Peek => profiles.peek(&key).unwrap_or(ProfileRead::Reading),
            ProfileAsk::Read { for_inspector } => profiles.read(
                key,
                &source,
                &self.charts.doc.preview_hooks().beside_the_grid(),
                for_inspector,
            ),
        }
    }

    /// **Measure the grid's columns over the rows its `where` keeps**, so the
    /// header band's counts, ranges and histograms describe the rows the grid
    /// shows. The rows are read as a preview reads a step's table: the data
    /// file loaded on a connection of its own, the condition kept as one more
    /// step, and that table profiled on a worker, under the preview's limits.
    /// After a move to another node, the file loaded is the copy of that
    /// node's rows the grid reads, under the casts its session read it
    /// through ([`Self::moved_source`]).
    /// An answer is kept against the condition and the file, so returning to
    /// a condition already read reads nothing.
    ///
    /// With no condition, the band describes the whole table again. A read
    /// that cannot be made (a file over the preview's size, a condition
    /// DuckDB refuses, a read that runs out of time) leaves the band on the
    /// whole table's figures, and is not read again until the condition or
    /// the file changes.
    fn follow_grid_condition(&mut self, ctx: &egui::Context) {
        let condition = self
            .charts
            .doc
            .grid_view()
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        let Some(condition) = condition else {
            self.charts.doc.clear_grid_rows_facts();
            // A condition kept again after this is a fresh ask, and a read
            // of the one cleared stops rather than holding the preview gate.
            self.charts.grid_rows_profiles.stop_the_inspectors();
            return;
        };
        if self.charts.doc.column_facts().is_empty() {
            return;
        }
        // The rows the grid reads: the file's own table under the window's
        // casts, or after a move the copy of the moved-to node's rows under
        // the casts its session read them through. A model's join is held by
        // no file, and keeps its own figures.
        let in_join = self.model.as_ref().is_some_and(|m| m.in_grid.is_some());
        let source = if in_join {
            None
        } else if self.has_moved() {
            self.moved_source()
        } else {
            self.typed_source(None)
        };
        let Some(source) = source else {
            self.charts.doc.clear_grid_rows_facts();
            self.charts.grid_rows_profiles.stop_the_inspectors();
            return;
        };
        let mut key = ColumnProfiles::key(&source.root_table, None, &source);
        key.chain.1.push((
            GRID_ROWS_TABLE.to_string(),
            brightfield_engine::PreviewOp::Where(condition.clone()),
        ));
        key.table = GRID_ROWS_TABLE.to_string();
        let hooks = self.charts.doc.preview_hooks().beside_the_grid();
        // Asked as the inspector asks, once per frame for what it shows: a
        // refusal that may pass, such as running out of time, is read again
        // only when the condition or the file changes, not on every frame.
        match self.charts.grid_rows_profiles.read_profiles(
            key,
            &source,
            &hooks,
            true,
            Some(ctx.clone()),
        ) {
            PreviewProfilesRead::Read(table) => {
                if self.charts.doc.grid_band_condition() != Some(condition.as_str()) {
                    self.charts
                        .doc
                        .set_grid_rows_profile(condition, &table.profiles);
                }
            }
            PreviewProfilesRead::Reading => {}
            PreviewProfilesRead::Failed(_) => self.charts.doc.clear_grid_rows_facts(),
        }
    }

    /// Whether the grid's band is waiting on a read of the rows its `where`
    /// keeps.
    #[doc(hidden)]
    #[must_use]
    pub const fn grid_rows_profile_under_way(&self) -> bool {
        self.charts.grid_rows_profiles.is_reading()
    }

    /// Whether the inspector is describing a step's table whose columns it
    /// has not yet had: it draws the reading line in their place.
    #[doc(hidden)]
    #[must_use]
    pub fn inspector_awaits_columns(&self) -> bool {
        self.charts
            .inspector_inspected
            .get()
            .is_some_and(|inspected| inspected.columns == ProfileRead::Reading)
    }

    /// Whether a column profile is being read.
    #[doc(hidden)]
    #[must_use]
    pub const fn column_profile_under_way(&self) -> bool {
        self.charts.column_profiles.is_reading()
    }

    /// How many column profiles the window has started reading.
    #[doc(hidden)]
    #[must_use]
    pub const fn column_profiles_started(&self) -> usize {
        self.charts.column_profiles.started()
    }

    /// What a selected column of `table` belongs to: the step that makes it,
    /// that step's kind and its state, read from the Protocol's model.
    #[must_use]
    pub fn column_table_for(&self, table: &str) -> Option<crate::inspector::ColumnTable> {
        let model = &self.protocol.doc.model;
        let node = model.node_of_step_table(table)?;
        model.column_table(node)
    }

    /// The table the inspector describes this frame, when the canvas holds
    /// one a step after the load makes: what makes it, and its columns as far
    /// as they have been read. The file's own table is described by its
    /// tiles, so it is not among them.
    ///
    /// The columns are read only once the inspector has drawn the table
    /// (`asked`), and a read the inspector started is stopped once the canvas
    /// no longer holds a table to describe, so the grid's own reads of the
    /// table in view do not wait behind it.
    fn inspected_table(&mut self, asked: bool) -> Option<InspectedTable> {
        let model = &self.protocol.doc.model;
        let table = self
            .protocol
            .doc
            .canvas_holds
            .node()
            .filter(|node| model.table() != Some(*node) && model.is_viewable(node))
            .and_then(|node| model.column_table(node));
        let Some(table) = table else {
            self.charts.column_profiles.stop_the_inspectors();
            return None;
        };
        let ask = if asked {
            ProfileAsk::Read {
                for_inspector: true,
            }
        } else {
            ProfileAsk::Peek
        };
        let columns = self.column_profile_for(&table.table, ask);
        Some(InspectedTable { table, columns })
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
            return "Inspector".to_string();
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
    /// trailing end, open or collapsed, read through
    /// [`crate::protocol::ProtocolModel::latest_log_entry`].
    ///
    /// While a run is streaming step completions, this is the newest finished
    /// step's line. Once the run lands, it returns to the run's state (or, for
    /// a run that wrote no record, the log's last line). It is drawn in both
    /// the collapsed and the open console: the entry is as true with the
    /// console open as with it shut, and a line that came and went with the
    /// caret would read as a property of the caret.
    #[must_use]
    pub fn latest_log_entry(&self) -> Option<String> {
        self.protocol.doc.model.latest_log_entry()
    }

    /// Where the subject sits, most general first: what the window's title
    /// and the graph canvas's head name it by.
    ///
    /// One arm per [`CanvasHolds`] — a bool cannot tell `View` from `Chart`,
    /// and the two read differently: a view of a node names the file that fed
    /// it, the step, the node and the view (`ProtocolModel::view_crumbs`); a
    /// dashboard names the table's file, step and name, then itself as the
    /// node (`ProtocolModel::dashboard_crumbs`); the graph names itself, and the
    /// graph canvas head's counts (`Self::header_counts`) say the rest; a
    /// chart has no drill state, so its crumb line is the window's title,
    /// which is also the fallback for a view whose node the graph no longer
    /// knows.
    fn crumb_line(&self) -> Vec<String> {
        // The model's rows open in the grid: the model, then what the grid holds.
        if let Some(showing) = self.model.as_ref().and_then(|m| m.in_grid.clone()) {
            return vec!["Model".to_string(), showing];
        }
        // A Protocol's panel open from its tile: the Protocol, then the panel.
        if let Some(tiles) = &self.tiles {
            let protocol = format!("Protocol \u{b7} {}", tiles.name());
            let open = tiles.panels().and_then(|panels| {
                let tile = panels.tiles.get(tiles.selected()?)?;
                Some(crate::panel_tiles::panel_name(&tile.file))
            });
            return match open {
                Some(panel) => vec![protocol, panel],
                None => vec![protocol],
            };
        }
        match self.canvas_holds() {
            CanvasHolds::Graph => vec!["Protocol".to_string()],
            CanvasHolds::View { node, view } => self
                .protocol
                .doc
                .model
                .view_crumbs(node, *view)
                .unwrap_or_else(|| vec![self.subject_title()]),
            CanvasHolds::Dashboard { node, .. } => self
                .protocol
                .doc
                .model
                .dashboard_crumbs(node)
                .unwrap_or_else(|| vec![self.subject_title()]),
            // A draft names the table it reads, then itself.
            CanvasHolds::Draft { table } => self.draft_crumbs(table),
            CanvasHolds::Chart => vec![self.subject_title()],
        }
    }

    /// The crumbs the canvas's pane header names its node with, most general
    /// first: the step that made the node, then the node (`rank › ranking`).
    ///
    /// A Protocol's panel open from its tile reads the Protocol, then the
    /// panel; the model's rows open in the grid read the model, then what the
    /// grid holds. In both the first crumb is the way back, as a link. The
    /// graph and the tiles draw no pane header, so they have no crumbs here:
    /// the graph's head names it and [`Self::header_counts`] says the rest.
    fn header_crumb_line(&self) -> Vec<Crumb> {
        self.header_crumb_line_for(&self.canvas_holds)
    }

    /// [`Self::header_crumb_line`] for a pane holding `holds`.
    fn header_crumb_line_for(&self, holds: &CanvasHolds) -> Vec<Crumb> {
        if let Some(showing) = self.model.as_ref().and_then(|m| m.in_grid.clone()) {
            return vec![
                Crumb::new("Model").linked("Back to the model"),
                Crumb::new(showing),
            ];
        }
        if let Some(tiles) = &self.tiles {
            let open = tiles.panels().and_then(|panels| {
                let tile = panels.tiles.get(tiles.selected()?)?;
                Some(crate::panel_tiles::panel_name(&tile.file))
            });
            return match open {
                Some(panel) => vec![
                    Crumb::new(format!("Protocol \u{b7} {}", tiles.name()))
                        .linked("Back to every panel"),
                    Crumb::new(panel),
                ],
                None => Vec::new(),
            };
        }
        let model = &self.protocol.doc.model;
        let labels = match holds {
            CanvasHolds::Graph => Vec::new(),
            CanvasHolds::View { node, .. } | CanvasHolds::Dashboard { node, .. } => model
                .header_crumbs(node)
                .unwrap_or_else(|| vec![self.subject_title()]),
            CanvasHolds::Draft { table } => self.draft_crumbs(table),
            CanvasHolds::Chart => vec![self.subject_title()],
        };
        labels.into_iter().map(Crumb::new).collect()
    }

    /// The labels of the crumbs the canvas's pane header draws — a test hook,
    /// for the reason [`Self::spine_rows`] is. A test proving what the header
    /// painted reads the galleys inside [`Self::pane_header`]'s rects.
    #[must_use]
    pub fn header_crumbs(&self) -> Vec<String> {
        self.header_crumb_line()
            .into_iter()
            .map(|crumb| crumb.label)
            .collect()
    }

    /// The graph's own counts, which its head draws at its right end while
    /// the graph holds the canvas — `None` on a view of a node or a chart,
    /// whose pane header ends with the node's kind and size instead.
    #[must_use]
    pub fn header_counts(&self) -> Option<String> {
        self.graph_on_canvas()
            .then(|| self.protocol.doc.model.graph_counts())
    }

    /// What the canvas's pane header says of the node on the canvas: its
    /// crumbs, its activities with the one shown, and its kind and size.
    #[must_use]
    pub fn canvas_header(&self) -> NodeHeader {
        self.canvas_header_for(&self.canvas_holds)
    }

    /// What the pane header of a canvas pane holding `holds` says of its node:
    /// [`Self::canvas_header`] for the pane with focus, and for the other half
    /// of a split, its own.
    #[must_use]
    pub fn canvas_header_for(&self, holds: &CanvasHolds) -> NodeHeader {
        let breadcrumb = self.header_crumb_line_for(holds);
        let shown = if self.model.as_ref().is_some_and(ModelDoc::shown) {
            Some(crate::node_activity::NodeActivity::Model)
        } else {
            match holds {
                CanvasHolds::View {
                    view: NodeView::Grid,
                    ..
                } => Some(crate::node_activity::NodeActivity::Grid),
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } => {
                    Some(crate::node_activity::NodeActivity::Chart)
                }
                CanvasHolds::Graph | CanvasHolds::Chart => None,
            }
        };
        let offers = crate::node_activity::offers(self);
        let activities = shown
            .and_then(|shown| offers.iter().position(|offer| offer.activity == shown))
            .map(|selected| {
                let choices = offers
                    .iter()
                    .map(|offer| ActivityChoice {
                        label: offer.activity.label(),
                        verb: Verb::new(offer.verb),
                        keystroke: activity_keycap(offer.verb),
                        unavailable: offer.unavailable.clone(),
                    })
                    .collect();
                (choices, selected)
            });
        let held_rows = self.charts.doc.composed.rows.map(|rows| rows.total);
        let model = &self.protocol.doc.model;
        let size_note = match holds {
            CanvasHolds::View { node, .. } | CanvasHolds::Dashboard { node, .. }
                if self.tiles.is_none() && !self.model_behind_grid() =>
            {
                model.size_note(node, held_rows)
            }
            _ => None,
        };
        let is_ran_step_grid = matches!(
            holds,
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } if self.tiles.is_none()
                && !self.model_behind_grid()
                && self.charts.doc.grid_preview().is_none()
                && (self.holds_ran_node(node)
                    || (model.source().is_some_and(|s| s.through_arc)
                        && model.table() == Some(node)))
        );
        let state_note = match holds {
            CanvasHolds::View { node, .. }
            | CanvasHolds::Dashboard { table: node, .. }
            | CanvasHolds::Draft { table: node }
                if self.tiles.is_none() && !self.model_behind_grid() =>
            {
                let stale = model.node_stale_state(node);
                let ran_time = is_ran_step_grid.then(|| self.recorded_run_time()).flatten();
                match (stale, ran_time) {
                    (Some(state), Some((when, _))) => {
                        Some((format!("{} \u{b7} {when}", state.label()), state.tone()))
                    }
                    (Some(state), None) => Some((state.label().to_string(), state.tone())),
                    (None, Some((when, age))) => {
                        Some((format!("{when} \u{b7} {age}"), Tone::Neutral))
                    }
                    (None, None) => None,
                }
            }
            _ => None,
        };
        NodeHeader {
            breadcrumb,
            activities,
            size_note,
            state_note,
            titled: matches!(holds, CanvasHolds::Dashboard { .. }),
        }
    }

    /// What the canvas's pane header did on the last frame this window drew:
    /// where each crumb, the switcher and the size note landed. `None` on a
    /// frame whose canvas drew no node's header (the graph, the tiles).
    #[must_use]
    pub fn pane_header(&self) -> Option<&chrome::HeaderDrawn> {
        self.pane_header.as_ref()
    }

    /// The content box the DAG canvas pane was handed by the last frame this
    /// window drew, or `None` if it has not drawn one.
    #[must_use]
    pub fn canvas_viewport(&self) -> Option<egui::Rect> {
        self.protocol.doc.viewport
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
    /// The plot rects the composition produced, moved by the origin of the
    /// view that drew each one — so a caller can ask which pane a tile was
    /// drawn in, and where in it, without repeating the page arithmetic.
    /// Empty on a frame that presented no raster.
    ///
    /// **A page drawn in two views has two origins.** The canvas's pane group
    /// draws one page across two panes, of which the column is the one that
    /// scrolls, so a plot standing there is on the screen at the moved origin —
    /// see [`crate::app::PaneViews`], and
    /// `a_wheel_over_the_column_moves_the_column_and_leaves_the_map_where_it_was`
    /// for what a frame answers. Which view a plot is in is read off the
    /// second view's own containment rule —
    /// [`crate::app::PaneViews::second_draws`] — rather than off the plot's
    /// index, and the placement through
    /// [`crate::app::plot_window_rect`], which is the one expression the
    /// chrome drawn on a tile is placed by as well. A *pointer* is placed by
    /// [`crate::app::PaneViews::moved_at`] instead, which is a rect test and
    /// can answer that there is no page there at all; a plot below the fold is
    /// still the column's, and that difference is the reason there are two
    /// rules rather than one.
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
            .enumerate()
            .map(|(i, plot)| self.charts.doc.plot_window_rect_at(page, i, plot))
            .collect()
    }

    /// How far the canvas's pane group has scrolled its column, in logical
    /// points — zero on every window with room for the whole of it.
    ///
    /// Read back so a test can hold the column's tiles to the offset the frame
    /// actually applied rather than to a number it typed, which is the only
    /// form in which "the wheel moved the column and not the map" is an
    /// assertion about this window rather than about arithmetic.
    #[must_use]
    pub const fn canvas_scroll(&self) -> f32 {
        self.canvas_scroll
    }

    /// **Where the edge between the hero pane and the grid pane stands**, as
    /// the hero's share of the room between them — [`EVEN_CANVAS_SPLIT`] on a
    /// fresh open.
    #[must_use]
    pub const fn canvas_split(&self) -> f32 {
        self.canvas_split
    }

    /// **Which way the reader chose to lay the grid out** — the state the
    /// switch on its header band is in. The layout the grid is drawn in can
    /// differ from it; [`Self::drawn_grid_layout`] answers that.
    #[must_use]
    pub const fn grid_layout(&self) -> crate::app::GridLayout {
        self.grid_layout
    }

    /// Put the grid pane in `layout`, as a throw of the switch on its header
    /// band does from the next frame on. For a capture whose script is fixed
    /// before the window lays out, and so cannot aim a click at the switch.
    pub fn set_grid_layout(&mut self, layout: crate::app::GridLayout) {
        self.take_grid_layout(layout, None);
    }

    /// Put the grid in `layout`. **The foot row is drawn only in the rows
    /// layout**, so a field of it being asked is put back as Esc puts it back
    /// when the grid leaves that layout, rail and all, rather than left asking
    /// where no band draws it. `ctx`, when there is one, takes the keyboard
    /// back from the field.
    fn take_grid_layout(&mut self, layout: crate::app::GridLayout, ctx: Option<&egui::Context>) {
        if self.drawn_as(layout) != crate::app::GridLayout::Rows
            && self.charts.doc.foot_asking().is_some()
        {
            if let (Some(field), Some(ctx)) = (self.charts.doc.foot_cancel(), ctx) {
                ctx.memory_mut(|m| m.surrender_focus(field.id()));
            }
            self.restore_rail_after_ask();
        }
        if self.grid_layout != layout {
            self.grid_layout = layout;
            self.sync_open_doc_grid_view();
        }
    }

    /// How the columns view orders its columns for the open document.
    #[must_use]
    pub const fn grid_sort(&self) -> crate::app::GridSort {
        self.grid_sort
    }

    /// Set the columns view sort for the open document and record it on its
    /// remembered entry when one exists.
    pub fn set_grid_sort(&mut self, sort: crate::app::GridSort) {
        if self.grid_sort != sort {
            self.grid_sort = sort;
            self.sync_open_doc_grid_view();
        }
    }

    /// Which x scale the columns view applies for the open document.
    #[must_use]
    pub const fn grid_scale(&self) -> crate::app::GridScale {
        self.grid_scale
    }

    /// Set the columns view x scale for the open document and record it on its
    /// remembered entry when one exists.
    pub fn set_grid_scale(&mut self, scale: crate::app::GridScale) {
        if self.grid_scale != scale {
            self.grid_scale = scale;
            self.sync_open_doc_grid_view();
        }
    }

    fn sync_open_doc_grid_view(&mut self) {
        if let Some(id) = self.open_doc_id.as_deref() {
            self.layout.live_mut().record_grid_view(
                id,
                self.grid_layout,
                self.grid_sort,
                self.grid_scale,
            );
        }
    }

    fn restore_grid_view(&mut self, id: &str) {
        let (layout, sort, scale) = read_grid_view(self.layout.live(), id);
        self.grid_layout = layout;
        self.grid_sort = sort;
        self.grid_scale = scale;
        self.open_doc_id = Some(id.to_string());
        self.dashboard_open_columns.clear();
        self.node_grid_open_columns.clear();
        self.side_list_scroll = 0.0;
    }

    fn reset_grid_view(&mut self) {
        self.grid_layout = Default::default();
        self.grid_sort = Default::default();
        self.grid_scale = Default::default();
        self.open_doc_id = None;
        self.dashboard_open_columns.clear();
        self.node_grid_open_columns.clear();
        self.side_list_scroll = 0.0;
    }

    /// **The layout the grid is drawn in**, which can differ from the one
    /// chosen ([`Self::grid_layout`]). The transposed layout reads the page's column
    /// of tiles as rows, so any document with no tile column draws its grid as
    /// a table whichever layout is chosen; the choice is kept for the next
    /// document that has one. The foot row, the keys that open it and the
    /// ledger's opening height all follow this, not the choice.
    #[must_use]
    pub fn drawn_grid_layout(&self) -> crate::app::GridLayout {
        self.drawn_as(self.grid_layout)
    }

    /// Whether the grid is currently showing rows for a draft operation or a
    /// live SQL statement rather than the held table or an unrun step preview.
    fn has_typed_grid_rows(&self) -> bool {
        self.making_grid_step().is_some()
            || self
                .charts
                .doc
                .grid_preview()
                .is_some_and(crate::data_grid::GridPreview::is_typed)
            || (matches!(self.overlay, Some(Overlay::Statement(_)))
                && self
                    .typed
                    .as_ref()
                    .and_then(|typed| typed.shown())
                    .is_some_and(|answer| self.typed_where(answer).is_none()))
    }

    /// The layout the grid would be drawn in were `layout` chosen.
    fn drawn_as(&self, layout: crate::app::GridLayout) -> crate::app::GridLayout {
        if self.has_typed_grid_rows() {
            return crate::app::GridLayout::Rows;
        }
        if self.preview_request().is_some() {
            return layout;
        }
        if self.charts.doc.tile_columns().is_empty() {
            crate::app::GridLayout::Rows
        } else {
            layout
        }
    }

    /// What the canvas's pane group drew in the last frame — the panes, their
    /// header bands and their content rects.
    ///
    /// Empty on a frame the canvas drew one pane, which is every frame whose
    /// document is one picture rather than a generated dashboard.
    #[must_use]
    pub const fn canvas_panes(&self) -> &CanvasPanes {
        &self.canvas_panes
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

    /// **The join curves the navigator rail's spine drew in its gutter in the
    /// last frame**, one per join its model makes, read off the frame for the
    /// reason [`Self::spine_rows`] is. Empty on a Protocol whose model joins no
    /// two of its tables, and on a frame that drew no spine.
    #[must_use]
    pub fn spine_curves(&self) -> &[crate::protocol::SpineCurveDrawn] {
        &self.protocol.doc.spine_curves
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

    /// **The view chips the DAG canvas drew in the last frame**, in screen
    /// coordinates — which view of which node, and where a pointer has to go to
    /// hit it.
    ///
    /// Empty on every frame the canvas did not draw the graph, and on a graph
    /// whose nodes declare no views. Read off the frame for the reason
    /// [`Self::spine_rows`] is; what it is *not* is evidence that the raster
    /// painted a chip there, which is the render crate's own
    /// `the_table_node_carries_a_chip_per_view` to say.
    #[must_use]
    pub fn canvas_chips(&self) -> &[crate::protocol::CanvasChipDrawn] {
        &self.protocol.doc.canvas_chips
    }

    /// Which of the canvas's projections is showing — an index into the
    /// declared projections.
    #[must_use]
    pub const fn projection(&self) -> usize {
        self.projection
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

    /// Whether the next frame this window draws is the front door: nothing
    /// open in either document, so the window's answer is an invitation rather
    /// than a set of empty instruments.
    ///
    /// Not a mode and not a setting — a fact about the documents, recomputed
    /// every frame, which is why the door needs no dismissal: it is
    /// outcompeted by content the moment either document has any.
    #[must_use]
    pub fn front_door_is_live(&self) -> bool {
        self.charts.doc.is_empty()
            && !self.protocol.doc.model.has_assets()
            && self.tiles.is_none()
            && !self.model.as_ref().is_some_and(ModelDoc::shown)
            && self.empty_protocol.is_none()
            // A restricted Protocol is open even with no steps or panels to draw: its band says
            // what it is and offers Trust.
            && self.restricted.is_none()
    }

    /// The rect the front door drew the gallery card for the start `id` at,
    /// in the last frame this window drew.
    ///
    /// `None` when the door did not draw — which is the morph's other half,
    /// so a test that asserts the door is *gone* asks this too. Recorded for
    /// the reason [`MeridianApp::affordance_rect`] records pane buttons: the
    /// test that proves a card opens something has to click it where it was
    /// actually laid out.
    #[must_use]
    pub fn front_door_card_rect(&self, id: &str) -> Option<egui::Rect> {
        self.door_cards
            .iter()
            .find(|(card, _)| *card == id)
            .map(|(_, r)| *r)
    }

    /// What the front door drew at the foot of the card for the start `id`,
    /// in the last frame this window drew.
    ///
    /// [`DOOR_ENTRY_PROMISE`] for a card at rest, and the fetch readout for a
    /// card whose start is opening over the network — the glyphs the painter
    /// was handed, so a readout that was computed and not drawn is not
    /// reported here as though it had been.
    #[must_use]
    pub fn front_door_card_foot(&self, id: &str) -> Option<&str> {
        self.door_card_feet
            .iter()
            .find(|(card, _)| *card == id)
            .map(|(_, text)| text.as_str())
    }

    /// Which sections the last frame's front door drew, in the order it drew
    /// them, and where each heading landed.
    ///
    /// Empty on a frame the door did not draw — the same answer
    /// [`MeridianApp::front_door_card_rect`] gives, and for the same reason:
    /// a test asserting the door is gone asks this too.
    #[must_use]
    pub fn front_door_sections(&self) -> &[(&'static str, egui::Rect)] {
        &self.door_sections
    }

    /// The rows the last frame's front door drew in its Protocols section,
    /// most recent first.
    ///
    /// The strings are the galleys' own, not the [`Recent`] fields the row
    /// was built from: a row painted from the wrong field, or labelled by
    /// recomputing a run state the door has no business computing, differs
    /// here.
    #[must_use]
    pub fn front_door_rows(&self) -> &[DoorRow] {
        &self.door_rows
    }

    /// The rect of the front door's keyboard-help control, when the last
    /// frame drew the door.
    #[must_use]
    pub fn front_door_help_rect(&self) -> Option<egui::Rect> {
        self.door_help
    }

    /// The rect of the front door's open-a-data-file control, when the last
    /// frame drew the door.
    ///
    /// `None` on a frame the door did not draw, exactly as
    /// [`MeridianApp::front_door_card_rect`] answers — the door's controls are
    /// its own, not the window's.
    #[must_use]
    pub fn front_door_open_file_rect(&self) -> Option<egui::Rect> {
        self.door_open_file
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
        self.documents_changed();
        self.opening = opening;
        self.landed = landed;
    }

    /// Load the page the chart's shelf draws (a column under the list's cursor or a chip's, a
    /// column kept, a typed settings row) on a worker, drawing the page the window has until it
    /// lands (`ChartDoc::poll_shelf_load`). A page's load opens a DuckDB session over the chart's
    /// data and runs every mark, which over a file of thousands of rows held the window's thread
    /// long enough for macOS to show the wait cursor on each column changed.
    ///
    /// `main` turns it on. It is off by default so a suite that previews or keeps a column in
    /// one frame reads the page in the next without waiting on a thread.
    #[must_use]
    pub fn loading_shelf_pages_on_a_worker(mut self) -> Self {
        self.shelf_pages_on_a_worker = true;
        self
    }

    /// [`Self::loading_shelf_pages_on_a_worker`] for a window already built, or `false` to load
    /// them on the window's thread again.
    pub fn set_loading_shelf_pages_on_a_worker(&mut self, on: bool) {
        self.shelf_pages_on_a_worker = on;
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
    /// is the file a Save writes ([`Self::save_panel_tile`]), and otherwise
    /// Brightfield's own chart file beside the Protocol.
    fn sync_versions(&mut self, shown: bool) {
        let tile = self.open_tile_path().zip(
            self.tiles
                .as_ref()
                .and_then(PanelTiles::panels)
                .map(|panels| panels.dir.clone()),
        );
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
            Some(crate::versions::Source {
                store: store.clone(),
                file: protocol.chart_file(),
                older: Some(protocol.older_chart_file()).filter(|file| file.is_file()),
                dir: protocol.dir.clone(),
            })
        });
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
        versions.sync(
            source,
            shown,
            &tile_of,
            self.charts.doc.unsaved_edits(),
            self.charts.doc.stepped_back_to(),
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

    /// Draw one frame into the root `ui` (egui 0.35's Ui-rooted model — the same
    /// `ui` eframe hands `App::ui` and `Context::run_ui` yields). Idempotent and
    /// tier-agnostic.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.keys_answered.clear();
        self.verbs_applied.clear();
        self.open_queue.wake_with(&ctx);
        // Files dropped on the front door open as the picker's choice does, the files of one drop
        // together as one Protocol. Dropped on an open Protocol, they are added to it as sources,
        // or the Protocol among them opens (`Self::take_drop_on_protocol`).
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        // What a drop hands over the system grants, and in the managed edition it is kept.
        crate::ask_grant::keep(&dropped);
        if self.front_door_is_live() {
            if let Some(request) = crate::open_queue::OpenRequest::of_paths(dropped) {
                self.open_queue
                    .push_with_how(request, crate::telemetry::events::OpenHow::Drop);
            }
        } else if !dropped.is_empty() {
            self.take_drop_on_protocol(&ctx, dropped);
        }
        // A saved Protocol a worker finished opening since the last frame, before anything is laid
        // out, so the frame draws the document and not one more frame of what it replaces; and
        // before the queue is taken, so what was asked for behind it opens over it.
        self.poll_opening(&ctx);
        // A shelf page a worker finished loading since the last frame, drawn on this one. The
        // switch is put on the document each frame, since a document opened since is a new one.
        self.charts
            .doc
            .set_shelf_pages_on_a_worker(self.shelf_pages_on_a_worker);
        self.charts.doc.poll_shelf_load();
        // A keep that landed since the last frame, here or settled by a Save, a restack or a
        // preview asked for over it, changed the channels the page binds, and the band and a list
        // opened while it loaded read the page before it. A preview's page landing rebinds
        // nothing, since the list's cursor asked for it.
        if self.charts.doc.take_shelf_keep_landed() {
            self.rebind_shelf_after_keep();
        }
        if self.charts.doc.shelf_page_loading() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        // An open that waited for the frame before this one to draw what it is fetching: that
        // frame has been presented, so the open runs now.
        if let Some((paths, how)) = self.pending_open.take() {
            self.telemetry_open_how = how;
            self.open_paths_now(&ctx, &paths);
        }
        // The Protocol the last launch ended on, held aside until the app has finished launching,
        // by which the files the system launched it with are on the queue. A request that arrives
        // before then is the analyst's, and the restore is dropped for it.
        if self.restore.is_some() {
            if !self.open_queue.is_empty() {
                self.restore = None;
            } else if self.open_queue.has_launched() {
                if let Some(dir) = self.restore.take() {
                    self.reopen_at_launch(&ctx, &dir);
                }
            }
        }
        // Whatever was asked to open since the last frame, from whichever way in, before anything
        // is laid out, so the frame draws what the open left. A request that has to wait a frame
        // stops the taking, and the rest wait in the queue behind it. Over a draft each one asks
        // the close question; one asked for while the question is up is held behind it, so the
        // way out the question was asked for stands.
        // The opens held while the close question was up are taken once the question has gone,
        // one Which Protocol sheet at a time. A window whose answer closed it, or that waits for
        // a run before it closes, opens none of them, and one banner names them all.
        if self.closing || self.close_after_runs {
            let held: Vec<PathBuf> = std::mem::take(&mut self.held_for_question)
                .into_iter()
                .flat_map(|(request, _)| request_paths(&request))
                .collect();
            if !held.is_empty() {
                let why = if self.closing {
                    "The window is closing. Open it again after."
                } else {
                    "The window is closing once the run finishes. Open it again after."
                };
                self.say_not_opened(&crate::open_queue::OpenRequest::Paths(held), why);
            }
        } else if !matches!(
            self.overlay,
            Some(Overlay::CloseQuestion(_) | Overlay::WhichProtocol(_))
        ) && self.grant_ask.is_none()
            && self.protocols_folder_ask.is_none()
            && self.opening.is_none()
            && !self.held_for_question.is_empty()
        {
            let (request, how) = self.held_for_question.remove(0);
            match (request, how) {
                (request, Some(how)) => self.take_or_ask_how(&ctx, request, how),
                // An internal open replayed over unsaved work left by the answer (Keep editing,
                // a Save that failed) asks as any open does, rather than replacing the work.
                (request @ crate::open_queue::OpenRequest::Path(_), None)
                    if self.carries_unsaved_mark() =>
                {
                    self.take_or_ask_how(&ctx, request, crate::telemetry::events::OpenHow::Finder);
                }
                (crate::open_queue::OpenRequest::Path(path), None) => {
                    self.open_protocol_path_then(
                        &ctx,
                        &path.to_string_lossy(),
                        ProtocolOpenTelemetry::Internal,
                        Some(AfterOpen::Nothing),
                    );
                }
                (request, None) => {
                    self.take_or_ask_how(&ctx, request, crate::telemetry::events::OpenHow::Finder);
                }
            }
        }
        // The Which Protocol sheet holds the queue as a pending open does: a request pushed
        // while it is up waits for its answer, rather than opening under it. So does an open
        // waiting on a grant ask or on the Protocols-folder ask, so the requests behind it are
        // taken in order once it is answered
        // (`two_opens_waiting_on_grants_are_asked_for_and_opened_in_order`).
        // A Protocol opening on a worker holds the queue too, so what is asked for behind it opens
        // over the document it brings and not under it.
        while self.pending_open.is_none()
            && self.opening.is_none()
            && self.grant_ask.is_none()
            && self.protocols_folder_ask.is_none()
            && !matches!(self.overlay, Some(Overlay::WhichProtocol(_)))
        {
            let Some((request, how)) = self.open_queue.pop_with_how() else {
                break;
            };
            self.take_or_ask_how(&ctx, request, how);
        }
        self.poll_download(&ctx);
        // The Mac's quit, from the app menu or the Dock, which reaches the window on the same
        // queue as its opens.
        if self.open_queue.take_quit() {
            self.leave(&ctx, Leaving::Quit);
        }
        // A Preferences file that is there but will not read sends new Protocols to the default
        // folder, which is not the one the analyst chose, so the first frame says so.
        if !std::mem::replace(&mut self.preferences_checked, true) {
            if let Some(said) = crate::protocols_dir::setting_problem() {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(PREFERENCES_BANNER),
                        Severity::Warning,
                        "The Protocols folder setting could not be read",
                    )
                    .body(said),
                );
            }
        }
        // The app menu's Preferences…, which takes Cmd+, before the window sees it.
        if self.open_queue.take_preferences() {
            self.open_preferences();
        }
        // The app menu's Downloaded Assets…, below Preferences….
        if self.open_queue.take_downloaded_assets() {
            self.open_downloaded_assets(&ctx);
        }
        self.raise_default_app_question();
        self.poll_default_app();
        // Before anything is laid out: a fetch that finished since the last
        // frame replaces the documents, and a frame that drew the door first
        // and adopted the document after would draw one frame of a door for a
        // window that is no longer on it.
        self.poll_fetch(&ctx);
        // A run that finished since the last frame, for the same reason: it
        // reloads the Protocol document, and a frame should draw the state the
        // run left rather than one frame of the state before it.
        self.poll_run(&ctx);
        // A run held back for its packs, and the open's check of them, for the same reason: a
        // run they let go starts on this frame.
        self.poll_asset_runs(&ctx);
        self.poll_downloaded_assets(&ctx);
        self.check_assets_on_open(&ctx);
        // A preview of a node no run reached, for the same reason.
        self.poll_node_preview(&ctx);
        // A close that waited for those runs, now they have landed.
        self.take_back_once_runs_land(&ctx);
        self.close_when_runs_land(&ctx);
        // A Protocol's panel tiles, when its newest run is not the one they
        // were drawn from: for the reason a finished run lands here.
        self.poll_panel_tiles(&ctx);
        // A count of a kept statement's rows that arrived since the last
        // frame, for the spine row that says it.
        self.poll_typed_counts();
        // A view the foot band left with nothing unrecorded since the last
        // frame: the window takes on the Protocol the folder holds now.
        if self.charts.doc.take_pending_settled() {
            self.adopt_saved_protocol();
        }
        // A close request that arrived with this frame, read ahead of the
        // draw: it is the operating system's, or the window's own close
        // coming back, and `Self::closing` tells them apart.
        self.observe_close_request(&ctx);
        // The mark, once per window: both the controls that draw it are below
        // this line and either can be the first to run, so neither owns the
        // load.
        if self.mark.is_none() {
            self.mark = crate::brand::load(&ctx);
        }
        if !self.fonts_installed {
            crate::apply_theme_without_unaligned_marker(&ctx, self.mode);
            self.fonts_installed = true;
        }
        let mode = self.mode;

        // The OS window's title, whenever it differs from the last one sent.
        // The top bar reads `title` each frame, but the OS title is pushed, and
        // what it names moves mid-frame: a tile's switch thrown after the
        // openers have run, a panel opened from its tile, or a folder opened as
        // a model, which no opener re-titles. Comparing the whole title rather
        // than each cause keeps the OS title from going stale on one nobody
        // listed, as it did when a folder's model left the previous
        // Protocol's table named in the title bar.
        self.retitle_if_changed(&ctx);

        // **The grid's density is a fact about this frame's layout, so it is
        // cleared at the head of each frame.** The canvas branches below each
        // say which density they mean, and the two that draw no grid say
        // `None`;
        // this is the third guard, for a frame where the canvas draws nothing
        // at all and the grid pane is placed somewhere else. Without it the
        // pane would draw whatever band the last canvas frame asked for.
        self.charts.doc.grid_density = None;
        // **The hero's axes are targets on a frame that draws the band, so the
        // flag is cleared here, for every canvas branch.** The band is carved
        // by the two pane-group layouts. A frame that draws one picture, a
        // node's grid, the graph or the door does not reach `carve_shelf_band`,
        // and a flag left standing from a banded frame would have the axes of
        // a bandless picture take a press the canvas should hear.
        self.charts.doc.axis_targets_live = false;
        self.charts.doc.colour_list_open = false;
        self.charts.doc.axis_list_open = None;
        self.charts.doc.shelf_holds_keys = false;
        self.charts.doc.shelf_list_state = None;
        self.charts.doc.axis_row_values = Default::default();
        self.charts.doc.axis_chrome = Default::default();

        // The document's file watcher: poll on its own cadence, keep frames
        // coming while anything is watched (a poll nobody runs watches
        // nothing), and repaint immediately on news so the notice lands next
        // frame rather than at the next keystroke.
        if self.charts.doc.watch.has_watches() {
            if self.charts.doc.watch.poll() {
                ctx.request_repaint();
            }
            ctx.request_repaint_after(crate::watch::WATCH_POLL);
            self.reread_the_saved_chart(&ctx);
        }

        // Which document the canvas draws — content decides it, and content
        // alone. A chart on the canvas whenever there is a chart; the graph
        // only where there is no chart for the canvas to hold. See
        // `graph_takes_the_canvas` for why the tie goes that way.
        //
        // Derived rather than latched, and that is what closes a dead end.
        // The window used to carry a recorded active view that a boot or an
        // open could set, which made the canvas a function of the order the
        // two documents were opened in: open a chart start and then a protocol
        // start and the canvas went to the graph and stayed there. There is no
        // control that moves the canvas between the two — the graph at canvas
        // size is a different arrangement, reached by a toggle a build
        // supporting it would declare, and inventing one here would be the
        // peer switcher again under a new name — so a state reached by history
        // was a state with no way out of it. Every exit was Home, which
        // empties both documents.
        //
        // `a_protocol_opened_over_a_chart_leaves_the_chart_on_the_canvas` is
        // the pin. It reaches this state through two direct `open_start`
        // calls, not through the UI — `Boot::open` takes exactly one spec,
        // and no shipped control opens a second document into a window that
        // already holds one.
        // The latch, before anything reads it: the panes are handed a copy and
        // the canvas branches on it, so it has to be right for this frame's
        // documents rather than for the previous frame's.
        //
        // `graph_on_canvas` is read AFTER it and not before, which it used to
        // be. It is the latch now rather than a second derivation over the
        // documents — see `MeridianApp::graph_on_canvas` — so reading it first
        // would answer for the frame before this one, and on the frame a click
        // on the graph chip lands that is the frame that drew the other thing.
        // A node the canvas was put on that the window does not hold moves the
        // window to it, before the latch is reconciled against the documents.
        // A draft is left, or kept, before the canvas moves anywhere.
        self.follow_the_draft(&ctx);
        self.follow_the_canvas(&ctx);
        self.reconcile_canvas_holds();
        self.settle_pending_foot_ask(&ctx);
        self.protocol.doc.canvas_holds = self.canvas_holds.clone();
        self.protocol.doc.returns_to = self.graph_reached_from.clone();
        // The Outline lists the columns of a step's preview while the grid
        // shows one over a table the window does not hold.
        let previewed = self.previewed_step_columns();
        self.protocol.doc.model.set_previewed_columns(previewed);
        // Sync the hero's out-of-range row counts into an open settings list so
        // a brush, zoom, or reset on the canvas updates the range row's counts
        // in lockstep with the axis.
        if self.charts.doc.shelf_preview().is_none() {
            let past = self
                .charts
                .doc
                .composed
                .plots
                .get(HERO_PLOT)
                .map(|p| p.rows_past)
                .unwrap_or_default();
            self.protocol.doc.model.set_column_list_rows_past(past);
        }
        // …and the open places, from the latch just reconciled: the place the
        // canvas shows is added once and made current.
        self.sync_places();
        self.protocol.doc.places = self.place_tabs();
        self.protocol.doc.places_drawn.clear();
        let graph_on_canvas = self.graph_on_canvas();
        let canvas_holds = self.canvas_holds.clone();
        // …and the rail's record of what it drew, cleared here so the pane can
        // refill it. A frame that draws the front door, or a rail whose pane
        // draws its empty state, does not reach `OutlinePane::ui` — and a row
        // list left standing from the last frame would answer a test about a
        // rail that is not there, which is the defect `canvas_panes` is cleared
        // per frame for.
        self.protocol.doc.spine_drawn.clear();
        self.protocol.doc.spine_curves.clear();
        self.protocol.doc.spine_body = None;
        self.protocol.doc.thin_marks.clear();
        self.protocol.doc.rail_graph_nodes.clear();
        self.protocol.doc.rail_graph_rect = None;
        self.protocol.doc.spine_width = self.spine_width;
        // …and the canvas's record of the chips it drew, for the same reason.
        self.protocol.doc.canvas_chips.clear();
        // …and the Outline's column verbs, which a frame that draws its list,
        // or no Outline, does not draw.
        self.protocol.doc.outline_chips.clear();
        // …and the chart pane's record of its controls and the grid pane's two
        // switches, which a frame with the graph or the front door on the
        // canvas does not draw.
        self.charts.doc.begin_controls_frame();
        // …and the canvas's pane header, which a frame with the front door,
        // the graph or the tiles on the canvas does not draw.
        self.pane_header = None;
        self.crumb_link_rect = None;

        // The plot under the pointer, recorded before any key handler can open
        // an overlay over it: what a picture verb is about.
        //
        // The menus the mark opens stand over the window as an overlay does:
        // while they are open the plot recorded stays the one under the
        // pointer before they opened, and the frame's keys are theirs, held
        // back from the window's handlers until the title band draws them.
        let menus_open = !self.mark_menu_drawn.is_empty();
        if self.overlay.is_none() && !menus_open {
            // A pointer on a row dropped from a collapsed ribbon is on the row, not on a plot
            // under it, so a picture command chosen there addresses the plot the open row would.
            self.hovered_plot = ctx
                .pointer_hover_pos()
                .filter(|at| !self.ribbon_dropdown_rect.is_some_and(|r| r.contains(*at)))
                .and_then(|at| self.plot_under(at));
        }
        let mut menu_keys = Vec::new();
        if menus_open {
            ctx.input_mut(|i| {
                let (keys, rest) = std::mem::take(&mut i.events)
                    .into_iter()
                    .partition(is_keyboard_event);
                menu_keys = keys;
                i.events = rest;
            });
        }
        // A row dropped from a collapsed ribbon stands over the window as a menu does, so Esc
        // is its way out before it is any handler's beneath it: going back from a panel,
        // dropping an operation or letting go of a selection.
        if self.ribbon.dropdown
            && self.overlay.is_none()
            && !menus_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.ribbon.close_dropdown();
            ctx.request_repaint();
        }
        // The spine's pick, ahead of every other handler: while the spine picks a table for
        // an operation, its five keys are the pick's.
        self.spine_pick_keys(&ctx);
        // The grid's foot row's Enter and Esc, ahead of every other handler:
        // while one of its fields is edited, the two keys are the field's.
        // …after an operation being made, whose Enter keeps it and whose Esc drops it.
        self.operation_keys(&ctx);
        self.grid_foot_keys(&ctx);
        // The shelf's keys, ahead of every other bare key: while the band or
        // its list holds them, they are not the frame verbs' or an overlay
        // opener's.
        self.shelf_keys(&ctx, graph_on_canvas);
        self.take_pane_keys_answered();
        // The four-square's arrows and Enter, after the shelf's: while the band
        // holds the keys they are its own.
        self.four_square_keys(&ctx);
        // The Outline's `z` and a channel, on the shelf's side of every other
        // bare key: `x` and `c` after a `z` are the chord's, not the axis
        // lock's or the colour scheme's.
        self.outline_keys(&ctx, graph_on_canvas);
        self.take_pane_keys_answered();
        // The overlay-opening keys, before the grammar feed so the frame that
        // opens an overlay is already under it.
        self.overlay_open_keys(&ctx, graph_on_canvas);
        // Return-home, on the same gate: no overlay may own the keyboard, and
        // it is deliberately not an overlay-opener (so the registry cross-ref
        // that pins those three stays pinned).
        self.home_key(&ctx);
        // Cmd+O, from anywhere no overlay owns the keyboard.
        self.open_key(&ctx);
        // The navigator rail's round-trip focus toggle, on the same gate.
        // ⌘⌥B before ⌘B: egui matches a key with an extra ⌥ held as the key
        // without it, so the spine's ⌘B read first would take ⌘⌥B.
        self.inspector_key(&ctx);
        self.navigator_key(&ctx);
        self.stored_values_key(&ctx);
        // The run, on the same gate: a window verb, wherever focus is.
        self.run_key(&ctx);
        self.share_key(&ctx);
        // The ribbon's tabs and collapse, on the same gate.
        self.ribbon_keys(&ctx);
        // Their key tips, while ⌥ alone is held, on the same gate and off while an operation's
        // field in place or the shelf's column list takes the typing, or the mark's menus hold
        // the keys.
        self.key_tips = self.overlay.is_none()
            && !menus_open
            && !self.field_in_place_takes_typing()
            && !self.shelf_takes_typing()
            && crate::ribbon::key_tips_shown(&ctx);
        // The node's activities, on the same gate.
        self.activity_keys(&ctx);
        self.new_chart_key(&ctx);
        self.rename_chart_key(&ctx);
        // The canvas's split, on the same gate.
        self.split_key(&ctx);
        // The console, on the same gate.
        self.console_key(&ctx);
        // The open places' keys, on the same gate.
        self.place_keys(&ctx);
        // The picture verbs, on the same gate, where a chart holds the canvas.
        self.picture_keys(&ctx, graph_on_canvas);
        // The model pane's view keys, on the same gate, while it is open.
        self.model_keys(&ctx);
        // Keep a brushed selection as the grid's `where` filter, ahead of the
        // grid's cursor keys so Shift+W never falls through to bare `w`.
        self.keep_selection_as_filter_key(&ctx, graph_on_canvas);
        // The grid's cursor keys, ahead of the frame verbs: with the grid
        // focused its keys are the cursor's, and the frame verbs stand down.
        self.grid_cursor_keys(&ctx, graph_on_canvas);
        // An operation's frame: its reads taken, the grid handed the page, a direct action kept.
        self.operation_frame(&ctx);
        // The Versions panel's keys, on the same terms: with the panel focused
        // its keys are the cursor's, the step back's and the way back to now.
        self.versions_keys(&ctx, graph_on_canvas);
        // Esc lets go of a held selection, ahead of the way back to the tiles.
        self.clear_selection_key(&ctx, graph_on_canvas);
        // Esc back to every panel tile, from a panel opened from one.
        self.tile_back_key(&ctx);
        // The frame verbs, on the same gate and only where the chart holds the
        // canvas: they are bare keys, so an overlay or a text field must own
        // the keyboard first.
        self.navigation_keys(&ctx, graph_on_canvas);
        // Undo, on the same gate: a bare key the shelf has already taken while
        // the band or its list holds the keys.
        self.undo_key(&ctx, graph_on_canvas);

        // Whether this frame is the front door. Decided once, **after**
        // `home_key`, because three branches below have to agree which frame
        // this is — the grammar feed, the hint bar and the central panel — and
        // a cmd-shift-h this frame just emptied the documents: latched before
        // it, they would draw the dock over a door-that-should-be for one
        // frame. The door replaces the *dock* and nothing else — the top bar,
        // the overlays and the notification layers stay exactly where they are,
        // so the door is a state of the window's content plane rather than a
        // mode of the window.
        let door = self.front_door_is_live();
        // Shown again after being hidden: the tree and the rows' run states are read afresh, so
        // what was arranged in the Finder and what ran meanwhile is what the door draws.
        if door && !self.door_was_live {
            self.forget_door_listing();
            self.telemetry.refresh_cache();
        }
        self.door_was_live = door;
        // A Protocol open while its folder is deleted or moved in the Finder says so.
        if !door {
            self.say_if_the_folder_is_gone(&ctx);
        }
        // A door row's name field belongs to the door: once the door is gone, so is the field, so
        // a row drawn again later is not drawn mid-rename.
        if !door {
            self.door_rename = None;
            self.door_rename_id = None;
            self.door_hovered = None;
        }

        // The protocol grammar is bare-key — `h j k l y t Enter Esc ⌫ shift-S`
        // with no modifier to disambiguate it — so it is fed only while the
        // graph is the thing on the canvas. Gating on that rather than on the
        // focused pane's `Subject::key_context` is deliberate: the grammar
        // drives the *document's* model, not one pane's, and the panes
        // reading that document declare the same context anyway. A per-pane
        // gate would be a second answer to a question the canvas already
        // answers.
        //
        // And it is fed only while no overlay is open — the
        // no-bare-under-overlay invariant. An open picker owns the keyboard;
        // a `j` typed into its query line must never also walk the DAG
        // underneath it.
        //
        // Nor while the front door is drawn: the grammar drives the DAG, and
        // the door is standing where the DAG would be.
        if graph_on_canvas && !door {
            if self.overlay.is_none() {
                let events = ctx.input(|i| i.events.clone());
                let canvas_node = self.protocol.doc.canvas_holds.node().cloned();
                self.protocol
                    .doc
                    .model
                    .feed_events(&events, canvas_node.as_ref());
                self.take_pane_keys_answered();
            }
            self.take_graph_yank(&ctx, true);
            if self.protocol.doc.model.yank_flash().is_none() {
                self.graph_yank = None;
            }
            self.set_active_tab();
        } else {
            self.graph_yank = None;
        }

        // Only the document on the canvas rasters. The other one's texture is
        // not freed — see `sweep`.
        if graph_on_canvas {
            self.protocol.doc.present(ctx.pixels_per_point(), mode);
        } else {
            self.charts.doc.present(ctx.pixels_per_point(), mode);
        }
        // The model's diagram rasters into a slot of the chart document's host, as a Protocol's
        // panel tiles do: the chart document is empty while the model pane is open.
        if let Some(model) = self.model.as_mut().filter(|m| m.shown()) {
            model
                .doc
                .present(self.charts.doc.canvas_host(), ctx.pixels_per_point(), mode);
        }

        // The window's arrangement, read once and read from nowhere else.
        // Every extent below comes out of it rather than out of a literal in
        // this draw path — see `brightfield_workbench::arrangement`, and
        // `the_drawn_regions_match_the_declared_arrangement`, which lays a real
        // frame out and compares each region's drawn rect with what is
        // declared there.
        let plan = arrangement::default_arrangement();
        self.regions.clear();
        self.strips.clear();
        // Cleared once per frame rather than per `PaneChrome`: several regions
        // build one each, and clearing on construction meant the last one wiped
        // what the earlier ones recorded.
        self.affordances.clear();
        // …and the pane group, for the same reason: a frame that draws the
        // front door draws no canvas panes, and a rect left standing from the
        // last frame would answer a test about a pane that is not there.
        self.canvas_panes = CanvasPanes::default();

        let mut bar = TopBar::default();
        let title = plan.expect_region(arrangement::TITLE_BAND);
        // The keys held back for the mark's open menus, given to the frame
        // again as the band that draws them is drawn.
        if !menu_keys.is_empty() {
            ctx.input_mut(|i| i.events.append(&mut menu_keys));
        }
        let drawn = Panel::top(panel_id(title, "open"))
            .resizable(false)
            .exact_size(band_extent(title))
            .frame(chrome::region_frame(title.frame, ui, mode))
            .show(ui, |ui| bar = self.title_band(ui));
        // What the menus left of them is not the window's either.
        if menus_open {
            ctx.input_mut(|i| {
                i.events.retain(|e| !is_keyboard_event(e));
            });
        }
        let title_rect = drawn.response.rect;
        self.regions.push((title.id, title_rect));
        self.home_button = bar.home_rect;
        self.mark_rect = bar.mark_rect;
        self.mark_menu_drawn = std::mem::take(&mut bar.menu_drawn);
        // A command chosen from the mark's menus goes the way one chosen from
        // the native bar goes, so it is refused on the same terms.
        if let Some(choice) = bar.menu_choice.take() {
            self.open_queue.ask_verb(choice);
        }
        self.run_rect = bar.run_rect;
        self.share_rect = bar.share_rect;
        if let Some((said, width)) = bar.activity_said.take() {
            if bar.activity_rect.is_none() {
                // Measured unseen: run the pass again with the width known, so the frame shown
                // is the one that places it. egui refuses a discard once its passes are spent,
                // and the repaint then places it on the next frame.
                ctx.request_discard("the activity area was measured");
                ctx.request_repaint();
            }
            self.activity_measured = Some((said, width));
        }
        self.activity_rect = bar.activity_rect;
        self.ribbon_tab_rects = std::mem::take(&mut bar.tab_rects);
        if let Some((said, width)) = bar.tabs_measured.take() {
            if self.ribbon_tabs_width.as_ref().map(|(s, _)| s) != Some(&said) {
                // Measured at the band's room: run the pass again with the width known, so the
                // frame shown lays the band out against it.
                ctx.request_discard("the ribbon's tabs were measured");
                ctx.request_repaint();
            }
            self.ribbon_tabs_width = Some((said, width));
        }
        if let Some(pick) = bar.tab_clicked.take() {
            let verb = match pick {
                crate::ribbon::RibbonPick::Stage(stage) => stage.tab_verb(),
                crate::ribbon::RibbonPick::Context => brightfield_keys::ribbon::SHOW_CONTEXT_TAB,
            };
            // A tab clicked while the ribbon is collapsed drops its commands under the tabs.
            let dispatch = self.dispatch_context();
            if self.perform_ribbon_verb(&ctx, verb) {
                self.teach_for_verb(&ctx, verb, dispatch);
            }
        }
        // A double click on a tab collapses the ribbon, or opens it again. Its first click has
        // already selected the tab.
        if std::mem::take(&mut bar.tab_double_clicked) {
            let dispatch = self.dispatch_context();
            if self.perform_ribbon_verb(&ctx, brightfield_keys::ribbon::TOGGLE_RIBBON) {
                self.teach_for_verb(&ctx, brightfield_keys::ribbon::TOGGLE_RIBBON, dispatch);
            }
        }
        // The selected tab's commands, in a band of their own under the title band, on every
        // Protocol whose ribbon is not collapsed.
        self.ribbon_command_rects.clear();
        let mut ribbon_clicked: Option<&'static str> = None;
        // Where a row dropped from a collapsed ribbon lies over the canvas this frame: a press
        // there is the row's, and gives no canvas pane focus.
        let mut dropped_row: Option<egui::Rect> = None;
        let mut pointed_reason: Option<(egui::Rect, String, Option<String>)> = None;
        if door {
            // The front door draws no ribbon, so a row dropped before the window came here does
            // not wait to fall over the next Protocol.
            self.ribbon.close_dropdown();
        }
        if !door && !self.ribbon.collapsed {
            let ribbon_band = plan.expect_region(arrangement::RIBBON_BAND);
            let views = crate::ribbon::ribbon_views(
                &self.ribbon_groups(),
                &self.situation(),
                self.dispatch_context(),
                brightfield_keys::KeyPlatform::host(),
            );
            let mut row = RibbonRowDrawn::default();
            let drawn = Panel::top(panel_id(ribbon_band, "open"))
                .resizable(false)
                .exact_size(band_extent(ribbon_band))
                .frame(chrome::region_frame(ribbon_band.frame, ui, mode))
                .show(ui, |ui| row = ribbon_row_ui(ui, &views, self.key_tips));
            self.regions.push((ribbon_band.id, drawn.response.rect));
            for (longname, label, rect, live) in &row.commands {
                // A greyed command takes no click, so it is no control a click can name; it
                // says its sentence when the pointer is over it.
                if *live {
                    bar.controls
                        .push(chrome::NamedControl::labelled(*rect, label.clone()));
                }
                self.ribbon_command_rects.push((longname, *rect));
            }
            ribbon_clicked = row.clicked;
            pointed_reason = row.pointed;
        } else if !door && self.ribbon.dropdown {
            let row = self.ribbon_dropdown(&ctx, title_rect, &mut bar.controls);
            ribbon_clicked = row.clicked;
            pointed_reason = row.pointed;
            dropped_row = Some(row.band);
        }
        self.ribbon_dropdown_rect = dropped_row;
        self.show_ribbon_reason(&ctx, pointed_reason);
        let placed = bar.placed.take();
        self.place_rects = placed.as_ref().map(|p| p.rects);
        self.choose_rect = placed.as_ref().and_then(|p| p.choose_rect);
        if let Some(placed) = placed {
            if placed.choose {
                self.location_pick_requested = true;
            }
            if let Some(field) = placed.opened {
                self.open_place_field(field);
            }
            if placed.entered.is_some() {
                self.place_move = placed.entered;
            }
        }

        let canvas = plan.expect_region(arrangement::CANVAS);

        let mut requests: Vec<Request> = Vec::new();
        // *Run in full*, taken over a sampled node or one a sample could not
        // show: the window's own run of the folder as it stands.
        let mut run_in_full = false;
        // What the model inspector's buttons chose, dispatched once the canvas has drawn.
        let mut model_actions = Vec::new();
        // The table whose row on the navigator rail was clicked beside the model pane.
        let mut model_table_clicked: Option<String> = None;
        self.empty_canvas_said = None;
        self.unheld_grid_said = None;
        // While a table's rows are in the grid with the model waiting behind, the navigator rail
        // still lists the Protocol's spine, held by the model pane, with that table's row marked.
        self.protocol.doc.spine_override = if self.model_behind_grid() {
            self.model.as_mut().and_then(|model| {
                let selected_table = model.grid_table.clone()?;
                let held = model.spine();
                Some(Box::new(crate::protocol::SpineOverride {
                    spine: held.spine.clone(),
                    caption: held.caption.clone(),
                    selected_table,
                    tables: held.tables.clone(),
                    graph: held.graph.clone(),
                    statuses: held.statuses.clone(),
                    marks: held.marks.clone(),
                }))
            })
        } else {
            None
        };
        // The status band is a fixed bottom band, added before the ledger rail
        // so it spans full width along the window's foot on every workspace
        // frame. Its panel reserves the band and paints `band_frame`; its text
        // is drawn into `status_inner` after the panes finish so same-frame
        // updates (grid cursor, shelf edits, brush selection) appear without a
        // one-frame lag.
        let status_slot = if !door {
            let status = plan.expect_region(arrangement::STATUS_BAND);
            let drawn = Panel::bottom(panel_id(status, "open"))
                .resizable(false)
                .exact_size(band_extent(status))
                .frame(chrome::region_frame(status.frame, ui, mode))
                .show(ui, |ui| ui.max_rect());
            self.regions.push((status.id, drawn.response.rect));
            Some((drawn.response.rect, drawn.inner))
        } else {
            None
        };

        // Prepare inline canvas condition banner data before entering the panel branches so both
        // the model canvas and the main workspace canvas draw it inside `CentralPanel`, below the
        // title band and ribbon and clear of the navigator and inspector rails.
        let canvas_restricted = (!door).then(|| self.restricted.clone()).flatten();
        let canvas_missing_packs = if !door && canvas_restricted.is_none() {
            self.missing_packs_shown().map(|packs| {
                let refused = match self.availability_of(RUN_PROTOCOL) {
                    Some(brightfield_keys::Availability::Missing(reason)) => {
                        Some(reason.to_string())
                    }
                    _ => None,
                };
                (packs.to_vec(), refused)
            })
        } else {
            None
        };
        let mut restricted_result = InlineRestrictedResult::default();
        let mut missing_packs_action: Option<crate::asset_confirm::BannerAction> = None;
        self.trust_folder_menu_anchor = None;

        if door {
            // ---- the navigator rail, on the door.
            //
            // The door replaces the canvas and the rails that read a document.
            // This one is drawn anyway, and the reason is that an analyst
            // arriving from an editor reads the left edge as the place a
            // workspace keeps its shape: Zed and VS Code both stand their left
            // dock up on a welcome screen, and a rail that appears only once a
            // file is open makes opening a file reflow the whole window.
            //
            // The rail's earlier absence was argued from research that warned
            // against "a window of empty instruments, each inviting the same
            // first action from a different corner". That argument holds for
            // the ledger and the inspector, which have nothing to say about a
            // window with no document, and it does not hold here: this rail is
            // the one region that can say what a Protocol *is* before there is
            // one, and it invites nothing — it carries no button. Hugh's look
            // of 2026-09-05, on the built app.
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let spine_width = self.spine_width;
            let navigator_collapsed = spine_width == crate::spine::SpineWidth::Thin;
            let navigator_widget = navigator_panel(navigator, spine_width);
            let mut door_strip = None;
            let drawn = navigator_widget
                .frame(chrome::region_frame(navigator.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(navigator, navigator_collapsed);
                    if navigator_collapsed {
                        // The door draws no document, so its navigator stub
                        // has no step marks to show and keeps the rail name
                        // its open strip reads.
                        door_strip = Some(chrome::rail_stub(
                            ui,
                            ui.max_rect(),
                            collapse,
                            mode,
                            Some(chrome::StubLabel {
                                name: NAVIGATOR_DOOR_NAME.to_string(),
                                selection: None,
                            }),
                        ));
                        return;
                    }
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    door_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &[NAVIGATOR_DOOR_NAME],
                        0,
                        Some(collapse),
                        chrome::Trailing::default(),
                        mode,
                    ));
                    door_empty_navigator(ui, body, semantic(mode.is_dark()));
                });
            let mut door_collapse = None;
            if let Some(strip) = door_strip {
                if strip.toggled {
                    door_collapse = Some(navigator.id);
                }
                self.strips.push((navigator.id, strip));
            }
            self.regions.push((navigator.id, drawn.response.rect));
            // Applied after the panel's closure has returned, exactly as the
            // other branch applies `picks.collapse` — the width is read to
            // decide which id and which size the panel draws under, so
            // toggling it inside the closure would leave the two disagreeing
            // for a frame.
            if let Some(id) = door_collapse {
                self.toggle_rail_collapsed(id);
            }

            // The front door, instead of every region below the title band: a
            // window of empty instruments is the surface the research warned
            // against, and each of its regions would be inviting the same
            // first action from a different corner. What a card click *does*
            // is the same `Request::Open` an empty pane's button raises — the
            // door is a different arrangement of the same way in, not a second
            // route.
            //
            // It is the *canvas* region, drawn and recorded as one. The door
            // stands exactly where the canvas would, takes the box the canvas
            // declares, and adds the padding a region leaves around an
            // occupant that brings none of its own — a pane brings
            // `chrome::pane_content_inset`, the door's cards are drawn
            // straight onto the region. Recording it is what puts this branch
            // inside the same cover every other window is held to: a band
            // added here takes its height out of the door exactly as it would
            // out of a chart, and
            // `the_declared_regions_account_for_the_whole_window` reads that
            // off this frame like any other.
            let door_frame =
                chrome::region_frame(canvas.frame, ui, mode).inner_margin(chrome::view_padding());
            let drawn = CentralPanel::default().frame(door_frame).show(ui, |ui| {
                self.front_door_ui(ui, &mut requests);
            });
            self.regions.push((canvas.id, drawn.response.rect));
        } else if let Some(model) = self.model.as_mut().filter(|m| m.shown()) {
            // The model pane takes the canvas region, with the navigator rail beside it listing
            // the Protocol's spine; the ledger and inspector rails are not drawn, since both
            // documents are empty and they would show only their empty states. No stale door
            // geometry, for the reason the dock's branch clears it.
            self.door_cards.clear();
            self.door_card_feet.clear();
            self.door_sections.clear();
            self.door_rows.clear();
            self.door_help = None;
            self.door_open_file = None;
            self.door_new_protocol = None;
            // ---- the navigator rail beside the pane: the Protocol's spine, with the model's
            // step marked as the one the canvas shows. It is drawn before the canvas, under the
            // ids and sizes the dock's navigator takes, so the rail keeps its width and its
            // collapsed state from one arrangement to the other.
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let spine_width = self.spine_width;
            let (rail_strip, rail_rect, rail_clicked) = draw_model_navigator_rail(
                ui,
                navigator,
                spine_width,
                model,
                &mut self.protocol.doc,
                mode,
            );
            let mut rail_collapse_toggled = None;
            if let Some(strip) = rail_strip {
                if strip.toggled {
                    rail_collapse_toggled = Some(navigator.id);
                }
                self.strips.push((navigator.id, strip));
            }
            self.regions.push((navigator.id, rail_rect));

            let drawn = CentralPanel::default()
                .frame(chrome::region_frame(canvas.frame, ui, mode))
                .show(ui, |ui| {
                    with_canvas_banner(
                        ui,
                        canvas_restricted.as_ref(),
                        canvas_missing_packs.as_ref(),
                        &mut restricted_result,
                        &mut missing_packs_action,
                        |ui| draw_model_pane(ui, model, mode, &mut requests),
                    );
                });
            self.regions.push((canvas.id, drawn.response.rect));
            model_actions = model.doc.take_actions();
            model_table_clicked = rail_clicked;
            if let Some(id) = rail_collapse_toggled {
                self.toggle_rail_collapsed(id);
            }
        } else if let Some(name) = self.empty_protocol.as_ref().map(|p| display_name(&p.dir)) {
            // A Protocol with no sources, across the canvas region in place of the dock, with no
            // rail beside it: both documents are empty, so every rail would draw its empty state.
            // The canvas says how to add a source and offers the file picker for one.
            self.door_cards.clear();
            self.door_card_feet.clear();
            self.door_sections.clear();
            self.door_rows.clear();
            self.door_help = None;
            self.door_open_file = None;
            self.door_new_protocol = None;
            let said = empty_canvas_words(&name);
            let mut add = false;
            let drawn = CentralPanel::default()
                .frame(chrome::region_frame(canvas.frame, ui, mode))
                .show(ui, |ui| {
                    add = draw_empty_canvas(ui, &said, mode);
                });
            self.regions.push((canvas.id, drawn.response.rect));
            self.empty_canvas_said = Some(said);
            if add {
                self.open_sources_browser(&ctx);
            }
        } else {
            // Content somewhere, so the regions — and no stale door geometry: a
            // test that asks where a card was after the door has gone must
            // hear "nowhere", exactly as `affordances` answers for panes.
            self.door_cards.clear();
            self.door_card_feet.clear();
            self.door_sections.clear();
            self.door_rows.clear();
            self.door_help = None;
            self.door_open_file = None;
            self.door_new_protocol = None;

            // The inspector's own read of "what is selected" — the same value
            // `status_rail_ui` reads for the rail's status lines, computed here
            // rather than there because the inspector needs it *before* its
            // rail draws, not after. Skipped when focus has landed on the
            // inspector's own pane (clicking its checkbox, say): that would
            // otherwise blank the panel it is itself part of the moment
            // someone touches it.
            match self.ws().focus() {
                Some(key) if key.item != CONTROLS && self.charts.items.contains_key(&key) => {
                    let subject = self
                        .charts
                        .items
                        .get(&key)
                        .map(|item| item.describe(&self.charts.doc));
                    self.charts.inspector_selection.set(subject);
                }
                Some(_) => {}
                None => self.charts.inspector_selection.set(None),
            }
            let asked = self.charts.inspector_inspected.take_asked();
            let inspected = self.inspected_table(asked);
            self.charts.inspector_inspected.set(inspected);
            self.follow_grid_condition(ui.ctx());
            let verbs = self.column_verb_commands();
            self.charts.inspector_commands.set(verbs);
            self.close_stale_retype();
            let crumbs = self.crumb_line();
            let mut crumb_back = false;
            let node_header = self.canvas_header();
            let graph_counts = self.header_counts();

            let ledger = plan.expect_region(arrangement::LEDGER_RAIL);
            let navigator = plan.expect_region(arrangement::NAVIGATOR_RAIL);
            let inspector = plan.expect_region(arrangement::INSPECTOR_RAIL);
            let ledger_panes = region_panes(ledger);
            let navigator_panes = region_panes(navigator);
            let inspector_panes = region_panes(inspector);
            let (projections, graph) = canvas_occupants(canvas);

            let projection = self.projection.min(projections.len() - 1);
            let ledger_panel = self.ledger_panel.min(ledger_panes.len() - 1);

            // Read before the borrows below take this app apart field by
            // field, so each rail's block has a plain `bool` rather than a
            // second borrow of `self`.
            let ledger_collapsed = self.collapsed.contains(&ledger.id);
            let navigator_collapsed = self.collapsed.contains(&navigator.id);
            let inspector_collapsed = self.collapsed.contains(&inspector.id);

            // The Versions panel reads the store when it is shown after not
            // being shown, and after a Save; the rest of the time this is a
            // comparison and no read.
            self.sync_versions(
                !ledger_collapsed && ledger_panes[ledger_panel] == crate::versions::VERSIONS,
            );
            self.sync_operation(ui.ctx());

            // Each strip's words are the panes' own `Subject` titles, read
            // before the closures below take their borrows of the documents.
            let ledger_summary = self.latest_log_entry();
            // The console's key, beside the control it stands for, where the
            // key acts now. Run is the title band's, so the strip carries no
            // action.
            let console_keycap = matches!(
                self.availability_of(TOGGLE_CONSOLE),
                Some(brightfield_keys::Availability::Available)
            )
            .then(|| self.keycap_of(TOGGLE_CONSOLE))
            .flatten();
            let ledger_trailing = chrome::Trailing {
                summary: ledger_summary.as_deref(),
                keycap: console_keycap.as_deref(),
                action: None,
            };
            let ledger_labels = self.pane_titles(ledger_panes);
            let navigator_labels = self.pane_titles(navigator_panes);
            let navigator_stub_name = navigator_labels
                .first()
                .cloned()
                .unwrap_or_else(|| NAVIGATOR_DOOR_NAME.to_string());
            let inspector_labels = self.pane_titles(inspector_panes);
            // The inspector's sections, chosen from what the window holds and
            // read here, before the borrows below take the documents apart.
            let inspector_sections = {
                let doc = &self.charts.doc;
                let selection = crate::inspector::InspectorSelection {
                    operation: doc.operation_in_hand().is_some()
                        || doc.making().is_some_and(|making| making.form().is_some()),
                    column: doc.selected_column().is_some()
                        || self.charts.inspector_inspected.get().is_some(),
                    chart: !doc.is_empty(),
                };
                crate::inspector::sections_open(
                    &crate::inspector::sections_for(&selection),
                    &self.inspector_open,
                )
            };
            let step_section_open = !inspector_collapsed
                && inspector_sections
                    .iter()
                    .any(|(section, open)| *section == crate::inspector::Section::Step && *open);
            self.sync_step_values(ui.ctx(), step_section_open);
            let mut inspector_toggled = None;
            // What the inspector's own collapsed stub names itself with, read
            // here for the reason `grid_title` below is: before the borrows
            // that follow take the documents apart. The word is
            // `InspectorPane::describe`'s own, not a literal typed here, and
            // the selection is the chart document's — the same read
            // `InspectorPane::ui` takes, through `selected_column`, so the
            // stub and the open pane cannot disagree about what is selected.
            let inspector_stub_label = chrome::StubLabel {
                name: self
                    .chart_pane_title(PaneKey::new(CONTROLS))
                    .unwrap_or_else(|| "Inspector".to_string()),
                selection: self
                    .charts
                    .doc
                    .selected_column()
                    .map(|column| column.column.clone()),
            };
            // What the canvas is showing, which is the leaf of the crumb line
            // rather than the pane's own kind: each pane of the group below
            // already carries its own title in its own header band, so a head
            // band repeating one of them would name a part and not the whole.
            let canvas_name = crumbs
                .last()
                .cloned()
                .unwrap_or_else(|| self.pane_title_of(graph));
            // What a view of a node is named after: the **table**, not the
            // crumb line's leaf. That names the document — the file that
            // was opened — and the grid on the canvas is a view of the relation
            // that file loaded into, which is the name the spine's own row
            // carries. Read here, before the borrows below take the documents
            // apart, for the reason `canvas_name` is.
            //
            // **A generated step's grid shows its preview**, read on a
            // connection of its own from the data file, so it is named after
            // the step rather than the table the session holds.
            //
            // **A statement on the statement form shows its rows instead**,
            // once a read of it has found some, under the name it would be
            // kept as.
            let typed = self.typed_grid_step();
            let preview = if typed.is_some() {
                None
            } else {
                self.preview_request()
            };
            let has_preview = preview.is_some();
            let preview_source = preview.as_ref().and_then(|req| {
                let source = self.typed_source(None)?;
                let model = &self.protocol.doc.model;
                let node = model.node_of_step_table(&req.step);
                let table_name = node.and_then(|n| model.label_of(n)).unwrap_or(&req.step);
                let hash = node.and_then(|n| model.content_hash_of(n));
                Some((ColumnProfiles::key(table_name, hash, &source), source))
            });
            let grid_title = match (&typed, &preview) {
                (Some(step), _) => format!("Grid \u{b7} {step}"),
                (None, Some(request)) => format!("Grid \u{b7} {}", request.step),
                (None, None) => self.protocol.doc.model.table_label().map_or_else(
                    || "Grid".to_string(),
                    |table| format!("Grid \u{b7} {table}"),
                ),
            };
            let previewed = preview.is_some() || typed.is_some();
            // A statement's rows on the statement form are of no node yet, so
            // the grid's header keeps its title, which names whose rows they
            // are, rather than the node's crumbs.
            let grid_typed = typed.is_some();
            if typed.is_none() {
                self.typed_in_grid = None;
                self.charts.doc.show_preview(preview, ui.ctx());
            }
            // **A grid of a node the engine does not hold**: the label of the
            // node whose grid the canvas holds, when that node is not the table
            // the session read. The one grid lists the session's rows, so drawn
            // here it would put the table's rows under another node's name;
            // what the canvas draws instead is an empty state naming the node.
            // A generated step's grid is not one: its preview is drawn instead.
            let grid_unheld: Option<String> = match self.canvas_holds() {
                CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                } if !previewed && self.protocol.doc.model.table() != Some(node) => Some(
                    self.protocol
                        .doc
                        .model
                        .label_of(node)
                        .unwrap_or(node)
                        .to_string(),
                ),
                _ => None,
            };
            // **A node the window is previewing**, whichever activity the
            // canvas shows it in: its grid, or a chart over it the window
            // keeps on the canvas while the preview runs. Its pane says what
            // the preview is doing, in place of rows or a picture of another
            // table's.
            let model = &self.protocol.doc.model;
            let unheld: Option<(String, crate::node_activity::NodeActivity, UnheldGrid)> =
                match self.canvas_holds() {
                    CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    } if grid_unheld.is_some() => {
                        Some((node.clone(), crate::node_activity::NodeActivity::Grid))
                    }
                    CanvasHolds::Dashboard { table, .. }
                        if model.table() != Some(table)
                            && self.node_preview.pane_of(table).is_some() =>
                    {
                        Some((table.clone(), crate::node_activity::NodeActivity::Chart))
                    }
                    _ => None,
                }
                .map(|(node, activity)| {
                    let says = match self.node_preview.pane_of(&node) {
                        Some(preview_run::PreviewPane::Running) => UnheldGrid::Running,
                        Some(preview_run::PreviewPane::Failed(reason)) => {
                            UnheldGrid::Failed(reason.clone())
                        }
                        Some(preview_run::PreviewPane::CannotSample(source)) => {
                            UnheldGrid::Failed(crate::node_preview::not_sampleable(source))
                        }
                        // A Protocol Brightfield did not make holds a table
                        // only from a run of it, and only once trusted.
                        None if self
                            .restricted
                            .as_ref()
                            .and_then(|r| r.beyond.as_ref())
                            .is_some_and(crate::beyond_edition::BeyondEdition::wants_newer) =>
                        {
                            UnheldGrid::NewerBrightfield
                        }
                        None if self.restricted.as_ref().is_some_and(|r| r.beyond.is_some()) => {
                            UnheldGrid::BeyondEdition
                        }
                        None if self.restricted.is_some() => UnheldGrid::Untrusted,
                        // A table whose rows the move could not read says
                        // why, where it would say no run had made it.
                        None if self.unreached.as_ref() == Some(&node)
                            && self.rows_unread.as_ref().is_some_and(|(n, _)| n == &node) =>
                        {
                            UnheldGrid::Unread(
                                self.rows_unread
                                    .as_ref()
                                    .map(|(_, why)| why.clone())
                                    .unwrap_or_default(),
                            )
                        }
                        None if model.source().is_none() && model.reading().is_some() => {
                            UnheldGrid::NotRun
                        }
                        None => UnheldGrid::NoRows,
                    };
                    let label = model.label_of(&node).unwrap_or(&node).to_string();
                    (label, activity, says)
                });
            self.unheld_grid_said = unheld.as_ref().map(|(_, _, says)| says.body().to_string());
            // The held node's column profiles, which the shelf's settings read.
            let held_table: Vec<brightfield_engine::ColumnProfile> =
                node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model).to_vec();
            // The band over the grid or chart of a node whose rows are a
            // sample.
            let sample_note = match &canvas_holds {
                CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                }
                | CanvasHolds::Dashboard { table: node, .. }
                | CanvasHolds::Draft { table: node }
                    if model.table() == Some(node) =>
                {
                    self.sample_note()
                }
                _ => None,
            };

            let mut regions = std::mem::take(&mut self.regions);
            let mut strips = std::mem::take(&mut self.strips);
            let mut dashboard_open_columns = std::mem::take(&mut self.dashboard_open_columns);
            let mut node_grid_open_columns = std::mem::take(&mut self.node_grid_open_columns);
            let mut canvas_panes = CanvasPanes::default();
            let mut head = CanvasHeader {
                header: &node_header,
                drawn: None,
            };
            // **The split's two panes, each under its own node header**: the
            // chart's half and the grid's, whichever of them has focus. The
            // pane with focus is the one the canvas's latch names, and its
            // header is the canvas's `pane_header`.
            let split_partner = self.split_partner();
            let split_headers = split_partner.as_ref().map(|grid| {
                let chart = &self.canvas_holds;
                let mut grid_header = self.canvas_header_for(grid);
                // The band beside the hero keeps its two switches and its
                // columns note at its trailing end. The size note, which the
                // spine states, gives way to them, and so does the step's
                // crumb, which the chart's header beside it already names: the
                // grid's header names its node alone.
                grid_header.size_note = None;
                let node = grid_header.breadcrumb.pop();
                grid_header.breadcrumb = node.into_iter().collect();
                (self.canvas_header_for(chart), grid_header)
            });
            let grid_focused = self.split_focus == crate::node_activity::NodeActivity::Grid;
            let mut pane_pressed: Option<crate::node_activity::NodeActivity> = None;
            let mut canvas_scroll = self.canvas_scroll;
            let mut side_list_scroll = self.side_list_scroll;
            let mut side_list_drawn = false;
            let mut grid_layout = self.grid_layout;
            let mut grid_sort = self.grid_sort;
            let mut grid_scale = self.grid_scale;
            // Any document with no tile column draws its grid as a table
            // whichever layout is chosen (see `drawn_grid_layout`).
            let drawn_layout = self.drawn_grid_layout();
            let mut canvas_split = self.canvas_split;
            let mut picks = RegionPicks::default();
            // **Whether the canvas draws the grid this frame**: as the node's
            // grid view, beside the hero while a Protocol chart or panel is
            // split, or beside a live standalone chart once Split is opened.
            let standalone_split = self.standalone_split_open();
            let canvas_draws_grid = !graph_on_canvas
                && unheld.is_none()
                && ((canvas_holds.view() == Some(NodeView::Grid) && grid_unheld.is_none())
                    || (self.split_open
                        && projections[projection].item == CHART
                        && (self.charts.doc.stacked_tiles().is_some() || standalone_split)));
            self.charts.doc.begin_grid_frame();
            // The panel file of the tile open as the chart document, when one
            // is: the canvas draws the way back to every tile above it.
            let open_tile_file: Option<PathBuf> = self.tiles.as_ref().and_then(|tiles| {
                let panels = tiles.panels()?;
                Some(panels.tiles.get(tiles.selected()?)?.file.clone())
            });
            // What the grid holds while the model pane waits behind it: the
            // canvas draws the way back to the model above it.
            let model_in_grid: Option<String> = self.model.as_ref().and_then(|m| m.in_grid.clone());
            let mut model_back = false;
            let mut tile_action: Option<TilesAction> = None;
            let mut tile_back = false;
            // What the tiles say while this window runs their Protocol: the
            // URLs its run fetches, for a tiles view that has no panels yet.
            // A run held for its packs is under way to them too.
            let tiles_running: Option<Vec<String>> = self
                .running_here()
                .map(|pending| pending.fetching.clone())
                .or_else(|| self.asset_run_fetching());
            let (ws, charts, protocol, affordances, tiles) = (
                self.layout.workspace_mut(),
                &mut self.charts,
                &mut self.protocol,
                &mut self.affordances,
                &mut self.tiles,
            );
            // A region draws its occupant under its own strip, so the pane's
            // header band is suppressed the same way a tab strip suppresses
            // it — `PaneChrome::pane_ui` takes that as its `tabbed` set.
            let mut headed: std::collections::HashSet<egui_tiles::TileId> =
                std::collections::HashSet::new();
            for item in [
                OUTLINE,
                PROTOCOL_INSPECTOR,
                STEPS,
                LOG,
                QUALITY,
                PROTOCOL_CANVAS,
                CONTROLS,
                EDITOR,
                CHART,
                DATA,
            ] {
                if let Some(tile) = ws.tile_of(PaneKey::new(item)) {
                    headed.insert(tile);
                }
            }
            let focused = ws.focus();

            // ---- the ledger rail, before the side rails so it spans the
            // window's width and they stop above it.
            //
            // Collapsed, it is a second `Panel` under a second id rather than
            // the same one at a smaller size, and the id is the mechanism:
            // egui stores a panel's size per id, so drawing the open rail's id
            // at the collapsed measure would overwrite the extent the user
            // dragged it to and reopening would come back at that measure.
            // Two ids keep the two sizes apart, which is what
            // `a_rail_reopens_at_the_extent_it_was_dragged_to` measures.
            // egui's own `Panel::show_switched` carries the same rule as a
            // `debug_assert`.
            let ledger_panel_widget = if ledger_collapsed {
                Panel::bottom(panel_id(ledger, "collapsed"))
                    .resizable(false)
                    .exact_size(rail_collapsed(ledger))
            } else {
                Panel::bottom(panel_id(ledger, "open"))
                    .default_size(rail_default(ledger))
                    .min_size(rail_min(ledger))
                    .resizable(true)
            };
            let mut ledger_strip = None;
            let drawn = ledger_panel_widget
                .frame(chrome::region_frame(ledger.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(ledger, ledger_collapsed);
                    if ledger_collapsed {
                        // Collapsed, this rail is its own selector strip —
                        // names live, and no body under it to put a pane in —
                        // sitting above the fixed bottom status band.
                        ledger_strip = Some(chrome::collapsed_rail(
                            ui,
                            ui.max_rect(),
                            &pane_labels(&ledger_labels),
                            ledger_panel,
                            collapse,
                            ledger_trailing,
                            mode,
                        ));
                        return;
                    }
                    // `Panel::resizable`'s own doc: a resizable panel whose
                    // content does not claim the available space shrinks to
                    // content instead of holding its declared size, and egui
                    // *persists* the narrower number for next frame. This is
                    // the claim, on the axis this rail is resizable along.
                    ui.set_min_height(ui.available_height());
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    ledger_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &pane_labels(&ledger_labels),
                        ledger_panel,
                        Some(collapse),
                        ledger_trailing,
                        mode,
                    ));
                    let item = ledger_panes[ledger_panel];
                    // **Which document owns this pane**, asked of the registries
                    // rather than of a list of ids written here. The rail draws
                    // panes of both documents — Log and Quality are the
                    // protocol's, the Editor and Versions the chart's — and a
                    // literal `item == …` here is a second declaration of which
                    // is which, one a new pane joins the arrangement without.
                    // `clicking_log_on_the_strip_opens_the_rail_on_the_not_run_empty_state`
                    // reddens when a pane reaches the wrong arm: the item is
                    // not in that document's map, so nothing draws and the
                    // empty state it reads is not there.
                    if protocol.items.contains_key(&PaneKey::new(item)) {
                        draw_protocol_pane(
                            ui,
                            body,
                            protocol,
                            ws,
                            item,
                            mode,
                            focused,
                            &headed,
                            &mut requests,
                            affordances,
                        );
                    } else {
                        draw_chart_pane(
                            ui,
                            body,
                            charts,
                            ws,
                            item,
                            mode,
                            focused,
                            &headed,
                            &mut requests,
                            affordances,
                        );
                    }
                });
            if let Some(strip) = ledger_strip {
                picks.ledger = strip.picked;
                if strip.toggled {
                    picks.collapse.push(ledger.id);
                }
                strips.push((ledger.id, strip));
            }
            regions.push((ledger.id, drawn.response.rect));

            // ---- the navigator rail: the protocol, as thin marks, a list, or the graph.
            //
            // One id per width, so each width keeps its own dragged extent.
            let spine_width = self.spine_width;
            let navigator_panel_widget = navigator_panel(navigator, spine_width);
            let mut navigator_strip = None;
            let drawn = navigator_panel_widget
                .frame(chrome::region_frame(navigator.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(navigator, navigator_collapsed);
                    if navigator_collapsed {
                        if protocol.doc.has_thin_steps() {
                            let (strip, body) =
                                chrome::rail_thin_head(ui, ui.max_rect(), collapse, mode);
                            navigator_strip = Some(strip);
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(body)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            child.shrink_clip_rect(body);
                            if protocol.doc.draw_thin_spine(&mut child, mode) {
                                ui.ctx().request_repaint();
                            }
                        } else {
                            // A bare chart or empty Protocol has no step marks
                            // to draw in the thin column, so keep the rail
                            // name its open strip reads.
                            navigator_strip = Some(chrome::rail_stub(
                                ui,
                                ui.max_rect(),
                                collapse,
                                mode,
                                Some(chrome::StubLabel {
                                    name: navigator_stub_name.clone(),
                                    selection: None,
                                }),
                            ));
                        }
                        return;
                    }
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    navigator_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &pane_labels(&navigator_labels),
                        0,
                        Some(collapse),
                        chrome::Trailing::default(),
                        mode,
                    ));
                    draw_protocol_pane(
                        ui,
                        body,
                        protocol,
                        ws,
                        navigator_panes[0],
                        mode,
                        focused,
                        &headed,
                        &mut requests,
                        affordances,
                    );
                });
            if let Some(strip) = navigator_strip {
                if strip.toggled {
                    picks.collapse.push(navigator.id);
                }
                strips.push((navigator.id, strip));
            }
            regions.push((navigator.id, drawn.response.rect));

            // ---- the inspector rail: what the selection is, from whichever
            // document owns the selection.
            //
            // Two ids for the two states, as the ledger's block explains.
            let inspector_panel_widget = if inspector_collapsed {
                Panel::right(panel_id(inspector, "collapsed"))
                    .resizable(false)
                    .exact_size(rail_collapsed(inspector))
            } else {
                Panel::right(panel_id(inspector, "open"))
                    .default_size(rail_default(inspector))
                    .min_size(rail_min(inspector))
                    .resizable(true)
            };
            let mut inspector_strip = None;
            let drawn = inspector_panel_widget
                .frame(chrome::region_frame(inspector.frame, ui, mode))
                .show(ui, |ui| {
                    let collapse = rail_collapse(inspector, inspector_collapsed);
                    if inspector_collapsed {
                        inspector_strip = Some(chrome::rail_stub(
                            ui,
                            ui.max_rect(),
                            collapse,
                            mode,
                            Some(inspector_stub_label),
                        ));
                        return;
                    }
                    // Measured before this line existed: the rail's reported
                    // rect was 200pt wide — its declared floor — by the second
                    // frame rather than the declared 280, because a quiet
                    // inspector does not ask for more. Watched redden without
                    // it: `the_settled_inspector_rail_is_as_wide_as_it_declares`
                    // reads the drawn rect back off the frame and finds the
                    // floor.
                    ui.set_min_width(ui.available_width());
                    let (strip, body) = chrome::rail_split(ui.max_rect());
                    // One pane, so the strip names it and offers no choice.
                    inspector_strip = Some(chrome::rail_selector(
                        ui,
                        strip,
                        &pane_labels(&inspector_labels),
                        0,
                        Some(collapse),
                        chrome::Trailing::default(),
                        mode,
                    ));
                    inspector_toggled = draw_inspector_sections(
                        ui,
                        body,
                        &inspector_sections,
                        InspectorDocs {
                            protocol: &mut *protocol,
                            charts: &mut *charts,
                            ws,
                        },
                        mode,
                        focused,
                        &headed,
                        &mut requests,
                        affordances,
                    );
                });
            if let Some(strip) = inspector_strip {
                picks.inspector = strip.picked;
                if strip.toggled {
                    picks.collapse.push(inspector.id);
                }
                strips.push((inspector.id, strip));
            }
            regions.push((inspector.id, drawn.response.rect));

            // ---- the canvas: the remainder, and it comes last because a
            // `CentralPanel` takes what the panels before it left.
            let drawn = CentralPanel::default()
                .frame(chrome::region_frame(canvas.frame, ui, mode))
                .show(ui, |ui| {
                    with_canvas_banner(
                        ui,
                        canvas_restricted.as_ref(),
                        canvas_missing_packs.as_ref(),
                        &mut restricted_result,
                        &mut missing_packs_action,
                        |ui| {
                            // **The chart canvas draws no band of its own.** Each pane
                            // of the group below carries its own header band, which
                            // names its node — so a head band here would say it a
                            // second time, over panes that have each already said what
                            // they are. It went with the
                            // projection toggle it used to hold: with one projection
                            // declared there is nothing to toggle, and a band whose
                            // only content repeats the pane headers is a rule and a fill.
                            //
                            // The graph canvas keeps it. Its occupant is one pane
                            // drawing a whole DAG, not a group of panes with headers,
                            // so the band is the only thing naming what is on it.
                            if let Some(tiles) = tiles.as_mut().filter(|t| t.selected().is_none()) {
                                // **An arc Protocol's own panels, as tiles**, across
                                // the whole canvas. Both documents are empty, so no
                                // grid and no page stands here.
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                canvas_scroll = 0.0;
                                let area = ui.max_rect();
                                tile_action = tiles.ui(
                                    ui,
                                    area,
                                    charts.doc.canvas_host(),
                                    tiles_running.as_deref(),
                                    mode,
                                );
                            } else if graph_on_canvas {
                                // No grid is drawn on this branch, and a density left
                                // standing from a previous frame is what a stale one
                                // looks like.
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                let (head, body) = chrome::rail_split(ui.max_rect());
                                canvas_head(ui, head, &canvas_name, graph_counts.as_deref(), mode);
                                draw_protocol_pane(
                                    ui,
                                    body,
                                    protocol,
                                    ws,
                                    graph,
                                    mode,
                                    focused,
                                    &headed,
                                    &mut requests,
                                    affordances,
                                );
                            } else if let Some((label, activity, says)) = &unheld {
                                charts.doc.grid_density = None;
                                charts.doc.set_column_tile_height(None);
                                canvas_scroll = 0.0;
                                let (panes, asked) = draw_unheld_pane(
                                    ui,
                                    ui.max_rect(),
                                    label,
                                    *activity,
                                    says,
                                    &mut head,
                                    &mut requests,
                                    mode,
                                );
                                canvas_panes = panes;
                                run_in_full |= asked;
                            } else if canvas_holds.view() == Some(NodeView::Grid) {
                                // **The table's grid, as the canvas.** Either its rows
                                // or, when toggled to Columns over a table with tiles,
                                // the stacked column tiles and row summaries filling the
                                // grid pane cleanly without writing anything into the
                                // Protocol folder.
                                let mut body = ui.max_rect();
                                // Rows of a sampled run say so over the grid, with
                                // the run that reads the whole of them.
                                if let Some(note) = &sample_note {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    run_in_full |= draw_sample_band(ui, band, note, mode);
                                    body.min.y = band.max.y;
                                }
                                if !previewed
                                    && drawn_layout.is_columns()
                                    && !charts.doc.tile_columns().is_empty()
                                {
                                    let has_map_hero = charts
                                        .doc
                                        .tile_columns()
                                        .first()
                                        .is_some_and(|c| c.paired.is_some());
                                    let skip = usize::from(has_map_hero);
                                    let mut grid_head = (!grid_typed).then_some(&mut head);
                                    let reserve_pts =
                                        grid_trailing_reserve(ui, grid_head.as_deref(), true);
                                    let grid_subject = Subject::new(
                                        grid_title.clone(),
                                        brightfield_workbench::subject::Icon("table"),
                                        brightfield_keys::BindingContext::Workspace,
                                    )
                                    .with_trailing_reserve(reserve_pts);
                                    let (grid_body, grid_right, grid_size_note) = grid_pane_body(
                                        ui,
                                        body,
                                        grid_subject,
                                        grid_head.take(),
                                        &mut requests,
                                        mode,
                                    );
                                    let hero_w = f32::from(
                                        u16::try_from(crate::dashboard::HERO_WIDTH)
                                            .unwrap_or(u16::MAX),
                                    );
                                    let gutter = f32::from(
                                        u16::try_from(crate::dashboard::HERO_GUTTER)
                                            .unwrap_or(u16::MAX),
                                    );
                                    let tile_width =
                                        crate::column_rows::tile_width_for_width(grid_body.width());
                                    let from_x = if has_map_hero { hero_w + gutter } else { 0.0 };
                                    let laid_width = from_x + tile_width;
                                    let toolbar_h = crate::chart_item::ChartItem::header_height(
                                        &charts.doc,
                                        ui,
                                        laid_width,
                                        mode,
                                    );
                                    let rows_body = egui::Rect::from_min_max(
                                        egui::pos2(
                                            grid_body.left(),
                                            (grid_body.top() + toolbar_h).min(grid_body.bottom()),
                                        ),
                                        grid_body.max,
                                    );
                                    charts.doc.grid_density = None;

                                    let picked_sort = if drawn_layout
                                        == crate::app::GridLayout::List
                                    {
                                        charts.doc.set_min_page_height(0.0);
                                        charts.doc.set_column_tile_height(None);
                                        let node_key = match &canvas_holds {
                                            CanvasHolds::View { node, .. } => node.clone(),
                                            _ => String::new(),
                                        };
                                        let open_columns =
                                            node_grid_open_columns.entry(node_key).or_default();
                                        let columns =
                                            columns_pane_profiles(&charts.doc, skip, &held_table);
                                        let order = crate::column_order::ordered(
                                            &columns.profiles,
                                            grid_sort,
                                        );
                                        let reach = crate::column_list::list_scroll_reach(
                                            rows_body.size(),
                                            &columns.profiles,
                                            &order,
                                            open_columns,
                                        );
                                        advance_pane_scroll(
                                            ui,
                                            rows_body,
                                            reach,
                                            &mut charts.doc,
                                            &mut canvas_scroll,
                                        );
                                        let mut plan = crate::column_list::plan_list_layout(
                                            rows_body,
                                            &columns.profiles,
                                            &order,
                                            open_columns,
                                            canvas_scroll,
                                        );
                                        plan.examples = crate::column_list::shows_examples_in(
                                            ui.ctx(),
                                            plan.heading_rect,
                                        );
                                        let (rehomed, placements) = list_rehomed_and_placements(
                                            &charts.doc,
                                            false,
                                            &columns.tile_indices,
                                            &plan,
                                        );
                                        charts.doc.set_plot_placements(placements);
                                        if charts.doc.set_column_stack(!has_map_hero) {
                                            ui.ctx().request_repaint();
                                        }
                                        if charts.doc.sync_grid_scales(Some((
                                            grid_scale,
                                            skip,
                                            &held_table,
                                        ))) {
                                            ui.ctx().request_repaint();
                                        }
                                        draw_list_columns_pane(
                                            ui,
                                            egui::Rect::NOTHING,
                                            grid_body.min,
                                            grid_body,
                                            rows_body,
                                            from_x,
                                            hero_w,
                                            charts,
                                            ws,
                                            CHART,
                                            mode,
                                            focused,
                                            canvas_scroll,
                                            grid_scale,
                                            grid_sort,
                                            PreparedList {
                                                columns: &columns,
                                                plan: &plan,
                                                rehomed,
                                            },
                                            open_columns,
                                            true,
                                            &mut requests,
                                            affordances,
                                        )
                                    } else {
                                        let tiled_count =
                                            charts.doc.tile_columns().len().saturating_sub(skip);
                                        let row_count = transposed_row_count(
                                            charts.doc.tile_columns(),
                                            &held_table,
                                            skip,
                                        );
                                        let tile_h = crate::column_rows::tile_height_for_width(
                                            rows_body.width(),
                                        );
                                        #[allow(clippy::cast_precision_loss)]
                                        let min_page = (tiled_count as f32 * tile_h).ceil();
                                        charts.doc.set_min_page_height(min_page);
                                        charts.doc.set_column_tile_height(Some(tile_h));
                                        let reach = crate::column_rows::scroll_reach(
                                            rows_body.width(),
                                            rows_body.height(),
                                            row_count,
                                        );
                                        advance_pane_scroll(
                                            ui,
                                            rows_body,
                                            reach,
                                            &mut charts.doc,
                                            &mut canvas_scroll,
                                        );
                                        let columns =
                                            columns_pane_profiles(&charts.doc, skip, &held_table);
                                        let order = crate::column_order::ordered(
                                            &columns.profiles,
                                            grid_sort,
                                        );
                                        let charts_placements = build_charts_placements(
                                            &charts.doc,
                                            false,
                                            &columns.tile_indices,
                                            &order,
                                            rows_body,
                                            canvas_scroll,
                                        );
                                        charts.doc.set_plot_placements(charts_placements);
                                        if charts.doc.set_column_stack(!has_map_hero) {
                                            ui.ctx().request_repaint();
                                        }
                                        if charts.doc.sync_grid_scales(Some((
                                            grid_scale,
                                            skip,
                                            &held_table,
                                        ))) {
                                            ui.ctx().request_repaint();
                                        }
                                        draw_charts_columns_pane(
                                            ui,
                                            egui::Rect::NOTHING,
                                            grid_body.min,
                                            grid_body,
                                            rows_body,
                                            from_x,
                                            hero_w,
                                            charts,
                                            ws,
                                            CHART,
                                            mode,
                                            focused,
                                            canvas_scroll,
                                            grid_scale,
                                            grid_sort,
                                            &columns,
                                            &mut requests,
                                            affordances,
                                        )
                                    };
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                    let header = pane_header_of(body, grid_body);
                                    let room =
                                        grid_trailing_room(header, grid_right, grid_size_note);
                                    let (picked, picked_scale) = draw_grid_header_switches(
                                        ui,
                                        charts,
                                        room,
                                        drawn_layout,
                                        Some(grid_scale),
                                        mode,
                                    );
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_scale.filter(|next| *next != grid_scale)
                                    {
                                        grid_scale = next;
                                        ui.ctx().request_repaint();
                                    }
                                    canvas_panes = CanvasPanes {
                                        panes: vec![CanvasPane {
                                            name: "grid",
                                            activity: crate::node_activity::NodeActivity::Grid,
                                            rect: body,
                                            header,
                                            body: grid_body,
                                        }],
                                        page: charts.doc.raster_rect,
                                        ..CanvasPanes::default()
                                    };
                                } else if has_preview && drawn_layout.is_columns() {
                                    let node_key = match &canvas_holds {
                                        CanvasHolds::View { node, .. } => node.clone(),
                                        _ => String::new(),
                                    };
                                    let open_columns =
                                        node_grid_open_columns.entry(node_key).or_default();
                                    let (panes, picked, picked_scale, picked_sort) =
                                        draw_preview_columns_pane(
                                            ui,
                                            body,
                                            charts,
                                            mode,
                                            &grid_title,
                                            drawn_layout,
                                            grid_scale,
                                            grid_sort,
                                            &mut canvas_scroll,
                                            open_columns,
                                            preview_source.as_ref(),
                                            (!grid_typed).then_some(&mut head),
                                            &mut requests,
                                        );
                                    canvas_panes = panes;
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_scale.filter(|next| *next != grid_scale)
                                    {
                                        grid_scale = next;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                } else {
                                    charts.doc.set_column_tile_height(None);
                                    charts.doc.set_min_page_height(0.0);
                                    // The grid has the whole canvas here, so the band has
                                    // room for everything the contract gives it.
                                    charts.doc.grid_density = Some(GridDensity::Full);
                                    canvas_scroll = 0.0;
                                    let offer_switches = has_preview
                                        || (!previewed && !charts.doc.tile_columns().is_empty());
                                    let node_key = match &canvas_holds {
                                        CanvasHolds::View { node, .. } => node.clone(),
                                        _ => String::new(),
                                    };
                                    let open_columns =
                                        node_grid_open_columns.entry(node_key).or_default();
                                    let (panes, picked, picked_sort) = draw_canvas_grid_pane(
                                        ui,
                                        body,
                                        charts,
                                        &held_table,
                                        has_preview,
                                        preview_source.as_ref(),
                                        ws,
                                        mode,
                                        focused,
                                        &grid_title,
                                        drawn_layout,
                                        grid_scale,
                                        grid_sort,
                                        &mut side_list_scroll,
                                        &mut side_list_drawn,
                                        open_columns,
                                        offer_switches,
                                        (!grid_typed).then_some(&mut head),
                                        &mut requests,
                                        affordances,
                                    );
                                    canvas_panes = panes;
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                }
                            } else {
                                if charts.doc.set_column_stack(false) {
                                    ui.ctx().request_repaint();
                                }
                                let mut body = ui.max_rect();
                                // A tile open as the chart: the way back to every tile,
                                // in a band above it, and the chart in what is left.
                                if let Some(file) = &open_tile_file {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    tile_back = crate::panel_tiles::back_band(
                                        ui,
                                        band,
                                        "\u{2190} All panels",
                                        "Back to every panel (Esc)",
                                        &crate::panel_tiles::panel_name(file),
                                        Some(&crate::panel_tiles::panel_about(file)),
                                        mode,
                                    );
                                    body.min.y = band.max.y;
                                } else if let Some(note) = &sample_note {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    run_in_full |= draw_sample_band(ui, band, note, mode);
                                    body.min.y = band.max.y;
                                } else if let Some(showing) = &model_in_grid {
                                    let band = egui::Rect::from_min_size(
                                        body.min,
                                        egui::vec2(
                                            body.width(),
                                            crate::panel_tiles::back_band_height(),
                                        ),
                                    );
                                    model_back = crate::panel_tiles::back_band(
                                        ui,
                                        band,
                                        "\u{2190} Model",
                                        "Back to the model (Esc)",
                                        showing,
                                        None,
                                        mode,
                                    );
                                    body.min.y = band.max.y;
                                }
                                let item = projections[projection].item;
                                // A generated dashboard is a hero beside a column, and
                                // the canvas draws it as the pane group that is. Any
                                // other document is one picture in one pane, which is
                                // what every projection but the dashboard's is.
                                let stacked = if item == CHART {
                                    charts.doc.stacked_tiles()
                                } else {
                                    None
                                };
                                // Beneath the hero the grid is half the canvas, and
                                // the single-pane path draws no grid at all. Both are
                                // written every frame rather than once,
                                // so a document that moves from one to the other
                                // cannot draw the band the previous shape wanted.
                                //
                                // Transposed there is no table under the band at all:
                                // the pane draws the columns as rows, and a density
                                // left standing would have the grid item paint a band
                                // over them on the next frame it is asked for one.
                                //
                                // And with the split closed, the hero has the canvas
                                // to itself, whichever way the grid reads.
                                let grid_here = canvas_draws_grid;
                                let transposed = grid_here && drawn_layout.is_columns();
                                if grid_here {
                                    charts.doc.grid_density = (stacked.is_some() && !transposed)
                                        .then_some(GridDensity::Compact);
                                }
                                if !(transposed && stacked.is_some()) {
                                    // …and the rows the transposed layout drew are a
                                    // record of a pane this frame is not drawing. Left
                                    // standing they would report a layout the reader
                                    // has already switched away from.
                                    charts.doc.transposed_rows.clear();
                                    charts.doc.set_column_tile_height(None);
                                }
                                if let Some(tiles) = stacked {
                                    let split = canvas_split;
                                    let rects = canvas_pane_rects(body, split);
                                    let inset = chrome::header_band_height()
                                        + 2.0 * chrome::pane_content_inset();
                                    let ((floor, reach), prepared_list) = if transposed {
                                        let pane_w = (rects.grid.width()
                                            - 2.0 * chrome::pane_content_inset())
                                        .max(1.0);
                                        let rows_room = (rects.grid.height() - inset).max(0.0);
                                        if drawn_layout == crate::app::GridLayout::List {
                                            charts.doc.set_column_tile_height(None);
                                            let columns =
                                                columns_pane_profiles(&charts.doc, 1, &held_table);
                                            let order = crate::column_order::ordered(
                                                &columns.profiles,
                                                grid_sort,
                                            );
                                            let reach = crate::column_list::list_scroll_reach(
                                                egui::vec2(pane_w, rows_room),
                                                &columns.profiles,
                                                &order,
                                                &dashboard_open_columns,
                                            );
                                            ((0.0, reach), Some((columns, order)))
                                        } else {
                                            let row_count = transposed_row_count(
                                                charts.doc.tile_columns(),
                                                &held_table,
                                                1,
                                            );
                                            let tile_h =
                                                crate::column_rows::tile_height_for_width(pane_w);
                                            charts.doc.set_column_tile_height(Some(tile_h));
                                            #[allow(clippy::cast_precision_loss)]
                                            let min_page = (tiles as f32 * tile_h).ceil();
                                            let reach = crate::column_rows::scroll_reach(
                                                pane_w, rows_room, row_count,
                                            );
                                            ((min_page, reach), None)
                                        }
                                    } else {
                                        ((0.0, 0.0), None)
                                    };
                                    charts.doc.set_min_page_height(floor);
                                    // **The wheel belongs to the pane under the
                                    // pointer, and to one of them.** Over the rows it
                                    // scrolls them, and the chart's own wheel zoom
                                    // stands down for the frame; over the hero it is
                                    // the chart's, and the rows do not move.
                                    let over_grid =
                                        transposed && ui.rect_contains_pointer(rects.grid);
                                    charts.doc.wheel_taken = over_grid;
                                    // **A gesture holding a page origin pins the
                                    // rows.** A drag reads every frame's pointer
                                    // against the origin the page was drawn at when
                                    // the button went down, so a page that moves
                                    // under it keeps resolving to the tile the press
                                    // landed on while the reader watches the picture
                                    // slide — the ink and the clause part company and
                                    // the clause is the one that gets committed. The
                                    // clamp is skipped with it: a resize mid-gesture
                                    // re-clamps to a new reach, which moves the page
                                    // for exactly the same reason a wheel does.
                                    let latched = charts.doc.gesture_latched;
                                    let wheel = if reach > 0.0 && over_grid && !latched {
                                        ui.input(|i| i.smooth_scroll_delta.y)
                                    } else {
                                        0.0
                                    };
                                    if !latched {
                                        canvas_scroll = (canvas_scroll - wheel).clamp(0.0, reach);
                                    }
                                    let table: &[brightfield_engine::ColumnProfile] =
                                        held_table.as_slice();
                                    charts.shelf.list_state =
                                        protocol.doc.model.column_list().map(|l| {
                                            crate::app::ShelfListState {
                                                channel: l.channel(),
                                                tab: l.tab(),
                                                typing: l.typing(),
                                            }
                                        });
                                    // A statement's rows on the statement form are of no
                                    // node yet, so the grid keeps its title, as the lone
                                    // grid does.
                                    let mut split_heads = split_headers
                                        .as_ref()
                                        .filter(|_| grid_here && !grid_typed)
                                        .map(|(chart, grid)| {
                                            (
                                                CanvasHeader {
                                                    header: chart,
                                                    drawn: None,
                                                },
                                                CanvasHeader {
                                                    header: grid,
                                                    drawn: None,
                                                },
                                            )
                                        });
                                    let (hero_head, grid_head) = match split_heads.as_mut() {
                                        Some((chart, grid)) => (chart, Some(grid)),
                                        None => (&mut head, None),
                                    };
                                    let (mut drawn, picked, picked_scale, picked_sort) =
                                        if transposed {
                                            draw_transposed_pane_group(
                                                ui,
                                                body,
                                                charts,
                                                table,
                                                ws,
                                                item,
                                                mode,
                                                focused,
                                                canvas_scroll,
                                                split,
                                                drawn_layout,
                                                grid_scale,
                                                grid_sort,
                                                prepared_list,
                                                &mut dashboard_open_columns,
                                                hero_head,
                                                grid_head,
                                                &mut requests,
                                                affordances,
                                            )
                                        } else {
                                            let (panes, picked, picked_sort) =
                                                draw_canvas_pane_group(
                                                    ui,
                                                    body,
                                                    charts,
                                                    table,
                                                    ws,
                                                    item,
                                                    mode,
                                                    focused,
                                                    split,
                                                    drawn_layout,
                                                    grid_scale,
                                                    grid_sort,
                                                    &mut side_list_scroll,
                                                    &mut side_list_drawn,
                                                    &mut dashboard_open_columns,
                                                    grid_here,
                                                    hero_head,
                                                    grid_head,
                                                    &mut requests,
                                                    affordances,
                                                );
                                            (panes, picked, None, picked_sort)
                                        };
                                    if let Some((chart, grid)) = split_heads {
                                        drawn.headers = [chart.drawn.clone(), grid.drawn.clone()]
                                            .into_iter()
                                            .flatten()
                                            .collect();
                                        head.drawn = if grid_focused {
                                            grid.drawn
                                        } else {
                                            chart.drawn
                                        };
                                        // A press in either pane gives it focus, read
                                        // without taking the press from what is under it.
                                        pane_pressed = ui.input(|i| {
                                            use crate::node_activity::NodeActivity;
                                            let at = i
                                                .pointer
                                                .press_origin()
                                                .filter(|_| i.pointer.primary_pressed())
                                                .filter(|at| {
                                                    !dropped_row.is_some_and(|r| r.contains(*at))
                                                })?;
                                            if rects.hero.contains(at) {
                                                Some(NodeActivity::Chart)
                                            } else if rects.grid.contains(at) {
                                                Some(NodeActivity::Grid)
                                            } else {
                                                None
                                            }
                                        });
                                    }
                                    canvas_panes = drawn;
                                    // The edge between the two panes, after both of
                                    // them have drawn — see `drag_canvas_split` for
                                    // why the interaction is registered last, and why
                                    // a frame nobody dragged hands back the number it
                                    // was given.
                                    //
                                    // With the grid off the canvas there is no edge
                                    // to drag, and the split keeps its value for the
                                    // grid's return.
                                    if grid_here {
                                        canvas_split = drag_canvas_split(ui, body, split);
                                    }
                                    // The throw takes effect on the next frame, and it
                                    // takes the scroll with it: the two arrangements
                                    // scroll different panes over different pages, so
                                    // a reach carried across would start the new one
                                    // part way down.
                                    if let Some(next) = picked.filter(|next| *next != grid_layout) {
                                        grid_layout = next;
                                        canvas_scroll = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_scale.filter(|next| *next != grid_scale)
                                    {
                                        grid_scale = next;
                                        ui.ctx().request_repaint();
                                    }
                                    if let Some(next) =
                                        picked_sort.filter(|next| *next != grid_sort)
                                    {
                                        grid_sort = next;
                                        ui.ctx().request_repaint();
                                    }
                                } else if standalone_split && item == CHART {
                                    charts.doc.set_min_page_height(0.0);
                                    charts.doc.pane_views = None;
                                    charts.doc.wheel_taken = false;
                                    charts.doc.grid_density = Some(GridDensity::Compact);
                                    canvas_scroll = 0.0;
                                    let split = canvas_split;
                                    canvas_panes = draw_canvas_standalone_split(
                                        ui,
                                        body,
                                        charts,
                                        ws,
                                        item,
                                        mode,
                                        focused,
                                        &headed,
                                        split,
                                        &mut head,
                                        &mut requests,
                                        affordances,
                                    );
                                    canvas_split = drag_canvas_split(ui, body, split);
                                } else {
                                    charts.doc.set_plot_placements(wide_hero_placements_for(
                                        &charts.doc,
                                        true,
                                    ));
                                    if charts.doc.sync_grid_scales(None) {
                                        ui.ctx().request_repaint();
                                    }
                                    charts.doc.set_column_tile_height(None);
                                    charts.doc.set_min_page_height(0.0);
                                    charts.doc.pane_views = None;
                                    charts.doc.wheel_taken = false;
                                    canvas_scroll = 0.0;
                                    draw_canvas_chart_pane(
                                        ui,
                                        body,
                                        charts,
                                        ws,
                                        item,
                                        mode,
                                        focused,
                                        &headed,
                                        &mut head,
                                        &mut requests,
                                        affordances,
                                    );
                                }
                            }
                        },
                    );
                });
            regions.push((canvas.id, drawn.response.rect));
            let header_drawn = head.drawn;
            self.crumb_link_rect = header_drawn
                .as_ref()
                .and_then(|drawn| drawn.crumb_link)
                .map(|(rect, _)| rect);
            if header_drawn
                .as_ref()
                .and_then(|drawn| drawn.crumb_link)
                .is_some_and(|(_, clicked)| clicked)
            {
                crumb_back = true;
            }
            self.pane_header = header_drawn;
            if let Some(field) = self.charts.doc.grid_foot.preview_foot_click.take() {
                self.handle_preview_foot_click(&ctx, field);
            }
            // The pane of a split a press landed in takes focus, and a canvas
            // that has left the chart's page leaves it on the chart, which is
            // where the split opens unless `split-canvas` opened it from the
            // grid.
            //
            // A frame that began on the chart's page and drew no split (the
            // split closed, the model, a statement's preview) puts focus
            // back too. Read off the frame's own start rather than the latch
            // now, because a `split-canvas` from the grid moves the latch to
            // the chart's page before its first split frame is drawn.
            if canvas_panes.headers.len() == 2 {
                if let Some(pressed) = pane_pressed {
                    self.split_focus = pressed;
                }
            } else if matches!(
                canvas_holds,
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
            ) {
                self.split_focus = crate::node_activity::NodeActivity::Chart;
            }
            if !matches!(
                self.canvas_holds,
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
            ) {
                self.split_focus = crate::node_activity::NodeActivity::Chart;
            }

            self.regions = regions;
            self.strips = strips;
            self.dashboard_open_columns = dashboard_open_columns;
            self.node_grid_open_columns = node_grid_open_columns;
            self.canvas_panes = canvas_panes;
            self.canvas_scroll = canvas_scroll;
            self.side_list_scroll = if side_list_drawn {
                side_list_scroll
            } else {
                0.0
            };
            self.take_grid_layout(grid_layout, Some(ui.ctx()));
            self.set_grid_sort(grid_sort);
            self.set_grid_scale(grid_scale);
            self.canvas_split = canvas_split;
            // …and into the arrangement the shell saves, in the same
            // sentence. A drag that moved the edge and stopped there would be
            // an edge back in the middle on the next launch, which is the
            // half of "draggable" the card is actually about. Assigning the
            // unchanged value on a quiet frame leaves the tracker clean —
            // `DirtyTracker` compares live against saved, not against the
            // fact of a write.
            self.layout.live_mut().canvas_split = canvas_split;
            if let Some(next) = picks.projection {
                self.projection = next;
            }
            // A name picked in a collapsed rail's strip reopens it. Picking a
            // pane you cannot see is a gesture with no result, and the strip
            // stays live while the rail is down precisely so it is a way back
            // in — `the_collapsed_ledger_keeps_its_selector_strip_and_reopens_from_it`.
            if let Some(next) = picks.ledger {
                self.ledger_panel = next;
                self.collapsed.remove(&arrangement::LEDGER_RAIL);
            }
            if picks.inspector.is_some() {
                self.collapsed.remove(&arrangement::INSPECTOR_RAIL);
            }
            self.inspector_drawn = if inspector_collapsed {
                Vec::new()
            } else {
                inspector_sections
            };
            if let Some(section) = inspector_toggled {
                self.toggle_inspector_section(section);
            }
            match tile_action {
                Some(TilesAction::Open(index)) => {
                    self.open_panel_with_grid(index);
                }
                Some(TilesAction::Run) => {
                    self.run_protocol(&ctx);
                }
                None => {}
            }
            if self.model_behind_grid() {
                if model_back || crumb_back {
                    self.back_to_model();
                }
            } else if tile_back || crumb_back {
                self.back_to_panel_tiles_with(Some(&ctx));
            }
            for id in picks.collapse {
                self.toggle_rail_collapsed(id);
            }
        }

        for action in model_actions {
            self.perform_model_action(&ctx, action);
        }
        if let Some(table) = model_table_clicked {
            self.select_source(&ctx, &table);
        }
        // A click on the Protocol's spine while a table is in the grid: back to the model, and on
        // to another table's rows when that is what was clicked. Unsaved edits in the grid hold
        // the way back, and then the click does nothing else.
        match self.protocol.doc.take_spine_ask() {
            Some(crate::protocol::SpineAsk::Model) => {
                self.back_to_model();
            }
            Some(crate::protocol::SpineAsk::Table(table)) if self.back_to_model() => {
                self.select_source(&ctx, &table);
            }
            Some(crate::protocol::SpineAsk::Table(_)) => {}
            None => {}
        }
        self.status_rail_ui(ui, status_slot, graph_on_canvas, &mut requests);
        self.controls = self.name_controls(std::mem::take(&mut bar.controls));

        // The commands chosen from a menu since the last frame, applied with
        // the frame's own requests.
        self.take_menu_verbs(&mut requests);
        // A command clicked on the ribbon's row goes the way one chosen from a menu goes.
        // The row draws an unavailable command greyed and takes no click on it.
        if let Some(longname) = ribbon_clicked {
            requests.push(Request::VerbByPointer(Verb::new(longname)));
        }
        self.apply(&ctx, graph_on_canvas, requests);
        if run_in_full {
            self.run_as_it_stands(&ctx);
        }
        // An Encoding row clicked: the shelf's cell for its channel opens, as
        // the cell's own key opens it. After the frame's requests, because the
        // click also asked to focus the inspector, and the cell needs the
        // chart's pane focused.
        if let Some(channel) = self.charts.inspector_sections.take_go_to() {
            self.shelf_go_to(channel);
        }
        // A type chosen in the Column section's retype picker: the model behind the grid
        // takes it, after the panes have drawn, as the pane's own picker's choice is taken.
        self.take_inspector_retype(&ctx);
        // Cmd+S, after the panes have drawn: the YAML editor takes the chord while its text holds
        // the keyboard, saves its buffer and raises the window's Save, applied just above, so
        // what reaches here is a press from anywhere else.
        self.save_key(&ctx);
        // What the panes' own keys performed as they drew: the editor's Save.
        self.take_pane_keys_answered();
        self.quit_key(&ctx);
        // F2, and a place field entered this frame: a rename or move reopens the Protocol, so it
        // waits until every pane has drawn.
        self.rename_key(&ctx);
        // ⌘⇧U and ⌘⇧R, which reopen the Protocol as a rename does.
        self.untrust_key(&ctx);
        self.reload_key(&ctx);
        self.browser_key(&ctx);
        self.new_protocol_key(&ctx);
        self.preferences_key(&ctx);
        // What the menus read until the next frame.
        self.menu_state.publish(self.menu_rows());
        if std::mem::take(&mut self.location_pick_requested) && self.dialogs_allowed {
            if let Some(parent) = self
                .open_protocol_dir()
                .and_then(|d| d.parent().map(PathBuf::from))
            {
                if let Some(chosen) = rfd::FileDialog::new()
                    .set_title("Move the Protocol into")
                    .set_directory(&parent)
                    .pick_folder()
                {
                    crate::ask_grant::keep(std::slice::from_ref(&chosen));
                    self.place_move = Some(Move::Relocate(chosen));
                }
            }
        }
        if let Some(to) = self.place_move.take() {
            self.move_when_granted(&ctx, to);
        }
        // New Protocol's Other… raises a system picker, after the frame and only where dialogs are
        // allowed, as Choose… does.
        if std::mem::take(&mut self.new_protocol_pick_requested) && self.dialogs_allowed {
            if let Some(chosen) = rfd::FileDialog::new()
                .set_title("Make the Protocol in")
                .set_directory(crate::protocols_dir::root())
                .pick_folder()
            {
                crate::ask_grant::keep(std::slice::from_ref(&chosen));
                self.leave(&ctx, Leaving::Make(chosen));
            }
        }
        // Preferences' Choose…, on the same terms.
        if std::mem::take(&mut self.preferences_pick_requested) && self.dialogs_allowed {
            if let Some(chosen) = rfd::FileDialog::new()
                .set_title("Use as the Protocols folder")
                .set_directory(crate::protocols_dir::root())
                .pick_folder()
            {
                crate::ask_grant::keep(std::slice::from_ref(&chosen));
                self.choose_protocols_folder(&ctx, &chosen);
            }
        }
        if let Some((id, name)) = self.door_renamed.take() {
            self.rename_door_row(&ctx, &id, &name);
        }

        // The file dialog, after the frame and outside every borrow it took:
        // it raises a window this process did not lay out, so it may not run
        // inside the layout pass. On the Mac the open panel returns at once and
        // its choice comes back on the open queue; elsewhere the picker blocks
        // until answered. A cancelled dialog is not an error and says nothing —
        // the user changed their mind.
        //
        // `dialogs_allowed` is the gate, not an afterthought: the other tiers
        // that drive this method have no user in front of them, and a modal
        // raised there hangs until something kills it. Without a dialog the
        // ask is still taken and counted, so a headless test can assert that
        // Cmd+O, the palette or the door's Open asked.
        // The export's save dialog, on the same terms as the picker below it.
        if let Some(picture) = self.picture_to_save.take() {
            if self.dialogs_allowed {
                if let Some(path) = crate::chart_picture::ask_save_path(
                    picture.dir.as_deref(),
                    &format!("{}.png", picture.stem),
                ) {
                    self.save_picture(&ctx, &picture.image, &path);
                }
            }
        }
        if let Some(rows) = self.rows_to_save.take() {
            if self.dialogs_allowed {
                let (title, filter, ext) = match rows.format {
                    crate::export::DataFormat::Xlsx => {
                        ("Save table as Excel", "Excel workbook", ["xlsx"].as_slice())
                    }
                    crate::export::DataFormat::Csv => {
                        ("Save table as CSV", "CSV file", ["csv"].as_slice())
                    }
                    crate::export::DataFormat::Parquet => (
                        "Save table as Parquet",
                        "Parquet file",
                        ["parquet"].as_slice(),
                    ),
                };
                if let Some(path) = crate::chart_picture::ask_save_file(
                    rows.dir.as_deref(),
                    &rows.file_name,
                    title,
                    filter,
                    ext,
                ) {
                    self.save_rows(&ctx, &rows.db, &rows.table, rows.format, &path);
                }
            }
        }
        if let Some(archive) = self.archive_to_save.take() {
            if self.dialogs_allowed {
                if let Some(path) = crate::chart_picture::ask_save_file(
                    Some(archive.exports_dir.as_path()),
                    &archive.file_name,
                    "Save a copy to share",
                    "Protocol archive",
                    &["zip"],
                ) {
                    self.save_protocol_archive(&ctx, &archive.dir, &path);
                }
            }
        }
        // Taken whether or not a dialog may be raised, so an ask a headless window cannot answer
        // does not carry over to the next frame. The frame's requests are applied above this, but
        // a palette choice is applied later, in `overlay_ui` below, so an ask chosen from the
        // palette is taken by the next frame's block.
        self.picker_asked = std::mem::take(&mut self.pick_requested);
        if self.picker_asked {
            self.picker_asks += 1;
        }
        if self.picker_asked && self.dialogs_allowed {
            crate::data_file::pick(&self.open_queue, crate::open_queue::OpenRequest::of_paths);
        }
        self.trust_folder_menu_anchor = restricted_result.folder_menu_anchor;
        if restricted_result.toggle_folder_menu {
            self.trust_folder_menu_open = !self.trust_folder_menu_open;
            ctx.request_repaint();
        }
        if restricted_result.open_edition_url {
            ctx.open_url(egui::OpenUrl::new_tab(crate::edition::full_edition_url()));
        }
        if let Some(scope) = restricted_result.trust {
            self.trust_folder_menu_open = false;
            self.trust_restricted(&ctx, scope);
        }
        match missing_packs_action {
            Some(crate::asset_confirm::BannerAction::DownloadAndRun) => {
                self.download_and_run(&ctx);
            }
            Some(crate::asset_confirm::BannerAction::ManageAssets) => {
                self.open_downloaded_assets(&ctx);
            }
            None => {}
        }
        // An open held back for folders to grant, asked for now the frame is drawn.
        self.answer_grant_ask(&ctx);
        // The Protocols folder, which the managed edition's first launch and New Protocol ask for.
        self.answer_protocols_folder_ask(&ctx);
        // A saved Protocol picked off the door. No dialog and no gate: the path
        // came off a row this build already decided it can reopen, so unlike
        // the picker above this runs on every tier.
        if let Some((path, how)) = self.door_open_protocol.take() {
            // A second click on the row of a Protocol already opening is the same click.
            if self.opening_protocol() != Some(path.as_str()) {
                self.open_protocol_path_then(
                    &ctx,
                    &path,
                    ProtocolOpenTelemetry::User(how),
                    Some(AfterOpen::Nothing),
                );
            }
        }
        if graph_on_canvas {
            if !door {
                self.read_active_tab();
            }
            if bar.toggle_flow {
                self.protocol.doc.model.toggle_flow();
                self.protocol.doc.canvas.invalidate();
            }
        }
        // Run and the activity area are answered here, after the regions have drawn, for the
        // reason the band returns what was asked of it rather than doing it.
        if bar.run {
            let dispatch = self.dispatch_context();
            if self.run_protocol(&ctx) {
                self.teach_for_verb(&ctx, RUN_PROTOCOL, dispatch);
            }
        }
        // The Share button opens the menu, and closes it when it is open: a press on the anchor
        // is the button's to answer, not the menu's to dismiss.
        if bar.share {
            if matches!(self.overlay, Some(Overlay::ShareMenu(_))) {
                self.overlay = None;
                self.share_menu_drawn.clear();
                ctx.request_repaint();
            } else {
                let dispatch = self.dispatch_context();
                self.open_share_menu(&ctx);
                self.teach_for_verb(&ctx, crate::share_menu::SHARE, dispatch);
            }
        }
        if bar.download_cancel {
            self.cancel_asset_download(&ctx);
        }
        if bar.activity {
            if matches!(self.activity(), Some(TitleActivity::Downloading { .. })) {
                self.open_downloaded_assets(&ctx);
            } else {
                let dispatch = self.dispatch_context();
                self.open_ledger_on(LOG);
                self.teach_for_verb(&ctx, "open-run-log", dispatch);
            }
        }
        if bar.home {
            self.leave(&ctx, Leaving::Home);
        }
        // After the panes have drawn, because the controls rail dispatches a
        // slider's queued value inside its own draw — so this frame's gesture
        // is answered in this frame's banner, not the next one's.
        self.say_interaction_fault();

        // The overlay plane, over everything the frame drew, then the two
        // notification layers over that. All three draw nothing when empty,
        // so a frame with no overlay, no banner and no toast is
        // pixel-identical to one drawn before they existed.
        self.shelf_card(&ctx, graph_on_canvas);
        self.overlay_ui(&ctx, graph_on_canvas);
        self.trust_folder_menu_ui(&ctx, door);
        self.notifications.show(&ctx);
        self.toasts.show(&ctx);

        self.keyboard_held = ctx.memory(|m| m.focused().is_some());
        self.sweep();
        // A keep settled during this frame, by a Save or a restack, is rebound at the head of the
        // next, which is drawn whether or not another event comes.
        if self.charts.doc.shelf_keep_landed() {
            ctx.request_repaint();
        }
        if !self.telemetry_first_frame_done {
            self.telemetry_first_frame_done = true;
            self.telemetry.start_after_first_frame();
        }
    }

    /// The menu bar's rows, read against what the window holds now.
    #[must_use]
    pub fn menu_rows(&self) -> Vec<crate::menu_bar::MenuRow> {
        crate::menu_bar::menu_rows(&self.situation(), self.sheet())
    }

    /// The rows the last frame published, shared by clone with whatever draws
    /// the menus.
    #[must_use]
    pub fn menu_state(&self) -> crate::menu_bar::MenuState {
        self.menu_state.clone()
    }

    /// Which menus this window's host draws: the native bar's, or the ones
    /// the mark opens. A window draws for a host with a menu bar until
    /// [`Self::set_menu_host`] says otherwise, as `main` does for the build's
    /// host.
    #[must_use]
    pub fn menu_host(&self) -> crate::menu_bar::MenuHost {
        self.menu_host
    }

    /// Say which menus this window's host draws.
    pub fn set_menu_host(&mut self, host: crate::menu_bar::MenuHost) {
        self.menu_host = host;
    }

    /// [`Self::set_menu_host`], as a window is built.
    #[must_use]
    pub fn on_menu_host(mut self, host: crate::menu_bar::MenuHost) -> Self {
        self.menu_host = host;
        self
    }

    /// The sentence said for the last command the window refused, chosen from
    /// a menu or by its key — a test hook, since the toast layer does not give
    /// its text back.
    #[must_use]
    pub fn menu_said(&self) -> Option<&str> {
        self.menu_said.as_deref()
    }

    /// **Take the commands chosen from a menu** off the open queue into the
    /// frame's requests. One a sheet stops is dropped; one chosen under a
    /// picker closes the picker first; one the
    /// window cannot take now says its sentence in a toast and is not applied.
    fn take_menu_verbs(&mut self, requests: &mut Vec<Request>) {
        for longname in self.open_queue.take_verbs() {
            let sheet = self.sheet();
            if sheet.stops(longname) {
                continue;
            }
            if sheet == crate::menu_bar::Sheet::None {
                self.overlay = None;
            }
            match self.availability_of(longname) {
                Some(brightfield_keys::Availability::Available) => {
                    requests.push(Request::VerbByPointer(Verb::new(longname)));
                }
                Some(brightfield_keys::Availability::Missing(sentence)) => {
                    self.record_telemetry_command_refused(longname);
                    self.toasts
                        .push(Toast::new(Severity::Info, sentence.clone()));
                    self.menu_said = Some(sentence);
                }
                None => {}
            }
        }
    }

    /// **Save what the window holds that no file does**: the YAML editor's buffer when it is
    /// edited, whether or not the editor has the keyboard, then the Protocol while work is left
    /// to write ([`Self::anything_to_save`]). With no work pending it writes no file
    /// (`cmd_s_with_nothing_pending_writes_nothing`).
    fn save_everything(&mut self, ctx: &egui::Context) {
        // An operation being made is kept first, when Enter would keep it, and recorded with
        // the rest. One that cannot be kept stays open, saying why, and the rest is saved.
        if self.charts.doc.making().is_some() {
            self.keep_making(ctx);
        }
        if !self.anything_to_save() {
            return;
        }
        if !self.save_editor_buffer() || !self.save_model_draft(ctx) {
            return;
        }
        if self.anything_to_save() {
            self.save_protocol(ctx);
        }
    }

    /// Whether `save-protocol` has anything to write: work the chart document holds and no file
    /// does, or a Protocol whose manifest is not on disk yet. With neither, Cmd+S writes nothing,
    /// so a habitual press touches no file and wakes no watcher.
    fn anything_to_save(&self) -> bool {
        self.has_unsaved_work()
            || self.protocol.doc.model.source().is_some_and(|source| {
                !crate::one_step::OneStepProtocol::manifest_path_in(&source.dir).is_file()
            })
    }

    /// Turn the grid between its stored and its formatted values, where the
    /// verb is available. Answers whether the grid changed.
    fn toggle_stored_values(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(
            self.availability_of(SHOW_STORED_VALUES),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        crate::data_grid::set_showing_stored(ctx, !crate::data_grid::showing_stored(ctx));
        ctx.request_repaint();
        true
    }

    /// Switch the node in focus to an activity if one of the activity verbs'
    /// keystrokes is down this frame. Gated exactly as [`Self::home_key`] is.
    /// A key whose activity cannot be taken says why in a toast, as a menu
    /// command does.
    fn activity_keys(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        for (token, longname) in self.activity_bindings {
            if token.is_some_and(|t| consume_token(ctx, t)) && !self.refuse_key(ctx, longname) {
                self.answered(longname);
                self.perform_activity(ctx, longname);
            }
        }
    }

    /// **The node whose activities the window offers**: the model step while
    /// the model pane holds the canvas, the node a grid lists, the chart on
    /// the canvas with the table it reads, or, over the graph, the node
    /// selected there: a viewable node, or a chart with the table it reads.
    /// `None` on the front door and for a chart with no Protocol behind it.
    #[must_use]
    pub fn node_in_focus(&self) -> Option<crate::node_activity::FocusedNode> {
        use crate::node_activity::FocusedNode;
        if self.front_door_is_live() {
            return None;
        }
        if self.model.as_ref().is_some_and(ModelDoc::shown) {
            return Some(FocusedNode::Model);
        }
        let model = &self.protocol.doc.model;
        match &self.canvas_holds {
            // Over a draft, Grid, Chart and New chart act on the table it reads.
            CanvasHolds::View { node, .. } | CanvasHolds::Draft { table: node } => {
                Some(FocusedNode::Table(node.clone()))
            }
            CanvasHolds::Dashboard { node, table } => Some(FocusedNode::Chart {
                node: node.clone(),
                table: table.clone(),
            }),
            CanvasHolds::Graph => {
                let node = model.selected()?;
                if model.is_viewable(node) {
                    return Some(FocusedNode::Table(node.clone()));
                }
                // The held chart reads the held table, whichever of its
                // tables the graph lists first.
                let table = if model.held_chart() == Some(node) {
                    model.table()?
                } else {
                    model.table_read_by(node)?
                };
                Some(FocusedNode::Chart {
                    node: node.clone(),
                    table: table.clone(),
                })
            }
            CanvasHolds::Chart => None,
        }
    }

    /// **The chart the window can draw for `table`**: of the charts that read
    /// it ([`ProtocolModel::charts_reading`]), the one the chart document
    /// holds. The window holds one table's rows and one chart, so that is the
    /// held table's dashboard, and no other table has one to show.
    #[must_use]
    pub fn chart_reading(&self, table: &AssetId) -> Option<AssetId> {
        let model = &self.protocol.doc.model;
        let held = model.held_chart()?;
        (model.table() == Some(table) && model.charts_reading(table).contains(held))
            .then(|| held.clone())
    }

    /// **The chart Chart puts on the canvas for `node`**, with the table it
    /// reads, when there is one answer: for a table or view, the one chart
    /// that reads it ([`ProtocolModel::charts_reading`]); for a chart or
    /// dashboard of the graph, itself, which opens from its file when the
    /// window does not hold it. `None` for a table no chart reads, where Chart
    /// opens a draft, and one several read, where it asks which.
    #[must_use]
    pub fn chart_for(
        &self,
        node: &crate::node_activity::FocusedNode,
    ) -> Option<(AssetId, AssetId)> {
        use crate::node_activity::FocusedNode;
        let model = &self.protocol.doc.model;
        match node {
            FocusedNode::Table(table) => match model.charts_reading(table).as_slice() {
                [chart] => Some((chart.clone(), table.clone())),
                _ => None,
            },
            FocusedNode::Chart { node, table } => model
                .is_chart_node(node)
                .then(|| (node.clone(), table.clone())),
            FocusedNode::Model => None,
        }
    }

    /// **Switch the node in focus to the activity `verb` names**, where the
    /// window can. Answers whether the canvas now shows it.
    ///
    /// Grid puts the node's rows on the canvas, or the rows a chart reads.
    /// Chart puts on the chart in focus, or the one chart that reads the node;
    /// over a node no chart reads it opens a draft, and over one several read
    /// it asks which ([`Self::show_chart_over`]).
    /// Relate brings the model pane back from behind a table's grid,
    /// and is already taken while the pane holds the canvas. The node, the
    /// selected column and the grid's cursor are left as they were, so a trip
    /// from the chart to the grid and back comes back to the same place.
    fn perform_activity(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        use brightfield_keys::activity::{RELATE, SHOW_CHART, SHOW_GRID};
        if !matches!(
            self.availability_of(verb),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        let focus = self.node_in_focus();
        let table = focus.as_ref().and_then(|f| f.table()).cloned();
        // **In a split, the activity keys act on the pane with focus.** Grid
        // on the grid's pane and Chart on the chart's are already taken;
        // Chart on the grid's pane moves focus to the chart beside it while
        // that chart is the one chart that reads the table, since the window
        // draws one chart. With none or several, it opens the draft or asks
        // which, as it does outside a split. Grid on the chart's pane is the
        // table's grid, alone, as it is from a chart that is not split.
        if self.split_partner().is_some() {
            use crate::node_activity::NodeActivity;
            match (verb, self.split_focus) {
                (SHOW_GRID, NodeActivity::Grid) | (SHOW_CHART, NodeActivity::Chart) => return true,
                (SHOW_CHART, NodeActivity::Grid)
                    if table
                        .as_ref()
                        .is_some_and(|t| self.only_the_held_chart_reads(t)) =>
                {
                    self.split_focus = NodeActivity::Chart;
                    ctx.request_repaint();
                    return true;
                }
                _ => {}
            }
        }
        let taken = match verb {
            SHOW_GRID => match table {
                Some(node) => {
                    self.graph_reached_from = None;
                    self.canvas_holds = CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    };
                    true
                }
                None => false,
            },
            SHOW_CHART => match focus {
                Some(focus) => self.show_chart_over(ctx, &focus),
                None => false,
            },
            RELATE => self.model.as_ref().is_some_and(ModelDoc::shown) || self.back_to_model(),
            _ => false,
        };
        if taken {
            ctx.request_repaint();
        }
        taken
    }

    /// **The grid's half of the split**, while the canvas draws one: the
    /// rows of the table the dashboard on the canvas reads, as the grid's
    /// pane holds them. The canvas's own latch, [`Self::canvas_holds`], is the
    /// dashboard, whichever pane has focus ([`Self::focused_canvas_pane`]).
    ///
    /// A split pairs the chart a generated dashboard draws with the rows of
    /// the table it reads, so there is one for the held dashboard and nothing
    /// else on the canvas. `None` while the split is closed, the model or a
    /// panel holds the canvas, or the chart has no tiles to draw as the pair.
    #[must_use]
    pub fn split_partner(&self) -> Option<CanvasHolds> {
        if !self.split_open {
            return None;
        }
        self.split_partner_of(&self.canvas_holds)
    }

    /// The rows a split would pair with `holds` were the split open: what
    /// [`Self::split_partner`] answers for the canvas, asked of what the
    /// canvas would hold.
    fn split_partner_of(&self, holds: &CanvasHolds) -> Option<CanvasHolds> {
        if self.tiles.is_some()
            || self.model.as_ref().is_some_and(ModelDoc::shown)
            || self.model_behind_grid()
            || self.charts.doc.stacked_tiles().is_none()
        {
            return None;
        }
        let model = &self.protocol.doc.model;
        // The chart the document holds: the held chart, or a draft, over the
        // held table.
        match holds {
            CanvasHolds::Dashboard { node, table }
                if model.held_chart() == Some(node) && model.table() == Some(table) =>
            {
                Some(CanvasHolds::View {
                    node: table.clone(),
                    view: NodeView::Grid,
                })
            }
            CanvasHolds::Draft { table }
                if model.table() == Some(table)
                    && self
                        .charts
                        .draft
                        .as_ref()
                        .is_some_and(|d| &d.table == table) =>
            {
                Some(CanvasHolds::View {
                    node: table.clone(),
                    view: NodeView::Grid,
                })
            }
            _ => None,
        }
    }

    /// Whether the canvas holds a standalone chart opened with no Protocol
    /// behind it (not a Protocol's panel tile).
    fn is_standalone_chart(&self) -> bool {
        matches!(self.canvas_holds, CanvasHolds::Chart) && self.tiles.is_none()
    }

    /// Whether the canvas holds a live standalone chart whose rows Split can
    /// show beside it.
    fn standalone_chart_can_split(&self) -> bool {
        self.is_standalone_chart()
            && self.charts.doc.is_live()
            && !self.model.as_ref().is_some_and(ModelDoc::shown)
            && !self.model_behind_grid()
    }

    /// **Whether Split would change the canvas**: a split pair to close, a
    /// live standalone chart to show its rows beside, a table's grid with a
    /// chart that reads it, or a chart whose rows the split would open. What
    /// [`Self::split_canvas`] does, asked without doing it, so Split is greyed
    /// with its sentence over the graph
    /// (`the_protocol_palette_greys_split_over_the_graph_with_its_sentence`).
    fn canvas_splits(&self) -> bool {
        if self.standalone_chart_can_split() || self.split_partner().is_some() {
            return true;
        }
        let opened = match &self.canvas_holds {
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } => match self.chart_reading(node) {
                Some(chart) => CanvasHolds::Dashboard {
                    node: chart,
                    table: node.clone(),
                },
                None => return false,
            },
            holds => holds.clone(),
        };
        self.split_partner_of(&opened).is_some()
    }

    /// Whether a live standalone chart is currently split with its rows on the
    /// canvas.
    fn standalone_split_open(&self) -> bool {
        self.split_open && self.standalone_chart_can_split()
    }

    /// The activity the canvas's pane with focus shows: in a split, the pane
    /// a press last landed in. `None` while the canvas holds no node's pane:
    /// the graph, the tiles, a bare chart.
    #[must_use]
    pub fn focused_canvas_pane(&self) -> Option<crate::node_activity::NodeActivity> {
        use crate::node_activity::NodeActivity;
        if self.model.as_ref().is_some_and(ModelDoc::shown) {
            return Some(NodeActivity::Model);
        }
        match &self.canvas_holds {
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            } => Some(NodeActivity::Grid),
            CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
                if self.split_partner().is_some() =>
            {
                Some(self.split_focus)
            }
            CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } => Some(NodeActivity::Chart),
            _ => None,
        }
    }

    /// **Split the canvas, or close the pane without focus.** Answers whether
    /// the canvas changed.
    ///
    /// Split, the node in focus keeps its pane and its other activity opens
    /// beside it: the chart beside a table's grid, the rows beside a chart.
    /// Where the node has no other activity the window can draw, nothing changes.
    fn split_canvas(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(
            self.availability_of(SPLIT_CANVAS),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        use crate::node_activity::NodeActivity;
        // A live standalone chart has no Protocol table node for a lone grid,
        // so Split toggles its live rows beside the chart and back to one pane.
        if self.standalone_split_open() {
            self.split_open = false;
            self.split_focus = NodeActivity::Chart;
            let _ = self.charts.doc.foot_cancel();
            if self.ws().focus() == Some(PaneKey::new(DATA)) {
                self.ws_mut().set_focus(PaneKey::new(CHART));
            }
            ctx.request_repaint();
            return true;
        }
        if self.standalone_chart_can_split() {
            self.split_open = true;
            self.split_focus = NodeActivity::Chart;
            ctx.request_repaint();
            return true;
        }
        if let Some(grid) = self.split_partner() {
            // The chart's pane has focus: the rows beside it close, and the
            // chart's page stays alone until it is split again. The grid's has
            // it: the chart closes, and the grid is the table's, alone.
            match self.split_focus {
                NodeActivity::Grid => self.canvas_holds = grid,
                _ => self.split_open = false,
            }
            ctx.request_repaint();
            return true;
        }
        let before = (self.split_open, self.canvas_holds.clone(), self.split_focus);
        // From a table's grid, its chart opens beside it and the grid keeps
        // focus; from a chart, its rows open beside it.
        if let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = &self.canvas_holds
        {
            if let Some(chart) = self.chart_reading(node) {
                self.canvas_holds = CanvasHolds::Dashboard {
                    node: chart,
                    table: node.clone(),
                };
                self.split_focus = NodeActivity::Grid;
            }
        } else {
            self.split_focus = NodeActivity::Chart;
        }
        self.split_open = true;
        if self.split_partner().is_none() {
            (self.split_open, self.canvas_holds, self.split_focus) = before;
            return false;
        }
        ctx.request_repaint();
        true
    }

    /// **Take back the last column kept from the shelf**, from whichever way
    /// `undo` was asked: the key with the pane or the band holding the keys,
    /// the list's `u` or `⌘Z`, or a click on the status band.
    ///
    /// The page is redrawn by [`ChartDoc::undo_shelf_edit`]; what it leaves for
    /// the window is the band, whose cells read the channels the spec binds
    /// and so name the column taken back to, and an open list, whose cursor
    /// goes to the column its channel holds again. Returns whether an edit was
    /// taken back.
    fn shelf_undo(&mut self) -> bool {
        if self.charts.doc.undo_shelf_edit().is_none() {
            return false;
        }
        self.rebind_shelf();
        true
    }

    /// Rebind the shelf to a keep that landed after its page loaded on a
    /// worker. The band and an open list take the channels, settings and marks
    /// of the page kept, which a preview asked for over the keep may have
    /// replaced on screen. The list's cursor goes to the column kept if it
    /// rested on the column held before; one the reader moved stays.
    fn rebind_shelf_after_keep(&mut self) {
        let Some((live, composed)) = self.charts.doc.shelf_kept_page() else {
            return;
        };
        let Some(channels) = page_shelf_channels(live, composed) else {
            return;
        };
        let (settings, marks) = {
            let table = node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
            (
                page_axis_settings(&self.charts.doc, live, composed, &channels, table),
                page_offered_marks(live, composed, table),
            )
        };
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.set_channels(channels.clone());
        }
        self.protocol
            .doc
            .model
            .rehold_column_list(channels, settings, marks);
    }

    /// Set the shelf band's cells, and an open list's cursor, to the channels
    /// the page drawn binds: what a page loaded by `u` or by the Versions panel
    /// leaves for the window, since the band reads what it was last given.
    fn rebind_shelf(&mut self) {
        // This rebinds to any keep that landed too, so the next frame need not.
        self.charts.doc.take_shelf_keep_landed();
        if let Some(channels) = hero_shelf_channels(&self.charts.doc) {
            if let Some(band) = self.charts.shelf.band.as_mut() {
                band.set_channels(channels.clone());
            }
            let (settings, marks) = {
                let table = node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
                (
                    hero_axis_settings(&self.charts.doc, &channels, table),
                    hero_offered_marks(&self.charts.doc, table),
                )
            };
            if let Some(settings) = settings {
                self.protocol.doc.model.set_column_list_settings(settings);
            }
            if let Some(marks) = marks {
                self.protocol.doc.model.set_column_list_marks(marks);
            }
            self.protocol.doc.model.rebind_column_list(channels);
        }
    }

    /// Whether the hero's pane is the focused one — the pane the shelf band
    /// hangs in, and the situation `e` is taken in.
    fn hero_has_focus(&self) -> bool {
        self.ws().focus() == Some(PaneKey::new(CHART))
    }

    /// **Give the shelf band and its list their keys**, ahead of every other
    /// bare key.
    ///
    /// Three levels, one a press. With the hero's pane focused, `e` — the
    /// registry's key for `set-channel` — hands the keys to the band; the band's
    /// own keys then open a cell, and a cell opens the Outline's list of that
    /// channel's columns, which takes the keys from there. `Esc` steps back the
    /// same way: the list's query, the list, the band's cell, the band, then the
    /// pane. While the shelf holds them its bare keys are its own and no other
    /// handler sees them, so `x` opens the x cell and does not cycle the axis
    /// lock; with the pane holding them `x` is the axis lock's as before.
    ///
    /// **Why this runs before [`Self::overlay_open_keys`]**: `/` is the list's
    /// query and the registry's jump, and a space or a `?` typed into a query is
    /// text and not a palette or a help sheet.
    ///
    /// The shelf lets go where the pane does: another pane takes focus, the
    /// graph takes the canvas, or the frame before drew no band. **A press in
    /// the Outline while it draws the shelf's list is not another pane taking
    /// focus**: the list is the shelf's, so the press is the shelf's and the
    /// hero's pane keeps the focus, which is how a click on a row reaches the
    /// list and keeps its column.
    ///
    /// What the list reported — a key's, or the pointer's on the frame before —
    /// is acted on here, on a frame with a key in it and on one without:
    /// [`Self::shelf_apply`].
    fn shelf_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        let last = self.charts.shelf.drawn.take();
        // A click on a cell opened it on the band, which is the same way in as
        // the key: the pane is focused, the band holds the keys, the list opens.
        if last.as_ref().is_some_and(|d| d.clicked.is_some()) {
            self.ws_mut().set_focus(PaneKey::new(CHART));
            self.charts.shelf.holds = true;
            self.shelf_sync_list();
        }
        // A click on a part of an axis is the same way in again, on that part's
        // row. It is taken whether or not a band was drawn, so a request made on
        // a frame the band was not drawn on is not held for a later one.
        if let Some(hit) = self.charts.doc.take_axis_request() {
            if last.is_some() {
                self.shelf_open_axis(hit);
            }
        }
        if self.ws().focus() == Some(PaneKey::new(OUTLINE))
            && self.protocol.doc.model.column_list().is_some()
        {
            self.ws_mut().set_focus(PaneKey::new(CHART));
        }
        if graph_on_canvas || last.is_none() || !self.hero_has_focus() {
            self.shelf_release();
            // A chart that draws no band, such as one with no live spec behind
            // it, has no shelf for `e` to open, and `e` says so.
            let on_chart = self
                .situation()
                .selected
                .contains(&brightfield_keys::Selected::Chart);
            if on_chart
                && last.is_none()
                && self.hero_has_focus()
                && self.overlay.is_none()
                && !ctx.egui_wants_keyboard_input()
                && shelf_entry_key()
                    .is_some_and(|key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)))
            {
                self.refuse_key(ctx, "set-channel");
            }
            return;
        }
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let mut owned = self.charts.shelf.holds;
        let mut at = 0;
        let mut fed = false;
        while at < events.len() {
            if self.protocol.doc.model.column_list().is_some() {
                let reports = self.protocol.doc.model.feed_column_list(&events[at..]);
                self.shelf_apply(reports);
                fed = true;
                break;
            }
            let event = &events[at];
            at += 1;
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            // `u` and `⌘Z` take back the last kept column from the band at any
            // level, with a cell open or none.
            if self.charts.shelf.holds && crate::shelf::undoes(*key, *modifiers) {
                owned = true;
                self.answered(crate::shelf::UNDO);
                self.shelf_undo();
                continue;
            }
            if !modifiers.is_none() {
                continue;
            }
            if self.charts.shelf.holds {
                owned = true;
                self.shelf_band_key(*key, *modifiers);
            } else if shelf_entry_key() == Some(*key) {
                self.charts.shelf.holds = true;
                owned = true;
                self.answered("set-channel");
            }
        }
        // A frame with no key for the list still carries what the pointer
        // did to it on the frame before: a row moved over, a row clicked.
        if !fed && self.protocol.doc.model.column_list().is_some() {
            let reports = self.protocol.doc.model.feed_column_list(&[]);
            if !reports.is_empty() {
                self.shelf_apply(reports);
                ctx.request_repaint();
            }
        }
        if owned {
            let typing = self
                .protocol
                .doc
                .model
                .column_list()
                .is_some_and(crate::shelf::ColumnList::typing);
            // egui reads `Tab` at the head of a pass, before any code of ours
            // runs, as a request to move focus to the next widget that takes
            // it. A key the shelf owns must not also be that: the widget that
            // took focus would hold the keyboard, `egui_wants_keyboard_input`
            // would answer for it, and the next `j` would reach no list. The
            // request is withdrawn here, ahead of the pass's widgets.
            if events.iter().any(is_bare_tab) {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            ctx.input_mut(|i| i.events.retain(|e| !shelf_owns(e, typing)));
        }
    }

    /// **Open the settings of the axis a click landed on, on the row its part
    /// belongs to**: the title to `title`, the tick labels to `format`, the axis
    /// line to `range`. It is the way `x` or `y`, `Tab` and the `j`s down to the
    /// row would go: the pane is focused, the band holds the keys and has the
    /// channel's cell open, and the list is turned to the settings with its
    /// cursor on the row. A preview of a column belongs to the columns, so it is
    /// backed out of, as `Tab` backs it out. With the navigator rail shut the
    /// list is the card hung from the cell, which draws the same list.
    fn shelf_open_axis(&mut self, hit: crate::pipeline::AxisHit) {
        use brightfield_render::channel::Channel;
        let channel = match hit.channel {
            Channel::X => ShelfChannel::X,
            Channel::Y => ShelfChannel::Y,
            _ => return,
        };
        let row = match hit.part {
            crate::pipeline::AxisPart::Title => crate::shelf::TITLE_ROW,
            crate::pipeline::AxisPart::Labels => crate::shelf::FORMAT_ROW,
            crate::pipeline::AxisPart::Line => crate::shelf::RANGE_ROW,
        };
        if !self.shelf_go_to(channel) {
            return;
        }
        if self.protocol.doc.model.open_column_list_on_row(row) {
            self.charts.doc.drop_shelf_preview();
        }
    }

    /// **Open `channel`'s cell on the shelf**, as its key does from the band:
    /// the hero pane is focused, the band holds the keys, and the cell's list
    /// opens. `false` when no band has been drawn to open it on.
    fn shelf_go_to(&mut self, channel: ShelfChannel) -> bool {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return false;
        };
        band.activate(channel);
        self.ws_mut().set_focus(PaneKey::new(CHART));
        self.charts.shelf.holds = true;
        self.shelf_sync_list();
        true
    }

    /// A bare key while the band has the keys and no list is open.
    ///
    /// `Esc` with no cell open hands the keys back to the pane, which is the
    /// level the band's own `back-out-of-shelf` has no cell left to leave.
    fn shelf_band_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return;
        };
        if key == egui::Key::Escape && band.active().is_none() {
            self.charts.shelf.holds = false;
            self.answered("back-out-of-shelf");
            return;
        }
        band.press(key, modifiers);
        self.shelf_sync_list();
    }

    /// Open the Outline's list on the band's open cell, or close it where no
    /// cell is open. Switching onto a different cell drops any standing shelf
    /// preview first so settings and mark availability are always judged
    /// against the kept plot rather than another cell's preview.
    fn shelf_sync_list(&mut self) {
        let Some(active) = self.charts.shelf.band.as_ref().map(|b| b.active()) else {
            return;
        };
        match active {
            Some(channel) => {
                let open = self.protocol.doc.model.column_list().map(|l| l.channel());
                if open != Some(channel) {
                    self.charts.doc.drop_shelf_preview();
                    if let Some(channels) = hero_shelf_channels(&self.charts.doc) {
                        if let Some(band) = self.charts.shelf.band.as_mut() {
                            band.set_channels(channels);
                        }
                    }
                    let channels = self
                        .charts
                        .shelf
                        .band
                        .as_ref()
                        .expect("band checked above")
                        .channels()
                        .clone();
                    self.protocol.doc.model.open_column_list(
                        &self.charts.shelf.tile,
                        channel,
                        channels.clone(),
                    );
                    let (settings, marks) = {
                        let table =
                            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
                        (
                            hero_axis_settings(&self.charts.doc, &channels, table),
                            hero_offered_marks(&self.charts.doc, table),
                        )
                    };
                    if let Some(settings) = settings {
                        self.protocol.doc.model.set_column_list_settings(settings);
                    }
                    if let Some(marks) = marks {
                        self.protocol.doc.model.set_column_list_marks(marks);
                    }
                }
            }
            None => self.protocol.doc.model.close_column_list(),
        }
    }

    /// **Act on what the list decided**, by its keys or by the pointer.
    ///
    /// - The cursor moved to a column: the hero is drawn with it on the open
    ///   cell's channel, as a preview ([`ChartDoc::preview_shelf_column`]),
    ///   and the window is not marked unsaved. Of the moves in one batch only
    ///   the last is drawn, so a key held down loads the page once a frame and
    ///   not once a row.
    /// - A column kept, by `Enter` or a click: it is kept
    ///   ([`ChartDoc::keep_shelf_column`]), which joins its edits to the edits
    ///   Save writes; the list closes and the band keeps the keys, as the cell
    ///   is left with its column chosen.
    /// - `Esc` out of the list: the preview is backed out of, and the hero is
    ///   drawn as it was kept; the list closes and the band's cell with it.
    /// - Another channel named, by letter or by `h` `l`: the preview, which
    ///   belongs to the cell it was made in, is backed out of, and that cell
    ///   opens.
    /// - `u`, or `⌘Z` from the query: the preview is backed out of and the last
    ///   kept column is taken back ([`Self::shelf_undo`]); the list stays open
    ///   with its cursor on the column the channel holds again.
    /// - `Tab` turned the list to the channel's settings, an axis's or colour's:
    ///   the preview is backed out of, and the rows read the chart as it was kept.
    /// - A typed settings row's field holds a value (the title's words, a tick
    ///   count): the hero is drawn with it as a preview
    ///   ([`ChartDoc::preview_axis_row`]), and of the previews in one batch the
    ///   last is the one drawn; the field emptied, refused or dropped by `Esc`
    ///   backs the preview out, and `Enter` keeps the value as a step is kept.
    fn shelf_apply(&mut self, reports: Vec<ListReport>) {
        let Some(band) = self.charts.shelf.band.as_mut() else {
            return;
        };
        let table: &[brightfield_engine::ColumnProfile] =
            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        let mut moved: Option<(ShelfChannel, String)> = None;
        // Whether the batch leaves the list closed — the last report that
        // decides it wins. Closed once the batch is read, because the profile
        // the columns are checked against is borrowed from the same model.
        let mut close = false;
        // Whether the batch asked to take back the last kept column, done once
        // the batch is read for the reason `close` is.
        let mut undo = false;
        // Whether a settings row was written, so the open list reads the chart as
        // it is now.
        let mut rewrote = false;
        // The last typed-row preview of the batch: `Some(None)` takes the preview
        // back, `None` leaves the page as it is.
        let mut previewed: Option<Option<RowEdit>> = None;
        for report in reports {
            match report {
                ListReport::Moved(column) => {
                    previewed = None;
                    moved = band.active().map(|channel| (channel, column));
                }
                ListReport::Kept(column) => {
                    moved = None;
                    if let Some(channel) = band.active() {
                        if channel == ShelfChannel::Mark {
                            if let Some(kind) =
                                brightfield_spec::vocab::MarkKind::from_wire(&column)
                            {
                                self.charts.doc.keep_shelf_mark(HERO_PLOT, kind);
                            }
                        } else {
                            self.charts
                                .doc
                                .keep_shelf_column(HERO_PLOT, channel, &column, table);
                        }
                    }
                    band.leave();
                    close = true;
                }
                ListReport::BackedOut => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                    band.leave();
                    close = true;
                }
                ListReport::GoTo(channel) | ListReport::Beside(channel) => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                    band.activate(channel);
                    close = false;
                }
                ListReport::Undo => {
                    moved = None;
                    undo = true;
                }
                // A preview belongs to the columns: turned to the settings or
                // set tab, the chart is drawn as it was kept, and those tabs
                // read that chart. Turned back, the list reports the column its
                // cursor lands on, which is drawn as a preview as any move is.
                ListReport::Turned(ListTab::Settings | ListTab::Set) => {
                    moved = None;
                    self.charts.doc.drop_shelf_preview();
                }
                ListReport::Turned(ListTab::Columns) => {}
                // A settings row stepped, clicked or put back to auto: written to
                // the plot and drawn at once. The list is handed the rows again
                // once the batch is read, below.
                ListReport::Set(edit) => {
                    moved = None;
                    previewed = None;
                    rewrote |= self.charts.doc.set_axis_row(HERO_PLOT, &edit);
                }
                // A typed row's field holds a value: drawn, not kept. Of the
                // previews in one batch only the last is drawn, as of the moves.
                ListReport::Preview(edit) => {
                    moved = None;
                    previewed = Some(edit);
                }
                // The status band derives its refusal line each frame from the
                // open field's own refusal, so this report only drops any
                // standing preview.
                ListReport::Refused(_) => {
                    moved = None;
                    previewed = Some(None);
                }
            }
        }
        match previewed {
            Some(Some(edit)) => {
                self.charts.doc.preview_axis_row(HERO_PLOT, &edit);
            }
            Some(None) => {
                self.charts.doc.drop_shelf_preview();
            }
            None => {}
        }
        if let Some((channel, column)) = moved {
            if channel == ShelfChannel::Mark {
                if let Some(kind) = brightfield_spec::vocab::MarkKind::from_wire(&column) {
                    self.charts.doc.preview_shelf_mark(HERO_PLOT, kind);
                }
            } else {
                self.charts
                    .doc
                    .preview_shelf_column(HERO_PLOT, channel, &column, table);
            }
        }
        if undo {
            self.shelf_undo();
        }
        if rewrote {
            self.rebind_shelf();
        }
        if close {
            self.protocol.doc.model.close_column_list();
        }
    }

    /// Hand every key back to the pane: the band's cell closes, its list closes,
    /// a column it was previewing is backed out of, and the band lets go.
    fn shelf_release(&mut self) {
        if let Some(band) = self.charts.shelf.band.as_mut() {
            band.leave();
        }
        // A column the list drew and nobody kept goes with the list. A column
        // an Outline chip is drawing is the chip's, and goes with the pointer.
        if !self.chip_preview_is_up() {
            self.charts.doc.drop_shelf_preview();
        }
        if self.charts.shelf.holds {
            self.charts.shelf.holds = false;
            self.protocol.doc.model.close_column_list();
        }
        self.charts.doc.set_shelf_refusal(None);
    }

    /// **Hang the shelf's list from its cell as a card, while the navigator rail
    /// is shut.**
    ///
    /// The list is the Outline's, and the Outline lives in the navigator rail:
    /// with the rail shut nothing draws it, and a cell opened onto it would open
    /// onto nothing. So the list is drawn as a card, [`crate::shelf::CARD_WIDTH`]
    /// wide, from the open cell down over the plot
    /// ([`ProtocolModel::show_column_list_card`]). With the rail open the
    /// Outline draws the list and this draws nothing, so the list is on screen
    /// once whichever way the rail is set.
    ///
    /// Drawn after the panes, over them, with the band's cells as this frame
    /// drew them. What the card decides is acted on with the keys', on the
    /// next frame: [`Self::shelf_apply`].
    fn shelf_card(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        self.charts.shelf.card = None;
        if graph_on_canvas || self.spine_width == crate::spine::SpineWidth::List {
            return;
        }
        let Some(band) = self.charts.shelf.drawn.as_ref() else {
            return;
        };
        self.charts.shelf.card =
            self.protocol
                .doc
                .model
                .show_column_list_card(ctx, &band.cells, self.mode);
    }

    /// The card the shelf's list was drawn as on the last frame, with the
    /// navigator rail shut. `None` with the rail open, where the Outline draws
    /// the list, and on a frame with no list open.
    #[must_use]
    pub fn shelf_card_drawn(&self) -> Option<&CardDrawn> {
        self.charts.shelf.card.as_ref()
    }

    /// **Give the Outline its `z` and a channel while a dashboard holds the
    /// canvas.**
    ///
    /// The Protocol grammar is fed while the graph is on the canvas (see the
    /// comment over that feed in [`Self::draw`]), and the Outline's rows answer
    /// in the Protocol context. So with the dashboard there, the Outline
    /// holding the keys — its pane focused, no list of the shelf's drawn in it,
    /// no overlay open and no widget typing — is fed the chord: `z`, then `x`,
    /// `y` or `c`, through [`ProtocolModel::feed_column_chord`]. The rest of
    /// the grammar drives the graph, which is not on the canvas to be driven.
    ///
    /// The keys the chord takes are taken out of the frame's input, so the
    /// `x` after a `z` does not also cycle the axis lock. A `z` left pending
    /// when the Outline lets go of the keys is let go with them: the next
    /// letter typed elsewhere is not the chord's.
    fn outline_keys(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas {
            return;
        }
        if self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.front_door_is_live()
            || self.ws().focus() != Some(PaneKey::new(OUTLINE))
            || self.protocol.doc.model.column_list().is_some()
        {
            self.protocol.doc.model.drop_chord();
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let taken: Vec<bool> = events
            .iter()
            .map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => self.protocol.doc.model.feed_column_chord(*key, *modifiers),
                _ => false,
            })
            .collect();
        if taken.contains(&true) {
            let mut at = 0;
            ctx.input_mut(|i| {
                i.events.retain(|_| {
                    let keep = !taken.get(at).copied().unwrap_or(false);
                    at += 1;
                    keep
                });
            });
            ctx.request_repaint();
        }
    }

    /// Whether the chart document's preview is the one an Outline chip put up.
    fn chip_preview_is_up(&self) -> bool {
        match (
            &self.charts.shelf.chip_preview,
            self.charts.doc.shelf_preview_asked(),
        ) {
            (Some((channel, column)), Some((up, shown))) => *channel == up && column == shown,
            _ => false,
        }
    }

    /// **Keep a column put on a channel from the Outline** — by `z` and the
    /// channel, by a chip on its row, or by the palette — on the hero, as the
    /// band's list keeps one: [`ChartDoc::keep_shelf_column`] on the hero's
    /// plot, which draws it, joins its edits to the edits Save writes and marks
    /// the window unsaved. One route for the list's keep and this one, so the
    /// two leave the same spec for the same column.
    ///
    /// Only while the hero is drawn with its band, which is the dashboard on
    /// the canvas: a column put while the graph holds it is dropped, because a
    /// chart edit nobody can see, and that `u` there would not take back, is
    /// not one the window makes.
    fn outline_put(&mut self, graph_on_canvas: bool) {
        let Some((channel, column)) = self.protocol.doc.model.take_column_put() else {
            return;
        };
        if graph_on_canvas || self.charts.shelf.drawn.is_none() {
            return;
        }
        let table: &[brightfield_engine::ColumnProfile] =
            node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
        self.charts.shelf.chip_preview = None;
        self.charts
            .doc
            .keep_shelf_column(HERO_PLOT, channel, &column, table);
    }

    /// **Draw the hero with the column of the Outline chip the pointer is on**,
    /// on the chip's channel, as a preview: [`ChartDoc::preview_shelf_column`],
    /// the route the band's list previews by, so the band's cell for that
    /// channel says *preview* and names the column, and Save's edits are left
    /// as they were. The pointer leaving the chip backs out of it
    /// ([`ChartDoc::drop_shelf_preview`]) and the kept chart is drawn again.
    fn outline_chip_preview(&mut self, graph_on_canvas: bool) {
        let on = self
            .protocol
            .doc
            .outline_chips
            .iter()
            .find(|c| c.hovered)
            .map(|c| (c.channel, c.column.clone()))
            .filter(|_| !graph_on_canvas && self.charts.shelf.drawn.is_some());
        match on {
            Some((channel, column)) => {
                if self.charts.shelf.chip_preview.as_ref() == Some(&(channel, column.clone())) {
                    return;
                }
                let table: &[brightfield_engine::ColumnProfile] =
                    node_move::held_profiles(self.moved.as_ref(), &self.protocol.doc.model);
                self.charts
                    .doc
                    .preview_shelf_column(HERO_PLOT, channel, &column, table);
                self.charts.shelf.chip_preview = Some((channel, column));
            }
            None => {
                if self.chip_preview_is_up() {
                    self.charts.doc.drop_shelf_preview();
                }
                self.charts.shelf.chip_preview = None;
            }
        }
    }

    /// The column verbs the Outline drew on the last frame — the chips on the
    /// column row under the pointer, and which the pointer was on.
    #[must_use]
    pub fn outline_chips(&self) -> &[crate::protocol::OutlineChipDrawn] {
        &self.protocol.doc.outline_chips
    }

    /// The band under the hero's header, as the last frame drew it. `None` on a
    /// frame whose canvas drew no band: a document with no live spec, a window
    /// whose shelf is switched off, or a canvas that is not the dashboard.
    #[must_use]
    pub fn shelf_drawn(&self) -> Option<&BandDrawn> {
        self.charts.shelf.drawn.as_ref()
    }

    /// The shelf band's state, once a frame has drawn it.
    #[must_use]
    pub fn shelf_band(&self) -> Option<&ShelfBand> {
        self.charts.shelf.band.as_ref()
    }

    /// Whether the band has the keys, as `e` gives them and `Esc` takes them
    /// back.
    #[must_use]
    pub fn shelf_holds_keys(&self) -> bool {
        self.charts.shelf.holds
    }

    /// Whether the shelf's column list takes the typing: its query, or a typed
    /// row's field, while the shelf holds the keys. Neither is an egui text
    /// field.
    fn shelf_takes_typing(&self) -> bool {
        self.charts.shelf.holds
            && self
                .protocol
                .doc
                .model
                .column_list()
                .is_some_and(crate::shelf::ColumnList::typing)
    }

    /// Draw the shelf band under the hero's header, or draw none.
    ///
    /// The band is authoring chrome: a picture of the dashboard that derives
    /// from the spec alone, as `brightfield-shot` makes it, draws none, and the
    /// capture path switches it off. It is on in a live window.
    pub fn set_shelf_band_drawn(&mut self, drawn: bool) {
        self.charts.shelf.enabled = drawn;
        if !drawn {
            self.shelf_release();
            self.charts.shelf.drawn = None;
        }
    }

    /// The model pane's keys, while it is open: each binding the registry declares for a verb at
    /// the model altitude, gated exactly as [`Self::home_key`] is. Only those keys are taken, so
    /// `h`, `j`, `k` and `l` go on to the window's own handlers.
    fn model_keys(&mut self, ctx: &egui::Context) {
        if !self.model.as_ref().is_some_and(ModelDoc::shown)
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
    fn perform_model_verb(&mut self, ctx: &egui::Context, longname: &str) {
        let Some(model) = self.model.as_mut() else {
            return;
        };
        ctx.request_repaint();
        if model.doc.perform(longname) {
            return;
        }
        if let Some(dispatched) = model.doc.perform_reshape(longname) {
            self.report_model_dispatch(ctx, dispatched);
        }
    }

    /// Raise the banner that says the Protocols in the old Protocols folder `from` stayed where
    /// they are, after `why`.
    fn say_protocols_stayed(&mut self, from: &std::path::Path, why: &str) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(MOVE_ALL_BANNER),
                Severity::Warning,
                "The Protocols were not moved",
            )
            .body(format!(
                "{why} New Protocols now go to {}, and the Protocols in {} are where they were.",
                crate::protocols_dir::root().display(),
                from.display()
            )),
        );
    }

    /// Where the Save a copy to share dialog drew its controls on the last
    /// frame it was open, or `None` when closed — a test hook, like
    /// [`Self::open_overlay`].
    #[must_use]
    pub fn share_dialog_drawn(&self) -> Option<&crate::share_dialog::ShareDialogDrawn> {
        self.share_dialog_drawn.as_ref()
    }

    /// The persistent banner layer, read-only — what a test holds the
    /// replace-not-stack contract against.
    #[must_use]
    pub fn notifications(&self) -> &NotificationLayer {
        &self.notifications
    }

    /// Draw the "Trust a folder above it" popover menu anchored to the inline restricted banner's
    /// live action button rect while it is open.
    fn trust_folder_menu_ui(&mut self, ctx: &egui::Context, door: bool) {
        if !self.trust_folder_menu_open || door || self.overlay.is_some() {
            self.trust_folder_menu_open = false;
            return;
        }
        let Some(anchor) = self.trust_folder_menu_anchor else {
            self.trust_folder_menu_open = false;
            return;
        };
        let Some(restricted) = self.restricted.clone() else {
            self.trust_folder_menu_open = false;
            return;
        };
        if !restricted.offers_trust() {
            self.trust_folder_menu_open = false;
            return;
        }
        let folders = restricted.folders_above();
        if folders.is_empty() {
            self.trust_folder_menu_open = false;
            return;
        }
        use meridian_egui::MeridianUi as _;
        let labels: Vec<String> = folders.iter().map(|f| trust_folder_label(f)).collect();
        let t = ctx.tokens();
        let text_w = ctx.fonts_mut(|fonts| {
            labels
                .iter()
                .map(|label| {
                    fonts
                        .layout_no_wrap(label.clone(), ui_font(), egui::Color32::PLACEHOLDER)
                        .size()
                        .x
                })
                .fold(0.0_f32, f32::max)
        });
        // `menu_item` pads each row with `space[4]` leading and `space[2]` trailing; add room for
        // a vertical scrollbar when the list overflows `max_menu_h`.
        let max_w = (ctx.content_rect().width() - 2.0 * t.section_gap).max(t.popover_width);
        let menu_w = (text_w + 3.0 * t.space[4]).clamp(t.popover_width, max_w);
        let max_menu_h = (ctx.content_rect().height() * 0.5).max(160.0);
        let shown = meridian_egui::Popover::show(
            ctx,
            "bf-trust-folder-menu",
            anchor,
            meridian_egui::Anchor::Below,
            |ui| {
                ui.set_width(menu_w);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(t.space[2]);
                let chosen = egui::ScrollArea::vertical()
                    .max_height(max_menu_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let mut chosen = None;
                        for (folder, label) in folders.into_iter().zip(labels.iter()) {
                            let item =
                                meridian_egui::menu_item(ui, meridian_egui::MenuItem::new(label));
                            let clicked = item.clicked;
                            let tip = if label.starts_with('~') {
                                format!(
                                    "{}\nTrust every Protocol in this folder, including ones \
                                     added later",
                                    folder.display()
                                )
                            } else {
                                "Trust every Protocol in this folder, including ones added later"
                                    .to_owned()
                            };
                            item.response.on_hover_text(tip);
                            if clicked {
                                chosen = Some(folder);
                            }
                        }
                        chosen
                    })
                    .inner;
                ui.add_space(t.space[2]);
                chosen
            },
        );
        if let Some(folder) = shown.inner {
            self.trust_folder_menu_open = false;
            self.trust_restricted(ctx, TrustScope::Folder(folder));
        } else if shown.dismissed {
            self.trust_folder_menu_open = false;
        }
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
        for mark in self.protocol.doc.thin_marks.iter().filter(|m| m.visible) {
            let label = format!(
                "{} ({})",
                mark.shown,
                meridian_design::marks::word(mark.mark)
            );
            controls.push(chrome::NamedControl::hovered(mark.rect, label));
        }
        for row in &self.protocol.doc.spine_drawn {
            // A spine row is drawn by the step row, which senses a click on the
            // whole row whether or not the row answers one, and on its fold
            // control, which it names by the row's label: so each is named.
            let step_row = matches!(
                row.role,
                SpineRole::Asset | SpineRole::Step | SpineRole::View | SpineRole::Model
            );
            if row.control || step_row {
                controls.push(chrome::NamedControl::labelled(row.rect, &row.label));
            }
            if let Some(fold) = row.fold_rect {
                controls.push(chrome::NamedControl::labelled(fold, &row.label));
            }
            if let Some(chip) = row.chip {
                controls.push(chrome::NamedControl::hovered(chip.rect, chip.hint));
            }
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
        if let Some(switch) = &doc.grid_layout_switch {
            controls.extend(
                switch
                    .states
                    .iter()
                    .map(|(state, rect)| chrome::NamedControl::labelled(*rect, state.word())),
            );
        }
        if let Some(switch) = &doc.grid_scale_switch {
            controls.extend(
                switch
                    .states
                    .iter()
                    .map(|(state, rect)| chrome::NamedControl::labelled(*rect, state.word())),
            );
        }
        if let Some(strip) = &doc.column_heading_strip {
            controls.extend(strip.headings.iter().map(|(field, rect)| {
                chrome::NamedControl::labelled(*rect, crate::column_rows::heading_label(*field))
            }));
        }
        if let Some(switch) = doc
            .column_list_drawn
            .as_ref()
            .and_then(|list| list.example_switch)
        {
            controls.push(chrome::NamedControl::labelled(
                switch,
                crate::column_list::EXAMPLE_LABEL,
            ));
        }
        // The shelf band's cells sense a click, each named by the channel's
        // word it draws.
        if let Some(band) = &self.charts.shelf.drawn {
            controls.extend(ShelfChannel::ALL.iter().map(|channel| {
                chrome::NamedControl::labelled(band.cells[channel.index()], channel.word())
            }));
        }
        controls.extend(doc.controls.iter().cloned());
        controls.extend(self.rail.controls.iter().cloned());
        controls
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

    /// The run state **this window** was last seen in — what a Protocols row
    /// draws beside the name.
    ///
    /// The window's, not the opened start's, and that is the difference that
    /// stops the front door's Protocols heading lying. A window is one
    /// Protocol whose panes may be a chart, a grid or the asset graph, so the
    /// run state of the row it leaves behind is the run state of that
    /// Protocol: whatever the run contract behind this window recorded, folded
    /// by [`ProtocolModel::recorded_run_state`]. Reading it off the start
    /// instead answered [`RunState::NeverRun`] whenever a chart start opened
    /// it — including a chart opened into a window whose protocol *had*
    /// run, where the row then contradicted the window it came from.
    ///
    /// A window with no protocol behind it folds to
    /// [`RunState::NeverRun`] anyway, which is the honest answer for a
    /// Protocol that has not been run: a chart's tables are materialised by the
    /// engine as it composes and no run contract is written, so there is no
    /// run to report, and reporting one would be the shell computing what the
    /// engine is the thing that computes.
    ///
    /// While a refusal stands it is not [`RunState::Fresh`]: the Protocol is drawn without what
    /// was refused, so it is not shown as complete, and a record that says fresh is shown as
    /// [`RunState::Failed`] until the refusal is lifted.
    fn recorded_run_state(&self) -> RunState {
        match self.protocol.doc.model.recorded_run_state() {
            RunState::Fresh if !self.refused.is_empty() => RunState::Failed,
            state => state,
        }
    }

    /// The run state this window records for its Protocol's Recents row, which is where a
    /// Protocol is shown as fresh: not fresh while [`Self::refused`] holds a refusal.
    #[must_use]
    pub fn shown_run_state(&self) -> RunState {
        self.recorded_run_state()
    }

    /// The columns of the step's preview the grid shows, while the canvas is on the grid of a
    /// node other than the held table and the preview has been read, with that node: a kept or
    /// recorded step that no run has made. `None` otherwise, a statement being typed included, whose rows
    /// are not a node's.
    fn previewed_step_columns(&self) -> Option<(AssetId, Vec<String>)> {
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = &self.canvas_holds
        else {
            return None;
        };
        if self.protocol.doc.model.table() == Some(node) {
            return None;
        }
        let preview = self.charts.doc.grid_preview().filter(|p| !p.is_typed())?;
        let columns = preview
            .page()?
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        Some((node.clone(), columns))
    }

    /// The Protocol New Protocol made, while it has no source.
    #[must_use]
    pub fn empty_protocol(&self) -> Option<&crate::own_files::OwnProtocol> {
        self.empty_protocol.as_ref()
    }

    /// Whether the open Protocol asks for the sources browser, as one New Protocol has just made
    /// does: the browser opens over its empty canvas, which says how to add a source once the
    /// browser is closed ([`Self::empty_canvas_said`]).
    #[must_use]
    pub fn browser_requested(&self) -> bool {
        self.browser_requested
    }

    /// **Open the organise sheet over the model's joins**, as `o` and the palette do. Over a
    /// Protocol of fewer than two tables, or with no model, a toast says organising joins needs
    /// two sources, and nothing opens.
    pub fn open_organise_joins(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            return;
        }
        match self
            .model_pane()
            .and_then(|pane| crate::organise_joins::Organise::over(&pane.model))
        {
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

    /// The sources browser, while it is open: a test hook.
    #[must_use]
    pub fn sources_browser(&self) -> Option<&crate::sources_browser_view::Sheet> {
        match &self.overlay {
            Some(Overlay::SourcesBrowser(open)) => Some(&open.sheet),
            _ => None,
        }
    }

    /// This window reading the sources browser's previews with `read` and `propose`, so a test
    /// can hold a read or name the joins a folder is proposed.
    #[must_use]
    pub fn previewing_sources_with(
        mut self,
        read: crate::sources_browser_view::ReadPage,
        propose: crate::sources_browser_view::ProposeJoins,
    ) -> Self {
        self.browser_previews = Some((read, propose));
        self
    }

    /// The reads the sources browser's previews take: the test's when one named them, else a
    /// file's first page read with DuckDB and a folder's joins proposed by dovetail, run by this
    /// window's runner.
    fn browser_previews(&self) -> crate::sources_browser_view::Previews {
        use crate::sources_browser_view::{propose_joins, read_first_page, Previews};
        if let Some((read, propose)) = &self.browser_previews {
            return Previews::new(std::sync::Arc::clone(read), std::sync::Arc::clone(propose));
        }
        let runner = self.runner.clone().or_else(crate::run::Runner::this_binary);
        Previews::new(
            std::sync::Arc::new(read_first_page),
            std::sync::Arc::new(move |folder: &std::path::Path| match &runner {
                Some(runner) => propose_joins(folder, runner),
                None => Err("there is no runner to load its tables with".to_string()),
            }),
        )
    }

    /// The Protocol the window holds that sources can be added to: one Brightfield made, with no
    /// sources yet, one source, or a model of several.
    fn protocol_taking_sources(&self) -> Option<&crate::own_files::OwnProtocol> {
        self.empty_protocol
            .as_ref()
            .or(self.own_protocol.as_ref())
            .or_else(|| self.model.as_ref().map(|m| &m.doc.protocol))
    }

    /// **Open the sources browser over the Protocol the window holds**, on its first source in
    /// that source's folder, or on the home folder for a Protocol with no sources yet, as `A`, the
    /// palette and the empty canvas's Add source… do. Over a Protocol Brightfield did not make, a
    /// banner says sources are added only to its own, and the browser stays closed.
    pub fn open_sources_browser(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            return;
        }
        let Some(protocol) = self.protocol_taking_sources() else {
            self.say_sources_refused(ctx);
            return;
        };
        let first = protocol.sources.tables.first().map(|t| t.file.clone());
        self.show_sources_browser(ctx, first.as_deref(), None);
    }

    /// Put the sources browser over the window, on `at` in its folder with it under the cursor,
    /// or on the home folder. With `joins_of`, `at` is a folder the open Protocol was just made of
    /// or given, and its canvas shows those joins from the Protocol's model, each as proposed,
    /// and holds the keys.
    fn show_sources_browser(
        &mut self,
        ctx: &egui::Context,
        at: Option<&std::path::Path>,
        joins_of: Option<Vec<crate::sources_browser::ProposedJoin>>,
    ) {
        use crate::sources_browser::{Browser, Disk, Pane};
        let browser = Browser::open_at(at, &Disk);
        let mut sheet = crate::sources_browser_view::Sheet::new(browser, self.browser_previews());
        let mut made_of = None;
        if let (Some(folder), Some(joins)) = (at, joins_of) {
            let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
            sheet.previews_mut().know_joins(&folder, joins.clone());
            let b = &mut sheet.browser;
            b.set_joins(&folder, joins);
            if !b.canvas_joins().is_empty() {
                b.focus = Pane::Canvas;
            }
            made_of = Some(folder);
        }
        self.overlay = Some(Overlay::SourcesBrowser(Box::new(BrowserOverlay {
            sheet,
            made_of,
        })));
        ctx.request_repaint();
    }

    /// **Open the browser on `folder`'s canvas when dovetail proposes joins between its tables**,
    /// once `folder` is among the open Protocol's sources: by every way in, a folder with a
    /// proposed join is shown so its joins are accepted before the analyst works on the model
    /// (`a_folder_with_a_proposed_join_opens_the_browser_on_it_before_adding`). The joins shown
    /// are the model's between two tables read from the folder that are still dovetail's, not yet
    /// decided by the analyst. A folder of one table, or whose tables dovetail proposes no join
    /// between, leaves the browser closed: a join from one of its tables to a table the Protocol
    /// had before stays a proposal on the model, as a file's join does
    /// (`a_folder_of_one_table_dropped_on_an_open_protocol_is_added_at_once`).
    fn offer_folder_joins(&mut self, ctx: &egui::Context, folder: &std::path::Path) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
        let tables: BTreeSet<&str> = model
            .doc
            .protocol
            .sources
            .tables
            .iter()
            .filter(|t| t.file.starts_with(&folder))
            .map(|t| t.name.as_str())
            .collect();
        let joins: Vec<crate::sources_browser::ProposedJoin> = model
            .doc
            .model
            .relationships
            .iter()
            .filter(|r| r.meta.decided_by != brightfield_ossie::DecidedBy::Analyst)
            .filter(|r| tables.contains(r.from.as_str()) && tables.contains(r.to.as_str()))
            .filter_map(
                |r| match (r.from_columns.as_slice(), r.to_columns.as_slice()) {
                    ([from], [to]) => Some(crate::sources_browser::ProposedJoin::new(
                        (&r.from, from),
                        (&r.to, to),
                    )),
                    _ => None,
                },
            )
            .collect();
        if joins.is_empty() {
            return;
        }
        self.show_sources_browser(ctx, Some(&folder), Some(joins));
    }

    /// **What the browser's add asks of the window.** A folder the Protocol was just made of or
    /// given is among its sources already, so its joins ticked on the canvas are kept in the
    /// model, as the model pane's Keep keeps one, and those left unticked stay dovetail's
    /// proposals, as the canvas showed them. Everything else is added to the Protocol with the
    /// joins accepted, through the open queue, so a draft is asked about first as before any add.
    fn browser_adds(
        &mut self,
        ctx: &egui::Context,
        mut paths: Vec<PathBuf>,
        mut joins: Vec<crate::own_files::AcceptedJoin>,
        made_of: Option<PathBuf>,
    ) {
        if let Some(folder) = made_of.filter(|f| paths.contains(f)) {
            paths.retain(|p| *p != folder);
            for join in std::mem::take(&mut joins) {
                let name = self.model.as_ref().and_then(|m| {
                    m.doc
                        .model
                        .relationships
                        .iter()
                        .find(|r| {
                            let one = |c: &String| vec![c.clone()];
                            (r.from == join.left.0
                                && r.to == join.right.0
                                && r.from_columns == one(&join.left.1)
                                && r.to_columns == one(&join.right.1))
                                || (r.from == join.right.0
                                    && r.to == join.left.0
                                    && r.from_columns == one(&join.right.1)
                                    && r.to_columns == one(&join.left.1))
                        })
                        .filter(|r| r.meta.decided_by != brightfield_ossie::DecidedBy::Analyst)
                        .map(|r| r.name.clone())
                });
                if let Some(name) = name {
                    self.perform_model_action(ctx, crate::model_inspector::ModelAction::Keep(name));
                }
            }
        }
        if !paths.is_empty() {
            self.open_queue
                .push(crate::open_queue::OpenRequest::AddJoined(paths, joins));
        }
        ctx.request_repaint();
    }

    /// `A` over a Protocol with no sources, whose canvas has no spine to answer it, while no
    /// overlay or text field holds the keys: the browser opens again as Add source… opens it.
    fn browser_key(&mut self, ctx: &egui::Context) {
        if self.empty_protocol.is_none()
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
        {
            return;
        }
        if self.browser_binding.is_some_and(|t| consume_token(ctx, t)) {
            self.answered(crate::protocol::OPEN_SOURCES_BROWSER);
            self.open_sources_browser(ctx);
        }
    }

    /// What the canvas of a Protocol with no sources said on the last frame, when it drew one.
    #[must_use]
    pub fn empty_canvas_said(&self) -> Option<&str> {
        self.empty_canvas_said.as_deref()
    }

    /// What the grid of a node the window does not hold said under its headline on the last
    /// frame, when the canvas drew one.
    #[must_use]
    pub fn unheld_grid_said(&self) -> Option<&str> {
        self.unheld_grid_said.as_deref()
    }

    /// Where the front door drew New Protocol on the last frame, when it drew the door.
    #[must_use]
    pub fn front_door_new_protocol_rect(&self) -> Option<egui::Rect> {
        self.door_new_protocol
    }

    /// The places the New Protocol sheet offers, in order, while it is open.
    #[must_use]
    pub fn new_protocol_places(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(Overlay::NewProtocol(sheet)) => {
                Some(sheet.places.iter().map(|p| p.label().to_string()).collect())
            }
            _ => None,
        }
    }

    /// Which of the New Protocol sheet's places is chosen, while it is open.
    #[must_use]
    pub fn new_protocol_selected(&self) -> Option<usize> {
        match &self.overlay {
            Some(Overlay::NewProtocol(sheet)) => Some(sheet.selected),
            _ => None,
        }
    }

    /// Where the New Protocol sheet drew its place `at` on the last frame.
    #[must_use]
    pub fn new_protocol_place_rect(&self, at: usize) -> Option<egui::Rect> {
        match &self.overlay {
            Some(Overlay::NewProtocol(sheet)) => sheet.rows.get(at).copied(),
            _ => None,
        }
    }

    /// **New Protocol**: ask where to make it, in a sheet listing the Protocols folder, chosen to
    /// begin with, the groups in it, and Other… for any folder.
    ///
    /// In the managed edition before a Protocols folder is granted, the panel asks for it first,
    /// after the frame, and the sheet opens once it is granted.
    pub fn ask_new_protocol(&mut self) {
        let Some(root) = crate::protocols_dir::granted_root() else {
            if self.can_ask_protocols_folder() {
                // An ask that stands already asks for the folder, and New Protocol is tried again
                // once it is answered.
                if self.protocols_folder_ask.is_some() {
                    self.raise_protocols_folder_waiting();
                } else {
                    self.protocols_folder_ask = Some(ProtocolsFolderThen::NewProtocol);
                }
            }
            return;
        };
        let mut places = vec![NewProtocolPlace::Folder {
            name: NEW_PROTOCOL_ROOT.to_string(),
            dir: root.clone(),
        }];
        for node in crate::door_tree::read(&root) {
            if let crate::door_tree::Node::Group { name, .. } = node {
                let dir = root.join(&name);
                places.push(NewProtocolPlace::Folder { name, dir });
            }
        }
        places.push(NewProtocolPlace::Other);
        self.overlay = Some(Overlay::NewProtocol(NewProtocolSheet {
            places,
            selected: 0,
            rows: Vec::new(),
        }));
    }

    /// Make an empty Protocol in `parent` and open it, as New Protocol does once it is told where:
    /// it is named `Untitled`, or `Untitled-2` and so on, and is kept at once. A folder the system
    /// refuses, or one that cannot be written, is said in a banner and nothing opens.
    pub fn make_new_protocol_in(&mut self, ctx: &egui::Context, parent: &std::path::Path) {
        match crate::own_files::create_empty(parent) {
            Ok(protocol) => {
                let said = format!(
                    "Made {} in {}",
                    display_name(&protocol.dir),
                    parent.display()
                );
                self.adopt_empty_protocol(ctx, protocol, said);
            }
            Err(e) => {
                eprintln!("could not make a Protocol in {}: {e}", parent.display());
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(NEW_PROTOCOL_BANNER),
                        Severity::Error,
                        "Could not make the Protocol",
                    )
                    .body(e),
                );
                ctx.request_repaint();
            }
        }
    }

    /// Take the Protocol `protocol`, which has no sources, into the window in place of what it
    /// held, and say `said` in a toast. Its canvas says how to add a source, and the window asks
    /// for the sources browser.
    fn adopt_empty_protocol(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
        said: String,
    ) {
        self.notifications
            .dismiss(NotificationId::new("open-data-file"));
        self.notifications
            .dismiss(NotificationId::new(NEW_PROTOCOL_BANNER));
        self.adopt_boot(Boot::empty());
        let dir = protocol.dir.clone();
        self.empty_protocol = Some(protocol);
        self.browser_requested = true;
        self.remember_own_protocol(&dir, false);
        // The door lists the Protocol from the moment it is made.
        self.forget_door_listing();
        self.toasts.push(Toast::new(Severity::Success, said));
        self.retitle(ctx);
        // An empty Protocol shows the sources browser over its empty canvas.
        self.show_sources_browser(ctx, None, None);
        ctx.request_repaint();
    }

    /// Say that sources are added only to Protocols Brightfield made, as an add to any other is
    /// answered.
    fn say_sources_refused(&mut self, ctx: &egui::Context) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(ADD_SOURCE_REFUSED_BANNER),
                Severity::Warning,
                "Sources were not added",
            )
            .body(ADD_SOURCE_REFUSED.to_string()),
        );
        ctx.request_repaint();
    }

    /// **What a drop onto an open Protocol's window asks for.** Data files and folders are added
    /// to the Protocol as sources, the files of one drop together, through the open queue and
    /// [`Self::add_sources`], so a lone folder whose tables dovetail proposes joins between opens
    /// the browser on it. Over a Protocol Brightfield did not make, which takes no sources, the
    /// drop is refused at once, so a draft is not asked about for an add that cannot happen
    /// (`a_file_dropped_on_a_protocol_brightfield_did_not_make_is_refused_without_asking`).
    ///
    /// A Protocol among them, by its folder, its manifest or an archive of it
    /// ([`crate::open_queue::protocol_named`]), opens instead, as an open from the picker does,
    /// with the close question first over a draft. A Protocol is not a source of another, so the
    /// rest of that drop is not added, and a banner says so.
    fn take_drop_on_protocol(&mut self, ctx: &egui::Context, dropped: Vec<PathBuf>) {
        use crate::open_queue::OpenRequest;
        let Some(protocol) = dropped
            .iter()
            .find_map(|p| crate::open_queue::protocol_named(p))
        else {
            if self.protocol_taking_sources().is_none() {
                self.say_sources_refused(ctx);
            } else if let Some(request) = OpenRequest::of_sources(dropped) {
                self.open_queue
                    .push_with_how(request, crate::telemetry::events::OpenHow::Drop);
            }
            return;
        };
        let banner = NotificationId::new(DROP_REST_NOT_ADDED_BANNER);
        self.notifications.dismiss(banner);
        let others = dropped.len() - 1;
        if others > 0 {
            let (were, them, themselves) = if others == 1 {
                ("was", "it", "itself")
            } else {
                ("were", "them", "themselves")
            };
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, DROP_REST_NOT_ADDED_TITLE).body(
                    format!(
                        "{} is a Protocol, which opens on its own rather than as a source. The \
                         other {others} {were} not added; drop {them} by {themselves} to add \
                         {them}.",
                        display_name(&protocol)
                    ),
                ),
            );
        }
        self.open_queue.push_with_how(
            OpenRequest::Path(protocol),
            crate::telemetry::events::OpenHow::Drop,
        );
    }

    /// **Add what `paths` hold to the open Protocol as sources**, together, kept at once. Asked
    /// for through [`Self::take_or_ask`], which asks the close question first over a draft, since
    /// the canvas is replaced. The first sources name a Protocol New Protocol made, unless the
    /// analyst has named it, and its folder is renamed; one source shows its grid and dashboard,
    /// and a second shows the model.
    ///
    /// With the door showing, `paths` open as a new Protocol, as an open of them would. Sources
    /// are added only to Protocols Brightfield made; over any other, a banner says so and nothing
    /// is added. A Protocol whose folder has gone says so, as every write into it does.
    ///
    /// `joins` are those the analyst accepted in the sources browser, written into the model as
    /// the analyst's. An add that did not come from the browser (`None`), of one folder whose
    /// tables dovetail proposes joins between, opens the browser on that folder's canvas once the
    /// folder is added, so the analyst can accept them before working on the model
    /// ([`Self::offer_folder_joins`]).
    fn add_sources(
        &mut self,
        ctx: &egui::Context,
        paths: &[PathBuf],
        joins: Option<&[crate::own_files::AcceptedJoin]>,
        how: crate::telemetry::events::OpenHow,
    ) {
        let Some(first) = paths.first() else {
            return;
        };
        // On the door nothing is open to add to: going Home lets go of the Protocol that was open.
        if self.front_door_is_live() {
            let installed = self
                .installed_extensions
                .clone()
                .unwrap_or_else(crate::data_file::installed_extensions);
            self.open_paths_knowing_how(ctx, paths.to_vec(), &installed, how);
            return;
        }
        let held = self
            .empty_protocol
            .clone()
            .or_else(|| self.own_protocol.clone())
            .or_else(|| self.model.as_ref().map(|m| m.doc.protocol.clone()));
        let chosen = first.to_string_lossy().into_owned();
        let Some(mut protocol) = held else {
            self.say_sources_refused(ctx);
            return;
        };
        if self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        if self.run_outstanding() {
            self.say_open_failed(
                ctx,
                &chosen,
                "A run is writing into the Protocol's folder. Add the source once it finishes."
                    .to_string(),
            );
            return;
        }
        if self.open_writing() {
            self.say_open_failed(ctx, &chosen, OPEN_WRITING.to_string());
            return;
        }
        let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary) else {
            self.say_open_failed(
                ctx,
                &chosen,
                "no runner to run its Protocol with".to_string(),
            );
            return;
        };
        let was = protocol.dir.clone();
        let canonical = was.canonicalize().ok();
        let discoverer = crate::discovery::Dovetail::new(&runner);
        let added = crate::own_files::add_sources_with(
            &mut protocol,
            paths,
            joins.unwrap_or_default(),
            &runner,
            &discoverer,
        );
        let added = match added {
            Ok(added) => added,
            Err(e) => {
                self.say_open_failed(ctx, &chosen, e);
                return;
            }
        };
        self.notifications
            .dismiss(NotificationId::new(ADD_SOURCE_REFUSED_BANNER));
        // The first sources renamed the folder: what remembers the Protocol follows it.
        if protocol.dir != was {
            let layout = self.layout.live_mut();
            layout.repoint(&was, &protocol.dir);
            if let Some(canonical) = canonical.filter(|c| *c != was) {
                layout.repoint(&canonical, &protocol.dir);
            }
            self.forget_door_listing();
        }
        // The window holds the Protocol as it now is before opening its canvas, so an open that
        // fails leaves it holding the Protocol on disk, not the one from before the add.
        if self.empty_protocol.is_some() {
            self.empty_protocol = Some(protocol.clone());
        } else if self.own_protocol.is_some() {
            self.own_protocol = Some(protocol.clone());
        }
        self.notifications
            .dismiss(NotificationId::new(NOT_FOLLOWED_BANNER));
        self.say_not_followed(&Move::Rename(display_name(&protocol.dir)), &added.warnings);
        let name = display_name(&protocol.dir);
        if let Some(why) = &added.not_named {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(NOT_NAMED_BANNER),
                    Severity::Warning,
                    format!("{name} kept its name"),
                )
                .body(format!(
                    "The sources were added, but {name} could not be renamed after them: {why}. \
                     Rename it when you like."
                )),
            );
        }
        if protocol.sources.tables.len() > 1 {
            self.open_model_pane_with(ctx, protocol, runner, true, false);
        } else {
            match crate::data_file::open_one_table(&protocol) {
                Ok(opened) => {
                    self.adopt_one_source(ctx, opened, protocol, OneSourceOpenKind::Reload)
                }
                Err(e) => {
                    self.say_open_failed(ctx, &chosen, e);
                    return;
                }
            }
        }
        for path in paths {
            self.telemetry_open_how = how;
            self.record_telemetry_file_opened(path);
        }
        let what = if paths.len() > 1 {
            format!("{} and {} more", display_name(first), paths.len() - 1)
        } else {
            display_name(first)
        };
        self.toasts.push(Toast::new(
            Severity::Success,
            format!("Added {what} to {name}"),
        ));
        self.retitle(ctx);
        if let ([folder], None) = (paths, joins) {
            if folder.is_dir() {
                self.offer_folder_joins(ctx, folder);
            }
        }
        ctx.request_repaint();
    }

    /// **Select the source `table` on the spine**: the canvas shows that table's grid and
    /// dashboard. Over the model, its rows open in the grid with the model kept behind them; a
    /// Protocol of one source shows its table's already. Answers whether the table is shown.
    pub fn select_source(&mut self, ctx: &egui::Context, table: &str) -> bool {
        if self.model.is_some() {
            return self.open_model_in_grid(
                ctx,
                &brightfield_render::model_scene::Selection::Dataset(table.to_string()),
            );
        }
        self.own_protocol
            .as_ref()
            .is_some_and(|p| p.sources.tables.iter().any(|t| t.name == table))
    }

    /// **Rename the open Protocol to `name`**: its folder and its `name:` together, asking the
    /// close question first over a draft, since the window opens the Protocol again at its new
    /// path. A refused name says why in a banner, and the Protocol stays as it was.
    pub fn rename_protocol(&mut self, ctx: &egui::Context, name: &str) {
        self.leave(ctx, Leaving::Move(Move::Rename(name.to_string())));
    }

    /// **Move the open Protocol's folder into `parent`**, as [`Self::rename_protocol`] renames it.
    pub fn relocate_protocol(&mut self, ctx: &egui::Context, parent: &std::path::Path) {
        self.move_when_granted(ctx, Move::Relocate(parent.to_path_buf()));
    }

    /// Make the move `to`, the Location field's or the one [`Self::relocate_protocol`] asks for.
    /// In the managed edition a folder to move into is taken only when it is granted; any other
    /// opens the panel on it, and the move goes ahead once it is granted
    /// (`the_location_field_accepts_only_a_granted_folder`).
    fn move_when_granted(&mut self, ctx: &egui::Context, to: Move) {
        let needed = match &to {
            Move::Relocate(parent) => crate::grants::store().needs(std::slice::from_ref(parent)),
            Move::Rename(_) => Vec::new(),
        };
        if !self.hold_for_grants(
            ctx,
            needed,
            crate::ask_grant::why_location,
            GrantThen::Move(to.clone()),
        ) {
            self.leave(ctx, Leaving::Move(to));
        }
    }

    /// The Share menu's rows as it drew them on the last frame, each verb with its rect; empty
    /// while it is closed. A test hook, like [`Self::open_overlay`].
    #[must_use]
    pub fn share_menu_rows(&self) -> &[(&'static str, egui::Rect)] {
        &self.share_menu_drawn
    }

    /// The front-door row whose name is open for typing, by its id — a test hook.
    #[must_use]
    pub fn door_rename_row(&self) -> Option<&str> {
        self.door_rename_id.as_deref()
    }

    /// Cmd+N: New Protocol's question, where to make it, from anywhere in the window. No overlay
    /// may own the keyboard.
    fn new_protocol_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self
            .new_protocol_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            self.answered(NEW_PROTOCOL);
            self.ask_new_protocol();
            ctx.request_repaint();
        }
    }

    /// Cmd+,: Preferences, from anywhere in the window. No overlay may own the keyboard.
    fn preferences_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self
            .preferences_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            self.answered(OPEN_PREFERENCES);
            self.open_preferences();
            ctx.request_repaint();
        }
    }

    /// Stop trusting the open Protocol if the registry's `untrust-protocol`
    /// keystroke is down this frame. Gated as [`Self::rename_key`] is: no
    /// overlay may own the keyboard.
    fn untrust_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self.untrust_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, UNTRUST_PROTOCOL)
        {
            self.answered(UNTRUST_PROTOCOL);
            self.untrust_open_protocol(ctx);
        }
    }

    /// Read the open Protocol's data file again if the registry's
    /// `reload-data` keystroke is down this frame, on the same gate.
    fn reload_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self.reload_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, RELOAD_DATA)
        {
            self.answered(RELOAD_DATA);
            self.reload_data_file(ctx);
        }
    }

    /// **Esc lets go of the chart's selection**, the rung of the Esc ladder
    /// above [`Self::tile_back_key`]: an overlay, a field holding the keyboard
    /// and the shelf each take the key first.
    ///
    /// Taken with a chart on the canvas and a selection held. A widget that
    /// held the keyboard at the end of the last frame takes this Esc as its
    /// way out, as [`Self::tile_back_key`] says.
    fn clear_selection_key(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas
            || !self.charts.doc.selection_active()
            || self.keyboard_held
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.shelf_holds_keys()
        {
            return;
        }
        let Some(key) = clear_selection_egui_key() else {
            return;
        };
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
            self.answered(CLEAR_SELECTION);
            self.charts.doc.clear_selection();
            ctx.request_repaint();
        }
    }

    /// **Promote a brushed/selected condition into the grid's `where` filter**,
    /// from any trigger (status line click, toolbar button, palette, menu, or
    /// `Shift+W`). On refusal, leaves the brush intact and surfaces the reason
    /// in a toast.
    fn keep_selection_as_filter(&mut self, ctx: &egui::Context) {
        match self.charts.doc.keep_selection_as_filter() {
            Ok(true) => ctx.request_repaint(),
            Ok(false) => {}
            Err(reason) => {
                self.toasts.push(Toast::new(Severity::Info, reason));
                ctx.request_repaint();
            }
        }
    }

    /// **`Shift+W` keeps a brushed selection as the grid's `where` filter**,
    /// firing from either the chart/column view or the rows grid while no
    /// overlay, shelf, text field, front door, or model pane holds the keys.
    fn keep_selection_as_filter_key(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas
            || self.front_door_is_live()
            || self.model.as_ref().is_some_and(ModelDoc::shown)
            || self.keyboard_held
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.shelf_holds_keys()
        {
            return;
        }
        if self
            .keep_brush_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            ctx.input_mut(|i| {
                i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
            });
            if self.refuse_key(ctx, KEEP_SELECTION_AS_FILTER) {
                return;
            }
            self.answered(KEEP_SELECTION_AS_FILTER);
            self.keep_selection_as_filter(ctx);
        }
    }

    /// **Preferences**: open the sheet that shows the Protocols folder and chooses another.
    pub fn open_preferences(&mut self) {
        self.telemetry.refresh_cache();
        if !matches!(self.overlay, Some(Overlay::Preferences(_))) {
            self.overlay = Some(Overlay::Preferences(
                crate::preferences::PreferencesSheet::default(),
            ));
        }
    }

    /// Perform one [`crate::preferences::PreferencesAction`] chosen in Preferences.
    pub fn perform_preferences_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::preferences::PreferencesAction,
    ) {
        let trusted_folders = crate::trust::Store::current().folders();
        self.apply_preferences_action(ctx, action, &trusted_folders);
    }

    fn apply_preferences_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::preferences::PreferencesAction,
        trusted_folders: &[PathBuf],
    ) {
        match action {
            crate::preferences::PreferencesAction::Choose => {
                self.preferences_pick_requested = true;
            }
            crate::preferences::PreferencesAction::Move => self.answer_move_offer(ctx, true),
            crate::preferences::PreferencesAction::Leave => {
                self.answer_move_offer(ctx, false);
            }
            crate::preferences::PreferencesAction::Untrust(index) => {
                if let Some(folder) = trusted_folders.get(index) {
                    self.untrust_folder(ctx, folder);
                }
            }
            crate::preferences::PreferencesAction::MakeDefault => self.make_default_app(ctx),
            crate::preferences::PreferencesAction::EnableTelemetry => {
                if let Err(why) = self.telemetry.opt_in() {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Could not save usage setting: {why}"),
                    ));
                }
                ctx.request_repaint();
            }
            crate::preferences::PreferencesAction::DisableTelemetry => {
                let res = if self.telemetry.cached_consent_state()
                    == crate::telemetry::ConsentState::Undecided
                {
                    self.telemetry.decline()
                } else {
                    self.telemetry.opt_out()
                };
                if let Err(why) = res {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Could not save usage setting: {why}"),
                    ));
                }
                ctx.request_repaint();
            }
            crate::preferences::PreferencesAction::OpenTelemetryDocs => {
                ctx.open_url(egui::OpenUrl::new_tab(crate::telemetry::TELEMETRY_DOCS_URL));
            }
            crate::preferences::PreferencesAction::OpenTelemetryLog => {
                self.open_telemetry_log();
            }
            crate::preferences::PreferencesAction::OpenDownloadedAssets => {
                self.open_downloaded_assets(ctx);
            }
        }
    }

    /// Attach an opt-in usage telemetry controller to this window.
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: crate::telemetry::Telemetry) -> Self {
        self.telemetry = telemetry;
        self
    }

    /// Borrow this window's usage telemetry controller.
    pub fn telemetry(&self) -> &crate::telemetry::Telemetry {
        &self.telemetry
    }

    /// Cleanly stop the telemetry worker and remove this session's crash sentinel.
    pub fn shutdown_telemetry(&mut self) {
        self.telemetry.shutdown();
    }

    /// Button rectangles `(Send usage, Don't send)` of the front-door telemetry
    /// card on the most recent frame, or `None` when the card was not drawn.
    pub fn door_telemetry_rects(&self) -> Option<(egui::Rect, egui::Rect)> {
        self.door_telemetry_rects
    }

    fn open_telemetry_log(&self) {
        if !self.dialogs_allowed {
            return;
        }
        let Some(path) = self.telemetry.log_path() else {
            return;
        };
        if !path.is_file() {
            return;
        }
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(path).spawn();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }

    fn record_telemetry_command_refused(&self, longname: &'static str) {
        let stage = crate::ribbon::stage_listing(longname)
            .map(crate::telemetry::events::StageName::from_ribbon_stage);
        let context = if self.front_door_is_live() {
            "front-door"
        } else {
            match self.dispatch_context() {
                brightfield_keys::DispatchContext::OverlayOpen => "overlay",
                brightfield_keys::DispatchContext::SpinePickFocused => "spine-pick",
                brightfield_keys::DispatchContext::BrowserFocused => "sources-browser",
                brightfield_keys::DispatchContext::ShelfFocused => "shelf",
                brightfield_keys::DispatchContext::EditorFocused => "editor",
                brightfield_keys::DispatchContext::GridFocused => "grid",
                brightfield_keys::DispatchContext::VersionsFocused => "versions",
                brightfield_keys::DispatchContext::ProtocolFocused => "protocol",
                brightfield_keys::DispatchContext::CanvasFocused => "canvas",
            }
        };
        self.telemetry
            .record_command_refused(longname, stage, context);
    }

    pub(super) fn record_telemetry_chart_made_current(&self) {
        if !self.telemetry.is_recording() {
            return;
        }
        if let Some(mark_type) = self
            .charts
            .doc
            .composed
            .plots
            .iter()
            .flat_map(|p| p.marks.iter())
            .next()
            .map(|m| m.wire_name())
        {
            self.telemetry
                .record(crate::telemetry::events::UsageEvent::ChartMade { mark_type });
        }
    }

    fn record_telemetry_file_opened(&mut self, path: &std::path::Path) {
        let how = std::mem::replace(
            &mut self.telemetry_open_how,
            crate::telemetry::events::OpenHow::Finder,
        );
        if !self.telemetry.is_recording() {
            return;
        }
        self.telemetry
            .record(crate::telemetry::events::UsageEvent::FileOpened {
                format: crate::telemetry::events::FileFormat::from_path(path),
                how,
                size_band: crate::telemetry::events::SizeBand::from_path(path),
            });
    }

    fn record_telemetry_lake_urls(&self, urls: &[String]) {
        if !self.telemetry.is_recording() {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        for url in urls {
            if let Some(slug) = crate::telemetry::events::open_lake_dataset_slug(url) {
                if seen.insert(slug.clone()) {
                    self.telemetry.record(
                        crate::telemetry::events::UsageEvent::LakeDatasetOpened { dataset: slug },
                    );
                }
            }
        }
    }

    fn record_telemetry_lake_for_start(&self, id: &'static str) {
        if !self.telemetry.is_recording() {
            return;
        }
        let Some(start) = crate::starts::find(id) else {
            return;
        };
        let mut urls = Vec::new();
        if let Some(spec) = start.spec {
            urls.extend(crate::starts::fetch_urls(spec));
        }
        self.record_telemetry_lake_urls(&urls);
    }

    fn record_telemetry_protocol_run(
        &self,
        dir: &std::path::Path,
        finished: &crate::run::Finished,
    ) {
        if !self.telemetry.is_recording() {
            return;
        }
        use crate::telemetry::events::{open_lake_dataset_slug, UsageEvent};
        use brightfield_protocol::contract::ContractAssetKind;

        let contract = finished
            .record
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<brightfield_protocol::Contract>(&text).ok());

        let (outcome, failing_operator, failure_kind) =
            classify_protocol_run_outcome(dir, finished, contract.as_ref());

        let mut urls = Vec::new();
        if let Some(c) = &contract {
            for asset in &c.assets {
                if asset.kind == ContractAssetKind::Source {
                    urls.push(asset.name.clone());
                }
            }
        }
        if let Ok(manifest_text) = std::fs::read_to_string(dir.join("arcform.yaml")) {
            urls.extend(crate::starts::fetch_urls(&manifest_text));
        }
        let reads_remote = urls.iter().any(|u| {
            u.starts_with("http://") || u.starts_with("https://") || u.starts_with("ducklake:")
        });
        let reads_open_lake = urls
            .iter()
            .any(|u| open_lake_dataset_slug(u).is_some() || u.contains("openlake.meridian.online"));
        let rerun = crate::run::has_run_on_earlier_day(dir, finished.record.as_deref());

        self.telemetry.record(UsageEvent::ProtocolRun {
            outcome,
            failing_operator,
            failure_kind,
            reads_remote,
            reads_open_lake,
            rerun,
        });
    }

    /// **Ask once whether to make Brightfield the default app**, at this window's first free
    /// moment, where `from_the_app` says this launch can ask macOS and the Preferences file keeps
    /// no answer ([`crate::default_app::due`]). `main` passes whether macOS can be asked
    /// ([`crate::default_app::available`]), so a build run from the repo leaves the question for
    /// the app's first launch.
    #[must_use]
    pub fn offering_default_app(mut self, from_the_app: bool) -> Self {
        if from_the_app && crate::default_app::due() {
            self.default_app_question = DefaultAppQuestion::Due;
        }
        self
    }

    /// Put the default-app question up once the modal slot is free and no open is waiting, and
    /// back up once another sheet that took its place before it was answered has closed.
    fn raise_default_app_question(&mut self) {
        if self.default_app_question == DefaultAppQuestion::Shown
            && !matches!(self.overlay, Some(Overlay::DefaultApp))
        {
            self.default_app_question = DefaultAppQuestion::Due;
        }
        if self.default_app_question == DefaultAppQuestion::Due
            && self.overlay.is_none()
            && self.pending_open.is_none()
            && self.held_for_question.is_empty()
            && self.open_queue.has_launched()
        {
            self.overlay = Some(Overlay::DefaultApp);
            self.default_app_question = DefaultAppQuestion::Shown;
        }
    }

    /// **Answer the default-app question**, as its buttons, Enter and Esc do: the answer is kept
    /// in the Preferences file, so the question is not asked again, and accepting asks macOS as
    /// Preferences' button does ([`Self::make_default_app`]).
    pub fn answer_default_app(&mut self, ctx: &egui::Context, answer: crate::default_app::Answer) {
        self.settle_default_app_question(answer);
        if answer == crate::default_app::Answer::Accepted {
            self.ask_macos_for_default(ctx);
        }
    }

    /// **Make Brightfield the default app for CSV, Parquet and DuckDB files**, as Preferences'
    /// button does at any time: macOS is asked for each kind, and confirms each with the analyst
    /// itself. Pressed while the first launch's question waits, it answers that too.
    pub fn make_default_app(&mut self, ctx: &egui::Context) {
        if self.default_app_question != DefaultAppQuestion::Settled {
            self.settle_default_app_question(crate::default_app::Answer::Accepted);
        }
        self.ask_macos_for_default(ctx);
    }

    /// How many times this window has asked macOS to make Brightfield the default app, counting
    /// the asks a window that may not raise the system's dialogs makes without raising them.
    #[must_use]
    pub fn default_app_asks(&self) -> usize {
        self.default_app_asks
    }

    /// Take the default-app question down for this launch and keep `answer` in the Preferences
    /// file. A file that will not take it leaves the question for the next launch, and says so.
    fn settle_default_app_question(&mut self, answer: crate::default_app::Answer) {
        self.default_app_question = DefaultAppQuestion::Settled;
        if matches!(self.overlay, Some(Overlay::DefaultApp)) {
            self.overlay = None;
        }
        if let Err(e) = crate::default_app::record(answer) {
            eprintln!("warning: the default-app answer was not kept: {e}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(DEFAULT_APP_BANNER),
                    Severity::Warning,
                    "The default-app answer was not kept",
                )
                .body(format!("{e}. The next launch asks again.")),
            );
        }
    }

    /// Ask macOS to make Brightfield the default for each kind, unless an ask is still under way,
    /// which a toast then says. A window that may not raise the system's dialogs counts the ask
    /// and asks nothing, so a test cannot change the Mac's default apps.
    fn ask_macos_for_default(&mut self, ctx: &egui::Context) {
        if self.default_app_asking.is_some() {
            self.toasts.push(Toast::new(
                Severity::Info,
                "macOS is still asking about the last request to make Brightfield the default",
            ));
            ctx.request_repaint();
            return;
        }
        self.default_app_asks += 1;
        if !self.dialogs_allowed {
            return;
        }
        let wake = ctx.clone();
        match crate::default_app::ask(move || wake.request_repaint()) {
            Ok(asking) => self.default_app_asking = Some(asking),
            Err(why) => self.notifications.raise(
                Notification::new(
                    NotificationId::new(DEFAULT_APP_BANNER),
                    Severity::Warning,
                    "Brightfield could not be made the default app",
                )
                .body(why),
            ),
        }
    }

    /// Say what asking macOS came to, once it has answered for each kind: a toast when
    /// Brightfield is the default for each, and a banner naming each kind macOS left with the app
    /// it had.
    fn poll_default_app(&mut self) {
        let Some(outcome) = self
            .default_app_asking
            .as_ref()
            .and_then(crate::default_app::Asking::finished)
        else {
            return;
        };
        self.default_app_asking = None;
        if outcome.complete() {
            self.toasts
                .push(Toast::new(Severity::Success, outcome.said()));
        } else {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(DEFAULT_APP_BANNER),
                    Severity::Info,
                    "macOS kept some files with the apps they had",
                )
                .body(outcome.said()),
            );
        }
    }

    /// The Protocols folder the Preferences sheet shows, while it is open.
    #[must_use]
    pub fn preferences_folder(&self) -> Option<PathBuf> {
        matches!(self.overlay, Some(Overlay::Preferences(_))).then(crate::protocols_dir::root_now)
    }

    /// Whether the Preferences sheet offers Choose…, while it is open: not while
    /// `BRIGHTFIELD_PROTOCOLS_DIR` sets the folder for this launch.
    #[must_use]
    pub fn preferences_can_choose(&self) -> Option<bool> {
        matches!(self.overlay, Some(Overlay::Preferences(_)))
            .then(|| protocols_dir_override().is_none())
    }

    /// Make `dir` the Protocols folder, as the Preferences sheet's Choose… does once the folder
    /// picker answers ([`crate::protocols_dir::set_root`]). The door's tree reads the new folder
    /// on its next frame. When the old folder holds Protocols, the sheet offers once to move them
    /// across ([`Self::answer_move_offer`]). A folder refused, by the system or for being inside
    /// the old one or holding it, is said in a banner, and the old setting stays.
    pub fn choose_protocols_folder(&mut self, ctx: &egui::Context, dir: &std::path::Path) {
        let old = crate::protocols_dir::root();
        let set = match protocols_dir_override() {
            Some(var) => Err(format!(
                "{var} sets the Protocols folder for this launch, so it is not changed here."
            )),
            None => crate::protocols_dir::set_root_saying(dir),
        };
        let said = match set {
            Ok(said) => said,
            Err(why) => {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(PREFERENCES_BANNER),
                        Severity::Error,
                        "The Protocols folder was not changed",
                    )
                    .body(why),
                );
                ctx.request_repaint();
                return;
            }
        };
        self.notifications
            .dismiss(NotificationId::new(PREFERENCES_BANNER));
        if let Some(said) = said {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(PREFERENCES_BANNER),
                    Severity::Info,
                    "The Protocols folder is set",
                )
                .body(said),
            );
        }
        self.forget_door_listing();
        let new = crate::protocols_dir::root();
        let same = old == new
            || matches!((old.canonicalize(), new.canonicalize()), (Ok(a), Ok(b)) if a == b);
        let count = if same {
            0
        } else {
            count_protocols(&crate::door_tree::read(&old))
        };
        self.open_preferences();
        if let Some(Overlay::Preferences(sheet)) = self.overlay.as_mut() {
            sheet.offer = (count > 0).then_some(crate::preferences::MoveOffer {
                from: old,
                to: new,
                count,
            });
        }
        ctx.request_repaint();
    }

    /// The offer to move the old Protocols folder's Protocols, as the folder it moves them from
    /// and the folder it moves them to, while the Preferences sheet makes it.
    #[must_use]
    pub fn move_offer(&self) -> Option<(&std::path::Path, &std::path::Path)> {
        match &self.overlay {
            Some(Overlay::Preferences(sheet)) => sheet
                .offer
                .as_ref()
                .map(|o| (o.from.as_path(), o.to.as_path())),
            _ => None,
        }
    }

    /// Answer the offer to move the old Protocols folder's Protocols. Declining moves nothing:
    /// they stay where they are, and in Recents. Accepting moves each one
    /// ([`crate::protocols_dir::move_all_with`]); when the Protocol open in the window is among
    /// them it is moved through [`Self::leave`], so a draft is asked about first.
    pub fn answer_move_offer(&mut self, ctx: &egui::Context, accept: bool) {
        let offer = match self.overlay.as_mut() {
            Some(Overlay::Preferences(sheet)) => sheet.offer.take(),
            _ => None,
        };
        let Some(offer) = offer else {
            return;
        };
        ctx.request_repaint();
        if !accept {
            return;
        }
        self.overlay = None;
        let holds_one_there = self
            .held_protocol_dir()
            .is_some_and(|dir| is_within(&dir, &offer.from));
        let to = Leaving::MoveAll {
            from: offer.from,
            to: offer.to,
        };
        if holds_one_there {
            self.leave(ctx, to);
        } else {
            self.go(ctx, to);
        }
    }

    /// What the last move of the old Protocols folder's Protocols did — a test hook.
    #[must_use]
    pub fn move_report(&self) -> Option<&crate::protocols_dir::MoveReport> {
        self.move_report.as_ref()
    }

    /// Move each Protocol in `from` into `to`, the open one among them unless `leave_open`, then
    /// repoint Recents, open the window's Protocol again at its new place when it moved, and say
    /// what moved. A run writing into the open Protocol's folder leaves it where it is too.
    fn move_all_protocols(
        &mut self,
        ctx: &egui::Context,
        from: &std::path::Path,
        to: &std::path::Path,
        leave_open: bool,
    ) {
        // A worker making a Protocol or running one through arc for an open writes into the
        // Protocols folder, at a folder the window does not know until it lands, so nothing moves
        // under it.
        if self.open_writing() {
            self.say_protocols_stayed(
                from,
                "A Protocol is being opened into it. Choose the folder again once it opens.",
            );
            ctx.request_repaint();
            return;
        }
        let open = self.held_protocol_dir().filter(|dir| is_within(dir, from));
        // A run writing its record into a folder, the open Protocol's or one left running after
        // Home, keeps that folder where it is; the open one is left too for its own draft when
        // the analyst chose to keep editing.
        let running: Vec<PathBuf> = self
            .running
            .iter()
            .map(|pending| pending.run.dir().to_path_buf())
            .collect();
        let leave =
            crate::protocols_dir::left_behind(&running, open.as_deref().filter(|_| leave_open));
        let canonical_from = from.canonicalize().ok();
        let report = crate::protocols_dir::move_all_with(
            from,
            to,
            &leave,
            &crate::rename::FolderOps::system(),
        );
        let layout = self.layout.live_mut();
        for (was, now) in &report.moved {
            layout.repoint(was, now);
            if let Some(rest) = canonical_from
                .as_ref()
                .and_then(|c| was.strip_prefix(from).ok().map(|rest| c.join(rest)))
                .filter(|c| c != was)
            {
                layout.repoint(&rest, now);
            }
        }
        if let Some(open) = &open {
            let moved_to = report
                .moved
                .iter()
                .find(|(was, _)| was == open || open.canonicalize().ok().as_ref() == Some(was))
                .map(|(_, now)| now.clone());
            if let Some(now) = moved_to {
                self.reopen_moved(ctx, &now);
            }
        }
        self.forget_door_listing();
        self.notifications
            .dismiss(NotificationId::new(MOVE_ALL_BANNER));
        let said = report.said();
        if report.failed.is_some() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(MOVE_ALL_BANNER),
                    Severity::Error,
                    "Not every Protocol moved to the new Protocols folder",
                )
                .body(said),
            );
        } else if !report.left.is_empty() || !report.warnings.is_empty() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(MOVE_ALL_BANNER),
                    Severity::Warning,
                    "The Protocols moved, with something to see to",
                )
                .body(said),
            );
        } else {
            self.toasts.push(Toast::new(Severity::Success, said));
        }
        self.move_report = Some(report);
        ctx.request_repaint();
    }

    /// F2: with the front door showing, rename the row under the pointer; with a Protocol open,
    /// open the title band's name field. No overlay may own the keyboard.
    fn rename_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if !self.rename_binding.is_some_and(|t| consume_token(ctx, t)) {
            return;
        }
        // On the front door F2 renames the row under the pointer, which needs no Protocol open.
        let door_row = self.front_door_is_live() && self.door_hovered.is_some();
        if !door_row && self.refuse_key(ctx, RENAME_PROTOCOL) {
            return;
        }
        self.answered(RENAME_PROTOCOL);
        if self.front_door_is_live() {
            if let Some((id, in_tree)) = self.door_hovered.clone() {
                self.open_door_rename(&id, in_tree);
            }
        } else {
            self.open_place_field(PlaceField::Name);
        }
        ctx.request_repaint();
    }

    /// Open the name field on the front-door row `id`, of the tree or of Recents, when it names a
    /// Protocol on disk.
    fn open_door_rename(&mut self, id: &str, in_tree: bool) {
        let Some(dir) = door_row_dir(id) else {
            return;
        };
        self.door_rename = Some(PlaceEdit {
            field: PlaceField::Name,
            text: display_name(&dir),
            focus: true,
        });
        self.door_rename_id = Some(id.to_string());
        self.door_rename_in_tree = in_tree;
    }

    /// Rename the Protocol the front-door row `id` names to `name`, and point its row at the new
    /// folder. A refused name says why in a banner.
    ///
    /// The row's Protocol is not renamed under a run, which writes into its folder. The door holds
    /// no Protocol behind it, so the rename opens nothing
    /// (`a_door_row_of_the_protocol_left_for_home_renames_it_and_stays_on_the_door`).
    fn rename_door_row(&mut self, ctx: &egui::Context, id: &str, name: &str) {
        let Some(dir) = door_row_dir(id) else {
            return;
        };
        let to = Move::Rename(name.to_string());
        if self.run_outstanding() || self.open_writing() {
            let why = if self.run_outstanding() {
                DOOR_RENAME_UNDER_A_RUN
            } else {
                OPEN_WRITING
            };
            self.say_not_moved(&to, why.to_string());
            ctx.request_repaint();
            return;
        }
        match crate::rename::rename_with(&dir, name, &crate::rename::FolderOps::system()) {
            Ok(moved) => {
                self.layout.live_mut().repoint(&dir, &moved.to);
                // The tree names the folder by its old name until it is read again.
                self.forget_door_listing();
                self.notifications
                    .dismiss(NotificationId::new(MOVE_PROTOCOL_BANNER));
                self.say_not_followed(&to, &moved.warnings);
            }
            Err(why) => self.say_not_moved(&Move::Rename(name.to_string()), why),
        }
        ctx.request_repaint();
    }

    /// Forget the door's tree and the run states its rows read, so the next door frame reads
    /// them from disk again.
    fn forget_door_listing(&mut self) {
        self.door_tree = None;
        self.door_runs.clear();
    }

    /// The run state the door draws for the Protocol in `dir`, its newest whole run's, and when
    /// that run was recorded in seconds since the epoch: read the first time a row asks after the
    /// door was shown, and kept while it stays shown.
    fn door_run_state(&mut self, dir: &std::path::Path) -> (RunState, Option<u64>) {
        *self.door_runs.entry(dir.to_path_buf()).or_insert_with(|| {
            let (state, ran_at) = crate::door_tree::door_state(dir);
            let ran_at = ran_at
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            (state, ran_at)
        })
    }

    /// The folder of the Protocol this window holds, of whichever kind: one made from the
    /// analyst's own files or its model pane, an agent's Protocol drawn as panel tiles, a
    /// Protocol of one step opened from its manifest, whose folder is the one its source's Save
    /// writes, a trusted Protocol opened through arc's reading with no table held, and a
    /// restricted Protocol however it is drawn. `None` on the door and for a document with no
    /// Protocol folder behind it.
    ///
    /// The folder a move of the Protocols folder's Protocols asks about and opens again, and the
    /// one the folder-gone guard watches, so the two agree on what the window holds
    /// (`accepting_the_move_reopens_an_agent_protocol_at_its_new_place`).
    #[must_use]
    pub fn held_protocol_dir(&self) -> Option<PathBuf> {
        self.open_protocol_dir()
            .or_else(|| self.tiles.as_ref().map(|t| t.dir().to_path_buf()))
            .or_else(|| self.restricted.as_ref().map(|r| r.dir.clone()))
            .or_else(|| self.protocol.doc.model.source().map(|s| s.dir.clone()))
            .or_else(|| self.reading_protocol().map(|(dir, _)| dir))
            .filter(|dir| !dir.as_os_str().is_empty())
    }

    /// The folder of the Protocol this window holds ([`Self::held_protocol_dir`]), when the
    /// folder is no longer where it was opened from: deleted, or moved or renamed in the Finder.
    fn gone_protocol_dir(&self) -> Option<PathBuf> {
        self.held_protocol_dir().filter(|dir| !dir.is_dir())
    }

    /// Say, while the Protocol this window holds has no folder, that it is gone and that nothing
    /// can be written for it; and stop saying it once the folder is back.
    ///
    /// Nothing makes the folder again. Every write into a Protocol's folder makes the folders it
    /// writes beneath, so a Save, a run or a model edit landing on a missing folder would make an
    /// empty Protocol where the analyst removed one; [`Self::refuse_if_the_folder_is_gone`]
    /// refuses them first.
    fn say_if_the_folder_is_gone(&mut self, ctx: &egui::Context) {
        let banner = NotificationId::new(FOLDER_GONE_BANNER);
        match self.gone_protocol_dir() {
            Some(dir) => {
                if self.notifications.iter().any(|n| n.id == banner) {
                    return;
                }
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, FOLDER_GONE_TITLE).body(format!(
                        "{} was deleted, or moved or renamed in the Finder, while it was open. \
                         Save cannot write it, and nothing here makes it again. Open the \
                         Protocol from where it is now to keep working on it.",
                        dir.display()
                    )),
                );
                ctx.request_repaint();
            }
            None => {
                self.notifications.dismiss(banner);
            }
        }
    }

    /// Whether the Protocol this window holds has lost its folder, saying so when it has: the
    /// guard ahead of each write into that folder.
    fn refuse_if_the_folder_is_gone(&mut self, ctx: &egui::Context) -> bool {
        if self.gone_protocol_dir().is_none() {
            return false;
        }
        self.say_if_the_folder_is_gone(ctx);
        true
    }

    /// Put the own-files Protocol in `dir` at the head of Recents, from the moment it is made or
    /// opened, saved or not, so the door lists it the next time it is shown.
    ///
    /// Its entry keeps the way its grid was reading and where it sat, which the window that held
    /// another document before this one has no say in. With `restore`, for a Protocol that opens
    /// on its grid, the window takes those settings on as [`Self::open_protocol_path`] does;
    /// without `restore` (for an empty Protocol or the model pane, which shows no grid),
    /// [`Self::adopt_boot`] has already reset the window's grid view state to defaults when
    /// `opened_id` is `None`, leaving the defaults in place.
    fn remember_own_protocol(&mut self, dir: &std::path::Path, restore: bool) {
        let id = remembered_id(&dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy());
        let (grid_layout, grid_sort, grid_scale) = read_grid_view(self.layout.live(), &id);
        if restore {
            self.grid_layout = grid_layout;
            self.grid_sort = grid_sort;
            self.grid_scale = grid_scale;
            self.open_doc_id = Some(id.clone());
            self.split_open = true;
        }
        let run = crate::door_tree::run_state(dir);
        // And what the next launch reopens, as it was last saved.
        self.layout.live_mut().reopen_protocol_at(dir);
        self.layout.live_mut().remember(
            &id,
            &display_name(dir),
            run,
            grid_layout,
            grid_sort,
            grid_scale,
            now_secs(),
        );
    }

    /// Raise the banner that names what did not follow `to`, done, when anything did not: the
    /// rename's or move's `warnings`. With none, it raises nothing.
    fn say_not_followed(&mut self, to: &Move, warnings: &[String]) {
        if warnings.is_empty() {
            return;
        }
        let title = match to {
            Move::Rename(_) => "Renamed, but not everything followed it",
            Move::Relocate(_) => "Moved, but not everything followed it",
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(NOT_FOLLOWED_BANNER),
                Severity::Warning,
                title,
            )
            .body(warnings.join(". ")),
        );
    }

    /// Raise the banner that says `to` was not done, and why.
    fn say_not_moved(&mut self, to: &Move, why: String) {
        let title = match to {
            Move::Rename(_) => "The Protocol was not renamed",
            Move::Relocate(_) => "The Protocol was not moved",
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(MOVE_PROTOCOL_BANNER),
                Severity::Error,
                title,
            )
            .body(why),
        );
    }

    /// **Rename or move the open Protocol, then open it again where it now is**, so the window's
    /// paths, its run strip, the Versions panel and the watcher all read the new folder; its
    /// Recents row is pointed at the new folder first. A run in flight writes into the folder, so
    /// the move waits for it, and says so.
    fn move_open_protocol(&mut self, ctx: &egui::Context, to: &Move) {
        let Some(dir) = self.open_protocol_dir() else {
            return;
        };
        if self.run_outstanding() {
            self.say_not_moved(
                to,
                "A run is writing into its folder. Try again once it finishes.".to_string(),
            );
            return;
        }
        if self.open_writing() {
            self.say_not_moved(to, OPEN_WRITING.to_string());
            return;
        }
        let canonical = dir.canonicalize().ok();
        let ops = crate::rename::FolderOps::system();
        let moved = match to {
            Move::Rename(name) => crate::rename::rename_with(&dir, name, &ops),
            Move::Relocate(parent) => crate::rename::relocate_with(&dir, parent, &ops),
        };
        match moved {
            Ok(crate::rename::Moved {
                to: new,
                left_behind,
                warnings,
            }) => {
                self.notifications
                    .dismiss(NotificationId::new(MOVE_PROTOCOL_BANNER));
                // The copy was checked, so the move is done; what is left of the original is the
                // analyst's to clear away.
                if let Some(left) = left_behind {
                    self.notifications.raise(
                        Notification::new(
                            NotificationId::new(LEFT_BEHIND_BANNER),
                            Severity::Warning,
                            "The Protocol moved, and part of its old folder is left",
                        )
                        .body(left),
                    );
                }
                self.notifications
                    .dismiss(NotificationId::new(NOT_FOLLOWED_BANNER));
                self.say_not_followed(to, &warnings);
                if new == dir {
                    return;
                }
                let layout = self.layout.live_mut();
                layout.repoint(&dir, &new);
                if let Some(canonical) = canonical.filter(|c| *c != dir) {
                    layout.repoint(&canonical, &new);
                }
                self.reopen_moved(ctx, &new);
                let said = match to {
                    Move::Rename(_) => format!("Renamed to {}", display_name(&new)),
                    Move::Relocate(_) => format!("Moved to {}", new.display()),
                };
                self.toasts.push(Toast::new(Severity::Success, said));
            }
            Err(why) => self.say_not_moved(to, why),
        }
        ctx.request_repaint();
    }

    /// **Open the Protocol the window held again at `new`, where a rename or move has just put
    /// its folder**, on a worker when the window opens on one.
    ///
    /// The document the window holds names the folder's old path, which is gone, so it is not
    /// drawn while the worker reads: the window empties to the door under the `Opening` banner,
    /// as a first open from the door shows, rather than leaving a Protocol whose folder-gone
    /// guard would say it was deleted. Any unsaved work was already agreed to by the close
    /// question the move asked first, and the reopen would have replaced it. A Protocol of the
    /// analyst's own files runs through arc on this open, which on a larger file held the window.
    fn reopen_moved(&mut self, ctx: &egui::Context, new: &std::path::Path) {
        if self.opens_on_a_worker {
            self.empty_documents();
            self.forget_door_listing();
            self.retitle(ctx);
        }
        self.open_protocol_path_then(
            ctx,
            &new.to_string_lossy(),
            ProtocolOpenTelemetry::Internal,
            Some(AfterOpen::Nothing),
        );
    }

    /// Open the own-files Protocol in `dir` again into the model pane, with the model its folder
    /// holds: the Protocol is run for that model ([`crate::own_files::reopen`]) and its joins are
    /// measured again as the pane opens. No folder is made, and no discovery pass runs.
    fn reopen_model_pane(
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
    fn land_model_pane(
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
                self.open_model_pane_with(ctx, protocol, runner, false, record_open);
                // The pane holds the Protocol only when it opened; a failed open says why itself.
                let opened = self
                    .model
                    .as_ref()
                    .is_some_and(|m| m.doc.protocol.dir == dir);
                if let (Some(path), true) = (refused, opened) {
                    self.note_refused_step_file(path);
                }
            }
            Err(e) => self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e),
        }
    }

    /// The path whose open is waiting for a frame to draw the fetch notice first.
    #[must_use]
    pub fn pending_open(&self) -> Option<&str> {
        self.pending_open
            .as_ref()
            .and_then(|(paths, _)| paths.first())
            .and_then(|path| path.to_str())
    }

    /// Open the model pane over an own-files Protocol, in place of whatever the window held: both
    /// documents are emptied and the pane takes the canvas. `runner` is the one the open ran the
    /// Protocol with, and the pane runs it again when the model is saved. `full_pass` starts
    /// discovery's full pass, for a model the open has just found from the sample.
    fn open_model_pane(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
        runner: crate::run::Runner,
        full_pass: bool,
    ) {
        self.open_model_pane_with(ctx, protocol, runner, full_pass, true);
    }

    fn open_model_pane_with(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
        runner: crate::run::Runner,
        full_pass: bool,
        record_open: bool,
    ) {
        self.restricted = None;
        let dir = protocol.dir.clone();
        let discoverer = crate::discovery::Dovetail::new(&runner);
        let doc = match crate::model_pane::ModelPane::open(protocol, runner) {
            Ok(mut doc) => {
                // The open wrote the sample pass's model; the full pass lands while it shows.
                if full_pass {
                    doc.start_full_pass(discoverer);
                }
                doc
            }
            Err(e) => {
                self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e);
                return;
            }
        };
        self.notifications
            .dismiss(NotificationId::new("open-data-file"));
        self.adopt_boot(Boot::empty());
        let first_source = doc.protocol.sources.tables.first().map(|t| t.file.clone());
        let tables = doc.protocol.sources.tables.len();
        self.model = Some(ModelDoc {
            doc,
            items: crate::model_pane::model_registry().instantiate(),
            in_grid: None,
            last_run: None,
            last_run_said: None,
            grid_table: None,
            grid_join: None,
            places: crate::spine::OpenPlaces::default(),
            spine: None,
        });
        self.remember_own_protocol(&dir, false);
        if record_open {
            if let Some(src) = first_source {
                self.record_telemetry_file_opened(&src);
            }
        }
        self.toasts.push(Toast::new(
            Severity::Success,
            format!(
                "Opened {} table{} as a Protocol in {}",
                tables,
                if tables == 1 { "" } else { "s" },
                dir.display()
            ),
        ));
        ctx.request_repaint();
    }

    /// Whether the model pane is waiting behind the grid, which holds rows opened from it.
    fn model_behind_grid(&self) -> bool {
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
        let Some(model) = self.model.as_mut() else {
            return;
        };
        let dispatched = model.doc.dispatch(action);
        self.report_model_dispatch(ctx, dispatched);
    }

    /// Carry out the organise sheet's changes: the model pane's own Keep and Drop, applied in
    /// order with one save and one run ([`crate::model_pane::ModelPane::apply_joins`]), each
    /// reported as the pane reports it; one the model refuses leaves the others.
    fn apply_organised_joins(
        &mut self,
        ctx: &egui::Context,
        actions: &[crate::model_inspector::ModelAction],
    ) {
        if actions.is_empty() || self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        let Some(model) = self.model.as_mut() else {
            return;
        };
        for answer in model.doc.apply_joins(actions) {
            self.report_model_dispatch(ctx, answer);
        }
    }

    /// Say what came of a model action in a toast, or open the rows it names in the grid. A picker
    /// that opened is drawn in the inspector, and needs no toast.
    fn report_model_dispatch(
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
        };
        self.toasts.push(Toast::new(severity, said));
        ctx.request_repaint();
    }

    /// **Open the rows `target` names in the grid**, with the model pane kept behind it: a
    /// table's silver rows, or a join's joined rows, opened as an opened Parquet file is, so its
    /// dashboard and charts are reached as that file's are. The canvas draws the way back to the
    /// model above it ([`Self::back_to_model`]).
    ///
    /// Answers whether the rows opened. When they cannot be, a banner says why and the pane stays.
    pub fn open_model_in_grid(
        &mut self,
        ctx: &egui::Context,
        target: &brightfield_render::model_scene::Selection,
    ) -> bool {
        let Some(mut model) = self.model.take() else {
            return false;
        };
        let opened = model
            .doc
            .grid_snapshot(target)
            .and_then(|path| crate::data_file::open(&path.to_string_lossy()));
        match opened {
            Ok(mut opened) => {
                // The grid is the Protocol's own, as the grid of a Protocol of one source is:
                // what a Save writes for it goes into the Protocol's folder, never into the
                // folder its rows were copied to, which holds data only. A view kept on a
                // table's rows is a step recorded into the Protocol's manifest. A join's rows are
                // no table a manifest step makes, so a view on them only shows them, and its
                // chart is saved beside the Protocol's panels under the join's name.
                opened.protocol.dir.clone_from(&model.doc.protocol.dir);
                let join = matches!(
                    target,
                    brightfield_render::model_scene::Selection::Relationship(_)
                );
                opened.protocol.model_grid = Some(if join {
                    crate::one_step::ModelGrid::Join
                } else {
                    crate::one_step::ModelGrid::Table
                });
                // The chart saved for these rows, when one was, from the file a Save writes. One
                // that will not be read does not keep the rows from opening: they open on their
                // generated dashboard, and a warning names the file. The document remembers it was
                // not adopted, so a Save replaces it with what is shown, keeping its text as a
                // version, and nothing is placed into it.
                let chart = opened.protocol.chart_file();
                let unread = Boot::read_saved_chart_tried(&mut opened).err();
                self.adopt_boot(Boot::of_opened_file(opened));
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
                                "The saved chart for these rows could not be read",
                            )
                            .body(format!(
                                "{} could not be read, so these rows show their generated \
                                 dashboard. Saving replaces it; the old chart is kept in \
                                 Versions. {e}",
                                tried.display()
                            )),
                        );
                    }
                    None => {
                        self.notifications.dismiss(unread_banner);
                    }
                }
                self.charts.doc.set_views_are_steps(!join);
                let showing = match target {
                    brightfield_render::model_scene::Selection::Dataset(name) => {
                        format!("Table {name}")
                    }
                    brightfield_render::model_scene::Selection::Relationship(name) => {
                        format!("Join {name}")
                    }
                };
                model.grid_table = match target {
                    brightfield_render::model_scene::Selection::Dataset(name) => Some(name.clone()),
                    brightfield_render::model_scene::Selection::Relationship(_) => None,
                };
                model.grid_join = match target {
                    brightfield_render::model_scene::Selection::Dataset(_) => None,
                    brightfield_render::model_scene::Selection::Relationship(name) => {
                        Some(name.clone())
                    }
                };
                model.in_grid = Some(showing);
                self.model = Some(model);
                self.notifications
                    .dismiss(NotificationId::new("open-model-grid"));
                ctx.request_repaint();
                true
            }
            Err(e) => {
                self.model = Some(model);
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new("open-model-grid"),
                        Severity::Error,
                        "Could not open these rows in the grid",
                    )
                    .body(e),
                );
                ctx.request_repaint();
                false
            }
        }
    }

    /// **Go back from the grid to the model pane** it was opened from: the grid's document goes,
    /// and the pane is on the canvas again as it was left, over the same Protocol folder. Held, as
    /// going back to the panel tiles is, while the grid's dashboard has edits no file holds.
    pub fn back_to_model(&mut self) -> bool {
        if !self.model_behind_grid() {
            return false;
        }
        let banner = NotificationId::new("model-grid-unsaved");
        if self.charts.doc.has_unsaved_work() {
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, "These rows have unsaved edits")
                    .body("Save the dashboard, or undo its edits, before going back to the model."),
            );
            return false;
        }
        self.notifications.dismiss(banner);
        let Some(mut model) = self.model.take() else {
            return false;
        };
        self.adopt_boot(Boot::empty());
        model.in_grid = None;
        model.grid_table = None;
        model.grid_join = None;
        model.doc.forget_raster();
        self.model = Some(model);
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

    /// The model pane's document, mutably — the seam a test or a later verb saves a model
    /// through.
    pub fn model_pane_mut(&mut self) -> Option<&mut crate::model_pane::ModelPane> {
        self.model.as_mut().map(|model| &mut model.doc)
    }

    /// Reload the data file behind the open chart document: re-run
    /// [`Self::open_data_file`] on the same path.
    ///
    /// This is deliberately the same route a fresh open takes rather than a
    /// second one that patches the live session in place. A materialised
    /// source cannot be safely re-copied on top of itself — the view it
    /// backs no longer reads the file once it has been copied once — so the
    /// way to read a change on disk is a session that starts over
    /// against the file, which is exactly what [`crate::data_file::open`]
    /// already does. It also means the budget fallback needs no second
    /// implementation: a file that has grown past the copy threshold, or
    /// whose table no longer fits the memory budget, takes the same view
    /// branch an ordinary open of that file would.
    ///
    /// Refuses rather than racing when a remote start is still fetching
    /// its own sources into this window (the private `fetching` field) —
    /// that fetch ends by adopting its own boot, and running this at the same time
    /// would leave whichever finished last as the only one that happened.
    /// It is also a no-op when the canvas holds no data-file document to
    /// reload: the click that raised this verb named a file the window no
    /// longer has open, and there is nothing left to race.
    ///
    /// A reload opens the Protocol afresh, which replaces the chart, the grid
    /// view, the statements and the removals the window holds, so it goes
    /// through [`Self::leave`] as `Leaving::Reload`: over a draft the close
    /// question asks first, and the reload waits for its answer.
    pub fn reload_data_file(&mut self, ctx: &egui::Context) {
        if self.fetching.is_some() || self.data_file_to_reload().is_none() {
            return;
        }
        self.leave(ctx, Leaving::Reload);
    }

    /// The data file the open chart document reads, the one a reload reads again.
    fn data_file_to_reload(&self) -> Option<PathBuf> {
        self.charts
            .doc
            .live_dashboard()
            .and_then(|live| live.data_files(live.base_dir()).into_iter().next())
    }

    /// Reload the data file once the close question is answered or not needed, as
    /// [`Self::reload_data_file`] describes.
    fn reload_now(&mut self, ctx: &egui::Context) {
        if self.fetching.is_some() {
            return;
        }
        let Some(path) = self.data_file_to_reload() else {
            return;
        };
        // The grid of a Protocol's one table reads the Protocol's copy of it, which was written
        // once, so the Protocol is read again from the analyst's file, its columns as they are
        // now, and the copy is written afresh from it.
        if let Some(dir) = self.own_protocol.as_ref().map(|p| p.dir.clone()) {
            match self.runner.clone().or_else(crate::run::Runner::this_binary) {
                Some(runner) => match crate::data_file::reload_one_table(&dir, &runner) {
                    Ok((opened, protocol)) => {
                        self.adopt_one_source(ctx, opened, protocol, OneSourceOpenKind::Reload)
                    }
                    Err(e) => self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e),
                },
                None => self.say_protocol_open_failed(
                    ctx,
                    &dir.to_string_lossy(),
                    "no runner to run its Protocol with".to_string(),
                ),
            }
            return;
        }
        let preserved = (
            self.grid_layout,
            self.grid_sort,
            self.grid_scale,
            self.open_doc_id.clone(),
        );
        self.open_data_file(ctx, &path.to_string_lossy());
        self.grid_layout = preserved.0;
        self.grid_sort = preserved.1;
        self.grid_scale = preserved.2;
        self.open_doc_id = preserved.3;
    }

    /// Write `source`'s declaration where Save and Run write it, and answer its manifest's path.
    ///
    /// A one-step Protocol is written to its directory ([`crate::one_step::OneStepProtocol::save_to`]).
    /// The grid of an own-files Protocol's table, its one table or one of a folder's, is written
    /// nothing: that Protocol's manifest was written when it was made and is the file a recorded
    /// view extends, so Save and Run record into it as it stands.
    fn write_source(&self, source: &crate::one_step::OneStepProtocol) -> Result<PathBuf, String> {
        let own_folder = crate::own_files::own_protocol_dir(&source.dir).is_some();
        match &self.own_protocol {
            Some(own) if own.dir == source.dir => {
                Ok(crate::one_step::OneStepProtocol::manifest_path_in(&own.dir))
            }
            _ if own_folder => Ok(crate::one_step::OneStepProtocol::manifest_path_in(
                &source.dir,
            )),
            _ => source.save_to(&source.dir),
        }
    }

    /// Write this window's Protocol to disk: `arcform.yaml` and its one model,
    /// in the data file's own directory, and the chart beside them.
    ///
    /// **Then the applied grid view and the kept statements are recorded
    /// through arc** in the order they were made ([`Self::record_pending`]),
    /// as steps appended to that manifest, which a later Save leaves as it is.
    /// A recording arc refused raises a banner in arc's words, leaves what it
    /// refused and what follows applied or kept and the mark on, and is this
    /// Save's failure, so a close that saved first stays open; the Protocol
    /// file was written all the same, so the chart is still written and the
    /// path still remembered. Once a view is wholly recorded or a statement
    /// recorded, the window takes on the Protocol the folder now holds, with
    /// the statements still kept laid out after it.
    ///
    /// **The chart is written after the Protocol and is its own success.** The
    /// edits made to it since the last Save go into its chart file under the
    /// same directory ([`OneStepProtocol::chart_file`](crate::one_step::OneStepProtocol::chart_file)),
    /// through [`ChartDoc::save_chart_at`], and the
    /// unsaved mark clears when they are in. A chart that could not be written
    /// leaves the mark and raises a banner of its own saying why, over a
    /// Protocol that was written: the two files are not one transaction, and
    /// the return value is the Protocol's.
    ///
    /// **The entry point a test drives and the entry point the Save verb
    /// reaches through**, the same arrangement [`Self::open_data_file`] has and
    /// for the same reason: everything worth gating — what is written, where,
    /// what is remembered afterwards — is on this side of the dispatch.
    ///
    /// A window with no Protocol behind it (a chart spec, a shipped start, the
    /// front door) has no spec to write and says so by returning `None`, which
    /// raises no banner and writes no toast. That is what leaves the Save verb
    /// doing on those windows what it did before this existed.
    ///
    /// What is remembered is a **path**, not a start id: `SavedLayout::opened`
    /// holds an id this build ships and cannot name a file, but
    /// `SavedLayout::recents` is keyed by a string and the front door reopens a
    /// row by whichever of the two its id turns out to be. So a saved Protocol
    /// is listed on the next launch and the Protocols section leads with it —
    /// which is the whole of what saving buys a reader who closes the window.
    pub fn save_protocol(&mut self, ctx: &egui::Context) -> Option<Result<PathBuf, String>> {
        // A folder deleted or moved in the Finder is not made again by a Save.
        if self.refuse_if_the_folder_is_gone(ctx) {
            return Some(Err(FOLDER_GONE_TITLE.to_string()));
        }
        // A column kept while its page loaded is one of the edits Save writes.
        self.charts.doc.settle_shelf_keep();
        // A Protocol's panel open from its tile is saved to its own file: the
        // Protocol around it is the agent's, and this window writes nothing
        // else of it.
        if let Some(saved) = self.save_panel_tile(ctx) {
            return Some(saved);
        }
        let banner = NotificationId::new("save-protocol");
        // Chart edits over a node the window moved to have no chart file of
        // their own yet unless they belong to a draft or saved chart. Protocol
        // work over a ran step (a grid filter or sort, a kept step, or a
        // removal) records into the Protocol manifest against the table in
        // view, while `save_chart_beside_protocol` leaves the opened table's
        // chart untouched.
        let unsaved_chart_without_file =
            self.charts.doc.has_unsaved_chart_edit() && !self.chart_has_its_own_file();
        if unsaved_chart_without_file {
            if let Some(why) = self.moved_save_refusal() {
                self.notifications.raise(
                    Notification::new(banner, Severity::Warning, "These edits were not saved")
                        .body(why.clone()),
                );
                ctx.request_repaint();
                return Some(Err(why));
            }
        }
        let source = self.protocol.doc.model.source()?.clone();
        let written = self
            .write_source(&source)
            .map_err(Refused::Writing)
            .and_then(|path| {
                let recorded = self.record_pending();
                // The Protocol was written whether or not a view was recorded:
                // remember it, and write the chart, which is its own success.
                let name = self.protocol.doc.model.protocol.clone();
                let run = self.recorded_run_state();
                // `path` is spelled against this process's working
                // directory — relative when the data file was opened by a
                // relative path — and the next launch starts in another.
                let id = remembered_id(&path.to_string_lossy());
                self.open_doc_id = Some(id.clone());
                self.layout.live_mut().remember(
                    &id,
                    &name,
                    run,
                    self.grid_layout,
                    self.grid_sort,
                    self.grid_scale,
                    now_secs(),
                );
                self.save_chart_beside_protocol(&source);
                recorded.map(|_| path).map_err(Refused::Recording)
            });
        // What a refusal left unrecorded leads the pending work, since what
        // was made before it was recorded and left it.
        let refused_first = self.charts.doc.pending_in_order().first().cloned();
        // Whether that work is a step an operation made, which is named a step and not SQL.
        let refused_operation = matches!(
            &refused_first,
            Some(crate::app::PendingWork::Typed(name))
                if self.charts.doc.typed_steps().iter().any(|s| s.name == *name && s.operation.is_some())
        );
        // A part recorded before a refusal is in the folder all the same.
        if self.charts.doc.take_pending_settled() {
            self.adopt_saved_protocol();
        }
        let written = match written {
            Ok(path) => {
                self.notifications.dismiss(banner);
                let name = self.protocol.doc.model.protocol.clone();
                self.toasts
                    .push(Toast::new(Severity::Success, format!("Saved {name}")));
                // A picked draft goes to its own file once the Protocol it is a
                // chart of is on disk.
                match self.save_draft(ctx) {
                    Some(Err(why)) => Err(why),
                    _ => Ok(path),
                }
            }
            Err(refused) => {
                let (title, why) = match refused {
                    Refused::Writing(why) => ("Could not save this Protocol", why),
                    Refused::Recording(why) if self.refusal_title.is_some() => {
                        (self.refusal_title.take().unwrap_or_default(), why)
                    }
                    Refused::Recording(why) => match refused_first {
                        Some(crate::app::PendingWork::View) => {
                            ("Could not record the grid view", why)
                        }
                        Some(crate::app::PendingWork::Remove(_)) => {
                            ("Could not remove the step", why)
                        }
                        Some(crate::app::PendingWork::Typed(_)) if refused_operation => {
                            ("Could not record the step", why)
                        }
                        _ => ("Could not record the SQL step", why),
                    },
                };
                eprintln!("could not save the Protocol: {why}");
                self.notifications
                    .raise(Notification::new(banner, Severity::Error, title).body(why.clone()));
                Err(why)
            }
        };
        ctx.request_repaint();
        Some(written)
    }

    /// **Record the work no file holds yet through arc, in the order it was
    /// made** ([`ChartDoc::pending_in_order`]): the applied grid view as
    /// `Self::record_view` records it, and each kept statement as the SQL
    /// step `arc sql record` writes ([`crate::operation::record_sql`]) under
    /// the name it was kept with. Answers the names recorded, in order.
    ///
    /// Each piece is marked recorded as arc takes it, so a refusal leaves what
    /// came before it recorded, as it is in the folder, and what it refused
    /// and what follows pending for the next Save. A recorded statement leaves
    /// the kept statements (`ChartDoc::mark_typed_recorded`).
    ///
    /// Each recording runs arc on the calling thread, so a Save or Run waits
    /// on arc for each piece it records, as it already waits on the files it
    /// writes.
    ///
    /// # Errors
    ///
    /// arc's words for the first recording it refused, or why there was no
    /// runner to ask. The pieces after it are not tried.
    pub fn record_pending(&mut self) -> Result<Vec<String>, String> {
        use crate::app::PendingWork;
        let pending = self.charts.doc.pending_in_order();
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            return Ok(Vec::new());
        };
        let runner = self
            .runner
            .clone()
            .ok_or("this window was started without a runner to record with")?;
        let mut recorded = Vec::new();
        for work in pending {
            match work {
                PendingWork::View => recorded.extend(self.record_view(&runner, &source)?),
                PendingWork::Typed(name) => {
                    let Some(step) = self
                        .charts
                        .doc
                        .typed_steps()
                        .iter()
                        .find(|s| s.name == name)
                        .cloned()
                    else {
                        continue;
                    };
                    // A step an operation made is recorded as that operation, so the file is
                    // the one arc writes for it however it is recorded; a statement as typed.
                    match &step.operation {
                        Some(request) => {
                            crate::operation::record_step(
                                &runner,
                                &source.dir,
                                &step.name,
                                request,
                            )?;
                        }
                        None => {
                            crate::operation::record_sql(
                                &runner,
                                &source.dir,
                                &step.statement,
                                &step.name,
                            )?;
                        }
                    }
                    self.charts.doc.mark_typed_recorded(&name);
                    // A step this edition cannot run is recorded as typed, and said so as it is
                    // added: the Protocol keeps it, and runs it in the full edition.
                    if let Some(beyond) = crate::beyond_edition::statement(
                        &step.name,
                        &step.statement,
                        crate::edition::current(),
                    ) {
                        self.notifications.raise(
                            Notification::new(
                                NotificationId::new(BEYOND_EDITION_BANNER),
                                Severity::Warning,
                                BEYOND_EDITION_TITLE,
                            )
                            .body(format!(
                                "{} The step is kept, and the full edition runs it: {}",
                                crate::beyond_edition::sentence(&beyond),
                                crate::edition::full_edition_url()
                            )),
                        );
                    }
                    recorded.push(name);
                }
                // Applied to `arcform.yaml` as it stands at this Save, which an agent may have
                // written meanwhile: a step already gone from it is a draft with nothing left to
                // do, and goes quietly.
                //
                // Whether later steps read it is asked again here, over the Protocol as it stands
                // with the statements still kept: a reader an agent added, or a statement kept,
                // since the removal was drafted refuses it, naming them, and the draft stays. A
                // reader also being removed does not count. A removal is not one of the steps
                // this answers, which are the steps a Save added.
                PendingWork::Remove(name) => {
                    let inputs = source.inputs_with_typed(self.charts.doc.typed_steps())?;
                    let readers: Vec<String> =
                        crate::protocol::readers_in(&inputs.graph_full, &name)
                            .into_iter()
                            .filter(|r| !self.charts.doc.is_removing(r))
                            .collect();
                    if !readers.is_empty() {
                        return Err(readers_sentence(&name, &readers));
                    }
                    use crate::operation::StepRemoval;
                    match crate::operation::remove_step(&runner, &source.dir, &name)? {
                        // The manifest changed meanwhile and could not be put back, so the draft
                        // stays and nothing is marked recorded; the banner says only what is known.
                        StepRemoval::NotPutBack { missing } => {
                            self.refusal_title = Some(REMOVAL_NOT_PUT_BACK);
                            return Err(not_put_back_sentence(&name, missing.as_deref()));
                        }
                        StepRemoval::Removed {
                            left_behind: Some(why),
                        } => {
                            eprintln!("the removed step's SQL file was left behind: {why}");
                            self.notifications.raise(
                                Notification::new(
                                    NotificationId::new("remove-step-file"),
                                    Severity::Warning,
                                    SQL_FILE_LEFT_BEHIND,
                                )
                                .body(format!(
                                    "{name} is out of the Protocol, but its SQL file could not be deleted. {why}"
                                )),
                            );
                        }
                        StepRemoval::Removed { left_behind: None } | StepRemoval::Gone => {}
                    }
                    self.charts.doc.mark_removal_recorded(&name);
                }
            }
        }
        Ok(recorded)
    }

    /// **Record the applied grid view through arc as generated steps**: the
    /// condition as `filter-rows`, then the order as `sort-rows` on the
    /// condition's table, each named by its effect
    /// ([`crate::generated::step_name_for`]) with a name no step of the folder
    /// and no kept statement holds. Answers the names recorded, in order.
    ///
    /// `--on` is the table the node in view makes, which for a data file is
    /// the load's table, never the step's own name. A part already recorded is
    /// not recorded again: after a Save that recorded the condition and not
    /// the order, this records only the order, on the condition's step.
    ///
    /// Each part is marked recorded as arc takes it, so a refusal of the second
    /// leaves the first recorded, as it is in the folder. A view recorded whole
    /// leaves the grid's row ([`ChartDoc::mark_grid_order_recorded`]).
    ///
    /// # Errors
    ///
    /// arc's words for the first part it refused. The part after it is not
    /// tried.
    fn record_view(
        &mut self,
        runner: &crate::run::Runner,
        source: &crate::one_step::OneStepProtocol,
    ) -> Result<Vec<String>, String> {
        use crate::generated::{generated_protocol_in, step_name_for, KnownOperation};
        let manifest_path = crate::one_step::OneStepProtocol::manifest_path_in(&source.dir);
        let manifest_text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        let manifest = brightfield_protocol::parse_manifest_str(&manifest_text)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        // A kept statement's name was fixed when it was kept, and it may be
        // recorded after this view, so the view's steps do not take it.
        let mut taken: std::collections::BTreeSet<String> = manifest
            .steps
            .iter()
            .map(|s| s.name.clone())
            .chain(self.charts.doc.typed_steps().iter().map(|s| s.name.clone()))
            .collect();
        let root = generated_protocol_in(&manifest_text, &source.dir)
            .ok()
            .flatten()
            .map_or_else(|| source.name.clone(), |g| g.root_table);
        let in_view = self
            .charts
            .doc
            .operation_table()
            .map_or_else(|| root.clone(), str::to_owned);
        let mut recorded = Vec::new();

        if let Some(condition) = self
            .charts
            .doc
            .grid_condition_unrecorded()
            .map(str::to_owned)
        {
            let columns = self.view_columns(KnownOperation::FilterRows, &condition);
            let name = step_name_for(KnownOperation::FilterRows, &root, &columns, &taken);
            record_one(
                runner,
                &source.dir,
                KnownOperation::FilterRows,
                &in_view,
                &name,
                &condition,
            )?;
            taken.insert(name.clone());
            self.charts.doc.mark_grid_condition_recorded(name.clone());
            recorded.push(name);
        }
        if let Some(order) = self.charts.doc.grid_view().order.clone() {
            let on = self
                .charts
                .doc
                .grid_condition_held()
                .map_or_else(|| in_view.clone(), str::to_owned);
            let columns = self.view_columns(KnownOperation::SortRows, &order);
            let name = step_name_for(KnownOperation::SortRows, &root, &columns, &taken);
            record_one(
                runner,
                &source.dir,
                KnownOperation::SortRows,
                &on,
                &name,
                &order,
            )?;
            self.charts.doc.mark_grid_order_recorded();
            recorded.push(name);
        }
        // The view is recorded whole, so the grid goes on to the last step it was recorded as.
        if self.charts.doc.grid_condition_held().is_none() {
            self.view_recorded_as = recorded.last().cloned();
        }
        Ok(recorded)
    }

    /// The columns a view's condition or order names, as DuckDB parses it;
    /// none when there is no session to ask or it will not parse, which
    /// names the step by its effect alone.
    fn view_columns(
        &mut self,
        operation: crate::generated::KnownOperation,
        text: &str,
    ) -> Vec<String> {
        use crate::generated::KnownOperation;
        let Some(coordinator) = self.charts.doc.live_coordinator() else {
            return Vec::new();
        };
        let session = coordinator.session();
        match operation {
            KnownOperation::FilterRows => session.condition_columns(text),
            KnownOperation::SortRows => session.order_columns(text),
        }
        .unwrap_or_default()
    }

    /// **The preview the grid should show this frame**: the canvas holds the
    /// grid of a node that is the table a generated step makes, so the grid
    /// previews that step through its chain from the data file. `None`
    /// otherwise.
    fn preview_request(&self) -> Option<crate::data_grid::PreviewRequest> {
        use crate::generated::{KnownOperation, StepEffect};
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = self.canvas_holds()
        else {
            return None;
        };
        let model = &self.protocol.doc.model;
        let generated = model.generated()?;
        // The graph spells a table as DuckDB resolves it, case folded, while
        // the step keeps the case it was named with.
        let label = model.label_of(node)?.to_lowercase();
        let step = generated
            .steps
            .iter()
            .find(|s| s.name.to_lowercase() == label)?;
        if !model.is_typed(&step.name) {
            if let Some(source) = model.source() {
                let confined = self.restricted.is_some() || self.held_untrusted().is_some();
                let keep = self.moved_rows().map(|(path, _)| path);
                if self.table_sessions.has_run_table(
                    &source.dir,
                    &step.name,
                    confined,
                    self.run_in_progress(),
                    keep,
                ) {
                    return None;
                }
            }
        }
        // The steps the step reads, and theirs, back to the load, in the
        // order the manifest makes them.
        let chain = self.chain_over_model_tables(
            &generated.root_table,
            &generated.steps,
            crate::generated::preview_chain(generated, &step.name)?,
        );
        let fields = match &step.effect {
            StepEffect::Operation(KnownOperation::FilterRows) => {
                [step.argument.clone(), String::new()]
            }
            StepEffect::Operation(KnownOperation::SortRows) => {
                [String::new(), step.argument.clone()]
            }
            // Another operation's step shows no field: the foot row writes a
            // condition or an order, and this step is neither.
            StepEffect::Sql | StepEffect::Generated(_) => [String::new(), String::new()],
        };
        Some(crate::data_grid::PreviewRequest {
            step: step.name.clone(),
            data: generated.data.clone(),
            root_table: generated.root_table.clone(),
            chain,
            fields,
            ran: model.step_ran(&step.name),
            recorded: !model.is_typed(&step.name),
            run_key: self.run_binding.map(str::to_owned),
            shown: self.charts.doc.column_facts().shown().clone(),
        })
    }

    /// **Take on the Protocol the folder holds now**, after a Save or a Run
    /// recorded the applied view whole or a kept statement.
    ///
    /// The manifest is read back as written, so the Steps sheet lists the
    /// steps arc appended, and the statements still kept (a refusal stopped
    /// the Save before them) are laid out after them, not recorded. The
    /// document keeps the data file it came from as its source, so Save and
    /// Run go on writing the load and running the folder, and the charts stay
    /// on the load's table. The ledger rail takes the default a Protocol of
    /// several steps opens with, and the newest step arc recorded is selected.
    ///
    /// A grid view recorded whole leaves its last step's table in the grid, as
    /// opening the Protocol again puts it there
    /// ([`Self::front_the_last_recorded_step`]): the rows the view showed stay
    /// on screen, now the step's, rather than the grid going back to the whole
    /// table.
    fn adopt_saved_protocol(&mut self) {
        self.step_sql_read = None;
        let view_recorded_as = self.view_recorded_as.take();
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            return;
        };
        // Through the call opening the folder makes, so what the window shows
        // after a Save is what reopening the folder would show, with what is
        // still kept after it
        // (`a_refusal_leaves_what_was_recorded_and_lays_out_the_rest_unrecorded`
        // in `tests/typed_sql_save.rs`).
        let typed = self.charts.doc.typed_steps();
        match source.inputs_with_typed(typed) {
            Ok(inputs) => {
                let newest = inputs
                    .generated
                    .as_ref()
                    .and_then(|g| {
                        g.steps
                            .iter()
                            .rev()
                            .find(|step| !typed.iter().any(|t| t.name == step.name))
                    })
                    .map(|step| step.name.clone());
                self.protocol.doc.open(inputs);
                self.bump_step_values_revision();
                self.hold_moved_node(false);
                if let Some(newest) = &newest {
                    self.protocol.doc.model.select_step_table(newest);
                }
                // Only when the view's step is the newest: a statement kept after the view
                // is the last thing made, and the spine selects its step.
                if let Some(node) = view_recorded_as
                    .filter(|step| newest.as_ref() == Some(step))
                    .and_then(|step| self.protocol.doc.model.node_of_step_table(&step).cloned())
                {
                    self.canvas_holds = CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    };
                }
                self.apply_rail_defaults();
                self.say_folder_refused();
                self.say_reading_refused();
                self.say_refused(Ask::Not);
                self.wire_chart_columns();
            }
            Err(e) => eprintln!("the saved Protocol could not be taken on: {e}"),
        }
    }

    /// The chart half of [`Self::save_protocol`]: write the edits held since
    /// the last Save into the chart file beside `source`'s Protocol, and say
    /// why when they cannot be written.
    ///
    /// The banner is keyed, so a second failed Save replaces the first
    /// failure's words rather than stacking beside them, and a Save that
    /// writes the chart takes it down.
    fn save_chart_beside_protocol(&mut self, source: &crate::one_step::OneStepProtocol) {
        // A saved chart read from its own file is saved into that file.
        if self.save_the_saved_chart().is_some() {
            return;
        }
        // The chart document holds a node the window moved to or a draft,
        // whose chart would be written as the chart of the table the Protocol
        // opened as: a draft is written to its own file after the Protocol.
        if self.holds_a_moved_node() || self.charts.draft.is_some() {
            return;
        }
        let saved = self
            .charts
            .doc
            .save_chart_at(&source.chart_file(), self.history.as_ref());
        let _ = self.say_chart_saved(saved);
    }

    /// What a chart Save came to, said: the chart banner for a chart that was
    /// not written, and the history banner for a version that was not
    /// recorded. Each banner is keyed, so a second failed Save replaces the
    /// first failure's words rather than stacking beside them, and a Save that
    /// writes the chart takes it down. Answers whether the chart was written,
    /// with the reason when it was not.
    fn say_chart_saved(
        &mut self,
        saved: Result<Option<brightfield_protocol::NotRecorded>, crate::app::ChartSaveError>,
    ) -> Result<(), String> {
        let banner = NotificationId::new("save-chart");
        let history_banner = NotificationId::new("save-history");
        // A Save may have recorded a version; the panel reads the store again.
        self.charts.doc.versions_mut().invalidate();
        match saved {
            Ok(not_recorded) => {
                self.notifications.dismiss(banner);
                // The chart was written either way; the history is the part
                // that can fail, and it says so rather than staying quiet. A
                // Save that recorded takes a failed one's banner down.
                match not_recorded {
                    None => {
                        self.notifications.dismiss(history_banner);
                    }
                    Some(why) => {
                        eprintln!("no version of the chart was recorded: {why}");
                        self.notifications.raise(
                            Notification::new(
                                history_banner,
                                Severity::Warning,
                                "No version of this chart was recorded",
                            )
                            .body(format!("The chart was saved. {why}")),
                        );
                    }
                }
                Ok(())
            }
            Err(e) => {
                eprintln!("could not save the chart: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not save this chart")
                        .body(e.to_string()),
                );
                Err(e.to_string())
            }
        }
    }

    /// **Save the Protocol panel open from its tile, to its own file**:
    /// `None` when no tile is open, so [`Self::save_protocol`] goes on to the
    /// Protocol Brightfield writes.
    ///
    /// The edits held since the tile opened are placed into the panel file's
    /// text and written through [`ChartDoc::save_chart_at`], which takes out
    /// the snapshot's table entries the tile was drawn with; a version is
    /// recorded as for Brightfield's own chart file.
    fn save_panel_tile(&mut self, ctx: &egui::Context) -> Option<Result<PathBuf, String>> {
        let file = self.open_tile_path()?;
        let saved = self.charts.doc.save_chart_at(&file, self.history.as_ref());
        let said = self.say_chart_saved(saved).map(|()| {
            let name = file.file_name().map_or_else(
                || file.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.toasts
                .push(Toast::new(Severity::Success, format!("Saved {name}")));
            file
        });
        ctx.request_repaint();
        Some(said)
    }

    /// The plot whose part of the page is drawn under window point `at`, read
    /// as the canvas's own gestures read the pointer ([`crate::app::page_offset`]):
    /// `None` over the header bands, the gutter and the band below the panes,
    /// which the page reaches and no pane drew.
    fn plot_under(&self, at: egui::Pos2) -> Option<usize> {
        let doc = &self.charts.doc;
        let page = doc.raster_rect?;
        let by = doc.page_offset_at(page, None, Some(at))?;
        let moved = page.translate(by);
        if !moved.expand(0.5).contains(at) {
            return None;
        }
        let local = at - moved.min;
        crate::chart_item::plot_at(
            &doc.composed.plots,
            kurbo::Point::new(f64::from(local.x), f64::from(local.y)),
        )
    }

    /// **The plot a picture verb is about**: the one under the pointer, as it
    /// stood before any overlay opened ([`Self::hovered_plot`]), or, with the
    /// pointer off the plots, the one the keyboard's navigation verbs address —
    /// the first, until a gesture moves them to another.
    fn picture_plot(&self) -> usize {
        self.hovered_plot
            .unwrap_or_else(|| self.charts.doc.nav_plot())
    }

    /// Where an exported picture is offered and under what name: a panel open
    /// from its tile goes to its Protocol's `exports/` under the panel's name, as
    /// `brightfield export png` writes it; a data file's Protocol to its
    /// `exports/` under the chart's title; a chart spec beside the spec under its
    /// name. A chart with no file behind it offers its title and no folder.
    fn picture_destination(&self, plot: usize) -> (Option<PathBuf>, String) {
        let composed = &self.charts.doc.composed;
        let title = composed.title.clone().unwrap_or_default();
        let stem_of = |path: &Path| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (dir, base) = if let Some(file) = self.open_tile_path() {
            let protocol = file.parent().and_then(Path::parent).map(Path::to_path_buf);
            (
                protocol.map(|d| crate::chart_picture::exports_dir(&d)),
                stem_of(&file),
            )
        } else if let Some(source) = self.protocol.doc.model.source() {
            (Some(crate::chart_picture::exports_dir(&source.dir)), title)
        } else if let Some(spec) = self.charts.doc.spec_path.as_deref() {
            (spec.parent().map(Path::to_path_buf), stem_of(spec))
        } else {
            (None, title)
        };
        let stem = crate::chart_picture::file_stem(&base, plot, composed.plots.len());
        (dir, stem)
    }

    /// Copy the chart under the pointer to the clipboard as a picture, or draw
    /// it for the save dialog, as `longname` asks. A window with no chart says
    /// so rather than doing nothing.
    fn chart_picture(&mut self, ctx: &egui::Context, longname: &str) {
        let plot = self.picture_plot();
        let drawn = crate::chart_picture::render_plot(
            &self.charts.doc.composed,
            plot,
            crate::chart_picture::PICTURE_SCALE,
        );
        let image = match drawn {
            Ok(image) => image,
            Err(why) => {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    format!("The chart could not be drawn as a picture: {why}"),
                ));
                ctx.request_repaint();
                return;
            }
        };
        if longname == COPY_CHART_PICTURE {
            ctx.copy_image(crate::chart_picture::clipboard_image(&image));
            self.toasts.push(Toast::new(
                Severity::Success,
                "Copied the chart as a picture",
            ));
        } else {
            let (dir, stem) = self.picture_destination(plot);
            if let Some(into) = self.exports_dir.clone() {
                self.save_picture(ctx, &image, &into.join(format!("{stem}.png")));
            } else {
                self.picture_to_save = Some(PictureToSave { image, dir, stem });
            }
        }
        ctx.request_repaint();
    }

    /// Save the focused table's whole output from the last run's database as
    /// Excel or CSV, raising the save panel in the Protocol's `exports/`
    /// folder (or writing straight into [`Self::exports_dir`] in headless
    /// tests). Refuses with the verb's declared sentence when no table is in
    /// focus, the node has not run, or an Excel export exceeds the sheet limit.
    fn save_node_rows(
        &mut self,
        ctx: &egui::Context,
        longname: &str,
        format: crate::export::DataFormat,
    ) {
        let focus = self.node_in_focus();
        let Some(table_node) = focus.as_ref().and_then(|f| f.table()).cloned() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    longname,
                    brightfield_keys::Need::Selected(brightfield_keys::Selected::NodeRows),
                ),
            ));
            ctx.request_repaint();
            return;
        };
        // Exporting runs `COPY (SELECT * FROM <table>)` in DuckDB (and may
        // load the `excel` extension), so an untrusted or restricted Protocol
        // is refused before touching its database.
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    longname,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted),
                ),
            ));
            ctx.request_repaint();
            return;
        }
        let target = self
            .held_protocol_dir()
            .filter(|_| self.protocol.doc.model.node_has_run(&table_node))
            .and_then(|dir| {
                let manifest = arc::spec::Manifest::load(&dir).ok()?;
                let db = crate::node_rows::run_database(&dir, &manifest)?;
                Some((dir, db))
            });
        let Some((dir, db)) = target else {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    longname,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::NodeRun),
                ),
            ));
            ctx.request_repaint();
            return;
        };
        let table = self.protocol.doc.model.node_label(&table_node).to_string();
        if format == crate::export::DataFormat::Xlsx {
            if let Some(rows) = self
                .protocol
                .doc
                .model
                .node_row_count(&table_node)
                .filter(|&rows| !crate::export::fits_a_sheet(rows))
            {
                self.toasts.push(Toast::new(
                    Severity::Info,
                    format!(
                        "{table} has {rows} rows, more than an Excel sheet holds; save it as CSV."
                    ),
                ));
                ctx.request_repaint();
                return;
            }
        }
        let file_name = rows_file_name(&table, format);
        if let Some(into) = self.exports_dir.clone() {
            self.save_rows(ctx, &db, &table, format, &into.join(&file_name));
        } else {
            self.rows_to_save = Some(RowsToSave {
                db,
                table,
                format,
                dir: Some(crate::chart_picture::exports_dir(&dir)),
                file_name,
            });
        }
        ctx.request_repaint();
    }

    /// Write `table` from `db` to `path` in `format` and say where it went, or
    /// why not.
    fn save_rows(
        &mut self,
        ctx: &egui::Context,
        db: &Path,
        table: &str,
        format: crate::export::DataFormat,
        path: &Path,
    ) {
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written = crate::export::export_table(db, table, format, path);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.toasts.push(match written {
            Ok(_) => Toast::new(Severity::Success, format!("Saved {name}")),
            Err(e) => Toast::new(Severity::Error, format!("Could not save {name}: {e}")),
        });
        ctx.request_repaint();
    }

    /// Open the Share menu below the title band's Share button. On the front
    /// door there is no Protocol to share, and it says so. Another overlay up
    /// keeps the modal slot; the menu opens once it is gone. Answers whether
    /// the menu is open.
    fn open_share_menu(&mut self, ctx: &egui::Context) -> bool {
        if self.front_door_is_live() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    crate::share_menu::SHARE,
                    brightfield_keys::Need::Selected(brightfield_keys::Selected::Protocol),
                ),
            ));
            ctx.request_repaint();
            return false;
        }
        if self.overlay.is_none() {
            self.overlay = Some(Overlay::ShareMenu(crate::share_menu::ShareMenu::default()));
        }
        ctx.request_repaint();
        matches!(self.overlay, Some(Overlay::ShareMenu(_)))
    }

    /// Draw the open Share menu below the Share button and read its keys: the
    /// arrows walk its rows, Enter takes the row under the cursor, and Escape
    /// or a press outside it closes it. Each row is read through
    /// [`crate::ribbon::ribbon_views`], as the ribbon reads its commands, so a
    /// row that cannot act is greyed with its sentence. Answers the verb taken.
    fn share_menu_ui(
        &mut self,
        ctx: &egui::Context,
        menu: &mut crate::share_menu::ShareMenu,
    ) -> meridian_egui::PopoverResponse<Option<&'static str>> {
        use crate::share_menu::{groups, menu_label, sections, ShareSection};
        let mut situation = self.situation();
        // On the panel grid no tile is open and there is no chart to draw, but
        // the picture is what the grid is there to hand over: its rows stay,
        // greyed with the sentence that says how to reach one.
        if self.tiles.as_ref().is_some_and(|t| t.selected().is_none()) {
            situation.instead.push((
                brightfield_keys::Need::Selected(brightfield_keys::Selected::Chart),
                crate::share_menu::OPEN_A_TILE.to_owned(),
            ));
        }
        let shown_sections = sections(&situation);
        let views = crate::ribbon::ribbon_views(
            &groups(&shown_sections),
            &situation,
            self.dispatch_context(),
            brightfield_keys::KeyPlatform::host(),
        );
        // Each section's quiet heading names what it shares.
        let headings: Vec<String> = shown_sections
            .iter()
            .map(|section| match section {
                ShareSection::Picture => self
                    .charts
                    .doc
                    .composed
                    .title
                    .clone()
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Chart".to_owned()),
                ShareSection::Rows => self
                    .node_in_focus()
                    .and_then(|focus| {
                        focus
                            .table()
                            .map(|node| self.protocol.doc.model.node_label(node).to_owned())
                    })
                    .unwrap_or_else(|| "Table".to_owned()),
                ShareSection::Protocol => self
                    .held_protocol_dir()
                    .map_or_else(|| self.title(), |dir| display_name(&dir)),
            })
            .collect();
        let count: usize = views.iter().map(Vec::len).sum();
        let (down, up, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        if down {
            menu.step(false, count);
        }
        if up {
            menu.step(true, count);
        }
        let cursor = menu.cursor;
        // The cursor row's sentence shows once the keys have walked to it, so
        // a menu that opens on a greyed row is not covered by its reason.
        let walked = menu.walked;
        let anchor = self.share_rect.or(self.run_rect).unwrap_or_else(|| {
            let screen = ctx.content_rect();
            egui::Rect::from_min_size(
                egui::pos2(screen.right() - 1.0, screen.top()),
                egui::vec2(1.0, 1.0),
            )
        });
        let sem = semantic(self.mode.is_dark());
        let mut drawn = Vec::with_capacity(count);
        let mut reason: Option<(egui::Rect, String, Option<String>)> = None;
        let shown = meridian_egui::Popover::show_menu(
            ctx,
            "bf-share-menu",
            anchor,
            meridian_egui::Anchor::Below,
            |ui| {
                let mut picked = None;
                let mut at = 0;
                for (index, (heading, rows)) in headings.iter().zip(&views).enumerate() {
                    if index > 0 {
                        meridian_egui::menu_separator(ui);
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(spacing::SPACE_4);
                        ui.label(
                            egui::RichText::new(heading)
                                .font(crate::protocol::caption_font())
                                .color(chrome::colour(sem.text.muted)),
                        );
                    });
                    for view in rows {
                        let label = menu_label(view.longname, &view.label);
                        let mut item = meridian_egui::MenuItem::new(&label).cursor(cursor == at);
                        if let Some(key) = view.keycap.as_deref() {
                            item = item.keystroke(key);
                        }
                        if let Some(sentence) = view.unavailable.as_deref() {
                            item = item.unavailable(sentence);
                        }
                        let response = meridian_egui::menu_item(ui, item);
                        drawn.push((view.longname, response.response.rect));
                        let available = view.unavailable.is_none();
                        if response.clicked || (enter && cursor == at && available) {
                            picked = Some(view.longname);
                        }
                        if let Some(sentence) = view.unavailable.as_ref() {
                            let pointed = response.pointed_unavailable;
                            if pointed.is_some() || (walked && cursor == at && reason.is_none()) {
                                reason = Some((
                                    pointed.unwrap_or(response.response.rect),
                                    sentence.clone(),
                                    view.keycap.clone(),
                                ));
                            }
                        }
                        at += 1;
                    }
                }
                picked
            },
        );
        if let Some((anchor, sentence, key)) = reason {
            let _ = meridian_egui::Popover::show_reason(
                ctx,
                "bf-share-menu-reason",
                anchor,
                &sentence,
                key.as_deref(),
            );
        }
        self.share_menu_drawn = drawn;
        shown
    }

    /// Open the Save a copy to share dialog over the open Protocol folder.
    fn open_share_dialog(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    SHARE_PROTOCOL,
                    brightfield_keys::Need::Selected(brightfield_keys::Selected::Protocol),
                ),
            ));
            ctx.request_repaint();
            return;
        }
        if self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        let Some(dir) = self.held_protocol_dir() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Open a Protocol folder to share it.",
            ));
            ctx.request_repaint();
            return;
        };
        let plan = match crate::share_protocol::plan(&dir) {
            Ok(plan) => plan,
            Err(err) => {
                self.toasts.push(Toast::new(
                    Severity::Warning,
                    format!("Could not prepare Protocol to share: {err}"),
                ));
                ctx.request_repaint();
                return;
            }
        };
        let run_state = self.share_run_state(&dir);
        self.overlay = Some(Overlay::ShareProtocol(Box::new(
            crate::share_dialog::ShareDialogState {
                dir,
                plan,
                run_state,
                bring_in_error: None,
            },
        )));
        ctx.request_repaint();
    }

    /// Re-read the open Share dialog's plan and run state after `bring_in` or
    /// after a Protocol run lands in `dir`.
    fn refresh_share_dialog(&mut self, dir: &Path) {
        let same_dir = matches!(
            self.overlay.as_ref(),
            Some(Overlay::ShareProtocol(state)) if state.dir == dir
        );
        if !same_dir {
            return;
        }
        let run_state = self.share_run_state(dir);
        let refreshed_plan = crate::share_protocol::plan(dir);
        if let Some(Overlay::ShareProtocol(state)) = self.overlay.as_mut() {
            state.run_state = run_state;
            match refreshed_plan {
                Ok(plan) => state.plan = plan,
                Err(err) => state.bring_in_error = Some(err),
            }
        }
    }

    /// Bring small outside files into the Protocol folder and start a fresh run
    /// so the Protocol and its archive read the same relative sources.
    fn bring_in_for_share(&mut self, ctx: &egui::Context, dir: &Path, files: &[PathBuf]) {
        if self.run_is_refused(ctx) {
            return;
        }
        match crate::share_protocol::bring_in(dir, files) {
            Ok(_) => {
                if let Ok(sources) = crate::own_files::read_sources(dir) {
                    if let Some(own) = self.own_protocol.as_mut().filter(|o| o.dir == dir) {
                        own.sources = sources.clone();
                    }
                    if let Some(model) = self.model.as_mut().filter(|m| m.doc.protocol.dir == dir) {
                        model.doc.protocol.sources = sources;
                    }
                }
                if let Some(Overlay::ShareProtocol(state)) = self.overlay.as_mut() {
                    state.bring_in_error = None;
                }
                let _ = self.run_protocol(ctx);
                self.refresh_share_dialog(dir);
            }
            Err(err) => {
                if let Some(Overlay::ShareProtocol(state)) = self.overlay.as_mut() {
                    state.bring_in_error = Some(err);
                }
                self.refresh_share_dialog(dir);
            }
        }
        ctx.request_repaint();
    }

    /// Write the Protocol archive for `dir` to `path` and toast the outcome.
    fn save_protocol_archive(&mut self, ctx: &egui::Context, dir: &Path, path: &Path) {
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written = crate::share_protocol::write_archive(dir, path);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.toasts.push(match written {
            Ok(_) => Toast::new(Severity::Success, format!("Saved {name}")),
            Err(e) => Toast::new(Severity::Error, format!("Could not save {name}: {e}")),
        });
        ctx.request_repaint();
    }

    /// Current run freshness of `dir` for the Share dialog: non-current if any
    /// unsaved work or refusal stands in the window, or if the newest finished
    /// whole run on disk no longer matches the manifest or any SQL step file.
    fn share_run_state(&self, dir: &Path) -> RunState {
        if !self.refused.is_empty() {
            return RunState::Failed;
        }
        if !self.charts.doc.pending_in_order().is_empty()
            || !self.charts.doc.typed_steps().is_empty()
            || self.protocol.doc.model.has_stale_edits()
        {
            return RunState::StaleOwnEdit;
        }
        protocol_run_state_on_disk(dir)
    }

    /// Write an exported picture to `path` and say where it went, or why not.
    fn save_picture(&mut self, ctx: &egui::Context, image: &image::RgbaImage, path: &Path) {
        // A picture bound for a folder inside a Protocol's folder that has gone, the default
        // `exports` beside the Protocol, would make that folder again; it is refused with the
        // banner that says the folder is gone.
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|e| e.to_string())
            .and_then(|()| image.save(path).map_err(|e| e.to_string()));
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if written.is_ok() {
            self.telemetry
                .record(crate::telemetry::events::UsageEvent::ChartExported);
        }
        self.toasts.push(match written {
            Ok(()) => Toast::new(Severity::Success, format!("Exported {name}")),
            Err(e) => Toast::new(Severity::Error, format!("Could not export {name}: {e}")),
        });
        ctx.request_repaint();
    }

    /// Where the canvas's pane header drew its linked first crumb, the way back
    /// to every panel tile or to the model, on the last frame that drew one — a
    /// test hook.
    #[must_use]
    pub fn crumb_link_rect(&self) -> Option<egui::Rect> {
        self.crumb_link_rect
    }

    /// **Esc goes back from a panel open from its tile to every tile**, as the
    /// next rung of the Esc ladder: an overlay, a field holding the keyboard,
    /// the shelf and a selection each take the key first.
    fn tile_back_key(&mut self, ctx: &egui::Context) {
        let in_grid = self.model_behind_grid();
        let open = in_grid
            || self
                .tiles
                .as_ref()
                .is_some_and(|tiles| tiles.selected().is_some());
        // A widget that held the keyboard at the end of the last frame takes
        // this Esc as its way out: egui lets go of the focused widget on a
        // bare Esc as the frame begins, so the focus asked about below has
        // already gone by the time this runs.
        if !open
            || self.keyboard_held
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.shelf_holds_keys()
            || self.charts.doc.selection_active()
        {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if in_grid {
                self.back_to_model();
            } else {
                self.back_to_panel_tiles_with(Some(ctx));
            }
            ctx.request_repaint();
        }
    }

    /// The open tile's panel file, relative to its Protocol, when one is open.
    fn open_tile_file(&self) -> Option<PathBuf> {
        let tiles = self.tiles.as_ref()?;
        let panels = tiles.panels()?;
        Some(panels.tiles.get(tiles.selected()?)?.file.clone())
    }

    /// What the title band's name offers on hover: where the document came
    /// from. A panel open from its tile names its file; a chart composed from
    /// a spec file names that file, without its folder, so a picture of the
    /// window does not depend on the machine that drew it.
    #[must_use]
    pub fn document_source_about(&self) -> Option<String> {
        self.open_tile_file()
            .map(|file| crate::panel_tiles::panel_about(&file))
            .or_else(|| {
                self.charts
                    .doc
                    .spec_path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
    }

    /// The panel file of the tile open as the chart document, when one is.
    fn open_tile_path(&self) -> Option<PathBuf> {
        let tiles = self.tiles.as_ref()?;
        let panels = tiles.panels()?;
        Some(panels.dir.join(&panels.tiles.get(tiles.selected()?)?.file))
    }

    /// The window's hold on an arc Protocol's own panels, when it opened one —
    /// a test hook, and what the canvas draws while no tile is open.
    #[must_use]
    pub fn panel_tiles(&self) -> Option<&PanelTiles> {
        self.tiles.as_ref()
    }

    /// Whether the open Protocol's panel tiles are reloading on a worker thread.
    #[must_use]
    pub fn panel_tiles_reloading(&self) -> bool {
        self.tiles.as_ref().is_some_and(PanelTiles::reloading)
    }

    /// **Open the tile at `index` as the chart document, beside its grid**:
    /// its panel as a live dashboard over the snapshot the tiles were drawn
    /// from, so it answers a brush, a click and an axis edit as any chart
    /// does, and Save writes the panel's own file. A tile that holds problems
    /// has no chart to open.
    ///
    /// The canvas draws it as the pane group a data file's dashboard gets: the
    /// panel in the hero pane and the Data pane beside it. The grid lists the
    /// rows of the panel's first mark, the first table the panel's marks read,
    /// so a filter typed in the grid is checked against a table the charts
    /// read and reaches them through the panel's crossfilter selections.
    ///
    /// Callable whether or not a tile is open, and after the tiles reload: it
    /// reads only the tiles the window holds now.
    ///
    /// Answers whether the tile opened. A panel that will not load live says
    /// why in a banner, and the tiles stay.
    pub fn open_panel_with_grid(&mut self, index: usize) -> bool {
        let opened = {
            let Some(panels) = self.tiles.as_ref().and_then(PanelTiles::panels) else {
                return false;
            };
            let Some(tile) = panels.tiles.get(index).filter(|t| t.outcome.is_ok()) else {
                return false;
            };
            let file = panels.dir.join(&tile.file);
            let file = std::path::absolute(&file).unwrap_or(file);
            let tables = crate::protocol_panels::protocol_tables(&tile.source);
            panels
                .live_tile(index)
                .map(|(live, composed)| (file, tables, live, composed))
        };
        let banner = NotificationId::new("open-panel");
        match opened {
            Ok((file, tables, live, composed)) => {
                self.notifications.dismiss(banner);
                self.open_chart(composed);
                self.charts.doc.attach_live(live);
                self.charts.doc.spec_path = Some(file);
                self.charts.doc.protocol_tables = tables;
                self.charts.doc.wire_watch();
                // The hero-and-grid pane group, as `adopt_boot` sets it for a
                // data file's dashboard. A panel is one picture with no column
                // of tiles beside it, so the column holds none.
                self.charts.doc.set_stacked_tiles(Some(0));
                if let Some(tiles) = self.tiles.as_mut() {
                    tiles.select(Some(index));
                }
                // Opening a tile directly cancels any pending shipped-start
                // landing so returning to all panels does not re-open panel 0.
                self.landing_reload = None;
                self.documents_changed_within();
                true
            }
            Err(e) => {
                eprintln!("could not open the panel: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not open this panel").body(e),
                );
                false
            }
        }
    }

    /// **Go back from a tile open as the chart to every tile**, starting a
    /// background reload from the Protocol's newest run so a panel saved
    /// meanwhile shows as saved without freezing the window. Held while the
    /// open panel has edits no file holds, with a banner saying so: going back
    /// would drop them unsaid.
    pub fn back_to_panel_tiles(&mut self) -> bool {
        self.back_to_panel_tiles_with(None)
    }

    fn back_to_panel_tiles_with(&mut self, ctx: Option<&egui::Context>) -> bool {
        if self.tiles.as_ref().and_then(PanelTiles::selected).is_none() {
            return false;
        }
        let banner = NotificationId::new("panel-unsaved");
        if self.charts.doc.has_unsaved_work() {
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, "This panel has unsaved edits")
                    .body("Save the panel, or undo its edits, before going back to every panel."),
            );
            return false;
        }
        self.notifications.dismiss(banner);
        // The open panel's session reads the snapshot; it goes before the
        // snapshot is made again.
        self.open_chart(Composed::empty());
        self.landing_reload = None;
        let mode = self.mode;
        if let Some(tiles) = self.tiles.as_mut() {
            tiles.select(None);
            let wake = ctx.cloned();
            tiles.begin_reload(mode, move || {
                if let Some(ctx) = wake.as_ref() {
                    ctx.request_repaint();
                }
            });
        }
        self.documents_changed_within();
        true
    }

    /// Poll a background panel-tile reload and start one when the Protocol's
    /// newest run or panel files have moved, looked at on
    /// [`crate::panel_tiles::RUN_CHECK_EVERY`]'s cadence. Not while a tile is
    /// open as the chart: its session reads the snapshot a reload would
    /// replace, so the reload waits for the way back. Not while this window's
    /// own run of the Protocol is going either: a reload opens the database
    /// the run is writing, and a lock it holds between two of the run's steps
    /// fails the next one. `poll_run` starts the reload when the run lands.
    fn poll_panel_tiles(&mut self, ctx: &egui::Context) {
        if self.run_in_progress() {
            return;
        }
        // While a tile is open nothing is checked, so nothing is scheduled.
        let Some(tiles) = self.tiles.as_mut().filter(|t| t.selected().is_none()) else {
            return;
        };
        let mode = self.mode;
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        if let Some(rails_moved) = tiles.poll_reload(wake.clone()) {
            // The rails are read again when `PanelTiles::poll_reload` says what
            // they read may have moved
            // (`panels_added_to_a_protocol_without_any_open_as_tiles`), and
            // not on every reload, since reading them resets the rail's
            // cursor and what it expanded.
            if rails_moved {
                self.refresh_agent_protocol();
            }
            if let Some(landing) = self.landing_reload.take() {
                if self.tiles.as_ref().is_some_and(|t| t.dir() == landing.dir) {
                    self.finish_shipped_landing(ctx, landing);
                }
            }
            ctx.request_repaint();
            return;
        }
        if tiles.reloading() {
            // The worker wakes the window immediately via its `Wake` guard when
            // it finishes or panics; keep only the slow fallback cadence for
            // callers without a context.
            ctx.request_repaint_after(crate::panel_tiles::RUN_CHECK_EVERY);
            return;
        }
        ctx.request_repaint_after(crate::panel_tiles::RUN_CHECK_EVERY);
        if tiles.reload_due() {
            tiles.begin_reload(mode, wake);
            ctx.request_repaint();
        }
    }

    /// Read the panel tiles' Protocol into the rails again, after a reload or
    /// a run: its steps and their newest run, as [`agent_protocol_inputs`]
    /// reads them on the way in. Preserves the settled console log when the
    /// refreshed model still reads the same run id, so a later reload (such as
    /// one retried after opening a tile cancelled a post-run reload) does not
    /// wipe the log (`cancelling_a_post_run_reload_by_opening_a_tile_preserves_the_run_log_on_back`).
    fn refresh_agent_protocol(&mut self) {
        let Some(dir) = self.tiles.as_ref().map(|t| t.dir().to_path_buf()) else {
            return;
        };
        let previous_run_id = self.protocol.doc.model.run().map(|r| r.run_id.clone());
        let previous_step_lines = self.protocol.doc.model.step_lines().to_vec();
        let previous_log = self.protocol.doc.model.run_log().map(str::to_owned);
        let previous_unrecorded = self.protocol.doc.model.last_run_unrecorded();
        self.protocol.doc.open(agent_protocol_inputs(&dir));
        self.say_reading_refused();
        let same_run =
            self.protocol.doc.model.run().map(|r| r.run_id.as_str()) == previous_run_id.as_deref();
        if same_run {
            if let Some(log) = previous_log {
                for line in previous_step_lines {
                    self.protocol.doc.model.push_step_line(line);
                }
                if previous_unrecorded {
                    self.protocol.doc.model.set_unrecorded_run_log(log);
                } else {
                    self.protocol.doc.model.set_run_log(log);
                }
            }
        }
        self.bump_step_values_revision();
    }

    /// [`Self::run_protocol`] over a trusted Protocol opened through arc's
    /// reading with no table held: `arc run` on its folder as written, since
    /// Brightfield has no data-file source or pending steps to write first.
    /// The landed run reloads the Protocol through arc's reading.
    fn run_reading_protocol(&mut self, ctx: &egui::Context, dir: PathBuf, name: String) -> bool {
        if self.run_in_progress() || self.runs_folder(&dir) {
            return true;
        }
        if self.node_preview.runs_in(&dir) {
            self.node_preview
                .run_after_it(&dir, preview_run::DeferredRun::Run);
            return true;
        }
        let banner = NotificationId::new("run-protocol");
        if self.runner.is_none() {
            let body = "this window was started without a runner to hand the run to";
            eprintln!("could not run the Protocol: {body}");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body(body),
            );
            ctx.request_repaint();
            return false;
        }
        self.notifications.dismiss(banner);
        self.gate_run(ctx, dir, name, asset_gate::RunKind::Document)
    }

    /// [`Self::run_protocol`] over a Protocol whose panels the window holds
    /// as tiles: `arc run` on its folder as written, since the agent wrote
    /// the folder and the window does not write its spec first, as it does
    /// for one of its own. The tiles reload when the run lands.
    fn run_panel_protocol(&mut self, ctx: &egui::Context) -> bool {
        let banner = NotificationId::new("run-protocol");
        let Some((dir, name)) = self
            .tiles
            .as_ref()
            .map(|t| (t.dir().to_path_buf(), t.name().to_string()))
        else {
            eprintln!("could not run the Protocol: none is open");
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, "Could not run this Protocol")
                    .body("this window holds no Protocol to run"),
            );
            ctx.request_repaint();
            return false;
        };
        if self.run_in_progress() || self.runs_folder(&dir) {
            return true;
        }
        if self.runner.is_none() {
            eprintln!("could not run the Protocol: no runner");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body("this window was started without a runner to hand the run to"),
            );
            return false;
        }
        self.notifications.dismiss(banner);
        self.gate_run(ctx, dir, name, asset_gate::RunKind::Panel)
    }

    /// Hand the Protocol `protocol` in `dir` to the runner on a worker the private `poll_run`
    /// lands, once [`asset_gate`] has the downloaded packs its steps read: the end of
    /// [`Self::run_protocol`], [`Self::run_as_it_stands`] and a panel Protocol's Run. A window
    /// with no runner starts nothing; the caller checked for one.
    fn launch_run(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        protocol: String,
        kind: asset_gate::RunKind,
    ) {
        let Some(runner) = self.runner.as_ref() else {
            return;
        };
        // A run held for its packs may start after the window moved to another document, whose
        // log and reload it leaves alone
        // (`a_held_run_that_starts_after_another_protocol_opens_leaves_that_protocol_alone`);
        // `land_run` lands a run of a Protocol the window no longer holds on nothing.
        if self.holds_protocol(&dir, &protocol) {
            self.notifications
                .dismiss(NotificationId::new("run-protocol"));
            if kind == asset_gate::RunKind::Panel {
                if let Some(tiles) = self.tiles.as_mut() {
                    tiles.cancel_reload();
                }
                self.landing_reload = None;
            }
            self.protocol.doc.model.begin_run_log();
        }
        let wake = ctx.clone();
        let fetching = fetch_urls_in(&dir);
        let earlier = crate::run::streams_in(&dir);
        self.running.push(PendingRun {
            run: crate::run::Run::begin(runner, &dir, move || wake.request_repaint()),
            protocol,
            fetching,
            shipped: false,
            stream: None,
            earlier,
            reported: BTreeSet::new(),
            step_lines: Vec::new(),
        });
        ctx.request_repaint();
    }

    /// **Run the Protocol this window holds** — the `run-protocol` verb, and
    /// what the ledger strip's Run control takes.
    ///
    /// The entry point a test drives and the one the control, the key and the
    /// palette reach through, the arrangement [`Self::save_protocol`] has.
    ///
    /// What it does before it returns is cheap and its failures are the
    /// reader's to see at once: the spec is written where Save writes it,
    /// because `arc run` reads `arcform.yaml` off disk, the applied grid view
    /// and the kept statements are recorded as Save records them (a refusal
    /// is a banner and no run),
    /// and a run is started on
    /// a worker ([`crate::run::Run::begin`]). What it does not do is wait. The
    /// private `poll_run`, at the head of [`Self::draw`], lands the run on the
    /// frame after it finishes, by reloading the document through
    /// [`OneStepProtocol::inputs_with_last_run`](crate::one_step::OneStepProtocol::inputs_with_last_run)
    /// — the function a relaunch opens the file through.
    ///
    /// Answers whether a run of this document is under way when it returns:
    /// `false` for a window with no Protocol source to run (a chart spec, a
    /// shipped start, the front door), for a spec that would not write, and for
    /// a window given no runner, each with a banner; `true` when it
    /// started one, and when one was already running for this document — a
    /// second press while it runs is the same press.
    pub fn run_protocol(&mut self, ctx: &egui::Context) -> bool {
        if self.run_is_refused(ctx) {
            return false;
        }
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            if self.model.as_ref().is_some_and(ModelDoc::shown) {
                return self.run_model_protocol(ctx);
            }
            if let Some((dir, name)) = self.reading_protocol() {
                return self.run_reading_protocol(ctx, dir, name);
            }
            return self.run_panel_protocol(ctx);
        };
        if self.run_in_progress() || self.runs_folder(&source.dir) {
            return true;
        }
        // A preview running in the folder writes the database this run would:
        // the run starts when the preview lands.
        if self.node_preview.runs_in(&source.dir) {
            self.node_preview
                .run_after_it(&source.dir, preview_run::DeferredRun::Run);
            return true;
        }
        let banner = NotificationId::new("run-protocol");
        let refused = |this: &mut Self, body: String| {
            eprintln!("could not run the Protocol: {body}");
            this.note_run_not_started();
            this.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body(body),
            );
            ctx.request_repaint();
            false
        };
        if let Err(e) = self.write_source(&source) {
            return refused(self, e);
        }
        let recorded = self.record_pending();
        // A Run says a refusal under its own title.
        self.refusal_title = None;
        // A part recorded before a refusal is in the folder all the same.
        if self.charts.doc.take_pending_settled() {
            self.adopt_saved_protocol();
        }
        if let Err(e) = recorded {
            return refused(self, e);
        }
        self.start_run(ctx, source)
    }

    /// **Run the Protocol as its folder holds it**: what *Run in full* takes
    /// over a node whose rows are a sample, or that a sample could not show.
    ///
    /// [`Self::run_protocol`] writes the data file's declaration first, which a
    /// hand-written manifest refuses, and a Protocol that fetches its sources
    /// is one. This leaves the folder's files as they are: with no work
    /// pending to record, its manifest is already what a run should run, so
    /// the run starts on it as `run_protocol`'s does. Work no file holds yet would be left out
    /// of that run, so it is refused, as a move is, until it is saved or
    /// discarded. Answers whether a run of this document is under way.
    pub fn run_as_it_stands(&mut self, ctx: &egui::Context) -> bool {
        if self.run_is_refused(ctx) {
            return false;
        }
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            return self.run_protocol(ctx);
        };
        if self.run_in_progress() || self.runs_folder(&source.dir) {
            return true;
        }
        if self.node_preview.runs_in(&source.dir) {
            self.node_preview
                .run_after_it(&source.dir, preview_run::DeferredRun::AsItStands);
            return true;
        }
        if !self.charts.doc.pending_in_order().is_empty() {
            self.toasts
                .push(Toast::new(Severity::Warning, RUN_IN_FULL_REFUSED));
            self.note_run_not_started();
            ctx.request_repaint();
            return false;
        }
        self.start_run(ctx, source)
    }

    /// Whether a run of the Protocol this window holds is refused before it
    /// starts, whatever asked for it: its folder is gone, it has a step this
    /// edition cannot run, or it is not trusted. Each says why in a banner.
    fn run_is_refused(&mut self, ctx: &egui::Context) -> bool {
        if self.refuse_if_the_folder_is_gone(ctx) {
            return true;
        }
        // A Protocol with a step this edition cannot run runs nothing in it, trusted or not: one
        // held restricted for it, and one a Save just gave such a step.
        let beyond = self
            .held_protocol_dir()
            .and_then(|dir| crate::beyond_edition::of_folder(&dir, crate::edition::current()));
        if let Some(beyond) = beyond {
            let body = format!(
                "{} {}",
                crate::beyond_edition::sentence(&beyond),
                beyond.runs_it()
            );
            eprintln!("could not run the Protocol: {body}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    beyond.title(),
                )
                .body(body),
            );
            self.note_run_not_started();
            ctx.request_repaint();
            return true;
        }
        // A Protocol whose trust was taken away while it was open runs nothing either, though a
        // draft kept it on the canvas rather than opening it again restricted.
        if let Some(dir) = self.held_untrusted() {
            let body = format!(
                "You stopped trusting {}, and its steps run once it is trusted again. Open it \
                 again and trust it from the band over its canvas.",
                display_name(&dir)
            );
            eprintln!("could not run the Protocol: {body}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    "This Protocol is not trusted, so it was not run",
                )
                .body(body),
            );
            self.note_run_not_started();
            ctx.request_repaint();
            return true;
        }
        // A restricted Protocol runs nothing until it is trusted.
        if let Some(restricted) = &self.restricted {
            let body = format!(
                "{} came from {}, and its steps run once it is trusted. Trust it from the band \
                 over its canvas.",
                display_name(&restricted.dir),
                restricted.origin
            );
            eprintln!("could not run the Protocol: {body}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    "This Protocol is restricted, so it was not run",
                )
                .body(body),
            );
            self.note_run_not_started();
            ctx.request_repaint();
            return true;
        }
        false
    }

    /// Start `runner` on `source`'s folder as it is on disk, on a worker the
    /// private `poll_run` lands, once the downloaded packs its steps read are in
    /// ([`asset_gate`]): the end of [`Self::run_protocol`] and of
    /// [`Self::run_as_it_stands`]. Answers whether it started or is held for its packs.
    fn start_run(&mut self, ctx: &egui::Context, source: crate::one_step::OneStepProtocol) -> bool {
        let banner = NotificationId::new("run-protocol");
        if self.runner.is_none() {
            let body = "this window was started without a runner to hand the run to";
            eprintln!("could not run the Protocol: {body}");
            self.note_run_not_started();
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "Could not run this Protocol")
                    .body(body),
            );
            ctx.request_repaint();
            return false;
        }
        self.notifications.dismiss(banner);
        self.gate_run(ctx, source.dir, source.name, asset_gate::RunKind::Document)
    }

    /// Run the whole Protocol the model pane is over, from Run in its window: through arc, as a
    /// run the analyst asked for, and waited on as the pane's own runs are. Its record, found by
    /// the manifest's name, is kept on the pane ([`Self::model_pane_run`]), and a toast or a
    /// banner says how it went.
    fn run_model_protocol(&mut self, ctx: &egui::Context) -> bool {
        let banner = NotificationId::new("run-protocol");
        let Some(model) = self.model.as_mut() else {
            return false;
        };
        let dir = model.doc.protocol.dir.clone();
        let name = arc::spec::Manifest::load(&dir).map_or_else(|_| display_name(&dir), |m| m.name);
        let finished = match model.doc.run_whole() {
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
        model.last_run = finished
            .record
            .as_deref()
            .and_then(|record| brightfield_protocol::load_contract(record).ok())
            .filter(|view| view.run.protocol == name)
            .map(|view| view.run);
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
                    first_error_line(&finished.log)
                ),
            )
        };
        model.last_run_said = Some(said.clone());
        let landed = model.last_run.is_some();
        self.note_run_landed(&dir, finished.record.is_some());
        // The door reads this Protocol's rows afresh.
        self.door_runs.clear();
        if succeeded {
            self.notifications.dismiss(banner);
        } else {
            eprintln!("the run of {name} did not finish:\n{}", finished.log);
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "The run did not finish")
                    .body(finished.log.trim().to_string()),
            );
        }
        self.note_run_refusal(&finished);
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

    /// Whether a run this window started is under way **for the document it
    /// holds now** — what the ledger strip's control reads.
    ///
    /// `false` while a run of some other Protocol is outstanding: that run is
    /// not this document's, and the control over this document can be taken.
    /// A run held while its downloaded packs are checked or downloaded is under
    /// way; one waiting on the Download confirmation sheet's answer is not.
    #[must_use]
    pub fn run_in_progress(&self) -> bool {
        self.running_here().is_some() || self.asset_run_here()
    }

    /// The run under way for the document this window holds now, if one is.
    fn running_here(&self) -> Option<&PendingRun> {
        self.running
            .iter()
            .find(|pending| self.holds_protocol(pending.run.dir(), &pending.protocol))
    }

    /// Whether a run this window started of the Protocol folder `dir` is
    /// still going, whichever document is open: a second run of a folder
    /// would write the database the first is writing. A run held while its
    /// packs are checked or downloaded counts, so a preview waits for it too.
    fn runs_folder(&self, dir: &std::path::Path) -> bool {
        self.running.iter().any(|pending| pending.run.dir() == dir) || self.asset_runs_folder(dir)
    }

    /// Whether any run this window started has yet to land, whichever
    /// document it was started over. [`Self::run_in_progress`] answers for the
    /// document open now; this one stays `true` after the reader opens
    /// something else, until the private `poll_run` has taken the runs that
    /// finished (`coming_back_to_a_start_whose_run_another_start_interrupted_keeps_its_run`).
    /// A run held while its packs are checked or downloaded counts.
    #[must_use]
    pub fn run_outstanding(&self) -> bool {
        !self.running.is_empty() || self.asset_run_outstanding()
    }

    /// Whether a close waits: a run this window started has yet to land, or a held run's check
    /// of its downloaded packs has yet to answer, or a worker is still making a Protocol or
    /// running one through arc for an open, whether or not the window still wants what it opens. Ending the
    /// process under such a worker would leave a Protocol half made in the Protocols folder, or
    /// a run half written. A download of packs does not hold a close: the close stops it, and
    /// `arc` clears what it left half downloaded.
    #[must_use]
    pub fn work_outstanding(&self) -> bool {
        !self.running.is_empty() || self.asset_preflight_outstanding() || self.open_writing()
    }

    /// Whether a worker is still making a Protocol or running one through arc for an open,
    /// whether or not the window still wants what it opens. Either writes into the Protocols
    /// folder, so a rename, a move or a source added waits for it as it waits for a run.
    #[must_use]
    pub fn open_writing(&self) -> bool {
        self.open_writers.iter().any(|w| !w.is_finished())
    }

    /// How far the run under way for the document open now has got, read from the live stream
    /// `arc` writes beside its record; `None` while no run of it is under way.
    ///
    /// Before `arc` has written the stream, which it opens as its step loop begins, the run reads
    /// as none done. The total is the Protocol's step count, the number the spine's caption
    /// gives.
    #[must_use]
    pub fn run_progress(&self) -> Option<crate::run::RunProgress> {
        let pending = self.running_here()?;
        let total = self.protocol.doc.model.step_count();
        Some(match &pending.stream {
            Some(stream) => crate::run::progress(stream.state(), total),
            None => crate::run::RunProgress {
                running: None,
                done: 0,
                total,
            },
        })
    }

    fn describe_run_at(&self, at_rfc3339: &str) -> Option<(String, String)> {
        match self.run_clock {
            // Under a fixed clock, a run recorded after it finished at it.
            Some(clock) => {
                let at = chrono::DateTime::parse_from_rfc3339(at_rfc3339).ok()?;
                crate::run::describe_ran(&at.min(clock).to_rfc3339(), clock)
            }
            None => crate::run::describe_ran(at_rfc3339, chrono::Local::now()),
        }
    }

    /// When the last recorded run finished (falling back to when it started),
    /// formatted as `(when, age)` for a ran step's header. Reads the run record
    /// alone, so an unrecorded failed attempt since then does not replace the
    /// time of the run whose table is in the working database.
    fn recorded_run_time(&self) -> Option<(String, String)> {
        let run = self.protocol.doc.model.run()?;
        let at = run.finished_at.as_deref().or(run.started_at.as_deref())?;
        self.describe_run_at(at)
    }

    /// When the Protocol this window holds last ran, and how that run went; `None` when it has
    /// no run to report.
    ///
    /// A run this window took that ended without a record, refused or never started, is the
    /// last run, and it failed: no record says so, so the window does, until a run of the same
    /// folder records one. Otherwise it is the record the window read, its finish time described
    /// by [`crate::run::describe_ran`] and its state the one the window draws.
    #[must_use]
    pub fn last_run(&self) -> Option<crate::run::LastRun> {
        if let Some(at) = self
            .held_protocol_dir()
            .and_then(|dir| self.unrecorded_failures.get(&dir))
        {
            let (when, age) = self.describe_run_at(&at.to_rfc3339())?;
            return Some(crate::run::LastRun {
                when,
                age,
                state: RunState::Failed,
            });
        }
        let finished_at = self.protocol.doc.model.run()?.finished_at.as_deref()?;
        let (when, age) = self.describe_run_at(finished_at)?;
        Some(crate::run::LastRun {
            when,
            age,
            state: self.recorded_run_state(),
        })
    }

    /// Note how a run of the Protocol folder `dir` ended, whichever document the window holds:
    /// with a record, which clears the folder's unrecorded failure, or without one, which is it.
    fn note_run_landed(&mut self, dir: &Path, recorded: bool) {
        if recorded {
            self.unrecorded_failures.remove(dir);
        } else {
            self.unrecorded_failures
                .insert(dir.to_path_buf(), chrono::Local::now());
        }
    }

    /// Note that a run of the Protocol this window holds was asked for and refused before it
    /// started, for [`Self::last_run`] to say it failed.
    fn note_run_not_started(&mut self) {
        if let Some(dir) = self.held_protocol_dir() {
            self.unrecorded_failures.insert(dir, chrono::Local::now());
        }
    }

    /// Whether the document open now is the Protocol named `protocol` whose
    /// spec lives in `dir`.
    fn holds_protocol(&self, dir: &std::path::Path, protocol: &str) -> bool {
        self.protocol
            .doc
            .model
            .source()
            .is_some_and(|source| source.dir == dir && source.name == protocol)
            || self
                .tiles
                .as_ref()
                .is_some_and(|tiles| tiles.dir() == dir && tiles.name() == protocol)
            || (!self.front_door_is_live()
                && self.tiles.is_none()
                && self.model.is_none()
                && self.restricted.is_none()
                && self.protocol.doc.model.reading().is_some()
                && self.protocol.doc.model.manifest_dir() == Some(dir)
                && self.protocol.doc.model.protocol == protocol)
    }

    /// Land each run that has finished.
    ///
    /// Called at the head of [`Self::draw`], once a frame — the shape
    /// `poll_fetch` has. A run of a Protocol the window no longer holds lands
    /// on nothing: its record is on disk, and opening that file reads it.
    ///
    /// **The document is reloaded, not patched.** The reload goes through
    /// [`OneStepProtocol::inputs_with_last_run`](crate::one_step::OneStepProtocol::inputs_with_last_run)
    /// when the window holds a data-file source, or through
    /// [`crate::protocol::load_protocol_through_arc`] for a Protocol opened
    /// through arc's reading with no table held,
    /// so the strip, the spine's step row and the Log and Quality panes read
    /// the record exactly as they will on the next launch. Only the protocol
    /// document is replaced — the chart half, the rails' collapsed state and
    /// whether the split is open are the reader's and stay where they were — and the
    /// run's log is kept on the new model for the session.
    fn poll_run(&mut self, ctx: &egui::Context) {
        let mut stream_updated = false;
        for idx in 0..self.running.len() {
            if follow_stream(&mut self.running[idx]) {
                stream_updated = true;
            }
            if self.holds_protocol(self.running[idx].run.dir(), &self.running[idx].protocol) {
                let have = self.protocol.doc.model.step_lines().len();
                let total = self.running[idx].step_lines.len();
                if have < total {
                    let fresh: Vec<String> = self.running[idx].step_lines[have..].to_vec();
                    for line in fresh {
                        self.protocol.doc.model.push_step_line(line);
                    }
                    stream_updated = true;
                }
            }
        }
        if stream_updated {
            ctx.request_repaint();
        }
        let mut at = 0;
        while at < self.running.len() {
            match self.running[at].run.take() {
                Some(finished) => {
                    let mut pending = self.running.remove(at);
                    follow_stream(&mut pending);
                    self.land_run(ctx, pending, finished);
                }
                None => at += 1,
            }
        }
        if !self.running.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Land one finished run, of whichever Protocol it was: on the document
    /// open now when it is that Protocol, and otherwise on nothing, settled
    /// when it was a shipped start's.
    fn land_run(
        &mut self,
        ctx: &egui::Context,
        pending: PendingRun,
        finished: crate::run::Finished,
    ) {
        // A run wrote a record, so the door reads its rows' run states again.
        self.door_runs.clear();
        // A run may have written or updated inputs that operator bounds count.
        self.bump_step_values_revision();
        let dir = pending.run.dir().to_path_buf();
        self.record_telemetry_protocol_run(&dir, &finished);
        let protocol = pending.protocol;
        let shipped = pending.shipped;
        let landing = self.landing.take_if(|landing| landing.dir == dir);
        // Whichever document is open: the failure is the folder's.
        self.note_run_landed(&dir, finished.record.is_some());
        if !self.holds_protocol(&dir, &protocol) {
            // Gone to another document: a start that was waiting on this run
            // has nothing to land on. A shipped start's failed run still
            // leaves no database, so its folder's next open runs it again; a
            // reader's own Protocol keeps its database whatever this run did.
            if shipped && !(finished.succeeded && finished.record.is_some()) {
                let _ = crate::starts::settle_run(&dir, &finished);
            }
            return;
        }
        if let Some(landing) = landing {
            self.land_shipped_run(ctx, landing, &finished);
            if self.holds_protocol(&dir, &protocol) {
                self.settle_console_log(pending.step_lines, &finished);
            }
            // After the landing, which may have gone back to the door and so taken down the
            // banners of the document it left, or read the start's models again.
            self.say_refused(Ask::Now);
            self.note_run_refusal(&finished);
            ctx.request_repaint();
            return;
        }
        let mode = self.mode;
        if let Some(tiles) = self.tiles.as_mut() {
            // A Protocol drawn as panel tiles: the run's tables are what they
            // draw, so they reload on a worker from it. The rails are refreshed
            // and the run log settled right below, so the worker landing does
            // not overwrite them.
            if tiles.selected().is_none() {
                let wake = ctx.clone();
                tiles.begin_reload_for(mode, false, move || wake.request_repaint());
            }
            // A run landed, so the run records the rails read have moved.
            self.refresh_agent_protocol();
            self.settle_console_log(pending.step_lines, &finished);
            // The refresh read the models again, so their refusals are read again too.
            self.say_refused(Ask::Now);
            self.note_run_refusal(&finished);
            let banner = NotificationId::new("run-protocol");
            if finished.succeeded && finished.record.is_some() {
                self.notifications.dismiss(banner);
                self.toasts
                    .push(Toast::new(Severity::Success, format!("Ran {protocol}")));
            } else {
                eprintln!("the run of {protocol} did not finish:\n{}", finished.log);
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "The run did not finish")
                        .body(finished.log.trim().to_string()),
                );
            }
            self.refresh_share_dialog(&dir);
            ctx.request_repaint();
            return;
        }
        let reloaded = if let Some(source) = self.protocol.doc.model.source().cloned() {
            // The statements kept and not yet saved stay laid out after the run.
            source.inputs_with_typed(self.charts.doc.typed_steps())
        } else if self.reading_protocol().is_some() {
            let duckdb = crate::run::reading_duckdb();
            crate::protocol::load_protocol_through_arc(&dir, duckdb.as_deref())
        } else {
            return;
        };
        match reloaded {
            Ok(inputs) => {
                self.protocol.doc.open(inputs);
                // What the folder holds has changed, so a node whose preview
                // failed or made no rows is asked for again.
                self.node_preview.run_landed();
                let keep = self.moved_rows().map(|(path, _)| path.to_path_buf());
                self.table_sessions.drop_except(keep.as_deref());
                self.sync_table_sessions_type_source();
                self.rows_unread = None;
                self.hold_moved_node(true);
                self.read_run_table_again();
                self.say_folder_refused();
                self.say_reading_refused();
                self.say_refused(Ask::Now);
                self.wire_chart_columns();
            }
            Err(e) => eprintln!("the Protocol could not be rebuilt after its run: {e}"),
        }
        if let Some(ask) = self.pending_foot_ask.as_mut().filter(|ask| ask.dir == dir) {
            if finished.succeeded && finished.record.is_some() {
                ask.ready = true;
            } else {
                self.pending_foot_ask = None;
            }
        }
        let banner = NotificationId::new("run-protocol");
        if finished.record.is_none() {
            // No record: the run ended before `arc` reached its steps, so the
            // strip has no new outcome to read and the log is the whole of
            // the answer. The banner carries it as well as the Log pane, since
            // the ledger is closed to its strip on a file of one step.
            eprintln!("the run of {protocol} wrote no record:\n{}", finished.log);
            self.notifications.raise(
                Notification::new(banner, Severity::Error, "The run did not start")
                    .body(finished.log.trim().to_string()),
            );
        } else {
            self.notifications.dismiss(banner);
            let word = self.protocol.doc.model.last_run_word();
            let severity = if finished.succeeded {
                Severity::Success
            } else {
                Severity::Error
            };
            self.toasts.push(Toast::new(
                severity,
                format!("Ran {protocol} \u{b7} {word}"),
            ));
        }
        // The Protocol was laid out again above, which read its refused models afresh, so the
        // run's own refusal is noted again on top of them.
        self.note_run_refusal(&finished);
        self.settle_console_log(pending.step_lines, &finished);
        self.refresh_share_dialog(&dir);
        ctx.request_repaint();
    }

    /// Put a finished run's live step lines ahead of its captured output on
    /// the currently held Protocol model, ending the live streaming state.
    fn settle_console_log(&mut self, step_lines: Vec<String>, finished: &crate::run::Finished) {
        self.protocol.doc.model.clear_step_lines();
        for line in step_lines {
            self.protocol.doc.model.push_step_line(line);
        }
        if finished.record.is_none() {
            self.protocol
                .doc
                .model
                .set_unrecorded_run_log(finished.log.clone());
        } else {
            self.protocol.doc.model.set_run_log(finished.log.clone());
        }
    }

    /// Land a shipped Protocol start whose run has finished: on a success, its
    /// tiles drawn again from the run and its first panel opened beside its
    /// grid; on a failure, its database removed and its banner raised over
    /// the door.
    ///
    /// **Unsaved work is kept.** Opening the panel replaces the chart
    /// document, so when the chart open now has edits no file holds, the panel
    /// is not opened: the tiles stay, with the banner
    /// [`Self::back_to_panel_tiles`] raises for the same reason, and the
    /// reader opens the panel from its tile once the edits are saved or
    /// undone. A failure leaves such a window as it is, with the banner.
    fn land_shipped_run(
        &mut self,
        ctx: &egui::Context,
        landing: PendingLanding,
        finished: &crate::run::Finished,
    ) {
        // Settled first, so a failure's database is gone before anything
        // reads the folder, and the tiles are drawn again only from a run
        // that succeeded.
        if let Err(why) = crate::starts::settle_run(&landing.dir, finished) {
            eprintln!(
                "the run of {} did not finish:\n{}",
                landing.dir.display(),
                finished.log
            );
            if !self.charts.doc.has_unsaved_work() {
                self.back_to_the_door();
            }
            self.refuse_start(ctx, landing.id, &why);
            return;
        }
        self.dismiss_start_banner(landing.id);
        self.refresh_agent_protocol();
        let mode = self.mode;
        if let Some(tiles) = self.tiles.as_mut().filter(|t| t.selected().is_none()) {
            let wake = ctx.clone();
            tiles.begin_reload_for(mode, false, move || wake.request_repaint());
            self.landing_reload = Some(landing);
            return;
        }
        self.finish_shipped_landing(ctx, landing);
    }

    /// Open a shipped start's first panel and record it as landed once its
    /// post-run panel reload finishes.
    fn finish_shipped_landing(&mut self, ctx: &egui::Context, landing: PendingLanding) {
        // Not recorded as landed: the start did not open what it opens, and
        // the next launch restoring it would claim it had.
        if self.charts.doc.has_unsaved_work() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("panel-unsaved"),
                    Severity::Warning,
                    "The panel was not opened over unsaved edits",
                )
                .body("Save the chart, or undo its edits, then open the panel from its tile."),
            );
            return;
        }
        // Recorded when the panel opened, and not otherwise
        // (`a_start_whose_panel_does_not_open_is_not_recorded_as_landed`).
        if self.tiles.as_ref().and_then(PanelTiles::panels).is_some()
            && self.open_panel_with_grid(0)
        {
            self.record_landed(ctx, landing.id);
        }
    }

    /// **Open the Protocol in `dir` restricted**, as one nobody has trusted opens: its spine, its
    /// steps and their SQL, and the sources it reads and fetches, with nothing run, fetched or
    /// loaded. Its panels draw from the results it carries, the database its manifest names inside
    /// its folder, with DuckDB confined to them ([`crate::protocol_panels::load_shipped`]); one
    /// with no panels shows its spine on the canvas. A band over the canvas names where it came
    /// from and offers Trust.
    ///
    /// `beyond` is the first step this edition cannot run, as the caller found it, which holds it
    /// restricted for the edition rather than for its trust.
    fn open_restricted(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        beyond: Option<crate::beyond_edition::BeyondEdition>,
    ) {
        // Spelled as it was given, made absolute, as the other routes hold a Protocol's folder.
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        let spec = dir
            .join(arc::spec::MANIFEST_FILENAME)
            .to_string_lossy()
            .into_owned();
        let banner = NotificationId::new("open-protocol");
        let duckdb = crate::run::reading_duckdb();
        let inputs = match crate::protocol::load_protocol_through_arc(&dir, duckdb.as_deref()) {
            Ok(inputs) => inputs,
            Err(e) => {
                eprintln!("could not open {spec}: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not open that Protocol")
                        .body(e),
                );
                ctx.request_repaint();
                return;
            }
        };
        let flow = self.protocol.doc.model.flow();
        let count = crate::protocol_panels::panel_count(&dir);
        let boot = if count > 0 {
            let viewport = crate::panel_tiles::viewport(boot_tile_body(count));
            match crate::protocol_panels::load_shipped(&dir, viewport) {
                Ok(panels) => Boot {
                    protocol: inputs,
                    ..Boot::agent_protocol(panels, flow)
                },
                Err(problem) => Boot {
                    panels_problem: Some((dir.clone(), problem)),
                    protocol: inputs,
                    flow,
                    ..Boot::empty()
                },
            }
        } else {
            Boot::protocol(inputs, flow, None)
        };
        self.adopt_boot(boot);
        if let Some(tiles) = self.tiles.as_mut() {
            tiles.confine();
        }
        self.notifications.dismiss(banner);
        let origin = crate::trust::Store::current()
            .origin_of(&dir)
            .unwrap_or_else(|| {
                let place = dir
                    .parent()
                    .map_or_else(|| dir.display().to_string(), |p| p.display().to_string());
                format!("a folder Brightfield did not make, in {place}")
            });
        self.restricted = Some(Restricted {
            dir: dir.clone(),
            origin,
            beyond: beyond.clone(),
        });
        // Remembered as any Protocol opened from disk is, so Recents and the next launch reopen
        // it, restricted again until it is trusted.
        self.layout.live_mut().reopen_protocol_at(&dir);
        let name = self.protocol.doc.model.protocol.clone();
        let run = self.recorded_run_state();
        let id = remembered_id(&spec);
        self.restore_grid_view(&id);
        self.layout.live_mut().remember(
            &id,
            &name,
            run,
            self.grid_layout,
            self.grid_sort,
            self.grid_scale,
            now_secs(),
        );
        let opened = if beyond.is_some() {
            format!(
                "Opened {}, restricted: this edition can't run it",
                display_name(&dir)
            )
        } else {
            format!(
                "Opened {}, restricted until you trust it",
                display_name(&dir)
            )
        };
        self.toasts.push(Toast::new(Severity::Info, opened));
        self.retitle(ctx);
        ctx.request_repaint();
    }

    /// **Record the Protocols Brightfield made before trust as trusted, once**: the first launch
    /// of a build that keeps trust records the own-files Protocols in the Protocols folder and in
    /// the older Application Support folder ([`crate::own_files::listed`]), and the Protocols in
    /// Recents whose shape is one Brightfield writes (a one-step or generated Protocol beside its
    /// data, or an own-files Protocol of no, one or several sources). After that the store gains a
    /// record only when Brightfield makes a Protocol or the analyst presses Trust. Answers whether
    /// this call recorded them.
    pub fn record_older_protocols_once(&mut self) -> bool {
        let mut dirs = crate::own_files::listed();
        let recents: Vec<PathBuf> = self
            .layout
            .live()
            .recents
            .iter()
            .filter_map(|r| protocol_dir_of(&r.id).or_else(|| door_row_dir(&r.id)))
            .collect();
        for dir in recents {
            if made_by_brightfield(&dir) && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        match crate::trust::Store::current().record_older_once(&dirs) {
            Ok(recorded) => recorded,
            Err(e) => {
                eprintln!("warning: the Protocols made before trust were not recorded: {e}");
                false
            }
        }
    }

    /// This window, with the Protocols Brightfield made before trust recorded as trusted on the
    /// first launch that keeps trust ([`Self::record_older_protocols_once`]).
    #[must_use]
    pub fn recording_older_protocols_once(mut self) -> Self {
        self.record_older_protocols_once();
        self
    }

    /// **Stop trusting the folder `folder` with the Protocols beneath it**, as Remove beside it in
    /// Preferences does. A Protocol trusted only through it opens restricted from then on; the one
    /// open now stays as it is until it is opened again.
    pub fn untrust_folder(&mut self, ctx: &egui::Context, folder: &std::path::Path) {
        if let Err(e) = crate::trust::Store::current().revoke(folder) {
            eprintln!("could not stop trusting {}: {e}", folder.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Error,
                    "Could not stop trusting that folder",
                )
                .body(e),
            );
        }
        ctx.request_repaint();
    }

    /// **Stop trusting the open Protocol**, as `untrust-protocol` does: its own trust record goes,
    /// and it opens again at once, restricted, so nothing in it runs until the restricted band's
    /// Trust trusts it again. The reopen goes the way any open goes, with the close question first
    /// over a draft; kept editing, the Protocol stays on the canvas, refuses to run, and opens
    /// restricted next time. A
    /// Protocol a folder above it still trusts stays trusted and is not reopened, and a toast says
    /// to remove that folder in Preferences. Answers whether the Protocol is no longer trusted.
    pub fn untrust_open_protocol(&mut self, ctx: &egui::Context) -> bool {
        ctx.request_repaint();
        if self.restricted.is_some() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    UNTRUST_PROTOCOL,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted),
                ),
            ));
            return false;
        }
        let Some(dir) = self.held_protocol_dir() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    UNTRUST_PROTOCOL,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::ProtocolFolder),
                ),
            ));
            return false;
        };
        let store = crate::trust::Store::current();
        if let Err(e) = store.revoke_protocol(&dir) {
            eprintln!("could not stop trusting {}: {e}", dir.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Error,
                    "Could not stop trusting this Protocol",
                )
                .body(e),
            );
            return false;
        }
        if store.is_trusted(&dir) {
            self.toasts.push(Toast::new(
                Severity::Info,
                "A folder above this Protocol trusts it: remove that folder in Preferences, \
                 Trusted folders, to stop trusting it",
            ));
            return false;
        }
        self.take_or_ask(ctx, crate::open_queue::OpenRequest::Path(dir));
        true
    }

    /// Whether the Protocol on the canvas is one `untrust-protocol` stopped trusting and the store
    /// still does not trust: kept on the canvas over a draft, it runs nothing until it is trusted.
    /// An arc run started anywhere else refuses it too ([`crate::trust::refuses_run`],
    /// `keep_editing_after_untrusting_refuses_a_run`); this is the one that says so in a banner.
    fn held_untrusted(&self) -> Option<PathBuf> {
        self.held_protocol_dir()
            .filter(|dir| crate::trust::revoked_and_untrusted(dir))
    }

    /// The Protocol the window holds restricted, while one is open.
    #[must_use]
    pub fn restricted(&self) -> Option<&Restricted> {
        self.restricted.as_ref()
    }

    /// **Trust the restricted Protocol**, or the folder `scope` names with every Protocol beneath
    /// it, as the band's Trust does, and open it again as a trusted Protocol opens, so it can run.
    /// The reopen goes the way any open goes, with the close question first over a draft; kept
    /// editing, the Protocol stays as it is, trusted from its next open. Answers whether it was
    /// trusted; a store that cannot be written says so in a banner.
    pub fn trust_restricted(&mut self, ctx: &egui::Context, scope: TrustScope) -> bool {
        let Some(restricted) = self.restricted.clone() else {
            return false;
        };
        // Trust would not let a step this edition cannot run run, so it is not recorded for one.
        if let Some(beyond) = &restricted.beyond {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    beyond.title(),
                )
                .body(format!(
                    "{} Trusting it does not change that. {}",
                    crate::beyond_edition::sentence(beyond),
                    beyond.runs_it()
                )),
            );
            ctx.request_repaint();
            return false;
        }
        let store = crate::trust::Store::current();
        let recorded = match &scope {
            TrustScope::Protocol => store.trust(&restricted.dir),
            TrustScope::Folder(folder) => store.trust_folder(folder),
        };
        if let Err(e) = recorded {
            eprintln!("could not trust {}: {e}", restricted.dir.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Error,
                    "Could not trust this Protocol",
                )
                .body(e),
            );
            ctx.request_repaint();
            return false;
        }
        self.notifications
            .dismiss(NotificationId::new(RESTRICTED_BANNER));
        self.trust_folder_menu_open = false;
        self.trust_folder_menu_anchor = None;
        self.take_or_ask(ctx, crate::open_queue::OpenRequest::Path(restricted.dir));
        true
    }

    // -----------------------------------------------------------------------
    // The front door
    // -----------------------------------------------------------------------

    /// Draw the front door into the central panel: what the window shows when
    /// nothing is open anywhere, in place of a dock of empty instruments.
    ///
    /// **Welcome**, the **Start** verb spine, and then two sections:
    /// [`DATASETS_SECTION`] — the curated starts this build ships — and
    /// [`PROTOCOLS_SECTION`] — the analyst's own recent work, drawn from
    /// [`SavedLayout::recents`]. The greeting never flips; the morph is in
    /// which section leads and what is under the Protocols heading. There is
    /// no dismissal anywhere because there is nothing to dismiss: content
    /// outcompetes the door, and the door comes back only when the window is
    /// emptied.
    ///
    /// **The empty half is the one that matters.** A first launch has no
    /// recents, which is the blank state the front door exists to prevent, so
    /// the section is drawn *present and speaking* rather than omitted —
    /// [`PROTOCOLS_EMPTY_TITLE`] and [`PROTOCOLS_EMPTY_BODY`]. A section that
    /// appears once it has content and not before teaches a stranger nothing
    /// about what the product saves.
    /// `a_first_run_populates_datasets_and_states_what_protocols_will_hold`
    /// is what holds the heading and both sentences on a first-run frame.
    ///
    /// Everything a click does here goes out through `requests` as the same
    /// [`Request::Open`] an empty pane's button raises, into the same
    /// [`MeridianApp::open_start`]. The door owns no route of its own, and
    /// that is what makes a Protocols row and the Datasets card for the same
    /// subject leave the window in the same state rather than in two states a
    /// test can tell apart.
    ///
    /// [`SavedLayout::recents`]: brightfield_workbench::SavedLayout::recents
    fn front_door_ui(&mut self, ui: &mut egui::Ui, requests: &mut Vec<Request>) {
        // The managed edition's first launch asks one thing, once: where the Protocols folder is.
        // A launch with the folder granted, and the full edition, which always has one, ask
        // nothing. A folder chosen before but out of reach is reported, not replaced; New
        // Protocol asks for it again.
        if !self.protocols_folder_asked {
            self.protocols_folder_asked = true;
            if crate::protocols_dir::granted_root().is_none() {
                match crate::protocols_dir::out_of_reach() {
                    Some(dir) => self.raise_protocols_out_of_reach(&dir, None),
                    // An open taken off the queue earlier this frame, such as the file the app
                    // was launched to open, may already wait on the ask: it is kept, and asks
                    // the one time (`an_open_at_first_launch_asks_once_and_goes_ahead`).
                    None if self.can_ask_protocols_folder() => {
                        self.protocols_folder_ask
                            .get_or_insert(ProtocolsFolderThen::Door);
                    }
                    None => {}
                }
                ui.ctx().request_repaint();
            }
        }
        self.door_cards.clear();
        self.door_card_feet.clear();
        self.door_sections.clear();
        self.door_rows.clear();
        self.door_open_protocol = None;
        self.door_hovered = None;
        self.door_help = None;
        self.door_open_file = None;
        self.door_new_protocol = None;
        self.affordances.clear();
        self.ensure_door_thumbs(ui.ctx());

        let sem = semantic(self.mode.is_dark());
        let help_key = self.overlay_keys.help;
        // Cloned out before the closure below borrows `self` mutably — a
        // `TextureHandle` is a refcounted name, so this is a bump rather than
        // a copy of the raster.
        let mark = self.mark.clone();
        // The rows this door will draw, read out of the layout before the
        // closure below borrows `self` mutably — and filtered to what this
        // build can reopen. A recent naming a start this binary no longer
        // ships would draw a row whose click does nothing, which is worse
        // than a shorter list.
        let mut recents: Vec<Recent> = self
            .layout
            .live()
            .recents
            .iter()
            .filter(|r| reopenable(&r.id))
            .cloned()
            .collect();
        // The Protocols made from the analyst's own files, after the recents, each reopening
        // into the model pane over the model its folder holds.
        for dir in crate::own_files::listed() {
            let id = remembered_id(&dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy());
            if recents.iter().any(|r| r.id == id) {
                continue;
            }
            recents.push(own_protocol_recent(&dir, id));
        }
        // A row naming a Protocol on disk says what its newest run record says now, rather than
        // what was remembered when it was last opened or saved: a run that landed since, with no
        // save after it, is what the row is for.
        //
        // Staleness the window recorded is kept while no whole run has been recorded since it was
        // remembered: an edit saved after the run is still not run, though the run's record says
        // fresh.
        for recent in &mut recents {
            if let Some(dir) = protocol_dir_of(&recent.id) {
                let (read, ran_at) = self.door_run_state(&dir);
                let still_stale =
                    recent.run.is_stale() && ran_at.is_none_or(|ran| recent.opened_at >= ran);
                if !still_stale {
                    recent.run = read;
                }
            }
        }
        // The tree of the Protocols folder, read on the first door frame after the door was
        // hidden. A Protocol whose folder has gone since, deleted or moved in the Finder, loses
        // its row on this frame without the whole tree being read again.
        let root = crate::protocols_dir::root_now();
        let tree = self
            .door_tree
            .get_or_insert_with(|| crate::door_tree::read(&root))
            .clone();
        let mut lines = Vec::new();
        tree_lines(&tree, &root, 0, &mut lines);
        let tree: Vec<TreeLine> = lines
            .into_iter()
            .map(|line| match line {
                TreeLine::Protocol { depth, dir, .. } => {
                    let (run, _) = self.door_run_state(&dir);
                    TreeLine::Protocol { depth, dir, run }
                }
                group => group,
            })
            .collect();
        let now = now_secs();
        let mut open_help = false;
        let mut open_file = false;
        let mut new_protocol = false;

        egui::ScrollArea::vertical()
            .id_salt("bf-front-door")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = DOOR_COLUMN_WIDTH.min(ui.available_width());
                let pad = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.add_space(spacing::SECTION_GAP);

                        // Welcome — invariant, whatever the sections below do
                        // — with the mark to its left, on the baseline block
                        // rather than above it: the greeting and the tagline
                        // are one cluster and the mark is set against both,
                        // which is what `DOOR_MARK_SIDE` is measured from.
                        ui.horizontal(|ui| {
                            let (mark_rect, _) = ui.allocate_exact_size(
                                egui::vec2(DOOR_MARK_SIDE, DOOR_MARK_SIDE),
                                egui::Sense::hover(),
                            );
                            crate::brand::paint(
                                ui.painter(),
                                mark.as_ref(),
                                mark_rect,
                                chrome::colour(sem.text.primary),
                            );
                            ui.add_space(spacing::SPACE_4);
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new("Welcome")
                                        .text_style(egui::TextStyle::Heading)
                                        .color(chrome::colour(sem.text.primary)),
                                );
                                ui.add_space(spacing::SPACE_2);
                                ui.label(
                                    egui::RichText::new(TAGLINE)
                                        .font(ui_font())
                                        .color(chrome::colour(sem.text.muted)),
                                );
                            });
                        });

                        // Start — the verb spine. Only verbs that work from
                        // here: the help sheet opens on any view, and its
                        // keystroke is the registry's, printed rather than
                        // claimed.
                        //
                        // **Open leads it**, and it is the one verb here that
                        // does not open something this binary already carries.
                        // Everything else on this door — every Datasets card,
                        // every Protocols row — resolves to a start compiled
                        // into the executable, which is a fine first click and
                        // a poor second one: the product's own promise is that
                        // you open a file and the picture is already there.
                        // This control is the pointing route to that promise
                        // and `names_a_data_file` is the typed one; both end in
                        // `data_file::open_any` for a folder, workbook or
                        // database, while the typed route opens a single flat
                        // file with `data_file::open` directly, and neither is
                        // the other's shorthand. It is deliberately NOT a
                        // `Request::Open`, because that carries a `&'static
                        // str` start id and a file the user chose is neither
                        // static nor a start.
                        door_zone_heading(ui, "Start", sem);
                        let open = ui.button(egui::RichText::new("Open…").font(ui_font()));
                        self.door_open_file = Some(open.rect);
                        if open.clicked() {
                            open_file = true;
                        }
                        ui.add_space(spacing::SPACE_2);
                        ui.label(
                            egui::RichText::new(OPEN_FILE_PROMISE)
                                .font(ui_font())
                                .color(chrome::colour(sem.text.secondary)),
                        );
                        ui.add_space(spacing::CONTROL_GAP);
                        // New Protocol asks where, then makes an empty Protocol there: a
                        // deliberate make, unlike an open, which makes its Protocol in the
                        // Protocols folder and asks nothing.
                        let new =
                            ui.button(egui::RichText::new("New Protocol\u{2026}").font(ui_font()));
                        self.door_new_protocol = Some(new.rect);
                        if new.clicked() {
                            new_protocol = true;
                        }
                        ui.add_space(spacing::CONTROL_GAP);
                        let help_label = match help_key {
                            Some(k) => format!("Keyboard help  {k}"),
                            None => "Keyboard help".to_string(),
                        };
                        let help = ui.button(egui::RichText::new(help_label).font(ui_font()));
                        self.door_help = Some(help.rect);
                        if help.clicked() {
                            open_help = true;
                        }

                        self.door_telemetry_rects = None;
                        if self.telemetry.shows_front_door_card() {
                            ui.add_space(spacing::SECTION_GAP);
                            let card = crate::telemetry::ui::front_door_card(ui, width);
                            self.door_telemetry_rects = Some((card.send_rect, card.dont_send_rect));
                            match card.action {
                                Some(crate::telemetry::ui::TelemetryCardAction::SendUsage) => {
                                    if let Err(why) = self.telemetry.opt_in() {
                                        self.toasts.push(Toast::new(
                                            Severity::Warning,
                                            format!("Could not save usage setting: {why}"),
                                        ));
                                    }
                                    ui.ctx().request_repaint();
                                }
                                Some(crate::telemetry::ui::TelemetryCardAction::DontSend) => {
                                    if let Err(why) = self.telemetry.decline() {
                                        self.toasts.push(Toast::new(
                                            Severity::Warning,
                                            format!("Could not save usage setting: {why}"),
                                        ));
                                    }
                                    ui.ctx().request_repaint();
                                }
                                Some(crate::telemetry::ui::TelemetryCardAction::SeeWhatsSent) => {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(
                                        crate::telemetry::TELEMETRY_DOCS_URL,
                                    ));
                                }
                                None => {}
                            }
                        }

                        // The morph, and the whole of it: which section leads.
                        // A returning analyst's own work is what they came
                        // for, so it goes above the catalogue; a first run has
                        // nothing to lead with, so the catalogue carries the
                        // door and Protocols states what it will hold. The
                        // greeting above is the same either way: it does not
                        // flip to "Welcome back", which is a deliberate
                        // departure from the Zed precedent the rest of this
                        // door follows.
                        if recents.is_empty() && tree.is_empty() {
                            self.datasets_section(ui, width, sem, requests);
                            self.protocols_section(ui, width, sem, &recents, &tree, now, requests);
                        } else {
                            self.protocols_section(ui, width, sem, &recents, &tree, now, requests);
                            self.datasets_section(ui, width, sem, requests);
                        }
                        ui.add_space(spacing::SECTION_GAP);
                    });
                });
            });

        if open_help {
            self.overlay = Some(Overlay::Help(Picker::new(HelpSheet::new())));
        }
        if new_protocol {
            self.ask_new_protocol();
        }
        // Latched, not acted on: the dialog blocks on the operating system and
        // the `Ui` borrow is still live here. `draw` takes it after the frame. Set, never
        // cleared, here: Cmd+O may have asked earlier in the same frame.
        if open_file {
            self.pick_requested = true;
        }
    }

    /// The Datasets section: the curated starts, as a wrapping row of cards.
    ///
    /// A card carries [`DOOR_ENTRY_PROMISE`] under its summary, which
    /// `a_first_run_populates_datasets_and_states_what_protocols_will_hold`
    /// reads back off a rendered first-run frame.
    fn datasets_section(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        sem: &semantic::Semantic,
        requests: &mut Vec<Request>,
    ) {
        self.door_section_heading(ui, DATASETS_SECTION, DATASETS_NOTE, width, sem);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(spacing::SECTION_GAP, spacing::SECTION_GAP);
            for start in crate::starts::on_door() {
                self.door_card(ui, start, sem, requests);
            }
        });
    }

    /// The Protocols section: the analyst's own recent work, most recent
    /// first — or, on a first run, what it will hold.
    ///
    /// The empty arm is not a fallback. It is the state this section is in on
    /// every first launch of every install, so it is drawn as deliberately as
    /// the populated one, and the section's heading is present in both — a
    /// Protocols heading that is absent until there is something under it is
    /// the failure this arm exists to make impossible.
    ///
    /// Recents first, and then the tree of the Protocols folder, its groups nested and its
    /// Protocols as leaves. Each half is headed only when both are drawn, so a door with only
    /// recents reads as it did before the tree was there.
    #[allow(clippy::too_many_arguments)]
    fn protocols_section(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        sem: &semantic::Semantic,
        recents: &[Recent],
        tree: &[TreeLine],
        now: u64,
        requests: &mut Vec<Request>,
    ) {
        let note = if recents.is_empty() && tree.is_empty() {
            PROTOCOLS_NOTE_EMPTY
        } else {
            PROTOCOLS_NOTE
        };
        self.door_section_heading(ui, PROTOCOLS_SECTION, note, width, sem);
        if recents.is_empty() && tree.is_empty() {
            door_empty_protocols(ui, width, sem);
            return;
        }
        let headed = !recents.is_empty() && !tree.is_empty();
        if headed {
            door_part_heading(ui, RECENTS_HEADING, sem);
        }
        for recent in recents {
            self.door_row(ui, width, recent, now, None, sem, requests);
        }
        if headed {
            ui.add_space(spacing::SPACE_4);
            door_part_heading(ui, TREE_HEADING, sem);
        }
        for line in tree {
            match line {
                TreeLine::Group { depth, name } => door_group_row(ui, width, *depth, name, sem),
                TreeLine::Protocol { depth, dir, run } => {
                    let recent = Recent {
                        id: remembered_id(
                            &dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy(),
                        ),
                        name: display_name(dir),
                        run: *run,
                        grid_layout: Default::default(),
                        grid_sort: Default::default(),
                        grid_scale: Default::default(),
                        opened_at: 0,
                    };
                    self.door_row(ui, width, &recent, now, Some(*depth), sem, requests);
                }
            }
        }
    }

    /// One section heading: the noun, what it says about itself beside it, and
    /// a rule across the column.
    ///
    /// Records the heading's rect and its position in the draw order, which is
    /// what [`MeridianApp::front_door_sections`] answers — so *which sections
    /// the door drew, and in what order* is read off the frame rather than
    /// recomputed from the layout the frame was drawn from.
    fn door_section_heading(
        &mut self,
        ui: &mut egui::Ui,
        name: &'static str,
        note: &str,
        width: f32,
        sem: &semantic::Semantic,
    ) {
        ui.add_space(spacing::SECTION_GAP);
        let heading = ui
            .horizontal(|ui| {
                let label = ui.label(
                    egui::RichText::new(name)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
                ui.add_space(spacing::SPACE_3);
                ui.label(
                    egui::RichText::new(note)
                        .text_style(egui::TextStyle::Small)
                        .color(chrome::colour(sem.text.muted)),
                );
                label.rect
            })
            .inner;
        self.door_sections.push((name, heading));
        ui.add_space(spacing::SPACE_2);
        let (rule, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
        ui.painter().hline(
            rule.x_range(),
            rule.center().y,
            (1.0, chrome::colour(sem.borders.subtle)),
        );
        ui.add_space(spacing::SPACE_4);
    }

    /// One Protocols row: the Protocol's name, the run state it was last seen
    /// in, and when that was — the whole row clickable, raising the same
    /// [`Request::Open`] its Datasets card raises.
    ///
    /// `depth` is `None` for a row of Recents, and for a row of the tree how many groups deep its
    /// Protocol is: the row is indented that far, and draws no time, since the tree says where a
    /// Protocol is rather than when it was opened.
    #[allow(clippy::too_many_arguments)]
    fn door_row(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        recent: &Recent,
        now: u64,
        depth: Option<usize>,
        sem: &semantic::Semantic,
        requests: &mut Vec<Request>,
    ) {
        let in_tree = depth.is_some();
        let indent = depth.map_or(0.0, tree_indent);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, PROTOCOL_ROW_HEIGHT), egui::Sense::click());
        // Laid out ahead of the visibility test rather than inside it, because
        // these three galleys are what the row records: a row scrolled past
        // the bottom of the column still has to answer
        // [`MeridianApp::front_door_rows`] with the text it put on the screen,
        // and a galley built inside the branch would leave that answer to
        // whichever field the push below happened to name. egui keys its
        // galley cache on the layout job, so a row nobody sees costs a lookup
        // rather than a fresh shaping on the frames after the first.
        let tone = chrome::tone_colour(recent.run.tone(), self.mode);
        let name = ui.painter().layout(
            recent.name.clone(),
            ui_font(),
            chrome::colour(sem.text.primary),
            (PROTOCOL_ROW_NAME_WIDTH - spacing::SPACE_4 - indent).max(spacing::SPACE_9),
        );
        // The time is laid out first because it is the field set against the
        // right edge, and the run state between the two gets what is left.
        let when = ui.painter().layout_no_wrap(
            if in_tree {
                String::new()
            } else {
                relative_time(now, recent.opened_at)
            },
            mono_font(),
            chrome::colour(sem.text.muted),
        );
        // The run state in the reader's own comparison face, and in
        // `RunState::label`'s words rather than a second vocabulary coined
        // here — `a_door_with_recents_lists_every_one_of_them_most_recent_first`
        // compares this string against the enum's own label.
        //
        // Wrapped to the room between the name's fixed measure and the time
        // rather than to that measure again. The two were the same number
        // while the column was five cards wide and the difference never
        // showed; at a two-card column the longest state — the two-word one —
        // ran under the time and the row read as one string. A width derived
        // from the row is right at both.
        //
        // Truncated rather than wrapped. The row is one grid row tall and its
        // three fields are set on one baseline, so a galley that wraps does
        // not get shorter — it gets taller, and draws out through the bottom
        // of the row and over the section beneath. `DOOR_ROW_STATE_WIDTH` is
        // what makes the truncation unreachable for the labels this build has;
        // this is what a label longer than those would do instead of spilling.
        let state_room = (width - PROTOCOL_ROW_NAME_WIDTH - when.size().x - spacing::SPACE_7)
            .max(spacing::SPACE_9);
        let mut job = egui::text::LayoutJob::single_section(
            recent.run.label().to_string(),
            egui::TextFormat::simple(mono_font(), tone),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(state_room);
        let state = ui.painter().layout_job(job);
        // Off the galleys, not off `recent` — which is what makes [`DoorRow`]'s
        // claim about itself true. The strings a test reads back are the ones
        // handed to the painter at these three positions, so painting one
        // field and recording another is a difference the read-back can see.
        //
        // Off the galleys' **glyphs**, not their source text: `Galley::text`
        // returns the job's string, which a truncated galley still holds in
        // full, so a record built from it reports a state the reader cannot
        // see. `the_longest_run_state_and_time_fit_the_doors_row` is the test
        // that turns a state too wide for its room red, and it can only do so
        // over what was drawn.
        self.door_rows.push(DoorRow {
            id: recent.id.clone(),
            name: drawn_glyphs(&name),
            state: drawn_glyphs(&state),
            when: drawn_glyphs(&when),
            rect,
            in_tree,
        });
        if response.hovered() {
            self.door_hovered = Some((recent.id.clone(), in_tree));
        }
        // A row naming a Protocol on disk is renamed from its context menu, or by F2 while the
        // pointer is over it; its name is then a field until Enter or Esc.
        let renaming = self.door_rename_id.as_deref() == Some(recent.id.as_str())
            && self.door_rename_in_tree == in_tree;
        if door_row_dir(&recent.id).is_some() {
            let mut rename = false;
            response.context_menu(|ui| {
                if ui.button("Rename…").clicked() {
                    rename = true;
                    ui.close();
                }
            });
            if rename {
                self.open_door_rename(&recent.id, in_tree);
            }
        }
        if renaming {
            self.door_rename_field(ui, rect.with_min_x(rect.min.x + indent), &recent.id);
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter().with_clip_rect(rect);
            if response.hovered() {
                painter.rect_filled(rect, radius::NONE, chrome::colour(sem.surfaces.raised));
            }
            let mid = rect.center().y;
            if !renaming {
                painter.galley(
                    egui::pos2(
                        rect.min.x + spacing::SPACE_4 + indent,
                        mid - name.size().y / 2.0,
                    ),
                    name,
                    chrome::colour(sem.text.primary),
                );
            }
            painter.galley(
                egui::pos2(
                    rect.min.x + PROTOCOL_ROW_NAME_WIDTH,
                    mid - state.size().y / 2.0,
                ),
                state,
                tone,
            );
            painter.galley(
                egui::pos2(
                    rect.max.x - spacing::SPACE_4 - when.size().x,
                    mid - when.size().y / 2.0,
                ),
                when,
                chrome::colour(sem.text.muted),
            );
        }
        if response.clicked() && !renaming {
            // Two kinds of row, because there are two kinds of thing a window
            // can have been. A shipped start is leaked into the request queue
            // as a `&'static str`, which is what `Request::Open` carries, and
            // raises the same static the card beside it raises —
            // `either_route_to_the_same_subject_leaves_the_same_window` walks
            // the shipped set and compares the two windows. A saved Protocol is
            // a path, which is neither static nor a start, so it is latched for
            // after the frame exactly as the file picker is; `Request::Open`
            // cannot carry it and widening that enum would be widening a
            // vocabulary the workbench publishes to every shell.
            //
            // The filter in `front_door_ui` has already dropped a recent that
            // is neither, so a row that is drawn is a row that reopens.
            if let Some(start) = crate::starts::find(&recent.id) {
                requests.push(Request::Open(start.id));
            } else {
                self.door_open_protocol =
                    Some((recent.id.clone(), crate::telemetry::events::OpenHow::Recent));
            }
        }
    }

    /// The name field over the front-door row `id` at `rect`, while it is being renamed: Enter
    /// latches the rename for after the frame, and Esc or a click elsewhere closes it unchanged.
    fn door_rename_field(&mut self, ui: &mut egui::Ui, rect: egui::Rect, id: &str) {
        let Some(open) = self.door_rename.as_mut() else {
            return;
        };
        let field = egui::Rect::from_min_size(
            egui::pos2(rect.min.x + spacing::SPACE_2, rect.min.y + spacing::SPACE_1),
            egui::vec2(
                PROTOCOL_ROW_NAME_WIDTH - spacing::SPACE_4,
                rect.height() - spacing::SPACE_1 * 2.0,
            ),
        );
        let text_id = ui.id().with(("door-rename", id));
        let output = egui::TextEdit::singleline(&mut open.text)
            .id(text_id)
            .font(ui_font())
            .desired_width(field.width())
            .show(&mut ui.new_child(egui::UiBuilder::new().max_rect(field)));
        if open.focus {
            open.focus = false;
            output.response.request_focus();
        } else if output.response.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.door_renamed = Some((id.to_string(), open.text.clone()));
            }
            self.door_rename = None;
            self.door_rename_id = None;
        }
    }

    /// One gallery card: the start's pre-rendered thumbnail, its label and
    /// its one-line summary, the whole card clickable.
    ///
    /// A card is also recorded under the pane its start fills in
    /// [`Self::affordances`] — on a door frame it *is* where the way in that
    /// fills that pane was drawn, so [`MeridianApp::affordance_rect`] keeps
    /// one answer across both arrangements of the same affordance.
    fn door_card(
        &mut self,
        ui: &mut egui::Ui,
        start: &'static crate::starts::Start,
        sem: &semantic::Semantic,
        requests: &mut Vec<Request>,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(CARD_WIDTH, CARD_HEIGHT), egui::Sense::click());
        // **The foot's words, decided before the card is drawn.** A card at
        // rest carries the promise; the card whose start is fetching carries
        // what has arrived, which is the one line on this surface that is
        // about the window rather than about the start. It replaces the
        // promise rather than being added under it: the card's height is
        // `CARD_HEIGHT`, two grid rows of which are this line wrapped, so a
        // third line here would draw over the card's summary — and
        // `no_two_texts_are_drawn_into_one_place` is what would say so.
        let foot = self
            .fetching
            .as_ref()
            .filter(|pending| pending.id == start.id)
            .and_then(|pending| pending.fetch.as_ref())
            .map_or_else(
                || DOOR_ENTRY_PROMISE.to_string(),
                crate::remote::Fetch::readout,
            );
        // Laid out ahead of the visibility test, for the reason `door_row`
        // lays its three galleys out there: a card scrolled past the bottom of
        // the column still has to answer
        // [`MeridianApp::front_door_card_foot`] with the text it put on the
        // screen, and a galley built inside the branch would leave that answer
        // to whichever string the push below happened to name.
        // Wrapped to the card's text measure, not laid out on one line: at six
        // cards to a row the measure is narrower than the promise, and an
        // unwrapped line is clipped mid-word by the card's own rect.
        let promise = ui.painter().layout(
            foot,
            egui::FontId::monospace(meridian_design::typography::CHART_LABEL_SIZE),
            chrome::colour(sem.text.muted),
            CARD_WIDTH - 2.0 * spacing::SPACE_4,
        );
        // Off the galley's glyphs rather than off `foot`, for the reason
        // `door_row` records its three fields that way: what is answered is
        // what the painter was handed at this position.
        self.door_card_feet.push((start.id, drawn_glyphs(&promise)));
        if ui.is_rect_visible(rect) {
            let painter = ui.painter().with_clip_rect(rect);
            painter.rect_filled(rect, radius::CONTROL, chrome::colour(sem.surfaces.raised));
            let edge = if response.hovered() {
                sem.borders.strong
            } else {
                sem.borders.subtle
            };
            painter.rect_stroke(
                rect,
                radius::CONTROL,
                egui::Stroke::new(1.0, chrome::colour(edge)),
                egui::StrokeKind::Inside,
            );

            let img_rect = egui::Rect::from_min_size(
                rect.min + egui::vec2(spacing::SPACE_2, spacing::SPACE_2),
                egui::vec2(CARD_WIDTH - 2.0 * spacing::SPACE_2, CARD_IMAGE_HEIGHT),
            );
            if let Some(tex) = self
                .door_thumbs
                .iter()
                .find(|(id, _)| *id == start.id)
                .map(|(_, t)| t.id())
            {
                painter.image(
                    tex,
                    img_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }

            let text_left = rect.min.x + spacing::SPACE_4;
            let wrap = CARD_WIDTH - 2.0 * spacing::SPACE_4;
            let title = painter.layout(
                start.label.to_string(),
                ui_font(),
                chrome::colour(sem.text.primary),
                wrap,
            );
            let title_pos = egui::pos2(text_left, img_rect.max.y + spacing::SPACE_4);
            painter.galley(title_pos, title.clone(), chrome::colour(sem.text.primary));
            let summary = painter.layout(
                start.summary.to_string(),
                egui::TextStyle::Small.resolve(ui.style()),
                chrome::colour(sem.text.muted),
                wrap,
            );
            painter.galley(
                egui::pos2(text_left, title_pos.y + title.size().y + spacing::SPACE_1),
                summary,
                chrome::colour(sem.text.muted),
            );
            // The promise, at the card's foot: one constant, shared with the
            // Protocols section, so a reader comparing the two sections is
            // comparing one sentence with itself.
            painter.galley(
                egui::pos2(text_left, rect.max.y - spacing::SPACE_4 - promise.size().y),
                promise,
                chrome::colour(sem.text.muted),
            );
        }

        self.door_cards.push((start.id, rect));
        // The card is recorded under the pane it fills when it is the one that
        // pane's own empty state would offer — `for_pane` hands an empty
        // pane the FIRST start that fills it, so a second start for the same
        // pane is on the gallery and not on that button.
        if crate::starts::for_pane(start.fills).map(|s| s.id) == Some(start.id) {
            self.affordances.push((PaneKey::new(start.fills), rect));
        }
        if response.clicked() {
            requests.push(Request::Open(start.id));
        }
    }

    /// Decode the shipped thumbnails into textures, once.
    ///
    /// Bytes that will not decode are a build defect the thumbnail
    /// regeneration test exists to catch — a card without its picture is the
    /// honest degradation here, not a reason to take the door down.
    ///
    /// Picks each start's thumbnail for `self.mode` — see
    /// [`crate::starts::Start::thumbnail_for`] — rather than the light one
    /// unconditionally. Safe to do once, here: `mode` is a private field
    /// [`MeridianApp::assemble`] writes once, from a `Mode` its four public
    /// constructors all take as a parameter and none reassign afterwards;
    /// this file declares no submodule but `mod tests`; and the workspace's
    /// one `.mode = …` assignment outside test code is
    /// [`LiveDashboard::set_mode`](crate::pipeline::LiveDashboard::set_mode),
    /// on a different struct entirely. So there is no later mode change this
    /// cache could go stale against.
    fn ensure_door_thumbs(&mut self, ctx: &egui::Context) {
        if !self.door_thumbs.is_empty() {
            return;
        }
        for start in crate::starts::on_door() {
            let Ok(decoded) = image::load_from_memory(start.thumbnail_for(self.mode)) else {
                debug_assert!(false, "{}'s shipped thumbnail is not decodable", start.id);
                continue;
            };
            let rgba = decoded.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(
                format!("bf-door-thumb-{}", start.id),
                pixels,
                egui::TextureOptions::LINEAR,
            );
            self.door_thumbs.push((start.id, tex));
        }
    }

    /// Before rendering: make the active Canvas/Steps tab authoritative from the
    /// model's sheet flag (so the `shift-S`/`Esc` keys drive it).
    fn set_active_tab(&mut self) {
        let show_sheet = self.protocol.doc.model.show_sheet();
        let tree = self.ws_mut().tree_mut();
        let Some(canvas) = tile_of(tree, PaneKey::new(PROTOCOL_CANVAS)) else {
            return;
        };
        let Some(steps) = tile_of(tree, PaneKey::new(STEPS)) else {
            return;
        };
        let want = if show_sheet { steps } else { canvas };
        let Some(tabs_id) = tabs_holding(tree, canvas) else {
            return;
        };
        if let Some(Tile::Container(Container::Tabs(tabs))) = tree.tiles.get_mut(tabs_id) {
            tabs.set_active(want);
        }
    }

    /// After rendering: read a manual tab click back into the model (so a
    /// pointer click on the Steps tab also opens the sheet, and Canvas closes it).
    fn read_active_tab(&mut self) {
        if let Some(show) = steps_tab_is_active(self.ws().tree()) {
            self.protocol.doc.model.set_show_sheet(show);
        }
    }

    /// Declare which panes this frame laid out, so each host can free the canvas
    /// slot of any pane that has gone.
    ///
    /// **Every pane in the window, every frame**, handed to both documents —
    /// including panes the other document owns, and including a canvas tabbed
    /// out of sight. `end_frame` frees any slot that neither presented this
    /// frame nor appears in the set it is handed, while `present` caches its
    /// texture id across frames and returns early on an unchanged key. Naming
    /// only the panes of the document on the canvas would therefore free the
    /// other's texture and leave a dangling id the instant the canvas changed
    /// hands. A superset frees nothing it should not: a document has no slot
    /// filed under another's pane key, so the extra names match nothing. The
    /// failure in the other direction is a leak, which is the safe one to be
    /// wrong in.
    fn sweep(&mut self) {
        let mut panes: BTreeSet<PaneKey> = self.ws().panes().into_iter().collect();
        // The panel tiles' rasters live in the chart document's host, each in
        // a slot of its own, and are presented only when a tile changes.
        if let Some(tiles) = &self.tiles {
            panes.extend(tiles.raster_keys());
        }
        // …and so does the model pane's diagram, and each of the four-square's
        // cells.
        if let Some(model) = &self.model {
            panes.insert(model.doc.raster_key());
        }
        if let Some(square) = &self.charts.four_square {
            panes.extend(square.raster_keys());
        }
        if self.spine_width == crate::spine::SpineWidth::Graph {
            panes.insert(crate::protocol::RAIL_GRAPH_PANE);
        }
        self.charts.doc.sweep(&panes);
        self.protocol.doc.sweep(&panes);
    }
}

/// Whether the window's tab strip has the steps sheet in front, or `None`
/// when this tree has no such strip.
///
/// The one reader of the strip, so the restore path and the click-back path
/// cannot disagree about which tab means what:
/// [`MeridianApp::assemble`] seeds the model from it before the first frame,
/// and [`MeridianApp::read_active_tab`] reads a user's click out of it after
/// each one.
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

/// The name the rows the grid's `where` keeps are made under, on the preview
/// connection that measures them for the header band
/// ([`MeridianApp::follow_grid_condition`]). Chosen to stay clear of a step's
/// name: arc names a step after its table, in plain words.
const GRID_ROWS_TABLE: &str = "__brightfield_grid_rows";

/// One front-door zone heading: the settled name, set apart from the zone's
/// content by weight and tone rather than by size — the door has exactly one
/// large word on it, and it is Welcome.
fn door_zone_heading(ui: &mut egui::Ui, name: &str, sem: &semantic::Semantic) {
    ui.add_space(spacing::SECTION_GAP);
    ui.label(
        egui::RichText::new(name)
            .font(ui_font())
            .strong()
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(spacing::SPACE_2);
}

/// The empty Protocols section: a bordered box saying what will fill it.
///
/// A box rather than two bare lines, because the section has to read as
/// *present and empty* rather than as the page having stopped — the whole
/// point of drawing the heading on a first run at all.
fn door_empty_protocols(ui: &mut egui::Ui, width: f32, sem: &semantic::Semantic) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, EMPTY_PROTOCOLS_HEIGHT),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_stroke(
        rect,
        radius::CONTROL,
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
        egui::StrokeKind::Inside,
    );
    let left = rect.min.x + spacing::SPACE_5;
    let wrap = width - 2.0 * spacing::SPACE_5;
    let title = painter.layout(
        PROTOCOLS_EMPTY_TITLE.to_string(),
        ui_font(),
        chrome::colour(sem.text.primary),
        wrap,
    );
    let title_pos = egui::pos2(left, rect.min.y + spacing::SPACE_5);
    painter.galley(title_pos, title.clone(), chrome::colour(sem.text.primary));
    let body = painter.layout(
        PROTOCOLS_EMPTY_BODY.to_string(),
        egui::TextStyle::Small.resolve(ui.style()),
        chrome::colour(sem.text.secondary),
        wrap,
    );
    painter.galley(
        egui::pos2(left, title_pos.y + title.size().y + spacing::SPACE_3),
        body,
        chrome::colour(sem.text.secondary),
    );
}

/// The characters a galley actually placed, in order.
///
/// [`egui::Galley::text`] answers with the job's source string, which survives
/// truncation intact — so a field clipped to its room reads back at its full
/// length through it. The glyphs are what reached the screen.
fn drawn_glyphs(galley: &egui::Galley) -> String {
    galley
        .rows
        .iter()
        .flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr))
        .collect()
}

/// The door navigator's body: the two lines, set at the rail's top rather
/// than centred in it.
///
/// Top-set because the rail is a list everywhere else in this window and a
/// list starts at the top; a centred block would read as a placeholder for the
/// rail rather than as the rail with nothing in it yet.
fn door_empty_navigator(ui: &egui::Ui, rect: egui::Rect, sem: &semantic::Semantic) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let left = rect.min.x + spacing::SPACE_5;
    let wrap = (rect.width() - 2.0 * spacing::SPACE_5).max(0.0);
    let title = painter.layout(
        NAVIGATOR_DOOR_TITLE.to_string(),
        ui_font(),
        chrome::colour(sem.text.primary),
        wrap,
    );
    let title_pos = egui::pos2(left, rect.min.y + spacing::SPACE_5);
    painter.galley(title_pos, title.clone(), chrome::colour(sem.text.primary));
    let body = painter.layout(
        NAVIGATOR_DOOR_BODY.to_string(),
        egui::TextStyle::Small.resolve(ui.style()),
        chrome::colour(sem.text.muted),
        wrap,
    );
    painter.galley(
        egui::pos2(left, title_pos.y + title.size().y + spacing::SPACE_3),
        body,
        chrome::colour(sem.text.muted),
    );
}

/// The empty Protocols box's height: two lines and the padding around them,
/// stated as the arithmetic rather than as a tuned number so a change to
/// either term is a visible edit here.
const EMPTY_PROTOCOLS_HEIGHT: f32 = 2.0 * spacing::SPACE_5 + 2.0 * spacing::ROW_GRID;

/// Whole seconds since the Unix epoch, as [`Recent::opened_at`] records them.
///
/// A clock set before 1970 reads as the epoch rather than panicking: a wrong
/// clock is a row that says *just now*, which is a cosmetic wrong answer, and
/// a window that will not draw its own front door is not.
///
/// [`Recent::opened_at`]: brightfield_workbench::Recent::opened_at
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How long ago `then` was, from `now`, in the words a Protocols row draws:
/// *just now*, *17m ago*, *5h ago*, *yesterday*, *4 days ago*, *3 weeks ago*,
/// *2 months ago*.
///
/// **`now` is a parameter, not a call.** A relative time computed from the
/// process clock inside the draw path cannot be pinned by a committed
/// baseline, and a golden that photographs a moving string is a gate that
/// flaps. The door reads [`now_secs`] once per frame and hands it down; a
/// test hands down whatever it likes.
///
/// A `then` in the future — a clock that went backwards between two launches,
/// which is ordinary on a machine that has just synchronised — saturates to
/// *just now* rather than underflowing.
///
/// The buckets are exclusive upper bounds in seconds: 60, 3,600, 86,400, then
/// two days, seven days, thirty days. `the_relative_time_says_what_it_means`
/// walks every boundary either side.
fn relative_time(now: u64, then: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    const WEEK: u64 = 7 * DAY;
    const MONTH: u64 = 30 * DAY;
    let ago = now.saturating_sub(then);
    match ago {
        _ if ago < MINUTE => "just now".to_string(),
        _ if ago < HOUR => format!("{}m ago", ago / MINUTE),
        _ if ago < DAY => format!("{}h ago", ago / HOUR),
        _ if ago < 2 * DAY => "yesterday".to_string(),
        _ if ago < WEEK => format!("{} days ago", ago / DAY),
        _ if ago < MONTH => format!("{} ago", plural((ago / WEEK) as usize, "week", "weeks")),
        _ => format!("{} ago", plural((ago / MONTH) as usize, "month", "months")),
    }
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

/// The console's verb: open it, or put it away to its one line.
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

/// Draw the navigator rail beside the model pane in Thin, List, or Graph width.
///
/// Kept out of `MeridianApp::draw`'s stack frame (`#[inline(never)]`) so the
/// model branch's graph and map clones stay off `draw`'s frame on other
/// branches.
#[inline(never)]
fn draw_model_navigator_rail(
    ui: &mut egui::Ui,
    navigator: &Region,
    spine_width: crate::spine::SpineWidth,
    model: &mut ModelDoc,
    protocol_doc: &mut ProtocolDoc,
    mode: Mode,
) -> (Option<chrome::StripDrawn>, egui::Rect, Option<String>) {
    let navigator_collapsed = spine_width == crate::spine::SpineWidth::Thin;
    let navigator_widget = navigator_panel(navigator, spine_width);
    let (mut spine, caption, tables, model_graph, model_statuses, model_marks) = {
        let held = model.spine();
        (
            held.spine.clone(),
            held.caption.clone(),
            held.tables.clone(),
            held.graph.clone(),
            held.statuses.clone(),
            held.marks.clone(),
        )
    };
    for row in &mut spine.rows {
        row.selected = row.role == SpineRole::Model;
    }
    let mut rail_strip = None;
    let mut rail_clicked: Option<String> = None;
    let drawn = navigator_widget
        .frame(chrome::region_frame(navigator.frame, ui, mode))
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
                let focused_model = spine.rows.iter().position(|r| r.role == SpineRole::Model);
                let (marks, clicked_idx) =
                    crate::protocol::spine_thin_ui(&mut child, &spine, focused_model, mode);
                protocol_doc.thin_marks = marks;
                if let Some(idx) = clicked_idx {
                    rail_clicked = crate::protocol::step_target_table(&spine, idx, &tables);
                }
                return;
            }
            ui.set_min_width(ui.available_width());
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
            // The model's open places stand above its spine, as a
            // Protocol's stand above its own.
            if protocol_doc.places.is_empty() {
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
                let input = crate::protocol::RailGraphInput {
                    graph: &model_graph,
                    statuses: &model_statuses,
                    marks: &model_marks,
                    override_hash: crate::protocol::hash_graph(&model_graph),
                };
                let clicked = protocol_doc.draw_rail_graph_over(&mut child, &input, None, mode);
                if let Some(id) = clicked {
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
                        .map(str::to_string);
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
                            shows: &|row| row.role == SpineRole::Model,
                            senses_click: &|row| tables.table(row).is_some(),
                            muted: &|_| false,
                            folds: false,
                        };
                        let listed = crate::protocol::spine_list_ui(ui, &spine, &style, mode);
                        protocol_doc.spine_drawn = listed.rows;
                        protocol_doc.spine_curves = listed.curves;
                        rail_clicked = listed
                            .clicked
                            .and_then(|i| spine.rows.get(i))
                            .and_then(|row| tables.table(row))
                            .map(str::to_string);
                    });
            }
        });
    (rail_strip, drawn.response.rect, rail_clicked)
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

/// The front door's row for the own-files Protocol in `dir`, under `id`: named for its folder,
/// and opened when its model file last changed. Its run state is read from its run records when
/// the door draws it.
fn own_protocol_recent(dir: &std::path::Path, id: String) -> Recent {
    let opened_at = std::fs::metadata(dir.join(crate::discovery::MODEL_FILE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Recent {
        id,
        name: dir
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        run: RunState::NeverRun,
        grid_layout: Default::default(),
        grid_sort: Default::default(),
        grid_scale: Default::default(),
        opened_at,
    }
}

fn read_grid_view(
    layout: &brightfield_workbench::persist::SavedLayout,
    id: &str,
) -> (
    crate::app::GridLayout,
    crate::app::GridSort,
    crate::app::GridScale,
) {
    (
        layout.grid_layout_of(id).unwrap_or_default(),
        layout.grid_sort_of(id).unwrap_or_default(),
        layout.grid_scale_of(id).unwrap_or_default(),
    )
}

/// The words over the door's Recents, drawn when the tree is drawn beneath them.
pub const RECENTS_HEADING: &str = "Recent";

/// The words over the door's tree of the Protocols folder, drawn when Recents are drawn above it.
pub const TREE_HEADING: &str = "In the Protocols folder";

/// One line of the door's tree, flattened for drawing: a group's name, or a Protocol, each with
/// how many groups deep it is.
#[derive(Clone, Debug)]
enum TreeLine {
    Group {
        depth: usize,
        name: String,
    },
    Protocol {
        depth: usize,
        dir: PathBuf,
        run: RunState,
    },
}

/// Flatten `nodes`, the tree under `parent`, into `out` depth first, leaving out what is no
/// longer on disk: a group whose folder has gone, with all it held, and a Protocol whose folder or
/// manifest has gone. A stat per line, so a folder deleted or moved in the Finder loses its row on
/// the next frame without the tree being read again.
fn tree_lines(
    nodes: &[crate::door_tree::Node],
    parent: &std::path::Path,
    depth: usize,
    out: &mut Vec<TreeLine>,
) {
    for node in nodes {
        match node {
            crate::door_tree::Node::Group { name, children } => {
                let path = parent.join(name);
                if !path.is_dir() {
                    continue;
                }
                out.push(TreeLine::Group {
                    depth,
                    name: name.clone(),
                });
                tree_lines(children, &path, depth + 1, out);
            }
            crate::door_tree::Node::Protocol { dir, .. } => {
                if dir.join(arc::spec::MANIFEST_FILENAME).is_file() {
                    out.push(TreeLine::Protocol {
                        depth,
                        dir: dir.clone(),
                        run: RunState::NeverRun,
                    });
                }
            }
        }
    }
}

/// How far a line of the tree `depth` groups deep is set in from the column's edge.
fn tree_indent(depth: usize) -> f32 {
    depth as f32 * spacing::SPACE_6
}

/// How many Protocols the door's tree `nodes` holds, in every group.
fn count_protocols(nodes: &[crate::door_tree::Node]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            crate::door_tree::Node::Group { children, .. } => count_protocols(children),
            crate::door_tree::Node::Protocol { .. } => 1,
        })
        .sum()
}

/// Whether `dir` is inside `folder`, as written or once both are resolved.
fn is_within(dir: &std::path::Path, folder: &std::path::Path) -> bool {
    dir.starts_with(folder)
        || matches!(
            (dir.canonicalize(), folder.canonicalize()),
            (Ok(d), Ok(f)) if d.starts_with(&f)
        )
}

/// The variable that sets the Protocols folder for this launch, when it is set: Preferences then
/// shows the folder and does not change the setting.
fn protocols_dir_override() -> Option<&'static str> {
    std::env::var_os(crate::protocols_dir::PROTOCOLS_DIR_VAR)
        .filter(|v| !v.is_empty())
        .map(|_| crate::protocols_dir::PROTOCOLS_DIR_VAR)
}

/// The Protocol folder a door row's id names, when it names a Protocol's `arcform.yaml` on disk:
/// the folder whose run records the row's run state is read from. A shipped start's id names none.
fn protocol_dir_of(id: &str) -> Option<PathBuf> {
    if crate::starts::find(id).is_some() {
        return None;
    }
    let path = std::path::Path::new(id);
    (path
        .file_name()
        .is_some_and(|n| n == arc::spec::MANIFEST_FILENAME)
        && path.is_file())
    .then(|| path.parent().map(std::path::Path::to_path_buf))
    .flatten()
}

/// The words over one half of the door's Protocols section, Recents or the tree: quieter than the
/// section's own heading, which they sit under.
fn door_part_heading(ui: &mut egui::Ui, name: &str, sem: &semantic::Semantic) {
    ui.label(
        egui::RichText::new(name)
            .text_style(egui::TextStyle::Small)
            .color(chrome::colour(sem.text.muted)),
    );
    ui.add_space(spacing::SPACE_2);
}

/// One group of the door's tree: a folder's glyph and its name, set in by its depth. Not
/// clickable: organising Protocols is the Finder's, and the door shows what it holds.
fn door_group_row(
    ui: &mut egui::Ui,
    width: f32,
    depth: usize,
    name: &str,
    sem: &semantic::Semantic,
) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(width, PROTOCOL_ROW_HEIGHT), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let ink = chrome::colour(sem.text.secondary);
    let left = rect.min.x + spacing::SPACE_4 + tree_indent(depth);
    let glyph = spacing::SPACE_6;
    let mid = rect.center().y;
    if let Some(folder) = meridian_egui::Icon::by_name("folder") {
        folder.paint(
            &painter,
            egui::Rect::from_min_size(
                egui::pos2(left, mid - glyph / 2.0),
                egui::vec2(glyph, glyph),
            ),
            ink,
        );
    }
    let text = painter.layout(
        name.to_string(),
        ui_font(),
        ink,
        (width - (left - rect.min.x) - glyph - spacing::ICON_LABEL_GAP).max(spacing::SPACE_9),
    );
    painter.galley(
        egui::pos2(
            left + glyph + spacing::ICON_LABEL_GAP,
            mid - text.size().y / 2.0,
        ),
        text,
        ink,
    );
}

/// The line of a run's `log` that says what went wrong: the first that mentions an error, else
/// the first with anything on it, else words saying the run printed nothing.
pub(crate) fn first_error_line(log: &str) -> &str {
    let mut lines = log.lines().map(str::trim).filter(|l| !l.is_empty());
    log.lines()
        .map(str::trim)
        .find(|l| l.to_lowercase().contains("error"))
        .or_else(|| lines.next())
        .unwrap_or("it printed nothing")
}

/// The Protocol folder a front-door row's id names, when it names one the window would rename: an
/// own-files Protocol on disk, of one source or of a model, as the title band's name field
/// renames. A row is remembered by the Protocol's `arcform.yaml`, or by its folder.
fn door_row_dir(id: &str) -> Option<PathBuf> {
    let path = std::path::Path::new(id);
    let dir = if path
        .file_name()
        .is_some_and(|n| n == arc::spec::MANIFEST_FILENAME)
    {
        path.parent()?
    } else {
        path
    };
    (crate::own_files::own_protocol_dir(dir).is_some()
        || crate::own_files::one_source_protocol_dir(dir).is_some()
        || crate::own_files::empty_protocol_dir(dir).is_some())
    .then(|| dir.to_path_buf())
}

/// Whether a recorded recent is something this build can reopen — the filter
/// that keeps the front door from drawing a row whose click does nothing.
///
/// Two ways it can be: a shipped starting point this binary still carries, or a
/// saved Protocol still on disk. A start id this build no longer ships and a
/// file that has been deleted or moved both fail it, and a shorter list is a
/// better answer than a dead row.
fn reopenable(id: &str) -> bool {
    crate::starts::find(id).is_some() || std::path::Path::new(id).is_file()
}

/// The id a document opened from a **path** is remembered and looked up under:
/// that path made absolute against the working directory it was named from.
///
/// The layout outlives the process and the working directory does not. A path
/// kept as it was spelled — `../data/arcform.yaml` — resolves against the
/// directory the next launch starts in, where [`reopenable`] found no file and
/// the saved Protocol lost its row on the door it was saved to reach:
/// `a_protocol_saved_over_a_relative_path_reopens_from_a_third_directory` in
/// `tests/saved_protocol_working_directory.rs` drives that launch.
///
/// Absolute and not canonical: [`std::path::absolute`] joins the working
/// directory without following links, so a directory reached through a link
/// keeps the name the reader gave it, and an absolute path with no `.`, `..`
/// or doubled separator in it comes back unchanged. A path with no working
/// directory to resolve against is kept as spelled.
///
/// A `..` is folded away as well, which [`std::path::absolute`] does not do:
/// `../data/arcform.yaml` named from `<root>/launch` is
/// `<root>/data/arcform.yaml`, and left as `<root>/launch/../data/arcform.yaml`
/// it names the file while `<root>/launch` exists and stops naming it once
/// that is removed — [`reopenable`] then finds no file — and is a second id for
/// the document when the next launch names it from another directory, where the
/// row and the layout saved under the first are not found.
/// [`fold_parent_dirs`] says how.
fn remembered_id(path: &str) -> String {
    std::path::absolute(path).map_or_else(
        |_| path.to_string(),
        |absolute| fold_parent_dirs(&absolute).to_string_lossy().into_owned(),
    )
}

/// `absolute` with each `.` and `..` folded into the components around it,
/// without resolving a link.
///
/// A `..` drops the component before it, except after a link: `link/..` is
/// the parent of where `link` points, not the directory `link` sits in, so
/// dropping `link` would name a different directory from the one the operating
/// system reaches. There the link is resolved first and its target's parent is
/// dropped, so a directory reached through a link keeps its spelled name
/// wherever a `..` does not cut through it. A `..` at the root is dropped, as
/// the operating system does.
fn fold_parent_dirs(absolute: &std::path::Path) -> PathBuf {
    let mut folded = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if folded.is_symlink() {
                    if let Ok(target) = std::fs::canonicalize(&folded) {
                        folded = target;
                    }
                }
                folded.pop();
            }
            other => folded.push(other),
        }
    }
    folded
}

/// The words a rail's selector strip offers its panes under — each pane's own
/// [`Subject`] title, so the strip and the pane cannot say different things
/// about the same pane.
fn pane_labels(labels: &[String]) -> Vec<&str> {
    labels.iter().map(String::as_str).collect()
}

// ---------------------------------------------------------------------------
// Drawing a region's occupant
// ---------------------------------------------------------------------------

/// Draw one pane of the protocol document into `body`, through the same
/// [`PaneChrome`] a dock would have used.
///
/// A no-op for a pane this build's tree does not carry: the tile is what
/// `pane_ui` addresses its focus and its item context by, and a pane with no
/// tile has no address.
#[allow(clippy::too_many_arguments)]
fn draw_protocol_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    protocol: &mut ProtocolView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    headed: &std::collections::HashSet<egui_tiles::TileId>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) {
    let mut key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(body);
    let mut behavior = PaneChrome::new(
        &mut protocol.doc,
        &mut protocol.items,
        mode,
        focused,
        headed,
        requests,
        affordances,
    );
    let _ = behavior.pane_ui(&mut child, tile, &mut key);
}

/// [`draw_protocol_pane`] over the chart document.
#[allow(clippy::too_many_arguments)]
fn draw_chart_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    headed: &std::collections::HashSet<egui_tiles::TileId>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) {
    let mut key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(body);
    let mut behavior = PaneChrome::new(
        &mut charts.doc,
        &mut charts.items,
        mode,
        focused,
        headed,
        requests,
        affordances,
    );
    let _ = behavior.pane_ui(&mut child, tile, &mut key);
}

/// [`draw_chart_pane`] for the canvas's one chart pane, whose header names
/// the node on the canvas: `head`'s crumbs, activities and size are folded
/// into the item's own subject, and what the header did is kept in `head`.
#[allow(clippy::too_many_arguments)]
fn draw_canvas_chart_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    headed: &std::collections::HashSet<egui_tiles::TileId>,
    head: &mut CanvasHeader<'_>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) {
    charts
        .doc
        .set_plot_placements(wide_hero_placements_for(&charts.doc, true));
    if charts.doc.sync_grid_scales(None) {
        ui.ctx().request_repaint();
    }
    let mut key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(body);
    let mut behavior = PaneChrome::new(
        &mut charts.doc,
        &mut charts.items,
        mode,
        focused,
        headed,
        requests,
        affordances,
    )
    .with_node_header(key, head.header.clone());
    let _ = behavior.pane_ui(&mut child, tile, &mut key);
    // The behaviour has already queued an activity the header was asked for.
    head.drawn = behavior.header_drawn().cloned();
}

// ---------------------------------------------------------------------------
// The canvas's pane group: the map pane, and the grid pane beside it
// ---------------------------------------------------------------------------

/// The gap between two panes of the canvas's pane group, in logical points.
///
/// [`brightfield_workbench::behavior::TILE_GAP`] — the hairline `egui_tiles`
/// leaves between two sibling tiles — because these two panes are siblings in
/// the same sense, and a group drawn by the shell that seamed differently from
/// one drawn by the dock would read as two different kinds of pane.
pub const CANVAS_PANE_GAP: f32 = brightfield_workbench::behavior::TILE_GAP;

/// The header the canvas's node pane draws, and what it did once drawn: the
/// node's crumbs, activities and size going in, the header's clicks and rects
/// coming out.
struct CanvasHeader<'a> {
    /// What the header says of the node.
    header: &'a NodeHeader,
    /// What it did, once the pane carrying it has drawn.
    drawn: Option<chrome::HeaderDrawn>,
}

impl CanvasHeader<'_> {
    /// Fold the node's header into `subject`.
    fn apply(&self, subject: Subject) -> Subject {
        self.header.apply(subject)
    }

    /// Keep what the header did, and queue an activity it was asked for.
    fn keep(&mut self, drawn: chrome::HeaderDrawn, requests: &mut Vec<Request>) {
        if let Some(verb) = drawn.activity {
            requests.push(Request::VerbByPointer(verb));
        }
        self.drawn = Some(drawn);
    }
}

/// What `split-canvas` says when the canvas holds nothing it can split: the
/// split pairs a chart with the rows it reads, and neither is on the canvas.
/// It is the sentence Split's declared need says, greyed on the palette and
/// the menus and said by a refused key.
pub const SPLIT_NEEDS: &str = "Split needs a table and the chart that reads it on the canvas.";

/// One pane of the canvas's pane group, as it was drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasPane {
    /// What the pane is, for a test and for a failure message: `"map"` and
    /// `"grid"` for the two the group lays out, `"grid"` again for the one
    /// pane a canvas holding a node's grid view draws instead.
    pub name: &'static str,
    /// The activity the pane shows: Chart for the hero, Grid for the rows.
    pub activity: crate::node_activity::NodeActivity,
    /// The pane's outer rect, in window-space logical points.
    pub rect: egui::Rect,
    /// The header band `pane_frame` drew at its head.
    pub header: egui::Rect,
    /// The content rect below that band and inside the pane's own inset — the
    /// box the picture is drawn in.
    pub body: egui::Rect,
}

/// What the canvas drew in one frame, as panes.
///
/// Two for the pane group a generated dashboard is drawn as, one for a canvas
/// holding a node's grid view, and empty for a canvas drawing one picture
/// through the item's own chrome — which is what a document that is one chart
/// gets. Recorded rather than declared: whether a pane drew a header band is a
/// fact about a frame, and a test that read it off the arrangement would be
/// asserting the declaration against itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasPanes {
    /// The panes, in the order the frame laid them out: for the group, the map
    /// pane then the grid pane beside it; for a node's grid view, the one pane
    /// holding it.
    pub panes: Vec<CanvasPane>,
    /// The note at the trailing end of the grid pane's header band — what it
    /// said and where it drew — on a frame where some column of the table was
    /// off screen. `None` on a frame where the grid fitted.
    pub rows_note: Option<(egui::Rect, String)>,
    /// The composed page's rect as it reached the screen, scroll included —
    /// what the map pane and the grid pane clip their share of.
    pub page: Option<egui::Rect>,
    /// What each pane's node header drew, in the order of [`Self::panes`],
    /// on a frame where the canvas was split: each pane of a split carries
    /// its own crumbs and switcher. Empty on any other frame, whose one node
    /// header is [`MeridianApp::pane_header`].
    pub headers: Vec<chrome::HeaderDrawn>,
}

impl CanvasPanes {
    /// One pane by name.
    #[must_use]
    pub fn pane(&self, name: &str) -> Option<&CanvasPane> {
        self.panes.iter().find(|p| p.name == name)
    }

    /// The pane showing `activity`, when one does.
    #[must_use]
    pub fn pane_showing(
        &self,
        activity: crate::node_activity::NodeActivity,
    ) -> Option<&CanvasPane> {
        self.panes.iter().find(|p| p.activity == activity)
    }
}

/// **The share of the canvas the hero pane takes on a fresh open**: half of
/// it, the grid pane taking the other half.
///
/// An even split because neither pane is the other's margin. The hero is the
/// picture the file is read through and the grid is the rows that picture is
/// of, and a reader moves between them rather than glancing at one — so the
/// opening state offers no opinion and the edge between them is draggable
/// from there.
///
/// The number itself is `brightfield_workbench`'s, the way [`CANVAS_PANE_GAP`]
/// is: the layout file's `canvas_split` needs it as its serde default and that
/// crate cannot see this one. One number, named on both sides of the boundary.
pub const EVEN_CANVAS_SPLIT: f32 = brightfield_workbench::persist::EVEN_CANVAS_SPLIT;

/// **Minimum width of a grid pane in `Rows` layout (in logical points)** at
/// which the column list sits along the pane's trailing edge beside the rows.
pub const SIDE_LIST_FROM: f32 = 900.0;

/// **Width (in logical points) of the side column list** drawn along the
/// trailing edge of a wide `Rows` grid pane.
pub const SIDE_LIST_WIDTH: f32 = 340.0;

/// **The narrowest either canvas pane is dragged to**, in logical points.
///
/// Stated as the pane's own chrome plus a content width rather than as a round
/// number, so a change to the frame moves the floor with it: a pane's frame
/// takes [`chrome::pane_content_inset`] off each side, and `SPACE_9` is what
/// is left between them for the pane to draw in. Below this the grid pane's
/// header band has no room for its switch and the hero has none for a chart,
/// so the drag stops here rather than letting either pane be dragged shut —
/// a pane a reader cannot see is a pane they cannot drag back.
fn min_canvas_pane_width() -> f32 {
    2.0f32.mul_add(chrome::pane_content_inset(), spacing::SPACE_9)
}

/// **The split a drag to `edge_x` writes**, as the hero's share of the room
/// the pane gap leaves — the inverse of [`canvas_pane_rects`], clamped so
/// neither pane goes below [`min_canvas_pane_width`].
///
/// `edge_x` is the **centre of the gap**, which is where the grab zone is
/// centred and therefore where the pointer thinks the edge is; the hero's
/// width is that less half a gap. Taking it as the hero's right edge instead
/// would move the boundary half a point away from the pointer on the first
/// frame of every drag.
///
/// The floor is itself clamped to half the room, so a canvas narrower than two
/// floors still yields a split inside `0..1` rather than an inverted range for
/// `clamp` to panic on.
fn canvas_split_at(body: egui::Rect, edge_x: f32) -> f32 {
    let room = (body.width() - CANVAS_PANE_GAP).max(2.0);
    let floor = min_canvas_pane_width().min(room / 2.0);
    let hero = (edge_x - CANVAS_PANE_GAP / 2.0 - body.left()).clamp(floor, room - floor);
    hero / room
}

/// **The drag on the edge between the two canvas panes**, run after both panes
/// have drawn — the split to use from the next frame on.
///
/// Returns `split` unchanged on a frame nobody is dragging, so the caller
/// assigns unconditionally and a quiet frame writes back the number it was
/// given. That matters beyond tidiness: the split is in the layout file, and a
/// value that differed from itself frame to frame would mark the layout dirty
/// on every idle frame and rewrite the file for the rest of the session.
///
/// # Why the interaction is registered last
///
/// egui resolves overlapping interactions in favour of the widget registered
/// later, and the grab zone is [`egui::style::Interaction::resize_grab_radius_side`]
/// wide on each side of a one-point gap — wider than the gap, so it laps over
/// each pane's frame. Registered before the panes it would be the pane
/// contents that lapped over it. It does not reach either pane's *content*:
/// the frame takes [`chrome::pane_content_inset`] off each side, which is
/// wider than the radius, so a press that lands on a chart is a press on the
/// chart.
///
/// The same grab radius `egui_tiles` uses for the splitters in the rest of the
/// window, read off the style rather than typed, so this edge and the rail
/// beside it are grabbed from the same distance — which is the whole of what
/// "configurable like panes in other IDEs" asks for.
fn drag_canvas_split(ui: &mut egui::Ui, body: egui::Rect, split: f32) -> f32 {
    let rects = canvas_pane_rects(body, split);
    let x = egui::lerp(rects.hero.right()..=rects.grid.left(), 0.5);
    let grab = ui.style().interaction.resize_grab_radius_side;
    let zone = egui::Rect::from_center_size(
        egui::pos2(x, body.center().y),
        egui::vec2(2.0 * grab, body.height()),
    );
    let response = ui.interact(zone, ui.id().with("canvas-split"), egui::Sense::drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if !response.dragged() {
        return split;
    }
    // The pointer's own position, not the accumulated delta: a delta
    // integrated frame by frame drifts away from the cursor as soon as the
    // clamp holds one end, and the edge then lags the pointer by however far
    // past the floor it was pushed.
    ui.ctx()
        .pointer_interact_pos()
        .map_or(split, |at| canvas_split_at(body, at.x))
}

/// The two outer rects of the canvas's pane group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasPaneRects {
    /// The hero pane: the canvas's leading share, at its full height.
    pub hero: egui::Rect,
    /// The grid pane: the rest of the canvas, at its full height.
    pub grid: egui::Rect,
}

/// **The pane group's two outer rects inside `body`** — the hero pane, then
/// the grid pane beside it, both at the canvas's full height, `split` of the
/// room between them going to the hero.
///
/// One function for both of the grid's layouts, and that is the arrangement
/// rather than an economy: throwing the switch changes what the grid pane
/// *draws* and moves no edge at all, so a reader who has dragged the boundary
/// keeps it where they put it across the throw.
///
/// **The gap comes off the room before the share, not out of one pane.** The
/// two panes stand [`CANVAS_PANE_GAP`] apart, so an even split of `body`
/// itself would give the hero half of a width the grid pane cannot have; the
/// share is taken of what the gap leaves, which is what makes
/// [`EVEN_CANVAS_SPLIT`] draw two panes of the same width rather than two
/// within a gap of each other.
///
/// **Rounded to a whole logical point**, because this edge is a pane's own
/// side frame: a hairline stroked at a fractional x is antialiased across two
/// device columns at neither's full strength, and the pane beside it starts
/// half a pixel into the gap. `the_pane_group_clips_the_page_to_the_panes_it_is_drawn_in`
/// reads that frame back off a capture and counts the columns it runs across.
///
/// `split` is clamped so that each pane keeps at least a point of width: the
/// drag that writes it has its own floor, and this one is the arithmetic's,
/// so a body narrower than two panes' floors still yields two rects rather
/// than an inverted one.
#[must_use]
pub fn canvas_pane_rects(body: egui::Rect, split: f32) -> CanvasPaneRects {
    let room = (body.width() - CANVAS_PANE_GAP).max(2.0);
    let hero_width = (split * room).round().clamp(1.0, room - 1.0);
    let edge = body.left() + hero_width;
    let hero = egui::Rect::from_min_max(body.min, egui::pos2(edge, body.bottom()));
    let grid = egui::Rect::from_min_max(egui::pos2(edge + CANVAS_PANE_GAP, body.top()), body.max);
    CanvasPaneRects { hero, grid }
}

/// The map pane's title: the hero, the columns it draws, and for a map the
/// projection it draws them through.
///
/// A coordinate pair reads as the map it is; any other hero is named by its
/// own column, because the pane holds that one column's picture and the column
/// name is the shortest thing that distinguishes it from the tiles beside it.
///
/// **The projection is named here, in the pane's header, and nowhere over the
/// picture.** A plot's data area takes no chrome ink: the map's caption used to
/// be a chip painted inside it, and wherever a chip sits inside the data area
/// some file's points sit under it. The name joins the axes the header already
/// names, and the row count the chip also said is the status band's.
/// `no_chrome_ink_is_drawn_inside_the_heros_data_area` reads the drawn frame
/// for it.
///
/// **The title follows the mapping, not the tile the generator drew.**
/// `mapping` is what the hero's plot binds to x and y now, as the shelf band
/// reads it. While x holds the pair's longitude and y its latitude the pane is
/// the map; when a column the shelf put on either takes it off the pair, the
/// picture is a dot plot of the two columns, and the title says so: `Dot plot ·
/// latitude × median_income`, y before x as the map's title has them. With no
/// mapping read — no live spec — the title is the generator's tile's.
pub(crate) fn map_pane_title(
    hero: Option<&crate::one_step::ColumnFacts>,
    mapping: Option<&ShelfChannels>,
) -> String {
    match hero {
        Some(facts) => match &facts.paired {
            Some(other) => match mapping.and_then(|m| off_the_pair(m, &facts.column, other)) {
                Some((y, x)) => format!("{DOT_PLOT} \u{b7} {y} \u{d7} {x}"),
                None => format!(
                    "Map \u{b7} {other} \u{d7} {} \u{b7} {}",
                    facts.column,
                    crate::chart_kinds::POINT_MAP_PROJECTION
                ),
            },
            None => facts.column.clone(),
        },
        None => "Map".to_string(),
    }
}

/// What a hero whose x and y are no longer the coordinate pair is called.
const DOT_PLOT: &str = "Dot plot";

/// **The hero pane's header**: [`map_pane_title`] over the spec drawn, ending
/// `as saved 14:02` while the Versions panel's cursor draws a saved version in
/// place of the chart, and `as closed unsaved 14:02` while it draws the chart a
/// window closed without saving, so the header does not name the picture as
/// the chart's own.
pub(crate) fn hero_pane_title(
    doc: &ChartDoc,
    hero: Option<&crate::one_step::ColumnFacts>,
) -> String {
    let title = map_pane_title(hero, hero_shelf_channels(doc).as_ref());
    match doc.shown_version() {
        Some((_, at, kind)) => format!(
            "{title} \u{b7} as {} {}",
            crate::versions::as_words(kind),
            doc.versions().time_words(at)
        ),
        None => title,
    }
}

/// What a close without saving says, and keeps nothing, in a window with no
/// Protocol behind it: the chart file whose versions it would key is beside a
/// Protocol.
pub const NO_PROTOCOL_TO_KEEP_BESIDE: &str =
    "this window has no Protocol to keep the chart's versions beside";

/// What `mapping` puts on y and on x, as the pane names them, when it does not
/// hold the pair — `lon` on x and `lat` on y — and `None` while it does.
fn off_the_pair<'a>(
    mapping: &'a ShelfChannels,
    lon: &str,
    lat: &str,
) -> Option<(&'a str, &'a str)> {
    let named = |binding: &'a Binding| match binding {
        Binding::Column(name) => name.as_str(),
        Binding::Expression => crate::shelf::AN_EXPRESSION,
        Binding::Unset => "none",
    };
    let on_pair = matches!(&mapping.x, Binding::Column(x) if x == lon)
        && matches!(&mapping.y, Binding::Column(y) if y == lat);
    (!on_pair).then(|| (named(&mapping.y), named(&mapping.x)))
}

/// Draw the hero pane's chart or draft four-square inside `map_body`.
#[allow(clippy::too_many_arguments)]
fn draw_hero_pane_body(
    ui: &mut egui::Ui,
    map_body: egui::Rect,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) {
    charts
        .doc
        .set_plot_placements(wide_hero_placements_for(&charts.doc, true));
    if charts.doc.set_column_stack(false) {
        ui.ctx().request_repaint();
    }
    if charts.doc.sync_grid_scales(None) {
        ui.ctx().request_repaint();
    }
    let tile_width =
        f32::from(u16::try_from(crate::dashboard::COLUMN_TILE_WIDTH).unwrap_or(u16::MAX));
    let gutter = f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
    charts.doc.set_page_widths(map_body.width(), tile_width);
    charts.doc.pane_views = Some(crate::app::PaneViews::sole(map_body));
    let laid = egui::Rect::from_min_size(
        map_body.min,
        egui::vec2(map_body.width() + gutter + tile_width, map_body.height()),
    );
    // **A draft nothing was picked or put on draws the four-square** under its
    // shelf, in place of its empty plot. A column the shelf previews draws the
    // chart instead, so the preview is seen.
    let previewing = charts.doc.shelf_preview().is_some();
    match charts.four_square.as_mut().filter(|_| !previewing) {
        Some(square) => {
            charts.cell_picked =
                crate::four_square::draw(ui, map_body, square, charts.doc.canvas_host(), mode);
        }
        None => draw_chart_body(
            ui,
            laid,
            map_body,
            charts,
            ws,
            item,
            mode,
            focused,
            requests,
            affordances,
        ),
    }
}

/// Notice shown over an unrun step's column list and chart rows explaining
/// that column brushing waits until the step has run.
const UNRUN_BRUSH_NOTICE: &str = "Run the step to brush its columns";

/// Message shown when preview column profiling is requested outside a
/// data-file Protocol.
const PREVIEW_REQUIRES_DATA_FILE: &str =
    "Brightfield reads the columns of a step's table in a Protocol made from a data file.";

/// Reserve a one-band notice strip at the top of `rect` and hand back `(band, rest)`.
fn split_unrun_notice_band(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let band_h = crate::panel_tiles::back_band_height().min(rect.height().max(0.0));
    let band = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width().max(0.0), band_h));
    let rest = egui::Rect::from_min_max(
        egui::pos2(rect.left(), band.bottom()),
        egui::pos2(
            rect.right().max(rect.left()),
            rect.bottom().max(band.bottom()),
        ),
    );
    (band, rest)
}

/// Paint [`UNRUN_BRUSH_NOTICE`] cleanly inside `band`, truncating rather than
/// spilling past the pane edge.
fn draw_unrun_brush_notice(ui: &egui::Ui, band: egui::Rect, mode: Mode) {
    if band.width() <= 0.0 || band.height() <= 0.0 {
        return;
    }
    let sem = semantic(mode.is_dark());
    let painter = ui.painter().with_clip_rect(band);
    painter.rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));
    painter.line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );
    let inner = band.shrink2(egui::vec2(spacing::SPACE_4, 0.0));
    if inner.width() <= 1.0 || inner.height() <= 1.0 {
        return;
    }
    let ink = chrome::colour(sem.text.secondary);
    let font = egui::FontId::proportional(meridian_design::typography::UI_SIZE - 1.0);
    let galley = crate::text_ink::fit(&painter, UNRUN_BRUSH_NOTICE, font, inner.width(), ink);
    let pos = egui::pos2(inner.left(), inner.center().y - galley.size().y * 0.5);
    painter.galley(pos, galley, ink);
}

/// Draw a wrapped muted status message inside an empty preview columns area.
fn draw_preview_pane_message(ui: &mut egui::Ui, area: egui::Rect, text: &str, mode: Mode) {
    if area.width() <= spacing::SPACE_4 * 2.0 || area.height() <= spacing::SPACE_4 * 2.0 {
        return;
    }
    let sem = semantic(mode.is_dark());
    let inner = area.shrink(spacing::SPACE_4);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(inner);
    child.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        )
        .wrap(),
    );
}

/// Apply pointer-wheel scroll over `area` within `[0.0, reach]` and mark
/// whether the scroll wheel belongs to the columns pane.
fn advance_pane_scroll(
    ui: &egui::Ui,
    area: egui::Rect,
    reach: f32,
    doc: &mut ChartDoc,
    scroll: &mut f32,
) {
    let over = ui.rect_contains_pointer(area);
    doc.wheel_taken = over;
    let latched = doc.gesture_latched;
    let wheel = if reach > 0.0 && over && !latched {
        ui.input(|i| i.smooth_scroll_delta.y)
    } else {
        0.0
    };
    if !latched {
        *scroll = (*scroll - wheel).clamp(0.0, reach);
    }
}

/// Clear transient chart-raster geometry on `doc` when drawing an unrun step's
/// preview so nothing from any background opening dashboard leaks into hit tests
/// or overlays.
fn clear_live_chart_surface(doc: &mut ChartDoc) {
    doc.raster_rect = None;
    doc.gesture_ink = None;
    doc.pane_views = None;
    doc.transposed_rows.clear();
    doc.rehomed_plots.clear();
}

/// Split a wide grid body into its leading rows rect, trailing side-list rect,
/// and 1pt divider x-coordinate.
fn split_rows_and_side_list(body: egui::Rect) -> (egui::Rect, egui::Rect, f32) {
    let side_rect = egui::Rect::from_min_max(
        egui::pos2(body.right() - SIDE_LIST_WIDTH, body.top()),
        body.max,
    );
    let divider_x = side_rect.left() - 0.5;
    let rows_rect = egui::Rect::from_min_max(
        body.min,
        egui::pos2((side_rect.left() - 1.0).max(body.left()), body.bottom()),
    );
    (rows_rect, side_rect, divider_x)
}

/// Paint the hairline separator between the rows table and the side column list.
fn draw_side_list_divider(ui: &egui::Ui, body: egui::Rect, divider_x: f32, mode: Mode) {
    let frame =
        crate::column_header::column_header_frame(crate::column_header::GridDensity::Row, mode);
    ui.painter().line_segment(
        [
            egui::pos2(divider_x, body.top()),
            egui::pos2(divider_x, body.bottom()),
        ],
        egui::Stroke::new(1.0, frame.rule),
    );
}

/// Layout and pane inputs for [`draw_side_list_in_rows_pane`].
struct SideListConfig<'a> {
    first_body: egui::Rect,
    laid_min: egui::Pos2,
    laid_clip: egui::Rect,
    side_rect: egui::Rect,
    hero_w: f32,
    from_x: f32,
    has_hero: bool,
    skip: usize,
    stack_columns: bool,
    carve_toolbar: bool,
    table: &'a [brightfield_engine::ColumnProfile],
}

/// Draw the brushable column list along the trailing edge of a wide `Rows` grid pane.
#[allow(clippy::too_many_arguments)]
fn draw_side_list_in_rows_pane(
    ui: &mut egui::Ui,
    config: SideListConfig<'_>,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    side_scroll: &mut f32,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    open_columns: &mut std::collections::BTreeSet<String>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> Option<crate::app::GridSort> {
    let tile_w = crate::column_rows::tile_width_for_width(config.side_rect.width());
    let toolbar_h = if config.carve_toolbar {
        crate::chart_item::ChartItem::header_height(&charts.doc, ui, config.from_x + tile_w, mode)
    } else {
        0.0
    };
    let list_area = egui::Rect::from_min_max(
        egui::pos2(
            config.side_rect.left(),
            (config.side_rect.top() + toolbar_h).min(config.side_rect.bottom()),
        ),
        config.side_rect.max,
    );
    let columns = columns_pane_profiles(&charts.doc, config.skip, config.table);
    let order = crate::column_order::ordered(&columns.profiles, sort);
    let reach = crate::column_list::list_scroll_reach(
        list_area.size(),
        &columns.profiles,
        &order,
        open_columns,
    );
    advance_pane_scroll(ui, config.side_rect, reach, &mut charts.doc, side_scroll);
    let mut plan = crate::column_list::plan_list_layout(
        list_area,
        &columns.profiles,
        &order,
        open_columns,
        *side_scroll,
    );
    plan.examples = crate::column_list::shows_examples_in(ui.ctx(), plan.heading_rect);
    let (rehomed, placements) =
        list_rehomed_and_placements(&charts.doc, config.has_hero, &columns.tile_indices, &plan);
    charts.doc.set_plot_placements(placements);
    if charts.doc.set_column_stack(config.stack_columns) {
        ui.ctx().request_repaint();
    }
    if charts
        .doc
        .sync_grid_scales(Some((scale, config.skip, config.table)))
    {
        ui.ctx().request_repaint();
    }
    draw_list_columns_pane(
        ui,
        config.first_body,
        config.laid_min,
        config.laid_clip,
        list_area,
        config.from_x,
        config.hero_w,
        charts,
        ws,
        item,
        mode,
        focused,
        *side_scroll,
        scale,
        sort,
        PreparedList {
            columns: &columns,
            plan: &plan,
            rehomed,
        },
        open_columns,
        true,
        requests,
        affordances,
    )
}

/// Draw the canvas as a **pane group**: the hero pane, and the grid pane
/// beside it drawing the table.
///
/// # One page, drawn in one of the two panes
///
/// The tiles the emitted spec declares beside the hero are not on screen in
/// this layout — they are the *transposed* layout's rows, and the header band
/// over the table states each column's distribution as a rug in the meantime.
/// So the page is laid out at the hero pane's own content width plus the
/// gutter and a tile, and clipped to the hero pane: the hero is composed at
/// exactly the room the pane has, and what the spec puts past it lands outside
/// the clip. [`crate::app::PaneViews::sole`] is the record of that, and it is
/// what keeps a press in the grid pane off a tile nobody can see.
///
/// Composed and clipped rather than removed from the spec, because the two
/// layouts share one live dashboard: dropping the tile column would re-lower
/// and re-query the whole page on every throw of the switch, and would
/// renumber the plots the transposed layout indexes its rows by.
///
/// # Why one composition and not two pictures
///
/// Every tile of a generated dashboard drives and reads one crossfilter
/// selection, and that selection lives in the one DuckDB session the one
/// composition holds. Two compositions would be two sessions and two
/// selections, so a brush on the map would stop reaching the histograms —
/// which is the thing the dashboard is for.
///
/// # What is vertical here
///
/// Nothing scrolls. The page is the hero and the hero is bounded to the pane
/// it is drawn in, so there is no column standing at a floor taller than the
/// canvas and no reach to move: [`crate::app::ChartDoc::set_min_page_height`]
/// is zero on this branch and the wheel stays the chart's own. The transposed
/// layout is where a stack of rows can outgrow its pane —
/// [`draw_transposed_pane_group`].
///
/// # The grid pane draws no part of the page
///
/// It draws the same DuckDB session read as rows — at the presenting plot's
/// `filterBy:` layer rather than at its ghost, and as a
/// [`RowsAudience::Reader`](brightfield_engine::RowsAudience::Reader) so that
/// the reading is self-excluded from no plot's contribution, which is what
/// makes a brush on the map narrow what it lists
/// (`the_grid_pane_lists_the_rows_the_brush_selects`). A pointer over it is
/// over no page, which is what [`crate::app::page_offset`] answers with
/// absence.
#[allow(clippy::too_many_arguments)]
fn draw_canvas_pane_group(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    table: &[brightfield_engine::ColumnProfile],
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    split: f32,
    layout: crate::app::GridLayout,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    side_scroll: &mut f32,
    side_list_drawn: &mut bool,
    open_columns: &mut std::collections::BTreeSet<String>,
    grid_here: bool,
    head: &mut CanvasHeader<'_>,
    grid_head: Option<&mut CanvasHeader<'_>>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> (
    CanvasPanes,
    Option<crate::app::GridLayout>,
    Option<crate::app::GridSort>,
) {
    // With the split closed the hero pane is the whole canvas — the grid
    // view's one pane, in reverse.
    let rects = if grid_here {
        canvas_pane_rects(body, split)
    } else {
        CanvasPaneRects {
            hero: body,
            grid: egui::Rect::NOTHING,
        }
    };
    let (map_rect, grid_rect) = (rects.hero, rects.grid);
    let hero = charts.doc.tile_columns().first().cloned();
    let map_subject = Subject::new(
        hero_pane_title(&charts.doc, hero.as_ref()),
        subject_icon(hero.as_ref()),
        brightfield_keys::BindingContext::Workspace,
    );
    let mut grid_subject = Subject::new(
        grid_pane_title(&charts.doc),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    if grid_here && !charts.doc.tile_columns().is_empty() {
        grid_subject = grid_subject.with_trailing_reserve(grid_trailing_reserve(
            ui,
            grid_head.as_deref(),
            false,
        ));
    }

    let map_subject = head.apply(map_subject);
    let (hero_body, hero_head) = pane_body_drawn(ui, map_rect, &map_subject, mode);
    head.keep(hero_head, requests);
    let map_body = carve_shelf_band(ui, hero_body, charts, table, &map_subject.title, mode);
    let map_pane = CanvasPane {
        name: "map",
        activity: crate::node_activity::NodeActivity::Chart,
        rect: map_rect,
        header: pane_header_of(map_rect, hero_body),
        body: map_body,
    };
    if !grid_here {
        draw_hero_pane_body(
            ui,
            map_body,
            charts,
            ws,
            item,
            mode,
            focused,
            requests,
            affordances,
        );
        let panes = CanvasPanes {
            panes: vec![map_pane],
            rows_note: None,
            page: charts.doc.raster_rect,
            headers: Vec::new(),
        };
        return (panes, None, None);
    }

    // The grid: the same session read as rows rather than as marks, in the
    // pane beside the hero, under its own node header when the canvas is
    // split. Framed ahead of a wide side list so its background fill lands
    // beneath any re-homed sparklines.
    let (grid_body, grid_right, grid_size_note) =
        grid_pane_body(ui, grid_rect, grid_subject, grid_head, requests, mode);
    let previewing = charts.doc.shelf_preview().is_some();
    let show_four_square = charts.four_square.is_some() && !previewing;
    let show_side_list = !show_four_square
        && !charts.doc.tile_columns().is_empty()
        && grid_body.width() >= SIDE_LIST_FROM;

    let picked_sort = if show_side_list {
        *side_list_drawn = true;
        let (rows_rect, side_rect, divider_x) = split_rows_and_side_list(grid_body);
        let gutter = f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
        let picked_sort = draw_side_list_in_rows_pane(
            ui,
            SideListConfig {
                first_body: map_body,
                laid_min: map_body.min,
                laid_clip: map_body.union(side_rect),
                side_rect,
                hero_w: map_body.width(),
                from_x: map_body.width() + gutter,
                has_hero: true,
                skip: 1,
                stack_columns: false,
                carve_toolbar: false,
                table,
            },
            charts,
            ws,
            item,
            mode,
            focused,
            side_scroll,
            scale,
            sort,
            open_columns,
            requests,
            affordances,
        );
        draw_side_list_divider(ui, grid_body, divider_x, mode);
        draw_chart_body(
            ui,
            rows_rect,
            rows_rect,
            charts,
            ws,
            DATA,
            mode,
            focused,
            requests,
            affordances,
        );
        picked_sort
    } else {
        draw_hero_pane_body(
            ui,
            map_body,
            charts,
            ws,
            item,
            mode,
            focused,
            requests,
            affordances,
        );
        draw_chart_body(
            ui,
            grid_body,
            grid_body,
            charts,
            ws,
            DATA,
            mode,
            focused,
            requests,
            affordances,
        );
        None
    };

    // The layout switch, at the trailing end of that pane's own band…
    let grid_header = pane_header_of(grid_rect, grid_body);
    let room = grid_trailing_room(grid_header, grid_right, grid_size_note);
    // A document with no tile column has no other layout to switch to, so
    // the switch is not drawn (see `MeridianApp::drawn_grid_layout`).
    let picked = if charts.doc.tile_columns().is_empty() {
        None
    } else {
        draw_grid_header_switches(ui, charts, room, layout, None, mode).0
    };
    // …and what the grid could not fit, inside what that control leaves of
    // the band. Read off the cells the table drew — this frame's — rather than
    // off the widths it was handed.
    let rows_note = grid_rows_note(
        ui,
        charts,
        room,
        grid_right,
        charts.doc.grid_layout_switch.as_ref().map(|s| s.rect),
        mode,
    );
    let panes = CanvasPanes {
        panes: vec![
            map_pane,
            CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect: grid_rect,
                header: grid_header,
                body: grid_body,
            },
        ],
        rows_note,
        page: charts.doc.raster_rect,
        headers: Vec::new(),
    };
    (panes, picked, picked_sort)
}

/// Paint the trailing off-screen column count in the grid pane's header band
/// when some columns did not fit on screen.
fn grid_rows_note(
    ui: &egui::Ui,
    charts: &ChartView,
    room: egui::Rect,
    grid_right: Option<f32>,
    switch: Option<egui::Rect>,
    mode: Mode,
) -> Option<(egui::Rect, String)> {
    let rows_band = band_less_switch(room, switch);
    charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map(|drawn| format!("{} of {} columns", drawn.on_screen(), drawn.columns))
        // Left out, as the lone grid's is, rather than drawn over its own
        // header's title, crumbs or switcher.
        .filter(|text| grid_right.is_none() || band_note_fits(ui, rows_band, text))
        .map(|text| (band_note(ui, rows_band, &text, mode), text))
}

/// Draw a live standalone chart split beside its rows: the chart pane in the
/// leading half through `draw_canvas_chart_pane`, and `DATA` in the trailing
/// half through `grid_pane_body` and `draw_chart_body`.
#[allow(clippy::too_many_arguments)]
fn draw_canvas_standalone_split(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    headed: &std::collections::HashSet<egui_tiles::TileId>,
    split: f32,
    head: &mut CanvasHeader<'_>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> CanvasPanes {
    let rects = canvas_pane_rects(body, split);
    draw_canvas_chart_pane(
        ui,
        rects.hero,
        charts,
        ws,
        item,
        mode,
        focused,
        headed,
        head,
        requests,
        affordances,
    );
    let chart_header = egui::Rect::from_min_size(
        rects.hero.min,
        egui::vec2(rects.hero.width(), chrome::header_band_height()),
    );
    let chart_body = egui::Rect::from_min_max(
        egui::pos2(rects.hero.left(), chart_header.bottom()),
        rects.hero.max,
    );

    let grid_subject = Subject::new(
        grid_pane_title(&charts.doc),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    let (grid_body, grid_right, grid_size_note) =
        grid_pane_body(ui, rects.grid, grid_subject, None, requests, mode);
    draw_chart_body(
        ui,
        grid_body,
        grid_body,
        charts,
        ws,
        DATA,
        mode,
        focused,
        requests,
        affordances,
    );
    let grid_header = pane_header_of(rects.grid, grid_body);
    let room = grid_trailing_room(grid_header, grid_right, grid_size_note);
    let rows_note = grid_rows_note(ui, charts, room, grid_right, None, mode);
    CanvasPanes {
        panes: vec![
            CanvasPane {
                name: "map",
                activity: crate::node_activity::NodeActivity::Chart,
                rect: rects.hero,
                header: chart_header,
                body: chart_body,
            },
            CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect: rects.grid,
                header: grid_header,
                body: grid_body,
            },
        ],
        rows_note,
        page: charts.doc.raster_rect,
        headers: Vec::new(),
    }
}

/// Number of rows shown in the transposed grid for `table` (or `tile_columns`
/// when unprofiled), excluding an unpaired hero column when `skip == 1`.
fn transposed_row_count(
    tile_columns: &[crate::one_step::ColumnFacts],
    table: &[brightfield_engine::ColumnProfile],
    skip: usize,
) -> usize {
    if table.is_empty() {
        return tile_columns.len().saturating_sub(skip);
    }
    let hero_col = (skip == 1)
        .then(|| {
            tile_columns
                .first()
                .filter(|c| c.paired.is_none())
                .map(|c| c.column.as_str())
        })
        .flatten();
    match hero_col {
        Some(hero) => table.iter().filter(|p| p.name != hero).count(),
        None => table.len(),
    }
}

struct PaneColumns {
    profiles: Vec<brightfield_engine::ColumnProfile>,
    tile_indices: Vec<Option<usize>>,
    /// 1-based sequence index in the source table for each profile.
    source_indices: Vec<usize>,
}

struct PreparedList<'a> {
    columns: &'a PaneColumns,
    plan: &'a crate::column_list::ListPlan,
    rehomed: Vec<Option<egui::Rect>>,
}

fn wide_hero_placements_for(
    doc: &ChartDoc,
    has_hero: bool,
) -> Option<Vec<crate::pipeline::PlotPlacement>> {
    if !doc.supports_plot_placements() {
        return None;
    }
    crate::pipeline::wide_hero_placements(doc.tile_columns().len(), has_hero)
}

fn columns_pane_profiles(
    doc: &ChartDoc,
    skip: usize,
    table: &[brightfield_engine::ColumnProfile],
) -> PaneColumns {
    let tiles = doc.tile_columns();
    if table.is_empty() {
        let paired_hero = tiles.first().is_some_and(|c| c.paired.is_some());
        let cap = tiles.len().saturating_sub(skip);
        let mut profiles = Vec::with_capacity(cap);
        let mut tile_indices = Vec::with_capacity(cap);
        let mut source_indices = Vec::with_capacity(cap);
        for (i, col) in tiles.iter().enumerate().skip(skip) {
            profiles.push(fallback_profile(col));
            tile_indices.push(Some(i));
            // A paired hero at plot 0 shares source columns with following tiles;
            // an unpaired hero consumes its own source slot ahead of later tiles.
            let seq = if skip == 1 && paired_hero { i } else { i + 1 };
            source_indices.push(seq);
        }
        return PaneColumns {
            profiles,
            tile_indices,
            source_indices,
        };
    }

    let hero_col = (skip == 1)
        .then(|| {
            tiles
                .first()
                .filter(|c| c.paired.is_none())
                .map(|c| c.column.as_str())
        })
        .flatten();
    let mut tile_by_col: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::with_capacity(tiles.len().saturating_sub(skip));
    for (i, c) in tiles.iter().enumerate().skip(skip) {
        tile_by_col.entry(c.column.as_str()).or_insert(i);
    }
    let mut profiles = Vec::with_capacity(table.len());
    let mut tile_indices = Vec::with_capacity(table.len());
    let mut source_indices = Vec::with_capacity(table.len());
    for (source_pos, profile) in table.iter().enumerate() {
        if hero_col.is_some_and(|h| h == profile.name) {
            continue;
        }
        profiles.push(profile.clone());
        tile_indices.push(tile_by_col.get(profile.name.as_str()).copied());
        source_indices.push(source_pos + 1);
    }
    PaneColumns {
        profiles,
        tile_indices,
        source_indices,
    }
}

struct PreparedColumnMeta<'a> {
    heading: Option<String>,
    glyph: crate::type_glyph::Glyph,
    is_histogram: bool,
    divisor: f64,
    omission: Option<&'a str>,
}

fn histogram_x_scale(
    plot: Option<&crate::pipeline::PlotHandle>,
    is_histogram: bool,
) -> Option<&brightfield_render::scale::Scale> {
    is_histogram
        .then(|| plot.and_then(|p| p.scales.get(brightfield_render::channel::Channel::X)))
        .flatten()
}

fn column_meta_facts<'a>(
    tile_idx: Option<usize>,
    tile_columns: &'a [crate::one_step::ColumnFacts],
    facts_map: &'a crate::column_header::ColumnBandFacts,
    name: &str,
) -> Option<&'a crate::one_step::ColumnFacts> {
    tile_idx
        .and_then(|idx| tile_columns.get(idx))
        .or_else(|| facts_map.get(name))
}

fn prepare_column_meta<'a>(
    profile: &brightfield_engine::ColumnProfile,
    tile_idx: Option<usize>,
    facts: Option<&'a crate::one_step::ColumnFacts>,
    catalogue: Option<&brightfield_engine::semantic::SchemaCatalogue>,
) -> PreparedColumnMeta<'a> {
    let coordinate = facts.is_some_and(|f| f.coordinate);
    let glyph = match catalogue {
        Some(_) => crate::type_glyph::glyph_for(
            &profile.semantic,
            &profile.type_name,
            catalogue,
            coordinate,
        ),
        None => {
            let label = match &profile.semantic {
                brightfield_engine::SemanticType::Labelled { label, .. } => Some(label.as_str()),
                _ => None,
            };
            crate::type_glyph::glyph_for_resolved(
                label,
                facts.and_then(|f| f.icon.as_deref()),
                &profile.type_name,
                coordinate,
            )
        }
    };
    PreparedColumnMeta {
        heading: facts.map(crate::one_step::ColumnFacts::header_name),
        glyph,
        is_histogram: facts
            .and_then(|f| f.tile.as_deref())
            .is_some_and(|t| t == crate::chart_kinds::BINNED_HISTOGRAM.as_str()),
        divisor: facts
            .and_then(|f| f.representation.scale.as_ref())
            .map_or(1.0, |s| s.divisor),
        omission: if tile_idx.is_none() {
            Some(facts.map_or("no tile", |f| f.because.as_str()))
        } else {
            None
        },
    }
}

fn build_list_placements(
    plot_len: usize,
    has_hero: bool,
    tile_indices: &[Option<usize>],
    plan: &crate::column_list::ListPlan,
) -> (Vec<Option<egui::Rect>>, Vec<crate::pipeline::PlotPlacement>) {
    let mut rehomed = vec![None; plot_len];
    let mut placements = vec![crate::pipeline::PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = crate::pipeline::PlotPlacement::Hero;
    }
    for item in &plan.items {
        let Some(Some(plot_idx)) = tile_indices.get(item.column_index).copied() else {
            continue;
        };
        if plot_idx >= plot_len {
            continue;
        }
        let target = if item.open {
            item.open_row_visible
                .then_some(item.open_tile_rect)
                .flatten()
                .map(|r| (r, crate::pipeline::PlotAppearance::Full))
        } else {
            // While the list shows example values, a closed line's sparkline
            // slot holds text, so its tile is placed nowhere.
            (item.line_visible && !plan.examples)
                .then_some((item.slots.spark, crate::pipeline::PlotAppearance::Sparkline))
        };
        if let Some((target_rect, appearance)) =
            target.filter(|(r, _)| r.width() >= 1.0 && r.height() >= 1.0)
        {
            rehomed[plot_idx] = Some(target_rect);
            placements[plot_idx] = crate::pipeline::PlotPlacement::Tile {
                width: target_rect.width(),
                height: target_rect.height(),
                appearance,
            };
        }
    }
    (rehomed, placements)
}

fn list_rehomed_and_placements(
    doc: &ChartDoc,
    has_hero: bool,
    tile_indices: &[Option<usize>],
    plan: &crate::column_list::ListPlan,
) -> (
    Vec<Option<egui::Rect>>,
    Option<Vec<crate::pipeline::PlotPlacement>>,
) {
    let plot_len = doc.composed.plots.len().max(doc.tile_columns().len());
    let (rehomed, placements) = build_list_placements(plot_len, has_hero, tile_indices, plan);
    (
        rehomed,
        doc.supports_plot_placements().then_some(placements),
    )
}

fn build_charts_placements(
    doc: &ChartDoc,
    has_hero: bool,
    tile_indices: &[Option<usize>],
    order: &[usize],
    rows_area: egui::Rect,
    scroll: f32,
) -> Option<Vec<crate::pipeline::PlotPlacement>> {
    if !doc.supports_plot_placements() {
        return None;
    }
    let plot_len = doc.tile_columns().len();
    if plot_len <= crate::pipeline::WIDE_GRID_TILE_LIMIT {
        return None;
    }
    let row_w = rows_area.width();
    let row_h = crate::column_rows::row_height_for_width(row_w);
    let mut placements = vec![crate::pipeline::PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = crate::pipeline::PlotPlacement::Hero;
    }
    for (pos, &col_idx) in order.iter().enumerate() {
        let Some(Some(plot_idx)) = tile_indices.get(col_idx).copied() else {
            continue;
        };
        if plot_idx >= plot_len {
            continue;
        }
        #[allow(clippy::cast_precision_loss)]
        let row_top = rows_area.top() + pos as f32 * row_h - scroll;
        let row_rect = egui::Rect::from_min_size(
            egui::pos2(rows_area.left(), row_top),
            egui::vec2(row_w, row_h),
        );
        if row_rect.intersects(rows_area) {
            let tile = crate::column_rows::row_slots(row_rect).tile;
            if tile.width() >= 1.0 && tile.height() >= 1.0 {
                placements[plot_idx] = crate::pipeline::PlotPlacement::Tile {
                    width: tile.width(),
                    height: tile.height(),
                    appearance: crate::pipeline::PlotAppearance::Full,
                };
            }
        }
    }
    Some(placements)
}

/// Shared columns-view list painter for both the split dashboard's grid pane and
/// the navigator spine's grid view.
#[allow(clippy::too_many_arguments)]
fn draw_list_columns_pane(
    ui: &mut egui::Ui,
    first_body: egui::Rect,
    laid_min: egui::Pos2,
    laid_clip: egui::Rect,
    pane_area: egui::Rect,
    from_x: f32,
    hero_w: f32,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    scroll: f32,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    prepared_list: PreparedList<'_>,
    open_columns: &mut std::collections::BTreeSet<String>,
    brush_enabled: bool,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> Option<crate::app::GridSort> {
    let PreparedList {
        columns,
        plan,
        rehomed,
    } = prepared_list;
    let profiles = &columns.profiles;
    let tile_indices = &columns.tile_indices;
    let source_indices = &columns.source_indices;

    let tile_w = crate::column_rows::tile_width_for_width(plan.list_area.width());
    charts.doc.set_page_widths(hero_w, tile_w);
    charts.doc.rehomed_plots = rehomed;
    charts.doc.pane_views = Some(crate::app::PaneViews {
        first: first_body,
        second: plan.list_area,
        by: scroll,
        from_x,
        split: crate::app::PaneSplit::Rehomed { lead: 0.0 },
    });
    let laid_h = if !first_body.is_positive() {
        (pane_area.max.y - laid_min.y).max(1.0)
    } else {
        first_body.height()
    };
    let laid = egui::Rect::from_min_size(laid_min, egui::vec2(from_x + tile_w, laid_h));
    draw_chart_body(
        ui,
        laid,
        laid_clip,
        charts,
        ws,
        item,
        mode,
        focused,
        requests,
        affordances,
    );

    let facts_map = charts.doc.column_facts();
    let tile_columns = charts.doc.tile_columns();
    let catalogue = charts.doc.catalogue();
    let prepared: Vec<PreparedColumnMeta<'_>> = profiles
        .iter()
        .zip(tile_indices)
        .map(|(profile, &tile_idx)| {
            let facts = column_meta_facts(tile_idx, tile_columns, &facts_map, &profile.name);
            prepare_column_meta(profile, tile_idx, facts, catalogue)
        })
        .collect();
    let mut tile_index = crate::column_list::TileIndex::new();
    for (((profile, &tile_idx), &source_idx), meta) in profiles
        .iter()
        .zip(tile_indices)
        .zip(source_indices)
        .zip(&prepared)
    {
        let plot = tile_idx.and_then(|idx| charts.doc.composed.plots.get(idx));
        #[allow(clippy::cast_possible_truncation)]
        let plot_x_start = plot.map(|p| p.layout.plot_x_start() as f32);
        tile_index.insert(
            profile.name.as_str(),
            crate::column_list::TileEntry {
                source_index: Some(source_idx),
                plot_index: tile_idx,
                heading: meta.heading.as_deref(),
                glyph: Some(meta.glyph),
                is_histogram: meta.is_histogram,
                plot_x_scale: histogram_x_scale(plot, meta.is_histogram),
                plot_x_start,
                divisor: meta.divisor,
                omission: meta.omission,
                static_bars: false,
            },
        );
    }

    let open_before = open_columns.clone();
    let list_draw = crate::column_list::draw_column_list_planned(
        ui,
        plan,
        profiles,
        &tile_index,
        open_columns,
        sort,
        scale,
        brush_enabled,
        mode,
    );
    let glyphs: Vec<crate::type_glyph::Glyph> = prepared.iter().map(|m| m.glyph).collect();
    record_column_list_draw(
        ui,
        &mut charts.doc,
        profiles,
        tile_indices,
        &glyphs,
        plan.list_area,
        sort,
        open_columns,
        &open_before,
        list_draw,
        mode,
    )
}

#[allow(clippy::too_many_arguments)]
/// Record painted list geometry, heading strip, open rows, and bands on `doc`.
fn record_column_list_draw(
    ui: &egui::Ui,
    doc: &mut ChartDoc,
    profiles: &[brightfield_engine::ColumnProfile],
    tile_indices: &[Option<usize>],
    glyphs: &[crate::type_glyph::Glyph],
    list_area: egui::Rect,
    sort: crate::app::GridSort,
    open_columns: &std::collections::BTreeSet<String>,
    open_before: &std::collections::BTreeSet<String>,
    list_draw: crate::column_list::ListDraw,
    mode: Mode,
) -> Option<crate::app::GridSort> {
    if *open_columns != *open_before {
        ui.ctx().request_repaint();
    }
    let profile_idx_by_name: std::collections::HashMap<&str, usize> = profiles
        .iter()
        .enumerate()
        .map(|(idx, p)| (p.name.as_str(), idx))
        .collect();
    let frame =
        crate::column_header::column_header_frame(crate::column_header::GridDensity::Row, mode);
    let mut drawn_bands = Vec::with_capacity(list_draw.drawn.lines.len());
    for line in &list_draw.drawn.lines {
        let Some(&idx) = profile_idx_by_name.get(line.column.as_str()) else {
            continue;
        };
        let profile = &profiles[idx];
        let tile_idx = tile_indices.get(idx).copied().flatten().unwrap_or(idx);
        let glyph = glyphs.get(idx).copied().unwrap_or(line.glyph);
        drawn_bands.push(band_drawn_of_list_line(
            tile_idx, profile, glyph, list_area, &frame, line,
        ));
    }
    doc.column_heading_strip = Some(list_draw.drawn.heading.clone());
    doc.transposed_rows = drawn_bands;
    doc.column_rows_drawn.clone_from(&list_draw.drawn.open_rows);
    doc.column_list_drawn = Some(list_draw.drawn);
    list_draw
        .outcome
        .clicked_sort
        .map(|field| crate::column_order::clicked(sort, field))
}

#[allow(clippy::too_many_arguments)]
/// Paint a non-brushing column list backed by static preview bars from `table`.
fn draw_preview_column_list(
    ui: &mut egui::Ui,
    scroll_hit_rect: egui::Rect,
    list_rect: egui::Rect,
    table: &PreviewTableProfile,
    doc: &mut ChartDoc,
    scroll: &mut f32,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    open_columns: &mut std::collections::BTreeSet<String>,
    mode: Mode,
) -> Option<crate::app::GridSort> {
    let profiles = &table.profiles;
    let meta = &table.meta;
    let order = crate::column_order::ordered(profiles, sort);
    let reach =
        crate::column_list::list_scroll_reach(list_rect.size(), profiles, &order, open_columns);
    advance_pane_scroll(ui, scroll_hit_rect, reach, doc, scroll);
    let mut plan =
        crate::column_list::plan_list_layout(list_rect, profiles, &order, open_columns, *scroll);
    plan.examples = crate::column_list::shows_examples_in(ui.ctx(), plan.heading_rect);
    let mut tile_index = crate::column_list::TileIndex::new();
    let mut glyphs = Vec::with_capacity(profiles.len());
    let mut tile_indices = Vec::with_capacity(profiles.len());
    for (idx, (profile, col_meta)) in profiles.iter().zip(meta.iter()).enumerate() {
        tile_indices.push(None);
        glyphs.push(col_meta.glyph);
        tile_index.insert(
            profile.name.as_str(),
            crate::column_list::TileEntry {
                source_index: Some(idx + 1),
                plot_index: None,
                heading: None,
                glyph: Some(col_meta.glyph),
                is_histogram: col_meta.is_histogram,
                plot_x_scale: None,
                plot_x_start: Some(spacing::SPACE_2),
                divisor: 1.0,
                omission: col_meta.omission.as_deref(),
                static_bars: true,
            },
        );
    }
    let open_before = open_columns.clone();
    let list_draw = crate::column_list::draw_column_list_planned(
        ui,
        &plan,
        profiles,
        &tile_index,
        open_columns,
        sort,
        scale,
        false,
        mode,
    );
    record_column_list_draw(
        ui,
        doc,
        profiles,
        &tile_indices,
        &glyphs,
        plan.list_area,
        sort,
        open_columns,
        &open_before,
        list_draw,
        mode,
    )
}

/// Carve and paint the chart rows' sortable heading strip, returning `(rows_area, picked_sort, effective_sort)`.
fn prepare_chart_rows_heading(
    ui: &mut egui::Ui,
    pane_area: egui::Rect,
    sort: crate::app::GridSort,
    mode: Mode,
    doc: &mut ChartDoc,
) -> (
    egui::Rect,
    Option<crate::app::GridSort>,
    crate::app::GridSort,
) {
    let heading_h = crate::column_rows::HEADING_HEIGHT.min(pane_area.height().max(0.0));
    let heading_rect = egui::Rect::from_min_size(
        pane_area.min,
        egui::vec2(pane_area.width().max(0.0), heading_h),
    );
    let rows_area = egui::Rect::from_min_max(
        egui::pos2(pane_area.left(), heading_rect.bottom()),
        egui::pos2(
            pane_area.right().max(pane_area.left()),
            pane_area.bottom().max(heading_rect.bottom()),
        ),
    );
    let (heading_drawn, clicked_field) = crate::column_rows::draw_heading_strip_recorded(
        ui,
        heading_rect,
        &crate::column_rows::SORT_FIELDS,
        sort,
        mode,
    );
    doc.column_heading_strip = Some(heading_drawn);
    let picked_sort = clicked_field.map(|field| crate::column_order::clicked(sort, field));
    let effective_sort = picked_sort.unwrap_or(sort);
    (rows_area, picked_sort, effective_sort)
}

/// Per-column inputs for painting a chart row in [`paint_chart_rows_list`].
struct ChartRowSpec<'a> {
    column_band_index: usize,
    profile: &'a brightfield_engine::ColumnProfile,
    heading: Option<String>,
    glyph: crate::type_glyph::Glyph,
    is_histogram: bool,
    has_tile_or_bars: bool,
    plot_x_scale: Option<&'a brightfield_render::scale::Scale>,
    plot_x_start: Option<f32>,
    divisor: f64,
    omission: Option<&'a str>,
    static_bars: bool,
}

#[allow(clippy::too_many_arguments)]
/// Paint visible chart rows in `order` and return `(transposed_rows, column_rows_drawn)`.
fn paint_chart_rows_list<'a>(
    ui: &mut egui::Ui,
    rows_area: egui::Rect,
    order: &[usize],
    row_rects: &[egui::Rect],
    cull_offscreen: bool,
    scale: crate::app::GridScale,
    mode: Mode,
    spec_of: impl Fn(usize) -> ChartRowSpec<'a>,
) -> (
    Vec<crate::column_header::ColumnBandDrawn>,
    Vec<crate::column_rows::ChartRowDrawn>,
) {
    let frame =
        crate::column_header::column_header_frame(crate::column_header::GridDensity::Row, mode);
    let mut drawn_bands = Vec::with_capacity(order.len());
    let mut drawn_rows = Vec::with_capacity(order.len());
    let mut rows_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rows_area)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    rows_ui.shrink_clip_rect(rows_area);
    let row_clip = rows_ui.clip_rect();
    for (&col_idx, &row_rect) in order.iter().zip(row_rects) {
        if cull_offscreen && !row_rect.intersects(rows_area) {
            continue;
        }
        let spec = spec_of(col_idx);
        let resolved = if spec.has_tile_or_bars && spec.is_histogram {
            crate::grid_scale::resolve(scale, spec.profile.moments.as_ref())
        } else {
            crate::grid_scale::Resolved {
                scale: brightfield_spec::layout::ScaleType::Linear,
                note: None,
            }
        };
        let mut tile_rect_out = egui::Rect::NOTHING;
        let row_ctx = crate::column_rows::ChartRowContext {
            column: spec.profile,
            heading: spec.heading.as_deref(),
            glyph: spec.glyph,
            resolved: &resolved,
            plot_x_scale: spec.plot_x_scale,
            plot_x_start: spec.plot_x_start,
            divisor: spec.divisor,
            omission: spec.omission,
            static_bars: spec.static_bars,
        };
        let row_drawn = crate::column_rows::draw_chart_row_with(
            &mut rows_ui,
            row_rect,
            &row_ctx,
            &mut tile_rect_out,
            mode,
        );
        drawn_bands.push(band_drawn_of_receipt(
            spec.column_band_index,
            &spec.profile.name,
            spec.profile,
            spec.glyph,
            row_drawn.receipt_rect,
            row_clip,
            &frame,
            &row_drawn.receipt,
        ));
        drawn_rows.push(row_drawn);
    }
    (drawn_bands, drawn_rows)
}

/// Shared columns-view chart-row painter for both the split dashboard's grid
/// pane and the navigator spine's grid view.
#[allow(clippy::too_many_arguments)]
fn draw_charts_columns_pane(
    ui: &mut egui::Ui,
    first_body: egui::Rect,
    laid_min: egui::Pos2,
    laid_clip: egui::Rect,
    pane_area: egui::Rect,
    from_x: f32,
    hero_w: f32,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    scroll: f32,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    columns: &PaneColumns,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> Option<crate::app::GridSort> {
    let (rows_area, picked_sort, effective_sort) =
        prepare_chart_rows_heading(ui, pane_area, sort, mode, &mut charts.doc);

    let profiles = &columns.profiles;
    let tile_indices = &columns.tile_indices;
    let order = crate::column_order::ordered(profiles, effective_sort);
    let row_w = rows_area.width();
    let row_h = crate::column_rows::row_height_for_width(row_w);
    let tile_w = crate::column_rows::tile_width_for_width(row_w);
    let lead_w = if row_w < crate::receipt::RECEIPT_WIDTH + crate::column_rows::MIN_TILE_WIDTH {
        0.0
    } else {
        crate::receipt::RECEIPT_WIDTH
    };

    let plot_len = charts
        .doc
        .composed
        .plots
        .len()
        .max(charts.doc.tile_columns().len());
    let wide_table = charts.doc.supports_plot_placements()
        && charts.doc.tile_columns().len() > crate::pipeline::WIDE_GRID_TILE_LIMIT;
    let mut rehomed = vec![None; plot_len];
    let mut row_rects = Vec::with_capacity(order.len());
    for (pos, &col_idx) in order.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let row_top = rows_area.top() + pos as f32 * row_h - scroll;
        let row_rect = egui::Rect::from_min_size(
            egui::pos2(rows_area.left(), row_top),
            egui::vec2(row_w, row_h),
        );
        if !wide_table || row_rect.intersects(rows_area) {
            let slots = crate::column_rows::row_slots(row_rect);
            if let Some(plot_idx) = tile_indices[col_idx] {
                if plot_idx < rehomed.len() {
                    rehomed[plot_idx] = Some(slots.tile);
                }
            }
        }
        row_rects.push(row_rect);
    }

    charts.doc.set_page_widths(hero_w, tile_w);
    charts.doc.rehomed_plots = rehomed;
    charts.doc.pane_views = Some(crate::app::PaneViews {
        first: first_body,
        second: rows_area,
        by: scroll,
        from_x,
        split: crate::app::PaneSplit::Rehomed { lead: lead_w },
    });
    let laid_h = if !first_body.is_positive() {
        (pane_area.max.y - laid_min.y).max(1.0)
    } else {
        first_body.height()
    };
    let laid = egui::Rect::from_min_size(laid_min, egui::vec2(from_x + tile_w, laid_h));
    draw_chart_body(
        ui,
        laid,
        laid_clip,
        charts,
        ws,
        item,
        mode,
        focused,
        requests,
        affordances,
    );

    let (drawn_bands, drawn_rows) = {
        let facts_map = charts.doc.column_facts();
        let tile_columns = charts.doc.tile_columns();
        let catalogue = charts.doc.catalogue();
        let plots = &charts.doc.composed.plots;
        paint_chart_rows_list(
            ui,
            rows_area,
            &order,
            &row_rects,
            wide_table,
            scale,
            mode,
            |col_idx| {
                let profile = &profiles[col_idx];
                let tile_idx = tile_indices[col_idx];
                let facts = column_meta_facts(tile_idx, tile_columns, &facts_map, &profile.name);
                let meta = prepare_column_meta(profile, tile_idx, facts, catalogue);
                let plot = tile_idx.and_then(|idx| plots.get(idx));
                let plot_x_scale = histogram_x_scale(plot, meta.is_histogram);
                #[allow(clippy::cast_possible_truncation)]
                let plot_x_start = plot.map(|p| p.layout.plot_x_start() as f32);
                ChartRowSpec {
                    column_band_index: tile_idx.unwrap_or(0),
                    profile,
                    heading: meta.heading,
                    glyph: meta.glyph,
                    is_histogram: meta.is_histogram,
                    has_tile_or_bars: tile_idx.is_some(),
                    plot_x_scale,
                    plot_x_start,
                    divisor: meta.divisor,
                    omission: meta.omission,
                    static_bars: false,
                }
            },
        )
    };
    charts.doc.transposed_rows = drawn_bands;
    charts.doc.column_rows_drawn = drawn_rows;
    picked_sort
}

/// Draw an unrun step's column list or chart rows from its preview profile
/// without crossfilter brushing, alongside [`UNRUN_BRUSH_NOTICE`].
#[allow(clippy::too_many_arguments)]
fn draw_preview_columns_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    mode: Mode,
    title: &str,
    layout: crate::app::GridLayout,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    scroll: &mut f32,
    open_columns: &mut std::collections::BTreeSet<String>,
    preview_source: Option<&(ProfileKey, crate::typed_sql::TypedSource)>,
    head: Option<&mut CanvasHeader<'_>>,
    requests: &mut Vec<Request>,
) -> (
    CanvasPanes,
    Option<crate::app::GridLayout>,
    Option<crate::app::GridScale>,
    Option<crate::app::GridSort>,
) {
    let reserve_pts = grid_trailing_reserve(ui, head.as_deref(), true);
    let subject = Subject::new(
        title.to_string(),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    )
    .with_trailing_reserve(reserve_pts);
    let (grid_body, grid_right, grid_size_note) =
        grid_pane_body(ui, body, subject, head, requests, mode);

    charts.doc.grid_density = None;
    charts.doc.set_min_page_height(0.0);
    charts.doc.set_column_tile_height(None);
    clear_live_chart_surface(&mut charts.doc);

    let (notice_band, pane_area) = split_unrun_notice_band(grid_body);
    draw_unrun_brush_notice(ui, notice_band, mode);

    let read = match preview_source {
        Some((key, source)) => charts.column_profiles.read_profiles(
            key.clone(),
            source,
            &charts.doc.preview_hooks().beside_the_grid(),
            true,
            Some(ui.ctx().clone()),
        ),
        None => PreviewProfilesRead::Failed(PREVIEW_REQUIRES_DATA_FILE.to_string()),
    };

    let picked_sort = match read {
        PreviewProfilesRead::Reading => {
            draw_preview_pane_message(ui, pane_area, crate::data_grid::PREVIEW_READING, mode);
            charts.doc.wheel_taken = false;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(20));
            None
        }
        PreviewProfilesRead::Failed(why) => {
            charts.doc.wheel_taken = false;
            let mut inside = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(pane_area)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            inside.shrink_clip_rect(pane_area);
            let empty = brightfield_workbench::subject::EmptyState::new(
                brightfield_workbench::subject::Icon("table"),
                "Preview columns unavailable",
                why,
            );
            chrome::empty_state(&mut inside, &empty, mode);
            None
        }
        PreviewProfilesRead::Read(table) => {
            if layout == crate::app::GridLayout::List {
                draw_preview_column_list(
                    ui,
                    pane_area,
                    pane_area,
                    &table,
                    &mut charts.doc,
                    scroll,
                    scale,
                    sort,
                    open_columns,
                    mode,
                )
            } else {
                let reach = crate::column_rows::scroll_reach(
                    pane_area.width(),
                    pane_area.height(),
                    table.profiles.len(),
                );
                advance_pane_scroll(ui, pane_area, reach, &mut charts.doc, scroll);
                let (rows_area, picked_sort, effective_sort) =
                    prepare_chart_rows_heading(ui, pane_area, sort, mode, &mut charts.doc);
                let order = crate::column_order::ordered(&table.profiles, effective_sort);
                let row_w = rows_area.width();
                let row_h = crate::column_rows::row_height_for_width(row_w);
                let row_rects: Vec<egui::Rect> = (0..order.len())
                    .map(|pos| {
                        #[allow(clippy::cast_precision_loss)]
                        let row_top = rows_area.top() + pos as f32 * row_h - *scroll;
                        egui::Rect::from_min_size(
                            egui::pos2(rows_area.left(), row_top),
                            egui::vec2(row_w, row_h),
                        )
                    })
                    .collect();
                let wide_table = table.profiles.len() > crate::pipeline::WIDE_GRID_TILE_LIMIT;
                let (drawn_bands, drawn_rows) = paint_chart_rows_list(
                    ui,
                    rows_area,
                    &order,
                    &row_rects,
                    wide_table,
                    scale,
                    mode,
                    |col_idx| {
                        let profile = &table.profiles[col_idx];
                        let meta = &table.meta[col_idx];
                        ChartRowSpec {
                            column_band_index: col_idx,
                            profile,
                            heading: None,
                            glyph: meta.glyph,
                            is_histogram: meta.is_histogram,
                            has_tile_or_bars: meta.omission.is_none(),
                            plot_x_scale: None,
                            plot_x_start: Some(spacing::SPACE_2),
                            divisor: 1.0,
                            omission: meta.omission.as_deref(),
                            static_bars: meta.omission.is_none(),
                        }
                    },
                );
                charts.doc.transposed_rows = drawn_bands;
                charts.doc.column_rows_drawn = drawn_rows;
                picked_sort
            }
        }
    };

    let header = pane_header_of(body, grid_body);
    let room = grid_trailing_room(header, grid_right, grid_size_note);
    let (picked_layout, picked_scale) =
        draw_grid_header_switches(ui, charts, room, layout, Some(scale), mode);
    (
        CanvasPanes {
            panes: vec![CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect: body,
                header,
                body: grid_body,
            }],
            page: None,
            ..CanvasPanes::default()
        },
        picked_layout,
        picked_scale,
        picked_sort,
    )
}

/// Draw the non-brushing preview column list along the trailing edge of a wide
/// unrun-step `Rows` grid pane.
#[allow(clippy::too_many_arguments)]
fn draw_preview_side_list_in_rows_pane(
    ui: &mut egui::Ui,
    side_rect: egui::Rect,
    key: &ProfileKey,
    source: &crate::typed_sql::TypedSource,
    charts: &mut ChartView,
    mode: Mode,
    side_scroll: &mut f32,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    open_columns: &mut std::collections::BTreeSet<String>,
) -> Option<crate::app::GridSort> {
    let (notice_band, list_area) = split_unrun_notice_band(side_rect);
    draw_unrun_brush_notice(ui, notice_band, mode);

    match charts.column_profiles.read_profiles(
        key.clone(),
        source,
        &charts.doc.preview_hooks().beside_the_grid(),
        true,
        Some(ui.ctx().clone()),
    ) {
        PreviewProfilesRead::Reading => {
            draw_preview_pane_message(ui, list_area, crate::data_grid::PREVIEW_READING, mode);
            charts.doc.wheel_taken = false;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(20));
            None
        }
        PreviewProfilesRead::Failed(why) => {
            draw_preview_pane_message(ui, list_area, &why, mode);
            charts.doc.wheel_taken = false;
            None
        }
        PreviewProfilesRead::Read(table) => draw_preview_column_list(
            ui,
            side_rect,
            list_area,
            &table,
            &mut charts.doc,
            side_scroll,
            scale,
            sort,
            open_columns,
            mode,
        ),
    }
}

/// **The canvas with the grid transposed**: the hero pane, and beside it one
/// row per tiled column carrying that column's own histogram and the numbers
/// the full band states.
///
/// # One page, two panes, and the same two rects
///
/// The same composition the untransposed layout draws — one session, one
/// selection, one texture — read through a [`crate::app::PaneViews`] whose
/// second view is the grid pane rather than a clip nobody sees. The tiles
/// stand to the right of the hero on the page, as they do in the source the
/// generator emitted, and the second view puts that part of the page at the
/// grid pane's leading edge, past the row's numbers. So a row's histogram is
/// the tile: its brush, its ghost and its scale switch are the ones the
/// composition already holds, moved, and nothing about them is
/// re-implemented here.
///
/// The two panes are [`canvas_pane_rects`]' two rects, the ones the other
/// layout draws in. Throwing the switch moves no edge.
///
/// # What the page is asked for
///
/// Two numbers, both written before the body is drawn because
/// [`crate::app::ChartDoc::reflow_to`] reads them on its way past. The hero is
/// declared as wide as the hero pane; each tile is declared as wide as
/// [`crate::column_rows::tile_width_for_width`] leaves beside
/// [`crate::receipt::RECEIPT_WIDTH`] (or the full row width when narrow). The
/// box offered is the hero, the gutter, and that tile width together.
///
/// The box is **wider than the hero pane**, and the clip is not: the page
/// reaches past the hero pane's right edge by a row's worth of histogram,
/// which is the part the pane beside it draws. `clip` is the two panes'
/// union, so nothing is painted outside them however wide the box is.
#[allow(clippy::too_many_arguments)]
fn draw_transposed_pane_group(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    table: &[brightfield_engine::ColumnProfile],
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    scroll: f32,
    split: f32,
    layout: crate::app::GridLayout,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    prepared_list: Option<(PaneColumns, Vec<usize>)>,
    open_columns: &mut std::collections::BTreeSet<String>,
    head: &mut CanvasHeader<'_>,
    grid_head: Option<&mut CanvasHeader<'_>>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> (
    CanvasPanes,
    Option<crate::app::GridLayout>,
    Option<crate::app::GridScale>,
    Option<crate::app::GridSort>,
) {
    let rects = canvas_pane_rects(body, split);
    let (map_rect, grid_rect) = (rects.hero, rects.grid);
    let hero = charts.doc.tile_columns().first().cloned();
    let map_subject = Subject::new(
        hero_pane_title(&charts.doc, hero.as_ref()),
        subject_icon(hero.as_ref()),
        brightfield_keys::BindingContext::Workspace,
    );
    let reserve_pts = grid_trailing_reserve(ui, grid_head.as_deref(), true);
    let grid_subject = Subject::new(
        grid_pane_title(&charts.doc),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    )
    .with_trailing_reserve(reserve_pts);
    let map_subject = head.apply(map_subject);
    let (hero_body, hero_head) = pane_body_drawn(ui, map_rect, &map_subject, mode);
    head.keep(hero_head, requests);
    let map_body = carve_shelf_band(ui, hero_body, charts, table, &map_subject.title, mode);
    // Framed before the page rather than after it, which is the opposite of
    // the untransposed layout's order and for the same reason: this pane draws
    // part of the page, so its fill and its header band have to be down before
    // the texture lands on them.
    let (grid_body, grid_right, grid_size_note) =
        grid_pane_body(ui, grid_rect, grid_subject, grid_head, requests, mode);

    let gutter = f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
    let from_x = map_body.width() + gutter;
    let picked_sort = if layout == crate::app::GridLayout::List {
        let (columns, order) = prepared_list.unwrap_or_else(|| {
            let columns = columns_pane_profiles(&charts.doc, 1, table);
            let order = crate::column_order::ordered(&columns.profiles, sort);
            (columns, order)
        });
        let mut plan = crate::column_list::plan_list_layout(
            grid_body,
            &columns.profiles,
            &order,
            open_columns,
            scroll,
        );
        plan.examples = crate::column_list::shows_examples_in(ui.ctx(), plan.heading_rect);
        let (rehomed, placements) =
            list_rehomed_and_placements(&charts.doc, true, &columns.tile_indices, &plan);
        charts.doc.set_plot_placements(placements);
        if charts.doc.sync_grid_scales(Some((scale, 1, table))) {
            ui.ctx().request_repaint();
        }
        draw_list_columns_pane(
            ui,
            map_body,
            map_body.min,
            map_body.union(grid_body),
            grid_body,
            from_x,
            map_body.width(),
            charts,
            ws,
            item,
            mode,
            focused,
            scroll,
            scale,
            sort,
            PreparedList {
                columns: &columns,
                plan: &plan,
                rehomed,
            },
            open_columns,
            true,
            requests,
            affordances,
        )
    } else {
        let heading_h = crate::column_rows::HEADING_HEIGHT.min(grid_body.height());
        let rows_area = egui::Rect::from_min_max(
            egui::pos2(grid_body.left(), grid_body.top() + heading_h),
            grid_body.max,
        );
        let columns = columns_pane_profiles(&charts.doc, 1, table);
        let order = crate::column_order::ordered(&columns.profiles, sort);
        let charts_placements = build_charts_placements(
            &charts.doc,
            true,
            &columns.tile_indices,
            &order,
            rows_area,
            scroll,
        );
        charts.doc.set_plot_placements(charts_placements);
        if charts.doc.sync_grid_scales(Some((scale, 1, table))) {
            ui.ctx().request_repaint();
        }
        draw_charts_columns_pane(
            ui,
            map_body,
            map_body.min,
            map_body.union(grid_body),
            grid_body,
            from_x,
            map_body.width(),
            charts,
            ws,
            item,
            mode,
            focused,
            scroll,
            scale,
            sort,
            &columns,
            requests,
            affordances,
        )
    };

    let grid_header = pane_header_of(grid_rect, grid_body);
    let room = grid_trailing_room(grid_header, grid_right, grid_size_note);
    let (picked, picked_scale) =
        draw_grid_header_switches(ui, charts, room, layout, Some(scale), mode);
    let panes = CanvasPanes {
        panes: vec![
            CanvasPane {
                name: "map",
                activity: crate::node_activity::NodeActivity::Chart,
                rect: map_rect,
                header: pane_header_of(map_rect, hero_body),
                body: map_body,
            },
            CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect: grid_rect,
                header: grid_header,
                body: grid_body,
            },
        ],
        // No table is drawn across, so there is no count of the columns that
        // fit in it to state. The switch stands at that end of the band
        // instead.
        rows_note: None,
        page: charts.doc.raster_rect,
        headers: Vec::new(),
    };
    (panes, picked, picked_scale, picked_sort)
}

fn fallback_profile(column: &crate::one_step::ColumnFacts) -> brightfield_engine::ColumnProfile {
    brightfield_engine::ColumnProfile {
        name: column.column.clone(),
        type_name: column.storage.clone(),
        non_null: column.rows.saturating_sub(column.nulls),
        nulls: column.nulls,
        distinct: column.moments.as_ref().map_or(0, |m| m.distinct),
        min: column.min.clone(),
        max: column.max.clone(),
        semantic: match &column.label {
            Some(label) => brightfield_engine::SemanticType::Labelled {
                label: label.clone(),
                confidence: 1.0,
                // The facts carry the invalid count, not the sample it was
                // read from, so it stands for a check of every value.
                check: if column.invalid > 0 {
                    brightfield_engine::semantic::ValueCheck::Checked {
                        checked: column.rows.saturating_sub(column.nulls),
                        failed: column.invalid,
                    }
                } else {
                    brightfield_engine::semantic::ValueCheck::NoConstraint
                },
            },
            // A column whose values contradict its type carries no label in
            // its facts, but its failed values still count against its share.
            None if column.invalid > 0 => brightfield_engine::SemanticType::Unusable {
                label: String::new(),
                confidence: 0.0,
                checked: column.rows.saturating_sub(column.nulls),
                failed: column.invalid,
                first_failure: None,
            },
            None => brightfield_engine::SemanticType::NotAsked,
        },
        moments: column.moments.clone(),
        temporal: None,
        top: None,
        example: None,
    }
}

type BandRangeAndStats = (
    Option<(String, String)>,
    Option<crate::column_header::BandStats>,
    String,
    bool,
);

fn band_stats_and_range(profile: &brightfield_engine::ColumnProfile) -> BandRangeAndStats {
    let lines = crate::receipt::receipt_lines(profile);
    let val = |label: &str| -> String {
        lines
            .iter()
            .find(|(k, _)| *k == label)
            .map_or_else(String::new, |(_, v)| v.clone())
    };
    let (lo, hi) = crate::receipt::range_text(profile);
    let range = (!lo.is_empty() || !hi.is_empty()).then_some((lo, hi));
    let stats = profile
        .moments
        .as_ref()
        .map(|moments| crate::column_header::BandStats {
            mean: moments.mean,
            mean_text: format!("mean {}", val("mean")),
            median: moments.median,
            median_text: format!("median {}", val("median")),
            sd: moments.sd,
            sd_text: format!("sd {}", val("sd")),
            distinct: moments.distinct,
            distinct_text: format!("{} distinct", val("distinct")),
        });
    let type_text = crate::receipt::type_label(profile).to_owned();
    let is_labelled = matches!(
        profile.semantic,
        brightfield_engine::SemanticType::Labelled { .. }
    );
    (range, stats, type_text, is_labelled)
}

#[allow(clippy::too_many_arguments)]
fn band_drawn_of_receipt(
    column_index: usize,
    name: &str,
    profile: &brightfield_engine::ColumnProfile,
    glyph: crate::type_glyph::Glyph,
    cell: egui::Rect,
    clip: egui::Rect,
    frame: &crate::column_header::ColumnHeaderFrame,
    drawn: &crate::receipt::ReceiptDrawn,
) -> crate::column_header::ColumnBandDrawn {
    let valid_rect = drawn
        .entries
        .iter()
        .find(|(label, ..)| *label == "valid")
        .map_or(egui::Rect::NOTHING, |(_, _, lrect, vrect)| {
            lrect.union(*vrect)
        });
    let (range, stats, type_text, is_labelled) = band_stats_and_range(profile);
    crate::column_header::ColumnBandDrawn {
        column: column_index,
        parts: crate::column_header::BandParts {
            name: drawn.name_rect.unwrap_or(egui::Rect::NOTHING),
            kind: drawn.type_rect,
            missing: valid_rect,
        },
        name: name.to_owned(),
        glyph: glyph.name().to_string(),
        density: frame.density,
        title: None,
        title_rect: None,
        icon: None,
        cell,
        clip,
        extent: crate::receipt::receipt_extent(),
        valid: crate::receipt::valid_values(profile),
        invalid: crate::receipt::invalid_values(profile),
        missing: profile.nulls,
        validity: valid_rect,
        segments: [egui::Rect::NOTHING; 3],
        count_text: format!("{} valid", crate::receipt::valid_share_text(profile)),
        rug: None,
        rug_alphas: Vec::new(),
        range,
        range_rects: drawn.range_rects,
        leaf: Some(type_text.clone()),
        storage: (!is_labelled).then_some(type_text),
        type_rects: None,
        bars: Vec::new(),
        stats,
        stacked: drawn.stacked,
        distinct: None,
        distinct_text: None,
        distinct_rect: None,
    }
}

fn band_drawn_of_list_line(
    column_index: usize,
    profile: &brightfield_engine::ColumnProfile,
    glyph: crate::type_glyph::Glyph,
    clip: egui::Rect,
    frame: &crate::column_header::ColumnHeaderFrame,
    line: &crate::column_list::ListLineDrawn,
) -> crate::column_header::ColumnBandDrawn {
    let (range, stats, type_text, is_labelled) = band_stats_and_range(profile);
    crate::column_header::ColumnBandDrawn {
        column: column_index,
        parts: crate::column_header::BandParts {
            name: line.name_rect,
            kind: Some(line.glyph_rect),
            missing: line.valid_rect,
        },
        name: profile.name.clone(),
        glyph: glyph.name().to_string(),
        density: frame.density,
        title: None,
        title_rect: None,
        icon: None,
        cell: line.line_rect,
        clip,
        extent: line.line_rect.height(),
        valid: crate::receipt::valid_values(profile),
        invalid: crate::receipt::invalid_values(profile),
        missing: profile.nulls,
        validity: line.valid_rect,
        segments: [egui::Rect::NOTHING; 3],
        count_text: format!("{} valid", line.valid_text),
        rug: None,
        rug_alphas: Vec::new(),
        range,
        range_rects: None,
        leaf: Some(type_text.clone()),
        storage: (!is_labelled).then_some(type_text),
        type_rects: None,
        bars: Vec::new(),
        stats,
        stacked: line.line_rect.height(),
        distinct: None,
        distinct_text: None,
        distinct_rect: None,
    }
}

/// **The grid pane's frame beside the hero**, under `head` when the canvas is
/// split, and its content rect, with the right end of what the header drew at
/// its leading end: its title or crumbs, and its switcher.
fn grid_pane_body(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    subject: Subject,
    head: Option<&mut CanvasHeader<'_>>,
    requests: &mut Vec<Request>,
    mode: Mode,
) -> (egui::Rect, Option<f32>, Option<egui::Rect>) {
    let Some(head) = head else {
        let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
        return (body, drawn.leading_end(), drawn.size_note);
    };
    let subject = head.apply(subject);
    let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
    let right = drawn.leading_end();
    let size_note = drawn.size_note;
    head.keep(drawn, requests);
    (body, right, size_note)
}

/// **One pane's frame, the content rect it leaves, and what its header did** —
/// the pane group's two panes, in either arrangement, are drawn through this
/// one call, so a pane cannot acquire a frame the others do not have.
fn pane_body_drawn(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    subject: &Subject,
    mode: Mode,
) -> (egui::Rect, chrome::HeaderDrawn) {
    let mut pane = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let (body, drawn) = chrome::pane_frame_drawn(&mut pane, subject, true, mode);
    (body.max_rect(), drawn)
}

/// **The shelf band, carved out of the head of the hero pane's body**, and the
/// body that is left.
///
/// The band is [`BAND_HEIGHT`] high and the pane's width, directly under the
/// pane's header, and the hero's plot gives up that height: the rect handed back
/// is `body` with its top moved down by it, and the page is composed in that.
/// The header is derived from the body `pane_body_drawn` returned, not from this one,
/// so the band does not read as a taller header.
///
/// **The channels come from the hero's own plot**, the first the composition
/// placed, read out of the live spec. A document with no live dashboard behind it
/// (a shipped start, a capture's) has no spec to read and gets no band, as does a
/// window whose shelf is switched off: both hand `body` back whole.
fn carve_shelf_band(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    table: &[brightfield_engine::ColumnProfile],
    title: &str,
    mode: Mode,
) -> egui::Rect {
    charts.shelf.drawn = None;
    if !charts.shelf.enabled {
        return body;
    }
    let Some(channels) = hero_shelf_channels(&charts.doc) else {
        return body;
    };
    let height = BAND_HEIGHT.min(body.height());
    let band_rect = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), height));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let band = charts
        .shelf
        .band
        .get_or_insert_with(|| ShelfBand::new(channels.clone()));
    band.set_channels(channels.clone());
    // A cell marks what is set on its channel: the dot, and a scale that is not
    // linear. A hero with no spec to read from has nothing set to mark.
    let settings = hero_axis_settings(&charts.doc, &channels, table).unwrap_or_default();
    charts.doc.axis_row_values = crate::app::AxisRowValues::from_settings(&settings);
    band.set_settings(settings);
    // The cell says *preview* while the chart document draws a column it has
    // not kept, and only then: the document's preview is the one record of it.
    match charts.doc.shelf_preview() {
        Some((channel, column)) => band.set_preview(channel, column),
        None => band.clear_preview(),
    }
    charts.shelf.drawn = Some(band.show(&mut child, mode));
    // The axes are targets for the rest of this frame; `draw` clears the flag at
    // the head of the next.
    charts.doc.axis_targets_live = true;
    let open_channel = charts.shelf.list_state.map(|s| s.channel);
    charts.doc.colour_list_open = open_channel == Some(ShelfChannel::Colour);
    charts.doc.axis_list_open = match open_channel {
        Some(ShelfChannel::X) => Some(brightfield_render::channel::Channel::X),
        Some(ShelfChannel::Y) => Some(brightfield_render::channel::Channel::Y),
        _ => None,
    };
    charts.doc.shelf_list_state = charts.shelf.list_state;
    charts.doc.shelf_holds_keys = charts.shelf.holds;
    charts.shelf.tile = title.to_string();
    egui::Rect::from_min_max(egui::pos2(body.left(), body.top() + height), body.max)
}

/// What the hero's plot takes on the shelf's channels, read from the live spec
/// at the path the composition placed the hero at.
/// The hero's plot, as an index into the page's plots: the first the page
/// composes, which is the plot the band reads its channels from and the plot a
/// column the shelf's list previews or keeps is put on.
pub(crate) const HERO_PLOT: usize = 0;

pub(crate) fn hero_shelf_channels(doc: &ChartDoc) -> Option<ShelfChannels> {
    page_shelf_channels(doc.live_dashboard()?, &doc.composed)
}

/// [`hero_shelf_channels`], read from the page `live` and `composed` draw: the
/// page drawn, or the kept page a shelf preview replaced.
fn page_shelf_channels(
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
) -> Option<ShelfChannels> {
    let path = &composed.plots.get(HERO_PLOT)?.path;
    // A dashboard that names charts takes no edits, so it offers no shelf.
    if live.names_charts() {
        return None;
    }
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, path)?;
    ShelfChannels::of_plot(plot)
}

/// What the hero's axes and colour read on their settings lists, from the live
/// spec at the hero's path: the values the plot resolves to, with `channels`
/// saying what each axis holds, so a title can be told from the column's own
/// name.
///
/// The rows found by name are judged against the scales the hero was drawn
/// against, which the composed plot holds, so a row the render crate says does
/// not apply to the axis it drew carries its reason. Colour's are judged by the
/// same scales and by the marks the hero drew.
fn hero_axis_settings(
    doc: &ChartDoc,
    channels: &ShelfChannels,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<ChannelSettings> {
    page_axis_settings(doc, doc.live_dashboard()?, &doc.composed, channels, table)
}

/// [`hero_axis_settings`], read from the page `live` and `composed` draw.
fn page_axis_settings(
    doc: &ChartDoc,
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    channels: &ShelfChannels,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<ChannelSettings> {
    let hero = composed.plots.get(HERO_PLOT)?;
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, &hero.path)?;
    // Colour's auto pivot is read from the whole table's profile of its column.
    let moments = match &channels.colour {
        Binding::Column(name) => table
            .iter()
            .find(|p| &p.name == name)
            .and_then(|p| p.moments.as_ref()),
        _ => None,
    };
    // The format the rule gives each axis's column from its type, which a format row
    // holding exactly it reads as auto.
    let (x, y) = doc.rule_formats(HERO_PLOT, plot, channels);
    Some(
        ChannelSettings::of_plot_profiled(
            spec,
            plot,
            &hero.path,
            channels,
            &hero.scales,
            &hero.marks,
            moments,
        )
        .with_rule_formats(x.as_deref(), y.as_deref())
        .with_rows_past(hero.rows_past),
    )
}

/// Every Mosaic mark judged against the hero plot's current channels, column
/// types and projection, for the mark cell's list.
fn hero_offered_marks(
    doc: &ChartDoc,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<Vec<crate::shelf::ListMark>> {
    page_offered_marks(doc.live_dashboard()?, &doc.composed, table)
}

/// [`hero_offered_marks`], read from the page `live` and `composed` draw.
fn page_offered_marks(
    live: &crate::pipeline::LiveDashboard,
    composed: &Composed,
    table: &[brightfield_engine::ColumnProfile],
) -> Option<Vec<crate::shelf::ListMark>> {
    let hero = composed.plots.get(HERO_PLOT)?;
    let spec = live.spec();
    let plot = brightfield_spec::edit::plot_at_path(spec, &hero.path)?;
    Some(crate::shelf::offer_marks(plot, table))
}

/// Draw the grid pane's layout switch on `band`, record it on the document and
/// hand back the state a click picked this frame.
///
/// Recorded here rather than by the caller so the drawn record and the paint
/// are one statement — [`crate::app::LayoutSwitchDrawn`] — and written by
/// each of the two arrangements as it draws: a rect left standing from a
/// previous frame aims a click at a control that has moved.
/// `the_layout_switch_reads_its_two_states_and_takes_the_pane_both_ways`
/// clicks the record in both.
fn record_layout_switch(
    ui: &mut egui::Ui,
    charts: &mut ChartView,
    band: egui::Rect,
    layout: crate::app::GridLayout,
    mode: Mode,
) -> Option<crate::app::GridLayout> {
    let drawn = draw_layout_switch(ui, band, layout, mode);
    let picked = drawn.as_ref().and_then(|(_, picked)| *picked);
    charts.doc.grid_layout_switch = drawn.map(|(record, _)| record);
    picked
}

/// Draw the grid pane's scale switch (`auto · linear · log · symlog`) on
/// `band`, record it on the document, and return any choice clicked this frame.
fn record_grid_scale_switch(
    ui: &mut egui::Ui,
    charts: &mut ChartView,
    band: egui::Rect,
    scale: crate::app::GridScale,
    mode: Mode,
) -> Option<crate::app::GridScale> {
    let drawn = draw_grid_scale_switch(ui, band, scale, mode);
    let picked = drawn.as_ref().and_then(|(_, picked)| *picked);
    charts.doc.grid_scale_switch = drawn.map(|(record, _)| record);
    picked
}

/// Trailing header width (in logical points) reserved for the grid pane's
/// header switches and the node `size_note` when present, so breadcrumbs and
/// state notes truncate before running into them.
fn grid_trailing_reserve(
    ui: &egui::Ui,
    head: Option<&CanvasHeader<'_>>,
    include_scale: bool,
) -> u16 {
    let layout_words: Vec<&str> = crate::app::GridLayout::ALL
        .iter()
        .map(|l| l.word())
        .collect();
    let mut reserve = word_switch_width(ui, &layout_words) + 2.0 * spacing::SPACE_4;
    if include_scale {
        let scale_words: Vec<&str> = crate::app::GridScale::ALL
            .iter()
            .map(|s| s.word())
            .collect();
        reserve += word_switch_width(ui, &scale_words) + spacing::SPACE_3 + spacing::SPACE_4;
    }
    if let Some(note) = head.and_then(|h| h.header.size_note.as_deref()) {
        reserve += ui
            .painter()
            .layout_no_wrap(
                note.to_owned(),
                egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        reserve.clamp(0.0, f32::from(u16::MAX)).ceil() as u16
    }
}

/// Span of `header` between the leading header content and the trailing
/// `size_note` when drawn, clamped so `min.x <= max.x`.
fn grid_trailing_room(
    header: egui::Rect,
    leading_end: Option<f32>,
    size_note: Option<egui::Rect>,
) -> egui::Rect {
    let mut room = header;
    if let Some(note) = size_note {
        room.max.x = note.left().max(room.min.x);
    }
    if let Some(right) = leading_end {
        room.min.x = (right + spacing::SPACE_4).min(room.max.x);
    }
    room
}

/// Draw the grid pane's layout switch (`rows · list · charts`) and, when
/// `scale` is `Some`, its scale switch (`auto · linear · log · symlog`) at the
/// trailing end of `room`, returning whichever choices a click picked.
fn draw_grid_header_switches(
    ui: &mut egui::Ui,
    charts: &mut ChartView,
    room: egui::Rect,
    layout: crate::app::GridLayout,
    scale: Option<crate::app::GridScale>,
    mode: Mode,
) -> (
    Option<crate::app::GridLayout>,
    Option<crate::app::GridScale>,
) {
    let picked_layout = record_layout_switch(ui, charts, room, layout, mode);
    let picked_scale = scale.and_then(|active| {
        let layout_rect = charts.doc.grid_layout_switch.as_ref()?.rect;
        let scale_band = band_less_switch(room, Some(layout_rect));
        record_grid_scale_switch(ui, charts, scale_band, active, mode)
    });
    (picked_layout, picked_scale)
}

/// What is left of a header band once the layout switch has taken its trailing
/// end — the box [`band_note`] paints its readout into.
///
/// The note is right-aligned and the control stands where it used to start, so
/// without this the two are drawn into one place. `no_two_texts_are_drawn_into_one_place`
/// is the exercise that measures that class; this is the seam that keeps the
/// band out of it.
fn band_less_switch(band: egui::Rect, switch: Option<egui::Rect>) -> egui::Rect {
    match switch {
        Some(rect) => egui::Rect::from_min_max(
            band.min,
            egui::pos2(
                (rect.left() - spacing::SPACE_3).max(band.left()),
                band.bottom(),
            ),
        ),
        None => band,
    }
}

/// The header band a pane actually drew, derived from the content rect
/// [`brightfield_workbench::chrome::pane_frame`] handed back rather than from
/// the height it would have used.
///
/// A pane drawn with `header: false` has a content rect that starts one inset
/// below its own top, so this comes out zero-high and a test counting bands
/// sees the band that is not there. Deriving it from `header_band_height`
/// instead would report a band whatever was drawn.
fn pane_header_of(rect: egui::Rect, body: egui::Rect) -> egui::Rect {
    let bottom = (body.top() - chrome::pane_content_inset()).clamp(rect.top(), rect.bottom());
    egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), bottom))
}

/// Draw the canvas as **one pane holding the table's grid**: the view a reader
/// reaches by clicking `grid` under a node in the navigator rail.
///
/// The same `pane_frame` the group's two panes are drawn through, and the
/// same [`DATA`] item the group's grid pane draws — so this is that pane given
/// the whole canvas instead of half of it, reading the same engine session
/// at the same layer. It is not a second grid.
///
/// **What it carries that the grid pane does not** is the column header band
/// at its full density: the density follows the pane's place, and this is the
/// place with room for the finetype leaf, the storage type, a bar distribution
/// and the statistics. The density is written on the document before this is
/// called, because the item cannot see where it is drawing.
///
/// **And what it now shares with the grid pane** is the `N of M columns` note
/// at the trailing end of its own header band, through the same
/// [`band_note`]. The premise for leaving it out was that a grid with the
/// whole canvas usually fits the table; the full density's 128-point floor
/// puts nine columns at 1152 points before the scrollbar, which a 1440-point
/// window does not clear once the rails and the pane inset are taken out.
/// Where the columns do fit, the note is not reached:
/// `TableDrawn::some_column_is_off_screen` gates it.
///
/// **And the grid's header switches**: when the held table has tiled columns
/// and is not a preview, [`draw_grid_header_switches`] draws the layout switch
/// (`rows · list · charts`, via [`record_layout_switch`]) left of the
/// header's `size_note` (`the_grid_view_header_offers_the_same_switches_as_the_dashboards_grid`).
/// In `Rows`, column histograms are absent, so [`record_grid_scale_switch`] is
/// omitted here and drawn beside [`record_layout_switch`] in the
/// `List`/`Charts` branch of [`MeridianApp::draw`]. [`grid_trailing_reserve`]
/// and [`grid_trailing_room`] keep the switches clear of breadcrumbs, state
/// notes and `size_note`, while [`band_less_switch`] bounds `rows_note` to the
/// space remaining left of the layout switch.
#[allow(clippy::too_many_arguments)]
fn draw_canvas_grid_pane(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    charts: &mut ChartView,
    table: &[brightfield_engine::ColumnProfile],
    has_preview: bool,
    preview_source: Option<&(ProfileKey, crate::typed_sql::TypedSource)>,
    ws: &Workspace,
    mode: Mode,
    focused: Option<PaneKey>,
    title: &str,
    layout: crate::app::GridLayout,
    scale: crate::app::GridScale,
    sort: crate::app::GridSort,
    side_scroll: &mut f32,
    side_list_drawn: &mut bool,
    open_columns: &mut std::collections::BTreeSet<String>,
    offer_switches: bool,
    head: Option<&mut CanvasHeader<'_>>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) -> (
    CanvasPanes,
    Option<crate::app::GridLayout>,
    Option<crate::app::GridSort>,
) {
    let mut subject = Subject::new(
        title.to_string(),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    if offer_switches {
        let reserve_pts = grid_trailing_reserve(ui, head.as_deref(), false);
        subject = subject.with_trailing_reserve(reserve_pts);
    }
    let (body, header_drawn_right, size_note) =
        grid_pane_body(ui, rect, subject, head, requests, mode);
    let preview_ready = charts
        .doc
        .grid_preview()
        .is_some_and(|p| p.page().is_some());
    let show_side_list = offer_switches
        && body.width() >= SIDE_LIST_FROM
        && (!has_preview || (preview_source.is_some() && preview_ready));
    let picked_sort = if show_side_list {
        *side_list_drawn = true;
        let (rows_rect, side_rect, divider_x) = split_rows_and_side_list(body);
        let picked_sort = match (has_preview, preview_source) {
            (true, Some((key, source))) => {
                clear_live_chart_surface(&mut charts.doc);
                draw_preview_side_list_in_rows_pane(
                    ui,
                    side_rect,
                    key,
                    source,
                    charts,
                    mode,
                    side_scroll,
                    scale,
                    sort,
                    open_columns,
                )
            }
            // Preview grids without `preview_source` stay off the live side list (`preview_grid_pane_without_preview_source_does_not_draw_live_side_list`).
            (true, None) => None,
            (false, _) => {
                let has_map_hero = charts
                    .doc
                    .tile_columns()
                    .first()
                    .is_some_and(|c| c.paired.is_some());
                let skip = usize::from(has_map_hero);
                let hero_w =
                    f32::from(u16::try_from(crate::dashboard::HERO_WIDTH).unwrap_or(u16::MAX));
                let gutter =
                    f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
                let from_x = if has_map_hero { hero_w + gutter } else { 0.0 };
                draw_side_list_in_rows_pane(
                    ui,
                    SideListConfig {
                        first_body: egui::Rect::NOTHING,
                        laid_min: side_rect.min,
                        laid_clip: side_rect,
                        side_rect,
                        hero_w,
                        from_x,
                        has_hero: false,
                        skip,
                        stack_columns: !has_map_hero,
                        carve_toolbar: true,
                        table,
                    },
                    charts,
                    ws,
                    CHART,
                    mode,
                    focused,
                    side_scroll,
                    scale,
                    sort,
                    open_columns,
                    requests,
                    affordances,
                )
            }
        };
        draw_side_list_divider(ui, body, divider_x, mode);
        draw_chart_body(
            ui,
            rows_rect,
            rows_rect,
            charts,
            ws,
            DATA,
            mode,
            focused,
            requests,
            affordances,
        );
        picked_sort
    } else {
        if !has_preview {
            charts
                .doc
                .set_plot_placements(wide_hero_placements_for(&charts.doc, false));
            if charts.doc.set_column_stack(false) {
                ui.ctx().request_repaint();
            }
            if charts.doc.sync_grid_scales(None) {
                ui.ctx().request_repaint();
            }
        }
        clear_live_chart_surface(&mut charts.doc);
        charts.doc.wheel_taken = false;
        draw_chart_body(
            ui,
            body,
            body,
            charts,
            ws,
            DATA,
            mode,
            focused,
            requests,
            affordances,
        );
        None
    };
    let header = pane_header_of(rect, body);
    let room = grid_trailing_room(header, header_drawn_right, size_note);
    let picked = if offer_switches {
        draw_grid_header_switches(ui, charts, room, layout, None, mode).0
    } else {
        None
    };
    // …and what the grid could not fit, inside what the layout switch and the
    // node's size note leave of the band. Read off the cells the table drew
    // this frame, matching the dashboard's grid pane.
    let rows_band = band_less_switch(room, charts.doc.grid_layout_switch.as_ref().map(|s| s.rect));
    let rows_note = charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map(|drawn| format!("{} of {} columns", drawn.on_screen(), drawn.columns))
        // Left out, as the header leaves out its size note, rather than
        // drawn over the title, the crumbs, the switcher or the layout switch.
        .filter(|text| band_note_fits(ui, rows_band, text))
        .map(|text| (band_note(ui, rows_band, &text, mode), text));
    (
        CanvasPanes {
            panes: vec![CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect,
                header,
                body,
            }],
            rows_note,
            page: (show_side_list && !has_preview)
                .then_some(charts.doc.raster_rect)
                .flatten(),
            ..CanvasPanes::default()
        },
        picked,
        picked_sort,
    )
}

/// **The grid or chart of a node the engine does not hold**, as the canvas:
/// the pane's frame, titled for that node and `activity`, around an empty
/// state that says what `says` does: that no run has made the node, that a
/// preview of it runs, or why a preview could not show it, with *Run in full*.
/// Answers the panes drawn, and whether *Run in full* was taken.
///
/// Drawn through the same `pane_frame` the one grid is, so what a reader lands
/// on from the node's `grid` row is the grid pane — the node's — with no rows
/// to list yet, rather than the session table's rows under another name. The
/// session reads the one table the file opened as; materialising any other
/// node is a run's, and this says so rather than doing it.
#[allow(clippy::too_many_arguments)]
fn draw_unheld_pane(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &str,
    activity: crate::node_activity::NodeActivity,
    says: &UnheldGrid,
    head: &mut CanvasHeader<'_>,
    requests: &mut Vec<Request>,
    mode: Mode,
) -> (CanvasPanes, bool) {
    let (noun, name) = match activity {
        crate::node_activity::NodeActivity::Chart => ("Chart", "chart"),
        _ => ("Grid", "grid"),
    };
    let subject = head.apply(Subject::new(
        format!("{noun} \u{b7} {label}"),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    ));
    let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
    head.keep(drawn, requests);
    let mut inside = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    let icon = brightfield_workbench::subject::Icon("table");
    let empty = match says {
        UnheldGrid::NoRows
        | UnheldGrid::NotRun
        | UnheldGrid::Untrusted
        | UnheldGrid::BeyondEdition
        | UnheldGrid::NewerBrightfield
        | UnheldGrid::Unread(_) => brightfield_workbench::subject::EmptyState::new(
            icon,
            unheld_grid_headline(label),
            says.body(),
        ),
        UnheldGrid::Running => brightfield_workbench::subject::EmptyState::new(
            icon,
            crate::node_preview::running_preview(label),
            says.body(),
        ),
        UnheldGrid::Failed(_) => brightfield_workbench::subject::EmptyState::new(
            icon,
            unheld_grid_headline(label),
            says.body(),
        )
        // An `Open` action, which draws no keystroke beside its label: *Run in
        // full* is the window's own run of the folder as it stands, which no
        // key is bound to. It is answered here and never sent on.
        .with_next(brightfield_workbench::subject::Affordance::open(
            crate::node_preview::RUN_IN_FULL,
            RUN_IN_FULL_ACTION,
        )),
    };
    let drawn = chrome::empty_state(&mut inside, &empty, mode);
    let asked = matches!(
        drawn.activated,
        Some(brightfield_workbench::subject::Action::Open(
            RUN_IN_FULL_ACTION
        ))
    );
    let panes = CanvasPanes {
        panes: vec![CanvasPane {
            name,
            activity,
            rect,
            header: pane_header_of(rect, body),
            body,
        }],
        ..CanvasPanes::default()
    };
    (panes, asked)
}

/// The action *Run in full* answers to in a pane's empty state.
const RUN_IN_FULL_ACTION: &str = "run-in-full";

/// What the grid of a node the engine does not hold says.
enum UnheldGrid {
    /// No run has made the node, and none is under way for it.
    NoRows,
    /// A preview of the node runs, or the move waits for a run.
    Running,
    /// A preview could not show the node, for this reason; a full run can.
    Failed(String),
    /// The node is a table of a Protocol Brightfield did not make, and no run
    /// of that Protocol has made it.
    NotRun,
    /// The Protocol is restricted until it is trusted, so no table of it is
    /// opened.
    Untrusted,
    /// The Protocol is restricted because it holds a step this edition cannot
    /// run, which trust does not lift.
    BeyondEdition,
    /// The Protocol is restricted because it holds a step whose operator this
    /// Brightfield does not know, which trust does not lift either.
    NewerBrightfield,
    /// The node's rows could not be read from the last run, for this reason.
    Unread(String),
}

/// What the grid of a table says in a trusted Protocol Brightfield did not
/// make, while no run of the Protocol has made the table.
pub const UNHELD_NOT_RUN: &str = "No run of this Protocol has made this table yet. Once the \
     Protocol has run, its rows are read here and a step can be added from this grid.";

/// What the grid of a table says in a restricted Protocol.
pub const UNHELD_UNTRUSTED: &str = "This Protocol is not trusted, so its tables are not opened. \
     Trust it from the band over its canvas to read their rows and add steps to it.";

/// What the grid of a table says in a Protocol restricted because this
/// edition cannot run one of its steps.
pub const UNHELD_BEYOND_EDITION: &str = "This edition of Brightfield cannot run this Protocol, so \
     its tables are not opened. The full edition runs it.";

/// What the grid of a table says in a Protocol restricted because one of its
/// steps uses an operator this Brightfield does not know.
pub const UNHELD_NEWER_BRIGHTFIELD: &str = "This Brightfield does not know an operator this \
     Protocol uses, so its tables are not opened. A newer Brightfield may run it.";

impl UnheldGrid {
    /// The sentence under the pane's headline.
    fn body(&self) -> &str {
        match self {
            Self::NoRows => {
                "The grid lists the rows the engine holds, and it holds the table \
                 this file opened as. Nothing has materialised this node yet."
            }
            Self::Running => {
                "No run has made this node yet, so Brightfield runs the Protocol as a \
                 preview. Its rows show here when the run lands."
            }
            Self::Failed(why) => why,
            Self::NotRun => UNHELD_NOT_RUN,
            Self::Untrusted => UNHELD_UNTRUSTED,
            Self::BeyondEdition => UNHELD_BEYOND_EDITION,
            Self::NewerBrightfield => UNHELD_NEWER_BRIGHTFIELD,
            Self::Unread(why) => why,
        }
    }
}

/// **The band over the grid of a sampled node**: `note`, which says the rows
/// are a sample, and the control that runs the whole Protocol. Answers whether
/// that control was taken. Drawn as [`crate::panel_tiles::back_band`] is.
fn draw_sample_band(ui: &mut egui::Ui, band: egui::Rect, note: &str, mode: Mode) -> bool {
    let sem = semantic(mode.is_dark());
    ui.painter()
        .rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));
    ui.painter().line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band.shrink2(egui::vec2(spacing::SPACE_3, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.shrink_clip_rect(band);
    child.label(
        egui::RichText::new(note)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    child.add_space(spacing::SPACE_4);
    child
        .button(
            egui::RichText::new(crate::node_preview::RUN_IN_FULL)
                .font(ui_font())
                .color(chrome::colour(sem.text.primary)),
        )
        .on_hover_text("Run the whole Protocol, fetching each source in full")
        .clicked()
}

/// What *Run in full* says when work no file holds yet would be left out of
/// the run.
pub const RUN_IN_FULL_REFUSED: &str =
    "Save or discard your changes before running the whole Protocol.";

/// The headline `draw_unheld_pane` draws for `label`'s grid — named
/// once, so a test reading the frame for it and the pane that draws it cannot
/// spell it two ways.
#[must_use]
pub fn unheld_grid_headline(label: &str) -> String {
    format!("No rows for {label}")
}

/// The grid pane's header title.
///
/// **One noun for both of the grid's layouts**, because they are one pane: it
/// draws the table's rows as rows, or its columns as rows, and a title that
/// changed with the switch would read as two panes taking turns in one rect.
/// Which way round it is drawing is the switch's own business, at the
/// trailing end of the same band.
///
/// A plain noun, where the pane beside it names its columns: what the hero is
/// of changes with the file, while this pane is the file's grid whatever the
/// file is. The number that does move here — how much of the table is across — is
/// [`band_note`]'s, at the other end of the same band.
const GRID_PANE_TITLE: &str = "Grid";

/// **What the grid pane is titled this frame**: [`GRID_PANE_TITLE`], or, while
/// it shows the rows of a statement on the statement form, that noun and the
/// name the statement would be kept as. Those rows are of no table yet, so the
/// title says whose they are.
fn grid_pane_title(doc: &ChartDoc) -> String {
    match doc.grid_preview().filter(|p| p.is_typed()) {
        Some(typed) => format!("{GRID_PANE_TITLE} \u{b7} {}", typed.step()),
        None => GRID_PANE_TITLE.to_string(),
    }
}

/// Whether [`band_note`] would draw `text` inside `band`, a `SPACE_4` in from
/// each end.
fn band_note_fits(ui: &egui::Ui, band: egui::Rect, text: &str) -> bool {
    let width = ui
        .painter()
        .layout_no_wrap(text.to_owned(), ui_font(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    width + 2.0 * spacing::SPACE_4 <= band.width()
}

/// A note at the **trailing end of a pane's header band**: muted, in the
/// chrome's own face, painted rather than laid out.
///
/// The band is drawn by [`brightfield_workbench::chrome::pane_frame`] from the
/// pane's `Subject` before the pane's body exists, so a readout that depends
/// on what the body drew cannot be part of the title without being a frame
/// stale. Painting it here instead keeps the claim and the frame the same one.
/// Takes `&egui::Ui` rather than `&mut`: allocating needs `&mut`, so this
/// cannot move the pane's content rect.
///
/// Returns the rect it painted into, for a test to read.
fn band_note(ui: &egui::Ui, band: egui::Rect, text: &str, mode: Mode) -> egui::Rect {
    let sem = semantic(mode.is_dark());
    let ink = chrome::colour(sem.text.muted);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), ui_font(), ink);
    let size = galley.size();
    let at = egui::pos2(
        band.right() - spacing::SPACE_4 - size.x,
        band.center().y - size.y / 2.0,
    );
    ui.painter().galley(at, galley, ink);
    egui::Rect::from_min_size(at, size)
}

/// What stands between the words. The scale switch's own separator, so two
/// controls a reader meets on one screen read as one kind of control.
const LAYOUT_STATE_SEPARATOR: &str = "\u{b7}";

/// The words the switch offers on hover: what the pane draws.
fn layout_switch_hover() -> String {
    "grid: rows, the column list, or chart rows".to_string()
}

/// **Draw the grid pane's layout switch on its header band and return what it
/// drew**, plus the state the pointer picked on this frame.
///
/// The tile scale switch's shape at the band: the rects
/// handed to the painter and to the hit test are the rects recorded, out of
/// one expression each, so a scripted click aimed at the record lands where a
/// reader would press. `band` is the pane's own header band —
/// [`pane_header_of`] — and the control takes its trailing end, which is where
/// [`band_note`] would otherwise start; the note is drawn inside what this
/// leaves.
///
/// `None` where the band is too short to hold the control, which is a band
/// drawn at no height: a pane whose frame drew no header.
fn draw_layout_switch(
    ui: &mut egui::Ui,
    band: egui::Rect,
    active: crate::app::GridLayout,
    mode: Mode,
) -> Option<(
    crate::app::LayoutSwitchDrawn,
    Option<crate::app::GridLayout>,
)> {
    let hover = layout_switch_hover();
    let states: Vec<_> = crate::app::GridLayout::ALL
        .iter()
        .map(|l| (*l, l.word()))
        .collect();
    let (rect, states, picked) = draw_word_switch(
        ui,
        band,
        &states,
        active,
        "grid-layout-switch",
        &hover,
        mode,
    )?;
    Some((
        crate::app::LayoutSwitchDrawn {
            rect,
            states,
            active,
            hover,
        },
        picked,
    ))
}

/// **A switch of words at the trailing end of `band`** — the states separated
/// by the scale switch's own dot, the active one in primary ink — returning the
/// control's rect, each state's rect, and the state a click picked this frame.
///
/// The grid's layout switch is this control. `None` where the band is too
/// short or too narrow to hold it.
/// What [`draw_word_switch`] drew: the control's rect, each state's rect, and
/// the state a click picked this frame.
fn grid_scale_switch_hover() -> String {
    "x scale for columns: auto, linear, log, or symlog".to_string()
}

fn draw_grid_scale_switch(
    ui: &mut egui::Ui,
    band: egui::Rect,
    active: crate::app::GridScale,
    mode: Mode,
) -> Option<(
    crate::app::GridScaleSwitchDrawn,
    Option<crate::app::GridScale>,
)> {
    let hover = grid_scale_switch_hover();
    let states: Vec<_> = crate::app::GridScale::ALL
        .iter()
        .map(|s| (*s, s.word()))
        .collect();
    let (rect, states, picked) =
        draw_word_switch(ui, band, &states, active, "grid-scale-switch", &hover, mode)?;
    Some((
        crate::app::GridScaleSwitchDrawn {
            rect,
            states,
            active,
            hover,
        },
        picked,
    ))
}

fn word_switch_layout(painter: &egui::Painter, labels: &[&str]) -> (f32, Vec<f32>, f32) {
    let font = ui_font();
    let gap = spacing::SPACE_1;
    let width_of = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let separator = width_of(LAYOUT_STATE_SEPARATOR);
    let widths: Vec<f32> = labels.iter().map(|l| width_of(l)).collect();
    #[allow(clippy::cast_precision_loss)]
    let states_less_one = labels.len().saturating_sub(1) as f32;
    let total = widths.iter().sum::<f32>() + (separator + gap * 2.0) * states_less_one;
    (total, widths, separator)
}

fn word_switch_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    word_switch_layout(ui.painter(), labels).0
}

type WordSwitch<T> = (egui::Rect, Vec<(T, egui::Rect)>, Option<T>);

#[allow(clippy::too_many_arguments)]
fn draw_word_switch<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    band: egui::Rect,
    offered: &[(T, &'static str)],
    active: T,
    salt: &'static str,
    hover: &str,
    mode: Mode,
) -> Option<WordSwitch<T>> {
    use meridian_design::control;

    let sem = semantic(mode.is_dark());
    let font = ui_font();
    let gap = spacing::SPACE_1;
    let painter = ui.painter().clone();
    let labels: Vec<&str> = offered.iter().map(|(_, word)| *word).collect();
    let (total, widths, separator) = word_switch_layout(&painter, &labels);
    let height = control::HEIGHT_XS.min(band.height());
    if total + spacing::SPACE_4 > band.width() || band.height() <= 0.0 {
        return None;
    }
    let outer = egui::Rect::from_min_size(
        egui::pos2(
            band.right() - spacing::SPACE_4 - total,
            band.center().y - height / 2.0,
        ),
        egui::vec2(total, height),
    );

    let mut states = Vec::with_capacity(labels.len());
    let mut picked = None;
    let mut x = outer.left();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            painter.text(
                egui::pos2(x + gap + separator / 2.0, outer.center().y),
                egui::Align2::CENTER_CENTER,
                LAYOUT_STATE_SEPARATOR,
                font.clone(),
                chrome::colour(sem.text.placeholder),
            );
            x += gap * 2.0 + separator;
        }
        let seg =
            egui::Rect::from_min_size(egui::pos2(x, outer.top()), egui::vec2(widths[i], height));
        x += widths[i];
        let state = offered[i].0;
        let response = ui
            .interact(seg, egui::Id::new((salt, i)), egui::Sense::click())
            .on_hover_text(hover.to_owned());
        if response.clicked() {
            picked = Some(state);
        }
        let ink = if state == active {
            sem.text.primary
        } else if response.hovered() {
            sem.text.secondary
        } else {
            sem.text.muted
        };
        painter.text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            font.clone(),
            chrome::colour(ink),
        );
        states.push((state, seg));
    }
    Some((outer, states, picked))
}

/// The icon the map pane's header carries: the point-map kind's own for a
/// coordinate pair, and the histogram's otherwise.
fn subject_icon(
    hero: Option<&crate::one_step::ColumnFacts>,
) -> brightfield_workbench::subject::Icon {
    match hero.and_then(|f| f.paired.as_ref()) {
        Some(_) => brightfield_workbench::subject::Icon("map-pin"),
        None => brightfield_workbench::subject::Icon("chart-bar"),
    }
}

/// The canvas of a Protocol with no sources, into the whole of `ui`: `said`, how to add one,
/// over Add source…, in the window's theme. Answers whether Add source… was clicked.
fn draw_empty_canvas(ui: &mut egui::Ui, said: &str, mode: Mode) -> bool {
    let sem = semantic(mode.is_dark());
    let mut add = false;
    ui.vertical_centered(|ui| {
        ui.add_space(spacing::SECTION_GAP);
        ui.set_max_width(DOOR_COLUMN_WIDTH.min(ui.available_width()));
        ui.label(
            egui::RichText::new(said)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
        ui.add_space(spacing::CONTROL_GAP);
        add = ui
            .button(egui::RichText::new("Add source\u{2026}").font(ui_font()))
            .clicked();
    });
    add
}

/// The model pane, framed with its header band, into the whole of `ui`: its empty state when
/// the model names no table, its item's body otherwise.
fn draw_model_pane(
    ui: &mut egui::Ui,
    model: &mut ModelDoc,
    mode: Mode,
    requests: &mut Vec<Request>,
) {
    let key = PaneKey::new(crate::model_pane::MODEL);
    let ModelDoc { doc, items, .. } = model;
    let Some(pane) = items.get_mut(&key) else {
        chrome::orphan_pane(ui, key, mode);
        return;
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
    // The file view's pause, on the frame clock: a read that changed the model draws again at
    // once, and a pause still running draws again when it is out.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // seconds since start
    let now_ms = (ui.input(|i| i.time) * 1000.0) as u64;
    if doc.tick_file_edit(now_ms).is_some() {
        ui.ctx().request_repaint();
    }
    if doc.file_edit_armed() {
        let pause = std::time::Duration::from_millis(crate::model_pane::FILE_PAUSE_MS);
        ui.ctx().request_repaint_after(pause);
    }
    // Discovery's full pass, on its worker: a fold draws again at once, and a pass still running
    // is looked for again shortly.
    if doc.poll_discovery(now_ms).is_some() {
        ui.ctx().request_repaint();
    }
    if doc.discovering() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(DISCOVERY_POLL_MS));
    }
}

/// How often a frame looks for discovery's full pass while it runs, in milliseconds.
const DISCOVERY_POLL_MS: u64 = 100;

/// [`draw_chart_pane`] **without the frame** — the body of a pane whose frame
/// somebody else has already drawn.
///
/// The canvas's pane group draws two frames and one picture across both, so
/// the picture cannot come through `PaneChrome::pane_ui`: that would fill and
/// inset a third rect over the two panes and the page would no longer land on
/// their content rects. `laid` is the box the item lays out in — the union,
/// moved by the scroll — and `clip` is what it may paint inside.
#[allow(clippy::too_many_arguments)]
fn draw_chart_body(
    ui: &mut egui::Ui,
    laid: egui::Rect,
    clip: egui::Rect,
    charts: &mut ChartView,
    ws: &Workspace,
    item: ItemId,
    mode: Mode,
    focused: Option<PaneKey>,
    requests: &mut Vec<Request>,
    affordances: &mut Vec<(PaneKey, egui::Rect)>,
) {
    let key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(laid)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(clip);
    let ChartView { doc, items, .. } = charts;
    let Some(pane) = items.get_mut(&key) else {
        chrome::orphan_pane(&mut child, key, mode);
        return;
    };
    let subject = pane.subject(&*doc);
    if let Some(empty) = &subject.empty_state {
        let drawn = chrome::empty_state(&mut child, empty, mode);
        if let Some(rect) = drawn.affordance {
            affordances.push((key, rect));
        }
        match drawn.activated {
            Some(brightfield_workbench::subject::Action::Verb(verb)) => {
                requests.push(Request::VerbByPointer(verb));
            }
            Some(brightfield_workbench::subject::Action::Open(id)) => {
                requests.push(Request::Open(id));
            }
            None => {}
        }
    } else {
        let mut cx =
            brightfield_workbench::ItemCtx::new(mode, key, tile, focused == Some(key), requests);
        pane.ui(doc, &mut child, &mut cx);
    }
}

/// The key an activity's switcher option draws, rendered for this platform:
/// the verb's first binding, when that binding acts wherever the window's
/// focus is. Every activity key is global, so a binding that is not would be
/// a key the header could show while it does not act, and none is drawn.
fn activity_keycap(verb: &'static str) -> Option<String> {
    let registry = brightfield_keys::registry();
    let entry = registry.iter().find(|entry| entry.longname == verb)?;
    let binding = entry.binding_specs.first()?;
    (binding.context == brightfield_keys::BindingContext::Global).then(|| {
        brightfield_keys::keys_label(binding.keystrokes, brightfield_keys::KeyPlatform::host())
    })
}

/// The **graph** canvas's head band: what is on the canvas at its left, the
/// graph's own counts at its right, and a rule under it.
///
/// One caller, and that is the whole of the change this is: the canvas showing
/// a chart draws no band, because each pane of its group carries its own
/// header, which names its node. The graph canvas is
/// one pane drawing a DAG, so this is the only thing on screen naming what is
/// on it.
///
/// It carried a projection toggle until the arrangement came down to one
/// projection. A control between one reading and no other is a control a reader
/// has to work out the state of, and with the band gone from the chart canvas
/// there is nowhere on that surface for one to be drawn —
/// `the_canvas_declares_one_projection_and_draws_no_head_band` in
/// `tests/arrangement.rs` reads both halves off a laid-out frame.
fn canvas_head(ui: &mut egui::Ui, head: egui::Rect, name: &str, counts: Option<&str>, mode: Mode) {
    let sem = semantic(mode.is_dark());
    ui.painter()
        .rect_filled(head, radius::NONE, chrome::colour(sem.surfaces.header));
    let galley =
        ui.painter()
            .layout_no_wrap(name.to_owned(), ui_font(), chrome::colour(sem.text.primary));
    ui.painter().galley(
        egui::pos2(
            head.left() + spacing::SPACE_4,
            head.center().y - galley.size().y / 2.0,
        ),
        galley,
        chrome::colour(sem.text.primary),
    );
    if let Some(counts) = counts {
        let galley = ui.painter().layout_no_wrap(
            counts.to_owned(),
            egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0),
            chrome::colour(sem.text.muted),
        );
        ui.painter().galley(
            egui::pos2(
                head.right() - spacing::SPACE_4 - galley.size().x,
                head.center().y - galley.size().y / 2.0,
            ),
            galley,
            chrome::colour(sem.text.muted),
        );
    }
    ui.painter().line_segment(
        [head.left_bottom(), head.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );
}

/// Whether the Protocol folder `dir` has a shape Brightfield writes: an own-files Protocol of no,
/// one or several sources, or a one-step or generated Protocol beside its data file. What the
/// once-only record of the Protocols made before trust reads in Recents; it grants trust at no
/// other time.
fn made_by_brightfield(dir: &std::path::Path) -> bool {
    if crate::own_files::own_protocol_dir(dir).is_some()
        || crate::own_files::one_source_protocol_dir(dir).is_some()
        || crate::own_files::empty_protocol_dir(dir).is_some()
    {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)) else {
        return false;
    };
    crate::one_step::data_file_named_by(&text, dir).is_some()
        || crate::generated::generated_protocol_in(&text, dir)
            .ok()
            .flatten()
            .is_some()
}

/// Format an ancestor folder for the "Trust a folder above it" popover menu: home-relative
/// (`~/...`) when inside `HOME`, or the full path otherwise, so nested ancestors that share a
/// final folder name remain unambiguous.
fn trust_folder_label(folder: &std::path::Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        if folder == home {
            return "~".to_owned();
        }
        if let Ok(rel) = folder.strip_prefix(&home) {
            return format!("~/{}", rel.display());
        }
    }
    folder.display().to_string()
}

/// What the inline restricted-Protocol banner at the top of the canvas reported on one frame.
#[derive(Default)]
struct InlineRestrictedResult {
    trust: Option<TrustScope>,
    toggle_folder_menu: bool,
    folder_menu_anchor: Option<egui::Rect>,
    open_edition_url: bool,
}

/// The frame for an inline condition banner at the top of the canvas: matches
/// `meridian_egui::Callout`'s step-2 tone wash, 1px role border, panel corner, and no shadow.
fn canvas_condition_frame(ui: &egui::Ui, tone: meridian_egui::CalloutTone) -> egui::Frame {
    use meridian_design::scales::{AMBER_DARK, AMBER_LIGHT, BLUE_DARK, BLUE_LIGHT};
    use meridian_design::Role;
    use meridian_egui::MeridianUi as _;

    let dark = ui.visuals().dark_mode;
    let sem = semantic(dark);
    let t = ui.tokens();
    let (fill, border) = match tone {
        meridian_egui::CalloutTone::Info => (
            if dark { BLUE_DARK[1] } else { BLUE_LIGHT[1] },
            sem.role(Role::Info).border.base,
        ),
        meridian_egui::CalloutTone::Warning => (
            if dark { AMBER_DARK[1] } else { AMBER_LIGHT[1] },
            sem.role(Role::Warning).border.base,
        ),
    };
    egui::Frame::new()
        .fill(chrome::colour(fill))
        .stroke(egui::Stroke::new(
            meridian_design::control::HAIRLINE,
            chrome::colour(border),
        ))
        .corner_radius(t.radius_panel)
        .inner_margin(egui::Margin::symmetric(t.space[5] as i8, t.space[4] as i8))
        .outer_margin(egui::Margin::symmetric(t.space[4] as i8, t.space[3] as i8))
        .shadow(egui::epaint::Shadow::NONE)
}

/// Draw the restricted-Protocol trust banner inline at the top of the canvas, clear of the
/// title band, ribbon, and rails, using `meridian-egui`'s buttons.
fn draw_inline_restricted_banner(
    ui: &mut egui::Ui,
    restricted: &Restricted,
) -> InlineRestrictedResult {
    use meridian_egui::MeridianUi as _;

    let sem = semantic(ui.visuals().dark_mode);
    let t = ui.tokens();
    let mut out = InlineRestrictedResult::default();
    canvas_condition_frame(ui, meridian_egui::CalloutTone::Warning).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(RESTRICTED_TITLE).strong());
        ui.label(egui::RichText::new(restricted.said()).color(chrome::colour(sem.text.secondary)));
        ui.add_space(t.control_gap);
        if !restricted.offers_trust() {
            let label = if restricted
                .beyond
                .as_ref()
                .is_some_and(crate::beyond_edition::BeyondEdition::wants_newer)
            {
                "Get the newest Brightfield"
            } else {
                "Get the full edition"
            };
            let btn = meridian_egui::button(
                ui,
                meridian_egui::Button::new(label).weight(meridian_egui::Weight::Primary),
            );
            let clicked = btn.clicked;
            btn.response
                .on_hover_text(crate::edition::full_edition_url());
            if clicked {
                out.open_edition_url = true;
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let trust_btn = meridian_egui::button(
                ui,
                meridian_egui::Button::new("Trust this Protocol")
                    .weight(meridian_egui::Weight::Primary),
            );
            let trust_clicked = trust_btn.clicked;
            trust_btn
                .response
                .on_hover_text("Let its steps run, and its charts be worked with");
            if trust_clicked {
                out.trust = Some(TrustScope::Protocol);
            }
            if !restricted.folders_above().is_empty() {
                let folder_btn = meridian_egui::button(
                    ui,
                    meridian_egui::Button::new("Trust a folder above it"),
                );
                out.folder_menu_anchor = Some(folder_btn.response.rect);
                out.toggle_folder_menu = folder_btn.clicked;
            }
        });
    });
    out
}

/// Draw the missing-packs calm banner inline at the top of the canvas, clear of the window's
/// chrome.
fn draw_inline_missing_packs_banner(
    ui: &mut egui::Ui,
    packs: &[crate::assets::PreflightPack],
    refused: Option<&str>,
) -> Option<crate::asset_confirm::BannerAction> {
    canvas_condition_frame(ui, meridian_egui::CalloutTone::Info)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            crate::asset_confirm::banner_ui(ui, packs, refused)
        })
        .inner
}

/// Draw either the restricted-Protocol banner or the missing-packs banner inline at the top of
/// `CentralPanel`, handing the remaining canvas rect to `body`. When neither banner is active,
/// `body` draws directly into `ui` with no wrapper.
fn with_canvas_banner(
    ui: &mut egui::Ui,
    restricted: Option<&Restricted>,
    missing_packs: Option<&(Vec<crate::assets::PreflightPack>, Option<String>)>,
    restricted_out: &mut InlineRestrictedResult,
    missing_out: &mut Option<crate::asset_confirm::BannerAction>,
    body: impl FnOnce(&mut egui::Ui),
) {
    let drew = if let Some(restricted) = restricted {
        *restricted_out = draw_inline_restricted_banner(ui, restricted);
        true
    } else if let Some((packs, refused)) = missing_packs {
        *missing_out = draw_inline_missing_packs_banner(ui, packs, refused.as_deref());
        true
    } else {
        false
    };
    if drew {
        let remaining = ui.available_rect_before_wrap();
        ui.scope_builder(egui::UiBuilder::new().max_rect(remaining), body);
    } else {
        body(ui);
    }
}

// ---------------------------------------------------------------------------
// Unit tests — the notification wiring, which only this module can drive
// through its private entry points.
// ---------------------------------------------------------------------------

mod apply;
mod asset_gate;
mod boot;
mod chart_choice;
mod chart_rename_sheet;
mod closing;
mod downloaded_assets_state;
mod draft_chart;
mod draft_save;
mod grants;
mod keys;
mod node_move;
mod notices;
mod open;
mod operation_host;
mod overlay;
mod places;
mod preview_run;
mod rails;
mod ribbon;
mod situation;
mod start;
mod status;
mod title_band;
mod typed;
use apply::{named_list, not_put_back_sentence, readers_sentence};
pub use apply::{
    PUT_BACK_REFUSED, REMOVAL_NOT_PUT_BACK, REMOVE_STEP_REFUSED, SQL_FILE_LEFT_BEHIND,
};
use boot::{boot_tile_body, opening_canvas};
pub use boot::{
    chart_toolbar_band, chart_window_size, fit_window_to_display, graph_takes_the_canvas,
    names_a_data_file, protocol_window_size, protocol_window_size_for, rows_layout_window_size,
    window_size_on_display, Boot, CanvasHolds, DisplayFit,
};
pub use chart_choice::WHICH_CHART_NEW;
pub use closing::{
    Leaving, KEPT_WHILE_CLOSING_BANNER, KEPT_WHILE_CLOSING_TITLE, MENU_QUIT_UNROUTED_BANNER,
    MENU_QUIT_UNROUTED_TITLE, WAITING_FOR_RUN_BODY, WAITING_FOR_RUN_TITLE,
};
use grants::{GrantAsk, GrantThen, ProtocolsFolderThen, ProtocolsPanel};
pub use grants::{
    GRANT_WAITING_BANNER, NEEDS_GRANT_BANNER, NEEDS_GRANT_TITLE, NO_PROTOCOLS_FOLDER_BANNER,
    PROTOCOLS_FOLDER_OUT_OF_REACH_BANNER,
};
use keys::{
    clear_selection_egui_key, consume_token, grid_bindings, is_bare_tab, is_keyboard_event,
    navigation_bindings, shelf_entry_key, OverlayKeys,
};
pub use notices::{REFUSED_BANNER, REFUSED_TITLE};
use open::{
    request_paths, AfterOpen, LandedOpen, MadeRead, OneSourceOpenKind, OneSourceRead, OpenRead,
    OpeningProtocol, ProtocolOpenTelemetry,
};
pub use operation_host::{NO_DUPLICATE_ROWS, OPERATION_STATUS_ID, PICK_AFTER_THE_RUN};
use overlay::{
    BrowserOverlay, DefaultAppQuestion, NewProtocolPlace, NewProtocolSheet, Overlay,
    WhichProtocolSheet, NEW_PROTOCOL_ROOT,
};
pub use overlay::{DEFAULT_APP_NOT_NOW, WHICH_PROTOCOL_NEW};
use places::{place_move_verb, PlaceEdit};
pub use places::{PlaceField, TitlePlaceRects};
use rails::{
    console_tab_of, draw_inspector_sections, navigator_panel, rail_collapse, rail_collapsed,
    rail_default, rail_min, region_panes, InspectorDocs, ManifestMark, RailBeforeAsk,
};
use ribbon::{ribbon_row_ui, RibbonRowDrawn};
pub use situation::{RETYPE_NEEDS_A_COLUMN, RETYPE_NEEDS_A_TABLE};
use start::{ArchiveJob, PendingLanding, REST_NOT_OPENED_BANNER};
pub use start::{PendingStart, ARCHIVE_NOTICE_TITLE, LINK_NOTICE_TITLE};
use status::TeachingShown;
pub use status::{
    GRID_CURSOR_STATUS_ID, GRID_FOOT_STATUS_ID, KEEP_BRUSH_STATUS_ID, SELECTED_ROWS_STATUS_ID,
    SHELF_EDIT_STATUS_ID, SHELF_REFUSAL_STATUS_ID, STATUS_LEAD_ID, TEACH_FOR,
    VERSION_SHOWN_STATUS_ID,
};
use title_band::{TitleActivity, TopBar};
pub use title_band::{
    ACTIVITY_CONTROL_NAME, CANCEL_DOWNLOAD_LABEL, DOWNLOAD_ACTIVITY_CONTROL_NAME,
    HOME_CONTROL_NAME, MENUS_CONTROL_NAME, NOT_RUN_YET,
};
use typed::TypedCount;
pub use typed::{NOT_KEPT_ON_A_JOIN_BODY, NOT_KEPT_READS_REMOVED};

/// Classify a finished Protocol Run into its telemetry outcome, optional
/// allowlisted failing operator, and optional structured failure kind without
/// scanning free-text logs (`protocol_run_classification_uses_structured_signals`).
fn classify_protocol_run_outcome(
    dir: &std::path::Path,
    finished: &crate::run::Finished,
    contract: Option<&brightfield_protocol::Contract>,
) -> (
    crate::telemetry::events::ProtocolRunOutcome,
    Option<&'static str>,
    Option<crate::telemetry::events::ProtocolRunFailureKind>,
) {
    use crate::telemetry::events::{
        classify_operator_kind, ProtocolRunFailureKind, ProtocolRunOutcome,
    };
    use brightfield_protocol::contract::{StepKind, StepState};

    if finished.succeeded && finished.record.is_some() {
        return (ProtocolRunOutcome::Succeeded, None, None);
    }

    let failed_step =
        contract.and_then(|c| c.steps.iter().find(|s| s.status.state == StepState::Failed));
    let failing_operator = failed_step.map(|step| {
        let raw = step.op_name().unwrap_or(match step.kind {
            StepKind::Sql => "sql",
            StepKind::Op => "other",
            StepKind::Command => "command",
            StepKind::Hook => "hook",
            StepKind::Check | StepKind::Measure | StepKind::Unknown => "other",
        });
        classify_operator_kind(raw)
    });

    let failure_kind = if crate::refusal::refusal_in_run(finished).is_some() {
        ProtocolRunFailureKind::SandboxRefused
    } else if failed_step.is_some() {
        ProtocolRunFailureKind::StepFailed
    } else if finished.record.is_none() {
        if dir.join("arcform.yaml").is_file() {
            // Asked first, as it reads past a step whose operator arc does not know, which arc's
            // own load refuses: a Protocol held back for that is refused, not malformed.
            if crate::beyond_edition::of_folder(dir, crate::edition::current()).is_some() {
                ProtocolRunFailureKind::EditionRefused
            } else if brightfield_protocol::Manifest::load(dir).is_err() {
                ProtocolRunFailureKind::ManifestInvalid
            } else if crate::trust::revoked_and_untrusted(dir) {
                ProtocolRunFailureKind::Untrusted
            } else {
                ProtocolRunFailureKind::RunnerError
            }
        } else {
            ProtocolRunFailureKind::RunnerError
        }
    } else {
        ProtocolRunFailureKind::Other
    };

    (
        ProtocolRunOutcome::Failed,
        failing_operator,
        Some(failure_kind),
    )
}

#[cfg(test)]
mod tests {
    use super::rails::section_scroll_style;
    use super::status::composed_count_words;
    use super::*;
    use crate::protocol::load_protocol_offline;
    use crate::typed_card::StatementCard;

    fn app() -> MeridianApp {
        MeridianApp::headless(Boot::empty(), Mode::Light)
    }

    /// A section body that overflows lays its rows out short of the strip its
    /// scroll bar takes at its widest, so the bar never draws over a row's
    /// right-hand end; one that fits keeps the full width.
    #[test]
    fn a_scrolling_section_body_keeps_clear_of_its_bar() {
        let ctx = egui::Context::default();
        let width = 200.0;
        let body_width = |tall: f32| {
            let mut seen = 0.0;
            for _ in 0..3 {
                let _ = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let floating = ui.spacing().scroll;
                        ui.spacing_mut().scroll = section_scroll_style(floating);
                        egui::ScrollArea::vertical()
                            .id_salt(("section-bar", tall as u32))
                            .max_height(100.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                seen = ui.available_width();
                                ui.allocate_space(egui::vec2(10.0, tall));
                            });
                    },
                );
            }
            seen
        };
        let floating = egui::style::ScrollStyle::default();
        let bar = floating.bar_width + floating.bar_inner_margin;
        let fits = body_width(50.0);
        let scrolls = body_width(400.0);
        assert!(bar > floating.bar_width, "a gap is kept inside the bar");
        assert!(
            (fits - scrolls - bar).abs() < 0.5,
            "a scrolling body gives up {bar} to its bar: {fits} against {scrolls}"
        );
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
            (crate::share_menu::SHARE, Need::Selected(Selected::Protocol)),
            (UNTRUST_PROTOCOL, Need::Condition(Condition::Trusted)),
            (UNTRUST_PROTOCOL, Need::Condition(Condition::ProtocolFolder)),
        ];
        // The model pane's reshape verbs: three act on a join, the rest on a
        // table.
        for verb in crate::model_pane::RESHAPE_VERBS {
            let on = if matches!(verb, "keep-join" | "drop-join" | "change-join-keys") {
                Selected::ModelJoin
            } else {
                Selected::ModelTable
            };
            pairs.push((verb, Need::Selected(on)));
        }
        for (verb, need) in pairs {
            let said = declared_sentence(verb, need);
            assert!(
                said.ends_with('.') && !said.contains('{'),
                "{verb} declares no sentence for {need:?}: {said:?}"
            );
        }
    }

    /// Every bucket of a Protocols row's relative time, walked from both
    /// sides of every boundary.
    ///
    /// The boundaries are where this goes wrong: an inclusive `<=` at the day
    /// mark turns *23h ago* into *yesterday* an hour early, and nothing on a
    /// door row makes that visible. The pairs below are the second either
    /// side of each edge, so an off-by-one in any comparison changes exactly
    /// one of them.
    #[test]
    fn the_relative_time_says_what_it_means() {
        const MINUTE: u64 = 60;
        const HOUR: u64 = 60 * MINUTE;
        const DAY: u64 = 24 * HOUR;
        // A fixed "now" well past every bucket, so no case saturates.
        let now = 400 * DAY;
        let cases: [(u64, &str); 16] = [
            (0, "just now"),
            (MINUTE - 1, "just now"),
            (MINUTE, "1m ago"),
            (2 * MINUTE + 30, "2m ago"),
            (HOUR - 1, "59m ago"),
            (HOUR, "1h ago"),
            (DAY - 1, "23h ago"),
            (DAY, "yesterday"),
            (2 * DAY - 1, "yesterday"),
            (2 * DAY, "2 days ago"),
            (7 * DAY - 1, "6 days ago"),
            (7 * DAY, "1 week ago"),
            (14 * DAY, "2 weeks ago"),
            (30 * DAY - 1, "4 weeks ago"),
            (30 * DAY, "1 month ago"),
            (400 * DAY, "13 months ago"),
        ];
        for (ago, said) in cases {
            assert_eq!(
                relative_time(now, now - ago),
                said,
                "{ago}s ago should read {said:?}"
            );
        }
        // A clock that went backwards between two launches — ordinary on a
        // machine that has just synchronised — reads as the present rather
        // than underflowing.
        assert_eq!(relative_time(now, now + 10 * DAY), "just now");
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

    /// The overlay openers are read off the registry, not invented here — if
    /// a binding moves in `brightfield-keys`, the shell follows it.
    #[test]
    fn the_overlay_keys_come_from_the_registry() {
        let keys = OverlayKeys::from_registry();
        let reg = brightfield_keys::registry();
        let primary = |name: &str| {
            reg.iter()
                .find(|v| v.longname == name)
                .and_then(brightfield_keys::VerbEntry::primary_key)
        };
        assert_eq!(keys.palette.first().copied(), primary("open-palette"));
        assert_eq!(keys.palette, ["space", "cmd-shift-p"]);
        assert_eq!(keys.help, primary("open-help"));
        assert_eq!(keys.jump, primary("focus-jump"));
        assert_eq!(keys.quick_open, primary("quick-open"));
        // …and every token an opener binds today is one `consume_token` can
        // map to a key, so none of them is silently unwired.
        let tokens = keys.palette.iter().copied().chain(
            [keys.help, keys.jump, keys.quick_open]
                .into_iter()
                .flatten(),
        );
        for token in tokens {
            assert!(
                matches!(token, "space" | "cmd-shift-p" | "/" | "?" | "cmd-p"),
                "registry token {token:?} has no key mapping in consume_token — \
                 the opener would be dead"
            );
        }
    }

    /// AC1: the idle line leads with the row count, comma-grouped, when the
    /// composed document carries one — a document opened over a ghost/subset
    /// device (every generated dashboard is one; see
    /// `crate::pipeline::ghost_subset_marks`) with nobody having brushed yet,
    /// so selected and total read the same.
    ///
    /// `1,234` rather than the card's own `16,640` because this is a fixture,
    /// not California Housing — the grouping is the property under test, and
    /// four digits already needs one comma.
    #[test]
    fn the_idle_line_leads_with_the_row_count_when_the_document_has_one() {
        let spec = r#"
params:
  sel:
    select: intersect
data:
  t:
    query: "SELECT i AS x FROM range(1234) t(i)"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: x }
    y: { count: }
  - mark: rectY
    data: { from: t, filterBy: $sel }
    x: { bin: x }
    y: { count: }
"#;
        let composed = crate::pipeline::compose_spec_str(spec, None).expect("compose");
        let text = composed_count_words(&composed).expect("a loaded chart always says a count");
        assert_eq!(
            text, "1,234 rows",
            "the row count leads, comma-grouped, when the document carries one"
        );
    }

    /// The row count is absent, not zero and not guessed, for a document
    /// whose marks carry no `filterBy:` at all — the count falls back to the
    /// mark count, so a hand-authored single-layer plot still reports a figure.
    #[test]
    fn the_idle_line_keeps_its_old_wording_with_no_ghost_subset_device() {
        let spec = r#"
data:
  t:
    - { x: 1, y: 1 }
    - { x: 2, y: 2 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let composed = crate::pipeline::compose_spec_str(spec, None).expect("compose");
        assert!(
            composed.rows.is_none(),
            "no filterBy: mark anywhere in this spec"
        );
        let text = composed_count_words(&composed).expect("a loaded chart always says a count");
        assert_eq!(text, "1 mark");
    }

    #[test]
    fn a_grid_view_of_another_table_does_not_repeat_a_charts_selected_column() {
        let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/protocol/edgar_gleif/arcform.yaml");
        let inputs = load_protocol_offline(spec.to_str().expect("utf-8 path"))
            .expect("load offline protocol");
        let composed = crate::pipeline::compose_spec(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/dashboard.yaml")
                .to_str()
                .expect("utf-8 path"),
        )
        .expect("compose");
        let mut boot = Boot::protocol(inputs, Flow::Vertical, None);
        boot.composed = composed;
        let mut app = MeridianApp::headless(boot, Mode::Light);

        // Mirror a chart column selection into the protocol outline, then point
        // the canvas at a Grid view of a different table node with no grid cursor.
        app.charts.doc.select_column("x");
        app.protocol.doc.model.set_selected_column(Some("x"));
        let other = app
            .protocol
            .doc
            .model
            .selected()
            .expect("protocol selects a node")
            .clone();
        assert_ne!(app.protocol.doc.model.table(), Some(&other));
        app.canvas_holds = CanvasHolds::View {
            node: other,
            view: NodeView::Grid,
        };

        let lead = app.status_lead();
        assert!(
            !lead.contains("column x"),
            "a Grid view of a table other than the chart's must not carry the chart's selected column; got {lead:?}"
        );
    }

    #[test]
    fn the_graph_lead_does_not_repeat_a_charts_selected_column_on_another_node() {
        let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/protocol/edgar_gleif/arcform.yaml");
        let inputs = load_protocol_offline(spec.to_str().expect("utf-8 path"))
            .expect("load offline protocol");
        let composed = crate::pipeline::compose_spec(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/dashboard.yaml")
                .to_str()
                .expect("utf-8 path"),
        )
        .expect("compose");
        let mut boot = Boot::protocol(inputs, Flow::Vertical, None);
        boot.composed = composed;
        let mut app = MeridianApp::headless(boot, Mode::Light);

        app.charts.doc.select_column("x");
        app.protocol.doc.model.set_selected_column(Some("x"));
        app.canvas_holds = CanvasHolds::Graph;
        assert_ne!(
            app.protocol.doc.model.selected(),
            app.protocol.doc.model.table()
        );

        let lead = app.status_lead();
        assert!(
            !lead.contains("column x"),
            "on the graph, a non-table node must not carry the chart's selected column; got {lead:?}"
        );
    }

    /// **The id a document opened from a path is remembered under has no `.`
    /// or `..` in it**, so the same file named from two directories is one id
    /// and the id names the file after the directory it was named from is
    /// gone.
    ///
    /// Three spellings, each read against the working directory this test
    /// stands in, which it does not move — a unit-test binary has no lock
    /// around the working directory and `tests/saved_protocol_working_directory.rs`
    /// does. `here` plays `<root>/launch` for the first two and `<root>` for
    /// the third:
    ///
    /// ```text
    /// ../data/x.yaml                  from <root>/launch
    /// <root>/launch/../data/x.yaml    from anywhere
    /// ./data/x.yaml                   from <root>
    /// ```
    ///
    /// Each comes back as `<root>/data/x.yaml`. Left as
    /// [`std::path::absolute`] returns them, the first two keep the `..` and
    /// the first is a second id for the second's file.
    #[test]
    fn a_remembered_id_folds_dot_and_dot_dot_away() {
        let here = std::env::current_dir().expect("a working directory");
        let above = here.parent().expect("a working directory below the root");
        let beside = above.join("data").join("x.yaml");
        let below = here.join("data").join("x.yaml");
        let id = |path: &std::path::Path| remembered_id(&path.to_string_lossy());

        assert_eq!(
            remembered_id("../data/x.yaml"),
            beside.to_string_lossy(),
            "a relative path with a `..` in it, named from `<root>/launch`"
        );
        assert_eq!(
            id(&here.join("..").join("data").join("x.yaml")),
            beside.to_string_lossy(),
            "the same file spelled absolutely, through the directory it was named from"
        );
        assert_eq!(
            remembered_id("./data/x.yaml"),
            below.to_string_lossy(),
            "a relative path with a `.` in it, named from `<root>`"
        );
        assert_eq!(
            id(&below),
            below.to_string_lossy(),
            "an absolute path with nothing to fold comes back unchanged"
        );
    }

    /// **A directory reached through a link keeps the name the reader gave
    /// it, unless a `..` cuts through the link.**
    ///
    /// ```text
    /// <root>/data/                  a directory
    /// <root>/other/deep/            a directory
    /// <root>/link      -> data      a link
    /// <root>/deeplink  -> other/deep   a link
    /// ```
    ///
    /// `<root>/link/x.yaml` is remembered as spelled: the id is not the
    /// link's target. `<root>/deeplink/../x.yaml` is the file in `other/`,
    /// the parent of where `deeplink` points, and not the file in `<root>`
    /// that dropping `deeplink` and the `..` together would name.
    #[cfg(unix)]
    #[test]
    fn a_remembered_id_keeps_a_links_name_and_follows_it_for_a_dot_dot() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir =
            std::env::temp_dir().join(format!("bf-remembered-id-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("data")).expect("a directory");
        std::fs::create_dir_all(dir.join("other/deep")).expect("a nested directory");
        let scratch = Scratch(dir);
        // The temporary directory may itself be reached through a link, and
        // the test compares against paths under this root.
        let root = std::fs::canonicalize(&scratch.0).expect("the root resolves");
        std::os::unix::fs::symlink(root.join("data"), root.join("link")).expect("a link");
        std::os::unix::fs::symlink(root.join("other/deep"), root.join("deeplink"))
            .expect("a link to a nested directory");

        let through_link = root.join("link").join("x.yaml");
        assert_eq!(
            remembered_id(&through_link.to_string_lossy()),
            through_link.to_string_lossy(),
            "a path through a link is remembered by the name it was spelled with"
        );
        let cut_through = root.join("deeplink").join("..").join("x.yaml");
        assert_eq!(
            remembered_id(&cut_through.to_string_lossy()),
            root.join("other").join("x.yaml").to_string_lossy(),
            "a `..` after a link is the parent of the link's target"
        );
    }

    /// A column the header band draws at `0% valid` because its values
    /// contradict its type reads the same in the receipt the fallback
    /// profile feeds, though its facts carry no label.
    #[test]
    fn the_fallback_profile_keeps_the_failed_values_of_an_unlabelled_column() {
        let mut col = crate::one_step::facts_of_column(&brightfield_engine::ColumnProfile {
            name: "when".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 100,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
        });
        col.invalid = 100;
        let fallback = fallback_profile(&col);
        assert_eq!(crate::receipt::valid_share_text(&fallback), "0%");
        assert_eq!(crate::receipt::type_label(&fallback), "VARCHAR");

        col.invalid = 0;
        assert_eq!(
            crate::receipt::valid_share_text(&fallback_profile(&col)),
            "100%"
        );
    }

    #[test]
    fn receipt_fallback_and_drawn_record_reflect_what_was_painted() {
        let col = crate::one_step::ColumnFacts {
            column: "email".to_owned(),
            label: Some("identity.person.email".to_owned()),
            leaf: "email".to_owned(),
            storage: "VARCHAR".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 50,
            nulls: 5,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        };
        let fallback = fallback_profile(&col);
        assert_eq!(
            crate::receipt::receipt_lines(&fallback),
            vec![
                ("distinct", "\u{2014}".to_owned()),
                ("top", "\u{2014}".to_owned()),
                ("valid", "90%".to_owned()),
            ]
        );

        let frame = crate::column_header::column_header_frame(
            crate::column_header::GridDensity::Row,
            Mode::Light,
        );
        let cell = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(
                crate::receipt::RECEIPT_WIDTH,
                crate::receipt::receipt_extent(),
            ),
        );
        let type_rect = egui::Rect::from_min_size(egui::pos2(8.0, 20.0), egui::vec2(40.0, 12.0));
        let drawn = crate::receipt::ReceiptDrawn {
            glyph_rect: None,
            name_rect: Some(egui::Rect::from_min_size(
                egui::pos2(8.0, 4.0),
                egui::vec2(60.0, 14.0),
            )),
            type_rect: Some(type_rect),
            range_rects: None,
            entries: Vec::new(),
            stacked: 75.0,
        };

        let glyph = crate::type_glyph::Glyph::Icon(meridian_egui::icons::USER);
        let labelled_band =
            band_drawn_of_receipt(0, &col.column, &fallback, glyph, cell, cell, &frame, &drawn);
        assert_eq!(labelled_band.leaf.as_deref(), Some("email"));
        assert_eq!(labelled_band.storage, None);
        assert_eq!(labelled_band.type_rects, None);
        assert_eq!(labelled_band.parts.kind, Some(type_rect));
        assert_eq!(labelled_band.extent, crate::receipt::receipt_extent());
        assert_eq!(labelled_band.stacked, 75.0);

        let mut unlabelled = fallback;
        unlabelled.semantic = brightfield_engine::SemanticType::NotAsked;
        let fallback_glyph = crate::type_glyph::Glyph::Icon(meridian_egui::icons::LETTER_CASE);
        let unlabelled_band = band_drawn_of_receipt(
            0,
            &col.column,
            &unlabelled,
            fallback_glyph,
            cell,
            cell,
            &frame,
            &drawn,
        );
        assert_eq!(unlabelled_band.leaf.as_deref(), Some("VARCHAR"));
        assert_eq!(unlabelled_band.storage.as_deref(), Some("VARCHAR"));
        assert_eq!(unlabelled_band.type_rects, None);
        assert_eq!(unlabelled_band.parts.kind, Some(type_rect));
    }

    #[test]
    fn prepare_column_meta_uses_catalogue_coordinate_and_unusable_fallback() {
        let catalogue = brightfield_engine::semantic::parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "identity.person.email", "pattern": "^.+@.+$", "x-finetype-icon": "mail"}
            ]"#,
        )
        .expect("catalogue parses");
        let email_profile = brightfield_engine::ColumnProfile {
            name: "email".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 10,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::Labelled {
                label: "identity.person.email".to_owned(),
                confidence: 0.99,
                check: brightfield_engine::semantic::ValueCheck::NoConstraint,
            },
            moments: None,
            temporal: None,
            top: None,
            example: None,
        };
        let normal = prepare_column_meta(&email_profile, None, None, Some(&catalogue));
        assert_eq!(
            normal.glyph,
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::MAIL)
        );

        let coord_facts = crate::one_step::ColumnFacts {
            column: "email".to_owned(),
            label: Some("identity.person.email".to_owned()),
            leaf: "email".to_owned(),
            storage: "VARCHAR".to_owned(),
            tile: None,
            because: String::new(),
            paired: Some("other".to_owned()),
            coordinate: true,
            rows: 10,
            nulls: 0,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        };
        let coord = prepare_column_meta(&email_profile, None, Some(&coord_facts), Some(&catalogue));
        assert_eq!(
            coord.glyph,
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::CURRENT_LOCATION)
        );

        let mut unusable_profile = email_profile;
        unusable_profile.semantic = brightfield_engine::SemanticType::Unusable {
            label: "identity.person.email".to_owned(),
            confidence: 0.99,
            checked: 10,
            failed: 8,
            first_failure: None,
        };
        let fallback = prepare_column_meta(&unusable_profile, None, None, Some(&catalogue));
        assert_eq!(
            fallback.glyph,
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::LETTER_CASE)
        );
    }

    #[test]
    fn preview_grid_pane_without_preview_source_does_not_draw_live_side_list() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = Boot::data_file(&path.to_string_lossy()).expect("sample csv boots");
        let mut app = MeridianApp::headless(boot, Mode::Light);
        assert!(
            !app.charts.doc.tile_columns().is_empty(),
            "opening fixture needs tile columns so live fallback would be visible"
        );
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
        app.charts.doc.rehomed_plots = vec![Some(stale_rect)];

        let table = node_move::held_profiles(app.moved.as_ref(), &app.protocol.doc.model).to_vec();
        let ws = app.layout.live().workspace.clone();
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut side_scroll = 0.0;
        let mut side_list_drawn = false;
        let mut open_columns = BTreeSet::new();
        let mut requests = Vec::new();
        let mut affordances = Vec::new();
        let mut panes_out = None;

        let _ = ctx.run_ui(raw, |ui| {
            let (panes, _, _) = draw_canvas_grid_pane(
                ui,
                ui.max_rect(),
                &mut app.charts,
                &table,
                true,
                None,
                &ws,
                Mode::Light,
                None,
                "Grid \u{b7} preview_step",
                crate::app::GridLayout::Rows,
                crate::app::GridScale::Auto,
                crate::app::GridSort::default(),
                &mut side_scroll,
                &mut side_list_drawn,
                &mut open_columns,
                true,
                None,
                &mut requests,
                &mut affordances,
            );
            panes_out = Some(panes);
        });

        let panes = panes_out.expect("pane drawn");
        assert!(!side_list_drawn);
        assert!(panes.page.is_none());
        assert!(app.charts.doc.rehomed_plots.is_empty());
        assert!(app.charts.doc.column_list_drawn.is_none());
        assert!(app.charts.doc.raster_rect.is_none());
    }

    #[test]
    fn drawn_as_keeps_columns_layout_when_statement_overlay_has_no_typed_rows() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = Boot::data_file(&path.to_string_lossy()).expect("sample csv boots");
        let mut app = MeridianApp::headless(boot, Mode::Light);
        app.set_grid_layout(crate::app::GridLayout::List);
        assert_eq!(app.drawn_grid_layout(), crate::app::GridLayout::List);

        app.overlay = Some(Overlay::Statement(StatementCard::new(String::new(), None)));
        assert_eq!(
            app.drawn_grid_layout(),
            crate::app::GridLayout::List,
            "opening the statement overlay before typed rows land must preserve List"
        );

        app.charts
            .doc
            .show_typed_preview(crate::data_grid::GridPreview::of_typed(
                "query_step".to_owned(),
                crate::data_grid::GridPage {
                    window: 0..0,
                    columns: Vec::new(),
                    rows: Vec::new(),
                },
            ));
        assert_eq!(app.drawn_grid_layout(), crate::app::GridLayout::Rows);
    }

    #[test]
    fn histogram_x_scale_gates_on_histogram_and_prefers_tile_facts() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = Boot::data_file(&path.to_string_lossy()).expect("sample csv boots");
        let app = MeridianApp::headless(boot, Mode::Light);

        let facts_map = app.charts.doc.column_facts();
        let tile_columns = app.charts.doc.tile_columns();
        let catalogue = app.charts.doc.catalogue();
        let lon_idx = tile_columns
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, f)| f.column == "longitude")
            .map(|(i, _)| i)
            .expect("longitude has a histogram tile past the hero");
        let lon_profile = app
            .protocol
            .doc
            .model
            .source()
            .expect("source")
            .profiles
            .iter()
            .find(|p| p.name == "longitude")
            .expect("longitude profile");
        let lon_facts = column_meta_facts(Some(lon_idx), tile_columns, &facts_map, "longitude");
        let lon_meta = prepare_column_meta(lon_profile, Some(lon_idx), lon_facts, catalogue);
        assert!(
            lon_meta.is_histogram,
            "tile_columns must supply longitude's binned-histogram tile instead of point-map"
        );
        let lon_plot = app.charts.doc.composed.plots.get(lon_idx);
        assert!(histogram_x_scale(lon_plot, lon_meta.is_histogram).is_some());
        assert!(histogram_x_scale(lon_plot, false).is_none());
    }

    #[test]
    fn protocol_run_classification_uses_structured_signals() {
        use crate::telemetry::events::{ProtocolRunFailureKind, ProtocolRunOutcome};

        let tmp = tempfile::tempdir().expect("tempdir");
        let disconnected = crate::run::Finished {
            record: None,
            log: "the run of /x/trust-edition-yaml stopped without an answer".into(),
            succeeded: false,
        };
        assert_eq!(
            classify_protocol_run_outcome(tmp.path(), &disconnected, None),
            (
                ProtocolRunOutcome::Failed,
                None,
                Some(ProtocolRunFailureKind::RunnerError),
            )
        );

        let broken_manifest_dir = tmp.path().join("broken");
        std::fs::create_dir_all(&broken_manifest_dir).expect("mkdir");
        std::fs::write(broken_manifest_dir.join("arcform.yaml"), ":\n  - [\n").expect("write");
        assert_eq!(
            classify_protocol_run_outcome(&broken_manifest_dir, &disconnected, None),
            (
                ProtocolRunOutcome::Failed,
                None,
                Some(ProtocolRunFailureKind::ManifestInvalid),
            )
        );

        // A Protocol held back for an operator this Brightfield does not know is refused, not
        // malformed, though arc's own load refuses its manifest.
        let unknown_operator_dir = tmp.path().join("unknown-operator");
        std::fs::create_dir_all(&unknown_operator_dir).expect("mkdir");
        std::fs::write(
            unknown_operator_dir.join("arcform.yaml"),
            "name: newer\nengine: duckdb\nsteps:\n  - name: geocode_places\n    op: geocode@1\n",
        )
        .expect("write");
        assert_eq!(
            classify_protocol_run_outcome(&unknown_operator_dir, &disconnected, None),
            (
                ProtocolRunOutcome::Failed,
                None,
                Some(ProtocolRunFailureKind::EditionRefused),
            )
        );
    }
}

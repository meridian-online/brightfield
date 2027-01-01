//! The egui Protocol panel — the asset-graph view, expressed as four
//! [`brightfield_workbench::Item`]s on the workbench shell contract.
//!
//! Structure, folding in the review of the first (gpui) cut:
//!
//! - **Real dock panes.** Protocol, the DAG canvas, the Operator, and the
//!   Steps sheet are independent [`egui_tiles`] panes in a resizable dock —
//!   not three columns nailed inside one panel. Protocol · (Canvas/Steps
//!   tabs) · Operator is a horizontal split; `S` activates the Steps tab,
//!   `Esc` the Canvas tab.
//! - **Vertical flow by default** (more readable in a dock pane), with a toggle
//!   to the wide horizontal overview.
//! - **The keystroke grammar actually dispatches.** Raw egui key events are
//!   mapped to Protocol-context verbs *through the `brightfield-keys` registry*
//!   (the binding table is the registry's, not a duplicated map) and drive the
//!   framework-free [`ProtocolNav`] / [`StepsSheet`]: `h`/`l` producer/consumer,
//!   `j`/`k` siblings, `za` toggle stage/group/family/CTE fold, `Enter` expand
//!   or open, `/` focus filter search, `Esc` unwind search/filter/Steps sheet,
//!   `S` steps, `y` yank.
//! - **`za` re-lays-out the raster.** Folding a stage, group, parameterised
//!   family, or SQL CTE under the cursor swaps the displayed graph, invalidates
//!   the raster cache, and re-presents through [`EguiCanvasHost`] — the fold
//!   *visibly* collapses/expands in the canvas.
//!
//! # What this file no longer does
//!
//! It used to draw its own chrome. Three pane headers, spelled three different
//! ways; a second heading four pixels off the first inside the inspector body;
//! five treatments of "this thing is selected"; seven places where "there is
//! nothing here" was answered ad hoc, two of them by rendering a header and
//! silence; a colour layer hardcoded to `INK_LIGHT`, so dark mode drew light
//! ink on a dark page. All of that is gone, and none of it is replaced in
//! kind: a pane now **declares** a [`brightfield_workbench::Subject`] and
//! [`brightfield_workbench::PaneChrome`] draws the header band, the empty
//! state, the selection wash and the focus ring from the token layer.
//!
//! The key-hint bar and the breadcrumb this view once drew are gone from here.
//! The view's keys are listed in the Keys sheet, and its crumbs are content in
//! the one top bar the window shares with the chart view.
//!
//! The pure interaction model ([`ProtocolModel`]) is GPU-free and unit-tested;
//! [`ProtocolDoc`] adds the canvas host the panes share, and
//! [`crate::window::MeridianApp`] wires the document to the dock.

mod bare_chart;
mod canvas_pane;
mod console_panes;
mod filter_bar;
mod inspector_pane;
mod load;
mod loss;
mod nav;
mod outline_pane;
mod queries;
mod run_state;
mod spine;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use brightfield_protocol::contract::SkipReason;
use brightfield_protocol::contract_graph::{AssetMeta, RunView, SeamStatus, StepView};
use brightfield_protocol::cte_measure::CteMeasurement;
use brightfield_protocol::filter::{FilterMatches, FilterState};
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, AssetNode, StepId};
use brightfield_protocol::layout::{Flow, Layout, LayoutConfig};
use brightfield_protocol::marks::StepMark;
use brightfield_protocol::path::GraphPath;
use brightfield_protocol::{
    fold_graph, ClassificationInput, FoldState, FoldedGraph, ProtocolNav, StepsSheet,
};

use brightfield_render::canvas_host::{Color, PixelSize};

use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::registry::{DockSide, Slot};
use brightfield_workbench::{Icon, ItemId, ItemRegistry, ItemSpec, PaneKey, Verb};
use meridian_design::{semantic, spacing};

use brightfield_render::asset_scene::detail::{stage_hulls, GraphDetail, StageHull};

use crate::canvas::{CanvasSlot, EguiCanvasHost};
use crate::design::Mode;
use crate::one_step::{ColumnFacts, OneStepProtocol};
use crate::shelf::{ColumnList, ListReport};

pub use bare_chart::BareChart;
pub(crate) use canvas_pane::CanvasHit;
pub(crate) use filter_bar::{
    draw_graph_filter_header, draw_spine_filter_strip, graph_filter_search_id,
    spine_filter_search_id,
};
pub use filter_bar::{graph_filter_header_boot_height, FilterBarDrawn, SpineFilterDrawn};
pub(crate) use inspector_pane::order_words;
pub use inspector_pane::{
    comparison_words, condition_field_id, condition_value_id, ClauseColumn, ConditionEdit,
    FilterCondition, PlainClause, SinkOutputSummary, SinkOutputTarget, ASKING_STEP_VALUES,
    CHECKS_LABEL, COMMAND_GLOSS, COMMAND_LABEL, CONDITION_LABEL, COPY_URI, EDIT_STEP, KEEPS_LABEL,
    MEASURES_LABEL, NOT_RUN_GLOSS, ORDER_LABEL, REASON_LABEL, REVEAL_IN_FINDER, REVERT_CONDITION,
    SORTS_LABEL,
};
#[cfg(test)]
pub(crate) use load::load_manifest;
pub use load::{
    column_row_id, load_contract_str, load_protocol_offline, load_protocol_str,
    load_protocol_through_arc, load_protocol_through_arc_with_typed, offline_optin, outcome_word,
    run_less_manifest_refusal, ProtocolInputs, NOT_RECORDED, NOT_RUN, OFFLINE_VAR,
};
pub(crate) use load::{embedded_sources, load_manifest_with_typed};
pub(crate) use loss::LossAsk;
pub use loss::{
    repair_label, LossOffer, Repair, Showing, BACK_TO_TABLE, KEEP_REPAIR, LOSS_LABEL,
    LOSS_NEEDS_RUN, LOST_ROWS_MAY_DIFFER, SHOW_ROWS_LEFT_OUT, SHOW_VALUES_NOT_CONVERTED,
};
pub use nav::{
    put_column_channel, FIT_GRAPH, OPEN_SOURCES_BROWSER, ORGANISE_JOINS, PICK_STEP,
    PUT_COLUMN_VERBS, REMOVE_STEP,
};
pub(crate) use outline_pane::{
    apply_fold_to_state, caption_font, row_ask, spine_list_ui, step_target_table,
};
pub use outline_pane::{
    places_ui, spine_state_mark, spine_thin_ui, ListFilter, PlaceAsk, PlaceDrawn, PlaceTab,
    SpineListDrawn, SpineListStyle, COMPACT_CHIP, EXPAND_ALL_CHIP, FILTER_STEPS, GRAPH_CHIP_HINT,
    LIST_MENU, NO_TABLES, PLACES_MAX_SHARE,
};
pub(crate) use queries::{has_chart_reading_in, tables_read_by_in};
pub use queries::{
    readers_in, readers_of_set_in, removal_scope_from_manifest, removal_scope_from_reading,
    removal_target_and_scope, SinkDirCache,
};
pub(crate) use run_state::human_bytes;
pub use run_state::{
    check_message, format_step_line, run_state_recorded, EditOverlay, Problem, NO_MESSAGE,
    NO_PROBLEMS, NO_RECORD, NO_RECORD_HEADING,
};
pub(crate) use spine::{caption, with_dirty_steps, with_pending_steps};
pub use spine::{
    ModelJoins, NodeView, PreviewedColumn, Spine, SpineMarker, SpineRole, SpineRow, MODEL_STEP,
};

use canvas_pane::{hit_test, CanvasPane};
use console_panes::{LogPane, QualityPane, StepsPane, TestsPane};
use inspector_pane::InspectorPane;
use nav::protocol_key_table;
use outline_pane::{preceding_step_for_table, step_target_asset, OutlinePane};
use run_state::overtake_up_to_date;
use spine::viewable_nodes;

/// **The steps no removal is offered on**: a one-step Protocol's `load`, an
/// own-files Protocol's load of each table it records, and the steps its model
/// writes. A load is what every later step reads from, and the model's steps
/// are written again whenever the model is, so neither is the analyst's to take
/// out of the spine.
fn fixed_steps(source: Option<&OneStepProtocol>, graph: &AssetGraph) -> BTreeSet<StepId> {
    let mut fixed = BTreeSet::from([crate::one_step::STEP_NAME.to_string()]);
    let Some(source) = source else {
        return fixed;
    };
    let loads = crate::own_files::load_step_names(&source.dir);
    if !loads.is_empty() {
        fixed.extend(loads);
        fixed.extend(
            graph
                .seams
                .keys()
                .filter(|step| crate::own_files::is_model_step(step))
                .cloned(),
        );
    }
    fixed
}

// ---------------------------------------------------------------------------
// ProtocolModel — the GPU-free interaction model (unit-tested).
// ---------------------------------------------------------------------------

/// Exclusive selection in the Protocol model: either an asset node or a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// A selected asset node.
    Asset(AssetId),
    /// A selected step.
    Step(StepId),
}

/// What a data file's table was measured as when it was read: its columns, its dashboard's tiles,
/// the engine's profiles, and the casts it is read through.
pub(crate) struct HeldFigures {
    pub(crate) columns: Vec<crate::one_step::ColumnFacts>,
    pub(crate) tiles: Vec<crate::one_step::ColumnFacts>,
    pub(crate) profiles: Vec<brightfield_engine::ColumnProfile>,
    pub(crate) casts: Vec<(String, String)>,
}

/// The Protocol panel's pure state: the single full graph, the unified fold and
/// filter state, the nav/sheet cores, the selection, and the view toggles. No
/// GPU, no egui rendering — just the model the panes render and the key grammar
/// drives.
pub struct ProtocolModel {
    /// Protocol name (breadcrumb).
    pub protocol: String,
    graph_full: AssetGraph,
    /// SQL source text keyed by step id, kept ready for [`ClassificationInput`].
    sql_sources: BTreeMap<StepId, String>,
    /// The text of each step file, where `sql_sources` may hold a stand-in.
    step_files: BTreeMap<StepId, String>,
    /// Own-files source ingest step ids, kept ready for [`ClassificationInput`].
    source_steps: BTreeSet<StepId>,
    /// Unified user-controlled fold state shared across Spine and Graph.
    pub fold_state: FoldState,
    /// Current folded graph, stage bands, classification, and projection maps.
    pub folded: FoldedGraph,
    /// Active non-destructive filter and lineage focus criteria.
    pub filter: FilterState,
    /// Evaluated filter matches projected onto [`Self::folded`].
    pub filter_matches: FilterMatches,
    /// Whether the Protocol search/filter input currently holds keyboard focus.
    pub filter_search_focused: bool,
    /// Whether the compact Spine filter strip is currently expanded (used when
    /// the canvas holds a view other than Graph).
    pub spine_filter_open: bool,
    /// Measured CTE schemas (`DESCRIBE`) and estimated row counts (`EXPLAIN`)
    /// keyed by CTE node id (`cte.<protocol>.<relation>#<name>`).
    cte_measurements: BTreeMap<AssetId, CteMeasurement>,
    /// What the window has read of the steps to say what each lost.
    step_readings: crate::step_loss::StepReadings,
    statuses: BTreeMap<StepId, SeamStatus>,
    assets: BTreeMap<AssetId, AssetMeta>,
    steps: BTreeMap<StepId, StepView>,
    run: Option<RunView>,
    /// Newest observed `(run_id, possible_copies)` for this Protocol, kept
    /// independently of step-set matching — see [`ProtocolInputs::observed_run_copies`].
    observed_run_copies: Option<(String, Vec<brightfield_protocol::PossibleCopy>)>,
    /// Whether `run` is a preview — see [`ProtocolInputs::run_is_preview`].
    run_is_preview: bool,
    /// [`ProtocolInputs::previous_measures`], kept as the run is.
    previous_measures: BTreeMap<String, Option<f64>>,
    /// Each step's line as it finished on the live stream; see
    /// [`ProtocolModel::push_step_line`].
    step_lines: Vec<String>,
    /// What the last run started from this window printed — see
    /// [`ProtocolModel::run_log`].
    run_log: Option<String>,
    /// Whether [`Self::run_log`] is the log of a run that wrote no record, so
    /// that any record the model holds is older than it.
    run_log_unrecorded: bool,
    /// Spatial navigator over [`Self::folded`]'s visible graph.
    nav: ProtocolNav,
    sheet: StepsSheet,
    pick: Option<Pick>,
    /// Whether the reader made [`Self::pick`], rather than the window opening
    /// on it. Only a choice fades what is off its path in the graph, so a
    /// Protocol opens with the whole of its path in full ink.
    chosen: bool,
    flow: Flow,
    show_sheet: bool,
    /// A pending `z` awaiting the second key of its chord: `a`, or a channel's
    /// letter.
    pending_z: bool,
    /// A pending `d` awaiting the second `d` of `d d`, which removes a step.
    pending_d: bool,
    /// The steps no removal is offered on: the loads, and the steps the model
    /// writes ([`ProtocolModel::removable_step`]).
    fixed_steps: BTreeSet<StepId>,
    /// The recorded steps removed and not yet saved, mirrored in from the chart
    /// document each frame ([`ProtocolModel::set_removing`]), which is where the
    /// draft lives so that a Protocol read again keeps it.
    removing: BTreeSet<StepId>,
    /// A step `remove-step` was asked for this frame, drained by the window,
    /// which decides whether it may go and keeps the draft on the chart
    /// document. Recorded here for the reason [`Self::column_pick`] is: the
    /// model cannot write the chart document.
    remove_ask: Option<StepId>,
    /// A node view (`Grid` or `Report`) that `Enter` asked the window to open
    /// this frame, drained by the window.
    open_ask: Option<crate::window::CanvasHolds>,
    /// Whether `open-sources-browser` was asked for this frame, drained by the
    /// window, which holds the sources browser and the Protocol it adds to.
    browser_ask: bool,
    /// Whether `organise-joins` was asked for this frame, drained by the
    /// window, which holds the Protocol's model and opens the organise sheet.
    organise_ask: bool,
    /// The last yanked address, shown as a transient confirmation.
    yank_flash: Option<AssetId>,
    /// Drained by the shell to perform the actual clipboard copy.
    yank_request: Option<AssetId>,
    /// The current laid-out graph (matches `flow` + `fold_state`).
    layout: Layout,
    layout_key: (u64, Flow),
    /// The columns of the one table this Protocol produces — the rows the
    /// outline lists under it. Empty for a Protocol with no profiled table
    /// behind it, which is every manifest read off disk.
    columns: Vec<ColumnFacts>,
    /// The same facts in the composition's plot order — one per tile.
    tiles: Vec<ColumnFacts>,
    /// The asset those columns hang under.
    table: Option<AssetId>,
    /// The chart or dashboard node whose file the chart document holds: the
    /// page [`Self::dashboard`] names when a document opens, and `None` once
    /// the window moves to a node no chart it holds reads. See
    /// [`Self::held_chart`].
    held_chart: Option<AssetId>,
    /// The spec brightfield wrote when a data file was opened, and where it
    /// would be written. `None` for a Protocol read off disk.
    source: Option<OneStepProtocol>,
    /// Whether the tables have a grid to open though none is held yet. See
    /// [`Self::set_offers_views`].
    offers_views: bool,
    /// Whether the Protocol's saved charts and dashboards can open from its
    /// last run though no table is held yet. See [`Self::set_offers_charts`].
    offers_charts: bool,
    /// Whether this window shows panel tiles over the Protocol rather than
    /// standalone saved chart pages. See [`Self::set_panel_tiles`].
    panel_tiles: bool,
    /// The generated steps in this Protocol, when the folder holds any. See
    /// [`ProtocolInputs::generated`].
    generated: Option<crate::generated::GeneratedProtocol>,
    /// Disk SQL edits since the adopted run, and steps dragged stale downstream.
    edits: EditOverlay,
    /// Arc's own reading of this Protocol, when opened through
    /// [`load_protocol_through_arc`].
    reading: Option<arc::spec::ProtocolReading>,
    /// See [`ProtocolInputs::marks`].
    marks: BTreeMap<StepId, Vec<StepMark>>,
    /// Join quality warning marks attached to committed join steps by
    /// `JoinProfileWorker` (unmatched rows or row multiplication).
    join_warnings: BTreeMap<StepId, String>,
    /// See [`ProtocolInputs::folder_refused`].
    folder_refused: Option<String>,
    /// See [`ProtocolInputs::reading_refused`].
    reading_refused: Option<String>,
    /// See [`ProtocolInputs::typed`].
    typed: BTreeMap<StepId, Option<u64>>,
    /// See [`ProtocolInputs::model_joins`].
    model_joins: Option<ModelJoins>,
    /// See [`ProtocolInputs::manifest_dir`].
    manifest_dir: Option<PathBuf>,
    /// The files the Protocol's record of its sources names, by their path in
    /// lower case, which is how arc names the asset: what a file's row on the
    /// spine is spelled from.
    written_paths: BTreeMap<String, PathBuf>,
    /// The analyst's home folder, which a file's row reads from as `~`.
    home: PathBuf,
    /// Which column the chart document has selected — a tile's, or a column
    /// of the table the dashboard draws no tile for — mirrored in from it each
    /// frame so the Outline's `z` and the inspector's heading cannot name two
    /// different columns. The inspector's heading is a tile's, so a selected
    /// column with no tile has no heading.
    selected_column: Option<String>,
    /// The columns of a step's preview while the grid shows one in place of
    /// the held table's rows ([`Self::set_previewed_columns`]).
    previewed_columns: Option<(AssetId, Vec<PreviewedColumn>)>,
    /// A column the reader picked in the Columns tab, drained by the window
    /// and handed to the chart document. The rail cannot write the chart
    /// document itself, so the pick is recorded here and carried across after
    /// the frame.
    column_pick: Option<String>,
    /// **Whether the Outline's cursor is on a column** rather than on a spine
    /// row: a column picked in the Columns tab, or selected on the dashboard,
    /// puts it there, and a spine row selected by any gesture (a click,
    /// `h j k l`, or a fold) takes it off. The
    /// column it is on is [`Self::selected_column`]. A column is put on a
    /// channel from here ([`Self::outline_column`]), so `z c` on a spine row
    /// puts no column, with or without one selected before it —
    /// `z_c_on_a_spine_row_changes_nothing`.
    on_column_row: bool,
    /// A column put on a channel from the Outline this frame, by `z` and the
    /// channel or by the palette, drained by the window,
    /// which keeps it on the hero's shelf. Recorded here for the reason
    /// [`Self::column_pick`] is: the outline cannot write the chart document.
    column_put: Option<(ShelfChannel, String)>,
    /// The list of a channel's columns, while a shelf cell is active. The
    /// window draws it as a card hung from that cell.
    column_list: Option<ColumnList>,
    /// What a click on a row of that list decided, drained by the window with
    /// what the list's keys decided.
    list_reports: Vec<ListReport>,
    /// Bumps on every re-layout — the raster cache invalidates on every fold or
    /// flow change.
    layout_gen: u64,
    /// Bumps whenever [`Self::filter_matches`] changes so the raster cache
    /// re-presents dimming/badges without forcing a re-layout.
    filter_gen: u64,
    /// Bumps whenever a keyboard move changes the selection — the cue for the
    /// canvas to keep the freshly-selected node in frame (see `request_frame`).
    frame_gen: u64,
    /// Whether the canvas draws the whole graph inside its pane rather than at
    /// full size. It holds through folds, flow changes and resizes until it is
    /// turned off.
    fit_graph: bool,
    key_table: BTreeMap<String, &'static str>,
    /// The verbs a key performed since the window last took them
    /// ([`Self::take_keys_answered`]).
    keys_answered: Vec<&'static str>,
}

impl ProtocolModel {
    /// Build the model over `inputs` with the initial `flow`.
    #[must_use]
    pub fn new(inputs: ProtocolInputs, flow: Flow) -> Self {
        let source_steps = inputs.effective_source_steps();
        let class_input = ClassificationInput {
            sql_sources: &inputs.sql_sources,
            source_steps: &source_steps,
        };
        let mut fold_state = FoldState::default_for(&inputs.graph_full, &class_input);
        let failed_steps: BTreeSet<StepId> = inputs
            .statuses
            .iter()
            .filter_map(|(step, status)| (*status == SeamStatus::Failed).then_some(step.clone()))
            .collect();
        if !failed_steps.is_empty() {
            fold_state.auto_expand_failed(&inputs.graph_full, &class_input, &failed_steps);
        }
        let folded = fold_graph(&inputs.graph_full, &class_input, &fold_state);
        let nav = ProtocolNav::new(&folded.graph);
        // **A data file opens with nothing selected.** The rail carries two
        // marks — a bar on the row whose content is on the canvas, a fill and
        // a bar on the row a reader picked — and a boot cursor picked into the
        // spine puts the second one on a row nobody chose, next to the first. The
        // keyboard cursor still starts where the nav puts it: `selected` is
        // what the rails draw, `nav.cursor()` is where `hjkl` resume from, and
        // the first keystroke seeds one from the other.
        //
        // `source` is what says this Protocol was opened as a data file — it
        // carries the spec Save would write, and `OneStepProtocol::inputs` is
        // what sets it. A Protocol read from a manifest keeps the boot
        // selection it has had: there is no dashboard on its canvas for the bar
        // to stand on, so the picked mark is the one it draws.
        //
        // Both halves are read off a frame by
        // `a_fresh_open_holds_the_dashboard_and_marks_the_row_that_says_so` and
        // by `a_manifest_of_many_steps_puts_each_step_above_the_asset_it_produced`.
        let pick = if inputs.source.is_some() {
            None
        } else {
            nav.cursor().cloned().map(Pick::Asset)
        };
        let cfg = Self::layout_config(&folded.graph, inputs.table.as_ref(), flow);
        let layout = brightfield_protocol::layout(&folded.graph, &cfg);
        let mut sheet_rows = inputs.sheet_rows;
        overtake_up_to_date(&mut sheet_rows, &inputs.edits);
        let sheet = StepsSheet::from_rows(sheet_rows);
        let fixed_steps = fixed_steps(inputs.source.as_ref(), &inputs.graph_full);
        let mut model = Self {
            protocol: inputs.protocol,
            graph_full: inputs.graph_full,
            sql_sources: inputs.sql_sources,
            step_files: inputs.step_files,
            source_steps,
            fold_state,
            folded,
            filter: FilterState::default(),
            filter_matches: FilterMatches::default(),
            filter_search_focused: false,
            spine_filter_open: false,
            cte_measurements: BTreeMap::new(),
            step_readings: crate::step_loss::StepReadings::default(),
            statuses: inputs.statuses,
            assets: inputs.assets,
            steps: inputs.steps,
            run: inputs.run,
            observed_run_copies: inputs.observed_run_copies,
            run_is_preview: inputs.run_is_preview,
            previous_measures: inputs.previous_measures,
            step_lines: Vec::new(),
            run_log: None,
            run_log_unrecorded: false,
            columns: inputs.columns,
            tiles: inputs.tiles,
            table: inputs.table,
            held_chart: None,
            source: inputs.source,
            offers_views: false,
            offers_charts: false,
            panel_tiles: false,
            generated: inputs.generated,
            edits: inputs.edits,
            reading: inputs.reading,
            marks: inputs.marks,
            join_warnings: BTreeMap::new(),
            folder_refused: inputs.folder_refused,
            reading_refused: inputs.reading_refused,
            typed: inputs.typed,
            model_joins: inputs.model_joins,
            written_paths: inputs
                .manifest_dir
                .as_deref()
                .and_then(|dir| crate::own_files::read_sources(dir).ok())
                .into_iter()
                .flat_map(|sources| sources.tables)
                .map(|t| (t.file.to_string_lossy().to_lowercase(), t.file))
                .collect(),
            home: crate::protocols_dir::home(),
            manifest_dir: inputs.manifest_dir,
            selected_column: None,
            previewed_columns: None,
            column_pick: None,
            on_column_row: false,
            column_put: None,
            column_list: None,
            list_reports: Vec::new(),
            nav,
            sheet,
            pick,
            chosen: false,
            flow,
            show_sheet: false,
            pending_z: false,
            pending_d: false,
            fixed_steps,
            removing: BTreeSet::new(),
            remove_ask: None,
            open_ask: None,
            browser_ask: false,
            organise_ask: false,
            yank_flash: None,
            yank_request: None,
            layout,
            layout_key: (0, flow),
            layout_gen: 0,
            filter_gen: 0,
            frame_gen: 0,
            fit_graph: false,
            key_table: protocol_key_table(),
            keys_answered: Vec::new(),
        };
        // A document opens with the chart document holding `inputs.held_chart`
        // when one was loaded explicitly, and otherwise its table's own page
        // when the chart document holds that page.
        model.held_chart = inputs.held_chart.or_else(|| model.default_held_chart());
        // Seed the nav's spatial geometry from the initial folded layout so the
        // very first keystroke moves along the drawn flow.
        model.sync_nav_geometry();
        model
    }

    /// **The one layout configuration this view lays out through**: the flow,
    /// and the chips the table node carries in its foot.
    ///
    /// This module's calls to `brightfield_protocol::layout` go through it, so
    /// the boot layout, the canvas raster, and the nav's spatial geometry agree
    /// on the exact card sizes
    /// (`the_boot_layout_is_the_layout_the_canvas_draws`).
    fn layout_config(graph: &AssetGraph, table: Option<&AssetId>, flow: Flow) -> LayoutConfig {
        let view_chips = if table.is_some() {
            viewable_nodes(graph)
                .map(|id| (id.clone(), NodeView::chip_labels()))
                .collect()
        } else {
            BTreeMap::new()
        };
        LayoutConfig {
            flow,
            view_chips,
            ..LayoutConfig::default()
        }
    }

    /// The layout the canvas opens on: the resting folded graph at `flow`,
    /// before any user fold or flow transpose.
    #[must_use]
    pub fn boot_layout(inputs: &ProtocolInputs, flow: Flow) -> Layout {
        let folded = inputs.resting_folded_graph();
        let cfg = Self::layout_config(&folded.graph, inputs.table.as_ref(), flow);
        brightfield_protocol::layout(&folded.graph, &cfg)
    }

    /// The canvas the window is **sized for**: the componentwise largest of the
    /// resting folded graph and (when any SQL step is visible at rest) its
    /// CTE-expanded twin, at the boot flow. Never grows to cover the fully
    /// unfolded graph on large Protocols.
    #[must_use]
    pub fn boot_extent(inputs: &ProtocolInputs, flow: Flow) -> (f64, f64) {
        let source_steps = inputs.effective_source_steps();
        let class_input = ClassificationInput {
            sql_sources: &inputs.sql_sources,
            source_steps: &source_steps,
        };
        let resting_state = FoldState::default_for(&inputs.graph_full, &class_input);
        let resting = fold_graph(&inputs.graph_full, &class_input, &resting_state);
        let cfg = Self::layout_config(&resting.graph, inputs.table.as_ref(), flow);
        let base = brightfield_protocol::layout(&resting.graph, &cfg);
        let mut w = base.width;
        let mut h = base.height;

        let visible_sql_steps: BTreeSet<StepId> = resting
            .graph
            .nodes
            .values()
            .filter_map(|n| n.step.as_ref())
            .filter(|s| inputs.sql_sources.contains_key(*s))
            .cloned()
            .collect();
        if !visible_sql_steps.is_empty() {
            let mut exploded_state = resting_state;
            exploded_state.cte_expanded = visible_sql_steps;
            let exploded = fold_graph(&inputs.graph_full, &class_input, &exploded_state);
            let exp_cfg = Self::layout_config(&exploded.graph, inputs.table.as_ref(), flow);
            let exp_layout = brightfield_protocol::layout(&exploded.graph, &exp_cfg);
            w = w.max(exp_layout.width);
            h = h.max(exp_layout.height);
        }
        (w, h)
    }

    /// Whether the canvas draws the whole graph inside its pane.
    #[must_use]
    pub fn fits_graph(&self) -> bool {
        self.fit_graph
    }

    /// The box round each stage the canvas draws, for the graph at its smallest.
    #[must_use]
    pub fn stage_hulls(&self) -> Vec<StageHull> {
        stage_hulls(
            &self.layout,
            &self.folded.bands,
            &self.folded.full_to_visible,
        )
    }

    /// Feed the nav the folded graph's rendered geometry at the current flow,
    /// so `hjkl` resolve to the on-screen producer/consumer/sibling.
    pub(super) fn sync_nav_geometry(&mut self) {
        self.nav.set_geometry(self.flow, &self.layout);
    }

    /// The graph currently shown in the canvas and Spine: the unified folded
    /// graph derived from `graph_full` under [`Self::fold_state`].
    #[must_use]
    pub fn displayed_graph(&self) -> &AssetGraph {
        &self.folded.graph
    }

    /// Whether the protocol declares any assets at all.
    #[must_use]
    pub fn has_assets(&self) -> bool {
        !self.graph_full.nodes.is_empty()
    }

    /// Whether the selection — or, failing that, the node whose view the
    /// canvas holds — names an asset or step that is still in the graph.
    #[must_use]
    pub fn has_selection(&self, canvas_node: Option<&AssetId>) -> bool {
        match self.pick.as_ref() {
            Some(Pick::Asset(id)) => self.graph_holding(id).is_some(),
            Some(Pick::Step(step)) => self.knows_step(step),
            None => canvas_node.is_some_and(|id| self.graph_holding(id).is_some()),
        }
    }

    /// The graph `id` is a node of: the one drawn, the full one, or the one
    /// with expanded CTEs, whose nodes a plain list shows inside a stage the
    /// graph has folded.
    fn graph_holding(&self, id: &AssetId) -> Option<&AssetGraph> {
        [
            Some(&self.folded.graph),
            Some(&self.graph_full),
            self.folded.cte_working_graph(),
        ]
        .into_iter()
        .flatten()
        .find(|graph| graph.nodes.contains_key(id))
    }

    /// The node `id` names, in the graph [`Self::graph_holding`] finds it in.
    fn node_held(&self, id: &AssetId) -> Option<&AssetNode> {
        self.graph_holding(id)?.nodes.get(id)
    }

    /// Whether `step` is known to this Protocol's full graph or typed unsaved
    /// steps (case-sensitive seam key match).
    #[must_use]
    pub fn knows_step(&self, step: &str) -> bool {
        self.graph_full.seams.contains_key(step) || self.is_typed(step)
    }

    /// The current layout (matches the displayed graph + flow).
    #[must_use]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The current reading axis.
    #[must_use]
    pub fn flow(&self) -> Flow {
        self.flow
    }

    /// Whether the S steps sheet is active.
    #[must_use]
    pub fn show_sheet(&self) -> bool {
        self.show_sheet
    }

    /// Make the sheet flag agree with the dock's active centre tab.
    ///
    /// The shell drives the tab strip from this flag before it draws, and reads
    /// a manual tab click back into it afterwards, so a pointer click on the
    /// Steps tab opens the sheet by the same route the `shift-S` verb does.
    pub fn set_show_sheet(&mut self, show: bool) {
        self.show_sheet = show;
        if show {
            self.filter_search_focused = false;
        }
    }

    /// The current exclusive selection (asset or step).
    #[must_use]
    pub fn pick(&self) -> Option<&Pick> {
        self.pick.as_ref()
    }

    /// The current selection (dotted asset id), when an asset is picked.
    #[must_use]
    pub fn selected(&self) -> Option<&AssetId> {
        match self.pick.as_ref() {
            Some(Pick::Asset(id)) => Some(id),
            Some(Pick::Step(_)) | None => None,
        }
    }

    /// The currently picked step id, when a step is picked.
    #[must_use]
    pub fn picked_step(&self) -> Option<&StepId> {
        match self.pick.as_ref() {
            Some(Pick::Step(step)) => Some(step),
            Some(Pick::Asset(_)) | None => None,
        }
    }

    /// Select `step` exclusively, clearing any asset or column-row cursor.
    pub fn select_step(&mut self, step: StepId) {
        self.pick = Some(Pick::Step(step));
        self.chosen = true;
        self.on_column_row = false;
        self.yank_flash = None;
    }

    /// The path of a graph with nothing chosen: the steps a condition skipped in
    /// the last run.
    fn resting_path(&self) -> GraphPath {
        let skipped = |s: &StepView| {
            matches!(
                s.skip_reason_kind(),
                Some(SkipReason::ConditionNo | SkipReason::UpstreamSkipped)
            )
        };
        GraphPath::resting(
            self.steps
                .iter()
                .filter(|(_, s)| skipped(s))
                .map(|(step, _)| step.clone())
                .collect(),
        )
    }

    /// The path the graph on the canvas draws: the resting one, and the one
    /// through what the reader chose. A choice inside a fold runs through the
    /// tile it is folded into.
    #[must_use]
    pub fn graph_path(&self) -> GraphPath {
        let path = self.resting_path();
        let graph = self.displayed_graph();
        match self.pick.as_ref().filter(|_| self.chosen) {
            Some(Pick::Step(step)) => path.through_step(graph, step),
            Some(Pick::Asset(_)) => match self.selection_site() {
                Some(site) => path.through_node(graph, &site),
                None => path,
            },
            None => path,
        }
    }

    /// Whether the graph is drawn round something the reader chose.
    #[must_use]
    pub fn has_choice(&self) -> bool {
        self.chosen
    }

    /// The selection and whether the reader made it, to put back with
    /// [`Self::restore_pick`].
    pub(crate) fn held_pick(&self) -> (Option<Pick>, bool) {
        (self.pick.clone(), self.chosen)
    }

    /// Say whether the selection just put back in code was the reader's choice
    /// before, since [`Self::select_id`] and [`Self::select_step`] take each
    /// selection for one.
    pub(crate) fn keep_choice(&mut self, chosen: bool) {
        self.chosen = chosen && self.pick.is_some();
    }

    /// Let go of the reader's choice, so the graph stands in full ink again.
    /// What is selected stays selected. Returns whether there was one.
    pub fn let_go_of_choice(&mut self) -> bool {
        std::mem::take(&mut self.chosen)
    }

    /// Take the node view (`Grid` or `Report`) that `Enter` asked the window
    /// to open this frame, if any.
    pub fn take_open_ask(&mut self) -> Option<crate::window::CanvasHolds> {
        self.open_ask.take()
    }

    /// Folder identity of this Protocol on disk, if any.
    pub(crate) fn protocol_dir(&self) -> Option<&std::path::Path> {
        self.manifest_dir
            .as_deref()
            .or_else(|| self.source.as_ref().map(|s| s.dir.as_path()))
    }

    /// Asset ids participating in `step` on the currently displayed graph and
    /// layout: endpoints of routed lanes carrying `step` in `vias`, nodes
    /// produced by `step`, and endpoints of graph edges with `via == step`.
    #[must_use]
    pub fn step_part_nodes(&self, step: &str) -> BTreeSet<AssetId> {
        let mut parts = BTreeSet::new();
        for route in &self.layout.lanes {
            if route.vias.iter().any(|s| s == step) {
                parts.insert(route.from.clone());
                parts.insert(route.to.clone());
            }
        }
        let graph = self.displayed_graph();
        for node in graph.nodes.values() {
            if node.step.as_deref() == Some(step) {
                parts.insert(node.id.clone());
            }
        }
        for edge in &graph.edges {
            if edge.via.as_deref() == Some(step) {
                parts.insert(edge.from.clone());
                parts.insert(edge.to.clone());
            }
        }
        parts
    }

    /// The last-yanked address confirmation, if any.
    #[must_use]
    pub fn yank_flash(&self) -> Option<&AssetId> {
        self.yank_flash.as_ref()
    }

    /// The steps sheet (rows + cursor).
    #[must_use]
    pub fn sheet(&self) -> &StepsSheet {
        &self.sheet
    }
}

// ---------------------------------------------------------------------------
// ProtocolDoc — the state every pane in this view shares.
// ---------------------------------------------------------------------------

/// The protocol view's **document**: the interaction model, and the canvas the
/// DAG rasters into.
///
/// Every pane in the view reads this and two of them write it — clicking a node
/// on the canvas selects it, and so does clicking an asset row in the rail. No
/// [`brightfield_workbench::Item`] holds a handle to it: the shell hands out exactly one `&mut
/// ProtocolDoc`, for the duration of one pane's draw. That is the aliasing rule
/// the whole contract hangs off, and it is why the canvas host lives *here*
/// rather than inside the canvas pane.
pub struct ProtocolDoc {
    /// The interaction model — GPU-free, unit-tested, and the only writer of
    /// selection, fold and filter state.
    pub model: ProtocolModel,
    /// The DAG raster: the host, the presented texture, and the key it was
    /// presented at.
    pub canvas: CanvasSlot<CanvasKey>,
    /// The content box the canvas pane was last handed, in window-space logical
    /// points — `None` until a frame has been laid out.
    ///
    /// Written by the canvas pane before it looks for a texture, so it is
    /// observable on a *headless* document, and written *outside* the scroll
    /// area so it is the box the dock gave the pane rather than the scrolled
    /// content's. The chart view has had this since its window was caught
    /// clipping its own raster; this view had no equivalent, and its failure
    /// mode is quieter still — the canvas scrolls rather than clips, so a
    /// window a hundred points short opens the graph part-scrolled and no
    /// baseline can tell that from a graph that is simply large.
    pub viewport: Option<egui::Rect>,
    /// What the window's canvas holds this frame, mirrored here so the
    /// navigator rail can mark the row whose content is on it.
    ///
    /// **Written by the window before the pane draws; the pane reads it and
    /// does not set it.**
    /// The canvas belongs to the window — [`crate::window::MeridianApp`] latches
    /// it and reconciles it against the documents each frame — so a pane that
    /// decided this for itself would be a second answer to a question the
    /// window has already answered, which is the defect
    /// [`crate::window::graph_takes_the_canvas`] exists to prevent one level up.
    pub canvas_holds: crate::window::CanvasHolds,
    /// The chart the window holds with no Protocol behind it, or `None` over a
    /// Protocol, the model or the front door. Set by the window each frame,
    /// and read by the empty states of the navigator, Run log and Problems.
    pub bare_chart: Option<BareChart>,
    /// The rows the Protocol pane drew in the last frame this document was
    /// drawn in, in draw order — captions, stage headers, group headers,
    /// plumbing drawers, and spine rows.
    ///
    /// Recorded rather than re-derived, for the reason
    /// [`crate::window::MeridianApp::region_rect`] is recorded: a claim about
    /// what a reader sees in the rail has to come off the frame that drew it,
    /// and a test that asked [`ProtocolModel::spine`] again would be comparing
    /// the derivation with itself.
    pub spine_drawn: Vec<SpineRowDrawn>,
    /// Where a plain list's menu button was drawn on the last frame.
    pub list_menu: Option<egui::Rect>,
    /// Where the Spine header's `Compact` chip was drawn on the last frame.
    pub compact_chip: Option<egui::Rect>,
    /// Where the Spine header's `Expand all` chip was drawn on the last frame.
    pub expand_all_chip: Option<egui::Rect>,
    /// The content box the Protocol pane was last handed — what the first
    /// caption row's `SPACE_1` of clearance is measured from. `None` until a
    /// frame has laid the pane out.
    pub spine_body: Option<egui::Rect>,
    /// What a reader asked the canvas to hold this frame — a view row, the
    /// dashboard's row or a view chip on the graph — if one was clicked.
    /// Taken by the window, which owns what the canvas holds.
    canvas_pick: Option<crate::window::CanvasHolds>,
    /// A step clicked in the spine (`List` step row or step-only `Thin` mark),
    /// drained by the window so panel tiles can be deselected cleanly before
    /// activating `Pick::Step`.
    step_pick: Option<StepId>,
    /// An asset pill clicked in the Step Inspector (`Reads`/`Writes`), drained
    /// by the window to open Grid for tabular assets or select non-tabular ones.
    asset_jump_ask: Option<AssetId>,
    /// What a reader asked of the Step section's account of what a step lost,
    /// taken by the window as [`Self::asset_jump_ask`] is.
    loss_ask: Option<LossAsk>,
    /// What the Step section offers beside that account this frame.
    pub loss_offer: LossOffer,
    /// Whether a reader clicked the graph chip in the spine's head this frame.
    /// Taken by the window for the same reason [`ProtocolDoc::canvas_pick`] is.
    graph_pick: bool,
    /// What hovering the spine head's New chart chip says, when `new-chart`
    /// can act and the chip is drawn. Written by the window before the pane
    /// draws, from the predicate the pane header's New chart button reads.
    pub new_chart_offer: Option<String>,
    /// Where the spine head's New chart chip was drawn on the last frame.
    pub new_chart_chip: Option<egui::Rect>,
    /// Whether a reader clicked the spine head's New chart chip this frame.
    new_chart_pick: bool,
    /// The open places, as the list above the spine names them. Written by the
    /// window before the pane draws, as [`ProtocolDoc::canvas_holds`] is.
    pub places: Vec<PlaceTab>,
    /// Where each open place was drawn in the last frame, top to bottom,
    /// recorded for the reason [`ProtocolDoc::spine_drawn`] is.
    pub places_drawn: Vec<PlaceDrawn>,
    /// What a reader asked of an open place this frame. Taken by the window,
    /// for the reason [`ProtocolDoc::canvas_pick`] is.
    place_ask: Option<PlaceAsk>,
    /// The Protocol's spine, to draw in place of this document's own while another document
    /// holds the canvas. Set by the window each frame.
    pub spine_override: Option<Box<SpineOverride>>,
    /// What a reader asked of the overridden spine this frame. Taken by the window.
    spine_ask: Option<SpineAsk>,
    /// Why **Edit step** is unavailable on this Protocol (restricted, untrusted
    /// or read-only), or `None` where a saved operator step may be edited in
    /// place. Set by the window each frame, read by the Step section and the
    /// spine's step menu.
    pub edit_step_refusal: Option<String>,
    /// The saved steps that write a file and whose operation has a form to edit
    /// them in, which **Edit step** opens beside an operator's. Set by the window
    /// each frame.
    pub editable_sinks: std::collections::BTreeSet<String>,
    /// Whether the Protocol has a file on disk for **Step settings** to read. A
    /// data file opened and not saved has none. Set by the window each frame.
    pub holds_manifest: bool,
    /// The saved operator step a reader asked to edit this frame, from the
    /// Step section's **Edit step** or a step row's menu. Taken by the window.
    edit_step_ask: Option<String>,
    /// The settings of the saved step the Step section describes, or `None`
    /// where it describes no such step. Set by the window each frame.
    pub step_settings: Option<crate::step_settings::SettingsView>,
    /// The saved step whose settings a reader asked to set this frame, from the
    /// Step section's **Step settings** or a step row's menu. Taken by the window.
    step_settings_ask: Option<String>,
    /// The parameters the Protocol declares, for the Run parameters section.
    /// Set by the window each frame.
    pub run_params: Vec<crate::run_params::ParamField>,
    /// The condition of the saved filter the Step section describes, or `None`
    /// where it describes no such step. Set by the window each frame.
    pub filter_condition: Option<FilterCondition>,
    /// What the condition field asked for this frame. Taken by the window.
    condition_edit: Option<ConditionEdit>,
    /// Post-Run output summary for a fresh or up-to-date file-writing sink step
    /// currently inspected in the Step section. Set by the window each frame.
    pub sink_output: Option<SinkOutputSummary>,
    /// Read-only summary of what a trained linear model table holds, when the
    /// inspected table carries the 9-column model layout. Set by the window each frame.
    pub model_summary: Option<crate::model_summary::ModelSummary>,
    /// Local path a reader asked to reveal in Finder from the Step section this
    /// frame. Taken by the window.
    reveal_output_ask: Option<PathBuf>,
    /// Remote URI a reader asked to copy from the Step section this frame.
    /// Taken by the window.
    copy_uri_ask: Option<String>,
    /// What the spine shows while it picks a table for an operation. Set by the
    /// window each frame, and `None` while no operation asks.
    pub spine_pick: Option<SpinePickRows>,
    /// The candidate table whose row was clicked this frame, while the spine
    /// picks. Taken by the window, which holds the pick.
    spine_pick_click: Option<String>,
    /// Whether the spine's last click took the table under the pick's cursor.
    /// The second press of a double click lands on the spine once the pick has
    /// closed, and is ignored rather than opening the taken table's rows.
    pub spine_pick_took_on_click: bool,
    /// **What the canvas returns to** when the graph gives it back — a view of
    /// a node, whose chip draws filled in the node's foot on the graph, or the
    /// dashboard, which has no chip to fill.
    ///
    /// Mirrored onto the document beside [`ProtocolDoc::canvas_holds`] and by
    /// the same statement, because the raster needs it and the raster is built
    /// from this document. `None` on a Protocol that has left no view behind —
    /// one read from a manifest, whose canvas has held the graph since it
    /// opened — where the chips in a node's foot draw as hairlines.
    pub returns_to: Option<crate::window::CanvasHolds>,
    /// **Where the DAG canvas drew each node's view chips in the last frame**,
    /// in screen coordinates.
    ///
    /// Read off the frame rather than re-derived from the layout, for the
    /// reason [`ProtocolDoc::spine_drawn`] is: a test that asked the layout
    /// again would be comparing the arithmetic with itself and would stay green
    /// through a canvas that drew none of it. Cleared per frame by the window.
    pub canvas_chips: Vec<CanvasChipDrawn>,
    /// Where the DAG canvas drew each collapsed plumbing drawer footer strip in
    /// the last frame, in screen coordinates.
    pub canvas_drawers: Vec<CanvasDrawerDrawn>,
    /// Drawn geometry and controls of the Graph canvas filter header on the last frame.
    pub filter_bar_drawn: Option<FilterBarDrawn>,
    /// Drawn geometry and controls of the compact Spine filter toggle/strip on the last frame.
    pub spine_filter_drawn: Option<SpineFilterDrawn>,
    /// Set when click 1 of a pointer gesture toggles a folded tile or drawer
    /// footer on the Graph canvas so the second click of a double-click is
    /// ignored on the rebuilt layout rather than double-acting.
    pub(crate) fold_toggle_consumed_click: bool,
    /// What the Step section draws below the node's facts when the producing
    /// step is an operator step. Written by the window each frame from
    /// [`crate::operation::StepDescriptions`]; `None` for non-operator steps or
    /// when no Protocol folder or runner backs the document.
    pub step_values: Option<StepValuesView>,
    /// The navigator spine's active width, mirrored here by the window before
    /// the pane draws.
    pub spine_width: crate::spine::SpineWidth,
    /// Uncommitted exploratory draft steps (filters, sorts, chart tweaks)
    /// mirrored from the window each frame before the navigator rail draws
    /// (empty when clean or saved).
    pub pending_steps: Vec<crate::spine::PendingSpineStep>,
    /// Steps whose in-memory SQL buffer holds unsaved edits, mirrored each
    /// frame before the navigator rail draws.
    pub dirty_steps: BTreeSet<StepId>,
    /// The step marks drawn in the navigator's [`crate::spine::SpineWidth::Thin`] width on
    /// the last frame, top to bottom. Cleared at the head of each frame.
    pub thin_marks: Vec<ThinMarkDrawn>,
    /// The node cards drawn in the navigator's [`crate::spine::SpineWidth::Graph`] rail DAG
    /// on the last frame, in screen coordinates. Cleared at the head of each
    /// frame.
    pub rail_graph_nodes: Vec<RailGraphNodeDrawn>,
    /// Where the rail DAG drew each collapsed plumbing drawer footer strip in
    /// the last frame, in screen coordinates. Cleared at the head of each frame.
    pub rail_graph_drawers: Vec<CanvasDrawerDrawn>,
    /// Where the rail DAG's image landed on screen in the last frame, when the
    /// navigator was in [`crate::spine::SpineWidth::Graph`] width. Cleared at the head of
    /// each frame.
    pub rail_graph_rect: Option<egui::Rect>,
    /// Drawn rect and summary text of the pending-draft strip beneath the rail
    /// DAG in [`crate::spine::SpineWidth::Graph`] width, when one was drawn.
    /// Cleared at the head of each frame.
    pub graph_pending_strip: Option<(egui::Rect, String)>,
    /// The rail DAG's own raster slot and cached vertical layout, keyed apart
    /// from [`Self::canvas`] under [`RAIL_GRAPH_PANE`].
    rail_graph: RailGraphSlot,
    /// Whether the optional ambient vector field sits behind the Protocol
    /// canvas (off by default). Mirrored from the window before `present()` and
    /// pane drawing.
    pub ambient_field: bool,
    /// Whether reduced motion is active for this frame. Mirrored from the
    /// window before pane drawing; stops both edge-dot and ambient-field motion.
    pub reduce_motion: bool,
    /// Whether the native window has keyboard focus this frame. Mirrored from
    /// the window before pane drawing; motion runs only while focused.
    pub window_focused: bool,
    /// Whether a modal overlay currently covers the window. Mirrored from the
    /// window before pane drawing; pauses canvas motion in place behind the
    /// modal scrim without advancing time or scheduling repaints.
    pub overlay_open: bool,
    /// Whether [`Self::overlay_open`] was already true on the previous frame,
    /// so the opening frame latches its clock before subsequent modal frames
    /// stay frozen at that exact timestamp.
    pub(crate) was_overlay_open: bool,
    /// Last motion timestamp in seconds observed before a modal overlay froze
    /// the canvas.
    pub(crate) last_active_motion_secs: f64,
    /// Optional deterministic motion clock in seconds for tests and captures
    /// (`None` uses egui's frame clock).
    pub motion_time_override: Option<f64>,
    /// Smoothed per-grid-point angles and frozen timestamp for the ambient
    /// vector field layer behind the canvas.
    pub(crate) ambient_state: brightfield_render::asset_scene::motion::AmbientFieldState,
    /// Number of moving flow dots painted on the canvas in the last frame.
    /// Cleared at the top of each frame.
    pub last_flow_dots_drawn: usize,
    /// Number of ambient-field segments painted behind the canvas in the last
    /// frame. Cleared at the top of each frame.
    pub last_ambient_segments_drawn: usize,
    /// Whether the canvas scheduled a follow-up animation repaint on the last
    /// frame. Cleared at the top of each frame.
    pub last_motion_requested_repaint: bool,
    /// Monotonic counter incremented each time `ProtocolDoc::present`
    /// re-encodes the Vello node texture rather than reusing the cached slot.
    pub canvas_present_count: u64,
    /// Protocol tests state (`tests.yaml` list, live run status, and results)
    /// mirrored by the window for the console's Tests pane.
    pub tests: crate::protocol_tests::ProtocolTestsState,
    /// Pending test-run request raised by a button in the Tests pane (`None` =
    /// no ask; `Some(None)` = run all tests; `Some(Some(name))` = run one test).
    tests_run_ask: Option<Option<String>>,
    /// Whether the user asked to open `tests.yaml` in the console's Editor tab.
    edit_tests_ask: bool,
}

/// Which visual mark variant a [`ThinMarkDrawn`] represents in
/// [`crate::spine::SpineWidth::Thin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThinMarkKind {
    /// A recorded or manifest Protocol step mark.
    Step,
    /// A dashed hollow accent mark for an uncommitted exploratory move
    /// (filter, sort, kept summary/step, or chart tweak).
    Pending,
    /// A warning-ink diamond mark for a failed-rows quarantine table (`<table>__failed`).
    Quarantine,
}

/// One step's state mark drawn in the navigator's [`crate::spine::SpineWidth::Thin`] width.
#[derive(Clone, Debug, PartialEq)]
pub struct ThinMarkDrawn {
    /// The step's name (the step row's `label`, or `"pending"` for a pending draft).
    pub step: String,
    /// The display label shown on hover.
    pub shown: String,
    /// The mark passed to [`meridian_egui::step_mark`].
    pub mark: meridian_egui::StepMark,
    /// Which visual mark variant was drawn (`Step`, `Pending`, or `Quarantine`).
    pub kind: ThinMarkKind,
    /// Exact hover tooltip text attached to this mark.
    pub tooltip: String,
    /// Whether this step was marked as focused.
    pub focused: bool,
    /// Where the mark's cell landed on screen.
    pub rect: egui::Rect,
    /// Whether the mark's cell intersected the scroll area's clip rect.
    pub visible: bool,
    /// Whether the mark senses clicks (recorded steps, quarantine marks, and
    /// unrecorded kept steps); hover-only pending draft marks are `false`.
    pub clickable: bool,
}

/// One node drawn in the navigator's [`crate::spine::SpineWidth::Graph`] rail DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct RailGraphNodeDrawn {
    /// The asset id in the graph.
    pub id: AssetId,
    /// The node's display label.
    pub label: String,
    /// Where the scaled node card landed on screen.
    pub rect: egui::Rect,
}

/// Cache key for the navigator rail's DAG texture in [`RAIL_GRAPH_PANE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RailGraphKey {
    generation: u64,
    filter_gen: u64,
    marks_hash: u64,
    metadata_hash: u64,
    picked_step_hash: u64,
    path_hash: u64,
    override_hash: u64,
    dev_width: u32,
    dev_height: u32,
    dark: bool,
}

/// Borrowed inputs for laying out and rendering the navigator's rail DAG.
pub(crate) struct RailGraphInput<'a> {
    pub graph: &'a AssetGraph,
    pub statuses: &'a BTreeMap<StepId, SeamStatus>,
    pub marks: &'a BTreeMap<StepId, meridian_egui::StepMark>,
    pub row_counts: &'a BTreeMap<AssetId, u64>,
    pub cte_measurements: &'a BTreeMap<AssetId, CteMeasurement>,
    pub warning_badges: &'a BTreeMap<AssetId, String>,
    pub picked_step: Option<&'a StepId>,
    pub override_hash: u64,
}

/// Cached layout and presented texture for the navigator's Graph width.
#[derive(Default)]
struct RailGraphSlot {
    key: Option<RailGraphKey>,
    texture: Option<egui::TextureId>,
    /// Cached vertical layout, keyed by `(generation, override_hash)`.
    layout: Option<Box<(u64, u64, Layout)>>,
}

/// Deterministic FNV-1a digest of a step-mark map, so [`CanvasKey`] and
/// [`RailGraphKey`] stay `Copy` and invalidate whenever any step's mark moves.
fn hash_step_marks(marks: &BTreeMap<StepId, meridian_egui::StepMark>) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (step, mark) in marks {
        for &b in step.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let tag: u8 = match mark {
            meridian_egui::StepMark::NotRun => 1,
            meridian_egui::StepMark::Running => 2,
            meridian_egui::StepMark::Ok => 3,
            meridian_egui::StepMark::Failed => 4,
            meridian_egui::StepMark::Stale => 5,
        };
        h ^= u64::from(tag);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Deterministic FNV-1a digest of optional Graph metadata (`row_counts`,
/// `cte_measurements`, and `warning_badges`) so [`CanvasKey`] and
/// [`RailGraphKey`] stay `Copy` and invalidate whenever row counts, CTE
/// schemas/estimates, or warning badges change.
fn hash_graph_metadata(
    row_counts: &BTreeMap<AssetId, u64>,
    cte_measurements: &BTreeMap<AssetId, CteMeasurement>,
    warning_badges: &BTreeMap<AssetId, String>,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    for (id, count) in row_counts {
        mix(id.as_bytes());
        mix(&count.to_le_bytes());
    }
    mix(&[0xfd]);
    for (id, cte) in cte_measurements {
        mix(id.as_bytes());
        mix(&(cte.columns.len() as u64).to_le_bytes());
        for col in &cte.columns {
            mix(col.name.as_bytes());
            mix(col.data_type.as_bytes());
        }
        match cte.estimated_rows {
            Some(est) => {
                mix(&[1]);
                mix(&est.to_le_bytes());
            }
            None => mix(&[0]),
        }
    }
    mix(&[0xfe]);
    for (id, badge) in warning_badges {
        mix(id.as_bytes());
        mix(badge.as_bytes());
    }
    h
}

/// Deterministic FNV-1a digest of an optional picked step id (`0` for `None`,
/// `h | 1` for `Some`) so raster cache keys stay `Copy`.
fn hash_opt_step(step: Option<&StepId>) -> u64 {
    let Some(step) = step else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in step.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h | 1
}

/// Digest of the path a graph is drawn with (`0` without one), so raster cache
/// keys stay `Copy` and a choice made or let go of redraws the graph.
fn hash_path(path: Option<&GraphPath>) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    path.map_or(0, |path| {
        let mut h = std::hash::DefaultHasher::new();
        path.hash(&mut h);
        h.finish()
    })
}

/// Deterministic FNV-1a digest of an [`AssetGraph`]'s nodes and edges, used to
/// key the rail graph cache when an override or model graph stands in for the
/// document's own. Sets the low bit (`h | 1`) so the digest stays non-zero and
/// distinct from the `0` sentinel used for the document's own graph.
pub(crate) fn hash_graph(graph: &AssetGraph) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    for (id, node) in &graph.nodes {
        mix(id.as_bytes());
        mix(node.label.as_bytes());
        mix(&[node.kind as u8]);
        if let Some(stage) = &node.stage {
            mix(stage.display_label().as_bytes());
        } else {
            mix(&[0]);
        }
        if let Some(issue) = &node.issue {
            mix(issue.as_bytes());
        } else {
            mix(&[0]);
        }
        if let Some(count) = node.family_count {
            mix(&count.to_le_bytes());
        } else {
            mix(&[0]);
        }
        if let Some(group_count) = node.tile_group_count {
            mix(&group_count.to_le_bytes());
        } else {
            mix(&[0]);
        }
        for kind in &node.kinds {
            mix(kind.label().as_bytes());
        }
        for step in &node.tile_steps {
            mix(step.as_bytes());
        }
        if let Some(drawer) = &node.plumbing_drawer {
            mix(&[1]);
            mix(drawer.label.as_bytes());
        } else {
            mix(&[0]);
        }
    }
    for edge in &graph.edges {
        mix(edge.from.as_bytes());
        mix(edge.to.as_bytes());
        if let Some(via) = &edge.via {
            mix(via.as_bytes());
        }
    }
    h | 1
}

/// The state of arc's `arc step describe` answer for the Step section's
/// currently inspected operator step.
#[derive(Clone, Debug, PartialEq)]
pub enum StepValuesView {
    /// Waiting on the worker thread running `arc step describe`.
    Pending,
    /// Arc answered with the step's values, reads and writes.
    Ready(crate::operation::StepValues),
    /// Arc refused the describe ask with this sentence.
    Failed(String),
}

/// One **view chip on the graph** as it was drawn — which view of which node,
/// and where a pointer would have to go to hit it.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasChipDrawn {
    /// The node whose foot the chip sits in.
    pub node: AssetId,
    /// Which view a click on it puts on the canvas.
    pub view: NodeView,
    /// Where it was drawn, in screen coordinates — the canvas pane's own
    /// origin plus the layout's rectangle, so a scrolled canvas reports where
    /// the chip actually is rather than where it would be unscrolled.
    pub rect: egui::Rect,
}

/// One **collapsed plumbing drawer footer strip** on the DAG canvas, in screen
/// coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasDrawerDrawn {
    /// The outcome anchor node carrying this collapsed plumbing drawer.
    pub anchor: AssetId,
    /// Where the drawer footer strip landed on screen.
    pub rect: egui::Rect,
}

/// One row of the Protocol pane **as it was drawn** — the content and the
/// geometry, together, off one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SpineRowDrawn {
    /// What the row said at its leading end.
    pub label: String,
    /// What it said at its trailing end — on a spine row, what it produced
    /// (its [`SpineRow::output`]), and empty where it drew no output; empty on
    /// a caption row, which is one string across the row.
    pub kind: String,
    /// How far it was indented.
    pub depth: u8,
    /// The existence marker it drew: an Outline row's. A spine row drawn as a
    /// step row draws [`Self::mark`] in its place and records
    /// [`SpineMarker::None`] here.
    pub marker: SpineMarker,
    /// The state mark a spine row drew on its lane of the gutter. `None` on a
    /// caption, a view and a column, which draw no mark.
    pub mark: Option<meridian_egui::StepMark>,
    /// The duration a step row drew beside its timeline bar. `None` on a
    /// table, on a step its record did not measure, and on a step whose row
    /// gave up its timeline column.
    pub duration: Option<String>,
    /// Where the row's fold control was drawn, on the row of a parameterised
    /// family. A click there folds or unfolds the family.
    pub fold_rect: Option<egui::Rect>,
    /// Where a step row drew its warning flag, after its name: the step lacks
    /// something against the open standard ([`SpineRow::marks`]), and hovering
    /// the row says what and how to fix it. `None` on a row with no marks
    /// (`an_unmarked_hand_written_protocol_draws_no_flag`).
    pub flag: Option<egui::Rect>,
    /// Which band it belongs to.
    pub role: SpineRole,
    /// The whole row.
    pub rect: egui::Rect,
    /// The rect the leading text occupied — where an indent is read off, and
    /// how wide the text was, which is how a caption too long for the rail is
    /// caught rather than cropped quietly by the clip rect.
    pub name_rect: egui::Rect,
    /// The rect the trailing text occupied. `None` on a row with no trailing text, and on a spine row,
    /// whose output the step row places and does not report.
    pub kind_rect: Option<egui::Rect>,
    /// Where the row was marked as the one whose content the canvas holds: on
    /// a spine row, the whole row, which the step row draws focused, in its
    /// selection wash; on the head row, the bar at its leading edge in the
    /// secondary ink. `None` on a row the canvas does not hold, one under the
    /// cursor included: the cursor is not this fact.
    pub on_canvas: Option<egui::Rect>,
    /// Whether this row was drawn under the cursor, where the keys act: the
    /// cursor fill and its bar. Named for the wash it once drew.
    pub washed: bool,
    /// The **graph chip** at the trailing end, on the spine's head row and no
    /// other. `None` everywhere else, and on a head row drawn without one.
    pub chip: Option<GraphChipDrawn>,
    /// Whether the row is a control — a click on it acts, and [`Self::label`]
    /// is its name — rather than a readout. On a spine row it is the rule the
    /// click was answered by; elsewhere, the sense the row was allocated with.
    pub control: bool,
    /// Whether the row was drawn struck through: a step removed and not yet
    /// saved, and what it makes. Only a spine row is struck. The step row
    /// draws its name and the rule through it in the secondary ink, inside the
    /// row, so both fade with a muted row.
    pub struck: bool,
    /// Whether the row was drawn faded: while the spine picks a table for an
    /// operation, a row that is not a table and a table the pick dims.
    pub muted: bool,
    /// Producing or represented step id on a standalone `Step`, `DrawerStep`,
    /// or merged 1:1 `(Step, Asset)` row; `None` on headers, captions, and
    /// unproduced assets.
    pub step: Option<String>,
    /// Clickable target that opens `CanvasHolds::Step` (`StepPane`) for
    /// [`Self::step`]: the whole visible row on a standalone `Step` or
    /// `DrawerStep`, or the leading `StepMark` gutter cell on a merged 1:1
    /// `(Step, Asset)` row so clicking the label still opens Grid while
    /// clicking the mark opens the step editor.
    pub step_rect: Option<egui::Rect>,
    /// Whether the row was dimmed by an active non-destructive Protocol filter.
    pub dimmed: bool,
}

impl SpineRowDrawn {
    /// Whether this drawn row represents `step` (either as a standalone step
    /// row, a drawer step row, or a merged 1:1 `(Step, Asset)` row).
    #[must_use]
    pub fn matches_step(&self, step: &str) -> bool {
        self.step.as_deref() == Some(step)
    }
}

/// The graph chip in the spine's head **as it was drawn**.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphChipDrawn {
    /// The chip's box.
    pub rect: egui::Rect,
    /// Whether it was filled — that is, whether the canvas holds the graph.
    pub filled: bool,
    /// Whether a click on it would move the canvas. False on a Protocol with
    /// no node that has views: the graph is the only thing that canvas can
    /// hold, so there is nowhere for a click to go.
    pub live: bool,
    /// What hovering it says — [`GRAPH_CHIP_HINT`], the value the tooltip was
    /// handed.
    pub hint: &'static str,
}

/// Everything the DAG raster's pixels depend on.
///
/// The generation catches a stage, group, family, drawer, or CTE fold
/// re-layout an (expanded, flow) pair alone would miss; the device size catches
/// a resize or a scale change; and
/// `dark` catches a theme switch, which since this increment changes most of
/// the raster's colours rather than only the page tone behind them — a few
/// solids (the issue badge, its glyph, the status tints) are paints and stay
/// put in both modes. Held as a named struct rather than an anonymous tuple
/// because `differs_only_by_mode` is what a test can hold the mode component
/// to — a bare tuple can lose a
/// field to a refactor and stay compiling and green.
///
/// **Deliberately not shared with the chart view's key of the same name**,
/// though [`CanvasSlot`] itself now is. A composed dashboard is composed once
/// before the window opens and never re-laid-out, so three of these six fields
/// would be constants over there — and a cache-key field nobody ever changes is
/// a cache that silently never invalidates. The same note is on the chart side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasKey {
    flow: Flow,
    generation: u64,
    filter_gen: u64,
    marks_hash: u64,
    metadata_hash: u64,
    picked_step_hash: u64,
    path_hash: u64,
    dev_width: u32,
    dev_height: u32,
    dark: bool,
    /// Whether the node raster omits its opaque canvas backdrop so the optional
    /// ambient field layer can show through behind the nodes. Contains no time
    /// term: animating the ambient field never invalidates the node texture.
    transparent_canvas: bool,
    /// Which of the graph's three drawings the raster holds.
    detail: GraphDetail,
    /// Which view chip draws filled — a raster input like the others, because
    /// leaving the graph for a view and coming back to it changes the fill and
    /// moves no card.
    ///
    /// Carried as the node's position in the displayed graph's id order. A
    /// document swap goes through [`ProtocolDoc::open`], which invalidates the
    /// slot outright, so no position outlives the graph it indexes.
    showing: Option<(usize, NodeView)>,
}

impl CanvasKey {
    /// Whether `self` and `other` differ in the mode component and nothing
    /// else — the shape a theme switch alone produces.
    #[cfg(test)]
    fn differs_only_by_mode(self, other: Self) -> bool {
        self.dark != other.dark
            && Self {
                dark: other.dark,
                ..self
            } == other
    }
}

/// A spine the window hands the Protocol document to draw in the navigator rail in place of the
/// document's own: the Protocol's spine, while the grid holds one of its tables.
#[derive(Clone, Debug)]
pub struct SpineOverride {
    pub spine: Spine,
    pub caption: String,
    /// The table whose rows the canvas holds: its row is the selected one and carries the
    /// on-canvas bar. `None` while the canvas holds a step.
    pub selected_table: Option<String>,
    /// The step the canvas holds: its rows are the selected ones. `None` while the canvas holds
    /// a table's rows.
    pub selected_step: Option<StepId>,
    /// Which row stands for each of the model's tables: the rows that answer a click.
    pub tables: SpineTables,
    /// The overridden Protocol's graph, used when the navigator rail is in
    /// [`crate::spine::SpineWidth::Graph`] width.
    pub graph: AssetGraph,
    /// Seam statuses for [`Self::graph`].
    pub statuses: BTreeMap<StepId, SeamStatus>,
    /// Per-step marks for [`Self::graph`].
    pub marks: BTreeMap<StepId, meridian_egui::StepMark>,
    /// Measured row counts per asset for [`Self::graph`].
    pub row_counts: BTreeMap<AssetId, u64>,
    /// Rolled-up quarantine, warning, and step-failure badges for [`Self::graph`].
    pub warning_badges: BTreeMap<AssetId, String>,
    /// Resting compact fold state for the overridden Protocol (applied when
    /// `Compact` is clicked in the Spine header).
    pub compact_fold: FoldState,
    /// Fully expanded fold state for the overridden Protocol (applied when
    /// `Expand all` is clicked in the Spine header).
    pub expand_all_fold: FoldState,
    /// Fold-independent spine used by [`crate::spine::SpineWidth::Thin`] so
    /// folded stages, groups, families, and drawers keep their step and
    /// quarantine marks visible without mutating resting fold state.
    pub thin_spine: Spine,
    /// Table row mapping for [`Self::thin_spine`].
    pub thin_tables: SpineTables,
}

/// **Which row of a Protocol's spine stands for each table of its model**, the row a click on
/// opens that table's rows from.
///
/// A table's row is the asset row labelled with its name: the silver table the Protocol makes of
/// it, which is what the grid opens. A table with no silver table, one left out of the model,
/// folded into another or a part of a combination, has no rows to open, so no row stands for it,
/// and nor does its raw table's row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpineTables(BTreeMap<AssetId, String>);

impl SpineTables {
    /// The row of each of `tables` on `spine`, for the tables that have one.
    #[must_use]
    pub fn of(spine: &Spine, tables: &[String]) -> Self {
        let mut rows = BTreeMap::new();
        for table in tables {
            let row = spine
                .rows
                .iter()
                .find(|r| r.role == SpineRole::Asset && r.label == *table)
                .and_then(|r| r.id.clone());
            if let Some(id) = row {
                rows.entry(id).or_insert_with(|| table.clone());
            }
        }
        Self(rows)
    }

    /// The table `row` stands for, when it stands for one.
    #[must_use]
    pub fn table(&self, row: &SpineRow) -> Option<&str> {
        if row.role != SpineRole::Asset {
            return None;
        }
        row.id.as_ref().and_then(|id| self.table_for_id(id))
    }

    /// The table recorded for asset id `id`, when present.
    #[must_use]
    pub fn table_for_id(&self, id: &AssetId) -> Option<&str> {
        self.0.get(id).map(String::as_str)
    }

    /// Whether `name` matches one of the clickable tables on this spine (case-insensitively).
    #[must_use]
    pub fn contains_table(&self, name: &str) -> bool {
        self.find_table(name).is_some()
    }

    /// The canonical table name recorded for `name` (case-insensitively), when present.
    #[must_use]
    pub fn find_table(&self, name: &str) -> Option<&str> {
        self.0
            .values()
            .find(|table| table.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }
}

/// **What the spine shows while it picks a table for an operation**
/// ([`crate::spine_pick::SpinePick`]): the table in front reads `in front`,
/// each table the operation can read trails what it has in common with it, the
/// cursor's table and the tables added are drawn selected, and a row that is
/// not a table is named in the muted ink.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpinePickRows {
    /// The table the operation is on.
    pub in_front: String,
    /// Each table the operation can read, with what its row trails: `related`,
    /// `shares <column>`, or nothing.
    pub candidates: Vec<(String, Option<String>)>,
    /// The candidates that share no column's name with the table in front,
    /// for an operation that matches columns by name: drawn in the muted ink.
    pub dimmed: Vec<String>,
    /// The table under the cursor.
    pub cursor: Option<String>,
    /// The tables added to the operation's list, in order.
    pub added: Vec<String>,
}

/// What the row of the table in front trails while the spine picks.
pub const IN_FRONT: &str = "in front";

/// What the row of a table added to an operation's list trails in place of
/// what it has in common with the table in front.
///
/// The word alone, because it is what tells an added row from the row under
/// the cursor, which is drawn selected too, and at the list's width a step row
/// gives up an output longer than a word or two. What the table has in common
/// with the one in front was on its row before it was added.
pub const ADDED: &str = "added";

impl SpinePickRows {
    /// The candidate named `table`, in any case, as the pick spells it.
    fn candidate(&self, table: &str) -> Option<&(String, Option<String>)> {
        self.candidates
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(table))
    }

    /// Dress `row`, which stands for `table`, for the pick.
    fn dress(&self, row: &mut SpineRow, table: &str) {
        row.kind_badge = None;
        if table.eq_ignore_ascii_case(&self.in_front) {
            row.output = Some(IN_FRONT.to_string());
            row.selected = false;
            return;
        }
        let Some((name, trail)) = self.candidate(table) else {
            return;
        };
        let added = self.added.contains(name);
        row.selected = added || self.cursor.as_ref() == Some(name);
        row.output = if added {
            Some(ADDED.to_string())
        } else {
            trail.clone()
        };
    }
}

/// What a click on an overridden spine asked for. The document cannot act on it: the window owns
/// what the canvas holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpineAsk {
    /// Back to the model.
    Model,
    /// The rows of this table.
    Table(String),
    /// This step's SQL beside its output.
    Step(StepId),
}

impl ProtocolDoc {
    /// Take the candidate table whose row was clicked this frame while the
    /// spine picks, if one was.
    pub fn take_spine_pick_click(&mut self) -> Option<String> {
        self.spine_pick_click.take()
    }

    /// Take what a reader asked of the overridden spine this frame, if anything.
    pub fn take_spine_ask(&mut self) -> Option<SpineAsk> {
        self.spine_ask.take()
    }

    /// Ask to edit the saved operator step `step` in place, as **Edit step**
    /// does. Answered by the window after the panes draw.
    pub fn ask_edit_step(&mut self, step: &str) {
        self.edit_step_ask = Some(step.to_string());
    }

    /// Take the saved operator step a reader asked to edit this frame, if any.
    pub fn take_edit_step_ask(&mut self) -> Option<String> {
        self.edit_step_ask.take()
    }

    /// Ask to set the settings of the saved step `step`, as **Step settings**
    /// does. Answered by the window after the panes draw.
    pub fn ask_step_settings(&mut self, step: &str) {
        self.step_settings_ask = Some(step.to_string());
    }

    /// Take the saved step whose settings a reader asked for this frame, if any.
    pub fn take_step_settings_ask(&mut self) -> Option<String> {
        self.step_settings_ask.take()
    }

    /// Take what the condition field asked for this frame, if anything.
    pub fn take_condition_edit(&mut self) -> Option<ConditionEdit> {
        self.condition_edit.take()
    }

    /// Ask to reveal the written local file or folder `path` in the system file
    /// browser, from the Step section's **Reveal in Finder** button.
    pub fn ask_reveal_output(&mut self, path: &std::path::Path) {
        self.reveal_output_ask = Some(path.to_path_buf());
    }

    /// Take the local output path a reader asked to reveal this frame, if any.
    pub fn take_reveal_output_ask(&mut self) -> Option<PathBuf> {
        self.reveal_output_ask.take()
    }

    /// Ask to copy the remote URI `uri` to the clipboard, from the Step
    /// section's **Copy URI** button.
    pub fn ask_copy_uri(&mut self, uri: &str) {
        self.copy_uri_ask = Some(uri.to_string());
    }

    /// Take the remote URI a reader asked to copy this frame, if any.
    pub fn take_copy_uri_ask(&mut self) -> Option<String> {
        self.copy_uri_ask.take()
    }

    /// Ask to run `arc test` for this Protocol (`None` for all tests, or `Some(name)`
    /// for one test), from the console's Tests pane.
    pub fn ask_run_tests(&mut self, only: Option<String>) {
        self.tests_run_ask = Some(only);
    }

    /// Take any pending `arc test` request raised by the Tests pane this frame.
    pub fn take_run_tests_ask(&mut self) -> Option<Option<String>> {
        self.tests_run_ask.take()
    }

    /// Ask to open this Protocol's `tests.yaml` file in the console's Editor tab.
    pub fn ask_edit_tests(&mut self) {
        self.edit_tests_ask = true;
    }

    /// Take any pending request to open `tests.yaml` in the Editor tab this frame.
    pub fn take_edit_tests_ask(&mut self) -> bool {
        std::mem::take(&mut self.edit_tests_ask)
    }

    /// A document over `model`, rastering through `host`.
    #[must_use]
    pub fn new(model: ProtocolModel, host: EguiCanvasHost) -> Self {
        Self {
            model,
            canvas: CanvasSlot::new(host),
            viewport: None,
            canvas_holds: crate::window::CanvasHolds::Graph,
            spine_drawn: Vec::new(),
            list_menu: None,
            compact_chip: None,
            expand_all_chip: None,
            spine_body: None,
            canvas_pick: None,
            step_pick: None,
            asset_jump_ask: None,
            loss_ask: None,
            loss_offer: LossOffer::default(),
            graph_pick: false,
            new_chart_offer: None,
            new_chart_chip: None,
            new_chart_pick: false,
            places: Vec::new(),
            places_drawn: Vec::new(),
            place_ask: None,
            bare_chart: None,
            spine_override: None,
            spine_ask: None,
            edit_step_refusal: None,
            editable_sinks: std::collections::BTreeSet::new(),
            holds_manifest: false,
            edit_step_ask: None,
            step_settings: None,
            step_settings_ask: None,
            run_params: Vec::new(),
            filter_condition: None,
            condition_edit: None,
            sink_output: None,
            model_summary: None,
            reveal_output_ask: None,
            copy_uri_ask: None,
            spine_pick: None,
            spine_pick_click: None,
            spine_pick_took_on_click: false,
            returns_to: None,
            canvas_chips: Vec::new(),
            canvas_drawers: Vec::new(),
            filter_bar_drawn: None,
            spine_filter_drawn: None,
            fold_toggle_consumed_click: false,
            step_values: None,
            spine_width: crate::spine::SpineWidth::List,
            pending_steps: Vec::new(),
            dirty_steps: BTreeSet::new(),
            thin_marks: Vec::new(),
            rail_graph_nodes: Vec::new(),
            rail_graph_drawers: Vec::new(),
            rail_graph_rect: None,
            graph_pending_strip: None,
            rail_graph: RailGraphSlot::default(),
            ambient_field: false,
            reduce_motion: false,
            window_focused: true,
            overlay_open: false,
            was_overlay_open: false,
            last_active_motion_secs: 0.0,
            motion_time_override: None,
            ambient_state: brightfield_render::asset_scene::motion::AmbientFieldState::default(),
            last_flow_dots_drawn: 0,
            last_ambient_segments_drawn: 0,
            last_motion_requested_repaint: false,
            canvas_present_count: 0,
            tests: crate::protocol_tests::ProtocolTestsState::default(),
            tests_run_ask: None,
            edit_tests_ask: false,
        }
    }

    /// A document with no device behind it — the [`CanvasSlot`] holds no host.
    #[must_use]
    pub fn headless(model: ProtocolModel) -> Self {
        brightfield_render::screen_lock::require_unlocked("ProtocolDoc::headless");
        Self {
            model,
            canvas: CanvasSlot::headless(),
            viewport: None,
            canvas_holds: crate::window::CanvasHolds::Graph,
            spine_drawn: Vec::new(),
            list_menu: None,
            compact_chip: None,
            expand_all_chip: None,
            spine_body: None,
            canvas_pick: None,
            step_pick: None,
            asset_jump_ask: None,
            loss_ask: None,
            loss_offer: LossOffer::default(),
            graph_pick: false,
            new_chart_offer: None,
            new_chart_chip: None,
            new_chart_pick: false,
            places: Vec::new(),
            places_drawn: Vec::new(),
            place_ask: None,
            bare_chart: None,
            spine_override: None,
            spine_ask: None,
            edit_step_refusal: None,
            editable_sinks: std::collections::BTreeSet::new(),
            holds_manifest: false,
            edit_step_ask: None,
            step_settings: None,
            step_settings_ask: None,
            run_params: Vec::new(),
            filter_condition: None,
            condition_edit: None,
            sink_output: None,
            model_summary: None,
            reveal_output_ask: None,
            copy_uri_ask: None,
            spine_pick: None,
            spine_pick_click: None,
            spine_pick_took_on_click: false,
            returns_to: None,
            canvas_chips: Vec::new(),
            canvas_drawers: Vec::new(),
            filter_bar_drawn: None,
            spine_filter_drawn: None,
            fold_toggle_consumed_click: false,
            step_values: None,
            spine_width: crate::spine::SpineWidth::List,
            pending_steps: Vec::new(),
            dirty_steps: BTreeSet::new(),
            thin_marks: Vec::new(),
            rail_graph_nodes: Vec::new(),
            rail_graph_drawers: Vec::new(),
            rail_graph_rect: None,
            graph_pending_strip: None,
            rail_graph: RailGraphSlot::default(),
            ambient_field: false,
            reduce_motion: false,
            window_focused: true,
            overlay_open: false,
            was_overlay_open: false,
            last_active_motion_secs: 0.0,
            motion_time_override: None,
            ambient_state: brightfield_render::asset_scene::motion::AmbientFieldState::default(),
            last_flow_dots_drawn: 0,
            last_ambient_segments_drawn: 0,
            last_motion_requested_repaint: false,
            canvas_present_count: 0,
            tests: crate::protocol_tests::ProtocolTestsState::default(),
            tests_run_ask: None,
            edit_tests_ask: false,
        }
    }

    /// An empty document: no assets, no seams, no steps, no device.
    ///
    /// The value [`protocol_registry`]'s audit runs against.
    #[must_use]
    pub fn empty() -> Self {
        Self::headless(ProtocolModel::new(ProtocolInputs::empty(), Flow::Vertical))
    }

    /// Take the view a reader clicked in the rail this frame, if one was
    /// clicked.
    ///
    /// The other half of [`ProtocolDoc::canvas_holds`]: the pane reports the
    /// gesture and the window decides what the canvas holds, so what is on the
    /// canvas has one writer. Mirrors [`ProtocolModel::take_column_pick`],
    /// which is the same shape for the inspector's column.
    pub fn take_canvas_pick(&mut self) -> Option<crate::window::CanvasHolds> {
        self.canvas_pick.take()
    }

    /// Take the step clicked in the spine this frame, if one was clicked.
    pub fn take_step_pick(&mut self) -> Option<StepId> {
        self.step_pick.take()
    }

    /// Take what was asked of the Step section's account of what a step lost.
    pub(crate) fn take_loss_ask(&mut self) -> Option<LossAsk> {
        self.loss_ask.take()
    }

    /// Record an asset pill clicked in the Step Inspector for the window to jump to.
    pub fn ask_asset_jump(&mut self, id: &AssetId) {
        self.asset_jump_ask = Some(id.clone());
    }

    /// Take the asset pill clicked in the Step Inspector this frame, if any.
    pub fn take_asset_jump_ask(&mut self) -> Option<AssetId> {
        self.asset_jump_ask.take()
    }

    /// Take what a reader asked of an open place this frame: a click on its
    /// row, or on its close control.
    pub fn take_place_ask(&mut self) -> Option<PlaceAsk> {
        self.place_ask.take()
    }

    /// Record what a reader asked of an open place drawn outside this pane:
    /// the model's, which the window draws beside the model pane.
    pub(crate) fn ask_place(&mut self, ask: PlaceAsk) {
        self.place_ask = Some(ask);
    }

    /// Take the graph chip's click, if the spine's head was clicked this frame.
    ///
    /// [`ProtocolDoc::take_canvas_pick`]'s twin, and separate from it because
    /// the two gestures say different things: a row names a thing to go to,
    /// and the chip toggles the canvas between the graph and whatever it left.
    /// Folding them into one would make the chip a pick of the graph, and the
    /// way back from the graph is not a pick of anything.
    pub fn take_graph_pick(&mut self) -> bool {
        std::mem::take(&mut self.graph_pick)
    }

    /// Take the New chart chip's click, if the spine's head chip was clicked
    /// this frame.
    pub fn take_new_chart_pick(&mut self) -> bool {
        std::mem::take(&mut self.new_chart_pick)
    }

    /// Replace the graph with a freshly built one, keeping the reading axis
    /// the user chose and resetting fold/filter state to defaults for the new
    /// Protocol.
    pub fn open(&mut self, inputs: ProtocolInputs) {
        self.model = ProtocolModel::new(inputs, self.model.flow());
        self.forget_what_was_drawn();
    }

    /// Reload `inputs` after a run or save: when `inputs` belongs to the same
    /// Protocol folder on disk as the currently open model, preserve the user's
    /// [`FoldState`], [`FilterState`] and [`FIT_GRAPH`] (and when `auto_expand_failures` is
    /// true, auto-expand any collapsed folds enclosing failed steps). The
    /// filter search keeps the keyboard too, or the letters typed next would
    /// be the graph's keys
    /// (`a_run_that_lands_leaves_the_keyboard_in_the_graphs_search` in
    /// `tests/remove_step.rs`). When `inputs` belongs to a different folder
    /// (or has no folder), reset these to defaults as [`Self::open`]
    /// does.
    pub fn open_for_reload(&mut self, mut inputs: ProtocolInputs, auto_expand_failures: bool) {
        let old_dir = self.model.protocol_dir().map(std::path::Path::to_path_buf);
        let new_dir = inputs
            .manifest_dir
            .as_deref()
            .or_else(|| inputs.source.as_ref().map(|s| s.dir.as_path()))
            .map(std::path::Path::to_path_buf);
        let same_dir = old_dir.is_some() && old_dir == new_dir;
        let old_stages: BTreeSet<String> = if same_dir {
            self.model
                .folded
                .bands
                .iter()
                .map(|b| b.id.clone())
                .collect()
        } else {
            BTreeSet::new()
        };
        let old_groups: BTreeSet<String> = if same_dir {
            self.model
                .folded
                .bands
                .iter()
                .flat_map(|b| b.groups.iter().map(|g| g.id.clone()))
                .collect()
        } else {
            BTreeSet::new()
        };
        let saved_fold = same_dir.then(|| self.model.fold_state.clone());
        let saved_filter = same_dir.then(|| self.model.filter.clone());
        let saved_spine_filter_open = same_dir && self.model.spine_filter_open;
        let saved_search_focused = same_dir && self.model.filter_search_focused;
        let saved_fit = same_dir && self.model.fit_graph;
        let prev_run_id = same_dir
            .then(|| self.model.adopted_run_id().map(str::to_owned))
            .flatten();
        let prev_edited = if prev_run_id.is_some() {
            self.model.edited_steps()
        } else {
            Vec::new()
        };
        if prev_run_id.is_some()
            && inputs.run.as_ref().map(|r| r.run_id.as_str()) == prev_run_id.as_deref()
        {
            // Carry forward in-memory edit markers that `mark_stale_edits` does
            // not re-derive from disk SQL (saved operator steps whose adopted
            // record has no `sql_text`, and reloads of a run's record alone).
            // Applied before
            // `ProtocolModel::new` so `overtake_up_to_date` updates the Steps
            // sheet as well as the Spine and Inspector.
            let recomputes_sql = inputs.source.is_some() || inputs.reading.is_some();
            for step in prev_edited {
                let recorded = inputs.steps.get(&step).is_some_and(|view| {
                    run_state_recorded(Some(view.state), view.skip_reason_kind())
                        != brightfield_workbench::RunState::NeverRun
                        && (!recomputes_sql || view.sql_text.is_none())
                });
                if recorded {
                    inputs.edits.mark_edited(step, &inputs.graph_full);
                }
            }
        }
        self.model = ProtocolModel::new(inputs, self.model.flow());
        self.model.fit_graph = saved_fit;
        if let Some(mut fold_state) = saved_fold {
            // Preserve the user's fold choices for bands that already existed,
            // while inheriting fresh default open state for newly introduced
            // stage/group bands (such as adding an `Acquire` or `Publish`
            // operator step to a `Shape`-only Protocol).
            for id in &self.model.fold_state.open_stages {
                if !old_stages.contains(id) {
                    fold_state.open_stages.insert(id.clone());
                }
            }
            for id in &self.model.fold_state.open_groups {
                if !old_groups.contains(id) {
                    fold_state.open_groups.insert(id.clone());
                }
            }
            self.model.fold_state = fold_state;
            if let Some(filter) = saved_filter {
                self.model.filter = filter;
            }
            self.model.spine_filter_open = saved_spine_filter_open;
            self.model.filter_search_focused = saved_search_focused;
            self.model.rebuild_folded();
        }
        if auto_expand_failures {
            self.model.apply_run_failure_auto_expand();
        }
        self.forget_what_was_drawn();
    }

    /// Drop what was drawn of, or asked about, the graph just replaced
    /// (`a_closed_protocols_condition_is_not_kept` in
    /// `tests/filter_condition_edit.rs`).
    fn forget_what_was_drawn(&mut self) {
        self.canvas.invalidate();
        self.invalidate_rail_graph();
        self.filter_bar_drawn = None;
        self.spine_filter_drawn = None;
        self.fold_toggle_consumed_click = false;
        self.canvas_drawers.clear();
        self.rail_graph_drawers.clear();
        self.step_values = None;
        self.filter_condition = None;
        self.condition_edit = None;
        self.sink_output = None;
        self.model_summary = None;
        self.reveal_output_ask = None;
        self.copy_uri_ask = None;
        self.ambient_state.reset();
        self.was_overlay_open = false;
        self.last_active_motion_secs = 0.0;
        self.last_flow_dots_drawn = 0;
        self.last_ambient_segments_drawn = 0;
        self.last_motion_requested_repaint = false;
    }

    /// Drop the rail DAG's cached key, texture id and vertical layout — called
    /// on document swaps and when leaving [`crate::spine::SpineWidth::Graph`]
    /// width so the slot is re-presented cleanly if revisited.
    pub fn invalidate_rail_graph(&mut self) {
        self.rail_graph.key = None;
        self.rail_graph.texture = None;
        self.rail_graph.layout = None;
    }

    /// The texture id last presented into the rail DAG's [`RAIL_GRAPH_PANE`]
    /// slot, if a GPU host backs this document and Graph width has presented.
    #[must_use]
    pub fn rail_graph_texture(&self) -> Option<egui::TextureId> {
        self.rail_graph.texture
    }

    /// Lay out and (when backed by a GPU host) present the rail DAG into
    /// [`RAIL_GRAPH_PANE`], fitted to `avail_w` logical points.
    ///
    /// Returns the presented texture id (when GPU-backed), the logical display
    /// size, the uniform scale factor applied to layout coordinates, and a
    /// clone of the layout for hit-testing and node-rect reporting.
    pub(crate) fn present_rail_graph_over(
        &mut self,
        input: &RailGraphInput<'_>,
        ppp: f32,
        mode: Mode,
        avail_w: f32,
    ) -> (Option<egui::TextureId>, egui::Vec2, f32, Layout) {
        let generation = self.model.layout_gen();
        let filter_gen = self.model.filter_gen();
        let layout_key = (generation, input.override_hash);
        let layout = match self.rail_graph.layout.as_deref() {
            Some((g, oh, l)) if (*g, *oh) == layout_key => l.clone(),
            _ => {
                let cfg = LayoutConfig {
                    margin: f64::from(spacing::SPACE_5),
                    flow: Flow::Vertical,
                    view_chips: BTreeMap::new(),
                    ..LayoutConfig::default()
                };
                let laid = brightfield_protocol::layout(input.graph, &cfg);
                self.rail_graph.layout =
                    Some(Box::new((generation, input.override_hash, laid.clone())));
                laid
            }
        };
        let lw = (layout.width as f32).max(1.0);
        let lh = (layout.height as f32).max(1.0);
        let scale = if avail_w > 0.0 {
            (avail_w / lw).min(1.0)
        } else {
            1.0
        };
        let disp = egui::vec2((lw * scale).max(1.0), (lh * scale).max(1.0));
        let dev = PixelSize {
            width: (disp.x * ppp).round().max(1.0) as u32,
            height: (disp.y * ppp).round().max(1.0) as u32,
        };
        let marks_hash = hash_step_marks(input.marks);
        let picked_step_hash = hash_opt_step(input.picked_step);
        let metadata_hash = hash_graph_metadata(
            input.row_counts,
            input.cte_measurements,
            input.warning_badges,
        );
        // The rail is a way to move about, where each click selects, so it does
        // not fade round the choice. An override's graph is not this Protocol's,
        // so its steps are not looked up here.
        let path = (input.override_hash == 0).then(|| self.model.resting_path());
        let key = RailGraphKey {
            generation,
            filter_gen,
            marks_hash,
            metadata_hash,
            picked_step_hash,
            path_hash: hash_path(path.as_ref()),
            override_hash: input.override_hash,
            dev_width: dev.width,
            dev_height: dev.height,
            dark: mode.is_dark(),
        };
        if self.rail_graph.key == Some(key) && self.rail_graph.texture.is_some() {
            return (self.rail_graph.texture, disp, scale, layout);
        }
        let Some(host) = self.canvas.host_mut() else {
            return (None, disp, scale, layout);
        };
        let base = Color::from_token(semantic(mode.is_dark()).surfaces.raised);
        let scene = {
            let mut s = vello::Scene::new();
            let graph_marks = brightfield_render::asset_scene::GraphMarks {
                status: input.statuses,
                marks: input.marks,
                showing: None,
                picked_step: input.picked_step,
                filter_matches: (input.override_hash == 0 && self.model.filter_matches.active)
                    .then_some(&self.model.filter_matches),
                row_counts: Some(input.row_counts),
                cte_measurements: Some(input.cte_measurements),
                warning_badges: Some(input.warning_badges),
                path: path.as_ref(),
            };
            brightfield_render::asset_scene::render_asset_graph_with_marks(
                &mut s,
                &layout,
                input.graph,
                &graph_marks,
                mode.is_dark(),
            );
            let mut scaled = vello::Scene::new();
            scaled.append(&s, Some(kurbo::Affine::scale(f64::from(scale * ppp))));
            scaled
        };
        let id = host.present_keyed(RAIL_GRAPH_PANE, &scene, dev, base);
        self.rail_graph.key = Some(key);
        self.rail_graph.texture = Some(id);
        (Some(id), disp, scale, layout)
    }

    /// Draw the rail DAG inside `ui` over `input` (either the document's own or
    /// an override), painting the texture, focus ring, and returning any
    /// clicked hit (node card, collapsed plumbing drawer footer strip, or view
    /// chip).
    pub(crate) fn draw_rail_graph_over(
        &mut self,
        ui: &mut egui::Ui,
        input: &RailGraphInput<'_>,
        focused_node: Option<&AssetId>,
        mode: Mode,
    ) -> Option<CanvasHit> {
        let ppp = ui.ctx().pixels_per_point();
        let avail_w = ui.available_width();
        let (texture, disp, scale, layout) =
            self.present_rail_graph_over(input, ppp, mode, avail_w);
        let mut hit = None;
        let mut double_clicked = false;
        let mut nodes: Vec<RailGraphNodeDrawn> = Vec::new();
        let mut drawers: Vec<CanvasDrawerDrawn> = Vec::new();
        let mut drawn_rect = None;
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (rect, resp) = ui.allocate_exact_size(disp, egui::Sense::click_and_drag());
                drawn_rect = Some(rect);
                if let Some(texture) = texture {
                    egui::Image::new((texture, rect.size()))
                        .tint(egui::Color32::WHITE)
                        .paint_at(ui, rect);
                }
                for (id, nr) in &layout.positions {
                    if let Some(node) = input.graph.nodes.get(id) {
                        let r = egui::Rect::from_min_size(
                            rect.min + egui::vec2(nr.x as f32 * scale, nr.y as f32 * scale),
                            egui::vec2(nr.width as f32 * scale, nr.height as f32 * scale),
                        );
                        nodes.push(RailGraphNodeDrawn {
                            id: id.clone(),
                            label: node.label.clone(),
                            rect: r,
                        });
                        if focused_node == Some(id) {
                            meridian_egui::widgets::focus_ring(
                                ui,
                                r,
                                meridian_design::radius::CONTROL,
                            );
                        }
                    }
                }
                for (anchor, dr) in &layout.drawer_rects {
                    let r = egui::Rect::from_min_size(
                        rect.min + egui::vec2(dr.x as f32 * scale, dr.y as f32 * scale),
                        egui::vec2(dr.width as f32 * scale, dr.height as f32 * scale),
                    );
                    drawers.push(CanvasDrawerDrawn {
                        anchor: anchor.clone(),
                        rect: r,
                    });
                }
                let mut clicked_rail = false;
                if resp.double_clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let lx = f64::from((p.x - rect.min.x) / scale);
                        let ly = f64::from((p.y - rect.min.y) / scale);
                        hit = hit_test(&layout, GraphDetail::Cards, lx, ly);
                        double_clicked = true;
                        clicked_rail = true;
                    }
                } else if resp.clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let lx = f64::from((p.x - rect.min.x) / scale);
                        let ly = f64::from((p.y - rect.min.y) / scale);
                        hit = hit_test(&layout, GraphDetail::Cards, lx, ly);
                        clicked_rail = true;
                    }
                }
                if clicked_rail && double_clicked && self.fold_toggle_consumed_click {
                    // Click 1 already toggled a folded tile or drawer footer and
                    // rebuilt the layout; ignore click 2 so it cannot toggle
                    // twice or act on a newly revealed node.
                    self.fold_toggle_consumed_click = false;
                    hit = None;
                } else if clicked_rail && !double_clicked {
                    self.fold_toggle_consumed_click = false;
                }
            });
        let is_fold_hit = match &hit {
            Some(CanvasHit::Drawer(_)) => true,
            Some(CanvasHit::Node(id)) => matches!(
                input.graph.nodes.get(id).map(|n| n.kind),
                Some(AssetKind::StageTile | AssetKind::GroupTile | AssetKind::Family)
            ),
            _ => false,
        };
        if is_fold_hit {
            self.fold_toggle_consumed_click = !double_clicked;
        }
        self.rail_graph_rect = drawn_rect;
        self.rail_graph_nodes = nodes;
        self.rail_graph_drawers = drawers;
        hit
    }

    /// Which step row index in `spine.rows` is focused in
    /// [`crate::spine::SpineWidth::Thin`] width for this document's own spine.
    fn focused_thin_step(&self, spine: &Spine) -> Option<usize> {
        let mut current_step: Option<usize> = None;
        for (idx, row) in spine.rows.iter().enumerate() {
            if row.has_thin_quarantine() {
                if let Some((_, q_asset, ..)) = &row.quarantine_step {
                    if self.canvas_holds.node() == Some(q_asset)
                        || self.model.selected() == Some(q_asset)
                    {
                        return Some(idx);
                    }
                }
            }
            if row.is_thin_step() {
                current_step = Some(idx);
                if row.selected || self.canvas_holds.shows(row) {
                    return Some(idx);
                }
            } else if row.selected || self.canvas_holds.shows(row) {
                if matches!(row.role, SpineRole::StageHeader | SpineRole::GroupHeader) {
                    if let Some(first_inside) = spine
                        .rows
                        .iter()
                        .enumerate()
                        .skip(idx + 1)
                        .find_map(|(j, r)| {
                            (r.is_thin_step() || r.has_thin_quarantine()).then_some(j)
                        })
                    {
                        return Some(first_inside);
                    }
                }
                if let Some(step_idx) = current_step {
                    return Some(step_idx);
                }
            }
        }
        let find_step = |step: &str| {
            spine.rows.iter().position(|r| {
                r.is_thin_step() && r.step.as_deref().unwrap_or(r.label.as_str()) == step
            })
        };
        if let Some(step) = self.model.picked_step() {
            if let Some(idx) = find_step(step) {
                return Some(idx);
            }
        }
        let graph = self.model.full_graph();
        let step_of = |id: &AssetId, allow_source: bool| -> Option<usize> {
            let node = graph.nodes.get(id)?;
            if !allow_source && node.kind == AssetKind::Source {
                return None;
            }
            node.step.as_deref().and_then(find_step)
        };
        if let Some(sel) = self.model.selected() {
            if let Some(idx) = step_of(sel, false) {
                return Some(idx);
            }
        }
        if let Some(canvas) = self.canvas_holds.node() {
            if let Some(idx) = step_of(canvas, false) {
                return Some(idx);
            }
        }
        if let Some(sel) = self.model.selected() {
            if let Some(idx) = step_of(sel, true) {
                return Some(idx);
            }
            if let Some(idx) = graph
                .edges
                .iter()
                .filter(|e| e.from == *sel)
                .filter_map(|e| e.via.as_deref())
                .find_map(find_step)
            {
                return Some(idx);
            }
        }
        None
    }

    /// Whether this document's spine has at least one step row (or a pending
    /// draft step) for the thin column of marks to draw.
    #[must_use]
    pub fn has_thin_steps(&self) -> bool {
        if let Some(o) = &self.spine_override {
            return o
                .thin_spine
                .rows
                .iter()
                .any(|r| r.is_thin_step() || r.has_thin_quarantine());
        }
        !self.pending_steps.is_empty()
            || self
                .model
                .spine_for_thin()
                .rows
                .iter()
                .any(|r| r.is_thin_step() || r.has_thin_quarantine())
    }

    /// Draw the thin column of step marks in `ui` (dock branch: either the
    /// document's own fold-independent thin spine or an active model override).
    /// Returns `true` when a click changed state and asks for a repaint.
    pub(crate) fn draw_thin_spine(&mut self, ui: &mut egui::Ui, mode: Mode) -> bool {
        let overridden = self.spine_override.clone();
        let (spine, focused_step) = match &overridden {
            Some(o) => {
                let focused = match (&o.selected_step, &o.selected_table) {
                    (Some(step), _) => o
                        .thin_spine
                        .rows
                        .iter()
                        .position(|r| r.is_thin_step() && r.step_id() == Some(step.as_str())),
                    (None, Some(table)) => {
                        preceding_step_for_table(&o.thin_spine, &o.thin_tables, table)
                    }
                    (None, None) => None,
                };
                (o.thin_spine.clone(), focused)
            }
            None => {
                let spine = self.model.spine_for_thin();
                let focused = self.focused_thin_step(&spine);
                (spine, focused)
            }
        };
        let pending: &[crate::spine::PendingSpineStep] = if overridden.is_none() {
            &self.pending_steps
        } else {
            &[]
        };
        let (marks, clicked_idx) = spine_thin_ui(ui, &spine, focused_step, pending, mode);
        self.thin_marks = marks;
        self.spine_drawn.clear();
        self.list_menu = None;
        self.compact_chip = None;
        self.expand_all_chip = None;
        self.new_chart_chip = None;
        self.spine_filter_drawn = None;
        self.places_drawn.clear();
        let Some(idx) = clicked_idx else {
            return false;
        };
        let Some(row) = spine.rows.get(idx) else {
            return false;
        };
        if let Some(o) = &overridden {
            if row.role == SpineRole::Model {
                self.spine_ask = Some(SpineAsk::Model);
                return true;
            }
            // A mark opens its step's table, and a step that makes none opens
            // itself, as on a Protocol's own spine.
            let ask = match step_target_table(&spine, idx, &o.thin_tables) {
                Some(table) => {
                    (Some(&table) != o.selected_table.as_ref()).then_some(SpineAsk::Table(table))
                }
                None => row
                    .step_id()
                    .filter(|step| Some(*step) != o.selected_step.as_deref())
                    .map(|step| SpineAsk::Step(step.to_string())),
            };
            if ask.is_none() {
                return false;
            }
            self.spine_ask = ask;
            return true;
        }
        if let Some((_, q_asset, ..)) = &row.quarantine_step {
            let asset_id = q_asset.clone();
            if self.model.has_views() {
                self.canvas_pick = Some(crate::window::CanvasHolds::View {
                    node: asset_id.clone(),
                    view: NodeView::Grid,
                });
            }
            self.model.select_id(asset_id);
            return true;
        }
        let graph = self.model.full_graph();
        if let Some(asset_id) = step_target_asset(&spine, idx, graph) {
            let is_tabular = graph
                .nodes
                .get(&asset_id)
                .is_some_and(|n| n.kind.is_tabular());
            let is_report = self.model.is_report_node(&asset_id);
            let page = self
                .model
                .row_pages()
                .into_iter()
                .find(|(d, _)| *d == asset_id);
            if let Some((node, table)) = page {
                self.canvas_pick = Some(crate::window::CanvasHolds::Dashboard { node, table });
                self.model.select_id(asset_id);
            } else if is_report {
                self.canvas_pick = Some(crate::window::CanvasHolds::Report {
                    node: asset_id.clone(),
                });
                self.model.select_id(asset_id);
            } else if is_tabular && self.model.has_views() {
                self.canvas_pick = Some(crate::window::CanvasHolds::View {
                    node: asset_id.clone(),
                    view: NodeView::Grid,
                });
                self.model.select_id(asset_id);
            } else {
                self.model.select_id(asset_id);
            }
            return true;
        }
        if matches!(row.role, SpineRole::Step | SpineRole::DrawerStep) {
            self.step_pick = Some(row.label.clone());
            return true;
        }
        false
    }

    /// How large the canvas draws the graph, `1.0` being full size.
    ///
    /// Under [`FIT_GRAPH`] it is the largest scale that puts the whole graph
    /// inside the box the pane was last given, capped at full size.
    #[must_use]
    pub fn graph_scale(&self) -> f32 {
        let Some(pane) = self.viewport.filter(|_| self.model.fits_graph()) else {
            return 1.0;
        };
        let l = self.model.layout();
        // A point short of the pane, so rounding never brings a scroll bar in.
        let across = (pane.width() - 1.0) / (l.width as f32).max(1.0);
        let down = (pane.height() - 1.0) / (l.height as f32).max(1.0);
        across.min(down).clamp(0.01, 1.0)
    }

    /// The identity of the raster this document would present right now.
    fn canvas_key(
        &self,
        ppp: f32,
        mode: Mode,
        marks_hash: u64,
        metadata_hash: u64,
    ) -> (CanvasKey, PixelSize) {
        let (_, flow) = self.model.layout_key();
        let l = self.model.layout();
        let scale = self.graph_scale();
        let dev = PixelSize {
            width: ((l.width as f32) * scale * ppp).round().max(1.0) as u32,
            height: ((l.height as f32) * scale * ppp).round().max(1.0) as u32,
        };
        let picked_step_hash = hash_opt_step(self.model.picked_step());
        (
            CanvasKey {
                flow,
                generation: self.model.layout_gen(),
                filter_gen: self.model.filter_gen(),
                marks_hash,
                metadata_hash,
                picked_step_hash,
                path_hash: hash_path(Some(&self.model.graph_path())),
                dev_width: dev.width,
                dev_height: dev.height,
                dark: mode.is_dark(),
                transparent_canvas: self.ambient_field,
                detail: GraphDetail::for_scale(scale),
                showing: match &self.returns_to {
                    Some(crate::window::CanvasHolds::View { node, view }) => self
                        .model
                        .folded
                        .graph
                        .nodes
                        .keys()
                        .position(|id| id == node)
                        .map(|at| (at, *view)),
                    _ => None,
                },
            },
            dev,
        )
    }

    #[cfg(test)]
    fn canvas_key_now(&self, ppp: f32, mode: Mode) -> (CanvasKey, PixelSize) {
        let marks_hash = hash_step_marks(&self.model.step_marks());
        let row_counts = self.model.graph_row_counts();
        let warning_badges = self.model.graph_warning_badges();
        let metadata_hash =
            hash_graph_metadata(&row_counts, self.model.cte_measurements(), &warning_badges);
        self.canvas_key(ppp, mode, marks_hash, metadata_hash)
    }

    /// Declare which panes the frame laid out, so the host can free the canvas
    /// slot of any pane that has gone. See [`crate::window::MeridianApp`]'s
    /// sweep, which is the only caller and which explains what it hands in.
    pub(crate) fn sweep(&mut self, visible: &BTreeSet<PaneKey>) {
        if let Some(host) = self.canvas.host_mut() {
            host.end_frame(visible);
        }
    }

    /// Re-raster the DAG through the host only when [`CanvasKey`] changed, and
    /// hand the canvas pane the texture to paint.
    pub(crate) fn present(&mut self, ppp: f32, mode: Mode) {
        let marks = self.model.step_marks();
        let row_counts = self.model.graph_row_counts();
        let warning_badges = self.model.graph_warning_badges();
        let marks_hash = hash_step_marks(&marks);
        let metadata_hash =
            hash_graph_metadata(&row_counts, self.model.cte_measurements(), &warning_badges);
        let (key, dev) = self.canvas_key(ppp, mode, marks_hash, metadata_hash);
        if self.canvas.presented(&key) {
            return;
        }
        let scale = self.graph_scale();
        let Some(host) = self.canvas.host_mut() else {
            return;
        };
        let (background, base) = if self.ambient_field {
            (
                brightfield_render::asset_scene::CanvasBackground::Transparent,
                Color::TRANSPARENT,
            )
        } else {
            (
                brightfield_render::asset_scene::CanvasBackground::Opaque,
                Color::from_token(semantic(mode.is_dark()).surfaces.raised),
            )
        };
        // Build the scene under an immutable borrow, then present (mutable host).
        let path = self.model.graph_path();
        let scene = {
            let mut s = vello::Scene::new();
            let showing = match &self.returns_to {
                Some(crate::window::CanvasHolds::View { node, view }) => Some((node, view.label())),
                _ => None,
            };
            let graph_marks = brightfield_render::asset_scene::GraphMarks {
                status: &self.model.statuses,
                marks: &marks,
                showing,
                picked_step: self.model.picked_step(),
                filter_matches: self
                    .model
                    .filter_matches
                    .active
                    .then_some(&self.model.filter_matches),
                row_counts: Some(&row_counts),
                cte_measurements: Some(self.model.cte_measurements()),
                warning_badges: Some(&warning_badges),
                path: Some(&path),
            };
            let hulls = self.model.stage_hulls();
            brightfield_render::asset_scene::detail::render_asset_graph_at_scale_with_background(
                &mut s,
                &brightfield_render::asset_scene::detail::ScaledGraphRender {
                    layout: self.model.layout(),
                    graph: self.model.displayed_graph(),
                    marks: &graph_marks,
                    hulls: &hulls,
                    scale,
                    dark: mode.is_dark(),
                    background,
                },
            );
            let mut scaled = vello::Scene::new();
            scaled.append(&s, Some(kurbo::Affine::scale(f64::from(ppp))));
            scaled
        };
        let id = host.present_keyed(CANVAS_PANE, &scene, dev, base);
        self.canvas_present_count = self.canvas_present_count.saturating_add(1);
        self.canvas.record(key, id);
    }
}

// ---------------------------------------------------------------------------
// The registry: the one declaration of this view's shape.
// ---------------------------------------------------------------------------

/// The DAG canvas — the view's centre pane.
pub const CANVAS: ItemId = ItemId::new("protocol-canvas");
/// The topological outline rail.
pub const OUTLINE: ItemId = ItemId::new("protocol-outline");
/// The selection inspector rail.
pub const INSPECTOR: ItemId = ItemId::new("protocol-inspector");
/// The flat run-ordered steps sheet, a tab beside the canvas.
pub const STEPS: ItemId = ItemId::new("protocol-steps");
/// The last run's log — the first pane of the ledger rail.
pub const LOG: ItemId = ItemId::new("protocol-log");
/// The last run's quality output, per step.
pub const QUALITY: ItemId = ItemId::new("protocol-quality");
/// The Protocol's tests (`tests.yaml` and `arc test` results).
pub const TESTS: ItemId = ItemId::new("protocol-tests");

/// Add this view's item ids to the process's layout vocabulary.
///
/// Called at boot from [`crate::window::MeridianApp`], which is its only
/// caller, and before any layout file could be read. Idempotent, so a test
/// binary that builds two windows neither falls over nor grows the vocabulary.
/// That the window publishes *this* document's ids even when it opened on the
/// other one is asserted through the window rather than here, because the
/// property is about the window's boot and not about this function.
///
/// The ids come from [`protocol_registry`] and nowhere else. A hand-written
/// `static [ItemId; 4]` used to stand here: a second declaration of this
/// document's panes that a fifth pane could be added to the registry
/// without.
pub fn publish_item_ids() {
    protocol_registry().publish_ids();
}

/// The canvas pane's address — the key its Vello texture slot is filed under.
const CANVAS_PANE: PaneKey = PaneKey::new(CANVAS);

/// The rail graph's address — a second slot on `ProtocolDoc`'s canvas host,
/// keyed apart from `CANVAS_PANE` so the rail DAG and the main canvas hold
/// separate textures (`the_graph_width_draws_the_dag_in_the_rail`).
pub const RAIL_GRAPH_PANE: PaneKey = PaneKey::new(ItemId::new("protocol-rail-graph"));

/// The outline rail's share of the window. Declared once and read twice: the
/// registry lays the dock out with it, and
/// [`protocol_window_size`](crate::window::protocol_window_size) sizes the
/// window from it. The pair of pixel constants this replaces said 260px and
/// 300px while the tiles said 24% and 22%, and the two had drifted.
pub(crate) const OUTLINE_SHARE: f32 = 0.24;
/// The inspector rail's share of the window.
pub(crate) const INSPECTOR_SHARE: f32 = 0.22;

/// Every icon here is a *name*, resolved to paint at draw time. The Meridian
/// icon set has not landed in this workspace, so the chrome reserves each
/// glyph's box without painting into it.
const ICON_CANVAS: Icon = Icon("asset-graph");
const ICON_OUTLINE: Icon = Icon("list-tree");
const ICON_INSPECTOR: Icon = Icon("info-panel");
const ICON_STEPS: Icon = Icon("list-ordered");
const ICON_LOG: Icon = Icon("log");
const ICON_QUALITY: Icon = Icon("gauge");
const ICON_TESTS: Icon = Icon("flask");

/// The protocol document's registry: this view's panes, where each sits, and
/// the verb that shows and hides it.
///
/// This is the **only** declaration of this document's panes. The window's
/// default arrangement ([`window_tree`](brightfield_workbench::window_tree)),
/// the live item map ([`ItemRegistry::instantiate`]) and the published id
/// vocabulary ([`ItemRegistry::publish_ids`], via [`publish_item_ids`]) are
/// derived from this list, so a pane cannot be added to one and forgotten in
/// another.
#[must_use]
pub fn protocol_registry() -> ItemRegistry<ProtocolDoc> {
    ItemRegistry::new(vec![
        ItemSpec {
            id: OUTLINE,
            slot: Slot::Rail {
                side: DockSide::Left,
                share: OUTLINE_SHARE,
            },
            toggle: Some(Verb::new("toggle-outline-rail")),
            make: || Box::new(OutlinePane),
        },
        ItemSpec {
            id: CANVAS,
            slot: Slot::Centre,
            toggle: None,
            make: || Box::new(CanvasPane),
        },
        ItemSpec {
            id: STEPS,
            slot: Slot::CentreTab,
            toggle: Some(Verb::new("open-steps-sheet")),
            make: || Box::new(StepsPane),
        },
        ItemSpec {
            id: LOG,
            slot: Slot::CentreTab,
            toggle: Some(Verb::new("open-run-log")),
            make: || Box::new(LogPane),
        },
        ItemSpec {
            id: QUALITY,
            slot: Slot::CentreTab,
            toggle: Some(Verb::new("open-run-quality")),
            make: || Box::new(QualityPane),
        },
        ItemSpec {
            id: TESTS,
            slot: Slot::CentreTab,
            toggle: Some(Verb::new("open-protocol-tests")),
            make: || Box::new(TestsPane),
        },
        ItemSpec {
            id: INSPECTOR,
            slot: Slot::Rail {
                side: DockSide::Right,
                share: INSPECTOR_SHARE,
            },
            toggle: Some(Verb::new("toggle-inspector-rail")),
            make: || Box::new(InspectorPane),
        },
    ])
}

// ---------------------------------------------------------------------------
// Shared pane helpers.
// ---------------------------------------------------------------------------

/// The one UI type size. Chrome has no headings — see
/// [`brightfield_workbench::chrome`].
pub(crate) fn ui_font() -> egui::FontId {
    egui::FontId::proportional(meridian_design::typography::UI_SIZE)
}

/// The same size in the Meridian mono face, for a value the reader compares
/// character by character: an address.
///
/// It has to be a [`egui::FontId`] rather than `RichText::monospace`, and that
/// is the whole reason this exists. `RichText::font` sets *size and family*
/// together, while `RichText::monospace` only sets the text style — so
/// `.font(ui_font()).monospace()` resolves the style first and then overwrites
/// its family with `ui_font`'s proportional one. The `.monospace()` is inert
/// and the value silently renders proportional. Three call sites in this file
/// were written that way and lost their mono face without a compiler word.
///
/// `FontFamily::Monospace` is the family [`crate::design::install_fonts`] maps
/// to the design system's [`MONO_FAMILY`](meridian_design::typography::MONO_FAMILY),
/// so this reaches the token layer's face rather than egui's fallback.
pub(crate) fn mono_font() -> egui::FontId {
    egui::FontId::monospace(meridian_design::typography::UI_SIZE)
}

// A convenience the shot/live binaries share: build the host on a device.
/// Build an [`EguiCanvasHost`] on a device + queue with its own Vello renderer
/// and egui-wgpu renderer registration (the shot's offscreen path; the live
/// window reuses eframe's shared renderer instead).
#[must_use]
pub fn host_on_device(
    device: vello::wgpu::Device,
    queue: vello::wgpu::Queue,
    egui_renderer: crate::canvas::SharedEguiRenderer,
) -> EguiCanvasHost {
    let vello = brightfield_render::vello_renderer::VelloRenderer::from_shared(
        device.clone(),
        queue.clone(),
    );
    EguiCanvasHost::new(device, queue, vello, egui_renderer)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const EDGAR: &str = "../../examples/protocol/edgar_gleif/arcform.yaml";

    pub(super) fn model() -> ProtocolModel {
        let inputs = load_protocol_offline(EDGAR).expect("load edgar_gleif");
        ProtocolModel::new(inputs, Flow::Vertical)
    }

    /// The nodes of `model`'s graph its path leaves out.
    fn off_path(model: &ProtocolModel) -> Vec<AssetId> {
        let path = model.graph_path();
        let nodes = model.displayed_graph().nodes.keys();
        nodes
            .filter(|id| path.leaves_out_node(id))
            .cloned()
            .collect()
    }

    /// The window opens on a selection the reader did not make, so the graph
    /// stands in full ink until they choose, and `Escape` lets go of the choice and not of what
    /// is selected.
    #[test]
    fn only_a_choice_fades_what_is_off_its_path() {
        let mut model = model();
        model.expand_all_folds();
        assert!(
            model.pick.is_some(),
            "the graph opens with nothing selected"
        );
        assert_eq!(off_path(&model), Vec::<AssetId>::new());

        let selected = model.selection_site().expect("a node is selected");
        model.select_id(selected.clone());
        let off = off_path(&model);
        assert!(!off.is_empty(), "choosing {selected} faded nothing");
        assert!(!off.contains(&selected));

        assert!(model.escape_step(), "Escape had a choice to let go of");
        assert_eq!(off_path(&model), Vec::<AssetId>::new());
        assert_eq!(model.selection_site(), Some(selected));
        assert!(!model.escape_step(), "a second Escape is not kept");
    }

    /// A selection put back in code stands as it did: chosen if the reader
    /// chose it, and in full ink if they had let go of it.
    #[test]
    fn a_selection_put_back_is_a_choice_only_if_it_was_one() {
        let mut model = model();
        model.expand_all_folds();
        let selected = model.selection_site().expect("a node is selected");
        for chosen in [false, true] {
            model.select_id(selected.clone());
            model.keep_choice(chosen);
            let held = model.held_pick();
            let step = model.graph_full.edges.iter().find_map(|e| e.via.clone());
            model.select_step(step.expect("a step with an edge"));
            model.restore_pick(held);
            assert_eq!(model.selection_site(), Some(selected.clone()));
            assert_eq!(off_path(&model).is_empty(), !chosen);
        }
    }

    /// The window selects the table a step makes when it has kept, saved or
    /// opened that step, and the graph stands in full ink over it.
    #[test]
    fn a_selection_the_window_makes_is_no_choice() {
        let mut model = model();
        model.expand_all_folds();
        let node = model
            .displayed_graph()
            .nodes
            .values()
            .find(|n| n.kind == AssetKind::Table && n.step.is_some())
            .cloned()
            .expect("a table a step makes");
        let (label, step) = (node.label, node.step.expect("its step"));
        let selections: [&dyn Fn(&mut ProtocolModel); 2] =
            [&|m| m.select_step_table(&label), &|m| {
                m.select_step_output(&step)
            }];
        for select in selections {
            model.select_id(node.id.clone());
            assert!(model.has_choice());
            select(&mut model);
            assert!(model.selected().is_some());
            assert_eq!(off_path(&model), Vec::<AssetId>::new());
        }
    }

    /// Opening a tile selects its first member, which the reader did not
    /// choose, so the graph stands in full ink. Folding a chosen node away
    /// keeps the choice.
    #[test]
    fn opening_a_tile_lets_go_of_the_choice_and_folding_a_node_keeps_it() {
        let mut model = model();
        let tile = model
            .displayed_graph()
            .nodes
            .values()
            .find(|n| n.kind == AssetKind::StageTile)
            .map(|n| n.id.clone())
            .expect("a folded stage");
        model.select_id(tile.clone());
        assert!(model.has_choice());
        model.toggle_stage_fold(&tile);
        assert!(!model.displayed_graph().nodes.contains_key(&tile));
        assert!(model.selection_site().is_some());
        assert_eq!(off_path(&model), Vec::<AssetId>::new());

        let member = model.selection_site().expect("a member is selected");
        model.select_id(member);
        model.toggle_stage_fold(&tile);
        assert_eq!(model.selection_site(), Some(tile));
        assert!(model.has_choice(), "folding the chosen node let go of it");
    }

    #[test]
    fn choosing_a_step_draws_the_path_through_it() {
        let mut model = model();
        model.expand_all_folds();
        let step = model.graph_full.edges.iter().find_map(|e| e.via.clone());
        let step = step.expect("a step with an edge");
        model.select_step(step.clone());
        let graph = model.displayed_graph();
        assert_eq!(
            model.graph_path(),
            GraphPath::default().through_step(graph, &step)
        );
        assert_ne!(model.graph_path(), GraphPath::default());
    }

    /// The title counts what the graph draws, and says a chart or a dashboard
    /// before a table.
    #[test]
    fn the_graphs_title_goes_from_what_it_reads_to_what_it_is_for() {
        let graph = |nodes: &[(&str, AssetKind, Option<&str>)], edges: &[(&str, &str)]| {
            let mut model = model();
            let some = model.graph_full.nodes.values().next().expect("a node");
            let some = some.clone();
            model.graph_full.nodes = nodes
                .iter()
                .map(|(id, kind, step)| {
                    let node = brightfield_protocol::graph::AssetNode {
                        id: (*id).to_string(),
                        kind: *kind,
                        step: step.map(str::to_string),
                        ..some.clone()
                    };
                    ((*id).to_string(), node)
                })
                .collect();
            model.graph_full.edges = edges
                .iter()
                .map(|(from, to)| brightfield_protocol::graph::Edge {
                    from: (*from).to_string(),
                    to: (*to).to_string(),
                    via: None,
                    shield: false,
                })
                .collect();
            model.graph_title()
        };
        use AssetKind::{Chart, Dashboard, Dataset, File, Source, Table};
        let a = ("a.csv", File, None);
        let b = ("b.csv", File, None);
        let t = ("t", Table, Some("load"));
        let reads = [("a.csv", "t"), ("b.csv", "t")];
        assert_eq!(graph(&[a, b, t], &reads), "From two files to one table");
        let c = ("c", Chart, None);
        assert_eq!(graph(&[a, b, t, c], &reads), "From two files to one chart");
        let d = ("d", Dashboard, None);
        assert_eq!(
            graph(&[a, b, t, c, d], &reads),
            "From two files to one dashboard"
        );
        let web = ("https://data.example.org", Source, None);
        let out = ("out.parquet", Dataset, Some("export"));
        assert_eq!(
            graph(&[a, web, t, out], &[("a.csv", "t")]),
            "From two sources to two results"
        );
        assert_eq!(graph(&[t], &[]), "One table");
        assert_eq!(graph(&[], &[]), "Protocol");
    }

    /// A theme switch invalidates the cached DAG raster, and does so through
    /// the key rather than by luck.
    ///
    /// The raster is presented once and re-presented from the slot on every
    /// later frame, so a key blind to the mode leaves a light-ink DAG on the
    /// screen after a switch to dark — the same bug, one frame later. The
    /// assertion is deliberately two-sided: the two keys differ, and they
    /// differ in the mode component *only*, so it cannot be satisfied by a key
    /// that happens to churn for an unrelated reason.
    #[test]
    fn a_theme_switch_changes_the_canvas_key_and_nothing_else() {
        let doc = ProtocolDoc::headless(model());
        let (light, light_dev) = doc.canvas_key_now(2.0, Mode::Light);
        let (dark, dark_dev) = doc.canvas_key_now(2.0, Mode::Dark);
        assert_ne!(light, dark, "a theme switch left the raster key unchanged");
        assert!(
            light.differs_only_by_mode(dark),
            "the two keys differ by more than the mode: {light:?} vs {dark:?}"
        );
        assert_eq!(
            light_dev, dark_dev,
            "the mode does not change the raster size"
        );
        // The other components still bite — a key that only ever varied by mode
        // would pass the assertions above and cache a stale layout instead.
        let (finer, _) = doc.canvas_key_now(3.0, Mode::Light);
        assert_ne!(light, finer, "a scale change must re-raster too");
    }

    /// Leaving the graph for a different view and coming back changes the
    /// raster key, because [`CanvasKey::showing`] is what tells the cache a
    /// re-raster is owed — the document's other fields don't affect the key.
    ///
    /// The same two-sided shape as
    /// `a_theme_switch_changes_the_canvas_key_and_nothing_else`, aimed at
    /// `showing` instead of the mode, and over three returns rather than two:
    /// the dashboard, which fills no chip, and the grids of two different
    /// nodes, which fill the same view's chip on two different cards. A key
    /// that carried the view and not the node would answer the same for the
    /// last two, and the cache would go on presenting the first node's chip
    /// filled after a reader had come back on the second's.
    #[test]
    fn returning_to_the_graph_on_a_different_view_changes_the_canvas_key() {
        let mut doc = ProtocolDoc::headless(model());
        let mut ids = doc.model.displayed_graph().nodes.keys().cloned();
        let first = ids.next().expect("the crosswalk has nodes");
        let second = ids.next().expect("the crosswalk has two nodes");

        doc.returns_to = Some(crate::window::CanvasHolds::Dashboard {
            node: first.clone(),
            table: first.clone(),
        });
        let (dashboard_showing, _) = doc.canvas_key_now(2.0, Mode::Light);

        doc.returns_to = Some(crate::window::CanvasHolds::View {
            node: first,
            view: NodeView::Grid,
        });
        let (first_grid, _) = doc.canvas_key_now(2.0, Mode::Light);

        doc.returns_to = Some(crate::window::CanvasHolds::View {
            node: second,
            view: NodeView::Grid,
        });
        let (second_grid, _) = doc.canvas_key_now(2.0, Mode::Light);

        assert_ne!(
            dashboard_showing, first_grid,
            "the raster key does not change when the canvas comes back on a \
             grid rather than on the dashboard, so the cache would go on \
             serving the raster built with no chip filled"
        );
        assert_ne!(
            first_grid, second_grid,
            "the raster key does not change when the grid the canvas comes \
             back on is another node's, so the cache would go on serving the \
             raster built with the first node's chip filled"
        );
    }

    #[test]
    fn canvas_key_tracks_selector_match_set() {
        let mut doc = ProtocolDoc::headless(model());
        let (unfiltered, _) = doc.canvas_key_now(2.0, Mode::Light);

        doc.model.set_filter_query("+resolved.parquet".to_string());
        let (upstream, _) = doc.canvas_key_now(2.0, Mode::Light);
        assert_ne!(
            unfiltered, upstream,
            "raster cache key must advance on the first selector narrowing"
        );

        doc.model.set_filter_query("op:splink".to_string());
        let (op_only, _) = doc.canvas_key_now(2.0, Mode::Light);
        assert_ne!(
            upstream, op_only,
            "raster cache key must advance when switching to an operator selector"
        );

        doc.model
            .set_filter_query("op:finetype_validate".to_string());
        let (shield_only, _) = doc.canvas_key_now(2.0, Mode::Light);
        assert_ne!(
            op_only, shield_only,
            "raster cache key must advance when switching to a shield operator selector"
        );

        doc.model.clear_filters();
        let (cleared, _) = doc.canvas_key_now(2.0, Mode::Light);
        assert_ne!(
            shield_only, cleared,
            "raster cache key must advance when clearing active selectors"
        );
    }

    /// The offline pipeline builds the full graph and folds large Protocols at
    /// rest into stage tiles; expanding Acquire exposes the parameterised
    /// ncen family tile.
    #[test]
    fn pipeline_builds_resting_folded_and_full() {
        let inputs = load_protocol_offline(EDGAR).expect("load");
        let resting = inputs.resting_folded_graph();
        let stage_tiles = resting
            .graph
            .nodes
            .values()
            .filter(|n| n.kind == AssetKind::StageTile)
            .count();
        assert_eq!(
            stage_tiles, 2,
            "edgar_gleif folds Acquire and Shape at rest"
        );
        assert!(
            inputs.graph_full.nodes.len() > resting.graph.nodes.len(),
            "the full graph has more nodes than the resting folded graph"
        );
        assert!(!inputs.sheet_rows.is_empty(), "the steps sheet has rows");
    }

    #[test]
    fn hash_graph_changes_when_nodeless_drawer_toggles() {
        use brightfield_protocol::stage::{PlumbingDrawer, PlumbingKind, ResolvedStage};

        let mut nodes = BTreeMap::new();
        let sink_id = "file.p.build/out.parquet".to_string();
        nodes.insert(
            sink_id.clone(),
            brightfield_protocol::graph::AssetNode {
                id: sink_id.clone(),
                kind: AssetKind::Dataset,
                label: "out.parquet".to_string(),
                step: Some("export_out".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Publish),
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: Some(PlumbingDrawer {
                    anchor: sink_id.clone(),
                    kind: PlumbingKind::PublishGate,
                    label: "1 publish gate".to_string(),
                    steps: vec!["validate_out".to_string()],
                    hidden_nodes: Vec::new(),
                    kinds: Vec::new(),
                }),
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        let closed = AssetGraph {
            protocol: "p".to_string(),
            nodes: nodes.clone(),
            seams: BTreeMap::new(),
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let mut open = closed.clone();
        open.nodes.get_mut(&sink_id).expect("sink").plumbing_drawer = None;

        assert_ne!(
            hash_graph(&closed),
            hash_graph(&open),
            "hash_graph must change when a nodeless publish drawer toggles open vs closed"
        );
    }

    #[test]
    fn mark_steps_edited_and_open_for_reload_keep_steps_sheet_and_through_arc_edits_in_sync() {
        let dir = tempfile::tempdir().expect("tempdir");
        let csv = dir.path().join("orders.csv");
        std::fs::write(&csv, "id\n1\n").expect("orders.csv");
        let contract = r#"{
  "contract_version": "b5/1",
  "run": {
    "run_id": "run-sync-1",
    "attempt_id": "run-sync-1",
    "protocol": { "name": "sync_proto" },
    "started_at": "2026-12-26T00:00:00Z",
    "finished_at": "2026-12-26T00:00:01Z",
    "outcome": "success"
  },
  "steps": [
    {
      "name": "build_orders",
      "kind": "sql",
      "sql": {
        "model_path": "models/build_orders.sql",
        "sql_text": "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;",
        "statements": []
      },
      "status": { "state": "skipped", "skip_reason": "hash_clean" }
    },
    {
      "name": "export_stata",
      "kind": "op",
      "op_ref": { "name": "stata_write", "version_resolved": "1.0.0" },
      "status": { "state": "skipped", "skip_reason": "hash_clean" }
    }
  ],
  "assets": [
    {
      "id": "table:orders",
      "kind": "table",
      "name": "orders",
      "produced_by": "build_orders",
      "consumed_by": ["export_stata"]
    },
    {
      "id": "file:exports/orders.dta",
      "kind": "file",
      "name": "exports/orders.dta",
      "path": "exports/orders.dta",
      "produced_by": "export_stata",
      "consumed_by": []
    }
  ]
}"#;
        let base_source = crate::data_file::open(&csv.to_string_lossy())
            .expect("orders.csv opens")
            .protocol;
        let load = |through_arc: Option<bool>| {
            let mut inputs = load_contract_str(contract.as_bytes()).expect("contract loads");
            inputs.manifest_dir = Some(dir.path().to_path_buf());
            if let Some(flag) = through_arc {
                let mut src = base_source.clone();
                src.through_arc = flag;
                inputs.source = Some(src);
            }
            inputs
        };
        let row_status = |doc: &ProtocolDoc, name: &str| {
            doc.model
                .sheet()
                .rows()
                .iter()
                .find(|r| r.name == name)
                .map(|r| r.status)
        };

        // 1. `mark_steps_edited` immediately updates StepsSheet from UP_TO_DATE to "skipped".
        let mut doc = ProtocolDoc::headless(ProtocolModel::new(load(Some(true)), Flow::Vertical));
        assert_eq!(
            row_status(&doc, "export_stata"),
            Some(brightfield_protocol::sheet::UP_TO_DATE)
        );
        doc.model
            .mark_steps_edited(&["build_orders".to_string(), "export_stata".to_string()]);
        assert_eq!(row_status(&doc, "build_orders"), Some("skipped"));
        assert_eq!(row_status(&doc, "export_stata"), Some("skipped"));

        // 2. Reload from a run's record alone preserves SQL + operator edits and updates StepsSheet.
        doc.open_for_reload(load(None), false);
        assert_eq!(
            doc.model.step_run_state("build_orders"),
            brightfield_workbench::RunState::StaleOwnEdit
        );
        assert_eq!(
            doc.model.step_run_state("export_stata"),
            brightfield_workbench::RunState::StaleOwnEdit
        );
        assert_eq!(row_status(&doc, "build_orders"), Some("skipped"));
        assert_eq!(row_status(&doc, "export_stata"), Some("skipped"));

        // 3. Reload with a table held, through arc's reading or not, drops SQL edits
        //    (deferring to `mark_stale_edits`) while keeping operator edits and StepsSheet sync.
        for through_arc in [true, false] {
            doc.model.mark_steps_edited(&["build_orders".to_string()]);
            doc.open_for_reload(load(Some(through_arc)), false);
            assert_eq!(
                doc.model.step_run_state("build_orders"),
                brightfield_workbench::RunState::Fresh
            );
            assert_eq!(
                doc.model.step_run_state("export_stata"),
                brightfield_workbench::RunState::StaleOwnEdit
            );
            assert_eq!(
                row_status(&doc, "build_orders"),
                Some(brightfield_protocol::sheet::UP_TO_DATE)
            );
            assert_eq!(row_status(&doc, "export_stata"), Some("skipped"));
        }
    }
}

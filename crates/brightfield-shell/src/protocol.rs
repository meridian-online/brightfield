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
//!   `j`/`k` siblings, `za` fold, `Enter`/`Esc` drill, `S` steps, `y` yank.
//! - **`za` re-lays-out the raster.** Folding the parameterised family under the
//!   cursor swaps the displayed graph (collapsed tile ⇄ expanded members),
//!   invalidates the raster cache, and re-presents through [`EguiCanvasHost`] —
//!   the family *visibly* collapses/expands in the canvas.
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
//! What is still this file's own is the panel's key-hint bar, drawn under
//! whichever window hosts this view. The breadcrumb it used
//! to sit opposite is gone from here: the window has one top bar now, shared
//! with the chart view, and this view's crumbs are content in it. Neither is a
//! `Subject` — they describe the *view*, not a pane, and no pane can be held
//! to them.
//!
//! The pure interaction model ([`ProtocolModel`]) is GPU-free and unit-tested;
//! [`ProtocolDoc`] adds the canvas host the panes share, and
//! [`crate::window::MeridianApp`] wires the document to the dock.

mod canvas_pane;
mod console_panes;
mod inspector_pane;
mod load;
mod nav;
mod outline_pane;
mod queries;
mod run_state;
mod spine;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use brightfield_protocol::contract_graph::{AssetMeta, RunView, SeamStatus, StepView};
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, StepId};
use brightfield_protocol::layout::{Flow, Layout, LayoutConfig};
use brightfield_protocol::marks::StepMark;
use brightfield_protocol::{ProtocolNav, StepsSheet};

use brightfield_render::canvas_host::{Color, PixelSize};

use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::registry::{DockSide, Slot};
use brightfield_workbench::{Icon, ItemId, ItemRegistry, ItemSpec, PaneKey, Verb};
use meridian_design::{semantic, spacing};

use crate::canvas::{CanvasSlot, EguiCanvasHost};
use crate::column_header::RugDrawn;
use crate::design::Mode;
use crate::one_step::{ColumnFacts, OneStepProtocol};
use crate::shelf::{ColumnList, ListReport};

pub(crate) use canvas_pane::graph_grammar_line;
pub use inspector_pane::{
    ASKING_STEP_VALUES, CHECKS_LABEL, EDIT_STEP, MEASURES_LABEL, REASON_LABEL,
};
pub use load::{
    column_row_id, load_contract_str, load_protocol_offline, load_protocol_str,
    load_protocol_through_arc, load_protocol_through_arc_with_typed, offline_optin, outcome_word,
    run_less_manifest_refusal, ProtocolInputs, NOT_RECORDED, NOT_RUN, OFFLINE_VAR,
};
pub(crate) use load::{embedded_sources, load_manifest};
pub use nav::{
    put_column_channel, OPEN_SOURCES_BROWSER, ORGANISE_JOINS, PICK_STEP, PUT_COLUMN_VERBS,
    REMOVE_STEP,
};
pub(crate) use outline_pane::{caption_font, spine_list_ui, step_target_table};
pub use outline_pane::{
    places_ui, spine_state_mark, spine_thin_ui, PlaceAsk, PlaceDrawn, PlaceTab, SpineCurveDrawn,
    SpineListDrawn, SpineListStyle, GRAPH_CHIP_HINT, PLACES_MAX_SHARE, SHELF_LIST_FALLBACK_FLOOR,
    SHELF_LIST_MIN_HEIGHT, SPINE_GUTTER_MAX, SPINE_LANE,
};
pub use queries::readers_in;
pub(crate) use queries::{has_chart_reading_in, tables_read_by_in};
pub(crate) use run_state::human_bytes;
pub use run_state::{
    check_message, format_step_line, run_state_recorded, EditOverlay, Problem, NO_MESSAGE,
    NO_PROBLEMS, NO_RECORD, NO_RECORD_HEADING,
};
pub(crate) use spine::{caption, model_step_row, with_dirty_steps, with_pending_steps};
pub use spine::{
    ModelJoins, NodeView, PreviewedColumn, Spine, SpineMarker, SpineRole, SpineRow, MODEL_STEP,
    UNJOINED_HEADING,
};

use canvas_pane::{hit_test, CanvasHit, CanvasPane};
use console_panes::{LogPane, QualityPane, StepsPane};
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

/// The Protocol panel's pure state: the graphs, the nav/sheet cores, the
/// selection, and the view toggles. No GPU, no egui rendering — just the model
/// the panes render and the key grammar drives.
pub struct ProtocolModel {
    /// Protocol name (breadcrumb).
    pub protocol: String,
    graph_collapsed: AssetGraph,
    graph_full: AssetGraph,
    graph_exploded: AssetGraph,
    graph_contracted: AssetGraph,
    statuses: BTreeMap<StepId, SeamStatus>,
    assets: BTreeMap<AssetId, AssetMeta>,
    steps: BTreeMap<StepId, StepView>,
    run: Option<RunView>,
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
    /// Nav over the collapsed graph (stable ids across a fold).
    nav: ProtocolNav,
    sheet: StepsSheet,
    /// The Family tile ids in the collapsed graph — a fold on any expands.
    family_ids: Vec<AssetId>,
    pick: Option<Pick>,
    /// The step whose part `Enter` drilled `scope_graph` to, if any.
    step_drill: Option<StepId>,
    flow: Flow,
    show_sheet: bool,
    /// Whether the canvas shows the full (unfolded) graph.
    display_expanded: bool,
    /// The families the spine lists unfolded, by their tiles' ids: see
    /// [`ProtocolModel::toggle_spine_fold`]. Apart from the canvas's fold, so
    /// opening a family in the list leaves the picture as it was.
    spine_expanded: BTreeSet<AssetId>,
    /// Whether the canvas draws each SQL step's CTEs as nodes of their own.
    ///
    /// **One flag over the whole canvas, not one per step.** The alternative —
    /// a set of exploded step ids — is a strictly larger interface, and on the
    /// only surface this is being judged against it is unfalsifiable: the
    /// crosswalk has exactly one SQL step that declares CTEs, so global and
    /// per-step render the same pixels. If a protocol with two such steps ever
    /// wants them opened independently, this becomes a `BTreeSet<StepId>` and
    /// two methods change — [`ProtocolModel::displayed_graph`] and
    /// [`ProtocolModel::toggle_fold`].
    cte_expanded: bool,
    /// Whether the canvas draws each run of single hand-offs as the one asset it
    /// ends at.
    ///
    /// Held to the same rule as [`ProtocolModel::cte_expanded`] and for the same
    /// reason: true **only** while `graph_contracted` is the graph
    /// [`ProtocolModel::displayed_graph`] returns. The two folds are mutually
    /// exclusive — `graph_contracted` is built over the collapsed canvas, not
    /// over the exploded one, so there is no picture in which both are open —
    /// and opening either closes the other rather than stacking a flag behind
    /// it. A combined graph is the larger increment this deliberately is not, for
    /// the reason spelled out on `cte_expanded`: on the crosswalk it would buy a
    /// state nothing reaches, because no chain touches the one CTE-bearing step.
    chain_contracted: bool,
    /// The drill scope: when a node is drilled into (`Enter`), the canvas shows
    /// this induced local slice instead of the whole graph; `Esc` pops it.
    scope_graph: Option<AssetGraph>,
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
    /// The current laid-out graph (matches `flow` + `display_expanded` + scope).
    layout: Layout,
    layout_key: (bool, Flow),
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
    /// puts it there, and a spine row selected by any gesture (a click, the
    /// jump, `h j k l`, a drill or a fold) takes it off. The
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
    /// Outline draws it under the spine.
    column_list: Option<ColumnList>,
    /// What a click on a row of that list decided, drained by the window with
    /// what the list's keys decided.
    list_reports: Vec<ListReport>,
    /// Bumps on every re-layout — the raster cache invalidates on a scope/drill
    /// change too, not just an expand/flow flip.
    layout_gen: u64,
    /// Bumps whenever a keyboard move changes the selection — the cue for the
    /// canvas to keep the freshly-selected node in frame (see `request_frame`).
    frame_gen: u64,
    key_table: BTreeMap<String, &'static str>,
    /// The verbs a key performed since the window last took them
    /// ([`Self::take_keys_answered`]).
    keys_answered: Vec<&'static str>,
}

impl ProtocolModel {
    /// Build the model over `inputs` with the initial `flow`.
    #[must_use]
    pub fn new(inputs: ProtocolInputs, flow: Flow) -> Self {
        let nav = ProtocolNav::new(&inputs.graph_collapsed);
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
        let layout = Self::boot_layout(&inputs, flow);
        let mut sheet_rows = inputs.sheet_rows;
        overtake_up_to_date(&mut sheet_rows, &inputs.edits);
        let sheet = StepsSheet::from_rows(sheet_rows);
        let fixed_steps = fixed_steps(inputs.source.as_ref(), &inputs.graph_full);
        let family_ids: Vec<AssetId> = inputs
            .graph_collapsed
            .nodes
            .iter()
            .filter(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .collect();
        let mut model = Self {
            protocol: inputs.protocol,
            graph_collapsed: inputs.graph_collapsed,
            graph_full: inputs.graph_full,
            graph_exploded: inputs.graph_exploded,
            graph_contracted: inputs.graph_contracted,
            statuses: inputs.statuses,
            assets: inputs.assets,
            steps: inputs.steps,
            run: inputs.run,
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
            family_ids,
            pick,
            step_drill: None,
            flow,
            show_sheet: false,
            display_expanded: false,
            spine_expanded: BTreeSet::new(),
            cte_expanded: false,
            chain_contracted: false,
            scope_graph: None,
            pending_z: false,
            pending_d: false,
            fixed_steps,
            removing: BTreeSet::new(),
            remove_ask: None,
            browser_ask: false,
            organise_ask: false,
            yank_flash: None,
            yank_request: None,
            layout,
            layout_key: (false, flow),
            layout_gen: 0,
            frame_gen: 0,
            key_table: protocol_key_table(),
            keys_answered: Vec::new(),
        };
        // A document opens with the chart document holding `inputs.held_chart`
        // when one was loaded explicitly, and otherwise its table's own page
        // when the chart document holds that page.
        model.held_chart = inputs.held_chart.or_else(|| model.default_held_chart());
        // Seed the nav's spatial geometry from the collapsed layout so the very
        // first keystroke moves along the drawn flow.
        model.sync_nav_geometry();
        model
    }

    /// **The one layout configuration this view lays out through**: the flow,
    /// and the chips the table node carries in its foot.
    ///
    /// This module's calls to `brightfield_protocol::layout` go through it, and
    /// that is load-bearing rather than tidy. Chips make the node that
    /// carries them taller and wider, so a layout computed without them places
    /// every card differently — and this view lays out in four places for four
    /// purposes (the canvas raster, the nav's spatial geometry, the boot
    /// layout, the window's boot extent). Two spellings of the configuration
    /// would mean the window was sized for one arrangement and the keyboard
    /// walked another. `the_boot_layout_is_the_layout_the_canvas_draws` holds
    /// the pair a reader meets first — the boot's and the drawn one — by
    /// comparing the two whole `Layout` values rather than a measure off each.
    ///
    /// Every tabular node of the collapsed graph carries the chips, because
    /// every one of them has a grid — [`ProtocolModel::spine`] lists the same
    /// nodes' view rows off the same test. Read off the **collapsed** graph
    /// whichever graph is being laid out, so a fold that draws a statement's
    /// CTEs as nodes does not grow a chip row on each of them.
    ///
    /// A Protocol with no table names no chips, so its `view_chips` is empty
    /// and `layout` returns exactly what it returned before chips existed —
    /// which is what leaves a manifest Protocol's cards where they were.
    fn layout_config(collapsed: &AssetGraph, table: Option<&AssetId>, flow: Flow) -> LayoutConfig {
        let view_chips = if table.is_some() {
            viewable_nodes(collapsed)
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

    /// The layout the canvas opens on: the collapsed graph at `flow`, before any
    /// fold, drill or transpose.
    ///
    /// Read twice — [`ProtocolModel::new`] seeds the model with it, and
    /// [`crate::window::Boot`] sizes the window from it before the model
    /// exists — so it is declared once. Sizing a window from a second spelling
    /// of "what the canvas opens on" is exactly how the panel's rails came to be
    /// 260px wide in one place and 24% of the window in another.
    #[must_use]
    pub fn boot_layout(inputs: &ProtocolInputs, flow: Flow) -> Layout {
        let cfg = Self::layout_config(&inputs.graph_collapsed, inputs.table.as_ref(), flow);
        brightfield_protocol::layout(&inputs.graph_collapsed, &cfg)
    }

    /// The canvas the window is **sized for**: the componentwise largest of the
    /// states this view spends its time in, at the boot flow.
    ///
    /// # Why the boot canvas alone is the wrong thing to size a window from
    ///
    /// It was what [`crate::window::Boot::window_size`] used, and it fitted by
    /// construction and by nothing else: the crosswalk laid out at 1034×1120 into
    /// a 1034.4×1120.0 content box, under a point of slack in both axes. Every
    /// state reachable from there by one keystroke overflowed it and stayed
    /// overflowed, because a window is sized once at boot and never resized — so
    /// the CTE fold's extra rank was guaranteed scroll, measured against a
    /// configuration the user leaves immediately. There is no zoom in this binary
    /// and no fit-to-view, so scroll is the whole of the recovery.
    ///
    /// # What is sized for, and what is left to scroll
    ///
    /// Sized for: the boot canvas itself, the CTEs exploded, and the chains
    /// contracted — the states `za` reaches at the flow the window opened on
    /// whose cost is a rank or two. A drill scope is strictly smaller than the
    /// graph it is induced from, so it never sets the envelope.
    ///
    /// Left to scroll: the **flow transpose**, which is a change of reading axis
    /// rather than of detail and lays the crosswalk out 2146 points across; and
    /// the **family unfold**, which is the trade this makes and is argued below.
    ///
    /// # The family unfold: the case for sizing to it, and why it loses anyway
    ///
    /// The case is real and is kept here rather than deleted, because a reader
    /// who re-derives it from scratch will re-add the graph. It is not an
    /// unlikely state: [`ProtocolNav`] boots its cursor on the first node with no
    /// producer in id order, and on the crosswalk that node is the family tile,
    /// so `za` pressed at boot — with no navigation at all — is the unfold. It
    /// really is one keystroke away, and a window sized to spare the *second*
    /// gesture but not the first would be measuring against the same kind of
    /// assumption this function was written to replace.
    ///
    /// It loses on what it costs every other session. The unfold takes the
    /// crosswalk from 1018 points across to 1586, and so the window from 1948 to
    /// 3000: a thousand points of window, on every launch, to spare one keystroke
    /// in a state that is opened rarely and left immediately. And 3000 points is
    /// twice the width of a 1512-point laptop panel — so sizing for it does not
    /// merely waste space on a large display, it asks for a window a laptop
    /// cannot show at all, and what then arrives is whatever the compositor chose
    /// to grant. One keystroke's convenience is not worth that, in either
    /// direction, so the unfold scrolls like the transpose does.
    ///
    /// # This answers what the content wants, not what the screen will give
    ///
    /// Even at 1948 points the vertical crosswalk is wider than a laptop panel,
    /// and nothing here knows that — the two questions are separate and are
    /// answered separately. See [`crate::window::window_size_on_display`], which
    /// caps what is asked for against the monitor the window opens on.
    #[must_use]
    pub fn boot_extent(inputs: &ProtocolInputs, flow: Flow) -> (f64, f64) {
        let cfg = Self::layout_config(&inputs.graph_collapsed, inputs.table.as_ref(), flow);
        [
            &inputs.graph_collapsed,
            &inputs.graph_exploded,
            &inputs.graph_contracted,
        ]
        .into_iter()
        .map(|g| {
            let l = brightfield_protocol::layout(g, &cfg);
            (l.width, l.height)
        })
        .fold((0.0, 0.0), |(w, h), (lw, lh)| (w.max(lw), h.max(lh)))
    }

    /// Feed the nav the collapsed graph's rendered geometry at the current flow,
    /// so `hjkl` resolve to the on-screen producer/consumer/sibling. The nav
    /// always walks the collapsed graph, so this is its geometry regardless of a
    /// fold or drill scope; only a flow change alters it.
    fn sync_nav_geometry(&mut self) {
        let cfg = Self::layout_config(&self.graph_collapsed, self.table.as_ref(), self.flow);
        let geom = brightfield_protocol::layout(&self.graph_collapsed, &cfg);
        self.nav.set_geometry(self.flow, &geom);
    }

    /// The graph currently shown in the canvas: the drill scope when one is
    /// active, else the full graph when a family is unfolded, else the exploded
    /// graph when the CTE fold is open, else the contracted graph when the chain
    /// fold is open, else the collapsed graph.
    ///
    /// **These arms do not compete — they cannot both be taken.**
    /// `graph_exploded` is built over the *collapsed* canvas, so no graph in
    /// this struct is both unfolded and exploded, and an earlier cut of this
    /// method resolved that by precedence: the scope beat the family, the
    /// family beat the CTE fold, and `cte_expanded` was left standing while the
    /// canvas showed something else. That is a fold armed with nothing on the
    /// screen to show for it — the user presses `za` on the family tile, both
    /// CTEs vanish, and a later, unrelated keystroke brings them back unasked.
    ///
    /// So the flag is constrained instead of ranked. **`cte_expanded` is true
    /// only while `graph_exploded` is the graph this returns**, held by three
    /// rules in the private `toggle_fold` and `drill_in` (both documented on
    /// themselves; they are not linked here because a public item may not
    /// intra-doc-link a private one):
    ///
    /// - `za` is refused outright inside a drill scope — neither fold could be
    ///   drawn under one, so neither is armed;
    /// - the CTE half is refused while a family is unfolded (the full graph is
    ///   not an exploded graph);
    /// - unfolding a family, or drilling in, *closes* the CTE fold rather than
    ///   suspending it, so nothing returns unbidden.
    ///
    /// `display_expanded` is not held to the same rule, and the asymmetry is
    /// deliberate: it is a cache of the nav's own fold state
    /// ([`ProtocolNav::is_expanded`]), which survives a drill because the nav's
    /// cursor tree does. Clearing it here would leave this model disagreeing
    /// with the nav, and the next `za` on that tile would be the dead keystroke
    /// this is trying to prevent. `cte_expanded` has no other holder, so it can
    /// be dropped honestly.
    ///
    /// Building a fourth graph to serve unfolded-*and*-exploded is the larger
    /// increment this deliberately is not: on the crosswalk it buys a state
    /// nothing reaches, because its one CTE-bearing step belongs to no family.
    #[must_use]
    pub fn displayed_graph(&self) -> &AssetGraph {
        if let Some(scope) = &self.scope_graph {
            scope
        } else if self.display_expanded {
            &self.graph_full
        } else if self.cte_expanded {
            &self.graph_exploded
        } else if self.chain_contracted {
            &self.graph_contracted
        } else {
            &self.graph_collapsed
        }
    }

    /// Whether the protocol declares any assets at all.
    ///
    /// The outline rail's empty-state test. A count over
    /// [`ProtocolModel::outline`] would answer the same question and allocate a
    /// row vector to do it, once per pane per frame — and a `Subject` is asked
    /// for on every frame, including for panes that are not drawing.
    #[must_use]
    pub fn has_assets(&self) -> bool {
        !self.graph_collapsed.nodes.is_empty()
    }

    /// Whether the selection — or, failing that, the node whose view the
    /// canvas holds — names an asset that is still in the graph.
    ///
    /// The inspector's empty-state test, and deliberately stricter than
    /// `selected().is_some()`: a stale id would render an inspector with every
    /// field blank, which is the failure mode the empty state exists to
    /// replace.
    ///
    /// `canvas_node` is [`crate::window::CanvasHolds::node`], the caller's to
    /// pass because the latch lives one level up (see
    /// [`ProtocolDoc::canvas_holds`]). A fresh data-file open selects no
    /// asset — [`ProtocolModel::new`], held by
    /// `a_fresh_open_holds_the_dashboard_and_marks_the_row_that_says_so` —
    /// but its canvas already holds a view of the table it read, so the
    /// Operator pane has a subject to describe and its Address field an id to
    /// show even with no row washed in the rail. That id is `yank`'s
    /// fallback too, for the frames where the `y` keystroke reaches it. A
    /// data-file window is not one of those frames today, which is why the
    /// pane's own copy names the keystroke on a window where it is fed and
    /// leaves the clause out where it is not.
    #[must_use]
    pub fn has_selection(&self, canvas_node: Option<&AssetId>) -> bool {
        match self.pick.as_ref() {
            Some(Pick::Asset(id)) => self.graph_collapsed.nodes.contains_key(id),
            Some(Pick::Step(step)) => self.knows_step(step),
            None => canvas_node.is_some_and(|id| self.graph_collapsed.nodes.contains_key(id)),
        }
    }

    /// Whether `step` is known to this Protocol's collapsed graph, full graph,
    /// or typed unsaved steps (case-sensitive seam key match).
    #[must_use]
    pub fn knows_step(&self, step: &str) -> bool {
        self.graph_collapsed.seams.contains_key(step)
            || self.graph_full.seams.contains_key(step)
            || self.is_typed(step)
    }

    /// Whether a drill scope is focusing the canvas on a local neighbourhood.
    #[must_use]
    pub fn is_drilled(&self) -> bool {
        self.scope_graph.is_some()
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
    /// When replacing a step-drill target with a different step, clear
    /// `step_drill` and restore `scope_graph` from `nav.breadcrumb()`.
    pub fn select_step(&mut self, step: StepId) {
        if self.step_drill.is_some() && self.step_drill.as_deref() != Some(step.as_str()) {
            self.step_drill = None;
            self.scope_graph = self.nav.breadcrumb().last().map(|parent| {
                let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, parent);
                brightfield_protocol::graph::induced_subgraph(&self.graph_collapsed, &keep)
            });
            self.recompute_layout();
        }
        self.pick = Some(Pick::Step(step));
        self.on_column_row = false;
        self.yank_flash = None;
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
    /// selection, fold and drill state.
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
    /// The rows the Protocol pane drew in the last frame this document was
    /// drawn in, in draw order — captions, spine rows and, while a shelf
    /// cell's list is open, its column rows alike.
    ///
    /// Recorded rather than re-derived, for the reason
    /// [`crate::window::MeridianApp::region_rect`] is recorded: a claim about
    /// what a reader sees in the rail has to come off the frame that drew it,
    /// and a test that asked [`ProtocolModel::spine`] again would be comparing
    /// the derivation with itself.
    pub spine_drawn: Vec<SpineRowDrawn>,
    /// The join curves the Protocol pane drew in its gutter in the last frame,
    /// one per join, recorded for the reason [`ProtocolDoc::spine_drawn`] is.
    pub spine_curves: Vec<SpineCurveDrawn>,
    /// The content box the Protocol pane was last handed — what the first
    /// caption row's `SPACE_1` of clearance is measured from. `None` until a
    /// frame has laid the pane out.
    pub spine_body: Option<egui::Rect>,
    /// The visible clipped viewport rect the Outline rail gave the active shelf
    /// picker on the last frame, or `None` when the rail did not draw a shelf
    /// picker.
    pub shelf_list_viewport: Option<egui::Rect>,
    /// Whether the active shelf picker could not fit at least
    /// [`SHELF_LIST_FALLBACK_FLOOR`] inside the navigator rail body beneath the
    /// spine, signalling `MeridianApp::shelf_card` to draw the floating card
    /// under the shelf cell instead.
    pub shelf_list_needs_card: bool,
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
    /// The saved operator step a reader asked to edit this frame, from the
    /// Step section's **Edit step** or a step row's menu. Taken by the window.
    edit_step_ask: Option<String>,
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
    expanded: bool,
    generation: u64,
    marks_hash: u64,
    picked_step_hash: u64,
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
    pub picked_step: Option<&'a StepId>,
    pub override_hash: u64,
}

/// Cached layout and presented texture for the navigator's Graph width.
#[derive(Default)]
struct RailGraphSlot {
    key: Option<RailGraphKey>,
    texture: Option<egui::TextureId>,
    /// Cached vertical layout, keyed by `(generation, expanded, override_hash)`.
    layout: Option<Box<(u64, bool, u64, Layout)>>,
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

/// One row of the Protocol pane **as it was drawn** — the content and the
/// geometry, together, off one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SpineRowDrawn {
    /// What the row said at its leading end.
    pub label: String,
    /// What it said at its trailing end — on a spine row, what it produced
    /// (its [`SpineRow::output`]), and empty where it drew no output; empty on
    /// a caption row, which is one string across the row, and on a column row of the open list that
    /// drew a rug there in its place ([`Self::rug`]).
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
    /// The rect the trailing text occupied: on a column row of a shelf
    /// cell's list, its type. `None` on a row with no trailing text, and on a spine row,
    /// whose output the step row places and does not report.
    pub kind_rect: Option<egui::Rect>,
    /// The rug the row drew at its trailing end in place of its type — a
    /// numeric column's row while the Outline lists a channel's columns. `None`
    /// on a column row that kept its type and on the rows that list no column,
    /// which state no spread.
    pub rug: Option<RugDrawn>,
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
/// The generation catches a drill/scope re-layout an (expanded, flow) pair
/// alone would miss; the device size catches a resize or a scale change; and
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
    expanded: bool,
    flow: Flow,
    generation: u64,
    marks_hash: u64,
    picked_step_hash: u64,
    dev_width: u32,
    dev_height: u32,
    dark: bool,
    /// Which view chip draws filled — a raster input like the others, because
    /// leaving the graph for a view and coming back to it changes the fill and
    /// moves no card.
    ///
    /// **The node is carried as its position in the collapsed graph's id
    /// order**, a `Copy` stand-in for the id that differs wherever the id does
    /// within one document. It has to be carried now that every tabular node
    /// has a grid: coming back from the graph to a second table's grid, after a
    /// trip from the first's, fills a different chip on the same view. A
    /// document swap still goes through [`ProtocolDoc::open`], which
    /// invalidates the slot outright, so no position outlives the graph it
    /// indexes.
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
    /// on-canvas bar.
    pub selected_table: String,
    /// Which row stands for each of the model's tables: the rows that answer a click.
    pub tables: SpineTables,
    /// The overridden Protocol's graph, used when the navigator rail is in
    /// [`crate::spine::SpineWidth::Graph`] width.
    pub graph: AssetGraph,
    /// Seam statuses for [`Self::graph`].
    pub statuses: BTreeMap<StepId, SeamStatus>,
    /// Per-step marks for [`Self::graph`].
    pub marks: BTreeMap<StepId, meridian_egui::StepMark>,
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
        row.id
            .as_ref()
            .and_then(|id| self.0.get(id))
            .map(String::as_str)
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

    /// A document over `model`, rastering through `host`.
    #[must_use]
    pub fn new(model: ProtocolModel, host: EguiCanvasHost) -> Self {
        Self {
            model,
            canvas: CanvasSlot::new(host),
            viewport: None,
            canvas_holds: crate::window::CanvasHolds::Graph,
            spine_drawn: Vec::new(),
            spine_curves: Vec::new(),
            spine_body: None,
            shelf_list_viewport: None,
            shelf_list_needs_card: false,
            canvas_pick: None,
            step_pick: None,
            asset_jump_ask: None,
            graph_pick: false,
            new_chart_offer: None,
            new_chart_chip: None,
            new_chart_pick: false,
            places: Vec::new(),
            places_drawn: Vec::new(),
            place_ask: None,
            spine_override: None,
            spine_ask: None,
            edit_step_refusal: None,
            edit_step_ask: None,
            spine_pick: None,
            spine_pick_click: None,
            spine_pick_took_on_click: false,
            returns_to: None,
            canvas_chips: Vec::new(),
            step_values: None,
            spine_width: crate::spine::SpineWidth::List,
            pending_steps: Vec::new(),
            dirty_steps: BTreeSet::new(),
            thin_marks: Vec::new(),
            rail_graph_nodes: Vec::new(),
            rail_graph_rect: None,
            graph_pending_strip: None,
            rail_graph: RailGraphSlot::default(),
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
            spine_curves: Vec::new(),
            spine_body: None,
            shelf_list_viewport: None,
            shelf_list_needs_card: false,
            canvas_pick: None,
            step_pick: None,
            asset_jump_ask: None,
            graph_pick: false,
            new_chart_offer: None,
            new_chart_chip: None,
            new_chart_pick: false,
            places: Vec::new(),
            places_drawn: Vec::new(),
            place_ask: None,
            spine_override: None,
            spine_ask: None,
            edit_step_refusal: None,
            edit_step_ask: None,
            spine_pick: None,
            spine_pick_click: None,
            spine_pick_took_on_click: false,
            returns_to: None,
            canvas_chips: Vec::new(),
            step_values: None,
            spine_width: crate::spine::SpineWidth::List,
            pending_steps: Vec::new(),
            dirty_steps: BTreeSet::new(),
            thin_marks: Vec::new(),
            rail_graph_nodes: Vec::new(),
            rail_graph_rect: None,
            graph_pending_strip: None,
            rail_graph: RailGraphSlot::default(),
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
    /// the user chose.
    ///
    /// The `invalidate` is cheaper insurance here than on the chart side —
    /// this view's [`CanvasKey`] carries a layout `generation`, which a new
    /// model resets to zero, so an equal-shaped replacement could collide with
    /// the presented key. Dropping it is one line and removes the question.
    pub fn open(&mut self, inputs: ProtocolInputs) {
        self.model = ProtocolModel::new(inputs, self.model.flow());
        self.canvas.invalidate();
        self.invalidate_rail_graph();
        self.step_values = None;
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
        let (expanded, _) = self.model.layout_key();
        let generation = self.model.layout_gen();
        let layout_key = (generation, expanded, input.override_hash);
        let layout = match self.rail_graph.layout.as_deref() {
            Some((g, e, oh, l)) if (*g, *e, *oh) == layout_key => l.clone(),
            _ => {
                let cfg = LayoutConfig {
                    margin: f64::from(spacing::SPACE_5),
                    flow: Flow::Vertical,
                    view_chips: BTreeMap::new(),
                    ..LayoutConfig::default()
                };
                let laid = brightfield_protocol::layout(input.graph, &cfg);
                self.rail_graph.layout = Some(Box::new((
                    generation,
                    expanded,
                    input.override_hash,
                    laid.clone(),
                )));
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
        let key = RailGraphKey {
            expanded,
            generation,
            marks_hash,
            picked_step_hash,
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
    /// clicked node id.
    pub(crate) fn draw_rail_graph_over(
        &mut self,
        ui: &mut egui::Ui,
        input: &RailGraphInput<'_>,
        focused_node: Option<&AssetId>,
        mode: Mode,
    ) -> Option<AssetId> {
        let ppp = ui.ctx().pixels_per_point();
        let avail_w = ui.available_width();
        let (texture, disp, scale, layout) =
            self.present_rail_graph_over(input, ppp, mode, avail_w);
        let mut clicked = None;
        let mut nodes: Vec<RailGraphNodeDrawn> = Vec::new();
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
                if resp.clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let lx = f64::from((p.x - rect.min.x) / scale);
                        let ly = f64::from((p.y - rect.min.y) / scale);
                        if let Some(CanvasHit::Node(id)) = hit_test(&layout, lx, ly) {
                            clicked = Some(id);
                        }
                    }
                }
            });
        self.rail_graph_rect = drawn_rect;
        self.rail_graph_nodes = nodes;
        clicked
    }

    /// Which step row index in `spine.rows` is focused in
    /// [`crate::spine::SpineWidth::Thin`] width for this document's own spine.
    fn focused_thin_step(&self, spine: &Spine) -> Option<usize> {
        let mut current_step: Option<usize> = None;
        for (idx, row) in spine.rows.iter().enumerate() {
            if matches!(row.role, SpineRole::Step | SpineRole::Model) {
                current_step = Some(idx);
                if row.selected {
                    return Some(idx);
                }
            } else if row.selected || self.canvas_holds.shows(row) {
                if let Some(step_idx) = current_step {
                    return Some(step_idx);
                }
            }
        }
        let find_step = |step: &str| {
            spine.rows.iter().position(|r| {
                matches!(r.role, SpineRole::Step | SpineRole::Model) && r.label == step
            })
        };
        if let Some(step) = self.model.picked_step() {
            if let Some(idx) = find_step(step) {
                return Some(idx);
            }
        }
        let graph = self.model.spine_graph();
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
                .spine
                .rows
                .iter()
                .any(|r| matches!(r.role, SpineRole::Step | SpineRole::Model));
        }
        !self.pending_steps.is_empty()
            || self
                .model
                .spine_with_joins()
                .rows
                .iter()
                .any(|r| matches!(r.role, SpineRole::Step | SpineRole::Model))
    }

    /// Draw the thin column of step marks in `ui` (dock branch: either the
    /// document's own spine or an active model override). Returns `true` when
    /// a click changed state and asks for a repaint.
    pub(crate) fn draw_thin_spine(&mut self, ui: &mut egui::Ui, mode: Mode) -> bool {
        let overridden = self.spine_override.clone();
        let (spine, focused_step) = match &overridden {
            Some(o) => {
                let focused = preceding_step_for_table(&o.spine, &o.tables, &o.selected_table);
                (o.spine.clone(), focused)
            }
            None => {
                let spine = self.model.spine_with_joins();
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
        self.spine_curves.clear();
        self.new_chart_chip = None;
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
            if let Some(table) = step_target_table(&spine, idx, &o.tables) {
                if table != o.selected_table {
                    self.spine_ask = Some(SpineAsk::Table(table));
                    return true;
                }
            }
            return false;
        }
        let graph = self.model.spine_graph();
        if let Some(asset_id) = step_target_asset(&spine, idx, &graph) {
            let is_tabular = graph
                .nodes
                .get(&asset_id)
                .is_some_and(|n| n.kind.is_tabular());
            let is_report = self.model.is_report_node(&asset_id);
            drop(graph);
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
        drop(graph);
        if row.role == SpineRole::Step {
            self.step_pick = Some(row.label.clone());
            return true;
        }
        false
    }

    /// The identity of the raster this document would present right now.
    fn canvas_key(&self, ppp: f32, mode: Mode) -> (CanvasKey, PixelSize) {
        let (expanded, flow) = self.model.layout_key();
        let l = self.model.layout();
        let dev = PixelSize {
            width: ((l.width as f32) * ppp).round().max(1.0) as u32,
            height: ((l.height as f32) * ppp).round().max(1.0) as u32,
        };
        let marks_hash = hash_step_marks(&self.model.step_marks());
        let picked_step_hash = hash_opt_step(self.model.picked_step());
        (
            CanvasKey {
                expanded,
                flow,
                generation: self.model.layout_gen(),
                marks_hash,
                picked_step_hash,
                dev_width: dev.width,
                dev_height: dev.height,
                dark: mode.is_dark(),
                showing: match &self.returns_to {
                    Some(crate::window::CanvasHolds::View { node, view }) => self
                        .model
                        .graph_collapsed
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
        let (key, dev) = self.canvas_key(ppp, mode);
        if self.canvas.presented(&key) {
            return;
        }
        let marks = self.model.step_marks();
        let Some(host) = self.canvas.host_mut() else {
            return;
        };
        // The raster's own page tone. The asset scene paints its own canvas
        // rectangle over this, so it is only ever seen through the scene's
        // antialiased edges — but it is a token either way, and resolved for
        // the mode like every other colour this file paints. It has to be in
        // the presented key for that to mean anything: a raster held over a
        // mode switch would keep the tone it was baked at.
        let base = Color::from_token(semantic(mode.is_dark()).surfaces.raised);
        // Build the scene under an immutable borrow, then present (mutable host).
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
            };
            brightfield_render::asset_scene::render_asset_graph_with_marks(
                &mut s,
                self.model.layout(),
                self.model.displayed_graph(),
                &graph_marks,
                mode.is_dark(),
            );
            let mut scaled = vello::Scene::new();
            scaled.append(&s, Some(kurbo::Affine::scale(f64::from(ppp))));
            scaled
        };
        let id = host.present_keyed(CANVAS_PANE, &scene, dev, base);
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
/// character by character: an address, the key hints.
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
        let (light, light_dev) = doc.canvas_key(2.0, Mode::Light);
        let (dark, dark_dev) = doc.canvas_key(2.0, Mode::Dark);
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
        let (finer, _) = doc.canvas_key(3.0, Mode::Light);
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
        let mut ids = doc.model.graph_collapsed.nodes.keys().cloned();
        let first = ids.next().expect("the crosswalk has nodes");
        let second = ids.next().expect("the crosswalk has two nodes");

        doc.returns_to = Some(crate::window::CanvasHolds::Dashboard {
            node: first.clone(),
            table: first.clone(),
        });
        let (dashboard_showing, _) = doc.canvas_key(2.0, Mode::Light);

        doc.returns_to = Some(crate::window::CanvasHolds::View {
            node: first,
            view: NodeView::Grid,
        });
        let (first_grid, _) = doc.canvas_key(2.0, Mode::Light);

        doc.returns_to = Some(crate::window::CanvasHolds::View {
            node: second,
            view: NodeView::Grid,
        });
        let (second_grid, _) = doc.canvas_key(2.0, Mode::Light);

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

    /// The offline pipeline builds both graphs; the collapsed one has exactly one
    /// Family tile (the ncen fetch/extract cycle), and the full one is larger.
    #[test]
    fn pipeline_builds_family_collapsed_and_full() {
        let inputs = load_protocol_offline(EDGAR).expect("load");
        let families = inputs
            .graph_collapsed
            .nodes
            .values()
            .filter(|n| n.kind == AssetKind::Family)
            .count();
        assert_eq!(families, 1, "edgar_gleif has one parameterised family");
        assert!(
            inputs.graph_full.nodes.len() > inputs.graph_collapsed.nodes.len(),
            "the full graph has more nodes than the collapsed one"
        );
        assert!(!inputs.sheet_rows.is_empty(), "the steps sheet has rows");
    }
}

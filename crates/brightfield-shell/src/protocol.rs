//! The egui Protocol panel — the asset-graph view, expressed as four
//! [`Item`]s on the workbench shell contract.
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
//! kind: a pane now **declares** a [`Subject`] and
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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use brightfield_protocol::checks::CheckOutcome;
use brightfield_protocol::contract::Outcome;
use brightfield_protocol::contract::{CheckSection, SkipReason, StepKind, StepState};
use brightfield_protocol::contract_graph::{AssetMeta, RunView, SeamStatus, StepView};
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, SeamKind, StepId};
use brightfield_protocol::layout::{Flow, Layout, LayoutConfig, Rect};
use brightfield_protocol::marks::StepMark;
use brightfield_protocol::panel::{
    inspector_for, kind_label, outline_rows, InspectorFacts, OutlineRow,
};
use brightfield_protocol::{
    collapse_families, collapse_families_except, explode_ctes, manifest_sql, ContractView, Dir,
    FoldOutcome, ProtocolNav, StepRow, StepsSheet,
};

use brightfield_render::canvas_host::{Color, PixelSize};

use brightfield_keys::BindingContext;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::registry::{DockSide, Slot};
use brightfield_workbench::subject::RunState;
use brightfield_workbench::{
    chrome, Affordance, EmptyState, Icon, Item, ItemCtx, ItemId, ItemRegistry, ItemSpec, PaneKey,
    Subject, Tone, Verb,
};

use meridian_design::{control, semantic, spacing};

use crate::canvas::{CanvasSlot, EguiCanvasHost};
use crate::column_header::RugDrawn;
use crate::design::Mode;
use crate::one_step::{ColumnFacts, OneStepProtocol};
use crate::shelf::{
    CardDrawn, ChannelSettings, ColumnList, ColumnListRequest, ListColumn, ListMark, ListReport,
    ShelfChannels,
};
use crate::spine::{Lanes, SpineFold, SpineState, StepTimes, Timing};
use crate::starts;
use crate::text_ink;

// ---------------------------------------------------------------------------
// Offline pipeline: arcform manifest -> asset graph + steps.
// ---------------------------------------------------------------------------

/// Everything the Protocol panel needs, assembled from the offline manifest
/// path (`BRIGHTFIELD_PROTOCOL_OFFLINE=1`): the collapsed + uncollapsed graphs
/// (the fold swaps between them), the same collapsed canvas with each SQL step's
/// CTEs drawn out, and the run-ordered step rows. Measured contract maps
/// (`statuses`/`assets`/`steps`) are empty offline — the inspector then shows
/// lineage detail only.
pub struct ProtocolInputs {
    /// The protocol name (breadcrumb + window title).
    pub protocol: String,
    /// Families collapsed to tiles — the default canvas + the nav's graph.
    pub graph_collapsed: AssetGraph,
    /// The full graph — shown when a family is unfolded.
    pub graph_full: AssetGraph,
    /// The collapsed canvas with every SQL step's top-level CTEs drawn as nodes
    /// of their own — shown while the CTE fold is open. Built once, here,
    /// because both halves it needs are only in scope at load time.
    pub graph_exploded: AssetGraph,
    /// The collapsed canvas with every run of single hand-offs drawn as the one
    /// asset it ends at — shown while the chain fold is open.
    ///
    /// **Never the default**, and the reason is the same one the CTE fold has in
    /// reverse: what this absorbs on the crosswalk is the intermediate build
    /// artefacts and the hosts they came from, which is exactly the provenance
    /// the protocol view exists to show. The geometry is right (23 nodes over 10
    /// ranks become 15 over 6) and the default would be wrong.
    pub graph_contracted: AssetGraph,
    /// Per-step execution status (empty offline).
    pub statuses: BTreeMap<StepId, SeamStatus>,
    /// Per-asset measurements (empty offline).
    pub assets: BTreeMap<AssetId, AssetMeta>,
    /// Per-step detail (empty offline).
    pub steps: BTreeMap<StepId, StepView>,
    /// The run behind this Protocol, when there is one.
    ///
    /// `None` for a **declaration** — a manifest, or the Protocol brightfield
    /// writes for a data file — which is the kind of input this build had
    /// before [`load_contract_str`]. That is the state the whole of the ledger,
    /// the spine's status column and the per-step quality output report *not
    /// run* for, honestly and with no record behind them to report instead.
    ///
    /// `Some` for an emitted Protocol+Run contract, and then it is the run
    /// header the contract carried: the outcome, the id, and the timestamps.
    pub run: Option<RunView>,
    /// Whether [`Self::run`] is a preview: a run Brightfield started itself to make the tables an
    /// open, a reload or a model save shows, which [`crate::run::mark_preview`] marked, rather
    /// than a run the analyst asked for.
    pub run_is_preview: bool,
    /// Each measure's value in the run [`Self::run`] is compared with: the
    /// newest earlier successful run of the same parameters that recorded it
    /// ([`brightfield_protocol::checks::previous_measures`]). Empty with no
    /// run, or when no earlier record is to hand.
    pub previous_measures: BTreeMap<String, Option<f64>>,
    /// The S-sheet rows in run order.
    pub sheet_rows: Vec<StepRow>,
    /// The columns of the one table this Protocol produces, in the table's own
    /// order — the rows the navigator rail lists **under** that table.
    ///
    /// Empty for a Protocol read off a manifest: a declaration says which
    /// relations a step produces and not what is in them, and a column list
    /// guessed from SQL would be a claim no profile stands behind. The
    /// data-file path fills it after the fact — see [`crate::one_step`].
    pub columns: Vec<ColumnFacts>,
    /// The same facts, one per **tile**, in the order the composition places
    /// its plots — what a click on plot *n* names. Not `columns` filtered: a
    /// point map is one tile over two columns, so the two lists differ in
    /// length as well as in content.
    pub tiles: Vec<ColumnFacts>,
    /// The asset the columns belong to. `None` whenever `columns` is empty.
    pub table: Option<AssetId>,
    /// The spec brightfield wrote for an opened data file, when this document
    /// came from one — what Save writes, and what says the Protocol is not
    /// saved yet. `None` for a Protocol that was read off disk.
    pub source: Option<OneStepProtocol>,
    /// The steps arc generated after the load, as their models say, when the
    /// folder holds any: what a generated step's grid previews from. `None`
    /// otherwise.
    pub generated: Option<crate::generated::GeneratedProtocol>,
    /// Why the steps the folder's manifest holds after this data file's load
    /// were not laid out, when they were not: a generated model that departs
    /// from arc's template, in words naming the step. The document then holds
    /// the load alone, and the window says why in a banner. `None` otherwise.
    pub folder_refused: Option<String>,
    /// Why arc refused to read this Protocol's manifest on a route that opens
    /// without its steps (the agent-panels route), in arc's own words. The
    /// document then holds no steps, and the window says why in a warning
    /// banner while keeping the panels open. `None` otherwise.
    pub reading_refused: Option<String>,
    /// The steps made from typed SQL that no file records yet, each with the
    /// rows its table holds once counted. They are steps of the graph like any
    /// other; the spine marks them not recorded, and a run's record, which
    /// cannot hold them, is compared with the other steps.
    pub typed: BTreeMap<StepId, Option<u64>>,
    /// The joins the Protocol's model makes between its tables, when its folder
    /// holds a model file: what the spine leads with. `None` otherwise.
    pub model_joins: Option<ModelJoins>,
    /// Edits noticed between disk models and the adopted run record, and steps
    /// dragged stale downstream of them.
    pub edits: EditOverlay,
    /// Arc's own reading of the Protocol, populated on the arc-reading open
    /// route ([`load_protocol_through_arc`]) and `None` elsewhere.
    pub reading: Option<arc::spec::ProtocolReading>,
    /// What each step of a hand-written Protocol lacks against the open
    /// standard, computed once from [`Self::reading`]
    /// ([`brightfield_protocol::marks::step_marks`]). Empty off that route,
    /// and for a step that meets the standard.
    pub marks: BTreeMap<StepId, Vec<StepMark>>,
    /// Folder holding the manifest when loaded from disk (`None` for in-memory
    /// starts or empty documents).
    pub manifest_dir: Option<PathBuf>,
}

impl ProtocolInputs {
    /// Inputs with nothing in them — no assets, no seams, no steps.
    ///
    /// The document [`brightfield_workbench::audit`] runs a registry over: the
    /// gate constructs every pane and asks each for its [`Subject`] over an
    /// empty document, so "empty" has to be a value this crate can build
    /// without a manifest, a device or a window. It is also the state a first
    /// run of the panel would show if the manifest it opened declared nothing,
    /// which is exactly the case each pane's empty state is written for.
    #[must_use]
    pub fn empty() -> Self {
        let graph = AssetGraph {
            protocol: String::new(),
            nodes: BTreeMap::new(),
            seams: BTreeMap::new(),
            edges: Vec::new(),
        };
        Self {
            protocol: String::new(),
            graph_collapsed: graph.clone(),
            graph_full: graph.clone(),
            graph_exploded: graph.clone(),
            graph_contracted: graph,
            statuses: BTreeMap::new(),
            assets: BTreeMap::new(),
            steps: BTreeMap::new(),
            run: None,
            run_is_preview: false,
            previous_measures: BTreeMap::new(),
            sheet_rows: Vec::new(),
            columns: Vec::new(),
            tiles: Vec::new(),
            table: None,
            source: None,
            generated: None,
            folder_refused: None,
            reading_refused: None,
            typed: BTreeMap::new(),
            model_joins: None,
            edits: EditOverlay::default(),
            reading: None,
            marks: BTreeMap::new(),
            manifest_dir: None,
        }
    }

    /// What a run with nobody watching reads instead of diffing pictures: one
    /// line per node carrying a degrade — a chip standing in for what could not
    /// be derived, or a real node badged in place whose recovered lineage is
    /// incomplete. A degrade from the model read opens with its class —
    /// [`brightfield_protocol::Degradation`] documents what each one means. One
    /// raised elsewhere reaches [`brightfield_protocol::Degradation::Other`],
    /// which carries the underlying message and no class tag;
    /// `examples/protocol/degrade.yaml` is that kind.
    ///
    /// **Empty means the render is everything the manifest asked for.** That is
    /// the bit an unattended caller wants, and the other three numbers on the
    /// boot summary — collapsed nodes, full nodes, steps — do not carry it.
    /// Measured through
    /// this method and [`crate::window::Boot::describe`] in
    /// `crates/brightfield-shell/tests/protocol_degrade_channel.rs`: on the
    /// two-statement model that suite ships, readable / absent / refused each
    /// print `5 collapsed / 5 full nodes, 3 steps`; widen it to four
    /// statements and readable prints `7 collapsed / 7 full nodes` while both
    /// faults stay at 5/5, the step count 3 throughout. Neither shape lets one
    /// render in hand be compared with the render it should have been, which
    /// is why completeness has to be stated rather than inferred.
    ///
    /// Read off [`Self::graph_full`] rather than the canvas that happens to be
    /// on screen: a collapsed family tile stands in for its members, so a
    /// degrade inside one would be reported by the full graph and missed by the
    /// collapsed one. What is being answered is what the *derivation* could not
    /// do, which the fold does not change.
    ///
    /// [`crate::window::Boot::open_sampled`] prints these, which is how they
    /// reach `brightfield-shot`'s stderr; the same call is the chart path's
    /// diagnostics loop one branch over.
    #[must_use]
    pub fn degrade_report(&self) -> Vec<String> {
        brightfield_protocol::graph::degrades(&self.graph_full)
            .into_iter()
            .map(|d| match &d.step {
                Some(step) => format!("degraded step {step}: {}", d.detail),
                None => format!("degraded node {}: {}", d.node, d.detail),
            })
            .collect()
    }

    /// The model reads the system refused, read off the same full graph as
    /// [`Self::degrade_report`]: what makes `brightfield-shot` exit
    /// [`crate::refusal::EXIT_REFUSED`].
    #[must_use]
    pub fn refusals(&self) -> Vec<crate::refusal::Refusal> {
        crate::refusal::refusals_in_graph(&self.graph_full, self.manifest_dir.as_deref())
    }

    /// Name `table` as the relation an engine session holds, and give it the
    /// node of the dashboard Brightfield generates for it.
    ///
    /// **The one way a document comes to hold a table**, so a document that
    /// holds one has that table's dashboard in every graph it draws: the spine
    /// lists the dashboard as the node it is because the graph has it, not
    /// because a row was synthesised beside the table. Added to each of the
    /// four graphs rather than to one and re-derived, because the folds that
    /// built the other three have already run; where a fold absorbed the table
    /// the dashboard goes with it.
    pub fn hold_table(&mut self, table: AssetId) {
        for graph in [
            &mut self.graph_collapsed,
            &mut self.graph_full,
            &mut self.graph_exploded,
            &mut self.graph_contracted,
        ] {
            brightfield_protocol::graph::add_generated_dashboard(graph, &table);
        }
        self.table = Some(table);
    }

    /// Name `table` as the relation an engine session holds, **adding no
    /// dashboard**: the way a window that moved to another node of its graph
    /// holds it. A generated dashboard is made only for the table the file
    /// opened as, so moving to a node gives that node no chart it did not have.
    pub fn hold_node(&mut self, table: AssetId) {
        self.table = Some(table);
    }

    /// Hang the chart and dashboard files a Protocol folder holds on the four
    /// graphs, as [`Self::hold_table`] does the generated dashboard. Called
    /// after `hold_table`, so a saved dashboard that is the generated one's
    /// node is not added a second time.
    pub fn add_chart_files(&mut self, files: &[brightfield_protocol::chart_file::ChartFile]) {
        let protocol = self.protocol.clone();
        for graph in [
            &mut self.graph_collapsed,
            &mut self.graph_full,
            &mut self.graph_exploded,
            &mut self.graph_contracted,
        ] {
            brightfield_protocol::chart_file::add_chart_files(graph, &protocol, files);
        }
    }

    /// Adopt the newest record in the Protocol folder `dir` of a run of `protocol` that matches
    /// these steps ([`Self::adopt_run`]), noting whether it was a preview
    /// ([`crate::run::preview_ids`]).
    pub fn adopt_newest_run(&mut self, dir: &std::path::Path, protocol: &str) {
        let mut records = crate::run::records_newest_first(dir, protocol);
        while let Some(view) = records.next() {
            if self.adopt_run(&view) {
                self.run_is_preview = crate::run::preview_ids(dir).contains(&view.run.run_id);
                // The records after this one are the older runs, read once.
                self.previous_measures =
                    brightfield_protocol::checks::previous_measures(&view, records);
                return;
            }
        }
    }

    /// Compare each SQL step's text on disk against the adopted run record's
    /// recorded `sql_text` and mark modified steps and downstream dependents
    /// in [`Self::edits`].
    pub fn mark_stale_edits(&mut self, disk_sql: &BTreeMap<String, String>) {
        self.edits = EditOverlay::default();
        for (step, disk_text) in disk_sql {
            let Some(ran_text) = self.steps.get(step).and_then(|s| s.sql_text.as_deref()) else {
                continue;
            };
            let disk_norm = disk_text.replace("\r\n", "\n");
            let ran_norm = ran_text.replace("\r\n", "\n");
            if disk_norm.trim_end() != ran_norm.trim_end() {
                self.edits.mark_edited(step.clone(), &self.graph_full);
            }
        }
    }

    /// Take on the run `view` records, when it is a run of **this** Protocol's
    /// steps, and say whether it was.
    ///
    /// What a declaration lacks and a record carries is exactly the four
    /// run-shaped fields — the per-step statuses, the per-asset measurements,
    /// the per-step detail and the run header — plus the steps sheet, whose
    /// status column [`StepsSheet::from_view`] fills from the record where a
    /// declaration's sheet leaves it at its unrun default. Those are replaced.
    /// **The graphs are not**: for a data file they are what the rails draw the
    /// file as, derived from the spec's own text, and a record's graph of the
    /// same Protocol is the same lineage read back from a different source.
    /// The ids the record's measurements are keyed on are the ones the
    /// declaration's graph uses — both spell a table `asset.<protocol>.<name>`.
    ///
    /// **A typed step keeps its declaration row.** A statement kept from the
    /// palette and not yet saved is in no manifest a run read, so the record
    /// is matched against the steps less the typed ones, and the Steps sheet
    /// lists each typed step's declaration row after the record's rows.
    ///
    /// **A record of different steps is refused**, and the document is left as
    /// it was. A record under a Protocol's directory can predate an edit to the
    /// spec — a step renamed, or a hand-written manifest of more steps that has
    /// since been replaced by the file's own — and drawing its states against
    /// steps it did not run would put a run's outcome on the wrong rows.
    pub fn adopt_run(&mut self, view: &ContractView) -> bool {
        // A step typed and not yet saved is in no manifest a run read, so a
        // record is compared with the steps less those.
        let declared: BTreeSet<&StepId> = self
            .graph_full
            .seams
            .keys()
            .filter(|step| !self.typed.contains_key(*step))
            .collect();
        let recorded: BTreeSet<&StepId> = view.steps.keys().collect();
        if view.run.protocol != self.protocol || declared != recorded {
            return false;
        }
        self.statuses = view.seam_statuses();
        self.assets.clone_from(&view.assets);
        self.steps.clone_from(&view.steps);
        self.run = Some(view.run.clone());
        self.run_is_preview = false;
        self.previous_measures = BTreeMap::new();
        self.edits = EditOverlay::default();
        // The record's sheet lists the steps it ran; a typed step keeps the
        // declaration's row after them, as the spine keeps it at the foot.
        let waiting: Vec<_> = self
            .sheet_rows
            .iter()
            .filter(|row| self.typed.contains_key(&row.name))
            .cloned()
            .collect();
        self.sheet_rows = StepsSheet::from_view(view).rows().to_vec();
        self.sheet_rows.extend(waiting);
        true
    }
}

// ---------------------------------------------------------------------------
// Rendering a manifest that has no run behind it
// ---------------------------------------------------------------------------

/// The opt-in that lets a Protocol **manifest** — a declaration, with no run
/// behind it — be rendered.
pub const OFFLINE_VAR: &str = "BRIGHTFIELD_PROTOCOL_OFFLINE";

/// Whether this process has opted a run-less manifest in.
#[must_use]
pub fn offline_optin() -> bool {
    std::env::var(OFFLINE_VAR).is_ok()
}

/// The refusal message retained for callers checking the [`OFFLINE_VAR`]
/// contract directly (such as [`crate::starts`]).
///
/// Hand-written Protocol manifests named `arcform.yaml` now open through
/// [`load_protocol_through_arc`] (refusing in arc's own words when arc refuses
/// them), while [`OFFLINE_VAR`] selects the offline manifest-route rendering
/// ([`load_protocol_offline`]) for screenshot tools and shipped starts.
///
/// # The original disclosure rule
///
/// The default input to this view is an **emitted Protocol+Run contract**: a
/// graph a run actually produced. A manifest is the other thing - the graph a
/// protocol *declares* - and [`OFFLINE_VAR`] opts screenshot tooling into
/// rendering a manifest offline without a run.
///
/// The qualifier that is **not** part of it: this is about the artifact class,
/// not about who named the artifact. A defence of the form "the user named
/// that one, so it needs the gate; we shipped this one, so it does not" is a
/// narrower rule than the one recorded, and it was written down once before
/// being noticed.
///
/// # What is exempt, and what each exemption actually is
///
/// **A Protocol whose single step is a local read of a data file this build
/// opens does not reach this refusal**, because it is not rendered as a
/// manifest: [`crate::window::Boot::open_sampled`] resolves the file the step
/// reads and opens *that*, and the graph the rails then draw is the one
/// [`crate::one_step`] derives from the profile brightfield just took. The
/// declaration is read to find the file and discarded. The predicate is a
/// shape — [`crate::one_step::data_file_named_by`] — so a hand-authored spec
/// of that shape is treated the same way, which is deliberate: the rule above
/// is about the artifact class, and a one-step read of a CSV is a class this
/// build can render honestly without a run.
///
/// **A folder holding that load and then steps arc generated after it does
/// not reach this refusal either**, and for the same reason: it opens through
/// the data file, and the rails draw the graph of the load and of steps whose
/// models [`crate::generated::generated_protocol_in`] has matched to arc's
/// template for an operation brightfield knows, each reading a table an
/// earlier step makes. A model under the generated header that departs from
/// the template is refused, naming the step, so nothing reaches the canvas
/// whose effect brightfield cannot state. This is honest without a run
/// because the steps brightfield draws are steps it can recompute from the
/// file:
/// each generated step reads *not run* until a run's record says otherwise,
/// and its grid's rows are a first page brightfield computes from the data
/// file on a locked-down connection of its own, labelled as a preview and
/// claiming no count ([`crate::data_grid::PREVIEW_LABEL`]). No run record is
/// written and arc's working database is not touched.
///
/// The last exemption is the older one:
///
/// A [`crate::starts::Start`] that sets
/// [`run_less`](crate::starts::Start::run_less) is exempt, because its label
/// carries [`crate::starts::RUN_LESS_MARK`]: the disclosure the variable
/// exists to force, made in the place the variable cannot reach — on the
/// button, at the moment of the click.
///
/// **Disclosed once at the pick, then remembered — not disclosed every time it
/// is taken.** That distinction is load-bearing rather than pedantic, because
/// the second way in is one this product ships: `MeridianApp::open_start`
/// records the start's id in
/// [`SavedLayout::opened`](brightfield_workbench::SavedLayout), and
/// [`crate::startup::opening_boot`] reopens it on the next launch — a path with
/// no button and no click, whose restored graph carries `(no run)` nowhere on
/// it. An earlier spelling of this paragraph said the exemption held "on the
/// button, at the moment of the click" full stop, which was false for the
/// launch after that click.
///
/// What makes the remembered form honest is where the memory can come from.
/// Product code sets `SavedLayout::opened` to an id through
/// `SavedLayout::reopen_start`, which it calls from one place — the landing of
/// a start the user picked in `MeridianApp::open_start`, checkable with
/// `git grep -n 'reopen_start' -- crates/brightfield-shell/src` — so the id is
/// one the user picked off a button that disclosed it. A Protocol
/// folder to reopen is a field of its own, `SavedLayout::reopen_protocol`, and
/// is not a start. What invalidates the id: opening another start, which
/// overwrites it, opening a Protocol or going to the door, which clear it, and
/// a build that no longer ships that start, which `opening_boot` drops rather
/// than propagates.
///
/// `starts.rs` states the same thing at the declaration, and
/// `a_start_that_opens_a_run_less_manifest_says_so_on_its_own_button` holds
/// the label to the flag.
#[must_use]
pub fn run_less_manifest_refusal(what: &str) -> String {
    format!(
        "{what} is a Protocol manifest, not an emitted Protocol+Run contract. \
         To render it offline without a run, set {OFFLINE_VAR}=1."
    )
}

/// Load a protocol manifest (`arcform.yaml` + its `models/*.sql`) into
/// [`ProtocolInputs`] — the gated offline/fixture path, the same input
/// `brightfield-shot`/the shell consume — with the joins of the model file
/// beside it, when there is one ([`ModelJoins::read`]).
///
/// # Errors
/// A human-readable message if the file cannot be read or is not a protocol
/// manifest.
pub fn load_protocol_offline(spec_path: &str) -> Result<ProtocolInputs, String> {
    let text = std::fs::read_to_string(spec_path).map_err(|e| format!("read {spec_path}: {e}"))?;
    if !brightfield_protocol::is_protocol_manifest(&text) {
        return Err(format!("{spec_path} is not a protocol manifest"));
    }
    let manifest = brightfield_protocol::parse_manifest_str(&text)
        .map_err(|e| format!("protocol parse error: {e}"))?;
    let dir = Path::new(spec_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let sources = brightfield_protocol::graph::load_model_sources(&manifest, dir);
    let mut inputs = inputs_from(&manifest, &sources);
    inputs.manifest_dir = Some(dir.to_path_buf());
    inputs.model_joins = ModelJoins::read(dir);
    inputs.add_chart_files(&crate::chart_files::chart_files_in(dir, None));
    Ok(inputs)
}

/// Load a Protocol folder through arc's own reading ([`arc::spec::read_protocol`]),
/// without running any step or writing to the folder.
///
/// Builds the four graphs from [`brightfield_protocol::build_graph_from_reading`]
/// (keeping the existing CTE fold over model files on disk), attaches any model
/// joins and chart files beside the manifest, and adopts the newest run record
/// in `dir` when one matches.
///
/// # Errors
/// Arc's own refusal text when `arc::spec::read_protocol` refuses the folder,
/// or the manifest error if `arcform.yaml` cannot be loaded.
pub fn load_protocol_through_arc(
    dir: &Path,
    duckdb: Option<&Path>,
) -> Result<ProtocolInputs, String> {
    load_protocol_through_arc_with_typed(dir, duckdb, &[])
}

/// [`load_protocol_through_arc`], with `typed`, the steps kept in the window
/// and not yet recorded, laid out after the folder's own in the order given.
///
/// arc has not read a step no file holds, so each is added to its reading as
/// the one statement it will be recorded as: a `CREATE` of the step's table
/// from the tables the step reads ([`crate::typed_sql::TypedStep::reads`]).
/// They are named in [`ProtocolInputs::typed`], so the spine marks them not
/// recorded and a run's record is compared with the steps less them. Once
/// recorded, a step is read by arc as any other.
///
/// # Errors
///
/// As [`load_protocol_through_arc`].
pub fn load_protocol_through_arc_with_typed(
    dir: &Path,
    duckdb: Option<&Path>,
    typed: &[crate::typed_sql::TypedStep],
) -> Result<ProtocolInputs, String> {
    let options = arc::spec::ReadOptions {
        duckdb: duckdb.map(Path::to_path_buf),
    };
    // A step whose operator this Brightfield's arc does not know is read past, so a Protocol
    // written for a newer arc opens restricted rather than not at all.
    let mut reading =
        crate::unknown_operator::read_protocol(dir, &options).map_err(|e| e.to_string())?;
    let mut manifest = crate::unknown_operator::load_manifest(dir).map_err(|e| e.to_string())?;
    let sources = brightfield_protocol::graph::load_model_sources(&manifest, dir);
    for step in typed {
        manifest
            .steps
            .push(crate::one_step::typed_manifest_step(&step.name)?);
        add_kept_step(&mut reading, step);
    }
    let graph_full = brightfield_protocol::build_graph_from_reading(&manifest, &reading);
    let mut inputs = inputs_from_graph(
        manifest.name.clone(),
        graph_full,
        &manifest_sql(&sources),
        Some(reading),
    );
    inputs.manifest_dir = Some(dir.to_path_buf());
    inputs.model_joins = ModelJoins::read(dir);
    inputs.add_chart_files(&crate::chart_files::chart_files_in(dir, None));
    inputs.typed = typed.iter().map(|t| (t.name.clone(), t.rows)).collect();
    inputs.adopt_newest_run(dir, &manifest.name);
    Ok(inputs)
}

/// Add the kept step `step` to `reading` as arc will read it once recorded:
/// a SQL step of one statement that creates the step's table from the tables
/// it reads.
fn add_kept_step(reading: &mut arc::spec::ProtocolReading, step: &crate::typed_sql::TypedStep) {
    use arc::spec::{AssetReading, Declared, StatementReading, StepKind, StepReading};
    let table = step.name.to_lowercase();
    let mut reads: Vec<String> = step.reads.iter().map(|t| t.to_lowercase()).collect();
    reads.sort();
    reads.dedup();
    // Before the hooks arc lists after the pipeline's steps, as a step of the
    // pipeline is.
    let at = reading
        .steps
        .iter()
        .rposition(|s| s.kind != StepKind::Hook)
        .map_or(0, |last| last + 1);
    reading.steps.insert(
        at,
        StepReading {
            name: step.name.clone(),
            kind: StepKind::Sql,
            operator: None,
            statements: vec![StatementReading {
                index: 1,
                line: 1,
                byte_range: None,
                reads: reads.clone(),
                creates: vec![table.clone()],
                changes: Vec::new(),
                internal: Vec::new(),
                read_by: "brightfield".to_string(),
                unread: None,
            }],
            reads,
            creates: vec![table.clone()],
            changes: Vec::new(),
            sources: Vec::new(),
            depends_on: Declared::Absent,
            produces: Declared::Absent,
        },
    );
    if !reading.assets.iter().any(|a| a.name == table) {
        reading.assets.push(AssetReading {
            name: table,
            kind: "table".to_string(),
            created_by: vec![step.name.clone()],
            changed_by: Vec::new(),
        });
        reading.assets.sort_by(|a, b| a.name.cmp(&b.name));
    }
}

/// The same load over manifest **text** and its models' text, rather than a
/// directory on disk.
///
/// What it exists for: the crosswalk starting point in [`crate::starts`] is
/// `include_str!`-ed into the binary, models and all, so there is no directory
/// to read them out of — and resolving `examples/` against the working
/// directory would give a start that works from the repo root and nowhere
/// else.
///
/// `models` maps each `sql:` step's model path — exactly as the manifest
/// spells it — to that model's SQL.
///
/// **A model the manifest names and this map does not carry is an error**, not
/// a degradation. [`brightfield_protocol::graph::load_model_sources`] degrades
/// an unreadable *file* to an opaque chip because a file on a user's disk can
/// legitimately be missing; nothing here can. Every source is `include_str!`-ed
/// at compile time, so the only way one is absent is a key spelled differently
/// from the manifest — and the damage is quiet: the steps sheet is unchanged,
/// every affected step degrades to a chip, and a third of the crosswalk's
/// lineage silently stops being drawn. The front door would go on offering a
/// button that resolves to a render missing the thing it is for.
///
/// # Errors
///
/// A message if the text is not a protocol manifest, does not parse as one, or
/// names a `sql:` model that is not in `models`.
pub fn load_protocol_str(text: &str, models: &[(&str, &str)]) -> Result<ProtocolInputs, String> {
    if !brightfield_protocol::is_protocol_manifest(text) {
        return Err("not a protocol manifest".to_string());
    }
    let manifest = brightfield_protocol::parse_manifest_str(text)
        .map_err(|e| format!("protocol parse error: {e}"))?;
    Ok(load_manifest(
        &manifest,
        &embedded_sources(&manifest, models)?,
    ))
}

/// The models of `manifest`'s `sql:` steps, each looked up in `models` by the
/// path the manifest spells it with: what [`load_manifest`] is handed for a
/// manifest whose models are text rather than files.
///
/// # Errors
///
/// A message naming each model the manifest names and `models` does not
/// carry, for the reason [`load_protocol_str`] gives.
pub(crate) fn embedded_sources(
    manifest: &brightfield_protocol::Manifest,
    models: &[(&str, &str)],
) -> Result<BTreeMap<StepId, Result<String, String>>, String> {
    let mut missing: Vec<&str> = Vec::new();
    let sources: BTreeMap<StepId, Result<String, String>> = manifest
        .steps
        .iter()
        .filter_map(|step| {
            let model = step.sql.as_ref()?;
            let source = match models.iter().find(|(name, _)| name == model) {
                Some((_, sql)) => Ok((*sql).to_string()),
                None => {
                    missing.push(model);
                    Err(format!("{model}: not embedded"))
                }
            };
            Some((step.name.clone(), source))
        })
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{} names {} model(s) no embedded source was found for: {}",
            manifest.name,
            missing.len(),
            missing.join(", ")
        ));
    }
    Ok(sources)
}

/// Load a manifest already parsed, with each `sql:` step's model text keyed by
/// the step's name: the load [`load_protocol_str`] and
/// [`load_protocol_offline`] end in, for a caller that has added steps to the
/// manifest no text spells.
#[must_use]
pub(crate) fn load_manifest(
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> ProtocolInputs {
    inputs_from(manifest, sources)
}

/// Load an emitted **Protocol+Run contract** into [`ProtocolInputs`] — a
/// Protocol that has run, with each step's real state on it.
///
/// # What this is, and what it is not
///
/// It is not an execution engine and it does not make a manifest runnable.
/// Brightfield invokes no operator, and running a Protocol belongs to `arc`.
/// What brightfield has always been able to *read* is the artefact a run
/// emits, and until this
/// existed nothing in the shell built a document from one: `statuses`,
/// `assets` and `steps` were empty on every input the binary could open, so
/// every surface that exists to report a run reported the same nothing.
///
/// The four derived graphs are built exactly as the private `inputs_from` builds
/// them from a manifest, in the same order and for the same reasons — the explode
/// before the collapse, the contraction last — because the fold rules are
/// about the graph's shape and not about where the graph came from. What
/// differs is the source of the SQL the CTE explode reads: a manifest has
/// `models/*.sql` beside it, and a contract carries each `sql` step's text on
/// the step itself.
///
/// # Errors
///
/// If `bytes` are not a structurally valid contract, or carry a
/// `contract_version` outside the family this build reads.
pub fn load_contract_str(bytes: &[u8]) -> Result<ProtocolInputs, String> {
    let view = brightfield_protocol::view_from_contract_bytes(bytes)
        .map_err(|e| format!("contract error: {e}"))?;
    let graph_full = view.graph.clone();
    let graph_collapsed = collapse_families(&graph_full);
    // The SQL each step ran, off the contract's own step records — the input
    // `manifest_sql` derives from a manifest's model files. A step with no SQL
    // (an `op`, a `command`) is skipped, which is what the manifest path's
    // `filter_map` over `step.sql` does too.
    let sql_by_step: BTreeMap<StepId, String> = view
        .steps
        .iter()
        .filter_map(|(name, step)| step.sql_text.clone().map(|sql| (name.clone(), sql)))
        .collect();
    let graph_exploded = collapse_families(&explode_ctes(&graph_full, &sql_by_step));
    let graph_contracted = brightfield_protocol::contract_chains(&graph_collapsed);
    Ok(ProtocolInputs {
        protocol: view.graph.protocol.clone(),
        graph_collapsed,
        graph_full,
        graph_exploded,
        graph_contracted,
        statuses: view.seam_statuses(),
        assets: view.assets.clone(),
        steps: view.steps.clone(),
        run: Some(view.run.clone()),
        run_is_preview: false,
        previous_measures: BTreeMap::new(),
        // From the view, not synthesised from the seams: `StepsSheet::from_view`
        // carries the status and live columns a run recorded, where the manifest
        // path's `synth_sheet_rows` leaves both at their unrun default.
        // `the_run_start_draws_the_contract_it_ships` compares this column with
        // the contract's own states.
        sheet_rows: StepsSheet::from_view(&view).rows().to_vec(),
        columns: Vec::new(),
        tiles: Vec::new(),
        table: None,
        source: None,
        generated: None,
        folder_refused: None,
        reading_refused: None,
        typed: BTreeMap::new(),
        model_joins: None,
        edits: EditOverlay::default(),
        reading: None,
        marks: BTreeMap::new(),
        manifest_dir: None,
    })
}

/// The word for a Protocol no run stands behind.
///
/// One constant read by both carriers of the state: `status_word` gives it for
/// a step whose [`SeamStatus`] is `NotRun`, and [`ProtocolModel::last_run_word`]
/// gives it for a document whose [`ProtocolModel::run`] is `None`. The strip
/// and the spine therefore spell the absence of a run the same way without
/// either quoting the other's literal.
pub const NOT_RUN: &str = "not run";

/// The word a step's row in the spine carries in place of its run state while
/// the step is made from typed SQL and in no file yet.
pub const NOT_RECORDED: &str = "not recorded";

/// What the ledger's strip says a run came to.
///
/// The contract's own vocabulary rather than a second one coined here, and
/// `Unknown` is drawn as what it is — a contract this reader does not
/// recognise the outcome of — rather than folded into a failure or into a
/// success.
#[must_use]
pub fn outcome_word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Success => "success",
        Outcome::Error => "failed",
        Outcome::Partial => "partial",
        Outcome::Unknown => "unrecognised",
    }
}

/// Derive the panel's inputs from a parsed manifest and its models' sources —
/// the half both loaders share, so a start that ships inside the binary and a
/// manifest read off disk produce the same graph by construction rather than
/// by two spellings agreeing.
fn inputs_from(
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> ProtocolInputs {
    let graph_full = brightfield_protocol::graph::build_graph(manifest, sources);
    inputs_from_graph(
        manifest.name.clone(),
        graph_full,
        &manifest_sql(sources),
        None,
    )
}

fn inputs_from_graph(
    protocol: String,
    graph_full: AssetGraph,
    sql_by_step: &BTreeMap<StepId, String>,
    reading: Option<arc::spec::ProtocolReading>,
) -> ProtocolInputs {
    let graph_collapsed = collapse_families(&graph_full);
    // EXPLODE, THEN COLLAPSE — the order is load-bearing, not a preference.
    //
    // A CTE node carries the step that declared it, and `collapse_families`
    // retains every node whose step is a family member, so exploding first and
    // collapsing after is closed: the CTEs of a family member survive the
    // collapse with the rest of that member's assets.
    //
    // The other order is broken by construction. A family TILE carries no step
    // at all, so a CTE declared inside a collapsed step has nothing to resolve
    // its producing relation against, and the explode would skip it silently —
    // an empty fold rather than a visible failure. Composing the two the wrong
    // way round is the one bug this line cannot show on the crosswalk (whose
    // only CTE-bearing step is outside every family), so it is asserted in
    // `explode_then_collapse_keeps_the_ctes` rather than left to the surface.
    let graph_exploded = collapse_families(&explode_ctes(&graph_full, sql_by_step));
    // CONTRACT LAST — after the explode and after the collapse, and that is the
    // same kind of fact as the line above rather than a preference.
    //
    // `explode_ctes` resolves what a CTE body reads against the relation-shaped
    // nodes of the graph it is handed. A contraction that had already absorbed
    // one of those relations leaves the explode nothing to wire from: the CTE
    // box is still drawn, its input comes from nowhere, and the direct edge it
    // should have re-routed is still there — the wrong-order failure of the
    // line above, one pass further along. Asserted in
    // `contracting_before_the_explode_orphans_the_ctes`, because the crosswalk
    // cannot show it either: the relation its one CTE-bearing step reads is a
    // fan-in, so no chain touches it and both orders are pixel-identical there.
    let graph_contracted = brightfield_protocol::contract_chains(&graph_collapsed);
    let sheet_rows = synth_sheet_rows(&graph_full);
    ProtocolInputs {
        protocol,
        graph_collapsed,
        graph_full,
        graph_exploded,
        graph_contracted,
        statuses: BTreeMap::new(),
        assets: BTreeMap::new(),
        steps: BTreeMap::new(),
        // A manifest is a declaration: there is no run behind it, which is what
        // the `(no run)` disclosure on the shipped start's own button says out
        // loud before the click.
        run: None,
        run_is_preview: false,
        previous_measures: BTreeMap::new(),
        sheet_rows,
        // A manifest declares relations, not columns: nothing here profiled a
        // table, so the outline lists assets alone. The data-file path fills
        // these in afterwards — `crate::one_step::OneStepProtocol::inputs`.
        columns: Vec::new(),
        tiles: Vec::new(),
        table: None,
        source: None,
        generated: None,
        folder_refused: None,
        reading_refused: None,
        typed: BTreeMap::new(),
        model_joins: None,
        edits: EditOverlay::default(),
        marks: reading
            .as_ref()
            .map(brightfield_protocol::marks::step_marks)
            .unwrap_or_default(),
        reading,
        manifest_dir: None,
    }
}

/// The outline row id for one column of `table`.
///
/// A `column.` prefix over the table's own dotted id, so it can never collide
/// with an asset id — every one of those is `asset.`, `file.`, `source.` or
/// `stmt.` — and so a reader of a logged id can tell which of the two it is.
#[must_use]
pub fn column_row_id(table: &AssetId, column: &str) -> AssetId {
    format!("column.{table}.{column}")
}

// ---------------------------------------------------------------------------
// The spine: the Protocol as an ordered list of what it reads, does and makes
// ---------------------------------------------------------------------------

/// One way of looking at a tabular node.
///
/// **One today: the grid**, the node listed as rows, which any tabular node
/// has. The dashboard is not one: it carries a mosaic spec of its own, so it is
/// a node of the graph — [`AssetKind::Dashboard`] — listed in the spine as an
/// asset and put on the canvas as [`crate::window::CanvasHolds::Dashboard`].
/// A view is a way of looking at a node; a dashboard is a thing read from one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeView {
    /// The node listed as rows.
    Grid,
}

impl NodeView {
    /// Every view a node has, in the order the spine lists them.
    pub const ALL: [Self; 1] = [Self::Grid];

    /// The word the spine draws for this view.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Grid => "grid",
        }
    }

    /// The view `label` names, or `None` for a word that is not one.
    ///
    /// [`Self::label`]'s inverse, and it exists because the graph's chips are
    /// laid out by `brightfield_protocol::layout` from **words** — that crate
    /// has no view type and should not grow one for two strings — so a click
    /// resolved against a chip rectangle comes back holding the word and has to
    /// be read back into a view here.
    /// `every_view_reads_back_from_the_word_the_chip_carries` walks
    /// [`Self::ALL`] through both directions.
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.label() == label)
    }

    /// The words a node's chips carry, in the order they are drawn — the same
    /// order the spine lists the view rows in.
    ///
    /// The one place the graph's chips and the rail's rows are declared from,
    /// so a third view added to [`Self::ALL`] reaches both.
    #[must_use]
    pub fn chip_labels() -> Vec<String> {
        Self::ALL
            .into_iter()
            .map(|view| view.label().to_string())
            .collect()
    }
}

/// What a spine row's marker says about the thing that row names.
///
/// **Existence, not run status.** A step's run state is carried in words at the
/// trailing end of its own row (`sql · not run`), so a marker that repeated it
/// would be a second spelling of one fact. What the marker answers instead is
/// the question a reader asks of a list like this — *is this thing there yet* —
/// and its answers are the ways a Protocol can be part-built: not made yet,
/// or not in any file yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineMarker {
    /// The thing exists: an asset the Protocol reads off disk, an asset a run
    /// materialised or left in place by skipping its step as current, a
    /// dashboard Brightfield composed, or a step that ran to success.
    Filled,
    /// The thing does not exist yet: a step that has not run to success, or an
    /// asset nothing has materialised.
    Hollow,
    /// The thing is in no file yet: a step made from typed SQL and not saved,
    /// and the table it makes. Drawn as the grid foot's own dot for a view no
    /// file records, `crate::grid_foot::paint_unrecorded_dot`, so one mark
    /// means one thing in both places.
    Unrecorded,
    /// No marker — a caption, a view of a node, a column of a table.
    None,
}

/// Which band of the navigator rail's Protocol pane a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineRole {
    /// A caption naming the band under it.
    Caption,
    /// An asset the Protocol reads or makes.
    Asset,
    /// The step that stands between one asset and the next.
    Step,
    /// One view of the node above it.
    View,
    /// One column of the table.
    Column,
    /// The model step: the joins a Protocol's model makes between its tables,
    /// listed under the tables it joins.
    Model,
    /// The heading the sources with no join are listed under, after the model
    /// step.
    Unjoined,
}

/// **The joins a Protocol's model makes between its tables**: what the spine
/// leads with ([`ProtocolModel::spine_with_joins`]).
///
/// Read from the model file a Protocol of several sources keeps beside its
/// manifest ([`ModelJoins::read`]). A Protocol with no model file has none,
/// and its spine keeps the outline's order, as one whose model makes no join
/// does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelJoins {
    /// The model's tables, each a table one of the Protocol's steps makes, in
    /// the model's order.
    pub tables: Vec<String>,
    /// Each join, as the table it reads from and the table it finds a row in:
    /// one entry per join, so two joins between the same pair of tables are
    /// two entries.
    pub joins: Vec<(String, String)>,
}

impl ModelJoins {
    /// The joins `model` makes: each relationship but a possible join dovetail
    /// proposed and nobody has decided, which the model pane offers for review
    /// rather than counting as made.
    #[must_use]
    pub fn of(model: &brightfield_ossie::Model) -> Self {
        Self {
            tables: model.datasets.iter().map(|d| d.name.clone()).collect(),
            joins: model
                .relationships
                .iter()
                .filter(|r| !brightfield_ossie::is_proposal(r))
                .map(|r| (r.from.clone(), r.to.clone()))
                .collect(),
        }
    }

    /// The joins of the model file in the Protocol folder `dir`, when it holds
    /// one Brightfield reads.
    #[must_use]
    pub fn read(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(crate::discovery::MODEL_FILE)).ok()?;
        brightfield_ossie::read(&text).ok().map(|m| Self::of(&m))
    }
}

/// The spine with the curves its gutter draws: [`ProtocolModel::spine_with_joins`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spine {
    /// The rows, in the order the pane lists them.
    pub rows: Vec<SpineRow>,
    /// One curve per join between two tables the spine lists: the index in
    /// [`Self::rows`] of the row of the table the join reads from, then of the
    /// table it finds a row in. Empty when the spine keeps the outline's order.
    pub join_curves: Vec<(usize, usize)>,
}

/// One row of the Protocol pane's spine, before anything has drawn it.
///
/// Derived by [`ProtocolModel::spine`], which is where the ordering rule lives:
/// the assets in outline order, each preceded by the step that produces it, and
/// a node's views listed under it — and, on a Protocol whose model joins its
/// tables, each table's rows moved so the joined tables lead
/// ([`ProtocolModel::spine_with_joins`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SpineRow {
    /// What the row is called — an asset's label, a step's name, a view's word.
    pub label: String,
    /// What the row is, in words: `file`, `table`, `dashboard`,
    /// `sql · not run`, `view`. The list draws [`Self::output`] at the row's
    /// trailing end and the state as a mark, so this is the model's account
    /// of the row rather than text the list draws.
    pub kind: String,
    /// How far the row is indented: `0` for an asset or a step, `1` for a view
    /// of the asset above it.
    pub depth: u8,
    /// The marker at the row's leading end.
    pub marker: SpineMarker,
    /// Which band the row belongs to.
    pub role: SpineRole,
    /// Whether this row is the current selection — the cursor fill and its
    /// bar, and never the on-canvas bar.
    pub selected: bool,
    /// The asset a click addresses: the asset itself on an asset row — a
    /// dashboard's own node on a dashboard's row — the node a view belongs to
    /// on a view row, `None` on a step row.
    pub id: Option<AssetId>,
    /// The view a click puts on the canvas, on a view row.
    pub view: Option<NodeView>,
    /// Whether the row is drawn struck through: the step is removed and the
    /// removal not yet saved, on the step's row and the rows of what it makes.
    pub struck: bool,
    /// The step's state, on a step row: the fact [`Self::kind`] spells in
    /// words, as the state the spine's mark draws. `None` on the other rows.
    pub state: Option<SpineState>,
    /// What the row's thing produced: a table's row count, or how many tables
    /// a step that ran made. `None` on a row whose thing a run has not measured.
    pub output: Option<String>,
    /// When the step ran within the run and how long it took, on a step row
    /// whose record measured it.
    pub timing: Option<Timing>,
    /// The fold control, on a parameterised family's row while it is folded
    /// and on the first row of its members while it is unfolded.
    pub fold: Option<SpineFold>,
    /// Where the row sits in the gutter that draws the graph's edges.
    pub lanes: Lanes,
    /// On a step row, what the step lacks against the open standard and how
    /// to fix it, one sentence per mark ([`StepMark::words`]). The row draws a
    /// warning flag after its name and says these on hover. Empty on a row
    /// that is not a step and on a step that meets the standard.
    pub marks: Vec<String>,
    /// The words the list draws for the row's name, when they are not
    /// [`Self::label`].
    ///
    /// Used in two cases:
    /// - A step row whose name is the name of the table it makes, as a typed
    ///   SQL step's is, draws the step's kind (`sql`), the way the load step
    ///   reads `load` above its table, so the step and its table do not read
    ///   as one name listed twice.
    /// - A file row whose label starts with `./` (the prefix a manifest adds
    ///   to mark a path-like `depends_on` entry) drops that leading `./` for
    ///   display so long file names fit the navigator rail without spending
    ///   two characters on syntax.
    ///
    /// [`Self::label`] stays the step's or asset's own name, which is what
    /// identifies it.
    pub shown: Option<String>,
}

/// Core identity and display fields for constructing a [`SpineRow`] before
/// run state, output, timing, fold, and lane geometry are attached.
struct PlainSpineRow {
    label: String,
    kind: String,
    depth: u8,
    marker: SpineMarker,
    role: SpineRole,
    selected: bool,
    id: Option<AssetId>,
    view: Option<NodeView>,
    struck: bool,
}

impl SpineRow {
    /// The words the list draws for the row's name.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.shown.as_deref().unwrap_or(&self.label)
    }

    /// A row with no state, output, timing, fold or lanes, which the spine
    /// fills in afterwards where they apply.
    fn plain(row: PlainSpineRow) -> Self {
        Self {
            label: row.label,
            kind: row.kind,
            depth: row.depth,
            marker: row.marker,
            role: row.role,
            selected: row.selected,
            id: row.id,
            view: row.view,
            struck: row.struck,
            state: None,
            output: None,
            timing: None,
            fold: None,
            lanes: Lanes::default(),
            marks: Vec::new(),
            shown: None,
        }
    }
}

/// Display text for a file row whose label starts with `./`, dropping the
/// manifest's leading `./` prefix so long file names fit the navigator rail.
/// Returns `None` when `label` has no leading `./` or is empty after stripping
/// it (`file_rows_drop_leading_dot_slash_for_display_only`).
fn file_row_shown(label: &str) -> Option<String> {
    let plain = label.trim_start_matches("./");
    (!plain.is_empty() && plain.len() < label.len()).then(|| plain.to_string())
}

/// `n` rows, written as a spine row's output: `1 row`, `19,028 rows`.
fn rows_output(n: u64) -> String {
    if n == 1 {
        "1 row".to_string()
    } else {
        format!("{} rows", crate::column_header::thousands(n))
    }
}

/// Fill in the gutter's lanes for `rows`, the spine of `graph`.
///
/// Each asset row, step row and the model step's row is a node. A step row stands above the
/// asset it makes, so an edge runs from each asset to the step row of an asset
/// made from it, and from each step row down to its asset; an asset with no
/// step row of its own is reached directly.
fn fill_lanes(graph: &AssetGraph, rows: &mut [SpineRow]) {
    let mut asset_row: BTreeMap<&AssetId, usize> = BTreeMap::new();
    for (at, row) in rows.iter().enumerate() {
        if row.role == SpineRole::Asset {
            if let Some(id) = &row.id {
                asset_row.entry(id).or_insert(at);
            }
        }
    }
    let step_row = |at: usize| {
        if at == 0 || rows[at - 1].role != SpineRole::Step {
            return None;
        }
        let produces_asset = rows[at]
            .id
            .as_ref()
            .and_then(|id| graph.nodes.get(id))
            .is_some_and(|node| node.step.as_deref() == Some(rows[at - 1].label.as_str()));
        produces_asset.then_some(at - 1)
    };
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for &at in asset_row.values() {
        if let Some(step) = step_row(at) {
            edges.push((step, at));
        }
    }
    for edge in &graph.edges {
        let (Some(&from), Some(&to)) = (asset_row.get(&edge.from), asset_row.get(&edge.to)) else {
            continue;
        };
        edges.push((from, step_row(to).unwrap_or(to)));
    }
    let nodes: Vec<Option<usize>> = rows
        .iter()
        .enumerate()
        .map(|(at, row)| {
            matches!(
                row.role,
                SpineRole::Asset | SpineRole::Step | SpineRole::Model
            )
            .then_some(at)
        })
        .collect();
    for (row, lanes) in rows
        .iter_mut()
        .zip(crate::spine::lanes(nodes.len(), &nodes, &edges))
    {
        row.lanes = lanes;
    }
}

/// The separator a caption row puts between its clauses.
///
/// Wider than the separator a step row's kind uses, because a caption is read
/// as a set of fields rather than as a phrase — the space is what makes the
/// band's name and its count read as two things rather than as one run-on line.
const CAPTION_SEPARATOR: &str = "   \u{b7}   ";

/// The nodes of `graph` a grid can list — each tabular node, in id order.
///
/// Where the spine's view rows and the graph's view chips are both declared
/// from, so a node that has a `grid` row has a `grid` chip and the other way
/// round.
fn viewable_nodes(graph: &AssetGraph) -> impl Iterator<Item = &AssetId> {
    graph
        .nodes
        .iter()
        .filter(|(_, node)| node.kind.is_tabular())
        .map(|(id, _)| id)
}

/// A caption row's text: its clauses, separated.
pub(crate) fn caption(clauses: &[&str]) -> String {
    clauses.join(CAPTION_SEPARATOR)
}

/// The model step row's label.
pub const MODEL_STEP: &str = "model";

/// The first clause of the heading the sources with no join are listed under.
pub const UNJOINED_HEADING: &str = "NO JOIN";

/// One asset's rows on the spine, before [`model_first`] orders them: the step
/// that produced it, the asset's own row, and its views.
struct SpineUnit {
    /// The asset.
    node: AssetId,
    /// What the asset's own row is called.
    label: String,
    /// Whether the asset is a table, as each of a model's tables is.
    tabular: bool,
    /// Where the asset's own row is in [`Self::rows`].
    at: usize,
    /// The rows, in the order the spine lists them.
    rows: Vec<SpineRow>,
}

/// The model step's row: the joins the model makes, counted.
pub(crate) fn model_step_row(joins: usize) -> SpineRow {
    let mut row = SpineRow::plain(PlainSpineRow {
        label: MODEL_STEP.to_string(),
        kind: format!("model \u{b7} {}", counted(joins, "join")),
        depth: 0,
        // The model is in its file from the moment a join is made, so it is
        // drawn as a thing that is there.
        marker: SpineMarker::Filled,
        role: SpineRole::Model,
        selected: false,
        id: None,
        view: None,
        struck: false,
    });
    row.output = Some(counted(joins, "join"));
    row
}

/// The heading over the sources with no join: how many there are.
fn unjoined_row(sources: usize) -> SpineRow {
    SpineRow::plain(PlainSpineRow {
        label: caption(&[UNJOINED_HEADING, &counted(sources, "source")]),
        kind: String::new(),
        depth: 0,
        marker: SpineMarker::None,
        role: SpineRole::Unjoined,
        selected: false,
        id: None,
        view: None,
        struck: false,
    })
}

/// The tables `joins` joins, in the order the spine leads with them: breadth
/// first from the table with the most joins, ties broken by name, each table's
/// neighbours in name order, and again from the next such table for a group
/// joined to none of the tables already listed.
fn join_order<'a>(joins: &[(&'a str, &'a str)]) -> Vec<&'a str> {
    let mut degree: BTreeMap<&'a str, usize> = BTreeMap::new();
    let mut next: BTreeMap<&'a str, BTreeSet<&'a str>> = BTreeMap::new();
    for &(from, to) in joins {
        *degree.entry(from).or_default() += 1;
        *degree.entry(to).or_default() += 1;
        next.entry(from).or_default().insert(to);
        next.entry(to).or_default().insert(from);
    }
    let mut order = Vec::with_capacity(degree.len());
    let mut seen: BTreeSet<&'a str> = BTreeSet::new();
    while let Some(start) = degree
        .iter()
        .filter(|(table, _)| !seen.contains(*table))
        .max_by(|(a, da), (b, db)| da.cmp(db).then(b.cmp(a)))
        .map(|(table, _)| *table)
    {
        seen.insert(start);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(table) = queue.pop_front() {
            order.push(table);
            for &neighbour in next.get(table).into_iter().flatten() {
                if seen.insert(neighbour) {
                    queue.push_back(neighbour);
                }
            }
        }
    }
    order
}

/// `node` and every asset of `parents` it is made from.
fn lineage<'a>(
    parents: &BTreeMap<&'a AssetId, Vec<&'a AssetId>>,
    node: &'a AssetId,
) -> BTreeSet<&'a AssetId> {
    let mut seen = BTreeSet::from([node]);
    let mut stack = vec![node];
    while let Some(at) = stack.pop() {
        for &parent in parents.get(at).into_iter().flatten() {
            if seen.insert(parent) {
                stack.push(parent);
            }
        }
    }
    seen
}

/// The spine of `units`, led by the tables `model` joins: the order
/// [`ProtocolModel::spine_with_joins`] gives, and the reasons for it.
fn model_first(graph: &AssetGraph, units: Vec<SpineUnit>, model: &ModelJoins) -> Spine {
    // The unit of each of the model's tables the spine lists.
    let table_unit: BTreeMap<&str, usize> = model
        .tables
        .iter()
        .filter_map(|table| {
            units
                .iter()
                .position(|u| u.tabular && u.label == *table)
                .map(|at| (table.as_str(), at))
        })
        .collect();
    let joins: Vec<(&str, &str)> = model
        .joins
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .filter(|(from, to)| {
            from != to && table_unit.contains_key(from) && table_unit.contains_key(to)
        })
        .collect();
    if joins.is_empty() {
        return Spine {
            rows: units.into_iter().flat_map(|u| u.rows).collect(),
            join_curves: Vec::new(),
        };
    }
    let joined = join_order(&joins);
    let mut loose: Vec<(usize, &str)> = table_unit
        .iter()
        .filter(|(table, _)| !joined.contains(*table))
        .map(|(table, &at)| (at, *table))
        .collect();
    loose.sort_unstable();
    let blocks: Vec<&str> = joined
        .iter()
        .copied()
        .chain(loose.iter().map(|&(_, table)| table))
        .collect();

    // Where each unit goes, as a rank in the order the spine lists them: each
    // joined table's own rows first, then the rows after the model step, then
    // each source with no join, then the rows that read one of those.
    let after_model = joined.len();
    let rank_of_block = |block: usize| {
        if block < after_model {
            block
        } else {
            block + 1
        }
    };
    let last = blocks.len() + 1;
    let ranks: Vec<usize> = {
        let mut parents: BTreeMap<&AssetId, Vec<&AssetId>> = BTreeMap::new();
        for edge in &graph.edges {
            parents.entry(&edge.to).or_default().push(&edge.from);
        }
        let unit_of: BTreeMap<&AssetId, usize> = units
            .iter()
            .enumerate()
            .map(|(at, u)| (&u.node, at))
            .collect();
        let mut ranks: Vec<Option<usize>> = vec![None; units.len()];
        // A table's own rows: what it is made from, the first table listed
        // taking an asset two are made from.
        for (block, table) in blocks.iter().enumerate() {
            for node in lineage(&parents, &units[table_unit[table]].node) {
                if let Some(&at) = unit_of.get(node) {
                    ranks[at].get_or_insert(rank_of_block(block));
                }
            }
        }
        let tables: BTreeSet<&AssetId> = table_unit.values().map(|&at| &units[at].node).collect();
        // The rest, in the outline's order, which lists what an asset is made
        // from before it, so each one's ancestors are placed already.
        for at in 0..units.len() {
            if ranks[at].is_some() {
                continue;
            }
            let node = &units[at].node;
            let ancestors: Vec<&AssetId> = lineage(&parents, node)
                .into_iter()
                .filter(|a| *a != node)
                .collect();
            let highest = ancestors
                .iter()
                .filter_map(|a| unit_of.get(a).and_then(|&u| ranks[u]))
                .max();
            let rank = if ancestors.iter().any(|a| tables.contains(a)) {
                // Made from a table of the model: after the model step, or
                // after every source with no join when it reads one of those.
                match highest.map_or(after_model, |h| h.max(after_model)) {
                    rank if rank > after_model && rank < last => last,
                    rank => rank,
                }
            } else {
                // Made beside a table from what that table is made from, such
                // as the failed-rows table: with those rows.
                highest.unwrap_or(after_model)
            };
            ranks[at] = Some(rank);
        }
        ranks
            .into_iter()
            .map(|r| r.unwrap_or(after_model))
            .collect()
    };

    let table_of: BTreeMap<usize, &str> = table_unit.iter().map(|(t, &at)| (at, *t)).collect();
    let mut placed: Vec<Vec<(usize, SpineUnit)>> = (0..=last).map(|_| Vec::new()).collect();
    for (at, unit) in units.into_iter().enumerate() {
        placed[ranks[at]].push((at, unit));
    }
    let mut rows: Vec<SpineRow> = Vec::new();
    let mut table_row: BTreeMap<&str, usize> = BTreeMap::new();
    for (rank, group) in placed.into_iter().enumerate() {
        if rank == after_model {
            rows.push(model_step_row(joins.len()));
        }
        if rank == after_model + 1 && !loose.is_empty() {
            rows.push(unjoined_row(loose.len()));
        }
        for (at, unit) in group {
            if let Some(table) = table_of.get(&at) {
                table_row.insert(*table, rows.len() + unit.at);
            }
            rows.extend(unit.rows);
        }
    }
    let join_curves = joins
        .iter()
        .map(|(from, to)| (table_row[from], table_row[to]))
        .collect();
    Spine { rows, join_curves }
}

/// `n` and its noun, pluralised — `1 step`, `9 columns`.
fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// What a step is, as a spine row names a step whose own name says nothing the
/// table under it does not: the operation it runs, or `sql`. `None` for a
/// command or a step the graph cannot read, which keep their names.
fn step_kind_name(graph: &AssetGraph, step: &StepId) -> Option<String> {
    match graph.seams.get(step).map(|seam| &seam.kind) {
        Some(SeamKind::Op { name, .. }) => Some(name.clone()),
        Some(SeamKind::Sql { .. }) => Some("sql".to_string()),
        Some(SeamKind::Command | SeamKind::Opaque) | None => None,
    }
}

/// The word a seam's kind is drawn as — the steps sheet's own vocabulary, so
/// one step named in two places is named the same way twice.
fn seam_kind_word(graph: &AssetGraph, step: &StepId) -> &'static str {
    match graph.seams.get(step).map(|seam| &seam.kind) {
        Some(SeamKind::Op { .. }) => "op",
        Some(SeamKind::Sql { .. }) => "sql",
        Some(SeamKind::Command) => "command",
        Some(SeamKind::Opaque) | None => "?",
    }
}

/// Synthesise the flat run-ordered step rows from the graph's seams — the S
/// sheet's content on the offline path (no `ContractView`; status is unrun).
fn synth_sheet_rows(graph: &AssetGraph) -> Vec<StepRow> {
    graph
        .seams
        .values()
        .map(|seam| {
            let (kind, detail) = match &seam.kind {
                SeamKind::Op { name, .. } => ("op", name.clone()),
                SeamKind::Sql { model } => ("sql", model.clone()),
                SeamKind::Command => ("command", String::new()),
                SeamKind::Opaque => ("?", String::new()),
            };
            StepRow {
                order: seam.index,
                name: seam.step.clone(),
                label: seam.step.clone(),
                kind,
                detail,
                // The offline path has no run behind it, so a step here is
                // unrun — and it says the words. An em dash said the same
                // thing in a spelling the status rail, the inspector and
                // `status_word` do not use, so the sheet a reader checks the
                // others against was the one surface spelling it differently.
                status: "not run",
                live_state: None,
                skip_reason: None,
                gate: seam.gate,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Key dispatch — routed through the brightfield-keys registry.
// ---------------------------------------------------------------------------

/// Build the Protocol-context keystroke → verb-longname table from the
/// `brightfield-keys` registry, so the binding definitions are the single source
/// of truth (not a map duplicated here). Keyed by the registry's keystroke
/// strings (`"h"`, `"z a"`, `"shift-s"`, …).
fn protocol_key_table() -> BTreeMap<String, &'static str> {
    let mut table = BTreeMap::new();
    for verb in brightfield_keys::registry::registry() {
        for spec in &verb.binding_specs {
            if spec.context == BindingContext::Protocol {
                table.insert(spec.keystrokes.to_string(), verb.longname);
            }
        }
    }
    table
}

/// The `remove-step` verb's longname: the registry's, spelled once here.
pub const REMOVE_STEP: &str = "remove-step";

/// The `open-sources-browser` verb's longname: the registry's, spelled once here.
pub const OPEN_SOURCES_BROWSER: &str = "open-sources-browser";

/// The `organise-joins` verb's longname: the registry's, spelled once here.
pub const ORGANISE_JOINS: &str = "organise-joins";

/// The keystrokes the registry binds `remove-step` to in the Protocol context,
/// which [`ProtocolModel::feed_events`] reads as a chord of two `d`s.
const REMOVE_STEP_KEYS: &str = "d d";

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

/// **The later steps that read what the step `step` makes in `graph`**, in the
/// order the Protocol runs them: each step through which an asset `step` makes
/// flows on. What [`ProtocolModel::readers_of`] answers over the graph it
/// draws, and what a Save asks again over the Protocol as it stands then.
#[must_use]
pub fn readers_in(graph: &AssetGraph, step: &str) -> Vec<String> {
    let made: BTreeSet<&AssetId> = graph
        .nodes
        .iter()
        .filter(|(_, node)| node.step.as_deref() == Some(step))
        .map(|(id, _)| id)
        .collect();
    let mut readers: BTreeSet<&StepId> = BTreeSet::new();
    for edge in graph.edges.iter().filter(|e| made.contains(&e.from)) {
        let reader = edge
            .via
            .as_ref()
            .or_else(|| graph.nodes.get(&edge.to).and_then(|n| n.step.as_ref()));
        if let Some(reader) = reader.filter(|r| r.as_str() != step) {
            readers.insert(reader);
        }
    }
    let mut readers: Vec<&StepId> = readers.into_iter().collect();
    readers.sort_by_key(|r| graph.seams.get(*r).map_or(usize::MAX, |s| s.index));
    readers.into_iter().cloned().collect()
}

/// The verbs that put the Outline's column on a channel of the hero's shelf,
/// each with its channel. Their keys are the registry's (`z x`, `z y`, `z c`),
/// read through `protocol_key_table` as the other Protocol bindings are; what
/// is declared here is which channel each verb names.
pub const PUT_COLUMN_VERBS: [(ShelfChannel, &str); 3] = [
    (ShelfChannel::X, "put-column-on-x"),
    (ShelfChannel::Y, "put-column-on-y"),
    (ShelfChannel::Colour, "put-column-on-colour"),
];

/// The channel `verb` puts the Outline's column on, or `None` for a verb that
/// is not one of [`PUT_COLUMN_VERBS`].
#[must_use]
pub fn put_column_channel(verb: &str) -> Option<ShelfChannel> {
    PUT_COLUMN_VERBS
        .iter()
        .find(|(_, v)| *v == verb)
        .map(|(channel, _)| *channel)
}

/// The second key of a `z` chord as the registry spells it — `Key::A` → `"a"`
/// in `"z a"`. Only the letters a `z` chord in the registry ends in.
fn chord_letter(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::A => "a",
        Key::X => "x",
        Key::Y => "y",
        Key::C => "c",
        _ => return None,
    })
}

/// Map an egui key press to the registry keystroke token it stands for in the
/// Protocol context (`Key::H` → `"h"`, shift+`S` → `"shift-s"`). `z` is handled
/// as the prefix of its chords by the caller, not here.
fn key_token(key: egui::Key, mods: egui::Modifiers) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::H => "h",
        Key::L => "l",
        Key::J => "j",
        Key::K => "k",
        Key::Y => "y",
        Key::Enter => "enter",
        Key::Escape => "escape",
        Key::S if mods.shift => "shift-s",
        Key::A if mods.shift_only() => "shift-a",
        Key::O if mods.is_none() => "o",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// ProtocolModel — the GPU-free interaction model (unit-tested).
// ---------------------------------------------------------------------------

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
    selected: Option<AssetId>,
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
    /// frame so the rail's highlight and the inspector's heading cannot name
    /// two different columns. The inspector's heading is a tile's, so a
    /// selected column with no tile is highlighted and has no heading.
    selected_column: Option<String>,
    /// The columns of a step's preview while the grid shows one in place of
    /// the held table's rows ([`Self::set_previewed_columns`]).
    previewed_columns: Option<(AssetId, Vec<String>)>,
    /// A column row the reader clicked, drained by the window and handed to
    /// the chart document. The outline cannot write the chart document itself
    /// — an item is handed its own document and no other — so the pick is
    /// recorded here and carried across after the frame.
    column_pick: Option<String>,
    /// **Whether the Outline's cursor is on a column's row** rather than on a
    /// spine row: a click on a column's row, or a column selected on the
    /// dashboard, puts it there, and a spine row selected by any gesture —
    /// a click, the jump, `h j k l`, a drill or a fold — takes it off. The
    /// column it is on is [`Self::selected_column`]. A column is put on a
    /// channel from here ([`Self::outline_column`]), so `z c` on a spine row
    /// puts no column, with or without one selected before it —
    /// `z_c_on_a_spine_row_changes_nothing`.
    on_column_row: bool,
    /// A column put on a channel from the Outline this frame — by `z` and the
    /// channel, by the palette or by a chip on its row — drained by the window,
    /// which keeps it on the hero's shelf. Recorded here for the reason
    /// [`Self::column_pick`] is: the outline cannot write the chart document.
    column_put: Option<(ShelfChannel, String)>,
    /// The list of a channel's columns, while a shelf cell is active. The
    /// Outline draws it in place of the plain column rows.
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
        let selected = if inputs.source.is_some() {
            None
        } else {
            nav.cursor().cloned()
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
            generated: inputs.generated,
            edits: inputs.edits,
            reading: inputs.reading,
            marks: inputs.marks,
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
            selected,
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
        // A document opens with the chart document holding its table's page.
        model.held_chart = model.dashboard().cloned();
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

    /// The one run state this whole Protocol is in, folded from the statuses
    /// the run contract recorded — what the front door draws beside its name.
    ///
    /// **Ingested rather than computed.** The values folded here come off the
    /// emitted contract, through `self.statuses`; the fold reads that map and
    /// takes no other input, which is what [`RunState`]'s own doc asks of a
    /// surface. A manifest loaded with no run behind it has an empty
    /// `statuses` map, so it folds to [`RunState::NeverRun`] — that enum's
    /// safe direction, and the state the crosswalk's own button already
    /// discloses as `(no run)`.
    ///
    /// A failure anywhere wins over a success anywhere: one step that did not
    /// produce its data is the fact worth carrying to a surface that has room
    /// for one word.
    #[must_use]
    pub fn recorded_run_state(&self) -> RunState {
        if self.statuses.values().any(|s| *s == SeamStatus::Failed) {
            return RunState::Failed;
        }
        if self
            .statuses
            .values()
            .any(|s| matches!(s, SeamStatus::Ok | SeamStatus::Skipped))
        {
            return RunState::Fresh;
        }
        RunState::NeverRun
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
        self.selected
            .as_ref()
            .or(canvas_node)
            .is_some_and(|id| self.graph_collapsed.nodes.contains_key(id))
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

    /// Whether the canvas shows the unfolded family.
    #[must_use]
    pub fn is_expanded(&self) -> bool {
        self.display_expanded
    }

    /// Whether the canvas draws each SQL step's CTEs as nodes of their own.
    #[must_use]
    pub fn is_cte_expanded(&self) -> bool {
        self.cte_expanded
    }

    /// Each step this Protocol declares, and the run state recorded for it.
    ///
    /// Over the **seams of the full graph**, not over the recorded map, and
    /// defaulting an unrecorded step to [`SeamStatus::NotRun`] — the same
    /// defaulting `brightfield_protocol::panel::outline_rows` applies when it
    /// tints a row. Reading the map alone would answer *no steps* for a
    /// declaration, where the truth is *every step, and none of them has run*,
    /// and a test asking "does any step report never-run" would then pass over
    /// the very document that made the question worth asking.
    #[must_use]
    pub fn step_states(&self) -> BTreeMap<StepId, SeamStatus> {
        self.graph_full
            .seams
            .keys()
            .map(|step| {
                (
                    step.clone(),
                    self.statuses
                        .get(step)
                        .copied()
                        .unwrap_or(SeamStatus::NotRun),
                )
            })
            .collect()
    }

    /// The run behind this Protocol, when a run emitted it.
    ///
    /// `None` for a declaration — see [`ProtocolInputs::run`]. Read by the
    /// window to decide what the ledger's strip says, which is the one place a
    /// reader is told the whole Protocol's answer rather than one step's.
    #[must_use]
    pub fn run(&self) -> Option<&RunView> {
        self.run.as_ref()
    }

    /// Whether the run behind this Protocol is a preview Brightfield started itself, not a run the
    /// analyst asked for — see [`ProtocolInputs::run_is_preview`].
    #[must_use]
    pub fn run_is_preview(&self) -> bool {
        self.run.is_some() && self.run_is_preview
    }

    /// What the run behind this Protocol is called where its state is shown: `last preview` when
    /// Brightfield ran it to preview the Protocol's sources, and `last run` otherwise. The front
    /// door reads the same preview mark and calls such a Protocol previewed, not run, so the two
    /// agree.
    #[must_use]
    pub fn last_run_label(&self) -> &'static str {
        if self.run_is_preview() {
            "last preview"
        } else {
            "last run"
        }
    }

    /// **What `node` stands on** in the Protocol's graph: the step that makes it and each step
    /// upstream of it, by the edges into it and its ancestors, and the files among those
    /// ancestors, by their labels. A node the graph lacks stands on nothing it knows of.
    #[must_use]
    pub fn upstream_of(&self, node: &AssetId) -> crate::node_preview::Upstream {
        let graph = &self.graph_full;
        let mut seen: BTreeSet<AssetId> = BTreeSet::new();
        let mut steps = BTreeSet::new();
        let mut frontier = vec![node.clone()];
        if !graph.nodes.contains_key(node) {
            return crate::node_preview::Upstream::default();
        }
        seen.insert(node.clone());
        while let Some(at) = frontier.pop() {
            if let Some(step) = graph.nodes.get(&at).and_then(|n| n.step.clone()) {
                steps.insert(step);
            }
            for edge in graph.edges.iter().filter(|edge| edge.to == at) {
                if let Some(via) = &edge.via {
                    steps.insert(via.clone());
                }
                if seen.insert(edge.from.clone()) {
                    frontier.push(edge.from.clone());
                }
            }
        }
        let files = seen
            .iter()
            .filter_map(|id| graph.nodes.get(id))
            .filter(|n| n.kind == AssetKind::File)
            .map(|n| n.label.clone());
        crate::node_preview::Upstream::new(steps, files)
    }

    /// Take on the newest record in the Protocol folder `dir` of a run of these steps, as
    /// [`ProtocolInputs::adopt_newest_run`] does for a declaration, keeping the graph as it is:
    /// how a preview the window ran to show a node lands, with no lay-out afresh. Answers whether
    /// a record was taken on.
    pub fn adopt_newest_run(&mut self, dir: &Path) -> bool {
        let declared: BTreeSet<&StepId> = self
            .graph_full
            .seams
            .keys()
            .filter(|step| !self.typed.contains_key(*step))
            .collect();
        let mut records = crate::run::records_newest_first(dir, &self.protocol);
        let Some(view) = records.by_ref().find(|view| {
            view.steps.keys().collect::<BTreeSet<_>>() == declared
                && view.run.protocol == self.protocol
        }) else {
            return false;
        };
        // The records after this one are the older runs, read once.
        let previous_measures = brightfield_protocol::checks::previous_measures(&view, records);
        let held = self.run.as_ref().map(|run| run.run_id.clone());
        self.statuses = view.seam_statuses();
        self.assets.clone_from(&view.assets);
        self.steps.clone_from(&view.steps);
        self.edits = EditOverlay::default();
        self.run_is_preview = crate::run::preview_ids(dir).contains(&view.run.run_id);
        self.previous_measures = previous_measures;
        self.run = Some(view.run.clone());
        let waiting: Vec<StepRow> = self
            .sheet
            .rows()
            .iter()
            .filter(|row| self.typed.contains_key(&row.name))
            .cloned()
            .collect();
        let mut rows = StepsSheet::from_view(&view).rows().to_vec();
        rows.extend(waiting);
        self.sheet = StepsSheet::from_rows(rows);
        // A record of another run than the one held is newer than the log of
        // a run that wrote none, so it is the last run's now. The same record
        // taken on again is not: that run is still the older one.
        if held.as_deref() != Some(view.run.run_id.as_str()) {
            self.run_log_unrecorded = false;
        }
        true
    }

    /// The per-step lines recorded as steps finished during the current or
    /// last run; see [`Self::push_step_line`].
    #[must_use]
    pub fn step_lines(&self) -> &[String] {
        &self.step_lines
    }

    /// Append one step's completion line to the console's run log.
    ///
    /// Called during a run as each step turns terminal on the live stream, and
    /// again to restore those lines onto the reloaded model when the run lands.
    /// Clears any earlier run's captured log so [`Self::latest_log_entry`]
    /// reports the live step line until the finished run's log arrives.
    pub fn push_step_line(&mut self, line: String) {
        self.run_log = None;
        self.run_log_unrecorded = false;
        self.step_lines.push(line);
    }

    /// Clear any previous run's step lines and captured log when a new run
    /// begins.
    pub fn begin_run_log(&mut self) {
        self.step_lines.clear();
        self.run_log = None;
        self.run_log_unrecorded = false;
    }

    /// Clear accumulated step lines before replacing them from a landed run.
    pub fn clear_step_lines(&mut self) {
        self.step_lines.clear();
    }

    /// Whether the console is showing live step lines from a run whose
    /// captured log has not landed yet.
    #[must_use]
    pub fn has_live_step_lines(&self) -> bool {
        !self.step_lines.is_empty() && self.run_log.is_none()
    }

    /// What the last run started from this window printed, when this window
    /// started one.
    ///
    /// **Session-scoped**, and deliberately not a field of
    /// [`ProtocolInputs`]: the inputs are what is on disk, and `arc` writes a
    /// contract and a status stream and no log. So a document opened from a
    /// record has a run and no log, and the Log pane draws the run's header
    /// alone; a document whose run was taken in this window draws the header,
    /// any live step lines, and what the run printed, which is where a failed
    /// step's error text is.
    #[must_use]
    pub fn run_log(&self) -> Option<&str> {
        self.run_log.as_deref()
    }

    /// Keep `log` as what the last run printed — see [`Self::run_log`].
    /// Step lines pushed during the run stay ahead of it in the Run log pane.
    pub fn set_run_log(&mut self, log: String) {
        self.run_log = Some(log);
        self.run_log_unrecorded = false;
    }

    /// Keep `log` as what the last run printed, for a run that ended before
    /// `arc` wrote a record: any record the model holds is an earlier run's,
    /// so [`Self::latest_log_entry`] and [`Self::problems`] stop reading it.
    pub fn set_unrecorded_run_log(&mut self, log: String) {
        self.run_log = Some(log);
        self.run_log_unrecorded = true;
    }

    /// **The line the console's run panes head with**: which run, and what it
    /// came to.
    ///
    /// The record's run id and outcome, with a preview named ahead of its id,
    /// as the strip names it, so the panes never present a preview as the
    /// Protocol's run. Where the last run taken in this window wrote no
    /// record, [`NO_RECORD_HEADING`] instead, since any record held is an
    /// earlier run's. With neither, the not-run word.
    #[must_use]
    pub fn run_heading(&self) -> String {
        if self.last_run_unrecorded() {
            return NO_RECORD_HEADING.to_owned();
        }
        self.run().map_or_else(
            || self.last_run_word().to_string(),
            |run| {
                if self.run_is_preview() {
                    format!(
                        "{} \u{b7} {} \u{b7} {}",
                        self.last_run_label(),
                        run.run_id,
                        self.last_run_word()
                    )
                } else {
                    format!("{} \u{b7} {}", run.run_id, self.last_run_word())
                }
            },
        )
    }

    /// Whether the last run taken in this window ended without a record — see
    /// [`Self::set_unrecorded_run_log`].
    #[must_use]
    pub fn last_run_unrecorded(&self) -> bool {
        self.run_log.is_some() && self.run_log_unrecorded
    }

    /// **The console's latest entry**: the one line its strip carries, open
    /// or collapsed.
    ///
    /// While a run is streaming step lines, the newest step line (`load · ok`,
    /// or `load · ok · 1.2s` when the stream supplies a duration).
    /// Otherwise the run's state, `last run · <word>`, read off the run record,
    /// which is the one typed source for it. Where the last run taken in this
    /// window ended before `arc` wrote a record, the log's last line instead,
    /// even over an earlier run's record: that record is not this run's, and
    /// the log says why this one stopped.
    ///
    /// `None` for a Protocol with **no steps**, which is what a composed
    /// dashboard's window holds: a run of no steps has no state worth a line,
    /// and the strip draws its names alone.
    #[must_use]
    pub fn latest_log_entry(&self) -> Option<String> {
        if self.sheet.is_empty() {
            return None;
        }
        if self.has_live_step_lines() {
            return self.step_lines.last().cloned();
        }
        let logged = self
            .run_log()
            .filter(|_| self.run.is_none() || self.run_log_unrecorded)
            .and_then(|log| log.lines().map(str::trim).rfind(|line| !line.is_empty()))
            .or_else(|| {
                (self.run.is_none() || self.run_log_unrecorded)
                    .then(|| self.step_lines.last().map(String::as_str))
                    .flatten()
            });
        Some(logged.map_or_else(
            || format!("{} \u{b7} {}", self.last_run_label(), self.last_run_word()),
            str::to_owned,
        ))
    }

    /// **The last run's problems**: each step the run record marks failed, in
    /// run order, with what the record says of it.
    ///
    /// Empty where no run stands behind the document, where the last run in
    /// this window wrote no record (the record held is an earlier run's), and
    /// where the run had no failed step. What a step's message is: the issue the graph carries
    /// on each asset the step makes, which says what the failure left
    /// unmade, or [`NO_MESSAGE`] where the graph carries no issue for it,
    /// since the run record carries no error text of its own.
    #[must_use]
    pub fn problems(&self) -> Vec<Problem> {
        if self.run.is_none() || self.last_run_unrecorded() {
            return Vec::new();
        }
        // A warn check leaves its step succeeded, and is still something the
        // analyst should read.
        let mut failed: Vec<&StepView> = self
            .steps
            .values()
            .filter(|step| {
                step.state == StepState::Failed
                    || step
                        .check
                        .as_ref()
                        .is_some_and(|c| CheckOutcome::of(c).flagged())
            })
            .collect();
        failed.sort_by_key(|step| {
            self.graph_full
                .seams
                .get(&step.name)
                .map_or(usize::MAX, |seam| seam.index)
        });
        failed
            .into_iter()
            .map(|step| {
                let issues: Vec<&str> = self
                    .graph_full
                    .nodes
                    .values()
                    .filter(|node| node.step.as_ref() == Some(&step.name))
                    .filter_map(|node| node.issue.as_deref())
                    .collect();
                if let Some(check) = &step.check {
                    return Problem {
                        step: step.label.clone(),
                        message: check_message(check),
                        check: Some(check.clone()),
                    };
                }
                Problem {
                    step: step.label.clone(),
                    message: if issues.is_empty() {
                        NO_MESSAGE.to_owned()
                    } else {
                        issues.join("; ")
                    },
                    check: None,
                }
            })
            .collect()
    }

    /// The word the ledger strip's summary reads after *last run*.
    ///
    /// The run record is the one typed source for the run's state. Where
    /// [`ProtocolModel::run`] answers `Some`, that run's own outcome is the
    /// word, through [`outcome_word`]. Where it answers `None`, the absence of
    /// a run IS the not-run state: [`Outcome`] carries no variant for a run
    /// that did not happen, so reading `None` as [`NOT_RUN`] is what saves the
    /// strip from a second carrier invented to say it.
    ///
    /// The per-step `statuses` map is the step-level carrier and words the
    /// spine's step rows through `status_word`; it does not reach here. A
    /// document can therefore hold a run whose outcome differs from any one
    /// step's status without the two contradicting each other on the screen,
    /// which is what `the_strip_reads_the_run_and_the_spine_reads_the_step`
    /// asserts.
    #[must_use]
    pub fn last_run_word(&self) -> &'static str {
        self.run
            .as_ref()
            .map_or(NOT_RUN, |run| outcome_word(run.outcome))
    }

    /// Whether the canvas draws each run of single hand-offs as the one asset it
    /// ends at.
    #[must_use]
    pub fn is_chain_contracted(&self) -> bool {
        self.chain_contracted
    }

    /// Whether `id` is a node the chain fold would absorb — the cursor positions
    /// the chain half of `za` answers to, and the ones whose ring the canvas has
    /// to redirect while the fold is open.
    ///
    /// Read off the two graphs rather than recomputed: a node the collapsed
    /// canvas has and the contracted canvas does not is, by construction,
    /// absorbed into a chain.
    #[must_use]
    pub fn is_absorbed_by_a_chain(&self, id: &AssetId) -> bool {
        self.graph_collapsed.nodes.contains_key(id) && !self.graph_contracted.nodes.contains_key(id)
    }

    /// Where the selection's ring belongs on the canvas.
    ///
    /// Normally the selection itself. While the chain fold is open the selection
    /// may name a node the fold absorbed — the rail still lists it, the nav
    /// still walks to it, the Operator still answers for it, because all three
    /// read the uncollapsed graph — and there is no rectangle under that id to
    /// ring. This resolves it to the node it was folded **into**, so a keyboard
    /// walk through an absorbed run lights the asset that run produced rather
    /// than lighting nothing at all.
    ///
    /// It is not the whole of the asymmetry — see the note on
    /// [`ProtocolModel::is_absorbed_by_a_chain`]'s callers — but it is the half
    /// that decides whether the fold is navigable.
    #[must_use]
    pub fn selection_site(&self) -> Option<AssetId> {
        let sel = self.selected.clone()?;
        if !self.chain_contracted || self.layout.positions.contains_key(&sel) {
            return Some(sel);
        }
        brightfield_protocol::chain_tails(&self.graph_collapsed)
            .get(&sel)
            .cloned()
            .or(Some(sel))
    }

    /// The invariant both canvas folds are held to: **armed only while the graph
    /// each names is the one on screen** — see
    /// [`ProtocolModel::displayed_graph`].
    ///
    /// Identity, not equality: it asks whether `displayed_graph` returned *this
    /// struct's* `graph_exploded` / `graph_contracted`, so a scope or a full
    /// graph that happened to compare equal could not satisfy it. It also
    /// rejects both flags being up at once, which no picture could show.
    #[cfg(test)]
    fn folds_are_on_screen(&self) -> bool {
        let shown = self.displayed_graph();
        match (self.cte_expanded, self.chain_contracted) {
            // Two flags, one canvas: no graph in this struct is both.
            (true, true) => false,
            (true, false) => std::ptr::eq(shown, &self.graph_exploded),
            (false, true) => std::ptr::eq(shown, &self.graph_contracted),
            (false, false) => true,
        }
    }

    /// The current selection (dotted asset id).
    #[must_use]
    pub fn selected(&self) -> Option<&AssetId> {
        self.selected.as_ref()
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

    /// The outline rows in topological order (over the collapsed graph), with
    /// the table's own columns listed under it.
    ///
    /// The columns are spliced here rather than derived by
    /// [`brightfield_protocol::outline_rows`] because they are not in the
    /// graph and must not be: an asset graph is what the *lineage* says, and a
    /// column list is what the *engine measured*. Keeping the second out of
    /// the first is what stops a manifest read off disk growing a column list
    /// no profile stands behind — see [`ProtocolInputs::columns`].
    #[must_use]
    pub fn outline(&self) -> Vec<OutlineRow> {
        let rows = outline_rows(
            &self.graph_collapsed,
            &self.statuses,
            self.selected.as_ref(),
        );
        let Some(table) = self.table.as_ref() else {
            return rows;
        };
        let mut out = Vec::with_capacity(rows.len() + self.columns.len());
        for row in rows {
            let under = row.id == *table;
            let row_id = row.id.clone();
            out.push(row);
            if let Some((_, previewed)) = self
                .previewed_columns
                .as_ref()
                .filter(|(node, _)| row_id == *node)
            {
                // A step's preview is not profiled, so a column carries a type
                // only where the held table has one of its name.
                out.extend(previewed.iter().map(|name| {
                    let leaf = self
                        .columns
                        .iter()
                        .find(|c| c.column == *name)
                        .map(|c| c.leaf.clone())
                        .unwrap_or_default();
                    OutlineRow::column(
                        column_row_id(&row_id, name),
                        name.clone(),
                        leaf,
                        self.selected_column.as_deref() == Some(name.as_str()),
                    )
                }));
            }
            if under {
                out.extend(self.columns.iter().map(|c| {
                    OutlineRow::column(
                        column_row_id(table, &c.column),
                        c.column.clone(),
                        c.leaf.clone(),
                        self.selected_column.as_deref() == Some(c.column.as_str()),
                    )
                }));
            }
        }
        out
    }

    /// The column rows the outline lists beneath the spine — the outline's rows
    /// with the assets taken out, because the spine above already lists those.
    ///
    /// Filtered out of [`ProtocolModel::outline`] rather than derived beside it:
    /// two derivations of one list is how the rail and the render proof would
    /// come to disagree about which columns a table has.
    #[must_use]
    pub fn column_rows(&self) -> Vec<OutlineRow> {
        // While the grid previews a step, the rows are that step's columns
        // and not the held table's, which the outline lists under its own row.
        let previewed = self
            .previewed_columns
            .as_ref()
            .map(|(node, _)| column_row_id(node, ""));
        self.outline()
            .into_iter()
            .filter(|row| row.depth > 0)
            .filter(|row| {
                previewed
                    .as_ref()
                    .is_none_or(|prefix| row.id.starts_with(prefix.as_str()))
            })
            .collect()
    }

    /// **The spine**: the Protocol as an ordered list of what it reads, what it
    /// does to it, and what that makes.
    ///
    /// The assets in [`outline_rows`]' order, each preceded by the step that
    /// produces it, and — under each tabular node of a Protocol that holds a
    /// table — that node's views. A step with two produced assets is drawn once
    /// before each of them: the row says *this asset came through this step*,
    /// which is a fact about the pair rather than about the step alone.
    ///
    /// **A dashboard is an asset row, not a view row**: it is a node of the
    /// graph, so it comes out of [`outline_rows`] like the file and the table,
    /// after the table it reads, at the asset depth, with the kind and the
    /// marker any asset carries. A generated dashboard has no producing step,
    /// so no step row stands above it and it reads as existing — Brightfield
    /// composed it when the file opened.
    ///
    /// **Views are listed where the Protocol holds a table**, because a
    /// view is something the canvas can hold, and a Protocol read from a
    /// manifest gives its canvas to its graph: `graph_takes_the_canvas` answers
    /// the graph while no chart is open. A `grid` row there would be a row
    /// whose click the next frame's reconciliation takes back.
    ///
    /// For Protocols not opened through arc's reading, the order is the
    /// outline's topological order and is not re-derived here, for the reason
    /// [`ProtocolModel::column_rows`] is a filter: the rail, the canvas and the
    /// render proof read one topological order. A Protocol opened through
    /// [`load_protocol_through_arc`] instead orders units by manifest step
    /// index so steps with no data declaration, in-place changes, and shared
    /// targets stay in the Protocol's run order. A Protocol whose model joins
    /// its tables moves each table's rows as a whole, and keeps that order
    /// inside each: see [`ProtocolModel::spine_with_joins`].
    #[must_use]
    pub fn spine(&self) -> Vec<SpineRow> {
        self.spine_with_joins().rows
    }

    /// **The spine, led by the model**: on a Protocol whose model joins its
    /// tables ([`ModelJoins`]), the joined tables come first, each followed by
    /// the tables it joins, then the model step, then the sources with no join
    /// under a heading; with one curve in the gutter per join.
    ///
    /// The joined tables are read breadth first from the table with the most
    /// joins, ties broken by name, and each table's neighbours in name order;
    /// a second group of joined tables, joined to none of the first, follows
    /// from its own table with the most joins. The sources with no join keep
    /// the outline's order among themselves.
    ///
    /// **A table moves with every row that is its own**: the asset rows it is
    /// made from, each with the step above it, and the rows made beside it from
    /// those, such as the failed-rows table, so the file, its load and the
    /// table read down together as they do on a Protocol of one source. An
    /// asset two tables are made from, such as a workbook two sheets are read
    /// out of, goes with the first of them the spine lists, so it still stands
    /// above both. An asset made from a table of the model stands after the
    /// model step, or after the sources with no join when it reads one of those,
    /// so no row stands above an asset it is made from.
    ///
    /// A Protocol with no model, or a model that joins no two tables the spine
    /// lists, keeps the outline's order (or manifest run order when opened
    /// through [`load_protocol_through_arc`]), with no model step, heading or
    /// curve.
    #[must_use]
    pub fn spine_with_joins(&self) -> Spine {
        let graph = self.spine_graph();
        let units = self.spine_units(&graph);
        let mut spine = match self.model_joins.as_ref() {
            Some(model) => model_first(&graph, units, model),
            None => Spine {
                rows: units.into_iter().flat_map(|unit| unit.rows).collect(),
                join_curves: Vec::new(),
            },
        };
        fill_lanes(&graph, &mut spine.rows);
        // An unfolded family carries its control on the first row of its
        // members, so the family folds again from where it opened.
        if !self.spine_expanded.is_empty() {
            for family in brightfield_protocol::families(&self.graph_full) {
                if !self.spine_expanded.contains(&family.id) {
                    continue;
                }
                if let Some(row) = spine
                    .rows
                    .iter_mut()
                    .find(|row| row.role == SpineRole::Step && family.members.contains(&row.label))
                {
                    row.fold = Some(SpineFold {
                        family: family.id,
                        folded: false,
                        members: family.count,
                    });
                }
            }
        }
        spine
    }

    /// The graph the spine lists: the collapsed graph, with each family the
    /// spine has unfolded ([`Self::toggle_spine_fold`]) listed by its members.
    ///
    /// A family the collapsed graph keeps open, as a model built with its
    /// collapsed graph set to the full one keeps every family, stays open.
    fn spine_graph(&self) -> std::borrow::Cow<'_, AssetGraph> {
        if self.spine_expanded.is_empty() {
            return std::borrow::Cow::Borrowed(&self.graph_collapsed);
        }
        let mut open = self.spine_expanded.clone();
        open.extend(
            brightfield_protocol::families(&self.graph_full)
                .into_iter()
                .map(|family| family.id)
                .filter(|id| !self.graph_collapsed.nodes.contains_key(id)),
        );
        std::borrow::Cow::Owned(collapse_families_except(&self.graph_full, &open))
    }

    /// The families the spine lists unfolded, by their tiles' ids.
    #[must_use]
    pub fn spine_expanded(&self) -> &BTreeSet<AssetId> {
        &self.spine_expanded
    }

    /// Fold the family whose tile is `family` on the spine if it is unfolded,
    /// and unfold it if it is folded. The canvas keeps its own fold.
    pub fn toggle_spine_fold(&mut self, family: &str) {
        if !self.spine_expanded.remove(family) {
            self.spine_expanded.insert(family.to_string());
        }
    }

    /// Each step's timing, read from the run record's measurements.
    fn spine_timings(&self) -> BTreeMap<String, Timing> {
        let times: BTreeMap<String, StepTimes> = self
            .steps
            .iter()
            .map(|(name, step)| {
                (
                    name.clone(),
                    StepTimes {
                        start_ms: step.start_ms,
                        duration_ms: step.duration_ms,
                    },
                )
            })
            .collect();
        crate::spine::timings(&times)
    }

    /// Arc's own reading of this Protocol, when opened through
    /// [`load_protocol_through_arc`].
    #[must_use]
    pub fn reading(&self) -> Option<&arc::spec::ProtocolReading> {
        self.reading.as_ref()
    }

    fn make_step_row(
        &self,
        graph: &AssetGraph,
        timings: &BTreeMap<String, Timing>,
        step: &StepId,
        status: SeamStatus,
        typed: Option<&Option<u64>>,
        struck: bool,
    ) -> SpineRow {
        let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind())
        });
        let effective = self.edits.apply(step, recorded);
        // A step made from typed SQL is in no run's record yet.
        let state = if typed.is_some() {
            SpineState::NotRun
        } else {
            crate::spine::spine_state(status, effective)
        };
        // A step whose file the system refused says so, over whatever its last run recorded:
        // that run read a file this one cannot.
        let unreadable = brightfield_protocol::graph::degrades(graph)
            .iter()
            .any(|d| {
                d.class == brightfield_protocol::graph::Degradation::ModelUnreadable
                    && d.step.as_ref() == Some(step)
            });
        let (word, marker) = match typed {
            Some(_) => (NOT_RECORDED, SpineMarker::Unrecorded),
            None if unreadable => (
                brightfield_protocol::graph::Degradation::ModelUnreadable.tag(),
                SpineMarker::Hollow,
            ),
            None if state == SpineState::Stale => (effective.label(), SpineMarker::Hollow),
            None if status == SeamStatus::Ok => (status_word(status), SpineMarker::Filled),
            None => (
                // A stale step took the arm above, so this one is not.
                step_status_word(
                    status,
                    self.steps.get(step).and_then(StepView::skip_reason_kind),
                    false,
                ),
                SpineMarker::Hollow,
            ),
        };
        // What a step that ran made: how many tables.
        let made = graph
            .nodes
            .values()
            .filter(|n| n.step.as_ref() == Some(step) && n.kind.is_tabular())
            .count();
        // A check or measure is read from its manifest as SQL; the record
        // says which it is.
        let kind_word = match self.steps.get(step).map(|s| s.kind) {
            Some(StepKind::Check) => "check",
            Some(StepKind::Measure) => "measure",
            _ => seam_kind_word(graph, step),
        };
        let mut step_row = SpineRow::plain(PlainSpineRow {
            label: step.clone(),
            kind: format!("{kind_word} \u{b7} {word}"),
            depth: 0,
            marker,
            role: SpineRole::Step,
            selected: false,
            id: None,
            view: None,
            struck,
        });
        step_row.state = Some(state);
        step_row.marks = self
            .marks
            .get(step)
            .map(|marks| marks.iter().map(StepMark::words).collect())
            .unwrap_or_default();
        // A step named as the table it makes is drawn by its kind, so the two
        // rows do not read as one name listed twice.
        let names_its_table = graph
            .nodes
            .values()
            .any(|n| n.step.as_ref() == Some(step) && n.kind.is_tabular() && n.label == *step);
        if names_its_table {
            step_row.shown = step_kind_name(graph, step);
        }
        // A step made from typed SQL says so where a step that ran says
        // what it made, since its mark alone reads as any step not run.
        // A check makes no table, so it says how it fared, and a measure how
        // many numbers it took.
        let recorded = self.steps.get(step);
        step_row.output = if typed.is_some() {
            Some(NOT_RECORDED.to_string())
        } else if let Some(check) = recorded.and_then(|s| s.check.as_ref()) {
            Some(brightfield_protocol::checks::outcome_line(check))
        } else if let Some(measure) = recorded
            .filter(|s| s.kind == StepKind::Measure)
            .and_then(|s| s.measure.as_ref())
        {
            Some(counted(measure.values.len(), "measure"))
        } else {
            (state == SpineState::Ok && made > 0).then(|| counted(made, "table"))
        };
        step_row.timing = timings.get(step).cloned();
        step_row
    }

    /// The spine's rows of `graph` in the outline's order, one [`SpineUnit`]
    /// per asset, or in manifest run order with step-only units for steps that
    /// own no asset node when opened through [`load_protocol_through_arc`].
    fn spine_units(&self, graph: &AssetGraph) -> Vec<SpineUnit> {
        let timings = self.spine_timings();
        let assets = outline_rows(graph, &self.statuses, self.selected.as_ref());
        let mut units = Vec::with_capacity(assets.len());
        let mut listed_steps: BTreeSet<StepId> = BTreeSet::new();
        for row in assets {
            let mut rows = Vec::with_capacity(2 + NodeView::ALL.len());
            let node = graph.nodes.get(&row.id);
            // **`step` means "produced by" except on a `Source` node**, which
            // `a_manifest_of_many_steps_puts_each_step_above_the_asset_it_produced`
            // holds by walking the crosswalk's own rows. On a source node it
            // names the step that FETCHES FROM that host —
            // `build_graph` hangs the fetch's own name on the URL it reads — so
            // a step row above a source would draw the lineage backwards: the
            // step is downstream of the host, not upstream of it.
            let step = node
                .and_then(|n| n.step.as_ref())
                .filter(|_| row.kind != AssetKind::Source);
            // The step that keeps the values that did not cast, and the table it makes, are
            // listed only once that table holds rows: until a value fails they are a pair of rows
            // on every Protocol made from a file that say nothing. The Protocol and its run are
            // unchanged; this is only what the spine lists.
            //
            // Left off only while the table is known to hold no rows: the step has not run, or
            // its run recorded the table empty. A step that failed is listed with its failure,
            // and one skipped as current is judged by the row count its record carries, which
            // arc measures for a skipped step's table too.
            let known_empty = match self.assets.get(&row.id) {
                None => true,
                Some(meta) => meta.row_count == Some(0),
            };
            if step.is_some_and(|step| crate::own_files::is_failed_rows(step, &row.label))
                && !matches!(row.status, SeamStatus::Failed | SeamStatus::Running)
                && known_empty
            {
                continue;
            }
            let typed = step.and_then(|step| self.typed.get(step));
            let struck = step.is_some_and(|step| self.removing.contains(step));
            if let Some(step) = step {
                listed_steps.insert(step.clone());
                rows.push(self.make_step_row(graph, &timings, step, row.status, typed, struck));
            }
            let exists = match row.kind {
                // A family tile stands for the assets a collapse absorbed. It
                // is not one of them and nothing materialises it, so it is
                // never a thing that is there.
                AssetKind::Family => false,
                // A host the run reads from: an external input, and the
                // Protocol has it before the first step runs.
                AssetKind::Source => true,
                // Everything else exists when nothing in this Protocol
                // produces it — an input off disk — or when a run recorded it
                // materialised, or left it in place by skipping its step as
                // current.
                _ => {
                    step.is_none()
                        || self
                            .assets
                            .get(&row.id)
                            .is_some_and(|meta| meta.materialized || meta.in_place)
                }
            };
            let has_views = self.has_views() && row.kind.is_tabular();
            let (kind, marker) = match typed {
                Some(Some(rows)) => (
                    format!(
                        "{} \u{b7} {} rows",
                        kind_label(row.kind),
                        crate::column_header::thousands(*rows)
                    ),
                    SpineMarker::Unrecorded,
                ),
                Some(None) => (kind_label(row.kind).to_string(), SpineMarker::Unrecorded),
                None if exists => (kind_label(row.kind).to_string(), SpineMarker::Filled),
                None => (kind_label(row.kind).to_string(), SpineMarker::Hollow),
            };
            let at = rows.len();
            let mut asset_row = SpineRow::plain(PlainSpineRow {
                label: row.label.clone(),
                kind,
                depth: 0,
                marker,
                role: SpineRole::Asset,
                selected: row.selected,
                id: Some(row.id.clone()),
                view: None,
                struck,
            });
            if row.kind == AssetKind::File {
                asset_row.shown = file_row_shown(&row.label);
            }
            asset_row.output = match typed {
                Some(typed_rows) => typed_rows.map(rows_output),
                None => self
                    .assets
                    .get(&row.id)
                    .and_then(|meta| meta.row_count)
                    .map(rows_output),
            };
            if row.kind == AssetKind::Family {
                asset_row.fold = Some(SpineFold {
                    family: row.id.clone(),
                    folded: true,
                    members: node.and_then(|n| n.family_count).unwrap_or(0),
                });
            }
            rows.push(asset_row);
            if has_views {
                rows.extend(NodeView::ALL.map(|view| {
                    SpineRow::plain(PlainSpineRow {
                        label: view.label().to_string(),
                        kind: "view".to_string(),
                        depth: 1,
                        marker: SpineMarker::None,
                        role: SpineRole::View,
                        selected: false,
                        id: Some(row.id.clone()),
                        view: Some(view),
                        struck: false,
                    })
                }));
            }
            units.push(SpineUnit {
                node: row.id,
                label: row.label,
                tabular: row.kind.is_tabular(),
                at,
                rows,
            });
        }
        // On a Protocol opened through arc's reading, every non-gate step appears
        // in the spine in manifest run order, including steps that change an
        // existing asset (upsert/update) or earlier creators of a shared asset
        // that own no asset node of their own.
        if self.reading.is_some() {
            let family_nodes: BTreeSet<&AssetId> = graph
                .nodes
                .iter()
                .filter(|(_, n)| n.kind == AssetKind::Family)
                .map(|(id, _)| id)
                .collect();
            for seam in graph.seams.values() {
                if seam.gate
                    || listed_steps.contains(&seam.step)
                    || family_nodes.contains(&seam.step)
                {
                    continue;
                }
                let status = self
                    .statuses
                    .get(&seam.step)
                    .copied()
                    .unwrap_or(SeamStatus::NotRun);
                let typed = self.typed.get(&seam.step);
                let struck = self.removing.contains(&seam.step);
                let step_row =
                    self.make_step_row(graph, &timings, &seam.step, status, typed, struck);
                units.push(SpineUnit {
                    node: format!("step-only.{}", seam.step),
                    label: seam.step.clone(),
                    tabular: false,
                    at: 0,
                    rows: vec![step_row],
                });
            }
            let unit_key = |unit: &SpineUnit, pos: usize| -> (usize, u8, usize) {
                if let Some(step_name) = unit
                    .rows
                    .iter()
                    .find(|r| r.role == SpineRole::Step)
                    .map(|r| &r.label)
                {
                    let idx = graph.seams.get(step_name).map_or(usize::MAX, |s| s.index);
                    return (idx, 1, pos);
                }
                if let Some(node) = graph.nodes.get(&unit.node) {
                    if node.kind == AssetKind::Family {
                        let idx = graph.seams.get(&node.id).map_or(usize::MAX, |s| s.index);
                        return (idx, 1, pos);
                    }
                    // External input asset: place just before the earliest step that reads it.
                    let first_consumer = graph
                        .edges
                        .iter()
                        .filter(|e| e.from == unit.node && e.to != unit.node)
                        .filter_map(|e| e.via.as_ref().and_then(|v| graph.seams.get(v)))
                        .map(|s| s.index)
                        .min();
                    if let Some(idx) = first_consumer {
                        return (idx, 0, pos);
                    }
                    // Uncreated asset modified in place (e.g. change before create): place after
                    // the earliest step that writes to it.
                    let first_writer = graph
                        .edges
                        .iter()
                        .filter(|e| e.to == unit.node)
                        .filter_map(|e| e.via.as_ref().and_then(|v| graph.seams.get(v)))
                        .map(|s| s.index)
                        .min();
                    if let Some(idx) = first_writer {
                        return (idx, 2, pos);
                    }
                }
                (usize::MAX, 0, pos)
            };
            let mut indexed: Vec<(usize, SpineUnit)> = units.into_iter().enumerate().collect();
            indexed.sort_by_key(|(pos, unit)| unit_key(unit, *pos));
            units = indexed.into_iter().map(|(_, unit)| unit).collect();
        }
        units
    }

    /// How many distinct steps the spine lists — the count
    /// [`ProtocolModel::spine_caption`] and the graph canvas head's
    /// [`ProtocolModel::graph_counts`] both draw from, so a step named once in
    /// two places is counted the same way twice.
    ///
    /// Counted over the spine's own step rows, deduplicated by step name, so
    /// the count answers for the list under it rather than for a step map the
    /// collapsed graph may not draw every member of.
    #[must_use]
    pub fn step_count(&self) -> usize {
        let steps: BTreeSet<String> = self
            .spine()
            .into_iter()
            .filter(|row| row.role == SpineRole::Step)
            .map(|row| row.label)
            .collect();
        steps.len()
    }

    /// How many nodes the collapsed graph draws — the graph canvas head's
    /// other count.
    ///
    /// `graph_collapsed`, not [`ProtocolModel::displayed_graph`]:
    /// [`ProtocolModel::spine`] reads `graph_collapsed` too, so this agrees
    /// with the `SPINE` caption beneath it on a fresh boot, and the two part
    /// ways after a drill or a family unfold this band does not follow.
    /// Counts the tiles the canvas draws, not the assets the manifest
    /// declares — a `Family` tile stands for however many instances it
    /// collapsed and counts once.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.graph_collapsed.nodes.len()
    }

    /// The graph canvas head's trailing counts when the graph holds the canvas:
    /// `<n> nodes \u{b7} <m> step(s)`, singular or plural read off the graph
    /// rather than typed at the call site.
    #[must_use]
    pub fn graph_counts(&self) -> String {
        format!(
            "{} \u{b7} {}",
            counted(self.node_count(), "node"),
            counted(self.step_count(), "step")
        )
    }

    /// The spine's caption: how many **steps** the spine lists.
    #[must_use]
    pub fn spine_caption(&self) -> String {
        caption(&["SPINE", &counted(self.step_count(), "step")])
    }

    /// The outline's caption: how many columns stand beneath it.
    ///
    /// **It does not name the table, and that is a measurement rather than a
    /// preference.** `OUTLINE · california_housing_sample · 9 columns` does
    /// not fit the mono caption face inside this pane's declared 248-point
    /// rail — `the_spines_measurements_hold_at_both_windows` holds each
    /// caption's galley rect inside the pane at two window sizes, so a
    /// caption too wide fails there rather than being cropped quietly by the
    /// clip rect, which is what naming the table did on its first render:
    /// the caption clipped mid-word and took the count — the half a reader
    /// cannot get anywhere else — off the edge with it. The table's own name
    /// is on its own row three lines above, in full and unclipped, so the
    /// clause that did not fit is also the only one that was already said.
    ///
    /// What is left has the shape [`ProtocolModel::spine_caption`] has, which
    /// is the other reason to prefer it: two captions in one grammar, both
    /// leaving their trailing ends clear — the spine's for the graph chip.
    #[must_use]
    pub fn outline_caption(&self) -> String {
        let columns = self
            .previewed_columns
            .as_ref()
            .map_or(self.columns.len(), |(_, columns)| columns.len());
        caption(&["OUTLINE", &counted(columns, "column")])
    }

    /// **List the columns of the preview of `node` in the Outline in place of
    /// the held table's**, or the held table's again with `None`. The grid of
    /// a step that is kept or recorded and not yet run shows the step's
    /// preview while the window still holds the table it reads, so the
    /// Outline beside a column the step renamed, hid or added would otherwise
    /// list the table before it. The columns are rows under the node's own
    /// row, where a run's profile puts them once the step has run.
    pub fn set_previewed_columns(&mut self, columns: Option<(AssetId, Vec<String>)>) {
        self.previewed_columns = columns;
    }

    /// Whether the held table has a column named `name`: what a click on an
    /// Outline row can select, since a preview's own column has no profile.
    fn holds_column(&self, name: &str) -> bool {
        self.columns.iter().any(|c| c.column == name)
    }

    /// The label of the table this Protocol produces — what a view of it is
    /// named after. `None` for a Protocol with no profiled table behind it.
    #[must_use]
    pub fn table_label(&self) -> Option<&str> {
        let table = self.table.as_ref()?;
        self.graph_collapsed
            .nodes
            .get(table)
            .map(|node| node.label.as_str())
    }

    /// The asset id of the table this Protocol produces.
    #[must_use]
    pub fn table(&self) -> Option<&AssetId> {
        self.table.as_ref()
    }

    /// The dashboard node that reads [`Self::table`] — the page the canvas
    /// opens on — or `None` on a Protocol that holds no table.
    ///
    /// Found in the graph by the edge out of the table, not rebuilt from the
    /// table's id: [`ProtocolInputs::hold_table`] is what put it there, and an
    /// authored dashboard a run contract named is the one it kept instead of
    /// adding its own.
    #[must_use]
    pub fn dashboard(&self) -> Option<&AssetId> {
        let table = self.table.as_ref()?;
        self.graph_collapsed.edges.iter().find_map(|edge| {
            (edge.from == *table
                && self
                    .graph_collapsed
                    .nodes
                    .get(&edge.to)
                    .is_some_and(|n| n.kind == AssetKind::Dashboard))
            .then_some(&edge.to)
        })
    }

    /// **The chart or dashboard node whose file the chart document holds**:
    /// the one chart the window can draw. It is [`Self::dashboard`] when a
    /// document opens, and `None` after the window moves to a node no chart
    /// it holds reads, where [`Self::dashboard`] keeps answering for the held
    /// table.
    #[must_use]
    pub const fn held_chart(&self) -> Option<&AssetId> {
        self.held_chart.as_ref()
    }

    /// Name `chart` as the node whose file the chart document holds.
    pub fn set_held_chart(&mut self, chart: Option<AssetId>) {
        self.held_chart = chart;
    }

    /// **The dashboards whose spine row puts a page on the canvas**, each with
    /// the table it reads: the chart the document holds, over the held table,
    /// then each table's generated dashboard. A generated dashboard's page is
    /// the one its table opens on, so after the window has moved, the opened
    /// table's dashboard row still leads back to it. A saved chart the
    /// document does not hold is selected by its row instead.
    #[must_use]
    pub fn row_pages(&self) -> Vec<(AssetId, AssetId)> {
        let mut pages: Vec<(AssetId, AssetId)> = self
            .held_chart
            .clone()
            .zip(self.table.clone())
            .into_iter()
            .collect();
        if self.table.is_none() {
            return pages;
        }
        for edge in &self.graph_collapsed.edges {
            let generated = brightfield_protocol::graph::generated_dashboard_id(&edge.from);
            if edge.to == generated
                && self.is_chart_node(&edge.to)
                && !pages.iter().any(|(page, _)| *page == edge.to)
            {
                pages.push((edge.to.clone(), edge.from.clone()));
            }
        }
        pages
    }

    /// The kind the collapsed graph gives `node`, when it has it.
    #[must_use]
    pub fn kind_of(&self, node: &AssetId) -> Option<AssetKind> {
        self.graph_collapsed.nodes.get(node).map(|n| n.kind)
    }

    /// Whether `node` is a chart or dashboard node of the collapsed graph.
    #[must_use]
    pub fn is_chart_node(&self, node: &AssetId) -> bool {
        self.graph_collapsed
            .nodes
            .get(node)
            .is_some_and(|n| matches!(n.kind, AssetKind::Chart | AssetKind::Dashboard))
    }

    /// **Hold `table` in place of the table held now**, with its `columns` and
    /// `tiles`, and `chart` as the node the chart document holds: what a move
    /// to another node of the graph changes. The graph, the spine's folds,
    /// the selection and the run are kept, and the graph gains no dashboard
    /// for it, as with [`ProtocolInputs::hold_node`]
    /// (`moving_to_another_node_adds_no_dashboard_to_it`).
    pub fn hold_node(
        &mut self,
        table: AssetId,
        columns: Vec<ColumnFacts>,
        tiles: Vec<ColumnFacts>,
        chart: Option<AssetId>,
    ) {
        self.table = Some(table);
        self.columns = columns;
        self.tiles = tiles;
        self.held_chart = chart;
        // A column of the table the window left names nothing in this one.
        self.selected_column = None;
        self.on_column_row = false;
        self.column_list = None;
    }

    /// The charts that read `table`: the chart and dashboard nodes an edge out
    /// of it reaches in the collapsed graph, then the dashboards reached from
    /// those charts, each in the order the graph lists its edges, without repeats.
    ///
    /// [`Self::dashboard`] answers the first dashboard of these for the held
    /// table, which is the page the canvas opens on. This answers all of them
    /// for any node, which is what the Chart activity asks: none, one, or
    /// several.
    #[must_use]
    pub fn charts_reading(&self, table: &AssetId) -> Vec<AssetId> {
        let graph = &self.graph_collapsed;
        let kind_of = |id: &AssetId| graph.nodes.get(id).map(|n| n.kind);
        let mut charts: Vec<AssetId> = Vec::new();
        for edge in &graph.edges {
            if edge.from == *table
                && matches!(
                    kind_of(&edge.to),
                    Some(AssetKind::Chart | AssetKind::Dashboard)
                )
                && !charts.contains(&edge.to)
            {
                charts.push(edge.to.clone());
            }
        }
        let direct = charts.clone();
        for edge in &graph.edges {
            if direct.contains(&edge.from)
                && kind_of(&edge.from) == Some(AssetKind::Chart)
                && kind_of(&edge.to) == Some(AssetKind::Dashboard)
                && !charts.contains(&edge.to)
            {
                charts.push(edge.to.clone());
            }
        }
        charts
    }

    /// The tables the chart or dashboard `chart` reads: the tabular nodes an
    /// edge into it comes from, then those that feed the charts it arranges, in
    /// the collapsed graph and without repeats. Empty for a node that is
    /// neither, or one no table feeds.
    #[must_use]
    pub fn tables_read_by(&self, chart: &AssetId) -> Vec<&AssetId> {
        let graph = &self.graph_collapsed;
        let is_chart = |id: &AssetId| {
            graph
                .nodes
                .get(id)
                .is_some_and(|n| matches!(n.kind, AssetKind::Chart | AssetKind::Dashboard))
        };
        if !is_chart(chart) {
            return Vec::new();
        }
        fn tables_into<'g>(graph: &'g AssetGraph, target: &AssetId) -> Vec<&'g AssetId> {
            graph
                .edges
                .iter()
                .filter(|edge| {
                    edge.to == *target
                        && graph
                            .nodes
                            .get(&edge.from)
                            .is_some_and(|n| n.kind.is_tabular())
                })
                .map(|edge| &edge.from)
                .collect()
        }
        let mut tables = tables_into(graph, chart);
        let arranged: Vec<&AssetId> = graph
            .edges
            .iter()
            .filter(|e| {
                e.to == *chart
                    && graph
                        .nodes
                        .get(&e.from)
                        .is_some_and(|n| n.kind == AssetKind::Chart)
            })
            .map(|e| &e.from)
            .collect();
        for feeder in arranged {
            for table in tables_into(graph, feeder) {
                if !tables.contains(&table) {
                    tables.push(table);
                }
            }
        }
        let mut seen = Vec::new();
        tables.retain(|t| {
            let fresh = !seen.contains(t);
            seen.push(*t);
            fresh
        });
        tables
    }

    /// The first of [`Self::tables_read_by`]: the table the chart `chart`
    /// reads. `None` for a node that is not a chart, or a chart no table feeds.
    #[must_use]
    pub fn table_read_by(&self, chart: &AssetId) -> Option<&AssetId> {
        self.tables_read_by(chart).into_iter().next()
    }

    /// Whether `node` is a node of the collapsed graph a grid can list — the
    /// nodes the spine gives a `grid` row.
    #[must_use]
    pub fn is_viewable(&self, node: &AssetId) -> bool {
        self.has_views() && viewable_nodes(&self.graph_collapsed).any(|id| id == node)
    }

    /// Whether the Protocol's tables have views to open: the window holds
    /// one of them, or they are offered before it does
    /// ([`Self::set_offers_views`]).
    #[must_use]
    pub const fn has_views(&self) -> bool {
        self.table.is_some() || self.offers_views
    }

    /// Say whether the tables of this Protocol have a grid to open though the
    /// window holds none of them yet: a Protocol Brightfield did not make,
    /// whose tables are opened from its last run once it is trusted. The
    /// window says so each frame, since it knows what stands over the Protocol.
    pub fn set_offers_views(&mut self, offers: bool) {
        self.offers_views = offers;
    }

    /// **Every table and view of the Protocol**, for quick open: each node
    /// whose content is rows, in the outline's order, with its DuckDB name
    /// (the node's label) and the step that produces it.
    ///
    /// Read off the collapsed graph, the one the spine and the canvas draw, so
    /// a node quick open finds is a node the selection can land on.
    #[must_use]
    pub fn tables(&self) -> Vec<(AssetId, String, Option<StepId>)> {
        let graph = &self.graph_collapsed;
        brightfield_protocol::panel::outline_order(graph)
            .into_iter()
            .filter_map(|id| {
                let node = graph.nodes.get(&id)?;
                node.kind
                    .is_tabular()
                    .then(|| (id.clone(), node.label.clone(), node.step.clone()))
            })
            .collect()
    }

    /// The label the collapsed graph gives `node`, when it has one.
    #[must_use]
    pub fn label_of(&self, node: &AssetId) -> Option<&str> {
        self.graph_collapsed
            .nodes
            .get(node)
            .map(|n| n.label.as_str())
    }

    /// The label `node` carries in the full graph when it is a tabular node:
    /// `None` if the Protocol no longer produces or reads it as a table or
    /// view.
    #[must_use]
    pub fn tabular_label_of(&self, node: &AssetId) -> Option<&str> {
        self.graph_full
            .nodes
            .get(node)
            .filter(|n| n.kind.is_tabular())
            .map(|n| n.label.as_str())
    }

    /// The columns of the table this Protocol produces, in the table's own
    /// order — empty for a Protocol with no profiled table behind it.
    #[must_use]
    pub fn columns(&self) -> &[ColumnFacts] {
        &self.columns
    }

    /// The columns the composition's plots draw, in plot order — one per tile.
    #[must_use]
    pub fn tiles(&self) -> &[ColumnFacts] {
        &self.tiles
    }

    /// The spec Save would write, when this Protocol came from a data file.
    ///
    /// It survives the write: saving does not clear it, so saving twice writes
    /// the same bytes to the same place rather than the second Save finding
    /// nothing to do. `MeridianApp::has_protocol_to_save` is this question
    /// asked of the window, and it is what decides what the **chart command
    /// palette** offers. The inspector rail does not offer Save on any window
    /// — the entry it would draw is the editor's own buffer save, under the
    /// same verb name — see `crate::inspector::dispatchable`.
    #[must_use]
    pub const fn source(&self) -> Option<&OneStepProtocol> {
        self.source.as_ref()
    }

    /// The steps arc generated after the load, when this Protocol has any.
    #[must_use]
    pub const fn generated(&self) -> Option<&crate::generated::GeneratedProtocol> {
        self.generated.as_ref()
    }

    /// Why the folder's steps after the load were not laid out, when they
    /// were not. See [`ProtocolInputs::folder_refused`].
    #[must_use]
    pub fn folder_refused(&self) -> Option<&str> {
        self.folder_refused.as_deref()
    }

    /// Why arc refused to read this Protocol's manifest on the agent-panels
    /// route, when it did. See [`ProtocolInputs::reading_refused`].
    #[must_use]
    pub fn reading_refused(&self) -> Option<&str> {
        self.reading_refused.as_deref()
    }

    /// The model reads the system refused, off the full graph, so a refusal inside a folded
    /// family is still found. See [`crate::refusal::refusals_in_graph`].
    #[must_use]
    pub fn refusals(&self) -> Vec<crate::refusal::Refusal> {
        crate::refusal::refusals_in_graph(&self.graph_full, self.manifest_dir.as_deref())
    }

    /// What the table `node` is belongs to: its name, the step that makes it,
    /// that step's kind and the state the run record gives it, in the words
    /// the steps sheet uses. `None` for a node the graph does not hold, or one
    /// no step makes, such as a file.
    #[must_use]
    pub fn column_table(&self, node: &AssetId) -> Option<crate::inspector::ColumnTable> {
        // Of `node` itself: `inspector` answers for the spine's selection
        // first, which may be another table.
        let facts = inspector_for(
            &self.graph_collapsed,
            &self.assets,
            &self.steps,
            &self.statuses,
            Some(node),
        );
        let step = facts.producing_step?;
        Some(crate::inspector::ColumnTable {
            table: facts.label,
            kind: seam_kind_word(&self.graph_collapsed, &step),
            state: step_status_word(
                facts.status,
                facts.skip_reason,
                self.node_stale_state(node).is_some(),
            ),
            step,
        })
    }

    /// The content hash the run record gives the table `node`, when it gives
    /// one.
    #[must_use]
    pub fn content_hash_of(&self, node: &AssetId) -> Option<&str> {
        self.assets.get(node)?.content_hash.as_deref()
    }

    /// Whether any step in the Protocol has an edit recorded since the last run.
    #[must_use]
    pub fn has_stale_edits(&self) -> bool {
        !self.edits.is_empty()
    }

    /// The stale run state for the step producing `node`, if any.
    #[must_use]
    pub fn node_stale_state(&self, node: &AssetId) -> Option<RunState> {
        let graph = self
            .graph_collapsed
            .nodes
            .get(node)
            .or_else(|| self.graph_full.nodes.get(node))?;
        let step = graph.step.as_ref()?;
        if self.typed.contains_key(step) {
            return None;
        }
        let status = self
            .statuses
            .get(step)
            .copied()
            .unwrap_or(SeamStatus::NotRun);
        if matches!(status, SeamStatus::Running | SeamStatus::Failed) {
            return None;
        }
        let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind())
        });
        let effective = self.edits.apply(step, recorded);
        effective.is_stale().then_some(effective)
    }

    /// The node of the table the step `name` makes, found by its label in the
    /// graph the canvas draws.
    #[must_use]
    pub fn node_of_step_table(&self, name: &str) -> Option<&AssetId> {
        // The graph spells a table case folded, as DuckDB resolves it.
        let name = name.to_lowercase();
        viewable_nodes(&self.graph_collapsed)
            .find(|id| self.label_of(id).map(str::to_lowercase).as_deref() == Some(&*name))
    }

    /// Whether the run record says the step `name` has made its table: it ran
    /// and succeeded, or the run skipped it because its table was already
    /// current. A step whose last run failed has no table to work from, so it
    /// does not count. An edit since the run does not take the table away, so
    /// it is the record alone that answers.
    #[must_use]
    pub fn step_ran(&self, name: &str) -> bool {
        self.steps.get(name).is_some_and(|s| {
            run_state_recorded(Some(s.state), s.skip_reason_kind()) == RunState::Fresh
        })
    }

    /// Whether `step` is made from typed SQL and recorded in no file yet.
    #[must_use]
    pub fn is_typed(&self, step: &str) -> bool {
        self.typed.contains_key(step)
    }

    /// Note that the table the typed step `step` makes holds `rows` rows, for
    /// its row in the spine to say. A step that is not typed is left alone.
    pub fn set_typed_rows(&mut self, step: &str, rows: u64) {
        if let Some(count) = self.typed.get_mut(step) {
            *count = Some(rows);
        }
    }

    /// Select the table the step `name` makes, as a click on its row would.
    pub fn select_step_table(&mut self, name: &str) {
        if let Some(id) = self.node_of_step_table(name).cloned() {
            self.select_id(id);
        }
    }

    /// **The step that makes the selected asset**: the step whose row stands
    /// above the selected row on the spine, and the one `remove-step` acts on.
    /// `None` with no asset selected, and on an input the Protocol reads off
    /// disk. A source host names the step that fetches from it rather than one
    /// that makes it, so it answers `None` too.
    #[must_use]
    pub fn selected_step(&self) -> Option<&StepId> {
        let node = self.graph_collapsed.nodes.get(self.selected.as_ref()?)?;
        if node.kind == AssetKind::Source {
            return None;
        }
        node.step.as_ref()
    }

    /// **The step `remove-step` would remove**: the selected asset's step
    /// ([`Self::selected_step`]), when this Protocol is one Brightfield saves
    /// ([`Self::source`]) and the step is recorded in its folder and is neither
    /// a load nor one of the model's (`fixed_steps`). A step kept and not yet
    /// saved is one too: no file holds it, so the window takes it back in
    /// place of drafting a removal.
    ///
    /// Whether later steps read it is not asked here: that refusal is said in
    /// a sentence naming them, so the verb is offered and refuses
    /// ([`Self::readers_of`]).
    #[must_use]
    pub fn removable_step(&self) -> Option<&StepId> {
        self.source.as_ref()?;
        self.selected_step().filter(|step| {
            !self.fixed_steps.contains(*step)
                && (self.typed.contains_key(*step) || self.graph_full.seams.contains_key(*step))
        })
    }

    /// **The later steps that read what the step `step` makes**, in the order
    /// the Protocol runs them: each step through which an asset `step` makes
    /// flows on, by the lineage the graph draws from each step's SQL, its
    /// `depends_on` and its operator's input. Read off the unfolded graph, so a
    /// reader a family tile or a fold hides is still named.
    #[must_use]
    pub fn readers_of(&self, step: &str) -> Vec<String> {
        readers_in(&self.graph_full, step)
    }

    /// The tables the step `step` makes, by the labels the unfolded graph gives
    /// them, case folded as DuckDB resolves a name.
    #[must_use]
    pub fn tables_of_step(&self, step: &str) -> Vec<String> {
        self.graph_full
            .nodes
            .values()
            .filter(|node| node.kind.is_tabular() && node.step.as_deref() == Some(step))
            .map(|node| node.label.to_lowercase())
            .collect()
    }

    /// Mirror in the steps the chart document holds removed and not yet saved,
    /// so the spine strikes their rows through.
    pub fn set_removing(&mut self, steps: impl IntoIterator<Item = String>) {
        self.removing = steps.into_iter().collect();
    }

    /// Whether the step `step` is drawn removed, as [`Self::set_removing`]
    /// last mirrored it in.
    #[must_use]
    pub fn is_removing(&self, step: &str) -> bool {
        self.removing.contains(step)
    }

    /// Take the step `remove-step` was asked for this frame, if it was.
    pub fn take_remove_ask(&mut self) -> Option<StepId> {
        self.remove_ask.take()
    }

    /// Take whether `open-sources-browser` was asked for since the last call:
    /// `A`, from the spine or the graph, or the palette.
    pub fn take_browser_ask(&mut self) -> bool {
        std::mem::take(&mut self.browser_ask)
    }

    /// Take whether `organise-joins` was asked for since the last call: `o`,
    /// from the spine or the graph, or the palette.
    pub fn take_organise_ask(&mut self) -> bool {
        std::mem::take(&mut self.organise_ask)
    }

    /// `d d`: ask the window to remove the selected asset's step, or to put
    /// back one already removed. Nothing is asked on a step that cannot be
    /// removed.
    fn ask_remove(&mut self) -> bool {
        let Some(step) = self.removable_step().cloned() else {
            return false;
        };
        self.remove_ask = Some(step);
        true
    }

    /// Mirror in which column the chart document has selected, so the
    /// outline's highlight follows it — a column with a tile and one without.
    ///
    /// A column selected anew on the dashboard moves the Outline's cursor to
    /// its row, as the highlight moves: the mirror runs every frame, so only a
    /// change of column is a move.
    pub fn set_selected_column(&mut self, column: Option<&str>) {
        let next = column.map(str::to_string);
        if next.is_some() && next != self.selected_column {
            self.on_column_row = true;
        }
        self.selected_column = next;
    }

    /// Take the column a reader clicked in the outline, if one was clicked
    /// this frame.
    pub fn take_column_pick(&mut self) -> Option<String> {
        self.column_pick.take()
    }

    /// The column the Outline highlights — the one the chart document has
    /// selected — whether or not the Outline's cursor is on its row.
    #[must_use]
    pub fn selected_column(&self) -> Option<&str> {
        self.selected_column.as_deref()
    }

    /// **The column whose row the Outline's cursor is on**, or `None` with the
    /// cursor on a spine row or on no row. What `z` and a channel put on the
    /// channel, and what the palette's `put-column-on-*` rows are offered for.
    #[must_use]
    pub fn outline_column(&self) -> Option<&str> {
        self.selected_column
            .as_deref()
            .filter(|_| self.on_column_row)
    }

    /// Take the column put on a channel from the Outline this frame, if one
    /// was: `z` and the channel, the palette, or a chip on its row.
    pub fn take_column_put(&mut self) -> Option<(ShelfChannel, String)> {
        self.column_put.take()
    }

    /// Put the Outline's column on `channel`: recorded for the window, which
    /// keeps it on the hero's shelf. Nothing is recorded with the cursor on a
    /// spine row. Returns whether a column was put.
    fn put_outline_column(&mut self, channel: ShelfChannel) -> bool {
        let Some(column) = self.outline_column().map(str::to_string) else {
            return false;
        };
        self.column_put = Some((channel, column));
        true
    }

    /// **The Outline's `z` and a channel, its `d d`, and its `A`**: what the
    /// window feeds the model while a dashboard holds the canvas and the
    /// Outline holds the keys. The rest of the Protocol grammar drives the
    /// graph, and is fed while the graph is on the canvas
    /// ([`Self::feed_events`]).
    ///
    /// Returns whether the key was taken: a `z`, or the channel's letter after
    /// one, a `d` while the selected asset's step can be removed, `A`, which
    /// opens the sources browser, or `o`, which organises the joins. Any other
    /// key after a `z` or a `d` lets the chord go and is not taken.
    pub fn feed_column_chord(&mut self, key: egui::Key, mods: egui::Modifiers) -> bool {
        // `A` opens the sources browser from the spine as it does from the
        // graph: it is a key of the Protocol, not of the graph.
        if !self.pending_z && key == egui::Key::A && mods.shift_only() {
            self.pending_d = false;
            if let Some(verb) = self.key_table.get("shift-a").copied() {
                return self.key_dispatch(verb, None);
            }
            return false;
        }
        // `o` organises the Protocol's joins from the spine as from the graph.
        if !self.pending_z && key == egui::Key::O && mods.is_none() {
            self.pending_d = false;
            if let Some(verb) = self.key_table.get("o").copied() {
                return self.key_dispatch(verb, None);
            }
            return false;
        }
        // `d d` on a spine row whose step can be removed, as with the graph on
        // the canvas: the Outline holds the keys, so the chart's own `d` is not
        // pressed by it.
        if key == egui::Key::D && mods.is_none() && self.removable_step().is_some() {
            self.pending_z = false;
            if std::mem::take(&mut self.pending_d) {
                if let Some(verb) = self.key_table.get(REMOVE_STEP_KEYS).copied() {
                    self.key_dispatch(verb, None);
                }
            } else {
                self.pending_d = true;
            }
            return true;
        }
        self.pending_d = false;
        if self.pending_z {
            self.pending_z = false;
            let verb = self
                .chord_verb(key)
                .filter(|v| put_column_channel(v).is_some() && mods.is_none());
            return match verb {
                Some(verb) => {
                    self.key_dispatch(verb, None);
                    true
                }
                None => false,
            };
        }
        if key == egui::Key::Z && mods.is_none() {
            self.pending_z = true;
            return true;
        }
        false
    }

    /// Let a pending `z` go: the keys it was waiting for went elsewhere.
    pub fn drop_chord(&mut self) {
        self.pending_z = false;
        self.pending_d = false;
    }

    /// The verb the registry binds to `z` then `key` in the Protocol context.
    fn chord_verb(&self, key: egui::Key) -> Option<&'static str> {
        let letter = chord_letter(key)?;
        self.key_table.get(&format!("z {letter}")).copied()
    }

    /// Open the Outline's list of `channel`'s columns, headed with `tile`, the
    /// cursor on the column `channels` binds to the channel.
    pub fn open_column_list(&mut self, tile: &str, channel: ShelfChannel, channels: ShelfChannels) {
        let columns = self
            .columns
            .iter()
            .map(|c| ListColumn {
                name: c.column.clone(),
                kind: c.leaf.clone(),
                moments: c.moments.clone(),
            })
            .collect();
        self.column_list = Some(ColumnList::new(ColumnListRequest {
            tile: tile.to_string(),
            channel,
            channels,
            columns,
        }));
        self.list_reports.clear();
    }

    /// Tell the open list what the plot binds now, after a kept column was taken
    /// back: its cursor goes to the column its channel holds again
    /// ([`ColumnList::rebind`]). Nothing when no list is open.
    pub fn rebind_column_list(&mut self, channels: ShelfChannels) {
        if let Some(list) = self.column_list.as_mut() {
            list.rebind(channels);
        }
    }

    /// Hand the open list the channels the plot binds after a keep landed
    /// late, and the settings and marks read from them, moving its cursor to
    /// the row held when it rested on the row held before
    /// ([`ColumnList::rehold`]). Nothing when no list is open.
    pub fn rehold_column_list(
        &mut self,
        channels: ShelfChannels,
        settings: Option<ChannelSettings>,
        marks: Option<Vec<ListMark>>,
    ) {
        if let Some(list) = self.column_list.as_mut() {
            list.rehold(channels, settings, marks);
        }
    }

    /// Hand the open list what the settings of x, y and colour read, which the window reads
    /// from the plot the list belongs to ([`ColumnList::set_settings`]). Nothing
    /// when no list is open.
    pub fn set_column_list_settings(&mut self, settings: ChannelSettings) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_settings(settings);
        }
    }

    /// Update the open list's out-of-range row counts without disturbing its
    /// cursor or open field ([`ColumnList::set_rows_past`]). Nothing when no
    /// list is open.
    pub fn set_column_list_rows_past(&mut self, past: brightfield_render::past_ends::PastEnds) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_rows_past(past);
        }
    }

    /// Hand the open list the Mosaic marks judged against the plot the list
    /// belongs to ([`ColumnList::set_marks`]). Nothing when no list is open.
    pub fn set_column_list_marks(&mut self, marks: Vec<ListMark>) {
        if let Some(list) = self.column_list.as_mut() {
            list.set_marks(marks);
        }
    }

    /// Turn the open list to its settings with the cursor on `row`
    /// ([`ColumnList::open_on_row`]). Says whether it did; false when no list is
    /// open or its channel has no such row.
    pub fn open_column_list_on_row(&mut self, row: &str) -> bool {
        self.column_list
            .as_mut()
            .is_some_and(|list| list.open_on_row(row))
    }

    /// Close the list: the Outline draws its plain column rows again.
    pub fn close_column_list(&mut self) {
        self.column_list = None;
        self.list_reports.clear();
    }

    /// The open list, if a shelf cell is active.
    #[must_use]
    pub fn column_list(&self) -> Option<&ColumnList> {
        self.column_list.as_ref()
    }

    /// Draw the open list as a card hung from the band's cell for its channel,
    /// where the Outline that would draw it is not drawn. `cells` are the
    /// band's, as it drew them. Nothing when no list is open.
    ///
    /// What the card decides — the pointer over a row, a click on one, a click
    /// outside it — is held for the next [`Self::feed_column_list`] exactly as
    /// what the Outline's drawing of the list decides is, so the two places the
    /// list can be drawn end on the same reports.
    pub fn show_column_list_card(
        &mut self,
        ctx: &egui::Context,
        cells: &[egui::Rect; 4],
        mode: Mode,
    ) -> Option<CardDrawn> {
        let list = self.column_list.as_mut()?;
        let cell = cells[list.channel().index()];
        let mut card = list.show_card(ctx, cell, mode);
        if !card.list.reports.is_empty() {
            ctx.request_repaint();
        }
        self.list_reports.append(&mut card.list.reports);
        Some(card)
    }

    /// Hand the open list `events`, and take what it reports, with what a click
    /// on one of its rows reported since the last call. Empty when no list is
    /// open.
    pub fn feed_column_list(&mut self, events: &[egui::Event]) -> Vec<ListReport> {
        let mut out = std::mem::take(&mut self.list_reports);
        if let Some(list) = self.column_list.as_mut() {
            out.extend(list.feed_events(events));
            self.keys_answered.append(&mut list.take_keys_answered());
        }
        out
    }

    /// Record that `column`'s outline row was clicked.
    fn pick_column(&mut self, column: &str) {
        self.column_pick = Some(column.to_string());
        self.selected_column = Some(column.to_string());
        self.on_column_row = true;
    }

    /// Select `id` on the spine, the cursor with it: the click, the jump,
    /// `h j k l`, a drill and a fold each end here, so the Outline's cursor
    /// leaves a column's row for a spine row ([`Self::on_column_row`]).
    fn select_on_spine(&mut self, id: Option<AssetId>) {
        self.selected = id;
        self.on_column_row = false;
    }

    /// The inspector facts for the current selection, or for `canvas_node`
    /// when no asset is explicitly selected — see
    /// [`ProtocolModel::has_selection`], which this agrees with: the two are
    /// read together in `InspectorPane::empty_state` and its `ui`, off the
    /// same subject, so the pane cannot promise a field it then has no
    /// content for —
    /// `switching_to_operator_on_a_fresh_open_describes_the_canvas_held_table`
    /// reads both off one frame.
    #[must_use]
    pub fn inspector(&self, canvas_node: Option<&AssetId>) -> InspectorFacts {
        inspector_for(
            &self.graph_collapsed,
            &self.assets,
            &self.steps,
            &self.statuses,
            self.selected.as_ref().or(canvas_node),
        )
    }

    /// The checks the last run made of the asset `id`, in run order, each
    /// with what the record says it found
    /// ([`brightfield_protocol::checks::checks_reading`]).
    #[must_use]
    pub fn checks_on(&self, id: &AssetId) -> Vec<CheckSection> {
        brightfield_protocol::checks::checks_reading(&self.graph_full, &self.steps, id)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The measures the last run took of the asset `id`, each with the value
    /// the comparison run recorded
    /// ([`brightfield_protocol::checks::measures_of`]).
    #[must_use]
    pub fn measures_on(&self, id: &AssetId) -> Vec<brightfield_protocol::checks::MeasureMove> {
        brightfield_protocol::checks::measures_of(
            &self.graph_full,
            &self.steps,
            &self.previous_measures,
            id,
        )
    }

    /// The folder holding the manifest this model was loaded from on disk, when
    /// loaded offline (`None` for in-memory starts and empty documents).
    #[must_use]
    pub fn manifest_dir(&self) -> Option<&Path> {
        self.manifest_dir.as_deref()
    }

    /// The producing step of the node the Step section describes when that step
    /// is an operator step (`SeamKind::Op`), or `None` for non-operator steps
    /// and unselected states.
    #[must_use]
    pub fn inspected_operator_step(&self, canvas_node: Option<&AssetId>) -> Option<&str> {
        let id = self.selected.as_ref().or(canvas_node)?;
        let step = self.graph_collapsed.nodes.get(id)?.step.as_deref()?;
        let seam = self
            .graph_collapsed
            .seams
            .get(step)
            .or_else(|| self.graph_full.seams.get(step))?;
        matches!(seam.kind, SeamKind::Op { .. }).then_some(step)
    }

    /// The four crumbs that place a view of `node`, which the window's title
    /// reads: the file `node`'s
    /// step read, the step's own name, `node`'s name and `view`.
    ///
    /// `None` where `lineage_crumbs` is — a caller with the window's
    /// title to fall back to should use that instead rather than draw a
    /// partial line.
    #[must_use]
    pub fn view_crumbs(&self, node: &AssetId, view: NodeView) -> Option<Vec<String>> {
        let mut crumbs = self.lineage_crumbs(node)?;
        crumbs.push(view.label().to_string());
        Some(crumbs)
    }

    /// The crumbs that place a dashboard node on the canvas: the
    /// lineage of the table it reads, then **the dashboard's own label as the
    /// node** — where a view of the table would have put a view's word.
    ///
    /// Read off the graph's edge into the dashboard, not off the table this
    /// document holds, so an authored dashboard named `overview` reads
    /// `overview` here and a view's word could not stand in for it.
    ///
    /// `None` when `dashboard` is absent from the collapsed graph, when no edge
    /// feeds it, or where `lineage_crumbs` is for the node that does.
    #[must_use]
    pub fn dashboard_crumbs(&self, dashboard: &AssetId) -> Option<Vec<String>> {
        let node = self.graph_collapsed.nodes.get(dashboard)?;
        let reads = self
            .graph_collapsed
            .edges
            .iter()
            .find(|edge| &edge.to == dashboard)?;
        let mut crumbs = self.lineage_crumbs(&reads.from)?;
        crumbs.push(node.label.clone());
        Some(crumbs)
    }

    /// Where `node` sits, most general first: the file `node`'s step read, the
    /// step's own name and `node`'s name.
    ///
    /// The file is the node at the `from` end of the edge into `node`, spelled
    /// by its file name rather than its full label — a label built from
    /// `depends_on` carries a leading `./` that is not what a stranger typed.
    ///
    /// `None` when `node` is absent from the collapsed graph, when it has no
    /// producing step, or when no edge feeds it.
    fn lineage_crumbs(&self, node: &AssetId) -> Option<Vec<String>> {
        let asset = self.graph_collapsed.nodes.get(node)?;
        let step = asset.step.clone()?;
        let file = self
            .graph_collapsed
            .edges
            .iter()
            .find(|edge| &edge.to == node)
            .and_then(|edge| self.graph_collapsed.nodes.get(&edge.from))
            .map(|from| {
                Path::new(&from.label)
                    .file_name()
                    .map_or_else(|| from.label.clone(), |f| f.to_string_lossy().into_owned())
            })?;
        Some(vec![file, step, asset.label.clone()])
    }

    /// The pane header's crumbs for `node`: the step that made it, then the
    /// node itself (`rank › ranking`).
    ///
    /// A dashboard is made by no step, so its header names the table it
    /// reads, then itself.
    ///
    /// `None` when `node` is absent from the collapsed graph, or when it has
    /// neither a producing step nor a table feeding it.
    #[must_use]
    pub fn header_crumbs(&self, node: &AssetId) -> Option<Vec<String>> {
        let asset = self.graph_collapsed.nodes.get(node)?;
        let made_by = match asset.step.clone() {
            Some(step) => step,
            None => {
                let reads = self
                    .graph_collapsed
                    .edges
                    .iter()
                    .find(|edge| &edge.to == node)?;
                self.graph_collapsed.nodes.get(&reads.from)?.label.clone()
            }
        };
        Some(vec![made_by, asset.label.clone()])
    }

    /// The display label of `node` in the collapsed graph, falling back to its
    /// raw id when absent.
    #[must_use]
    pub fn node_label<'a>(&'a self, node: &'a AssetId) -> &'a str {
        self.graph_collapsed
            .nodes
            .get(node)
            .map_or(node.as_str(), |n| n.label.as_str())
    }

    /// The measured row count of `node`, when a run recorded one.
    #[must_use]
    pub fn node_row_count(&self, node: &AssetId) -> Option<u64> {
        self.assets.get(node).and_then(|meta| meta.row_count)
    }

    /// Whether `node` is a tabular asset whose rows a non-preview run produced:
    /// its asset was materialised (or measured when skipped as current) by a
    /// recorded run, and its producing step is not a typed draft waiting to be
    /// saved.
    #[must_use]
    pub fn node_has_run(&self, node: &AssetId) -> bool {
        if self.run_is_preview() {
            return false;
        }
        let Some(asset) = self.graph_collapsed.nodes.get(node) else {
            return false;
        };
        if !asset.kind.is_tabular() {
            return false;
        }
        if asset
            .step
            .as_deref()
            .is_some_and(|step| self.typed.contains_key(step))
        {
            return false;
        }
        if self
            .assets
            .get(node)
            .is_some_and(|meta| meta.materialized || meta.row_count.is_some())
        {
            return true;
        }
        asset.step.as_deref().is_some_and(|step| {
            self.steps.get(step).is_some_and(|detail| {
                run_state_recorded(Some(detail.state), detail.skip_reason_kind()) == RunState::Fresh
            })
        })
    }

    /// The pane header's right end for `node`: its kind, then its rows when a
    /// run measured them or the session holds them (`held_rows`), such as
    /// "table · 19,028 rows".
    ///
    /// `None` when `node` is absent from the collapsed graph.
    #[must_use]
    pub fn size_note(&self, node: &AssetId, held_rows: Option<u64>) -> Option<String> {
        let asset = self.graph_collapsed.nodes.get(node)?;
        let kind = brightfield_protocol::panel::kind_label(asset.kind);
        let rows = self
            .assets
            .get(node)
            .and_then(|meta| meta.row_count)
            .or_else(|| {
                (self.table.as_ref() == Some(node))
                    .then_some(held_rows)
                    .flatten()
            });
        Some(match rows {
            Some(rows) => format!("{kind} \u{b7} {}", rows_output(rows)),
            None => kind.to_string(),
        })
    }

    /// The drill breadcrumb labels, root → deepest.
    #[must_use]
    pub fn breadcrumb(&self) -> Vec<String> {
        self.nav
            .breadcrumb()
            .iter()
            .map(|id| {
                self.graph_collapsed
                    .nodes
                    .get(id)
                    .map_or_else(|| id.clone(), |n| n.label.clone())
            })
            .collect()
    }

    /// Point the selection (and nav cursor) at `id` — the shared entry a canvas
    /// click and an outline-row click both route through.
    pub fn select_id(&mut self, id: AssetId) {
        self.nav.focus(&id);
        self.select_on_spine(Some(id));
        self.yank_flash = None;
    }

    /// Flip the reading axis and re-lay-out. The nav's spatial geometry is
    /// re-seeded so `hjkl` follow the new axis, and the selection is re-framed —
    /// a transpose is the most disruptive layout change, so (like the drill
    /// actions) it re-centres the selection rather than leaving it off-screen.
    pub fn toggle_flow(&mut self) {
        self.flow = match self.flow {
            Flow::Vertical => Flow::Horizontal,
            Flow::Horizontal => Flow::Vertical,
        };
        self.sync_nav_geometry();
        self.recompute_layout();
        self.request_frame();
    }

    /// Drain a pending yank (the address to copy to the clipboard), if any.
    pub fn take_yank_request(&mut self) -> Option<AssetId> {
        self.yank_request.take()
    }

    /// Feed one frame's egui events, dispatching key presses through the
    /// registry grammar. Returns whether anything changed (a repaint cue).
    ///
    /// `canvas_node` is the node whose view the window's canvas holds —
    /// [`crate::window::CanvasHolds::node`] — passed through to any verb that
    /// needs a subject and finds no explicit selection. See
    /// [`ProtocolModel::has_selection`] for why one can be missing on a window
    /// with something plainly on screen.
    pub fn feed_events(&mut self, events: &[egui::Event], canvas_node: Option<&AssetId>) -> bool {
        let mut changed = false;
        for event in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                changed |= self.feed_key(*key, *modifiers, canvas_node);
            }
        }
        changed
    }

    /// Dispatch a single key press. Handles the `z` chords: `z a` folds, and
    /// `z` then a channel's letter puts the Outline's column on that channel.
    fn feed_key(
        &mut self,
        key: egui::Key,
        mods: egui::Modifiers,
        canvas_node: Option<&AssetId>,
    ) -> bool {
        // Resolve a pending `z` and the key after it to the verb the registry
        // binds to the pair.
        if self.pending_z {
            self.pending_z = false;
            if let Some(verb) = self.chord_verb(key) {
                return self.key_dispatch(verb, canvas_node);
            }
            // Otherwise fall through and treat this key normally.
        }
        if key == egui::Key::Z {
            self.pending_z = true;
            self.pending_d = false;
            return false;
        }
        // `d d`, as vim deletes a line: the first `d` waits for the second, and
        // any other key lets it go and is treated as itself.
        if key == egui::Key::D && mods.is_none() {
            if std::mem::take(&mut self.pending_d) {
                if let Some(verb) = self.key_table.get(REMOVE_STEP_KEYS).copied() {
                    return self.key_dispatch(verb, canvas_node);
                }
                return false;
            }
            self.pending_d = true;
            return false;
        }
        self.pending_d = false;
        // `t` transposes the reading axis — the keyboard twin of the "flow: …"
        // click control.
        if key == egui::Key::T {
            self.toggle_flow();
            return true;
        }
        // Backspace is a plain-key fallback for the widen/reset that Esc drives —
        // an ordinary hardware key that always reaches the app, so widening never
        // depends on a remapped or app-synthesized Escape arriving intact.
        if key == egui::Key::Backspace {
            return self.drill_out();
        }
        let Some(token) = key_token(key, mods) else {
            return false;
        };
        match self.key_table.get(token).copied() {
            Some(verb) => self.key_dispatch(verb, canvas_node),
            None => false,
        }
    }

    /// [`Self::dispatch`] for a verb a key resolved to, noting the verb as the
    /// one its key performed when the model has an arm for it.
    fn key_dispatch(&mut self, verb: &'static str, canvas_node: Option<&AssetId>) -> bool {
        let performed = self.perform(verb, canvas_node);
        if performed.is_some() {
            self.keys_answered.push(verb);
        }
        performed.unwrap_or(false)
    }

    /// The verbs a key performed since this was last called, the open column
    /// list's among them, oldest first.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// Dispatch a resolved verb longname to the model action. Returns whether
    /// state changed. The four motion verbs are bound to fixed vim keys; each
    /// maps to that key's **pixel direction**, and [`ProtocolNav::move_dir`]
    /// resolves the direction to a producer/consumer or sibling by the flow — so
    /// `h`/`l` and `j`/`k` always move along the drawn layout.
    ///
    /// Public because it is now the *second* way a verb reaches the model: a
    /// keystroke resolves through [`ProtocolModel::feed_events`], and a control
    /// a pane declares in its [`Subject`] arrives as a
    /// [`Request::Verb`](brightfield_workbench::Request) the shell drains after
    /// the frame. Both land here, so a click and a keystroke cannot drift into
    /// two implementations of one verb.
    ///
    /// `canvas_node` is threaded through from [`ProtocolModel::feed_events`] /
    /// the window's own `apply` for the one verb that reads it today,
    /// `yank-address` — see `ProtocolModel::yank`.
    pub fn dispatch(&mut self, verb: &str, canvas_node: Option<&AssetId>) -> bool {
        self.perform(verb, canvas_node).unwrap_or(false)
    }

    /// Perform `verb`, and answer whether state changed, or `None` for a verb
    /// the model has no arm for. A caller that must tell "nothing changed" from
    /// "not one of mine" reads the difference; [`Self::dispatch`] does not.
    pub fn perform(&mut self, verb: &str, canvas_node: Option<&AssetId>) -> Option<bool> {
        Some(match verb {
            "protocol-producer" => self.move_dir(Dir::Left), // h
            "protocol-consumer" => self.move_dir(Dir::Right), // l
            "protocol-sibling-next" => {
                if self.show_sheet {
                    self.sheet.cursor_down()
                } else {
                    self.move_dir(Dir::Down) // j
                }
            }
            "protocol-sibling-prev" => {
                if self.show_sheet {
                    self.sheet.cursor_up()
                } else {
                    self.move_dir(Dir::Up) // k
                }
            }
            "toggle-fold" => self.toggle_fold(),
            "protocol-drill-in" => self.drill_in(),
            "protocol-drill-out" => self.drill_out(),
            "open-steps-sheet" => {
                // Toggle, so `S` both opens and closes the sheet — pressing it
                // again is the obvious way back to the canvas (Esc/Backspace also
                // close it via drill_out).
                self.show_sheet = !self.show_sheet;
                true
            }
            "yank-address" => self.yank(canvas_node),
            REMOVE_STEP => self.ask_remove(),
            OPEN_SOURCES_BROWSER => {
                self.browser_ask = true;
                true
            }
            ORGANISE_JOINS => {
                self.organise_ask = true;
                true
            }
            other => self.put_outline_column(put_column_channel(other)?),
        })
    }

    /// Move the cursor one node in the pressed vim direction (resolved to the
    /// on-screen producer/consumer/sibling by the flow); on a real move, re-sync
    /// the selection from the cursor.
    fn move_dir(&mut self, dir: Dir) -> bool {
        if self.nav.move_dir(dir) {
            self.select_on_spine(self.nav.cursor().cloned());
            self.yank_flash = None;
            self.request_frame();
            true
        } else {
            false
        }
    }

    /// Signal that the selection moved under keyboard control, so the canvas
    /// should bring the newly-selected node back into frame if it has scrolled
    /// out of (or near the edge of) the visible viewport.
    fn request_frame(&mut self) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
    }

    /// A monotonic counter that changes each time a keyboard move re-selects a
    /// node — the canvas compares it against the last node it framed and scrolls
    /// the selection into view when it differs.
    #[must_use]
    pub fn frame_gen(&self) -> u64 {
        self.frame_gen
    }

    /// `Enter` — drill into the selected node: push the (deduped) breadcrumb and
    /// focus the canvas on that node's full transitive lineage (every ancestor
    /// upstream that feeds it + every descendant downstream it feeds + the node
    /// itself), re-laid-out and re-rastered so the scope change is visible. A
    /// repeated `Enter` on the same node is a no-op.
    ///
    /// **Drilling closes an open canvas fold; it does not suspend it.** The
    /// scope is induced over the collapsed graph, so the CTEs (or the contracted
    /// chains) leave the screen at this keystroke either way — the only question
    /// is whether the flag leaves with them. Left standing it would put them
    /// back on a later `Esc`, at a
    /// moment the user pressed nothing that means "explode". See
    /// [`ProtocolModel::displayed_graph`] for why `display_expanded` is not
    /// treated the same way.
    fn drill_in(&mut self) -> bool {
        if !self.nav.drill_in() {
            return false;
        }
        self.cte_expanded = false;
        self.chain_contracted = false;
        if let Some(focus) = self.nav.cursor().cloned() {
            let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, &focus);
            self.scope_graph = Some(brightfield_protocol::graph::induced_subgraph(
                &self.graph_collapsed,
                &keep,
            ));
            self.select_on_spine(Some(focus));
            self.yank_flash = None;
        }
        self.request_frame();
        self.recompute_layout();
        true
    }

    /// `Esc` — close the steps sheet if open, else pop one drill level: re-scope
    /// the canvas to the parent crumb's neighbourhood, or clear the scope back to
    /// the whole graph at the root.
    fn drill_out(&mut self) -> bool {
        if self.show_sheet {
            self.show_sheet = false;
            return true;
        }
        if !self.nav.drill_out() {
            return false;
        }
        match self.nav.breadcrumb().last().cloned() {
            Some(parent) => {
                let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, &parent);
                self.scope_graph = Some(brightfield_protocol::graph::induced_subgraph(
                    &self.graph_collapsed,
                    &keep,
                ));
                self.select_on_spine(Some(parent));
            }
            None => {
                self.scope_graph = None;
                self.select_on_spine(self.nav.cursor().cloned());
            }
        }
        self.yank_flash = None;
        self.request_frame();
        self.recompute_layout();
        true
    }

    /// `za` — open or close the detail under the cursor, swapping the displayed
    /// graph and invalidating the layout so the canvas visibly re-lays-out.
    ///
    /// Three things fold, resolved by what the cursor is on:
    /// - a **family tile** unfolds to its members (the original behaviour);
    /// - a node **produced by a `sql:` step** opens that statement's CTEs onto
    ///   the canvas, so the joins inside the step are lineage rather than one
    ///   rectangle;
    /// - a node a **run of single hand-offs would absorb** contracts every such
    ///   run on the canvas to the asset it ends at. The cursor lands on the thing
    ///   that folds away, which is the ordinary meaning of a fold key.
    ///
    /// The three are resolved in that order, and the order is what keeps the
    /// third from shadowing the second: the crosswalk's one CTE-bearing relation
    /// is also the head of a chain, so a chain arm tried first would make the CTE
    /// fold unreachable from the only cursor position it answers to.
    ///
    /// All are the same verb, deliberately. `protocol_key_table` is a
    /// `BTreeMap` keyed by keystroke string, so a second Protocol-context verb
    /// bound to `z a` would silently overwrite the first and which one survived
    /// would depend on the order the registry happens to list them in. Of the
    /// registry's `z` chords `z a` is the fold: `z x`, `z y` and `z c` put the
    /// Outline's column on a channel, and there is no `zo`/`zR`/`zM` family to
    /// extend. So the verb is
    /// broadened, not duplicated.
    ///
    /// **Every path that reports no change leaves the model untouched**, and
    /// the list is longer than "the cursor is on nothing foldable". `za` is a
    /// no-op — no flag flipped, no re-layout, no repaint — when:
    ///
    /// - the cursor is on neither (a source file, an operator's output, a
    ///   family member);
    /// - a **drill scope** is active. The canvas is showing an induced slice,
    ///   and neither fold can be drawn under one, so neither is armed under
    ///   one. This guard runs before [`ProtocolNav::toggle_fold`], so the
    ///   nav's own fold state is not mutated either;
    /// - the cursor is on a SQL-produced node, or on one a chain would absorb,
    ///   while a **family is unfolded**. The full graph is neither an exploded
    ///   graph nor a contracted one (see [`ProtocolModel::displayed_graph`]), so
    ///   opening either canvas fold here could only arm a flag with nothing on
    ///   screen behind it.
    ///
    /// The alternative in each case is a keystroke that changes state the
    /// screen does not reflect, and surfaces it later unbidden. A refused
    /// gesture is the smaller cost.
    ///
    /// When the family arm *does* fire it closes both canvas folds as it goes:
    /// the unfolded graph is neither picture, and a flag that outlived its
    /// picture is the same defect one keystroke later.
    fn toggle_fold(&mut self) -> bool {
        if self.scope_graph.is_some() {
            return false;
        }
        if self.nav.toggle_fold() == FoldOutcome::NotAFamily {
            return self.toggle_canvas_fold();
        }
        self.display_expanded = self.family_ids.iter().any(|id| self.nav.is_expanded(id));
        self.cte_expanded = false;
        self.chain_contracted = false;
        self.select_on_spine(self.nav.cursor().cloned());
        self.recompute_layout();
        true
    }

    /// The two canvas halves of `za`: flip the whole-canvas CTE explode when the
    /// cursor is on a node a `sql:` step produced, else the whole-canvas chain
    /// contraction when it is on a node a chain would absorb — and re-lay-out so
    /// the raster cache drops the picture it was showing.
    ///
    /// Both are refused while a family is unfolded, because
    /// [`ProtocolModel::displayed_graph`] would go on drawing `graph_full`. The
    /// drill-scope half of the same rule is enforced by the caller, before the
    /// nav is touched.
    ///
    /// **Opening one closes the other.** They are two pictures of the same
    /// canvas and there is no third graph that is both, so a flag left standing
    /// behind the other's picture is precisely the armed-but-invisible state the
    /// CTE fold's rules exist to prevent.
    fn toggle_canvas_fold(&mut self) -> bool {
        debug_assert!(
            self.scope_graph.is_none(),
            "toggle_fold refuses inside a drill scope before reaching here"
        );
        if self.display_expanded {
            return false;
        }
        if self.cursor_is_sql_produced() {
            self.cte_expanded = !self.cte_expanded;
            self.chain_contracted = false;
        } else if self
            .nav
            .cursor()
            .is_some_and(|id| self.is_absorbed_by_a_chain(id))
        {
            self.chain_contracted = !self.chain_contracted;
            self.cte_expanded = false;
        } else {
            return false;
        }
        self.recompute_layout();
        true
    }

    /// Whether the node under the cursor was produced by a `sql:` step.
    ///
    /// Read off the COLLAPSED graph, which is the graph the nav walks: a cursor
    /// the nav can hold is always a node of it, exploded or not.
    fn cursor_is_sql_produced(&self) -> bool {
        let Some(cursor) = self.nav.cursor() else {
            return false;
        };
        let Some(step) = self
            .graph_collapsed
            .nodes
            .get(cursor)
            .and_then(|n| n.step.as_ref())
        else {
            return false;
        };
        self.graph_collapsed
            .seams
            .get(step)
            .is_some_and(|seam| matches!(seam.kind, SeamKind::Sql { .. }))
    }

    /// `y` — request the selected asset's dotted address be yanked (the shell
    /// performs the actual clipboard write) and flash a confirmation.
    ///
    /// **A verb that needs a subject.** `self.selected` is `None` on a fresh
    /// data-file open by design — [`ProtocolModel::new`] — but the canvas
    /// already holds a view of the table the file became, held by
    /// `yanking_a_fresh_open_falls_back_to_the_tables_address`. `canvas_node`
    /// is that fallback, so a caller that reaches this method with no
    /// explicit selection still gets the address of what is on screen rather
    /// than a refusal. **This method does not decide when `y` reaches it.**
    /// [`ProtocolModel::feed_events`] runs while the graph is the thing on
    /// the canvas and no overlay is open. A data-file window does not feed this
    /// keystroke to the model today, so the fallback above answers for a caller
    /// that does reach this method rather than promising that every window's `y`
    /// does.
    fn yank(&mut self, canvas_node: Option<&AssetId>) -> bool {
        if let Some(id) = self.selected.clone().or_else(|| canvas_node.cloned()) {
            self.yank_request = Some(id.clone());
            self.yank_flash = Some(id);
            true
        } else {
            false
        }
    }

    /// Recompute the layout for the current displayed graph (scope / expand) +
    /// flow, and bump the generation so the raster cache invalidates.
    ///
    /// # The pixels follow the LAYOUT, not the graph — read this before adding
    /// a fold
    ///
    /// `render_asset_graph_with_status` iterates `layout.positions` and looks
    /// each id up in the graph: **a graph node with no position is silently
    /// skipped, and a position with no node draws nothing.** So the displayed
    /// graph only reaches the screen through this method, and a change to
    /// [`ProtocolModel::displayed_graph`] that does not reach it is invisible
    /// on the canvas *and* invisible to the two committed CTE pixel baselines,
    /// which would stay green photographing the old picture.
    ///
    /// Nothing shipped can hit that today — every fold, drill and flow change
    /// calls this — and the boot layout is laid out over
    /// `graph_collapsed` regardless, so it is only ever the *first* frame that
    /// is layout-pinned. The trap is live for the per-step explode this note's
    /// sibling comment on `cte_expanded` sketches: flipping one step's id in a
    /// set is exactly the kind of edit that reads as "the graph changed, so the
    /// canvas changed". It does not. Re-lay-out, or nothing moves.
    fn recompute_layout(&mut self) {
        let cfg = Self::layout_config(&self.graph_collapsed, self.table.as_ref(), self.flow);
        let laid = {
            let graph = self.displayed_graph();
            brightfield_protocol::layout(graph, &cfg)
        };
        self.layout = laid;
        self.layout_key = (self.display_expanded, self.flow);
        self.layout_gen = self.layout_gen.wrapping_add(1);
    }

    /// The (expanded, flow) view state — the fold + flow half of the cache key.
    #[must_use]
    fn layout_key(&self) -> (bool, Flow) {
        self.layout_key
    }

    /// The seam statuses keyed by step id.
    #[must_use]
    pub fn statuses(&self) -> &BTreeMap<StepId, SeamStatus> {
        &self.statuses
    }

    /// Each step's [`meridian_egui::StepMark`], combining its seam status,
    /// recorded run state, pending edits and typed-SQL status — the same rules
    /// `Self::make_step_row` applies to list rows, so the list, the thin
    /// column and the DAG share one state per step.
    #[must_use]
    pub fn step_marks(&self) -> BTreeMap<StepId, meridian_egui::StepMark> {
        let mut out = BTreeMap::new();
        let mut steps: BTreeSet<&StepId> = self.statuses.keys().collect();
        for node in self.displayed_graph().nodes.values() {
            if let Some(step) = node.step.as_ref() {
                steps.insert(step);
            }
        }
        for step in steps {
            let status = self
                .statuses
                .get(step)
                .copied()
                .unwrap_or(SeamStatus::NotRun);
            let recorded = self.steps.get(step).map_or(RunState::NeverRun, |s| {
                run_state_recorded(Some(s.state), s.skip_reason_kind())
            });
            let effective = self.edits.apply(step, recorded);
            let state = if self.typed.contains_key(step) {
                SpineState::NotRun
            } else {
                crate::spine::spine_state(status, effective)
            };
            out.insert(step.clone(), spine_state_mark(state));
        }
        out
    }

    /// A monotonic counter that changes on every re-layout — the drill/scope
    /// half of the raster cache key (an expand/flow flip alone is not enough to
    /// tell a scope change apart).
    #[must_use]
    fn layout_gen(&self) -> u64 {
        self.layout_gen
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
/// [`Item`] holds a handle to it: the shell hands out exactly one `&mut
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
    /// drawn in, in draw order — captions, spine rows and column rows alike.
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
    /// What a reader asked the canvas to hold this frame — a view row, the
    /// dashboard's row or a view chip on the graph — if one was clicked.
    /// Taken by the window, which owns what the canvas holds.
    canvas_pick: Option<crate::window::CanvasHolds>,
    /// Whether a reader clicked the graph chip in the spine's head this frame.
    /// Taken by the window for the same reason [`ProtocolDoc::canvas_pick`] is.
    graph_pick: bool,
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
    /// What the spine shows while it picks a table for an operation. Set by the
    /// window each frame, and `None` while no operation asks.
    pub spine_pick: Option<SpinePickRows>,
    /// The candidate table whose row was clicked this frame, while the spine
    /// picks. Taken by the window, which holds the pick.
    spine_pick_click: Option<String>,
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
    /// **The column verbs the Outline drew in the last frame** — the chips on
    /// the column row under the pointer — with which one the pointer was on.
    /// Read by the window, which draws the hero with that column as a preview,
    /// and cleared per frame by it for the reason
    /// [`ProtocolDoc::canvas_chips`] is.
    pub outline_chips: Vec<OutlineChipDrawn>,
    /// What the Step section draws below the node's facts when the producing
    /// step is an operator step. Written by the window each frame from
    /// [`crate::operation::StepDescriptions`]; `None` for non-operator steps or
    /// when no Protocol folder or runner backs the document.
    pub step_values: Option<StepValuesView>,
    /// The navigator spine's active width, mirrored here by the window before
    /// the pane draws.
    pub spine_width: crate::spine::SpineWidth,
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
    /// The rail DAG's own raster slot and cached vertical layout, keyed apart
    /// from [`Self::canvas`] under [`RAIL_GRAPH_PANE`].
    rail_graph: RailGraphSlot,
}

/// One step's state mark drawn in the navigator's [`crate::spine::SpineWidth::Thin`] width.
#[derive(Clone, Debug, PartialEq)]
pub struct ThinMarkDrawn {
    /// The step's name (the step row's `label`).
    pub step: String,
    /// The display label shown on hover.
    pub shown: String,
    /// The mark passed to [`meridian_egui::step_mark`].
    pub mark: meridian_egui::StepMark,
    /// Whether this step was marked as focused.
    pub focused: bool,
    /// Where the mark's cell landed on screen.
    pub rect: egui::Rect,
    /// Whether the mark's cell intersected the scroll area's clip rect.
    pub visible: bool,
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
    /// a caption row, which is one string across the row, on a column row of the open list that drew a
    /// rug there in its place ([`Self::rug`]), and on a column row that drew
    /// the column verbs there ([`ProtocolDoc::outline_chips`]).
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
    /// The rect the trailing text occupied: on a column row of the Outline,
    /// its type. `None` on a row with no trailing text, and on a spine row,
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

/// One of the **column verbs** on an Outline row as it was drawn: the chip that
/// puts the row's column on a channel of the hero's shelf, and where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineChipDrawn {
    /// The column the row lists.
    pub column: String,
    /// The channel the chip puts it on.
    pub channel: ShelfChannel,
    /// The verb a click on the chip dispatches — one of [`PUT_COLUMN_VERBS`].
    pub verb: &'static str,
    /// The chip's box, in screen coordinates.
    pub rect: egui::Rect,
    /// Whether the pointer was on the chip: the hero is drawn with the column
    /// on the chip's channel, as a preview, while it is.
    pub hovered: bool,
    /// Whether the chip was clicked on this frame.
    pub clicked: bool,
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
            canvas_pick: None,
            graph_pick: false,
            places: Vec::new(),
            places_drawn: Vec::new(),
            place_ask: None,
            spine_override: None,
            spine_ask: None,
            spine_pick: None,
            spine_pick_click: None,
            returns_to: None,
            canvas_chips: Vec::new(),
            outline_chips: Vec::new(),
            step_values: None,
            spine_width: crate::spine::SpineWidth::List,
            thin_marks: Vec::new(),
            rail_graph_nodes: Vec::new(),
            rail_graph_rect: None,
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
            canvas_pick: None,
            graph_pick: false,
            places: Vec::new(),
            places_drawn: Vec::new(),
            place_ask: None,
            spine_override: None,
            spine_ask: None,
            spine_pick: None,
            spine_pick_click: None,
            returns_to: None,
            canvas_chips: Vec::new(),
            outline_chips: Vec::new(),
            step_values: None,
            spine_width: crate::spine::SpineWidth::List,
            thin_marks: Vec::new(),
            rail_graph_nodes: Vec::new(),
            rail_graph_rect: None,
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
        let key = RailGraphKey {
            expanded,
            generation,
            marks_hash,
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
            brightfield_render::asset_scene::render_asset_graph_with_marks(
                &mut s,
                &layout,
                input.graph,
                input.statuses,
                input.marks,
                None,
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

    /// Whether this document's spine has at least one step row for the thin
    /// column of marks to draw.
    #[must_use]
    pub fn has_thin_steps(&self) -> bool {
        if let Some(o) = &self.spine_override {
            return o
                .spine
                .rows
                .iter()
                .any(|r| matches!(r.role, SpineRole::Step | SpineRole::Model));
        }
        self.model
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
        let (marks, clicked_idx) = spine_thin_ui(ui, &spine, focused_step, mode);
        self.thin_marks = marks;
        self.spine_drawn.clear();
        self.spine_curves.clear();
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
        if let Some(asset_id) = step_target_asset(&spine, idx, &self.model.spine_graph()) {
            self.model.select_id(asset_id);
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
        (
            CanvasKey {
                expanded,
                flow,
                generation: self.model.layout_gen(),
                marks_hash,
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
            brightfield_render::asset_scene::render_asset_graph_with_marks(
                &mut s,
                self.model.layout(),
                self.model.displayed_graph(),
                &self.model.statuses,
                &marks,
                showing,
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
// The panes.
// ---------------------------------------------------------------------------

/// The topological outline rail: one row per asset, in run order.
///
/// A unit struct because it has no view-local state at all — its scroll
/// position is egui's, and everything it draws is a pure function of the
/// document.
struct OutlinePane;

impl Item<ProtocolDoc> for OutlinePane {
    fn item_id(&self) -> ItemId {
        OUTLINE
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (!doc.model.has_assets()).then(|| {
            EmptyState::new(
                ICON_OUTLINE,
                "No assets yet",
                "This protocol declares no assets, so there is nothing to list. \
                 Open a manifest whose steps build at least one table or file.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Protocol", ICON_OUTLINE, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        if doc.spine_width == crate::spine::SpineWidth::Graph {
            if doc.places.is_empty() {
                doc.spine_body = Some(ui.max_rect());
                doc.places_drawn.clear();
            } else {
                let (drawn, place_ask) = places_ui(ui, &doc.places);
                doc.spine_body = Some(ui.available_rect_before_wrap());
                doc.places_drawn = drawn;
                if place_ask.is_some() {
                    doc.place_ask = place_ask;
                    cx.request_repaint();
                }
            }
            doc.spine_drawn.clear();
            doc.spine_curves.clear();
            doc.thin_marks.clear();
            let overridden = doc.spine_override.clone();
            if let Some(o) = overridden {
                let override_hash = hash_graph(&o.graph);
                let focused = o
                    .graph
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label == o.selected_table)
                    .map(|(id, _)| id.clone());
                let input = RailGraphInput {
                    graph: &o.graph,
                    statuses: &o.statuses,
                    marks: &o.marks,
                    override_hash,
                };
                let clicked = doc.draw_rail_graph_over(ui, &input, focused.as_ref(), cx.mode);
                if let Some(id) = clicked {
                    if let Some(table) = o.tables.0.get(&id) {
                        if table != &o.selected_table {
                            doc.spine_ask = Some(SpineAsk::Table(table.clone()));
                            cx.request_repaint();
                        }
                    }
                }
            } else {
                let graph = doc.model.displayed_graph().clone();
                let statuses = doc.model.statuses.clone();
                let marks = doc.model.step_marks();
                let focused = doc.model.selection_site();
                let input = RailGraphInput {
                    graph: &graph,
                    statuses: &statuses,
                    marks: &marks,
                    override_hash: 0,
                };
                let clicked = doc.draw_rail_graph_over(ui, &input, focused.as_ref(), cx.mode);
                if let Some(id) = clicked {
                    doc.model.select_id(id);
                    cx.request_repaint();
                }
            }
            return;
        }
        let overridden = doc.spine_override.clone();
        let spine = match &overridden {
            // The selected table's row is the one marked, and the model's step is a row to go
            // back by, so it is never the selected one here.
            Some(o) => {
                let mut spine = o.spine.clone();
                for row in &mut spine.rows {
                    row.selected = o.tables.table(row) == Some(o.selected_table.as_str());
                }
                spine
            }
            None => doc.model.spine_with_joins(),
        };
        // While the spine picks a table for an operation, a row stands for a
        // table when it is the table's own asset row: under an override, the
        // row the model's table opens from.
        let picking = doc.spine_pick.clone();
        let table_of = |row: &SpineRow| -> Option<String> {
            match &overridden {
                Some(o) => o.tables.table(row).map(str::to_string),
                None => (row.role == SpineRole::Asset).then(|| row.label.clone()),
            }
        };
        let pick_table = |row: &SpineRow| -> Option<String> {
            let pick = picking.as_ref()?;
            let table = table_of(row)?;
            (table.eq_ignore_ascii_case(&pick.in_front) || pick.candidate(&table).is_some())
                .then_some(table)
        };
        let mut spine = spine;
        if let Some(pick) = &picking {
            for row in &mut spine.rows {
                if let Some(table) = pick_table(row) {
                    pick.dress(row, &table);
                } else {
                    row.selected = false;
                }
            }
        }
        let spine = spine;
        let mut pick_clicked: Option<String> = None;
        let columns = doc.model.column_rows();
        let spine_caption = match &overridden {
            Some(o) => o.caption.clone(),
            None => doc.model.spine_caption(),
        };
        let outline_caption = doc.model.outline_caption();
        let holds = doc.canvas_holds.clone();
        // A column's row offers the column verbs only while the dashboard or a
        // draft holds the canvas: the hero they put a column on is drawn there
        // and nowhere else, and a chip that put a column on a chart nobody can
        // see would be a control that does nothing visible.
        let verbs = matches!(
            holds,
            crate::window::CanvasHolds::Dashboard { .. } | crate::window::CanvasHolds::Draft { .. }
        );
        let mut outline_chips: Vec<OutlineChipDrawn> = Vec::new();
        let mut put: Option<(String, &'static str)> = None;
        let mut drawn: Vec<SpineRowDrawn> = Vec::new();
        let mut curves: Vec<SpineCurveDrawn> = Vec::new();
        let mut clicked: Option<AssetId> = None;
        let mut column: Option<String> = None;
        let mut pick: Option<crate::window::CanvasHolds> = None;
        // The pages a click on a dashboard's own row puts on the canvas, each
        // with the table it reads: the chart the document holds, and each
        // table's generated dashboard, which moves the window back to it.
        let pages = doc.model.row_pages();
        let mut graph_picked = false;
        let mut fold_family: Option<AssetId> = None;
        // The list a shelf cell opens takes the columns' place while it is open.
        // It is taken out of the model for the frame, because drawing it moves
        // its cursor under a pointer moving over a row and on a click.
        let mut list = doc.model.column_list.take();
        let mut list_reports: Vec<ListReport> = Vec::new();
        // Whether the chip is a control here. A Protocol with no node that has
        // views — every Protocol read from a manifest — has nothing for the
        // canvas to hold but the graph, so the chip there is a readout of that
        // and not a way anywhere. See `spine_head_row`.
        // An overridden spine is the Protocol's, whose graph the canvas is not holding, so the
        // chip there is a readout.
        let chip_live = overridden.is_none() && doc.model.has_views();
        let holds_graph =
            overridden.is_none() && matches!(holds, crate::window::CanvasHolds::Graph);
        let mut ask: Option<SpineAsk> = None;
        // The open places stand above the spine and do not scroll with it
        // (`places_ui`). The model's, while its spine stands in for this
        // document's, are drawn here too.
        if doc.places.is_empty() {
            doc.spine_body = Some(ui.max_rect());
            doc.places_drawn.clear();
        } else {
            let (drawn, place_ask) = places_ui(ui, &doc.places);
            doc.spine_body = Some(ui.available_rect_before_wrap());
            doc.places_drawn = drawn;
            if place_ask.is_some() {
                doc.place_ask = place_ask;
                cx.request_repaint();
            }
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(spacing::SPACE_1);
                // The spine's caption shares its row with the graph chip at the
                // trailing end; the outline's caption below has the row to
                // itself.
                let style = SpineListStyle {
                    caption: &spine_caption,
                    holds_graph,
                    chip_live,
                    shows: &|row| match &overridden {
                        Some(o) => o.tables.table(row) == Some(o.selected_table.as_str()),
                        None => holds.shows(row),
                    },
                    senses_click: &|row| match &overridden {
                        // While the spine picks, a table the operation can read is the
                        // one kind of row that answers a click.
                        _ if picking.is_some() => pick_table(row).is_some_and(|table| {
                            picking
                                .as_ref()
                                .is_some_and(|pick| pick.candidate(&table).is_some())
                        }),
                        // The table already in the grid is not a control: a click on it would
                        // reopen the rows it is showing.
                        Some(o) => {
                            row.role == SpineRole::Model
                                || o.tables
                                    .table(row)
                                    .is_some_and(|table| table != o.selected_table)
                        }
                        None => default_senses_click(row),
                    },
                    muted: &|row| {
                        picking.as_ref().is_some_and(|pick| {
                            pick_table(row).is_none_or(|table| {
                                pick.dimmed.iter().any(|d| d.eq_ignore_ascii_case(&table))
                            })
                        })
                    },
                    folds: overridden.is_none(),
                };
                let listed = spine_list_ui(ui, &spine, &style, cx.mode);
                graph_picked = listed.graph_picked;
                // A fold control folds the spine's own list, the one list that
                // draws it. While the spine picks, a family's row is not a
                // table, so it is drawn disabled and its control with it.
                if style.folds {
                    fold_family = listed
                        .fold_clicked
                        .and_then(|i| spine.rows.get(i))
                        .and_then(|row| row.fold.as_ref())
                        .map(|fold| fold.family.clone());
                }
                drawn = listed.rows;
                curves = listed.curves;
                if let Some(pick) = &picking {
                    // A click puts the cursor on the table: Enter takes it.
                    pick_clicked = listed
                        .clicked
                        .and_then(|i| spine.rows.get(i))
                        .and_then(&pick_table)
                        .and_then(|table| pick.candidate(&table).map(|(name, _)| name.clone()));
                } else if overridden.is_some() {
                    if let (Some(row), Some(o)) =
                        (listed.clicked.and_then(|i| spine.rows.get(i)), &overridden)
                    {
                        ask = match row.role {
                            SpineRole::Model => Some(SpineAsk::Model),
                            _ => o.tables.table(row).map(|t| SpineAsk::Table(t.to_string())),
                        };
                    }
                } else if let Some(row) = listed.clicked.and_then(|i| spine.rows.get(i)) {
                    match (row.role, row.id.as_ref(), row.view) {
                        // A view row addresses no node the nav can focus — it
                        // names one way of looking at the node above it, and
                        // what it moves is the canvas.
                        (SpineRole::View, Some(id), Some(v)) => {
                            pick = Some(crate::window::CanvasHolds::View {
                                node: id.clone(),
                                view: v,
                            });
                        }
                        // The dashboard's row is an asset row, and what it
                        // moves is the canvas, as the view row it replaced
                        // did: the page is what a reader clicks it to see.
                        (SpineRole::Asset, Some(id), _) if pages.iter().any(|(d, _)| d == id) => {
                            if let Some((node, table)) = pages.iter().find(|(d, _)| d == id) {
                                pick = Some(crate::window::CanvasHolds::Dashboard {
                                    node: node.clone(),
                                    table: table.clone(),
                                });
                            }
                        }
                        (SpineRole::Asset, Some(id), _) => clicked = Some(id.clone()),
                        _ => {}
                    }
                }
                ui.add_space(spacing::SPACE_4);
                if let Some(list) = list.as_mut() {
                    let shown = list.show(ui, cx.mode);
                    drawn.extend(list_records(&shown));
                    list_reports = shown.reports;
                    return;
                }
                drawn.push(caption_row(ui, &outline_caption, cx.mode));
                for row in &columns {
                    let (record, response, chips) = outline_row(ui, row, verbs, cx.mode);
                    drawn.push(record);
                    if let Some(chip) = chips.iter().find(|c| c.clicked) {
                        put = Some((chip.column.clone(), chip.verb));
                    } else if response.clicked() {
                        // A column row addresses no node, so it cannot go
                        // through `select_id` — the nav would be asked to
                        // focus an id absent from its graph.
                        column = Some(row.label.clone());
                    }
                    outline_chips.extend(chips);
                }
            });
        doc.model.column_list = list;
        doc.outline_chips = outline_chips;
        if !list_reports.is_empty() {
            doc.model.list_reports.extend(list_reports);
            cx.request_repaint();
        }
        doc.spine_drawn = drawn;
        doc.spine_curves = curves;
        if ask.is_some() {
            doc.spine_ask = ask;
            cx.request_repaint();
        }
        if pick_clicked.is_some() {
            doc.spine_pick_click = pick_clicked;
            cx.request_repaint();
        }
        if let Some(id) = clicked {
            doc.model.select_id(id);
        }
        if let Some(column) = column.filter(|column| doc.model.holds_column(column)) {
            doc.model.pick_column(&column);
            cx.request_repaint();
        }
        // A click on a chip does what `z` and its channel do, on the chip's
        // row: the row is picked, which puts the Outline's cursor on it, and
        // the verb is dispatched as the chord dispatches it.
        if let Some((column, verb)) = put {
            doc.model.pick_column(&column);
            doc.model.dispatch(verb, None);
            cx.request_repaint();
        }
        if let Some(pick) = pick {
            doc.canvas_pick = Some(pick);
            cx.request_repaint();
        }
        if graph_picked {
            doc.graph_pick = true;
            cx.request_repaint();
        }
        if let Some(family) = fold_family {
            doc.model.toggle_spine_fold(&family);
            cx.request_repaint();
        }
    }
}

/// One open place, as the list above the spine names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceTab {
    /// The node's name, or "Protocol" for the graph.
    pub node: String,
    /// The activity the node is shown in: Grid, Chart or Graph.
    pub activity: &'static str,
    /// Whether this is the current place.
    pub current: bool,
    /// Whether it holds an unsaved draft.
    pub dirty: bool,
}

/// **Draw the open places** above a spine, top to bottom, answering where
/// each was drawn and what the reader asked of one this frame.
///
/// They take at most [`PLACES_MAX_SHARE`] of the pane and scroll in their own
/// area past that, so the spine keeps the rest of the pane however long the
/// list. The current place is scrolled into view when it changes, and not on
/// every frame, which would undo the reader's own scroll. Shared by the Protocol's spine and the
/// model's, which the window draws beside the model pane.
pub fn places_ui(ui: &mut egui::Ui, places: &[PlaceTab]) -> (Vec<PlaceDrawn>, Option<PlaceAsk>) {
    let mut place_ask: Option<PlaceAsk> = None;
    let mut places_drawn: Vec<PlaceDrawn> = Vec::new();
    let current = places.iter().position(|p| p.current);
    let shown_id = ui.id().with("open_places_current");
    let moved = ui.data_mut(|d| {
        let last = d.get_temp::<Option<usize>>(shown_id);
        d.insert_temp(shown_id, current);
        last != Some(current)
    });
    egui::ScrollArea::vertical()
        .id_salt("open_places")
        .max_height(ui.available_height() * PLACES_MAX_SHARE)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // The last place is never closed, so a lone place has no close
            // control to offer.
            let closable = places.len() > 1;
            for (index, place) in places.iter().enumerate() {
                let tab = meridian_egui::VerticalTab::new(&place.node, place.activity)
                    .current(place.current)
                    .dirty(place.dirty)
                    .closable(closable);
                let drawn = meridian_egui::vertical_tab(ui, tab);
                if place.current && moved {
                    drawn.response.scroll_to_me(None);
                }
                places_drawn.push(PlaceDrawn {
                    rect: drawn.response.rect,
                    label: format!("{} \u{b7} {}", place.node, place.activity),
                    current: place.current,
                });
                if drawn.close_clicked {
                    place_ask = Some(PlaceAsk::Close(index));
                } else if drawn.clicked {
                    place_ask = Some(PlaceAsk::Go(index));
                }
            }
        });
    ui.add_space(spacing::SPACE_2);
    (places_drawn, place_ask)
}

/// The most of the spine pane's height the open places take before they
/// scroll in their own area: a third, so the spine keeps the rest.
pub const PLACES_MAX_SHARE: f32 = 1.0 / 3.0;

/// Where an open place was drawn, as a test reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceDrawn {
    /// The row.
    pub rect: egui::Rect,
    /// The tab's accessible name: the node, then its activity.
    pub label: String,
    /// Whether it was drawn as the current place.
    pub current: bool,
}

/// What a reader asked of an open place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAsk {
    /// Bring the place at this index back.
    Go(usize),
    /// Close the place at this index.
    Close(usize),
}

/// What `spine_list_ui` drew: the rows and curves as a test or a later pass
/// reads them, and what the pointer did.
pub struct SpineListDrawn {
    /// The head row first, then each spine row, as the pane records them.
    pub rows: Vec<SpineRowDrawn>,
    pub curves: Vec<SpineCurveDrawn>,
    /// The index, into the `Spine::rows` passed in, of the row clicked.
    pub clicked: Option<usize>,
    /// The index, into the `Spine::rows` passed in, of the row whose fold
    /// control was clicked.
    pub fold_clicked: Option<usize>,
    /// The head row's chip was clicked.
    pub graph_picked: bool,
}

/// How one spine list is dressed: its caption and chip, and which rows carry
/// the on-canvas bar and which are controls. The list is drawn from two places
/// that differ in exactly these.
pub struct SpineListStyle<'a> {
    pub caption: &'a str,
    /// The head row's on-canvas bar.
    pub holds_graph: bool,
    pub chip_live: bool,
    /// The on-canvas bar, per row.
    pub shows: &'a dyn Fn(&SpineRow) -> bool,
    /// Which rows are controls: a click on one is answered, and a click on
    /// any other row is ignored.
    pub senses_click: &'a dyn Fn(&SpineRow) -> bool,
    /// Which rows are drawn faded: none, but while the spine picks a table for
    /// an operation, each row that is not a table and each table the pick
    /// dims. A faded row that is not a control is drawn disabled.
    pub muted: &'a dyn Fn(&SpineRow) -> bool,
    /// Whether a family's row draws its fold control: only where a click on
    /// it is answered, on the document's own spine, where a muted row draws it
    /// disabled. Elsewhere a folded family's row draws its member count alone,
    /// with no control, and an unfolded family's first member draws neither.
    pub folds: bool,
}

/// The rule the outline pane uses for which spine rows are controls: an asset
/// or a view row answers a click, and a step or a caption is a readout.
pub(crate) fn default_senses_click(row: &SpineRow) -> bool {
    matches!(row.role, SpineRole::Asset | SpineRole::View)
}

/// Draws the spine as a list: the head row, each spine row (an `Unjoined` one as
/// a caption), and the join curves in the gutter left of the rows.
///
/// The gutter is the width the join curves are drawn in, left of every spine
/// row's marker, so the rows hang off one ladder whether or not a curve reaches
/// them. It has no width when there is no join, and is at most
/// `SPINE_GUTTER_MAX` wide, as `a_table_joined_to_many_keeps_the_gutter_narrow`
/// pins: past that the lanes narrow, so a table joined to many leaves the rows
/// their room for names.
pub(crate) fn spine_list_ui(
    ui: &mut egui::Ui,
    spine: &Spine,
    style: &SpineListStyle<'_>,
    mode: Mode,
) -> SpineListDrawn {
    let routes = curve_lanes(&spine.join_curves);
    let lanes = routes
        .iter()
        .map(|&(_, _, lane)| lane + 1)
        .max()
        .unwrap_or(0);
    #[allow(clippy::cast_precision_loss)] // a handful of lanes
    let lane_width = if lanes == 0 {
        0.0
    } else {
        (SPINE_GUTTER_MAX / lanes as f32).min(SPINE_LANE)
    };
    #[allow(clippy::cast_precision_loss)] // a handful of lanes
    let gutter = lane_width * lanes as f32;
    let mut curves: Vec<SpineCurveDrawn> = Vec::with_capacity(routes.len());
    let mut rows: Vec<SpineRowDrawn> = Vec::with_capacity(spine.rows.len() + 1);
    let mut clicked = None;
    let mut fold_clicked = None;
    // Every row's gutter is one width: as many lanes as the widest row uses.
    let step_lanes = spine
        .rows
        .iter()
        .flat_map(|row| {
            let l = &row.lanes;
            l.node
                .iter()
                .chain(&l.through)
                .chain(&l.from_above)
                .chain(&l.to_below)
                .map(|lane| lane.saturating_add(1))
        })
        .max()
        .unwrap_or(0);
    // The timeline column is the list's, drawn only once a step has a timing
    // to put in it. Before a run it would mark out a run that has not
    // happened and take half the rail's row from the names.
    let timed = spine
        .rows
        .iter()
        .any(|row| matches!(row.role, SpineRole::Step | SpineRole::Model) && row.timing.is_some());
    let (record, graph_picked) =
        spine_head_row(ui, style.caption, style.holds_graph, style.chip_live, mode);
    rows.push(record);
    let first = rows.len();
    for (i, row) in spine.rows.iter().enumerate() {
        if row.role == SpineRole::Unjoined {
            let mut record = caption_row(ui, &row.label, mode);
            record.role = SpineRole::Unjoined;
            rows.push(record);
            continue;
        }
        let (record, clicks) = spine_row(
            ui,
            row,
            (style.shows)(row),
            ((style.senses_click)(row), (style.muted)(row), style.folds),
            (gutter, step_lanes, timed),
            mode,
        );
        rows.push(record);
        if clicks.row {
            clicked = Some(i);
        }
        if clicks.fold {
            fold_clicked = Some(i);
        }
    }
    for &(from, to, lane) in &routes {
        curves.push(paint_join_curve(
            ui.painter(),
            (&rows[first + from], &rows[first + to]),
            (lane, lane_width),
            mode,
        ));
    }
    SpineListDrawn {
        rows,
        curves,
        clicked,
        fold_clicked,
        graph_picked,
    }
}

/// The rows of a drawn column list as the pane records them: the heading as a
/// caption and each column as a column row, the one under the cursor washed.
fn list_records(shown: &crate::shelf::ListDrawn) -> Vec<SpineRowDrawn> {
    let heading = SpineRowDrawn {
        label: shown.heading_text.clone(),
        kind: String::new(),
        depth: 0,
        marker: SpineMarker::None,
        mark: None,
        duration: None,
        fold_rect: None,
        flag: None,
        role: SpineRole::Caption,
        rect: shown.heading,
        name_rect: shown.heading_name,
        kind_rect: None,
        rug: None,
        on_canvas: None,
        washed: false,
        chip: None,
        control: false,
        struck: false,
        muted: false,
    };
    std::iter::once(heading)
        .chain(shown.rows.iter().map(|row| SpineRowDrawn {
            label: row.column.clone(),
            kind: row.kind.clone().unwrap_or_default(),
            depth: 1,
            marker: SpineMarker::None,
            mark: None,
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::Column,
            rect: row.rect,
            name_rect: row.name_rect,
            kind_rect: row.kind_rect,
            rug: row.rug.clone(),
            on_canvas: None,
            washed: row.bar.is_some(),
            chip: None,
            control: true,
            struck: false,
            muted: false,
        }))
        .collect()
}

/// A **caption row**: one dense row naming the band under it, in the mono face
/// at the reduced size the chrome uses for a readout rather than a label.
///
/// Mono because a caption is read as fields — a word, a name, a count — and the
/// mono face is what keeps the separators lining up between the two captions
/// this pane draws. The size is one step under the UI size, [`caption_font`].
///
/// It allocates a row and senses nothing: a caption is not a control, and a
/// caption that swallowed a click would be a dead zone between two lists that
/// both respond to one.
fn caption_row(ui: &mut egui::Ui, text: &str, mode: Mode) -> SpineRowDrawn {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );
    let ink = chrome::colour(sem.text.muted);
    let painter = ui.painter();
    let left = rect.left() + spacing::SPACE_4;
    let galley = painter.layout_no_wrap(text.to_owned(), caption_font(), ink);
    let name_rect = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley.size(),
    );
    // Clipped to its own row, so a caption too long for a rail dragged narrow
    // is cut at the pane rather than painted across the canvas beside it. The
    // rect handed back is the galley's own, clip or no clip, which is what lets
    // a test ask whether the caption fitted.
    painter
        .with_clip_rect(rect)
        .galley(name_rect.min, galley, ink);
    SpineRowDrawn {
        label: text.to_string(),
        kind: String::new(),
        depth: 0,
        marker: SpineMarker::None,
        mark: None,
        duration: None,
        fold_rect: None,
        flag: None,
        role: SpineRole::Caption,
        rect,
        name_rect,
        kind_rect: None,
        rug: None,
        on_canvas: None,
        washed: false,
        chip: None,
        control: false,
        struck: false,
        muted: false,
    }
}

/// The spine's **head row**: the caption, and the graph chip at its trailing
/// end.
///
/// # Why the chip lives on the caption's row
///
/// It is the one row of the pane that names the whole list rather than a member
/// of it, and the graph is the whole Protocol rather than one of its assets —
/// so the chip that puts the graph on the canvas belongs beside the word
/// `SPINE` and not among the rows. Every other row of the spine addresses one
/// node, and a chip in one of those would be read as addressing that node.
///
/// # The bar as well as the chip
///
/// The graph is not a row of the spine, so until the chip existed no row was
/// marked while the canvas held it — and a spine with no bar anywhere is a
/// spine that has stopped answering *what am I looking at*. It is this row's
/// bar now: the head names the whole Protocol, and the graph is the whole
/// Protocol. Drawn by the same bar in the secondary ink at the leading edge that
/// [`spine_row`] draws, so the mark means one thing wherever it appears.
///
/// # The two states, and the third thing that is not a state
///
/// Filled while the canvas holds the graph, hairline while it holds a view —
/// [`chrome::chip`] draws both and this decides which. `live` is separate and
/// is not a state of the chip: it is whether a click on it can move the canvas
/// at all. On a manifest Protocol — where `graph_takes_the_canvas` is true over
/// the documents and the window's reconciliation pins the latch to `Graph` each
/// frame, so the canvas has the graph and no second thing to give it to — a click
/// would be undone before the next frame drew. So the chip senses hover there
/// rather than pretending, which is the rule `spine_row` follows for a step
/// row.
///
/// Returns the row as it was drawn and whether the chip was clicked.
fn spine_head_row(
    ui: &mut egui::Ui,
    text: &str,
    filled: bool,
    live: bool,
    mode: Mode,
) -> (SpineRowDrawn, bool) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), b.row),
        egui::Sense::hover(),
    );

    // The chip first, because the caption's room is what the chip leaves.
    let font = caption_font();
    let width = chrome::chip_width(ui, GRAPH_CHIP, font.clone());
    let box_ = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - spacing::SPACE_4 - width,
            rect.center().y - control::HEIGHT_XS / 2.0,
        ),
        egui::vec2(width, control::HEIGHT_XS),
    );
    let sense = if live {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = chrome::chip(ui, box_, GRAPH_CHIP, font, filled, sense, mode)
        .on_hover_text(GRAPH_CHIP_HINT);

    let ink = chrome::colour(sem.text.muted);
    let painter = ui.painter();
    let on_canvas = paint_row_marks(
        painter,
        rect,
        RowMarks {
            picked: false,
            hovered: false,
            on_canvas: filled,
        },
        mode,
    );
    let left = rect.left() + spacing::SPACE_4;
    let galley = painter.layout_no_wrap(text.to_owned(), caption_font(), ink);
    let name_rect = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley.size(),
    );
    // Clipped to the room the chip leaves, less one more `SPACE_4` — so a
    // caption too long for a narrow rail is cut before it touches the chip
    // rather than painted under it. The rect handed back is the galley's own,
    // clip or no clip, which is what lets a test ask whether the caption fitted.
    let room = egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2(box_.left() - spacing::SPACE_4, rect.bottom()),
    );
    painter
        .with_clip_rect(room)
        .galley(name_rect.min, galley, ink);

    (
        SpineRowDrawn {
            label: text.to_string(),
            kind: String::new(),
            depth: 0,
            marker: SpineMarker::None,
            mark: None,
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::Caption,
            rect,
            name_rect,
            kind_rect: None,
            rug: None,
            on_canvas,
            washed: false,
            chip: Some(GraphChipDrawn {
                rect: box_,
                filled,
                live,
                hint: GRAPH_CHIP_HINT,
            }),
            control: false,
            struck: false,
            muted: false,
        },
        response.clicked(),
    )
}

/// The word on the chip in the spine's head.
const GRAPH_CHIP: &str = "graph";

/// What hovering the graph chip says. One sentence for both of the chip's
/// states, because the same box puts the graph on the canvas and puts back
/// what the canvas held; the word on the chip alone does not say which.
pub const GRAPH_CHIP_HINT: &str =
    "Switch the canvas between the Protocol's graph and the view it held";

/// One **spine row**, drawn by the design system's step row
/// ([`meridian_egui::step_row()`]): the graph's edges in its gutter with the
/// row's state mark on its lane, an optional fold control, the name, what the
/// row produced, and for a step its timeline bar and duration.
///
/// # The two marks of place
///
/// The row the canvas holds is the step row's *focused* row, its selection
/// wash; [`SpineRow::selected`] is its *cursor*, where the keys act. They are
/// two facts drawn by two marks, so a reader who has picked a row while the
/// canvas shows another is told both, and a row that is both carries both.
///
/// # What a row's mark says
///
/// A step's mark is its [`SpineState`]. A table, a family tile and the model
/// step have no run state of their own, so theirs reads their existence
/// marker: a thing that is there is ok, and one that is not, or is in no file
/// yet, is not run. A step made from typed SQL says `not recorded` where a step
/// that ran says what it made, since its mark alone reads as any step not run.
///
/// # What the row is told
///
/// - A row that is not a control is the step row's inert row: a readout with
///   no click, hover or keyboard focus, its cursor and wash kept.
/// - A step removed and not yet saved is the step row's struck row, its name
///   in the secondary ink with a rule through it, both inside the row so they
///   fade with a muted row.
/// - A family's row where its fold is not answered (`folds` false: another
///   document's spine, the model rail) shows a folded family's member count
///   alone, with no control, and an unfolded family's first member neither.
///
/// # What Brightfield adds over the component
///
/// - A row the spine mutes while it picks a table is drawn disabled, so the
///   tables are what the eye lands on.
/// - A step short of the open standard has a warning flag after its name.
/// - The join curves stay Brightfield's, in `gutter` of room left of the row.
///
/// `timed` says whether any step of the spine has a timing: a spine with none
/// draws no timeline column on any row, so the names take its room.
fn spine_row(
    ui: &mut egui::Ui,
    row: &SpineRow,
    on_canvas: bool,
    (senses_click, muted, folds): (bool, bool, bool),
    (gutter, lanes, timed): (f32, u8, bool),
    mode: Mode,
) -> (SpineRowDrawn, SpineRowClicks) {
    use meridian_egui::{Fold, Gutter, StepEntry, StepRow, Timeline};

    let entry = match row.role {
        SpineRole::Step | SpineRole::Model => StepEntry::Step,
        _ => StepEntry::Table,
    };
    let mark = row
        .state
        .map_or_else(|| marker_mark(row.marker), spine_state_mark);
    let node = row.lanes.node.filter(|_| row.role != SpineRole::View);
    let fold = row.fold.as_ref().filter(|_| folds).map(|f| {
        if f.folded {
            Fold::Folded { members: f.members }
        } else {
            Fold::Unfolded
        }
    });
    let members = row
        .fold
        .as_ref()
        .filter(|f| !folds && f.folded)
        .map(|f| f.members);
    let output = row.output.as_deref();
    let duration = row.timing.as_ref().map(|t| t.duration.as_str());
    let config = |gutter_lanes| {
        let mut config = StepRow::new(
            entry,
            Gutter {
                lanes: gutter_lanes,
                node,
                through: &row.lanes.through,
                from_above: &row.lanes.from_above,
                to_below: &row.lanes.to_below,
            },
            mark,
            row.shown(),
        )
        .focused(on_canvas)
        .cursor(row.selected)
        .inert(!senses_click)
        .struck(row.struck)
        .timeline_column(timed);
        if let Some(output) = output {
            config = config.output(output);
        }
        if let (Some(timing), Some(duration)) = (row.timing.as_ref(), duration) {
            // A step whose record gives it no start draws its duration and no
            // bar: the component draws no bar for a NaN span.
            let (start, end) = timing.span.unwrap_or((f32::NAN, f32::NAN));
            config = config.timeline(Timeline { start, end }, duration);
        }
        if let Some(fold) = fold {
            config = config.fold(fold);
        }
        if let Some(members) = members {
            config = config.members(members);
        }
        config
    };

    let drawn = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if gutter > 0.0 {
                ui.add_space(gutter);
            }
            // A muted row that answers no click is disabled, its fold control
            // with it. A muted row that does answer one (a candidate the pick
            // dims, which a click still puts the cursor on to say why) is
            // drawn as faded as a disabled one, and stays live.
            ui.scope(|ui| {
                if muted && !senses_click {
                    ui.disable();
                } else if muted {
                    ui.multiply_opacity(ui.visuals().disabled_alpha());
                }
                meridian_egui::step_row(ui, config(lanes))
            })
            .inner
        })
        .inner;
    let rect = drawn.response.rect;
    let (fold_rect, name_rect) = (drawn.fold_rect, drawn.name_rect);
    let (timeline_kept, output_kept) = (drawn.timeline_kept, drawn.output_kept);

    let flag = if row.marks.is_empty() {
        None
    } else {
        // The words are on hover over the whole row, whether or not the row
        // had room for the flag, and on a row a pick has disabled as well.
        let words = row.marks.join("\n\n");
        if drawn.response.enabled() {
            drawn.response.clone().on_hover_text(words);
        } else {
            drawn.response.clone().on_disabled_hover_text(words);
        }
        let room_right = name_room_right(ui, rect, output.filter(|_| output_kept), timeline_kept);
        step_row_flag(ui, rect, name_rect, room_right, mode)
    };

    (
        SpineRowDrawn {
            label: row.label.clone(),
            // A row too narrow for its output gives it up, so the record says
            // what was drawn, as it does of the duration.
            kind: output
                .filter(|_| output_kept)
                .unwrap_or_default()
                .to_string(),
            depth: row.depth,
            marker: SpineMarker::None,
            mark: node.map(|_| mark),
            // A row too narrow for its timeline column gives up the bar and the
            // duration together, so the record says what was drawn.
            duration: duration
                .filter(|_| entry == StepEntry::Step && timeline_kept)
                .map(str::to_string),
            fold_rect,
            flag,
            role: row.role,
            rect,
            name_rect,
            kind_rect: None,
            rug: None,
            on_canvas: on_canvas.then_some(rect),
            washed: row.selected,
            chip: None,
            control: senses_click,
            struck: row.struck,
            muted,
        },
        SpineRowClicks {
            row: drawn.clicked,
            fold: drawn.fold_clicked,
        },
    )
}

/// The warning flag a step row draws after its name when the step lacks
/// something against the open standard: a dot in the warning ink with `!` in
/// it, the same treatment as a graph node's issue badge, and the marks' words
/// on hover over the whole row, so the flag says why rather than only that.
///
/// `None` when the name's room has no space left for it before the next
/// column the row kept, and then the flag is not drawn; the row's hover still
/// gives the words.
fn step_row_flag(
    ui: &egui::Ui,
    rect: egui::Rect,
    name_rect: egui::Rect,
    room_right: f32,
    mode: Mode,
) -> Option<egui::Rect> {
    let size = meridian_design::typography::UI_SIZE;
    let left = name_rect.right() + spacing::SPACE_2;
    if name_rect.width() <= 0.0 || left + size > room_right.min(rect.right()) {
        return None;
    }
    let flag = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - size / 2.0),
        egui::vec2(size, size),
    );
    let warning = semantic(mode.is_dark()).role(meridian_design::Role::Warning);
    let painter = ui.painter().with_clip_rect(rect);
    painter.circle_filled(
        flag.center(),
        size / 2.0,
        chrome::colour(warning.background.base),
    );
    painter.text(
        flag.center(),
        egui::Align2::CENTER_CENTER,
        "!",
        egui::FontId::proportional(size * 0.8),
        chrome::colour(warning.foreground.base),
    );
    Some(flag)
}

/// What a click on one spine row asked for.
#[derive(Clone, Copy, Debug, Default)]
struct SpineRowClicks {
    /// The row itself, on a row that is a control.
    row: bool,
    /// Its fold control.
    fold: bool,
}

/// The step mark a step's [`SpineState`] draws, one to one.
#[must_use]
pub fn spine_state_mark(state: SpineState) -> meridian_egui::StepMark {
    use meridian_egui::StepMark;
    match state {
        SpineState::NotRun => StepMark::NotRun,
        SpineState::Running => StepMark::Running,
        SpineState::Ok => StepMark::Ok,
        SpineState::Failed => StepMark::Failed,
        SpineState::Stale => StepMark::Stale,
    }
}

/// Draw the thin column of step marks (`meridian_egui::step_mark`) for the
/// step rows in `spine` (`thin_shows_one_mark_per_step_with_the_focused_one_marked`),
/// inside a vertical scroll area so tall Protocols scroll within the rail.
/// Returns the drawn marks and the index in `spine.rows` of any clicked step.
pub fn spine_thin_ui(
    ui: &mut egui::Ui,
    spine: &Spine,
    focused_row: Option<usize>,
    mode: Mode,
) -> (Vec<ThinMarkDrawn>, Option<usize>) {
    let _ = mode;
    let mut drawn = Vec::new();
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(spacing::SPACE_1);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, spacing::SPACE_1);
            for (idx, row) in spine.rows.iter().enumerate() {
                if !matches!(row.role, SpineRole::Step | SpineRole::Model) {
                    continue;
                }
                let mark = row
                    .state
                    .map_or_else(|| marker_mark(row.marker), spine_state_mark);
                let focused = focused_row == Some(idx);
                let resp = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(spacing::SPACE_2);
                        meridian_egui::step_mark(ui, mark, focused)
                    })
                    .inner;
                let hover = format!("{} ({})", row.shown(), meridian_design::marks::word(mark));
                let resp = resp.on_hover_text(hover);
                if resp.clicked() {
                    clicked = Some(idx);
                }
                let visible = ui.clip_rect().intersects(resp.rect);
                drawn.push(ThinMarkDrawn {
                    step: row.label.clone(),
                    shown: row.shown().to_string(),
                    mark,
                    focused,
                    rect: resp.rect,
                    visible,
                });
            }
        });
    (drawn, clicked)
}

/// The asset id a click on step row `step_idx` focuses: the first asset row
/// listed under that step in `spine`, or the first non-source node produced by
/// the step in `graph`.
fn step_target_asset(spine: &Spine, step_idx: usize, graph: &AssetGraph) -> Option<AssetId> {
    let step = spine.rows.get(step_idx)?;
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
            break;
        }
        if row.role == SpineRole::Asset {
            if let Some(id) = row.id.as_ref() {
                return Some(id.clone());
            }
        }
    }
    graph
        .nodes
        .iter()
        .find(|(_, n)| {
            n.kind != AssetKind::Source && n.step.as_deref() == Some(step.label.as_str())
        })
        .map(|(id, _)| id.clone())
}

/// The model table opened by clicking step row `step_idx` in an overridden
/// model spine.
pub(crate) fn step_target_table(
    spine: &Spine,
    step_idx: usize,
    tables: &SpineTables,
) -> Option<String> {
    for row in spine.rows.iter().skip(step_idx + 1) {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
            break;
        }
        if let Some(table) = tables.table(row) {
            return Some(table.to_string());
        }
    }
    None
}

/// The step row index preceding `selected_table`'s row in an overridden model
/// spine.
fn preceding_step_for_table(
    spine: &Spine,
    tables: &SpineTables,
    selected_table: &str,
) -> Option<usize> {
    let mut last_step: Option<usize> = None;
    for (idx, row) in spine.rows.iter().enumerate() {
        if matches!(row.role, SpineRole::Step | SpineRole::Model) {
            last_step = Some(idx);
        } else if tables.table(row) == Some(selected_table) {
            return last_step;
        }
    }
    None
}

/// The step mark a row with no run state draws, from its existence marker: a
/// thing that is there is ok, and one that is not, or is in no file yet, is not
/// run.
fn marker_mark(marker: SpineMarker) -> meridian_egui::StepMark {
    match marker {
        SpineMarker::Filled => meridian_egui::StepMark::Ok,
        SpineMarker::Hollow | SpineMarker::Unrecorded | SpineMarker::None => {
            meridian_egui::StepMark::NotRun
        }
    }
}

/// Where the name's room ends in a step row drawn in `rect`: the start of the
/// next trailing column the row kept, less the gap before it, or the row's
/// trailing padding when it kept neither. `output` is the output the row kept.
///
/// The step row reports where it drew the name and which columns it kept, not
/// where the output column starts, so the output's left edge is its width back
/// from the timeline column (or the trailing padding), as the row places it.
fn name_room_right(
    ui: &egui::Ui,
    rect: egui::Rect,
    output: Option<&str>,
    timeline_kept: bool,
) -> f32 {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let gap = t.space[3];
    let duration_right = rect.right() - t.space[4];
    let mut right = if timeline_kept {
        duration_right - t.duration_width - gap - t.timeline_width - gap
    } else {
        duration_right
    };
    if let Some(output) = output {
        let width = ui
            .painter()
            .layout_no_wrap(
                output.to_owned(),
                egui::FontId::proportional(meridian_design::typography::UI_SIZE),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        right -= width + gap;
    }
    right
}

/// One outline row: status dot, label, kind — and, when it is the selection,
/// the cursor fill and the bar in the focus ink.
///
/// The row rect is allocated *before* anything is painted into it, which is
/// what lets the fill sit under the content rather than beside it. The version
/// this replaces used `Ui::selectable_label`, whose wash is the framework's,
/// and then swapped the label ink on top of it — two signals for one state, one
/// of them not from the token layer at all.
///
/// A **column** row (`depth` 1) differs in three ways, each of them a fact
/// about the row rather than a decoration: it is indented one rung, it draws no
/// status dot because it has no producing step of its own, and its right edge
/// carries [`OutlineRow::note`] — the leaf of its type — where an asset row
/// carries its kind.
///
/// **Under the pointer, a column's row gives up its type for the column
/// verbs** where `verbs` allows them: three chips, x, y and c, that put the
/// column on that channel of the hero's shelf ([`column_verb_chips`]). The
/// name is then fitted to the room the chips leave, as a list row's name is
/// fitted to the room its rug leaves.
fn outline_row(
    ui: &mut egui::Ui,
    row: &OutlineRow,
    verbs: bool,
    mode: Mode,
) -> (SpineRowDrawn, egui::Response, Vec<OutlineChipDrawn>) {
    let sem = semantic(mode.is_dark());
    let b = control::binding(spacing::ROW_DENSE);
    let sense = egui::Sense::click();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), b.row), sense);
    let painter = ui.painter().clone();
    paint_row_marks(
        &painter,
        rect,
        RowMarks {
            picked: row.selected,
            hovered: response.hovered(),
            on_canvas: false,
        },
        mode,
    );
    let dot = b.icon / 4.0;
    let mut x = rect.left() + b.pad_x + f32::from(row.depth) * spacing::SPACE_4;
    if row.depth == 0 {
        painter.circle_filled(
            egui::pos2(x + dot, rect.center().y),
            dot,
            status_colour(row.status, mode),
        );
    }
    x += b.icon + spacing::ICON_LABEL_GAP;
    let content = egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2(rect.right() - b.pad_x, rect.bottom()),
    );
    // The trailing end's own ui, made on every row whether it draws the chips
    // or not: a child takes one of its parent's automatic ids, so a row that
    // made one only under the pointer would move the ids of every row after it
    // and lose their pointer state for a frame. It is a little taller than the
    // row so the chips are centred on the row's line: the design system's key
    // chip is a point taller than a dense row, and a ui no taller than the row
    // would hang it from the row's top instead.
    let mut trail = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content.expand2(egui::vec2(0.0, spacing::SPACE_2)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let chips = if verbs && row.depth > 0 && ui.rect_contains_pointer(rect) {
        column_verb_chips(&mut trail, &row.label)
    } else {
        Vec::new()
    };
    let primary = chrome::colour(sem.text.primary);
    let right = row.note.as_deref().unwrap_or_else(|| kind_label(row.kind));
    let (name_rect, kind, kind_rect) = match chips.iter().map(|c| c.rect.left()).reduce(f32::min) {
        Some(left) => {
            let room = left - spacing::SPACE_3 - content.left();
            let galley = text_ink::fit(&painter, &row.label, ui_font(), room, primary);
            let at = egui::Rect::from_min_size(
                egui::pos2(content.left(), content.center().y - galley.size().y / 2.0),
                galley.size(),
            );
            painter.galley(at.min, galley, primary);
            (at, String::new(), None)
        }
        None => {
            // The type is laid out first and the name fitted to what is left —
            // the shape [`spine_row`] above already uses, and the shape this
            // row did not. It budgeted characters at both ends
            // (`truncate(.., 26)` and `truncate(.., 20)`) and drew them at
            // opposite anchors, so `updated` and `TIMESTAMP WITH TIME ZONE`
            // arrived on top of one another in a rail this width:
            // `no_two_texts_are_drawn_into_one_place` measured 18 points of
            // shared ink. A character budget is a guess at a width, and twenty
            // characters of that type name is wider than the room this rail
            // leaves.
            let ends = text_ink::row_ends(
                &painter,
                content,
                &text_ink::TwoEndedRow {
                    leading: &row.label,
                    trailing: right,
                    font: ui_font(),
                    gap: spacing::SPACE_3,
                    leading_ink: primary,
                    trailing_ink: chrome::colour(sem.text.muted),
                },
            );
            (ends.leading, right.to_string(), Some(ends.trailing))
        }
    };
    (
        SpineRowDrawn {
            label: row.label.clone(),
            kind,
            depth: row.depth,
            marker: if row.depth == 0 {
                SpineMarker::Filled
            } else {
                SpineMarker::None
            },
            mark: None,
            duration: None,
            fold_rect: None,
            flag: None,
            role: SpineRole::Column,
            rect,
            name_rect,
            kind_rect,
            rug: None,
            on_canvas: None,
            washed: row.selected,
            chip: None,
            control: sense.senses_click(),
            struck: false,
            muted: false,
        },
        response,
        chips,
    )
}

/// [`PUT_COLUMN_VERBS`] with the keys the registry binds each to, in the
/// order the chips read: x, y, colour. Read once, off the registry, so a key
/// moved there moves on the chip and in its tooltip.
fn put_column_bindings() -> &'static [(ShelfChannel, &'static str, &'static str)] {
    static BINDINGS: std::sync::OnceLock<Vec<(ShelfChannel, &'static str, &'static str)>> =
        std::sync::OnceLock::new();
    BINDINGS.get_or_init(|| {
        let reg = brightfield_keys::registry::registry();
        PUT_COLUMN_VERBS
            .iter()
            .filter_map(|(channel, verb)| {
                let keys = reg.iter().find(|v| v.longname == *verb)?.primary_key()?;
                Some((*channel, *verb, keys))
            })
            .collect()
    })
}

/// **The column verbs on `column`'s row**: a key chip per channel, x, y and c,
/// laid right to left from the row's trailing end in `ui` so they read x, y, c.
///
/// Each chip is the design system's [`meridian_egui::key_chip()`] with the
/// channel's letter — the second key of its chord — and its tooltip the design
/// system's action tooltip, naming the verb and its keys. A chip senses a
/// click of its own over the chip's box; the row under it does not see that
/// click.
fn column_verb_chips(ui: &mut egui::Ui, column: &str) -> Vec<OutlineChipDrawn> {
    let mut chips = Vec::new();
    for (channel, verb, keys) in put_column_bindings().iter().rev() {
        let letter = keys.rsplit(' ').next().unwrap_or(keys);
        let chip = meridian_egui::key_chip(ui, letter);
        let hovered = ui.rect_contains_pointer(chip.rect);
        let id = egui::Id::new(("outline-column-verb", column, *verb));
        let click = ui.interact(chip.rect, id, egui::Sense::click());
        let click = meridian_egui::tooltip_for_action(click, verb, Some(keys));
        chips.push(OutlineChipDrawn {
            column: column.to_string(),
            channel: *channel,
            verb,
            rect: chip.rect,
            hovered,
            clicked: click.clicked(),
        });
        ui.add_space(spacing::SPACE_2);
    }
    chips.reverse();
    chips
}

/// What a row of the spine or the Outline is, as far as its paint goes.
#[derive(Clone, Copy)]
struct RowMarks {
    /// The reader picked it: it is the cursor row.
    picked: bool,
    /// The pointer is over a row that would act on a click.
    hovered: bool,
    /// The canvas holds this row's content.
    on_canvas: bool,
}

/// The bar on the leading edge of a row: [`control::ROW_BAR_WIDTH`] wide and as
/// tall as the row.
///
/// Narrow on purpose. It marks a row without indenting one, so the rows above
/// and below it stay on the same ladder — a wider rule would have to take its
/// width out of the row's content and the list would step in and out as the
/// canvas moved.
fn row_bar(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2(rect.left() + control::ROW_BAR_WIDTH, rect.bottom()),
    )
}

/// Paint what a row says about itself under its content, and hand back the bar
/// if it drew one.
///
/// Square: a fill and a bar, no corner, no outline.
///
/// | the row is | fill | bar |
/// |---|---|---|
/// | at rest | none | none |
/// | under the pointer | `rows.hover_background` | none |
/// | on the canvas | none, or the hover fill under the pointer | `text.secondary` |
/// | picked | `rows.cursor_background` | `rows.cursor_bar`, the focus ink |
///
/// The two marks are two facts and stay two — a reader who has picked a column
/// while looking at the dashboard is being told both. **A row that is both
/// picked and on the canvas draws as picked**, because the picked row is where
/// the keys act and the row would otherwise need a bar in two inks at one edge.
fn paint_row_marks(
    painter: &egui::Painter,
    rect: egui::Rect,
    marks: RowMarks,
    mode: Mode,
) -> Option<egui::Rect> {
    let sem = semantic(mode.is_dark());
    let bar = row_bar(rect);
    if marks.picked {
        painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.cursor_background));
        painter.rect_filled(bar, 0.0, chrome::colour(sem.rows.cursor_bar));
        return Some(bar);
    }
    if marks.hovered {
        painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
    }
    marks.on_canvas.then(|| {
        painter.rect_filled(bar, 0.0, chrome::colour(sem.text.secondary));
        bar
    })
}

/// The width of one lane of the spine's gutter, in logical points: what each
/// curve that would otherwise cross another is moved out by.
pub const SPINE_LANE: f32 = spacing::SPACE_3;

/// The widest the spine's gutter is drawn, in logical points: four lanes at
/// [`SPINE_LANE`]. More lanes than that share it, each narrower.
pub const SPINE_GUTTER_MAX: f32 = 4.0 * SPINE_LANE;

/// One **join curve** in the spine's gutter as it was drawn: from the row of
/// the table a join reads from to the row of the table it finds a row in.
#[derive(Clone, Debug, PartialEq)]
pub struct SpineCurveDrawn {
    /// The label of the row the curve starts at.
    pub from: String,
    /// The label of the row it ends at.
    pub to: String,
    /// Its lane, counted out from the markers.
    pub lane: usize,
    /// The curve's start, its two control points and its end, in window-space
    /// logical points.
    pub points: [egui::Pos2; 4],
    /// The leftmost the curve reaches.
    pub reach: f32,
}

/// A lane for each of `curves` (pairs of row indices): the lane nearest the
/// markers that no curve spanning a row of its own span holds, the shorter
/// curves placed first so the longer ones go round them. Each answer is the
/// curve's two rows and its lane, in the order `curves` gives them.
fn curve_lanes(curves: &[(usize, usize)]) -> Vec<(usize, usize, usize)> {
    let span = |&(a, b): &(usize, usize)| (a.min(b), a.max(b));
    let mut order: Vec<usize> = (0..curves.len()).collect();
    order.sort_by_key(|&at| {
        let (top, bottom) = span(&curves[at]);
        (bottom - top, top, at)
    });
    // The rows each lane's curves span.
    let mut taken: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut lanes = vec![0; curves.len()];
    for at in order {
        let (top, bottom) = span(&curves[at]);
        let free = |held: &Vec<(usize, usize)>| held.iter().all(|&(t, b)| bottom < t || top > b);
        let lane = match taken.iter().position(free) {
            Some(lane) => lane,
            None => {
                taken.push(Vec::new());
                taken.len() - 1
            }
        };
        taken[lane].push((top, bottom));
        lanes[at] = lane;
    }
    curves
        .iter()
        .zip(lanes)
        .map(|(&(a, b), lane)| (a, b, lane))
        .collect()
}

/// Paint one join's curve in the spine's gutter, between the markers of the
/// rows `rows` drew, out in lane `lane` of the gutter left of them, whose lanes
/// are each `lane_width` wide.
///
/// In the ink the sources browser draws an accepted join in, so a join reads
/// as the same thing on the canvas it was accepted on and on the spine.
fn paint_join_curve(
    painter: &egui::Painter,
    rows: (&SpineRowDrawn, &SpineRowDrawn),
    (lane, lane_width): (usize, f32),
    mode: Mode,
) -> SpineCurveDrawn {
    let sem = semantic(mode.is_dark());
    let (from, to) = rows;
    // The rows are drawn `gutter` in, so a row's leading edge is the gutter's
    // trailing one.
    let marker_left = from.rect.left();
    // Each end stops a hair short of the row it reaches, and the curve
    // bows out to its lane: a cubic's controls at `control` take its leftmost
    // point three quarters of the way out to them.
    let start = marker_left - spacing::SPACE_1 / 2.0;
    #[allow(clippy::cast_precision_loss)] // a handful of lanes
    let reach = marker_left - lane_width * (lane as f32 + 0.75);
    let control = start - (start - reach) / 0.75;
    let (a, b) = (from.rect.center().y, to.rect.center().y);
    let points = [
        egui::pos2(start, a),
        egui::pos2(control, a),
        egui::pos2(control, b),
        egui::pos2(start, b),
    ];
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
        points,
        false,
        egui::Color32::TRANSPARENT,
        egui::Stroke::new(1.25, chrome::colour(sem.text.link)),
    ));
    SpineCurveDrawn {
        from: from.label.clone(),
        to: to.label.clone(),
        lane,
        points,
        reach,
    }
}

/// The face a caption row is drawn in: the mono family at one step under the UI
/// size.
///
/// One step down because a caption names the band under it rather than
/// competing with it. Mono because a caption's clauses line up between the two
/// captions this pane draws, and a proportional face lines nothing up.
pub(crate) fn caption_font() -> egui::FontId {
    egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0)
}

/// The DAG canvas: the presented Vello raster in a scroll area, with the
/// keyboard cursor ringed and click → select hit-testing.
struct CanvasPane;

impl Item<ProtocolDoc> for CanvasPane {
    fn item_id(&self) -> ItemId {
        CANVAS
    }

    /// The protocol view's **front door**.
    ///
    /// Reached by switching to this view on a launch that named no manifest,
    /// so its prose cannot assume one was opened. The affordance opens the
    /// crosswalk that ships with the binary — see [`crate::starts`] for why it
    /// is an `Action::Open` and not a verb.
    ///
    /// The crosswalk is a manifest with no run behind it, which is the artifact
    /// class [`run_less_manifest_refusal`] gates. It is not exempted here by
    /// being shipped: it is exempted because its label carries
    /// [`starts::RUN_LESS_MARK`], which is the disclosure
    /// [`OFFLINE_VAR`] exists to force, made where the user is looking. That
    /// label is read straight off the [`starts::Start`], so the button and the
    /// exemption cannot say different things.
    ///
    /// The disclosure is made **here**, once, and the layout file remembers the
    /// pick — a later launch reopens the crosswalk without drawing this pane at
    /// all. [`run_less_manifest_refusal`] states that half of the rule.
    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        if !doc.model.displayed_graph().nodes.is_empty() {
            return None;
        }
        let mut empty = EmptyState::new(
            ICON_CANVAS,
            "Nothing to draw",
            "No protocol is open, or the graph in view holds no assets. \
             Start from the example below, or widen the drill scope.",
        );
        if let Some(start) = starts::for_pane(CANVAS) {
            empty = empty.with_next(Affordance::open(start.label, start.id));
        }
        Some(empty)
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Canvas", ICON_CANVAS, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // Recorded *before* the texture check and *outside* the scroll area, so
        // a headless document still reports the box the dock gave this pane.
        // See `ProtocolDoc::viewport`.
        doc.viewport = Some(ui.max_rect());
        // No device behind this document draws no image, and that is the whole
        // of what a missing device costs: a headless document is a test
        // fixture, and its pane is blank rather than apologetic because a
        // message here would be chrome nobody sees. **Where the pane's content
        // sits, and what a click on it resolves to, are facts about the layout
        // and not about the device** — so they are worked out either way, which
        // is what lets a headless frame be clicked.
        let texture = doc.canvas.texture();
        let (w, h) = {
            let l = doc.model.layout();
            (l.width as f32, l.height as f32)
        };
        let mut chips: Vec<CanvasChipDrawn> = Vec::new();
        let mut hit: Option<CanvasHit> = None;
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click_and_drag());
                if let Some(texture) = texture {
                    egui::Image::new((texture, rect.size()))
                        .tint(egui::Color32::WHITE)
                        .paint_at(ui, rect);
                }
                // Where the raster's chips landed on screen, recorded from the
                // origin this frame gave the image — so a scrolled canvas
                // reports where a chip is rather than where it would be at rest.
                for (id, drawn) in &doc.model.layout().view_chips {
                    for chip in drawn {
                        if let Some(view) = NodeView::from_label(&chip.label) {
                            chips.push(CanvasChipDrawn {
                                node: id.clone(),
                                view,
                                rect: node_rect(rect.min, &chip.rect),
                            });
                        }
                    }
                }

                // The keyboard cursor, ringed with the design system's ONE
                // focus ring — `meridian-egui`'s, the same primitive every
                // Meridian surface draws, reading its mode from the themed
                // context. This was the last shell call site of the workbench
                // chrome's second ring implementation; the hand-rolled 2px
                // stroke at a 4px radius both replaced matched nothing else
                // in the product.
                // `selection_site`, not `selected`: while the chain fold is open
                // the selection can name a node the fold absorbed, which the
                // rail and the Operator still answer for and the canvas has
                // no rectangle for. The ring goes on the node it folded into.
                if let Some(sel) = doc.model.selection_site() {
                    if let Some(node) = doc.model.layout().positions.get(&sel).cloned() {
                        let r = node_rect(rect.min, &node);
                        meridian_egui::widgets::focus_ring(ui, r, meridian_design::radius::CONTROL);
                        frame_selection(ui, doc, cx, r);
                    }
                }

                // Click → hit-test canvas-local coords against the layout. A
                // chip moves the canvas and a card moves the selection, and
                // which of the two this was is `hit_test`'s to say.
                if resp.clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let lx = f64::from(p.x - rect.min.x);
                        let ly = f64::from(p.y - rect.min.y);
                        hit = hit_test(doc.model.layout(), lx, ly);
                    }
                }
            });
        doc.canvas_chips = chips;
        match hit {
            Some(CanvasHit::Node(id)) => doc.model.select_id(id),
            // The same channel a view row in the rail reports through, so the
            // window has one writer of what the canvas holds however the
            // gesture arrived.
            Some(CanvasHit::Chip(node, view)) => {
                doc.canvas_pick = Some(crate::window::CanvasHolds::View { node, view });
                cx.request_repaint();
            }
            None => {}
        }
    }
}

/// Frame follows selection: after a keyboard move, if the selected node has
/// scrolled out of the viewport (or is within a small margin of an edge), pan it
/// back into frame. A node that is already comfortably visible is left alone, so
/// manual scrolling is never fought.
fn frame_selection(ui: &mut egui::Ui, doc: &ProtocolDoc, cx: &ItemCtx<'_>, node: egui::Rect) {
    let frame_gen = doc.model.frame_gen();
    let framed_id = egui::Id::new(("proto-canvas-framed-gen", cx.tile));
    let last_framed = ui.ctx().data(|d| d.get_temp::<u64>(framed_id)).unwrap_or(0);
    if frame_gen == last_framed {
        return;
    }
    let margin = spacing::SPACE_7;
    let vis = ui.clip_rect();
    let out_of_frame = node.min.x < vis.min.x + margin
        || node.max.x > vis.max.x - margin
        || node.min.y < vis.min.y + margin
        || node.max.y > vis.max.y - margin;
    if out_of_frame {
        ui.scroll_to_rect(node.expand(margin), None);
    }
    ui.ctx().data_mut(|d| d.insert_temp(framed_id, frame_gen));
}

/// The inspector rail: the selected asset's detail, each field with a
/// plain-language explainer.
struct InspectorPane;

impl Item<ProtocolDoc> for InspectorPane {
    fn item_id(&self) -> ItemId {
        INSPECTOR
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (!doc.model.has_selection(doc.canvas_holds.node())).then(|| {
            EmptyState::new(
                ICON_INSPECTOR,
                "Nothing selected",
                // True whichever the canvas holds. A manifest Protocol's
                // canvas holds the graph, where a node is a real click
                // target; a data-file Protocol's canvas holds a view of the
                // one table (dashboard or grid), which has no node on it at
                // all — an "or" rather than a "click both" leaves the second
                // reader with one fewer option rather than a false one.
                // Neither names "the outline": that word is the column list
                // under the spine now, not this whole rail, whose own strip
                // reads "Protocol".
                "Click a node in the canvas, or an asset row in the rail, to \
                 see its facts here.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        // "Operator", not "Inspector": this pane is the body of the one
        // inspector's Step section, and the rail itself is "Inspector". What
        // this one shows is the selected operator — its address, what
        // produced it, its status.
        Subject::new("Operator", ICON_INSPECTOR, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        let facts = doc.model.inspector(doc.canvas_holds.node());
        let mode = cx.mode;
        // The status band carries the graph's key grammar while the graph is on
        // the canvas, and the key feed runs under that condition plus no
        // overlay open. With an overlay open the status band still reads
        // `y yank` and this clause is still drawn while the key goes to the
        // overlay: the same exposure for both, kept deliberately so the two say
        // the same thing. `CanvasHolds::Graph` is the latched form of the
        // graph-on-canvas condition. `MeridianApp::draw` reconciles the latch
        // at the head of a frame and then mirrors it onto this document, and
        // the mirror is the assignment beside that call rather than something
        // `reconcile_canvas_holds` does — that method writes the window's own
        // field. `a_windows_latched_canvas_agrees_with_the_derived_answer`
        // pins the latch against the derived answer on a manifest window and on
        // a data-file window.
        let key_grammar_fed = matches!(doc.canvas_holds, crate::window::CanvasHolds::Graph);
        // Drawn straight into the inspector's Step section, whose own scroll
        // area scrolls it and keeps its bar clear of the rows' ends.
        let step_values = doc.step_values.as_ref();
        let stale = doc.model.node_stale_state(&facts.address).is_some();
        inspector_body(ui, &facts, step_values, mode, key_grammar_fed, stale);
        if facts.present {
            let checks = doc.model.checks_on(&facts.address);
            let measures = doc.model.measures_on(&facts.address);
            checks_and_measures_ui(ui, &checks, &measures, mode);
        }
    }
}

/// The heading over the checks that read the picked table.
pub const CHECKS_LABEL: &str = "Checks";

/// The heading over the picked table's measures.
pub const MEASURES_LABEL: &str = "Measures";

/// Under the Step section's facts: each check that reads the table with how
/// it fared, its risk line and any failing rows, then each measure of the
/// table with its value and how it moved since the comparison run. Draws
/// nothing for a table the last run neither checked nor measured.
fn checks_and_measures_ui(
    ui: &mut egui::Ui,
    checks: &[CheckSection],
    measures: &[brightfield_protocol::checks::MeasureMove],
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    if !checks.is_empty() {
        section_label(ui, mode, CHECKS_LABEL);
        for check in checks {
            check_ui(ui, check, mode);
        }
    }
    if !measures.is_empty() {
        section_label(ui, mode, MEASURES_LABEL);
        for m in measures {
            ui.label(
                egui::RichText::new(&m.name)
                    .font(mono_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
            ui.label(
                egui::RichText::new(format!("{} \u{b7} {}", m.value_text(), m.change_text()))
                    .font(ui_font())
                    .color(chrome::colour(sem.text.primary)),
            );
        }
    }
}

/// A field heading in the Step section's muted capitals, as [`field`] draws
/// its label.
fn section_label(ui: &mut egui::Ui, mode: Mode, label: &str) {
    let sem = semantic(mode.is_dark());
    ui.add_space(spacing::SPACE_4);
    ui.label(
        egui::RichText::new(label.to_uppercase())
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// One check: its name in the ink of how it fared, [`check_message`] under
/// it, and the rows the run recorded it returning in the grid's table.
fn check_ui(ui: &mut egui::Ui, check: &CheckSection, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let ink = match CheckOutcome::of(check) {
        CheckOutcome::Passed => chrome::tone_colour(Tone::Good, mode),
        CheckOutcome::Warned => chrome::tone_colour(Tone::Warning, mode),
        CheckOutcome::Failed | CheckOutcome::DidNotRun => chrome::tone_colour(Tone::Critical, mode),
    };
    ui.label(egui::RichText::new(&check.name).font(ui_font()).color(ink));
    ui.label(
        egui::RichText::new(check_message(check))
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );
    check_rows_ui(ui, check, mode);
    ui.add_space(spacing::SPACE_4);
}

/// The rows a flagged check's query returned, as the run recorded them, with
/// a line saying how many more it returned than the record keeps.
fn check_rows_ui(ui: &mut egui::Ui, check: &CheckSection, mode: Mode) {
    if check.sample.is_empty() || check.sample_columns.is_empty() {
        return;
    }
    let sem = semantic(mode.is_dark());
    let mut source = crate::data_grid::SampleRows::new(&check.sample_columns, &check.sample);
    let _ =
        crate::data_grid::show_sample(ui, &format!("check-rows-{}", check.name), mode, &mut source);
    let kept = check.sample.len() as u64;
    if check.rows_returned > kept {
        ui.label(
            egui::RichText::new(format!(
                "First {kept} of {} rows, as the run recorded them.",
                check.rows_returned
            ))
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
        );
    }
}

/// The heading the Step section draws over a picked step's reason.
pub const REASON_LABEL: &str = "Why";

/// Muted line drawn in the Step section while `arc step describe` is in flight.
pub const ASKING_STEP_VALUES: &str = "Asking arc for this step's values";

/// Render the selected asset's fields with explainers.
///
/// The asset's label used to be a `heading()` here — a second type size inside
/// a pane whose header band is already its name. It is the pane's content now,
/// at the one UI size, in primary ink.
///
/// `key_grammar_fed` is whether this window feeds the Protocol key grammar
/// this frame — see [`InspectorPane::ui`]. The Address field's explainer
/// names `y` when it is fed, and drops the clause when it is not: this pane
/// draws on a data-file window too, where no keystroke reaches the model,
/// and a hint for a key that does nothing is worse than no hint.
///
/// `stale` is whether an edit since the run has made the producing step stale
/// ([`ProtocolModel::node_stale_state`]), which takes back the Status field's
/// claim that a skipped step is up to date.
fn inspector_body(
    ui: &mut egui::Ui,
    facts: &InspectorFacts,
    step_values: Option<&StepValuesView>,
    mode: Mode,
    key_grammar_fed: bool,
    stale: bool,
) {
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new(&facts.label)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    ui.label(
        egui::RichText::new(kind_gloss(facts.kind))
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );

    field(
        ui,
        mode,
        "Address",
        &facts.address,
        if key_grammar_fed {
            "Stable dotted id for this asset — press y to copy it."
        } else {
            "Stable dotted id for this asset."
        },
        true,
    );

    match &facts.producing_step {
        Some(step) => field(
            ui,
            mode,
            "Produced by",
            step,
            "The step / operator that builds this asset.",
            false,
        ),
        None => field(
            ui,
            mode,
            "Produced by",
            "external input",
            "Fetched from outside the build — nothing in the protocol produces it.",
            false,
        ),
    }

    // Why the step is in the Protocol, in its author's words, beside the step
    // it is the reason for: what it does follows in the Transform below.
    if let Some(reason) = &facts.reason {
        field(
            ui,
            mode,
            REASON_LABEL,
            reason,
            "What this step is for in the Protocol, as its author wrote it.",
            false,
        );
    }

    if let Some(t) = &facts.transform {
        field(
            ui,
            mode,
            "Transform",
            t,
            "How that step derives the asset (operator or SQL model).",
            false,
        );
    }

    field(
        ui,
        mode,
        "Status",
        step_status_word(facts.status, facts.skip_reason, stale),
        step_status_gloss(facts.status, facts.skip_reason, stale),
        false,
    );

    // The data-honesty channel, beside the execution channel above: what the
    // previewed data is worth against the pipeline as it stands, ingested
    // from the contract's recorded state + typed skip reason (see
    // `run_state_recorded`). Only for produced assets — an external input is
    // not run. The view is read-only today, so nothing is locally edited and
    // the recorded verdict is composed against an empty `EditOverlay`; the
    // editing bridge reports into that overlay when it lands.
    if facts.producing_step.is_some() {
        run_state_field(
            ui,
            mode,
            run_state_recorded(facts.step_state, facts.skip_reason),
        );
    }

    // Measured values exist only after a real run; the offline manifest carries
    // lineage only, so say that rather than show blank rows. This is a *field*
    // that is not yet measured, not a pane with nothing in it — the pane's
    // empty state is the `Subject`'s, and it says something else entirely.
    let measured =
        facts.row_count.is_some() || facts.bytes.is_some() || facts.materialized.is_some();
    if measured {
        if let Some(rc) = facts.row_count {
            field(
                ui,
                mode,
                "Rows",
                &rc.to_string(),
                "Row count measured on the last run.",
                false,
            );
        }
        if let Some(b) = facts.bytes {
            field(
                ui,
                mode,
                "Size",
                &human_bytes(b),
                "Bytes written on the last run.",
                false,
            );
        }
        if let Some(m) = facts.materialized {
            field(
                ui,
                mode,
                "Materialized",
                if m { "yes" } else { "no" },
                "Whether the run actually wrote this asset.",
                false,
            );
        }
    } else {
        ui.add_space(spacing::SPACE_4);
        ui.label(
            egui::RichText::new(
                "No measured values yet — this is the offline manifest, which carries lineage \
                 only. Row count, size, and content hash appear once the protocol is run.",
            )
            .font(ui_font())
            .color(chrome::colour(sem.text.muted))
            .italics(),
        );
    }

    if let Some(issue) = &facts.issue {
        field(
            ui,
            mode,
            "Issue",
            issue,
            "Why this step is degraded or opaque, or what it lacks against the open standard and \
             how to fix it.",
            false,
        );
    }

    if let Some(step_values) = step_values {
        match step_values {
            StepValuesView::Pending => {
                ui.add_space(spacing::SPACE_4);
                ui.label(
                    egui::RichText::new(ASKING_STEP_VALUES)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            }
            StepValuesView::Ready(values) => {
                crate::step_values::draw_step_values(ui, values, mode);
            }
            StepValuesView::Failed(sentence) => {
                ui.add_space(spacing::SPACE_4);
                ui.label(
                    egui::RichText::new(sentence)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
            }
        }
    }
}

/// One inspector field: a muted caption, the value, and a one-line explainer.
///
/// `mono` picks the face the *value* is set in. It is true for a value the
/// reader compares character by character — the address — and false for prose.
/// See [`mono_font`] for why it selects a `FontId` rather than chaining
/// `RichText::monospace`.
fn field(ui: &mut egui::Ui, mode: Mode, label: &str, value: &str, explain: &str, mono: bool) {
    let sem = semantic(mode.is_dark());
    ui.add_space(spacing::SPACE_4);
    ui.label(
        egui::RichText::new(label.to_uppercase())
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
    ui.label(
        egui::RichText::new(value)
            .font(if mono { mono_font() } else { ui_font() })
            .color(chrome::colour(sem.text.primary)),
    );
    ui.label(
        egui::RichText::new(explain)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// The S steps sheet: the flat run-ordered step list as a grid.
struct StepsPane;

impl Item<ProtocolDoc> for StepsPane {
    fn item_id(&self) -> ItemId {
        STEPS
    }

    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        doc.model.sheet().is_empty().then(|| {
            EmptyState::new(
                ICON_STEPS,
                "No steps yet",
                "This protocol runs nothing. A manifest with op: or sql: steps \
                 fills this list in run order.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Steps", ICON_STEPS, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // The one Meridian table chrome (`crate::data_grid`): sticky header,
        // the dense row rung, the cursor row under the one selection wash,
        // and the order column right-aligned in the tabular-numeral scope.
        // This retires the bespoke `egui::Grid` render that stood here — and
        // with it the mono-font order column, which was alignment-by-font,
        // the thing the density guideline forbids. The sheet CORE — rows,
        // cursor, ordering — stays in `brightfield_protocol::sheet`,
        // untouched; this pane is only its projection.
        let sheet = doc.model.sheet();
        let mut source = crate::data_grid::StepSheetRows::new(sheet.rows(), sheet.cursor());
        let _ = crate::data_grid::show_table(
            ui,
            "proto-steps-grid",
            cx.mode,
            &mut source,
            crate::data_grid::ColumnWidths::Declared,
            // The plain header: this sheet's columns are a fixed vocabulary of
            // step metadata rather than a table's own, and no profile stands
            // behind them for a band to draw.
            crate::data_grid::HeaderStyle::Plain,
        );
    }
}

/// The console's Run log pane: the log of the last run.
///
/// A unit struct for [`StepsPane`]'s reason — it holds no view-local state.
///
/// **Three states, from two sources.** With no run and no log it draws its
/// empty state — see [`Self::empty_state`]. With a run it heads with that
/// run's id and outcome, the line [`QualityPane`] heads with too. And under
/// the header it draws what the run printed, when the run was taken in this
/// window: `arc` writes no log file, so [`ProtocolModel::run_log`] is carried
/// back from the child the ledger strip's Run control started (see
/// [`crate::run`]), and a document opened from a record draws the header
/// alone. A failed step's error text reaches the reader here.
struct LogPane;

impl Item<ProtocolDoc> for LogPane {
    fn item_id(&self) -> ItemId {
        LOG
    }

    /// The not-run empty state, shown while [`ProtocolModel::run`] is `None`
    /// and no run taken in this window left a log.
    ///
    /// The second half is for a run that ended before `arc` wrote a record —
    /// a manifest it refused, a runner that would not start. There is still no
    /// run to head the pane with, but there is text saying why, and an empty
    /// state over it would hide the one answer the reader has.
    ///
    /// The headline is [`NOT_RUN`] with its first letter raised, so the word
    /// the strip reads and the word this pane heads with cannot drift apart
    /// — `clicking_log_on_the_strip_opens_the_rail_on_the_not_run_empty_state`
    /// reads both off one frame.
    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (doc.model.run().is_none()
            && doc.model.run_log().is_none()
            && doc.model.step_lines().is_empty())
        .then(|| {
            EmptyState::new(
                ICON_LOG,
                not_run_headline(),
                "The last run's log appears here once the Protocol runs.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Run log", ICON_LOG, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        let sem = semantic(cx.mode.is_dark());
        if doc.model.has_live_step_lines() {
            ui.label(
                egui::RichText::new(status_word(SeamStatus::Running))
                    .font(ui_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        } else {
            run_header(ui, &doc.model, cx.mode);
        }
        let lines = doc.model.step_lines();
        let log = doc
            .model
            .run_log()
            .map(str::trim_end)
            .filter(|text| !text.is_empty());
        if !lines.is_empty() || log.is_some() {
            egui::ScrollArea::vertical()
                .id_salt("run-log")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for line in lines {
                        ui.label(
                            egui::RichText::new(line)
                                .font(mono_font())
                                .color(chrome::colour(sem.text.secondary)),
                        );
                    }
                    if let Some(log) = log {
                        ui.label(
                            egui::RichText::new(log)
                                .font(mono_font())
                                .color(chrome::colour(sem.text.secondary)),
                        );
                    }
                });
        }
    }
}

/// The console's Problems pane: each step the last run failed, with what the
/// run record says of it.
///
/// [`LogPane`]'s twin, and separate from it: a log is the run's narration and
/// its problems are what went wrong, and a reader looking for one is not
/// looking for the other. Its id is the Quality pane's it was, so a layout
/// that names that pane still loads.
struct QualityPane;

impl Item<ProtocolDoc> for QualityPane {
    fn item_id(&self) -> ItemId {
        QUALITY
    }

    /// [`LogPane::empty_state`]'s twin, over the same predicate: with no run
    /// and no log it shows the not-run state, and a run that left a log and
    /// no record is one the body says so of.
    fn empty_state(&self, doc: &ProtocolDoc) -> Option<EmptyState> {
        (doc.model.run().is_none() && doc.model.run_log().is_none()).then(|| {
            EmptyState::new(
                ICON_QUALITY,
                not_run_headline(),
                "Each step the last run failed appears here, with why, once the \
                 Protocol runs.",
            )
        })
    }

    fn describe(&self, _doc: &ProtocolDoc) -> Subject {
        Subject::new("Problems", ICON_QUALITY, BindingContext::Protocol)
    }

    fn ui(&mut self, doc: &mut ProtocolDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        run_header(ui, &doc.model, cx.mode);
        let sem = semantic(cx.mode.is_dark());
        let problems = doc.model.problems();
        if problems.is_empty() {
            let said = if doc.model.last_run_unrecorded() {
                NO_RECORD
            } else {
                NO_PROBLEMS
            };
            ui.label(
                egui::RichText::new(said)
                    .font(ui_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("run-problems")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for problem in &problems {
                    let warned = problem
                        .check
                        .as_ref()
                        .is_some_and(|c| CheckOutcome::of(c) == CheckOutcome::Warned);
                    ui.label(
                        egui::RichText::new(&problem.step)
                            .font(ui_font())
                            .color(if warned {
                                chrome::tone_colour(Tone::Warning, cx.mode)
                            } else {
                                status_colour(SeamStatus::Failed, cx.mode)
                            }),
                    );
                    ui.label(
                        egui::RichText::new(&problem.message)
                            .font(mono_font())
                            .color(chrome::colour(sem.text.secondary)),
                    );
                    if let Some(check) = &problem.check {
                        check_rows_ui(ui, check, cx.mode);
                    }
                    ui.add_space(spacing::SPACE_4);
                }
            });
    }
}

/// One failed step of the last run, as the console's Problems pane lists it:
/// see [`ProtocolModel::problems`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The step's label, as the spine names it.
    pub step: String,
    /// What the run record says of the failure. For a check, how it fared and
    /// the risk it guards against ([`check_message`]).
    pub message: String,
    /// What a check step found, when the problem is a check that failed or
    /// warned: its failing rows are drawn under the message.
    pub check: Option<CheckSection>,
}

/// What Problems and the Step section say of a check: how it fared, then the
/// risk it guards against, so a failure reads as what it would have let
/// through. A check whose query did not run gives DuckDB's message instead.
#[must_use]
pub fn check_message(check: &CheckSection) -> String {
    let line = brightfield_protocol::checks::outcome_line(check);
    match (&check.error, check.risk.trim()) {
        (Some(error), _) => format!("{line}: {error}"),
        (None, "") => line,
        (None, risk) => format!("{line}: {risk}"),
    }
}

/// A failed step's message where the run record says nothing of it.
pub const NO_MESSAGE: &str = "The run record gives no reason.";

/// What the run panes head with when the last run wrote no record.
pub const NO_RECORD_HEADING: &str = "last run \u{b7} no record";

/// What Problems says when the last run wrote no record.
pub const NO_RECORD: &str = "The last run wrote no record. The run log says why.";

/// What Problems says over a run that had none.
pub const NO_PROBLEMS: &str = "The last run had no problems.";

/// [`NOT_RUN`] as a headline: sentence case, which the item-registry audit
/// requires of an empty state's headline and which `NOT_RUN` itself is not,
/// because the strip says it mid-line.
fn not_run_headline() -> String {
    let mut chars = NOT_RUN.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// The line the run panes draw when a run stands behind the document: which
/// run, and what it came to.
///
/// The body the two panes share until each has its own content to draw. It
/// reads the same [`ProtocolModel::last_run_word`] the ledger strip reads, so
/// the rail open and the rail closed report one state.
fn run_header(ui: &mut egui::Ui, model: &ProtocolModel, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let line = model.run_heading();
    ui.label(
        egui::RichText::new(line)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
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

/// A seam status as ink.
///
/// The three real statuses take the reserved Meridian status inks through the
/// [`Tone`] vocabulary, so the panel cannot reach past them for an accent.
/// Skipped and not-run are not statuses so much as their absence, and they take
/// quiet ink from the semantic layer: two raw gray rungs used to stand here,
/// which meant a dark-mode panel drew light-mode grays.
fn status_colour(s: SeamStatus, mode: Mode) -> egui::Color32 {
    let sem = semantic(mode.is_dark());
    match s {
        SeamStatus::Ok => chrome::tone_colour(Tone::Good, mode),
        SeamStatus::Running => chrome::tone_colour(Tone::Warning, mode),
        SeamStatus::Failed => chrome::tone_colour(Tone::Critical, mode),
        SeamStatus::Skipped => chrome::colour(sem.text.disabled),
        SeamStatus::NotRun => chrome::colour(sem.text.placeholder),
    }
}

fn status_word(s: SeamStatus) -> &'static str {
    match s {
        SeamStatus::Ok => "ok",
        SeamStatus::Running => "running",
        SeamStatus::Skipped => "skipped",
        SeamStatus::Failed => "failed",
        SeamStatus::NotRun => NOT_RUN,
    }
}

/// Format one step's console line from a live stream entry:
/// `"{step} · {word}"`, with `" · {duration}"` appended when the stream
/// carried a duration (`duration_sec` or a `running` timestamp before the
/// terminal event; today's `arc` writes only `{step, state, ts}` on
/// completion, so real runs produce `"{step} · {word}"` until `arc` emits
/// timing on the stream).
///
/// Uses `status_word` for the state word and [`crate::spine::duration_text`]
/// for the duration. Returns `None` while the step is still `"running"`.
#[must_use]
pub fn format_step_line(
    step: &str,
    entry: &brightfield_protocol::stream::StepStreamEntry,
) -> Option<String> {
    if entry.state == "running" {
        return None;
    }
    let word = match entry.state.as_str() {
        "success" => status_word(SeamStatus::Ok),
        "failed" | "error" => status_word(SeamStatus::Failed),
        "skipped" => status_word(SeamStatus::Skipped),
        other => other,
    };
    Some(match entry.duration_ms {
        Some(ms) => format!(
            "{step} \u{b7} {word} \u{b7} {}",
            crate::spine::duration_text(ms)
        ),
        None => format!("{step} \u{b7} {word}"),
    })
}

fn node_rect(origin: egui::Pos2, r: &Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(origin.x + r.x as f32, origin.y + r.y as f32),
        egui::vec2(r.width as f32, r.height as f32),
    )
}

/// What a click on the DAG canvas landed on.
#[derive(Clone, Debug, PartialEq)]
enum CanvasHit {
    /// A node's card — the click selects it.
    Node(AssetId),
    /// One of a node's **view chips**, which sits inside that node's card and
    /// is resolved before it. The click moves the canvas rather than the
    /// selection.
    Chip(AssetId, NodeView),
}

/// Whether `(lx, ly)` is inside `r`.
fn inside(r: &Rect, lx: f64, ly: f64) -> bool {
    lx >= r.x && lx <= r.x + r.width && ly >= r.y && ly <= r.y + r.height
}

/// What the canvas has at `(lx, ly)`, in canvas-local coordinates.
///
/// **Chips before cards, and the order is the whole of it.** A chip is drawn
/// inside the foot of the node it belongs to, so a point on a chip is a point
/// on that node too, and a walk that asked the cards first would resolve to
/// `Node` for a click anywhere on a chip — the chips would draw perfectly and
/// go dead. `clicking_a_view_chip_on_the_graph_puts_that_view_on_the_canvas`
/// is what holds the order: it clicks the middle of the `grid` chip and reads
/// the canvas back.
///
/// Cards are id-descending, as they were, so the topmost of two overlapping
/// cards wins.
fn hit_test(layout: &Layout, lx: f64, ly: f64) -> Option<CanvasHit> {
    for (id, chips) in &layout.view_chips {
        for chip in chips {
            if inside(&chip.rect, lx, ly) {
                if let Some(view) = NodeView::from_label(&chip.label) {
                    return Some(CanvasHit::Chip(id.clone(), view));
                }
            }
        }
    }
    layout
        .positions
        .iter()
        .rev()
        .find(|(_, r)| inside(r, lx, ly))
        .map(|(id, _)| CanvasHit::Node(id.clone()))
}

/// A plain-language gloss of an [`AssetKind`] for the inspector subtitle.
fn kind_gloss(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Source => "source · an external origin fetched into the build",
        AssetKind::File => "file · a file on disk a step writes or reads",
        AssetKind::Table => "table · a durable relation other steps read",
        AssetKind::Internal => "internal · a statement intermediate inside one model",
        AssetKind::Dataset => "dataset · the published output artefact (the sink)",
        AssetKind::Family => "family · a collapsed group of parameterised steps",
        AssetKind::Opaque => "opaque · a degraded or unreadable step",
        AssetKind::Dashboard => "dashboard · a composed page with a mosaic spec of its own",
        AssetKind::Chart => "chart · one plot with a mosaic spec of its own",
    }
}

/// The word for a step's run status, given the skip reason its record carries
/// and whether an edit since that record has made the step stale.
///
/// A skip the runner proved current reads [`brightfield_protocol::UP_TO_DATE`]
/// rather than `skipped`: reopening a Protocol previews its steps, which makes
/// their tables, and the next run skips them as current. `skipped` beside a
/// grid showing the table's rows read as "this step did not happen". The Steps
/// sheet spells the same state the same way. An edit to the step, or to one
/// above it, since the run overtakes the proof, so a `stale` step keeps
/// `skipped`.
fn step_status_word(s: SeamStatus, skip: Option<SkipReason>, stale: bool) -> &'static str {
    if !stale && proven_current(s, skip) {
        brightfield_protocol::UP_TO_DATE
    } else {
        status_word(s)
    }
}

/// Put `skipped` back on each Steps sheet row that reads up to date while
/// `edits` have made its step stale since the run, as the Inspector and the
/// spine do: the run's proof that the table is current no longer holds.
fn overtake_up_to_date(rows: &mut [StepRow], edits: &EditOverlay) {
    for row in rows {
        if row.status == brightfield_protocol::UP_TO_DATE
            && edits.apply(&row.name, RunState::Fresh).is_stale()
        {
            row.status = status_word(SeamStatus::Skipped);
        }
    }
}

/// Whether a step's status is a skip whose reason proves its table current.
fn proven_current(s: SeamStatus, skip: Option<SkipReason>) -> bool {
    s == SeamStatus::Skipped && skip.is_some_and(SkipReason::proves_fresh)
}

/// The inspector's one-line explanation of a step's run status.
fn step_status_gloss(s: SeamStatus, skip: Option<SkipReason>, stale: bool) -> &'static str {
    if !stale && proven_current(s, skip) {
        "Not run again: nothing it reads or does changed, so its table is current."
    } else {
        status_gloss(s)
    }
}

/// A one-line explanation of a run status for the inspector.
fn status_gloss(s: SeamStatus) -> &'static str {
    match s {
        SeamStatus::Ok => "Ran successfully on the last run.",
        SeamStatus::Running => "Currently running.",
        SeamStatus::Skipped => "Skipped — already up to date, or gated off.",
        SeamStatus::Failed => "Failed on the last run — check the run log.",
        SeamStatus::NotRun => {
            "No recorded state — an input the run did not produce, or a Protocol with no run \
             behind it."
        }
    }
}

// ---------------------------------------------------------------------------
// Run-state: the data-honesty channel of the status/inspector region.
//
// The inspector's "Status" field is the *execution* channel — what the run
// did (ok / skipped / failed). Run-state is the other channel: what the
// previewed DATA is worth against the pipeline as it currently stands. The
// two deliberately disagree in one famous case — a hash-clean skip is
// "skipped" as execution and "fresh" as data — which is why they are two
// fields and not one.
//
// Everything here INGESTS. The run contract already records each step's
// terminal state and a typed skip reason computed by the engine's own
// staleness pass; nothing in this shell re-derives freshness from hashes.
// What the shell adds is the one thing only it can know: the edits the user
// has made since that record was written, and which previews those edits
// invalidate — a walk over the lineage the contract recorded, not a second
// staleness computation.
// ---------------------------------------------------------------------------

/// The run contract's own verdict on a step's data, ingested — never
/// recomputed — from its recorded terminal state and typed skip reason.
///
/// - a recorded success is [`RunState::Fresh`];
/// - a skip is [`RunState::Fresh`] only when its typed reason is the engine's
///   freshness proof (`hash_clean` / the precondition pair) — an unproven
///   skip refuses the claim and reads [`RunState::NeverRun`], the safe
///   direction;
/// - a recorded failure is [`RunState::Failed`];
/// - no record at all (an unrun step, the offline manifest, an external
///   input's absent producer) is [`RunState::NeverRun`] — never silently
///   dressed as fresh.
#[must_use]
pub fn run_state_recorded(state: Option<StepState>, skip: Option<SkipReason>) -> RunState {
    match state {
        None | Some(StepState::Unknown) => RunState::NeverRun,
        Some(StepState::Failed) => RunState::Failed,
        Some(StepState::Success) => RunState::Fresh,
        Some(StepState::Skipped) => match skip {
            Some(reason) if reason.proves_fresh() => RunState::Fresh,
            _ => RunState::NeverRun,
        },
    }
}

/// The view-local edit overlay: which steps have been edited since the run
/// contract was emitted, and which other steps those edits drag stale.
///
/// This is the propagation-in-the-representation piece: marking step 2 edited
/// labels steps 3..7 stale **without running anything** — the contract on
/// disk still says fresh, and stays authoritative for everything the edits do
/// not reach. The drag itself is
/// [`brightfield_protocol::downstream_steps`], a walk over the lineage the
/// contract recorded (the engine's own staleness pass drags dependents the
/// same way at run time; this is its representation-side mirror, not a rival
/// computation).
///
/// No editor surface feeds this yet — the protocol view is read-only today,
/// so the live panes compose against an empty overlay and the recorded
/// verdict is the whole truth. The type exists now so the editing bridge has
/// one honest place to report into, and so the honesty property is pinned by
/// tests before any editor ships.
#[derive(Debug, Clone, Default)]
pub struct EditOverlay {
    /// Steps edited since the contract was emitted.
    edited: BTreeSet<StepId>,
    /// Steps the edits drag stale, through the recorded lineage.
    dragged: BTreeSet<StepId>,
}

impl EditOverlay {
    /// Record an edit to `step` and re-derive the drag through `graph` — in
    /// the representation only; nothing runs.
    pub fn mark_edited(&mut self, step: impl Into<String>, graph: &AssetGraph) {
        self.edited.insert(step.into());
        self.dragged = brightfield_protocol::downstream_steps(graph, &self.edited);
    }

    /// Whether nothing has been edited (the read-only view's standing state).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.edited.is_empty()
    }

    /// The overlay's verdict for `step`, given the contract's `recorded` one.
    ///
    /// Precedence, most-recent-fact first: the user's own edit to this step
    /// beats everything (whatever the data was, the definition has left it
    /// behind); a recorded failure stays visible under an upstream edit (both
    /// are non-current, and the failure is the more actionable signal); an
    /// upstream edit drags an otherwise fresh or unrun step; everything else
    /// keeps the contract's word.
    #[must_use]
    pub fn apply(&self, step: &str, recorded: RunState) -> RunState {
        if self.edited.contains(step) {
            return RunState::StaleOwnEdit;
        }
        if recorded != RunState::Failed && self.dragged.contains(step) {
            return RunState::StaleUpstream;
        }
        recorded
    }
}

/// One inspector row for the data-honesty channel: caption, the run-state's
/// own label in its own tone ink, and its gloss. Not [`field`], deliberately —
/// a run-state is the one inspector value whose *ink* carries meaning (fresh
/// green, stale warning, never-run neutral), and the label + tone pair is
/// what keeps never-run visually distinct from fresh.
fn run_state_field(ui: &mut egui::Ui, mode: Mode, state: RunState) {
    let sem = semantic(mode.is_dark());
    ui.add_space(spacing::SPACE_4);
    ui.label(
        egui::RichText::new("DATA")
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
    ui.label(
        egui::RichText::new(state.label())
            .font(ui_font())
            .color(chrome::tone_colour(state.tone(), mode)),
    );
    ui.label(
        egui::RichText::new(state.gloss())
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// Human-readable byte size (1 KiB steps), for the inspector's measured Size.
///
/// Crate-visible so [`crate::remote`]'s fetch readout counts in the same
/// units and the same words the inspector's Size does — a card saying
/// `4.1 MB` and an inspector saying `4.2 MB` about one file is a difference a
/// reader has to explain to themselves.
pub(crate) fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

/// The key grammar line for the graph canvas or its steps sheet, drawn in the
/// status band's centre while the graph holds the canvas.
#[must_use]
pub(crate) fn graph_grammar_line(model: &ProtocolModel) -> &'static str {
    // The motion keys follow the drawn flow: along it, produce/consume; across
    // it, siblings. Spell out which keys are which for the current axis.
    if model.show_sheet() {
        // The sheet takes j/k for row motion, so spell out the way back to the canvas.
        "j/k rows   S / Esc / ⌫ back to canvas   y yank"
    } else {
        match model.flow() {
            Flow::Vertical => {
                "k/j producer·consumer   h/l siblings   za fold   t flip   Enter lineage   Esc/⌫ widen   S steps   y yank"
            }
            Flow::Horizontal => {
                "h/l producer·consumer   j/k siblings   za fold   t flip   Enter lineage   Esc/⌫ widen   S steps   y yank"
            }
        }
    }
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

    const EDGAR: &str = "../../examples/protocol/edgar_gleif/arcform.yaml";

    /// A verb the model has no arm for is not one of its own, which `perform`
    /// tells from one of its own that left the model as it was.
    #[test]
    fn perform_answers_none_for_a_verb_it_has_no_arm_for() {
        let mut m = model();
        assert_eq!(m.perform("zoom-in", None), None);
        assert_eq!(m.perform("no-such-verb", None), None);
        assert!(m.perform("open-steps-sheet", None).is_some());
        // No column under the Outline's cursor: the model's own verb, and
        // nothing put.
        assert_eq!(m.perform("put-column-on-x", None), Some(false));
        assert!(!m.dispatch("zoom-in", None));
        assert!(
            m.take_keys_answered().is_empty(),
            "a verb performed by a call is not one a key performed"
        );
    }

    fn model() -> ProtocolModel {
        let inputs = load_protocol_offline(EDGAR).expect("load edgar_gleif");
        ProtocolModel::new(inputs, Flow::Vertical)
    }

    /// The text each shape painted, nested shapes included.
    fn painted_text(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// **The Step section draws a table's checks and measures**: each check's
    /// name, how it fared with its risk line, the failing rows in the grid's
    /// table, and each measure with its value and its move. Two frames, since
    /// the table measures its columns on the first.
    #[test]
    fn the_step_section_draws_a_tables_checks_and_measures() {
        let check = CheckSection {
            name: "unique".into(),
            risk: "a duplicated code publishes two meanings for one key".into(),
            severity: "error".into(),
            success: false,
            rows_returned: 25,
            sample: vec![vec![Some("C".into()), None]],
            sample_columns: vec!["code".into(), "label".into()],
            error: None,
        };
        let measure = brightfield_protocol::checks::MeasureMove {
            name: "size.codes".into(),
            value: Some(1012.0),
            previous: Some(Some(1000.0)),
        };
        let ctx = egui::Context::default();
        let mut painted = Vec::new();
        for _ in 0..2 {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                checks_and_measures_ui(
                    ui,
                    std::slice::from_ref(&check),
                    std::slice::from_ref(&measure),
                    Mode::Light,
                );
            });
            painted = painted_text(&output.shapes);
        }
        for want in [
            CHECKS_LABEL.to_uppercase().as_str(),
            "unique",
            "failed, 25 rows: a duplicated code publishes two meanings for one key",
            "code",
            "C",
            "NULL",
            "First 1 of 25 rows, as the run recorded them.",
            MEASURES_LABEL.to_uppercase().as_str(),
            "size.codes",
            "1,012 \u{b7} +12 (+1.2%)",
        ] {
            assert!(
                painted.iter().any(|t| t == want),
                "no {want:?} in {painted:?}"
            );
        }

        // A table no check reads and no step measured draws nothing.
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            checks_and_measures_ui(ui, &[], &[], Mode::Light);
        });
        assert!(painted_text(&output.shapes).is_empty());
    }

    /// **Every step of every Protocol the front door opens says why it is in
    /// the Protocol, and picking it draws that reason in the Step section.**
    ///
    /// The getting-started Protocols are there to show a newcomer how an
    /// analysis is built, so a step that loses its reason, or a Step section
    /// that stops drawing it, fails here. That holds for the run card too: a
    /// shipped Protocol's reasons are its manifest's step descriptions, and
    /// the run's are its record's `narrative.doc`, which is all a record read
    /// alone has. Each step's table is picked the way a click on its row picks
    /// it, and the section is drawn in a headless frame and read back as
    /// painted text.
    #[test]
    fn every_step_of_a_door_protocol_shows_its_reason_when_picked() {
        let ctx = egui::Context::default();
        let mut checked = 0;
        let mut runs = 0;
        for start in crate::starts::on_door() {
            // The model the start opens, and each step's reason read straight
            // from the file it ships, not from the graph the model built.
            let (inputs, reasons): (ProtocolInputs, Vec<(String, Option<String>)>) = match &start
                .protocol
            {
                Some(shipped) => {
                    let text = shipped
                        .manifest()
                        .expect("a shipped Protocol ships its manifest");
                    let models: Vec<(&str, &str)> = shipped
                        .files
                        .iter()
                        .filter(|(path, _)| path.ends_with(".sql"))
                        .filter_map(|(path, bytes)| Some((*path, std::str::from_utf8(bytes).ok()?)))
                        .collect();
                    let manifest = brightfield_protocol::parse_manifest_str(text).expect("parses");
                    let inputs = load_protocol_str(text, &models)
                        .unwrap_or_else(|e| panic!("{}: {e}", start.id));
                    let reasons = manifest
                        .steps
                        .iter()
                        .map(|step| (step.name.clone(), step.description.clone()))
                        .collect();
                    (inputs, reasons)
                }
                None if start.id == crate::starts::CROSSWALK_RUN => {
                    let record =
                        brightfield_protocol::parse_contract(crate::starts::CROSSWALK_RUN_CONTRACT)
                            .expect("the run record parses");
                    let inputs = load_contract_str(crate::starts::CROSSWALK_RUN_CONTRACT)
                        .expect("the run record loads");
                    let reasons = record
                        .steps
                        .iter()
                        .map(|step| {
                            let doc = step.narrative.as_ref().and_then(|n| n.doc.clone());
                            (step.name.clone(), doc)
                        })
                        .collect();
                    runs += 1;
                    (inputs, reasons)
                }
                None => continue,
            };
            let mut model = ProtocolModel::new(inputs, Flow::Vertical);
            for (step, reason) in &reasons {
                let reason = reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| panic!("{}: step {step} gives no reason", start.id));
                let node = model
                    .graph_collapsed
                    .nodes
                    .values()
                    .find(|node| node.step.as_deref() == Some(step.as_str()))
                    .map(|node| node.id.clone())
                    .unwrap_or_else(|| panic!("{}: step {step} has no node", start.id));
                model.select_id(node);
                let facts = model.inspector(None);
                assert_eq!(
                    facts.reason.as_deref(),
                    Some(reason),
                    "{}: picking {step} carries its reason",
                    start.id,
                );
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    inspector_body(ui, &facts, None, Mode::Light, true, false);
                });
                let painted = painted_text(&output.shapes);
                assert!(
                    painted.iter().any(|t| *t == REASON_LABEL.to_uppercase()),
                    "{}: {step} draws no {REASON_LABEL} heading in {painted:?}",
                    start.id,
                );
                assert!(
                    painted.iter().any(|t| t == reason),
                    "{}: {step} draws no reason in {painted:?}",
                    start.id,
                );
                checked += 1;
            }
        }
        assert_eq!(runs, 1, "the door's run card is checked");
        assert!(
            checked >= 14,
            "the door's Protocols have their steps: {checked}"
        );
    }

    /// **The crosswalk's run gives each step the reason its manifest gives.**
    ///
    /// arc does not copy a step's description into a run record, so the run
    /// card's reasons are written into the record's `narrative.doc` by hand,
    /// from the vendored manifest. This keeps the two the same text, and keeps
    /// every step of the manifest giving one, since the protocol view's empty
    /// pane still opens that manifest on its own.
    #[test]
    fn the_crosswalk_run_gives_each_step_its_manifests_reason() {
        let manifest = brightfield_protocol::parse_manifest_str(
            &std::fs::read_to_string(EDGAR).expect("the vendored manifest reads"),
        )
        .expect("parses");
        let described: BTreeMap<&str, &str> = manifest
            .steps
            .iter()
            .map(|step| {
                let reason = step
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| panic!("crosswalk step {} gives no reason", step.name));
                (step.name.as_str(), reason)
            })
            .collect();
        let record = brightfield_protocol::parse_contract(crate::starts::CROSSWALK_RUN_CONTRACT)
            .expect("the run record parses");
        assert!(!record.steps.is_empty(), "the run record has steps");
        for step in &record.steps {
            let doc = step.narrative.as_ref().and_then(|n| n.doc.as_deref());
            assert_eq!(
                doc,
                described.get(step.name.as_str()).copied(),
                "the run's {} gives its manifest's reason",
                step.name
            );
        }
    }

    #[test]
    fn inspector_body_draws_pending_and_failed_step_values() {
        let facts = InspectorFacts {
            present: true,
            label: "build/out.parquet".to_string(),
            address: "file.umap-step.build/out.parquet".to_string(),
            kind: AssetKind::Dataset,
            producing_step: Some("project".to_string()),
            ..InspectorFacts::empty()
        };
        let ctx = egui::Context::default();
        let pending = ctx.run_ui(egui::RawInput::default(), |ui| {
            inspector_body(
                ui,
                &facts,
                Some(&StepValuesView::Pending),
                Mode::Light,
                true,
                false,
            );
        });
        let pending_texts = painted_text(&pending.shapes);
        assert!(
            pending_texts.iter().any(|t| t == ASKING_STEP_VALUES),
            "pending state draws asking line: {pending_texts:?}"
        );

        let sentence = "step 'project' uses unknown operator 'not_an_operator'";
        let failed = ctx.run_ui(egui::RawInput::default(), |ui| {
            inspector_body(
                ui,
                &facts,
                Some(&StepValuesView::Failed(sentence.to_string())),
                Mode::Light,
                true,
                false,
            );
        });
        let failed_texts = painted_text(&failed.shapes);
        assert!(
            failed_texts.iter().any(|t| t == sentence),
            "failed state draws arc's refusal sentence: {failed_texts:?}"
        );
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

    /// The key table is sourced from the registry and covers the Protocol verbs.
    #[test]
    fn key_table_covers_protocol_grammar() {
        let t = protocol_key_table();
        assert_eq!(t.get("h").copied(), Some("protocol-producer"));
        assert_eq!(t.get("l").copied(), Some("protocol-consumer"));
        assert_eq!(t.get("j").copied(), Some("protocol-sibling-next"));
        assert_eq!(t.get("k").copied(), Some("protocol-sibling-prev"));
        assert_eq!(t.get("z a").copied(), Some("toggle-fold"));
        assert_eq!(t.get("enter").copied(), Some("protocol-drill-in"));
        assert_eq!(t.get("escape").copied(), Some("protocol-drill-out"));
        assert_eq!(t.get("shift-s").copied(), Some("open-steps-sheet"));
        assert_eq!(t.get("y").copied(), Some("yank-address"));
        assert_eq!(t.get("shift-a").copied(), Some(OPEN_SOURCES_BROWSER));
        assert_eq!(t.get("o").copied(), Some(ORGANISE_JOINS));
    }

    #[test]
    fn o_from_the_graph_or_the_spine_asks_to_organise_the_joins() {
        let mut m = model();
        assert!(m.feed_events(&[key(egui::Key::O)], None));
        assert!(m.take_organise_ask());
        assert!(m.feed_column_chord(egui::Key::O, egui::Modifiers::NONE));
        assert!(m.take_organise_ask());
        // A modifier held leaves it to the window, as Cmd+O opens a file.
        assert!(!m.feed_column_chord(egui::Key::O, egui::Modifiers::COMMAND));
        assert!(!m.feed_events(&[key_shift(egui::Key::O)], None));
        assert!(!m.take_organise_ask());
    }

    #[test]
    fn organise_joins_raises_the_ask_once() {
        let mut m = model();
        assert!(m.dispatch(ORGANISE_JOINS, None));
        assert!(m.take_organise_ask());
        assert!(!m.take_organise_ask());
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn key_shift(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                shift: true,
                ..Default::default()
            },
        }
    }

    /// The centre of a node's rendered rect in the model's current layout — the
    /// on-screen geometry a spatial move is asserted against.
    fn centre(m: &ProtocolModel, id: &AssetId) -> (f64, f64) {
        let r = &m.layout().positions[id];
        (r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    /// An edgar_gleif model at a chosen reading flow.
    fn model_flow(flow: Flow) -> ProtocolModel {
        ProtocolModel::new(
            load_protocol_offline(EDGAR).expect("load edgar_gleif"),
            flow,
        )
    }

    /// Vertical flow, from the default selection: `j`/`k` run the
    /// producer/consumer axis and `h`/`l` step siblings — and each lands on a
    /// node whose RENDERED CENTRE is genuinely in the pressed screen direction,
    /// not merely a topological neighbour. This is the spatial-nav behaviour,
    /// asserted against the drawn geometry: `j` goes strictly
    /// below, `k` is a wall at the top row (or strictly above), `l`/`h` step to a
    /// same-row sibling strictly right/left.
    #[test]
    fn vertical_keys_move_in_the_pressed_screen_direction() {
        let mut m = model_flow(Flow::Vertical);
        assert_eq!(m.flow(), Flow::Vertical);
        let start = m.selected().cloned().expect("a boot selection");
        let (sx, sy) = centre(&m, &start);

        // j = down: the new selection sits strictly BELOW the start (a consumer).
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j moved down the flow"
        );
        let down = m.selected().cloned().unwrap();
        assert_ne!(down, start, "the selection advanced");
        assert!(
            centre(&m, &down).1 > sy + 0.5,
            "j landed strictly below: {down}"
        );
        assert_eq!(
            m.outline().iter().filter(|r| r.selected).count(),
            1,
            "one row marked"
        );

        // k = up from the top row: a wall (nothing above), else strictly above.
        let mut m = model_flow(Flow::Vertical);
        if m.feed_events(&[key(egui::Key::K)], None) {
            let up = m.selected().cloned().unwrap();
            assert!(
                centre(&m, &up).1 < sy - 0.5,
                "k landed strictly above: {up}"
            );
        }

        // l = right: a same-row sibling strictly to the RIGHT.
        let mut m = model_flow(Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::L)], None),
            "l stepped a sibling right"
        );
        let right = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &right).0 > sx + 0.5,
            "l landed strictly right: {right}"
        );

        // h = left: a same-row sibling strictly to the LEFT.
        let mut m = model_flow(Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::H)], None),
            "h stepped a sibling left"
        );
        let left = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &left).0 < sx - 0.5,
            "h landed strictly left: {left}"
        );
    }

    /// Horizontal flow rotates the axes: `l`/`h` become producer/consumer and
    /// `j`/`k` step siblings. The SAME default node, the keys following the drawn
    /// left→right flow — again asserted against the rendered centres: `l` lands
    /// strictly right (a consumer), `j` strictly below (a sibling).
    #[test]
    fn horizontal_keys_rotate_with_the_flow() {
        let mut m = model_flow(Flow::Horizontal);
        assert_eq!(m.flow(), Flow::Horizontal);
        let start = m.selected().cloned().expect("a boot selection");
        let (sx, sy) = centre(&m, &start);

        // l = right: a consumer down the flow, strictly to the RIGHT.
        assert!(
            m.feed_events(&[key(egui::Key::L)], None),
            "l consumed down the flow"
        );
        let right = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &right).0 > sx + 0.5,
            "l landed strictly right: {right}"
        );

        // j = down: a sibling across the flow, strictly BELOW.
        let mut m = model_flow(Flow::Horizontal);
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j stepped a sibling down"
        );
        let down = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &down).1 > sy + 0.5,
            "j landed strictly below: {down}"
        );
    }

    /// `S` opens the steps sheet; `Esc` closes it.
    #[test]
    fn shift_s_opens_sheet_esc_closes() {
        let mut m = model();
        assert!(!m.show_sheet());
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(m.show_sheet(), "S opened the steps sheet");
        // S again toggles it closed (previously a no-op — the way back was mouse-only).
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(!m.show_sheet(), "S again toggled the steps sheet closed");
        // Esc and Backspace also close it (Backspace is the Hyperkey-independent path).
        m.feed_events(&[key_shift(egui::Key::S)], None);
        m.feed_events(&[key(egui::Key::Escape)], None);
        assert!(!m.show_sheet(), "Esc closed the steps sheet");
        m.feed_events(&[key_shift(egui::Key::S)], None);
        m.feed_events(&[key(egui::Key::Backspace)], None);
        assert!(!m.show_sheet(), "Backspace closed the steps sheet");
    }

    /// `Enter` drills into a visible local scope, a repeat never stacks a
    /// duplicate crumb, and `Esc` widens back out.
    #[test]
    fn enter_drills_to_a_scope_without_duplicate_crumbs() {
        let mut m = model();
        assert!(!m.is_drilled());
        let full = m.graph_collapsed.nodes.len();
        let before_gen = m.layout_gen();

        // Enter focuses the canvas on the selection's full transitive lineage.
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter drilled in"
        );
        assert!(m.is_drilled(), "the canvas is now scoped");
        assert_eq!(m.breadcrumb().len(), 1);
        assert!(
            m.displayed_graph().nodes.len() <= full,
            "the lineage slice fits the graph"
        );
        assert_ne!(
            m.layout_gen(),
            before_gen,
            "the raster cache key changed (a re-layout)"
        );

        // A repeat Enter on the same node is a no-op — no duplicate crumb.
        assert!(
            !m.feed_events(&[key(egui::Key::Enter)], None),
            "a repeat Enter does nothing"
        );
        assert_eq!(m.breadcrumb().len(), 1, "no consecutive-duplicate crumb");

        // Esc widens back to the whole graph.
        assert!(
            m.feed_events(&[key(egui::Key::Escape)], None),
            "Esc drilled out"
        );
        assert!(!m.is_drilled());
        assert!(m.breadcrumb().is_empty());
    }

    /// `za` on the family re-lays-out: the displayed graph and the layout both
    /// change (collapsed tile ⇄ expanded members). Sending `z` then `a`.
    #[test]
    fn za_chord_folds_and_relayouts() {
        let mut m = model();
        // Focus the family tile (a click / --focus would do this live).
        let family = m
            .graph_collapsed
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("family");
        m.select_id(family.clone());
        assert!(!m.is_expanded());
        let before_nodes = m.layout().positions.len();
        let before_key = m.layout_key();

        // The chord: z then a.
        m.feed_events(&[key(egui::Key::Z)], None);
        let changed = m.feed_events(&[key(egui::Key::A)], None);
        assert!(changed, "za toggled the fold");
        assert!(m.is_expanded(), "the family is now expanded");
        assert_ne!(m.layout_key(), before_key, "the layout cache key changed");
        assert!(
            m.layout().positions.len() > before_nodes,
            "the expanded raster has more nodes ({} > {})",
            m.layout().positions.len(),
            before_nodes
        );

        // za again collapses back.
        m.feed_events(&[key(egui::Key::Z)], None);
        m.feed_events(&[key(egui::Key::A)], None);
        assert!(!m.is_expanded(), "za again folded the family");
        assert_eq!(m.layout().positions.len(), before_nodes, "back to the tile");
    }

    // -----------------------------------------------------------------------
    // The CTE fold: `za` on a node a `sql:` step produced.
    // -----------------------------------------------------------------------

    /// The crosswalk's one relation with CTEs behind it: `sec_entities.sql`
    /// reads two files, joins them, and draws as a single rectangle until this
    /// fold is opened.
    const SQL_PRODUCED: &str = "asset.edgar_gleif.sec_entities";

    /// The two CTEs that statement declares, in the id order the canvas gains
    /// them. Pinned here as well as in the lineage suite so a change to the
    /// derivation cannot quietly change what this gesture puts on screen.
    const STEP_CTES: [&str; 2] = [
        "cte.edgar_gleif.sec_entities#ck",
        "cte.edgar_gleif.sec_entities#tk",
    ];

    /// A node no `sql:` step produced: `fetch_edgar` is an `op:` step, and it
    /// belongs to no family, so it survives the collapse as itself.
    const OP_PRODUCED: &str = "file.edgar_gleif.build/edgar.parquet";

    fn node_ids(m: &ProtocolModel) -> BTreeSet<AssetId> {
        m.displayed_graph().nodes.keys().cloned().collect()
    }

    /// Send the `z` then `a` of the chord, returning whether the second press
    /// changed anything.
    fn za(m: &mut ProtocolModel) -> bool {
        m.feed_events(&[key(egui::Key::Z)], None);
        m.feed_events(&[key(egui::Key::A)], None)
    }

    /// `za` with the cursor on a SQL-produced relation draws that statement's
    /// CTEs — **exactly** those two ids, nothing else added and nothing
    /// removed — and re-lays-out so the raster cache cannot serve the folded
    /// picture over the unfolded one.
    #[test]
    fn za_on_a_sql_produced_node_draws_that_steps_ctes() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(!m.is_cte_expanded(), "the fold opens closed");

        let before = node_ids(&m);
        let before_edges = m.displayed_graph().edges.len();
        let before_gen = m.layout_gen();

        assert!(za(&mut m), "za opened the CTE fold");
        assert!(m.is_cte_expanded());

        let after = node_ids(&m);
        let added: Vec<&str> = after.difference(&before).map(String::as_str).collect();
        assert_eq!(added, STEP_CTES, "exactly the CTEs of that one statement");
        let removed: Vec<&str> = before.difference(&after).map(String::as_str).collect();
        assert!(
            removed.is_empty(),
            "the fold takes nothing away: {removed:?}"
        );

        // The re-routing is visible as lineage, not just as two loose boxes:
        // each CTE feeds the relation, and the files now reach it through them.
        let edges = &m.displayed_graph().edges;
        let has = |from: &str, to: &str| edges.iter().any(|e| e.from == from && e.to == to);
        for cte in STEP_CTES {
            assert!(has(cte, SQL_PRODUCED), "{cte} feeds the relation");
        }
        assert!(has("file.edgar_gleif.build/cik_lookup.txt", STEP_CTES[0]));
        assert!(has("file.edgar_gleif.build/edgar.parquet", STEP_CTES[1]));
        assert!(
            !has("file.edgar_gleif.build/cik_lookup.txt", SQL_PRODUCED),
            "the direct read is re-routed through the CTE, not drawn beside it"
        );
        assert_eq!(
            edges.len() as i64 - before_edges as i64,
            2,
            "four edges in, two dropped — the net delta the canvas gains"
        );

        // The raster cache key moved, so the canvas repaints.
        assert_ne!(m.layout_gen(), before_gen, "a re-layout was forced");
        assert!(
            m.layout().positions.contains_key(STEP_CTES[0])
                && m.layout().positions.contains_key(STEP_CTES[1]),
            "both CTEs are laid out, not merely in the graph"
        );
    }

    /// A second `za` on the same node puts them away again — the fold is a
    /// toggle, and closing it restores the boot canvas exactly.
    #[test]
    fn za_twice_on_a_sql_produced_node_puts_the_ctes_away() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        let closed = node_ids(&m);
        let closed_edges = m.displayed_graph().edges.clone();

        assert!(za(&mut m), "opened");
        assert!(m.is_cte_expanded());
        assert!(za(&mut m), "closed");

        assert!(!m.is_cte_expanded(), "the second press closed the fold");
        assert_eq!(node_ids(&m), closed, "back to the graph it opened on");
        assert_eq!(
            &m.displayed_graph().edges,
            &closed_edges,
            "the re-routed edges came back too"
        );
        assert!(
            !m.displayed_graph()
                .nodes
                .keys()
                .any(|id| id.starts_with("cte.")),
            "no CTE survives a close"
        );
    }

    /// `za` on a node no `sql:` step produced does nothing at all: no state
    /// change, no re-layout, and — because the dispatch reports no change — no
    /// repaint for a keystroke with nothing behind it.
    #[test]
    fn za_on_a_node_no_sql_step_produced_changes_nothing() {
        let mut m = model();
        m.select_id(OP_PRODUCED.to_string());
        let before = node_ids(&m);
        let before_gen = m.layout_gen();

        assert!(!za(&mut m), "za reported no change");
        assert!(!m.is_cte_expanded(), "the fold stayed closed");
        assert!(!m.is_expanded(), "and no family opened either");
        assert_eq!(node_ids(&m), before, "the canvas is untouched");
        assert_eq!(m.layout_gen(), before_gen, "nothing was re-laid-out");
    }

    /// **The boot canvas is unchanged by this increment.** Nothing exploded
    /// until a key is pressed, so the two committed protocol baselines
    /// photograph the same graph they always did.
    ///
    /// This is the assertion behind the fold-closed default. If it ever fails,
    /// the CTEs have leaked into the built graph and both baselines are wrong —
    /// which is a defect in this code, not a reason to regenerate a golden.
    #[test]
    fn the_boot_canvas_draws_no_cte_nodes() {
        let m = model();
        assert!(!m.is_cte_expanded());
        assert!(!m.is_expanded());
        let boot: Vec<&AssetId> = m
            .displayed_graph()
            .nodes
            .keys()
            .filter(|id| id.starts_with("cte."))
            .collect();
        assert!(boot.is_empty(), "the boot canvas is CTE-free: {boot:?}");
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "and it is the collapsed graph itself, not a re-derived twin"
        );
        assert!(
            !m.layout().positions.keys().any(|id| id.starts_with("cte.")),
            "nothing exploded is laid out either"
        );
    }

    // -----------------------------------------------------------------------
    // No fold is armed that the canvas does not show.
    //
    // The two folds cannot be drawn at once (`graph_exploded` is built over the
    // collapsed canvas, `graph_full` is not exploded) and neither can be drawn
    // inside a drill scope. The tests below pin what happens where they meet —
    // a refusal or a close, never a flag left standing over a canvas that
    // contradicts it. Each names the two-keystroke sequence that used to reach
    // the bad state.
    // -----------------------------------------------------------------------

    /// The family tile on the crosswalk (`stage`/`shape` over its instances) —
    /// the only cursor position from which the family half of `za` fires.
    fn family_id(m: &ProtocolModel) -> AssetId {
        m.graph_collapsed
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("the crosswalk declares a parameterised family")
    }

    /// Whether any CTE node is on the canvas right now.
    fn ctes_on_canvas(m: &ProtocolModel) -> bool {
        m.displayed_graph()
            .nodes
            .keys()
            .any(|id| id.starts_with("cte."))
    }

    /// **Open the CTEs, then unfold a family: the fold CLOSES, it does not
    /// hide.** Two keystrokes from the state the pixel baselines photograph.
    ///
    /// The canvas swaps to the unfolded graph, which has no CTEs in it — that
    /// much is a real limit and was always going to happen. What must not
    /// happen is the flag surviving the swap: with `cte_expanded` still true,
    /// the *next* `za` on the same tile folds the family back and the two CTEs
    /// reappear, at a keystroke that means "close this family" and nothing
    /// else. The user pressed nothing that means "explode".
    #[test]
    fn unfolding_a_family_closes_the_cte_fold_rather_than_hiding_it() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "the CTE fold opened");
        let exploded = m.displayed_graph().nodes.len();
        assert!(ctes_on_canvas(&m));
        assert!(m.folds_are_on_screen());

        // Move to the family tile and press the same chord.
        let family = family_id(&m);
        m.select_id(family);
        assert!(za(&mut m), "the family unfolded");
        assert!(m.is_expanded(), "the canvas is on the unfolded graph");
        assert!(
            m.displayed_graph().nodes.len() > exploded,
            "the unfolded graph is the bigger one ({} > {exploded})",
            m.displayed_graph().nodes.len()
        );
        assert!(!ctes_on_canvas(&m), "the CTEs are off the canvas");
        assert!(
            !m.is_cte_expanded(),
            "and the fold went off with them — not left armed behind the family"
        );
        assert!(m.folds_are_on_screen());

        // The keystroke that used to bring them back unbidden.
        assert!(za(&mut m), "the family folded again");
        assert!(!m.is_expanded());
        assert!(
            !ctes_on_canvas(&m),
            "closing the family returns the collapsed canvas, not the exploded one"
        );
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "it is the collapsed graph itself"
        );
    }

    /// **The CTE fold is refused while a family is unfolded**, rather than
    /// arming a flag `displayed_graph` will ignore.
    ///
    /// The reverse order of the test above: unfold first, then put the cursor
    /// on the SQL-produced relation. `graph_full` is not an exploded graph, so
    /// there is nothing this keystroke could draw — it reports no change, the
    /// layout generation does not move (so no repaint is requested for it), and
    /// the flag stays down.
    #[test]
    fn the_cte_fold_is_refused_while_a_family_is_unfolded() {
        let mut m = model();
        let family = family_id(&m);
        m.select_id(family);
        assert!(za(&mut m), "the family unfolded");
        assert!(m.is_expanded());

        m.select_id(SQL_PRODUCED.to_string());
        let before = node_ids(&m);
        let before_gen = m.layout_gen();

        assert!(!za(&mut m), "za reported no change");
        assert!(!m.is_cte_expanded(), "no fold was armed");
        assert!(m.is_expanded(), "and the family is untouched");
        assert_eq!(node_ids(&m), before, "the canvas did not move");
        assert_eq!(
            m.layout_gen(),
            before_gen,
            "no re-layout, so no repaint for a keystroke with nothing behind it"
        );
        assert!(m.folds_are_on_screen());
    }

    /// **`za` is refused outright inside a drill scope** — both halves of it.
    ///
    /// A scope draws an induced slice of the collapsed graph, so neither fold
    /// has a picture under one. The CTE half used to flip the flag and bump the
    /// layout generation here: a forced repaint of an unchanged canvas, zero
    /// feedback, and two CTE nodes waiting to appear on a later `Esc`.
    ///
    /// The family half is refused by the same guard, and the guard runs *before*
    /// [`ProtocolNav::toggle_fold`] — so the nav's own fold state is not
    /// mutated either. Widening back out proves it: the family is still folded.
    #[test]
    fn za_is_refused_inside_a_drill_scope() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(m.feed_events(&[key(egui::Key::Enter)], None), "drilled in");
        assert!(m.is_drilled());

        let scoped = node_ids(&m);
        let before_gen = m.layout_gen();

        // The CTE half: the cursor is on the SQL-produced relation.
        assert!(!za(&mut m), "za reported no change inside the scope");
        assert!(!m.is_cte_expanded(), "no fold was armed under the scope");
        assert_eq!(node_ids(&m), scoped, "the scope is unchanged");
        assert_eq!(m.layout_gen(), before_gen, "and nothing was re-laid-out");

        // The family half: same guard, and the nav is left alone.
        let family = family_id(&m);
        m.select_id(family);
        assert!(!za(&mut m), "the family half is refused too");
        assert!(!m.is_expanded());
        assert_eq!(m.layout_gen(), before_gen, "still no re-layout");

        assert!(
            m.feed_events(&[key(egui::Key::Escape)], None),
            "widened back out"
        );
        assert!(!m.is_drilled());
        assert!(
            !m.is_expanded(),
            "the refused family fold never reached the nav, so nothing unfolds on the way out"
        );
        assert!(!ctes_on_canvas(&m), "and no CTE appears on the way out");
        assert!(m.folds_are_on_screen());
    }

    /// **Drilling in closes an open CTE fold**, so widening back out does not
    /// hand the CTEs back at a keystroke that means "widen".
    ///
    /// The CTEs leave the screen at the `Enter` either way — the scope is
    /// induced over the collapsed graph. The only question is whether the flag
    /// leaves with them, and it does.
    #[test]
    fn drilling_in_closes_the_cte_fold_rather_than_suspending_it() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "the CTE fold opened");
        assert!(ctes_on_canvas(&m));

        assert!(m.feed_events(&[key(egui::Key::Enter)], None), "drilled in");
        assert!(!m.is_cte_expanded(), "the fold closed with the drill");
        assert!(!ctes_on_canvas(&m));
        assert!(m.folds_are_on_screen());

        assert!(
            m.feed_events(&[key(egui::Key::Escape)], None),
            "widened back out"
        );
        assert!(!m.is_drilled());
        assert!(
            !ctes_on_canvas(&m),
            "Esc widened the canvas; it did not re-explode it"
        );
        assert_eq!(m.displayed_graph(), &m.graph_collapsed);
    }

    /// The invariant itself, swept over every gesture that can reach **either**
    /// canvas fold.
    ///
    /// `cte_expanded` is true only while `graph_exploded` is what
    /// `displayed_graph` returns, `chain_contracted` only while
    /// `graph_contracted` is, and never both — checked after *every* keystroke of
    /// a script that walks the two folds into each other, into the family fold,
    /// into the drill scope, through the flow transpose and back out. A single
    /// arm re-ordered in `displayed_graph`, or a guard dropped from
    /// `toggle_fold`, reddens this without anyone having to think of the sequence
    /// again.
    ///
    /// Watched redden, one mutation: dropping `self.cte_expanded = false` from
    /// the chain arm of `toggle_canvas_fold` fails at the step that opens the
    /// chain fold over an open CTE fold, with both flags up and one picture.
    #[test]
    fn no_gesture_arms_a_canvas_fold_the_canvas_does_not_show() {
        let mut m = model();
        let family = family_id(&m);
        let chain = CHAIN_ABSORBED.to_string();
        // (cursor to place first, then the chord/keys to press there)
        let script: Vec<(Option<&str>, Vec<egui::Key>)> = vec![
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (None, vec![egui::Key::T]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Enter]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (None, vec![egui::Key::Escape]),
            // A chain fold OPEN, then a family unfolded on top of it, with no
            // scope in the way. The pair at steps 12-13 above looks like this
            // and is not: a drill scope is active there, so the chain fold is
            // refused and the family arm has nothing to close. Without a clean
            // adjacency the family arm's `chain_contracted = false` can be
            // deleted and this sweep stays green, which is how the guard came
            // to be unheld.
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (None, vec![egui::Key::Backspace]),
        ];
        for (step, (cursor, keys)) in script.iter().enumerate() {
            if let Some(id) = cursor {
                m.select_id((*id).to_string());
            }
            for k in keys {
                m.feed_events(&[key(*k)], None);
                assert!(
                    m.folds_are_on_screen(),
                    "step {step}: a canvas fold is armed but the canvas does not \
                     show it (cte={}, chain={}, drilled={}, family={})",
                    m.is_cte_expanded(),
                    m.is_chain_contracted(),
                    m.is_drilled(),
                    m.is_expanded()
                );
            }
        }
        // The sweep ended somewhere real, not on an early bail-out.
        assert!(
            m.is_cte_expanded(),
            "the last chord landed on a cursor the fold answers to"
        );
        assert!(ctes_on_canvas(&m));
    }

    /// A node the chain fold absorbs: the external host one `op:` step fetches a
    /// single file from.
    ///
    /// **No `sql:` step produced it**, which is what makes it the chain arm of
    /// `za` rather than the CTE arm — the two are resolved in that order, and
    /// four of the eight nodes this fold absorbs *are* SQL-produced and reach the
    /// CTE arm first. It is also the shape the textbook strict-linear criterion
    /// refuses outright: a host has no producer of its own.
    const CHAIN_ABSORBED: &str =
        "source.edgar_gleif.https://openlake.meridian.online/sec/company_tickers_exchange.parquet";

    /// The asset [`CHAIN_ABSORBED`]'s run ends at — the node the fold keeps.
    const CHAIN_TAIL: &str = "file.edgar_gleif.build/edgar.parquet";

    /// `za` on a node a run of single hand-offs would absorb contracts every such
    /// run on the canvas to the asset it ends at — and re-lays-out, so the raster
    /// cache cannot serve the uncontracted picture.
    #[test]
    fn za_on_a_chain_absorbed_node_contracts_the_runs() {
        let mut m = model();
        assert!(
            m.is_absorbed_by_a_chain(&CHAIN_ABSORBED.to_string()),
            "the fixture no longer has a chain at this cursor"
        );
        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(!m.is_chain_contracted(), "the fold opens closed");

        let before = node_ids(&m);
        let before_gen = m.layout_gen();
        assert!(za(&mut m), "za contracted the chains");
        assert!(m.is_chain_contracted());

        let after = node_ids(&m);
        let gone: BTreeSet<&AssetId> = before.difference(&after).collect();
        assert_eq!(gone.len(), 9, "nine nodes absorbed: {gone:?}");
        assert!(
            after.difference(&before).next().is_none(),
            "the contraction invents no node"
        );

        // The merged node is the TAIL, whole. A joined label would have cost
        // +294 points of canvas width on this fixture (941 -> 1235), 217 past the
        // pane — a solved vertical scroll traded for a new horizontal one.
        assert!(after.contains(CHAIN_TAIL), "the tail survives the merge");
        assert_eq!(
            m.displayed_graph().nodes[CHAIN_TAIL].label,
            m.graph_collapsed.nodes[CHAIN_TAIL].label,
            "the merged node kept the tail's own label"
        );

        // And the picture actually shrank, along the reading axis and across it.
        let contracted = m.layout().clone();
        assert_ne!(m.layout_gen(), before_gen, "a re-layout was forced");
        assert!(za(&mut m), "za put them back");
        assert!(
            contracted.height < m.layout().height && contracted.width <= m.layout().width,
            "the contracted canvas ({}x{}) is not smaller than the canvas it \
             folded ({}x{})",
            contracted.width,
            contracted.height,
            m.layout().width,
            m.layout().height
        );
    }

    /// A second `za` on the same node puts the runs back — the fold is a toggle,
    /// and closing it restores the boot canvas exactly.
    #[test]
    fn za_twice_on_a_chain_absorbed_node_puts_the_runs_back() {
        let mut m = model();
        m.select_id(CHAIN_ABSORBED.to_string());
        let closed = node_ids(&m);
        let closed_edges = m.displayed_graph().edges.clone();

        assert!(za(&mut m), "contracted");
        assert!(m.is_chain_contracted());
        assert!(za(&mut m), "restored");

        assert!(!m.is_chain_contracted(), "the second press closed the fold");
        assert_eq!(node_ids(&m), closed, "back to the graph it opened on");
        assert_eq!(&m.displayed_graph().edges, &closed_edges);
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "it is the collapsed graph itself, not a re-derived twin"
        );
    }

    /// **The boot canvas absorbs nothing.** The eight nodes this fold takes are
    /// the intermediate build artefacts and the hosts they came from, which is
    /// exactly the provenance the protocol view exists to show — so the geometry
    /// is right and the default would be wrong.
    ///
    /// If this ever fails, the contraction has leaked into the built graph and
    /// every committed protocol baseline is photographing a canvas that lost its
    /// provenance — which is a defect in this code, not a reason to regenerate a
    /// golden.
    #[test]
    fn the_boot_canvas_contracts_no_chain() {
        let m = model();
        assert!(!m.is_chain_contracted());
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "the boot canvas is the collapsed graph itself"
        );
        for id in [
            "source.edgar_gleif.https://openlake.meridian.online/sec/company_tickers_exchange.parquet",
            "file.edgar_gleif.build/edgar_gleif.parquet",
            "asset.edgar_gleif.sec_entities",
        ] {
            assert!(
                m.layout().positions.contains_key(id),
                "{id} is not drawn on the boot canvas"
            );
        }
    }

    /// **The two canvas folds are mutually exclusive, by closing rather than by
    /// stacking.** There is no graph in this struct that is both exploded and
    /// contracted, so a flag left standing behind the other's picture is the
    /// armed-but-invisible state the fold rules exist to prevent.
    ///
    /// Watched redden, one mutation: dropping `self.chain_contracted = false`
    /// from the CTE arm of `toggle_canvas_fold` fails here at *"the chain fold
    /// went down with the CTEs coming up"*.
    #[test]
    fn opening_one_canvas_fold_closes_the_other() {
        let mut m = model();
        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(za(&mut m), "the chain fold opened");
        assert!(m.is_chain_contracted());

        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "the CTE fold opened");
        assert!(m.is_cte_expanded());
        assert!(
            !m.is_chain_contracted(),
            "the chain fold went down with the CTEs coming up"
        );
        assert!(m.folds_are_on_screen());

        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(za(&mut m), "the chain fold opened again");
        assert!(m.is_chain_contracted());
        assert!(!m.is_cte_expanded(), "and the CTE fold went down with it");
        assert!(!ctes_on_canvas(&m), "no CTE survives the swap");
        assert!(m.folds_are_on_screen());
    }

    /// **An absorbed node stays addressable everywhere except the canvas, and on
    /// the canvas its ring moves to the node it folded into.**
    ///
    /// This is the asymmetry already recorded against exploded CTEs, in reverse:
    /// there, the canvas gained nodes the rail never listed. Here the canvas
    /// loses nodes the rail still lists — and the rail, the nav and the
    /// Operator all walk the *uncontracted* graph, so an absorbed asset is still
    /// selectable, still walked to by `hjkl`, and the Operator still answers
    /// for it.
    ///
    /// What is **not** covered, said plainly rather than implied: an absorbed
    /// node has no rectangle of its own while the fold is open, so its selection
    /// ring lands on its chain's tail rather than on it, and a canvas *click*
    /// cannot reach it at all. Resolving that properly needs the merged tile to
    /// carry its members' identities into hit-testing, which is a larger
    /// increment than this one.
    #[test]
    fn an_absorbed_node_stays_addressable_off_the_canvas() {
        let mut m = model();
        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(za(&mut m), "the chain fold opened");

        let id = CHAIN_ABSORBED.to_string();
        assert!(
            !m.displayed_graph().nodes.contains_key(&id),
            "this fixture no longer absorbs the node the test is about"
        );
        assert!(m.has_selection(None), "the inspector still answers for it");
        let facts = m.inspector(None);
        assert!(
            facts.present,
            "the inspector went empty on an absorbed node"
        );
        assert_eq!(
            facts.address, id,
            "and it answers for that node, not its tail"
        );
        assert!(
            m.outline().iter().any(|row| row.id == id),
            "the outline dropped the absorbed node"
        );
        assert!(
            m.nav.cursor() == Some(&id),
            "the nav cursor cannot rest on the absorbed node"
        );
        // The canvas half: no rectangle of its own, and the ring goes to the
        // asset the run produced rather than nowhere.
        assert!(!m.layout().positions.contains_key(&id));
        let site = m.selection_site().expect("a selection has a site");
        assert_ne!(site, id, "the ring would have been drawn nowhere");
        assert!(
            m.layout().positions.contains_key(&site),
            "the redirected ring lands on nothing either"
        );
    }

    /// CONTRACT LAST, and why the other order is not a preference.
    ///
    /// The sibling of `explode_then_collapse_keeps_the_ctes`, one pass further
    /// along. [`brightfield_protocol::explode_ctes`] resolves what a CTE body
    /// reads against the relation-shaped nodes of the graph it is handed; a
    /// contraction that has already absorbed one of those relations leaves it
    /// nothing to wire from, so the canvas draws a CTE box fed by nothing and
    /// keeps the direct edge the explode should have re-routed.
    ///
    /// Asserted on a fixture built for it, because the crosswalk cannot show it:
    /// the relation its one CTE-bearing step reads is a fan-in, so no chain
    /// touches it and both orders are pixel-identical there.
    #[test]
    fn contracting_before_the_explode_orphans_the_ctes() {
        const MANIFEST: &str = "\
name: ordering
engine: duckdb
steps:
  - name: stage
    sql: models/stage.sql
  - name: shape
    sql: models/shape.sql
";
        // `staged` is produced by `stage` and read by exactly one consumer, and
        // `shaped`'s CTE is that consumer — a chain, and the relation the CTE
        // body resolves against.
        let models = [
            (
                "models/stage.sql",
                "CREATE OR REPLACE TABLE staged AS SELECT * FROM raw_in;",
            ),
            (
                "models/shape.sql",
                "CREATE OR REPLACE TABLE shaped AS \
                 WITH keep AS (SELECT * FROM staged) SELECT * FROM keep;",
            ),
        ];
        let inputs = load_protocol_str(MANIFEST, &models).expect("the ordering protocol loads");
        let staged = "asset.ordering.staged";
        let cte = "cte.ordering.shaped#keep";
        let has = |g: &AssetGraph, from: &str, to: &str| {
            g.edges.iter().any(|e| e.from == from && e.to == to)
        };

        // Right order — the CTE is fed by the relation its body reads.
        assert!(
            has(&inputs.graph_exploded, staged, cte),
            "the shipped order does not wire the CTE, so the wrong order below \
             proves nothing"
        );

        // Wrong order — contract first, then explode.
        let sql_by_step: BTreeMap<StepId, String> = models
            .iter()
            .map(|(model, sql)| {
                let step = model
                    .trim_start_matches("models/")
                    .trim_end_matches(".sql")
                    .to_string();
                (step, (*sql).to_string())
            })
            .collect();
        let wrong = explode_ctes(
            &brightfield_protocol::contract_chains(&collapse_families(&inputs.graph_full)),
            &sql_by_step,
        );
        assert!(
            !wrong.nodes.contains_key(staged),
            "this fixture no longer contracts the relation the CTE reads"
        );
        assert!(
            wrong.nodes.contains_key(cte),
            "the wrong order still draws the box"
        );
        assert!(
            !has(&wrong, staged, cte),
            "...but nothing feeds it: the contraction had already absorbed the \
             relation its body reads, so the explode had nothing to wire from"
        );
    }

    /// EXPLODE THEN COLLAPSE, and why the other order is not a preference.
    ///
    /// The protocol below has a parameterised family of four `sql:` steps
    /// (`stage`/`shape` over two instances) and one step outside it whose CTE
    /// reads a relation the family produces.
    ///
    /// Right order — the composition is closed. The collapse still detects the
    /// family (the explode adds nodes and edges, never seams, so detection sees
    /// the same input), the family members' CTEs fold away into the tile with
    /// the rest of their steps' assets, and the outside step's CTE survives
    /// **wired to the tile**.
    ///
    /// Wrong order — the outside CTE is orphaned. Collapsing first deletes the
    /// relation the CTE body reads, so the explode's read-resolution finds
    /// nothing to wire from, the direct tile→product edge is never re-routed,
    /// and the canvas draws a CTE box whose input came from nowhere. Asserted
    /// here, because the crosswalk cannot show it: its one CTE-bearing step
    /// belongs to no family, so both orders are pixel-identical there and the
    /// mistake would ship invisible.
    #[test]
    fn explode_then_collapse_keeps_the_ctes() {
        const MANIFEST: &str = "\
name: composition
engine: duckdb
steps:
  - name: stage_a
    sql: models/stage_a.sql
  - name: shape_a
    sql: models/shape_a.sql
  - name: stage_b
    sql: models/stage_b.sql
  - name: shape_b
    sql: models/shape_b.sql
  - name: outside
    sql: models/outside.sql
";
        let models = [
            (
                "models/stage_a.sql",
                "CREATE OR REPLACE TABLE staged_a AS \
                 WITH pick_a AS (SELECT * FROM src_a) SELECT * FROM pick_a;",
            ),
            (
                "models/shape_a.sql",
                "CREATE OR REPLACE TABLE shaped_a AS \
                 WITH trim_a AS (SELECT * FROM staged_a) SELECT * FROM trim_a;",
            ),
            (
                "models/stage_b.sql",
                "CREATE OR REPLACE TABLE staged_b AS \
                 WITH pick_b AS (SELECT * FROM src_b) SELECT * FROM pick_b;",
            ),
            (
                "models/shape_b.sql",
                "CREATE OR REPLACE TABLE shaped_b AS \
                 WITH trim_b AS (SELECT * FROM staged_b) SELECT * FROM trim_b;",
            ),
            (
                "models/outside.sql",
                "CREATE OR REPLACE TABLE outside_out AS \
                 WITH keep AS (SELECT * FROM shaped_a) SELECT * FROM keep;",
            ),
        ];
        let inputs = load_protocol_str(MANIFEST, &models).expect("the composition protocol loads");
        let tile = "family.composition.stage+shape";
        let outside_cte = "cte.composition.outside_out#keep";
        let member_cte = "cte.composition.staged_a#pick_a";

        // The collapse still detects the family over the exploded graph.
        assert_eq!(
            inputs.graph_exploded.nodes[tile].family_count,
            Some(2),
            "the explode did not disturb family detection"
        );

        // A family member's CTE folds into the tile with everything else that
        // step owns — the detail inside a closed tile stays inside it.
        assert!(
            !inputs.graph_exploded.nodes.contains_key(member_cte),
            "a collapsed member's CTE is not loose on the canvas"
        );

        // The exploded canvas is the collapsed canvas plus exactly the CTEs
        // that survived the fold.
        let collapsed: BTreeSet<&AssetId> = inputs.graph_collapsed.nodes.keys().collect();
        let exploded: BTreeSet<&AssetId> = inputs.graph_exploded.nodes.keys().collect();
        let gained: Vec<&str> = exploded
            .difference(&collapsed)
            .map(|id| id.as_str())
            .collect();
        assert_eq!(gained, [outside_cte], "only the outside CTE");
        assert!(
            collapsed.difference(&exploded).next().is_none(),
            "the explode never removes a node the collapsed canvas had"
        );

        // ...and it is real lineage: fed by the tile, feeding the product, with
        // the direct edge it re-routed gone.
        let has = |g: &AssetGraph, from: &str, to: &str| {
            g.edges.iter().any(|e| e.from == from && e.to == to)
        };
        let product = "asset.composition.outside_out";
        assert!(has(&inputs.graph_exploded, tile, outside_cte));
        assert!(has(&inputs.graph_exploded, outside_cte, product));
        assert!(
            !has(&inputs.graph_exploded, tile, product),
            "the read is re-routed through the CTE"
        );

        // The other order, on the same inputs: an orphan.
        let sql_by_step: BTreeMap<StepId, String> = models
            .iter()
            .map(|(model, sql)| {
                let step = model
                    .trim_start_matches("models/")
                    .trim_end_matches(".sql")
                    .to_string();
                (step, (*sql).to_string())
            })
            .collect();
        let wrong = explode_ctes(&collapse_families(&inputs.graph_full), &sql_by_step);
        assert!(
            wrong.nodes.contains_key(outside_cte),
            "the wrong order still draws the box"
        );
        assert!(
            !has(&wrong, tile, outside_cte),
            "...but nothing feeds it: collapsing first deleted the relation \
             its body reads, so the explode had nothing to wire from"
        );
        assert!(
            has(&wrong, tile, product),
            "...and the direct edge it should have re-routed is still there"
        );
    }

    /// The flow toggle transposes the layout: vertical bounds the canvas's width
    /// strictly below the horizontal render's, and horizontal is wider than tall.
    ///
    /// # What this used to assert, and why it stopped being true
    ///
    /// It asserted `vh > vw` — *"vertical is taller than wide"* — on this
    /// fixture, and that clause was being held up by a defect. The collapsed
    /// crosswalk is 10 ranks deep and its widest rank is 954 points of cards, so
    /// the two axes were within 86 points of each other; the 48-point thickness
    /// floor under every rank contributed 118 of those, and it was reserving room
    /// for nothing (see `LANE_EXTENT` in `brightfield-protocol`'s layout module).
    /// Take the floor away at the *old* pitch and the vertical canvas is
    /// 1034 × 1002 — already wider than it is tall, before any gap moves.
    ///
    /// So the clause was not an invariant of the transpose. It was an accident of
    /// this one graph plus 118 points of padding, and no value of `col_gap` on
    /// the design system's spacing ladder can buy it back. What the transpose
    /// actually promises is the thing that motivated it — the long axis moves
    /// onto natural scroll — and that is what is asserted here: **vertical is
    /// strictly narrower than horizontal** (1018 against 1950), and horizontal
    /// puts its long axis across. A graph whose widest rank is wider than it is
    /// deep is vertically wide, and saying otherwise would be a false claim about
    /// the picture the user sees.
    ///
    /// `vertical_bounds_width_to_the_widest_layer` in the layout crate holds the
    /// same property, and its fixture is deep enough that the taller-than-wide
    /// clause is genuinely true there; it is untouched.
    #[test]
    fn flow_toggle_transposes_layout() {
        let mut m = model();
        assert_eq!(m.flow(), Flow::Vertical);
        let (vw, vh) = (m.layout().width, m.layout().height);
        m.toggle_flow();
        assert_eq!(m.flow(), Flow::Horizontal);
        let (hw, hh) = (m.layout().width, m.layout().height);
        assert!(hw > hh, "horizontal is wider than tall: {hw}x{hh}");
        assert!(
            vw < hw,
            "vertical does not bound the width below horizontal's: \
             {vw}x{vh} against {hw}x{hh} — the transpose bought nothing"
        );
        assert!(
            vh > hh,
            "the transpose did not move extent onto the scroll axis: \
             {vw}x{vh} against {hw}x{hh}"
        );
    }

    /// `Enter` drills into the selected node's FULL lineage: when the selection
    /// has both an upstream producer and a downstream consumer, the drilled
    /// scope keeps a two-hop chain — strictly wider than a one-hop slice.
    #[test]
    fn enter_scopes_the_full_transitive_lineage() {
        let mut m = model();
        // Walk to a node that has a producer (so it is not the top source) and
        // a consumer (so it is not the sink): step down once, then the lineage
        // must reach back up to the origin and forward to the dataset.
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j advanced off the top row"
        );
        let sel = m.selected().cloned().expect("a selection");
        let want = brightfield_protocol::graph::lineage(&m.graph_collapsed, &sel);
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter drilled in"
        );
        // The drilled scope is exactly the induced lineage — every kept node is
        // a lineage member and the count matches.
        assert_eq!(
            m.displayed_graph().nodes.len(),
            want.len(),
            "the drilled scope is the selection's full lineage"
        );
        assert!(
            m.displayed_graph().nodes.keys().all(|id| want.contains(id)),
            "every drilled node is on the selection's lineage"
        );
    }

    /// `t` transposes the reading axis — the keyboard twin of the flow-toggle
    /// click control — and re-seeds the layout each way.
    #[test]
    fn t_key_transposes_the_flow() {
        let mut m = model();
        assert_eq!(m.flow(), Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::T)], None),
            "t flipped the axis"
        );
        assert_eq!(m.flow(), Flow::Horizontal);
        assert!(m.feed_events(&[key(egui::Key::T)], None), "t flipped back");
        assert_eq!(m.flow(), Flow::Vertical);
    }

    /// Backspace is a plain-key fallback for Esc's widen/reset, so widening never
    /// depends on a remapped or synthesized Escape.
    #[test]
    fn backspace_widens_like_esc() {
        let mut m = model();
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter drilled in"
        );
        assert!(m.is_drilled());
        assert!(
            m.feed_events(&[key(egui::Key::Backspace)], None),
            "Backspace widened"
        );
        assert!(
            !m.is_drilled(),
            "Backspace popped the drill exactly as Esc does"
        );
        // And it still closes the steps sheet, matching Esc's dual role.
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(m.show_sheet());
        assert!(
            m.feed_events(&[key(egui::Key::Backspace)], None),
            "Backspace closed the sheet"
        );
        assert!(!m.show_sheet());
    }

    /// A keyboard move bumps the reframe cue so the canvas keeps the freshly
    /// selected node in view.
    #[test]
    fn keyboard_move_requests_a_reframe() {
        let mut m = model_flow(Flow::Vertical);
        let before = m.frame_gen();
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j moved the selection"
        );
        assert!(
            m.frame_gen() > before,
            "a keyboard move asks the canvas to reframe"
        );
    }

    /// `y` requests a yank of the selected dotted address (never a screen
    /// position) and flashes it.
    #[test]
    fn yank_requests_the_dotted_address() {
        let mut m = model();
        let sel = m.selected().cloned().expect("a boot selection");
        m.feed_events(&[key(egui::Key::Y)], None);
        assert_eq!(m.take_yank_request(), Some(sel.clone()));
        assert_eq!(m.yank_flash(), Some(&sel));
    }

    // -- Run-state: the data-honesty channel --------------------------------

    /// A seven-step chain contract, every step a recorded success except s4
    /// (a hash-clean skip — the engine's own freshness proof).
    fn chain_view() -> brightfield_protocol::ContractView {
        brightfield_protocol::view_from_contract_bytes(chain_json().as_bytes()).expect("chain view")
    }

    /// The run record [`chain_view`] reads: s1 to s7 in a line, s4 skipped as
    /// `hash_clean` and the rest succeeded.
    fn chain_json() -> String {
        let mut assets = String::new();
        let mut steps = String::new();
        for i in 1..=7 {
            let consumed_by = if i < 7 {
                format!(r#"["s{}"]"#, i + 1)
            } else {
                "[]".to_string()
            };
            assets.push_str(&format!(
                r#"{}{{ "id": "table:a{i}", "name": "a{i}", "kind": "table",
                     "produced_by": "s{i}", "consumed_by": {consumed_by} }}"#,
                if i > 1 { "," } else { "" },
            ));
            let reads = if i > 1 {
                format!(r#"["a{}"]"#, i - 1)
            } else {
                "[]".to_string()
            };
            let status = if i == 4 {
                r#"{ "state": "skipped", "skip_reason": "hash_clean" }"#
            } else {
                r#"{ "state": "success" }"#
            };
            steps.push_str(&format!(
                r#"{}{{ "name": "s{i}", "kind": "sql",
                     "sql": {{ "model_path": "models/s{i}.sql",
                               "sql_hash": "h{i}",
                               "statements": [ {{ "produces": ["a{i}"], "reads": {reads} }} ] }},
                     "status": {status} }}"#,
                if i > 1 { "," } else { "" },
            ));
        }
        format!(
            r#"{{ "contract_version": "b4/1",
                  "run": {{ "run_id": "r1", "protocol": {{ "name": "chain" }},
                            "outcome": "success" }},
                  "assets": [{assets}], "steps": [{steps}] }}"#
        )
    }

    /// The recorded run-state for a step of the chain view, composed the way
    /// the inspector composes it: state + typed skip reason, ingested.
    fn recorded(view: &brightfield_protocol::ContractView, step: &str) -> RunState {
        let s = &view.steps[step];
        run_state_recorded(Some(s.state), s.skip_reason_kind())
    }

    /// THE honesty test: editing an upstream step labels every downstream
    /// preview stale — not merely re-rendered — while the contract on disk
    /// still records success, because nothing ran. The un-edited upstream
    /// step keeps its recorded verdict.
    #[test]
    fn editing_an_upstream_step_labels_downstream_previews_stale_without_running() {
        let view = chain_view();
        let mut edits = EditOverlay::default();
        assert!(edits.is_empty(), "the read-only view starts un-edited");
        edits.mark_edited("s2", &view.graph);

        // The edited step itself: stale by its own edit.
        assert_eq!(
            edits.apply("s2", recorded(&view, "s2")),
            RunState::StaleOwnEdit
        );

        // Every dependent: the CONTRACT still says fresh (nothing ran — that
        // is the point), and the REPRESENTATION refuses to present it as
        // current anyway. This includes s4, whose hash-clean skip was proof
        // of freshness against the pipeline the run saw, not this one.
        for step in ["s3", "s4", "s5", "s6", "s7"] {
            let contract_says = recorded(&view, step);
            assert_eq!(
                contract_says,
                RunState::Fresh,
                "{step}: the recorded verdict is still fresh — nothing ran"
            );
            let labelled = edits.apply(step, contract_says);
            assert_eq!(
                labelled,
                RunState::StaleUpstream,
                "{step}: downstream of the edit, so labelled stale"
            );
            assert!(
                !labelled.is_current(),
                "{step}: a stale preview may never claim current"
            );
            assert_ne!(
                labelled.label(),
                RunState::Fresh.label(),
                "{step}: the stale label is visibly different words, not a re-render"
            );
        }

        // Upstream of the edit: untouched, and honestly still fresh.
        assert_eq!(edits.apply("s1", recorded(&view, "s1")), RunState::Fresh);
    }

    /// The ingestion rules: success reads fresh; a skip reads fresh only on
    /// the engine's typed freshness proof; an unproven skip, an unknown
    /// state and a missing record all refuse the claim; failure reads failed.
    #[test]
    fn run_state_is_ingested_from_recorded_state_and_typed_skip_reason() {
        use StepState::{Failed, Skipped, Success, Unknown};
        assert_eq!(run_state_recorded(Some(Success), None), RunState::Fresh);
        assert_eq!(
            run_state_recorded(Some(Skipped), Some(SkipReason::HashClean)),
            RunState::Fresh,
            "a hash-clean skip is the engine's own proof of freshness"
        );
        assert_eq!(
            run_state_recorded(Some(Skipped), Some(SkipReason::PreconditionFresh)),
            RunState::Fresh
        );
        assert_eq!(
            run_state_recorded(Some(Skipped), None),
            RunState::NeverRun,
            "a skip without a typed reason proves nothing — never green"
        );
        assert_eq!(
            run_state_recorded(Some(Skipped), Some(SkipReason::Other)),
            RunState::NeverRun
        );
        assert_eq!(run_state_recorded(Some(Failed), None), RunState::Failed);
        assert_eq!(run_state_recorded(Some(Unknown), None), RunState::NeverRun);
        assert_eq!(run_state_recorded(None, None), RunState::NeverRun);
    }

    /// Overlay precedence: an own edit beats everything (including a prior
    /// failure — the definition has moved on); a recorded failure stays
    /// visible under an upstream edit; an empty overlay changes nothing.
    #[test]
    fn edit_overlay_precedence_keeps_the_most_recent_fact_first() {
        let view = chain_view();
        let mut edits = EditOverlay::default();
        edits.mark_edited("s2", &view.graph);

        assert_eq!(
            edits.apply("s2", RunState::Failed),
            RunState::StaleOwnEdit,
            "the user's own edit is the newest fact about s2"
        );
        assert_eq!(
            edits.apply("s3", RunState::Failed),
            RunState::Failed,
            "a failure downstream of the edit stays visible — it is the more actionable signal"
        );
        assert_eq!(
            edits.apply("s3", RunState::NeverRun),
            RunState::StaleUpstream
        );

        let empty = EditOverlay::default();
        for state in RunState::ALL {
            assert_eq!(
                empty.apply("s3", state),
                state,
                "an empty overlay keeps the contract's word"
            );
        }
    }

    /// The inspector's facts carry the ingested pair, and composing them
    /// yields the two-channel disagreement that motivates the second field:
    /// s4 is "skipped" as execution and fresh as data.
    #[test]
    fn inspector_facts_compose_to_the_data_channel() {
        let view = chain_view();
        let graph = collapse_families(&view.graph);
        let statuses = view.seam_statuses();
        let a4 = graph
            .nodes
            .keys()
            .find(|k| k.ends_with(".a4"))
            .expect("a4 node")
            .clone();
        let facts = brightfield_protocol::inspector_for(
            &graph,
            &view.assets,
            &view.steps,
            &statuses,
            Some(&a4),
        );
        assert_eq!(
            facts.status,
            SeamStatus::Skipped,
            "execution channel: skipped"
        );
        assert_eq!(
            run_state_recorded(facts.step_state, facts.skip_reason),
            RunState::Fresh,
            "data channel: the typed hash-clean skip is proof of freshness"
        );
        assert_eq!(
            step_status_word(facts.status, facts.skip_reason, false),
            brightfield_protocol::UP_TO_DATE,
            "the inspector words a proven skip as current, not as a step that did not happen"
        );
    }

    /// A table whose step the run skipped as current reads up to date, until an
    /// edit to its step or one above it overtakes the run's proof.
    #[test]
    fn an_edit_since_the_run_takes_back_up_to_date() {
        let model_with = |edited: Option<&str>| {
            let mut inputs = load_contract_str(chain_json().as_bytes()).expect("chain inputs");
            if let Some(step) = edited {
                let graph = inputs.graph_full.clone();
                inputs.edits.mark_edited(step, &graph);
            }
            ProtocolModel::new(inputs, Flow::Vertical)
        };
        let state_of_a4 = |model: &ProtocolModel| {
            let node = model.node_of_step_table("a4").expect("a4 node").clone();
            model.column_table(&node).expect("a4 table").state
        };
        let sheet_of_s4 = |model: &ProtocolModel| {
            let row = model.sheet().rows().iter().find(|row| row.name == "s4");
            row.expect("s4 row").status
        };
        let fresh = model_with(None);
        assert_eq!(state_of_a4(&fresh), brightfield_protocol::UP_TO_DATE);
        assert_eq!(sheet_of_s4(&fresh), brightfield_protocol::UP_TO_DATE);
        assert!(
            fresh.step_ran("s4"),
            "a step skipped as current has its table"
        );
        for edited in ["s4", "s2"] {
            let model = model_with(Some(edited));
            assert_eq!(state_of_a4(&model), "skipped", "edit on {edited}");
            assert_eq!(sheet_of_s4(&model), "skipped", "edit on {edited}");
            assert!(model.step_ran("s4"), "an edit does not take the table away");
        }
    }

    /// Only a skip whose reason proves the table current reads up to date; a
    /// skip the reader cannot vouch for, and every other status, keep their
    /// own words.
    #[test]
    fn only_a_proven_skip_reads_up_to_date() {
        assert_eq!(
            step_status_word(
                SeamStatus::Skipped,
                Some(SkipReason::PreconditionFresh),
                false
            ),
            brightfield_protocol::UP_TO_DATE
        );
        assert_eq!(
            step_status_word(SeamStatus::Skipped, Some(SkipReason::Other), false),
            "skipped"
        );
        assert_eq!(
            step_status_word(SeamStatus::Skipped, None, false),
            "skipped"
        );
        assert_eq!(
            step_status_word(SeamStatus::Skipped, Some(SkipReason::HashClean), true),
            "skipped",
            "an edit since the run takes back the proof"
        );
        assert_eq!(
            step_status_word(SeamStatus::Ok, Some(SkipReason::HashClean), false),
            "ok"
        );
    }
}

#[cfg(test)]
mod marked_step_staleness {
    use super::*;

    fn open(shape: &str) -> ProtocolInputs {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/hand-written")
            .join(shape);
        load_protocol_through_arc(&dir, None).unwrap_or_else(|e| panic!("{shape}: {e}"))
    }

    /// A step that declares no data is outside the staleness computed over
    /// data edges: Brightfield cannot know what depends on it, so an edit to
    /// it marks no later step out of date.
    #[test]
    fn editing_an_undeclared_step_marks_no_later_step_out_of_date() {
        let inputs = open("command_undeclared_between");
        assert!(
            inputs.marks.contains_key("check_notes"),
            "{:?}",
            inputs.marks
        );
        let mut edits = EditOverlay::default();
        edits.mark_edited("check_notes", &inputs.graph_full);
        assert_eq!(
            edits.apply("check_notes", RunState::Fresh),
            RunState::StaleOwnEdit
        );
        assert_eq!(
            edits.apply("summarise_orders", RunState::Fresh),
            RunState::Fresh
        );

        // A data step's edit still drags what reads it.
        let mut edits = EditOverlay::default();
        edits.mark_edited("load_orders", &inputs.graph_full);
        assert_eq!(
            edits.apply("summarise_orders", RunState::Fresh),
            RunState::StaleUpstream
        );
    }
}

#[cfg(test)]
mod file_row_label_tests {
    use super::*;

    #[test]
    fn file_rows_drop_leading_dot_slash_for_display_only() {
        let yaml = "\
name: files
engine: duckdb
steps:
  - name: load_local
    sql: models/load_local.sql
    depends_on: [./california_housing_sample.csv]
    produces: [local_tbl]
  - name: load_nested
    sql: models/load_nested.sql
    depends_on: [./data/sales.csv]
    produces: [nested_tbl]
  - name: load_parent
    sql: models/load_parent.sql
    depends_on: [../outside.csv]
    produces: [parent_tbl]
  - name: load_rel
    sql: models/load_rel.sql
    depends_on: [raw/items.csv]
    produces: [rel_tbl]
";
        let models = [
            (
                "models/load_local.sql",
                "CREATE TABLE local_tbl AS SELECT 1;",
            ),
            (
                "models/load_nested.sql",
                "CREATE TABLE nested_tbl AS SELECT 1;",
            ),
            (
                "models/load_parent.sql",
                "CREATE TABLE parent_tbl AS SELECT 1;",
            ),
            ("models/load_rel.sql", "CREATE TABLE rel_tbl AS SELECT 1;"),
        ];
        let inputs = load_protocol_str(yaml, &models).expect("parse manifest");
        let model = ProtocolModel::new(inputs, Flow::Vertical);
        let spine = model.spine();
        let by_label = |label: &str| {
            spine
                .iter()
                .find(|r| r.role == SpineRole::Asset && r.label == label)
                .unwrap_or_else(|| panic!("no asset row for {label:?}: {spine:?}"))
        };

        assert_eq!(
            by_label("./california_housing_sample.csv").shown(),
            "california_housing_sample.csv"
        );
        assert_eq!(by_label("./data/sales.csv").shown(), "data/sales.csv");
        assert_eq!(by_label("../outside.csv").shown(), "../outside.csv");
        assert_eq!(by_label("raw/items.csv").shown(), "raw/items.csv");
        assert_eq!(file_row_shown("./"), None);
        assert_eq!(file_row_shown("././a.csv").as_deref(), Some("a.csv"));
    }
}

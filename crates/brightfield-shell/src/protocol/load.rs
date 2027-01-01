//! Loading a Protocol into [`ProtocolInputs`]: offline manifests, arc readings,
//! run contracts, run adoption, and stale-edit marking.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use brightfield_protocol::contract::Outcome;
use brightfield_protocol::contract_graph::{AssetMeta, RunView, SeamStatus, StepView};
use brightfield_protocol::graph::{AssetGraph, AssetId, StepId};
use brightfield_protocol::marks::StepMark;
use brightfield_protocol::{
    fold_graph, manifest_sql, ClassificationInput, ContractView, FoldState, FoldedGraph, StepRow,
    StepsSheet,
};

use crate::one_step::{ColumnFacts, OneStepProtocol};

use super::run_state::EditOverlay;
use super::spine::{sheet_rows_of_run, synth_sheet_rows, ModelJoins};

// ---------------------------------------------------------------------------
// Offline pipeline: arcform manifest -> asset graph + steps.
// ---------------------------------------------------------------------------

/// Inputs for the Protocol panel, assembled from a manifest, arc reading,
/// or emitted run contract: the single full uncollapsed [`AssetGraph`], the SQL
/// model sources and source-step identifiers needed for stage/drawer folding,
/// and the run-ordered step rows. Measured contract maps
/// (`statuses`/`assets`/`steps`) are empty offline — the inspector then shows
/// lineage detail only.
pub struct ProtocolInputs {
    /// The protocol name (breadcrumb + window title).
    pub protocol: String,
    /// The single full uncollapsed asset graph; all folded views derive from it.
    pub graph_full: AssetGraph,
    /// SQL source text keyed by step id, used for stage/drawer classification and CTE expansion.
    pub sql_sources: BTreeMap<StepId, String>,
    /// The text of each step file, for a data file's Protocol, whose
    /// `sql_sources` hold a stand-in for a step arc recorded.
    pub step_files: BTreeMap<StepId, String>,
    /// Own-files source ingest steps (load/silver/failed) that fold into ingest drawers.
    pub source_steps: BTreeSet<StepId>,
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
    /// The `(run_id, possible_copies)` from the newest run record seen for this
    /// Protocol, captured independently of step-set matching in [`Self::adopt_run`]
    /// so saving a new step before re-running does not drop an active
    /// possible-copies warning.
    pub observed_run_copies: Option<(String, Vec<brightfield_protocol::PossibleCopy>)>,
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
    /// The chart or dashboard node already loaded into the chart document at
    /// open, when one was opened directly (such as a file under `dashboards/`
    /// or `charts/` on an agent-authored Protocol). `None` lets
    /// [`super::ProtocolModel::new`] derive the default page for [`Self::table`].
    pub held_chart: Option<AssetId>,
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
    /// The document [`brightfield_workbench::audit`] runs a registry over
    /// (`every_protocol_pane_passes_the_contract_audit`): the gate constructs
    /// every pane and asks each for its [`brightfield_workbench::Subject`] over
    /// an empty document, so "empty" has to be a value this crate can build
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
            first_producers: BTreeMap::new(),
        };
        Self {
            protocol: String::new(),
            graph_full: graph,
            sql_sources: BTreeMap::new(),
            step_files: BTreeMap::new(),
            source_steps: BTreeSet::new(),
            statuses: BTreeMap::new(),
            assets: BTreeMap::new(),
            steps: BTreeMap::new(),
            run: None,
            observed_run_copies: None,
            run_is_preview: false,
            previous_measures: BTreeMap::new(),
            sheet_rows: Vec::new(),
            columns: Vec::new(),
            tiles: Vec::new(),
            table: None,
            held_chart: None,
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

    /// Effective own-files source ingest steps for classification and folding:
    /// [`Self::source_steps`] when explicitly populated, else derived from
    /// [`Self::manifest_dir`] or [`Self::source`] via
    /// [`crate::own_files::folder_made_with_steps`].
    #[must_use]
    pub fn effective_source_steps(&self) -> BTreeSet<StepId> {
        if !self.source_steps.is_empty() {
            return self.source_steps.clone();
        }
        let dir = self
            .manifest_dir
            .as_deref()
            .or_else(|| self.source.as_ref().map(|s| s.dir.as_path()));
        dir.and_then(crate::own_files::folder_made_with_steps)
            .map(|steps| steps.into_iter().collect())
            .unwrap_or_default()
    }

    /// Compute the resting [`FoldedGraph`] for these inputs under
    /// [`FoldState::default_for`].
    #[must_use]
    pub fn resting_folded_graph(&self) -> FoldedGraph {
        let source_steps = self.effective_source_steps();
        let input = ClassificationInput {
            sql_sources: &self.sql_sources,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&self.graph_full, &input);
        fold_graph(&self.graph_full, &input, &state)
    }

    /// Name `table` as the relation an engine session holds, and give it the
    /// node of the dashboard Brightfield generates for it.
    ///
    /// **The one way a document comes to hold a table**, so a document that
    /// holds one has that table's dashboard in its graph: the spine lists the
    /// dashboard as the node it is because the graph has it, not because a row
    /// was synthesised beside the table.
    pub fn hold_table(&mut self, table: AssetId) {
        brightfield_protocol::graph::add_generated_dashboard(&mut self.graph_full, &table);
        self.table = Some(table);
    }

    /// Name `table` as the relation an engine session holds, **adding no
    /// dashboard**: the way a window that moved to another node of its graph
    /// holds it. A generated dashboard is made only for the table the file
    /// opened as, so moving to a node gives that node no chart it did not have.
    pub fn hold_node(&mut self, table: AssetId) {
        self.table = Some(table);
    }

    /// Hang the chart and dashboard files a Protocol folder holds on the full
    /// graph, as [`Self::hold_table`] does the generated dashboard. Called
    /// after `hold_table`, so a saved dashboard that is the generated one's
    /// node is not added a second time.
    pub fn add_chart_files(&mut self, files: &[brightfield_protocol::chart_file::ChartFile]) {
        brightfield_protocol::chart_file::add_chart_files(
            &mut self.graph_full,
            &self.protocol,
            files,
        );
    }

    /// Attach the Protocol's bound report node and its upstream edges on the
    /// full graph when `dir` holds a report file (`report.md` or `report:` in
    /// `arcform.yaml`).
    pub fn attach_report_node(&mut self, dir: &Path) {
        brightfield_protocol::report_file::attach_report_node(
            &mut self.graph_full,
            dir,
            &self.protocol,
        );
    }

    /// Adopt the newest record in the Protocol folder `dir` of a run of `protocol` that matches
    /// these steps ([`Self::adopt_run`]), noting whether it was a preview
    /// ([`crate::run::preview_ids`]).
    pub fn adopt_newest_run(&mut self, dir: &std::path::Path, protocol: &str) {
        let mut records = crate::run::records_newest_first(dir, protocol);
        while let Some(view) = records.next() {
            if self.observed_run_copies.is_none() {
                self.observed_run_copies =
                    Some((view.run.run_id.clone(), view.run.possible_copies.clone()));
            }
            if self.adopt_run(dir, &view) {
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
    /// in [`Self::edits`]. A preview ran a step without the statements that
    /// write a file, so its record is compared with the text less those.
    pub fn mark_stale_edits(&mut self, disk_sql: &BTreeMap<String, String>) {
        self.edits = EditOverlay::default();
        for (step, disk_text) in disk_sql {
            let Some(ran_text) = self.steps.get(step).and_then(|s| s.sql_text.as_deref()) else {
                continue;
            };
            let disk_norm = disk_text.replace("\r\n", "\n");
            let ran_norm = ran_text.replace("\r\n", "\n");
            let without_writes = || {
                crate::sql_reading::file_writes(&disk_norm)
                    .filter(|found| !found.may_write_more)
                    .map(|found| found.cut_from(&disk_norm))
            };
            if disk_norm.trim_end() != ran_norm.trim_end()
                && !(self.run_is_preview
                    && without_writes().is_some_and(|sql| sql.trim_end() == ran_norm.trim_end()))
            {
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
    ///
    /// A preview that left out the steps that write a file is still a run of
    /// these steps ([`crate::run::records_these_steps`], which reads what
    /// it left out from the Protocol folder `dir`), and those read as not run.
    pub fn adopt_run(&mut self, dir: &std::path::Path, view: &ContractView) -> bool {
        // A step typed and not yet saved is in no manifest a run read, so a
        // record is compared with the steps less those.
        let declared: BTreeSet<&StepId> = self
            .graph_full
            .seams
            .keys()
            .filter(|step| !self.typed.contains_key(*step))
            .collect();
        let recorded: BTreeSet<&StepId> = view.steps.keys().collect();
        if view.run.protocol != self.protocol
            || !crate::run::records_these_steps(dir, &view.run.run_id, &declared, &recorded)
        {
            return false;
        }
        self.statuses = view.seam_statuses();
        self.assets.clone_from(&view.assets);
        self.steps.clone_from(&view.steps);
        if self.observed_run_copies.is_none() {
            self.observed_run_copies =
                Some((view.run.run_id.clone(), view.run.possible_copies.clone()));
        }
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
        self.sheet_rows =
            sheet_rows_of_run(view, &self.graph_full, |step| self.typed.contains_key(step));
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
    let mut reading = read_protocol_from_path(spec_path, &text, dir)?;
    let sources = brightfield_protocol::graph::load_model_sources(&manifest, dir);
    overlay_source_errors(&mut reading, &manifest, &sources);
    let graph_full = brightfield_protocol::build_graph_from_reading_unmarked(&manifest, &reading);
    let sql_by_step = manifest_sql(&sources);
    remember_step_readings(&reading, &sql_by_step);
    let mut inputs = inputs_from_graph(
        manifest.name.clone(),
        graph_full,
        &sql_by_step,
        None,
        Some(&manifest),
    );
    inputs.manifest_dir = Some(dir.to_path_buf());
    inputs.source_steps = crate::own_files::folder_made_with_steps(dir)
        .map(|steps| steps.into_iter().collect())
        .unwrap_or_default();
    inputs.model_joins = ModelJoins::read(dir);
    inputs.add_chart_files(&crate::chart_files::chart_files_in(dir, None));
    inputs.attach_report_node(dir);
    Ok(inputs)
}

/// Load a Protocol folder through arc's own reading ([`arc::spec::read_protocol`]),
/// without running any step or writing to the folder.
///
/// Builds the full graph from [`brightfield_protocol::build_graph_from_reading`]
/// (keeping SQL sources on disk for dynamic CTE expansion), attaches any model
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
        let manifest_step = if let Some(check) = &step.check {
            crate::one_step::check_manifest_step(&step.name, &check.risk, check.severity)?
        } else if let Some(op) = &step.operator {
            crate::one_step::operator_manifest_step(&step.name, op)?
        } else if let Some(command) = &step.command {
            command.manifest_step()?
        } else {
            crate::one_step::typed_manifest_step(&step.name)?
        };
        // top level: unsaved kept steps append to the top-level step list.
        manifest.top_level_steps_mut().push(manifest_step);
        add_kept_step(&mut reading, step);
    }
    let graph_full = if sources.values().any(Result::is_err) {
        let mut graph_reading = reading.clone();
        overlay_source_errors(&mut graph_reading, &manifest, &sources);
        brightfield_protocol::build_graph_from_reading(&manifest, &graph_reading)
    } else {
        brightfield_protocol::build_graph_from_reading(&manifest, &reading)
    };
    let mut inputs = inputs_from_graph(
        manifest.name.clone(),
        graph_full,
        &manifest_sql(&sources),
        Some(reading),
        Some(&manifest),
    );
    inputs.manifest_dir = Some(dir.to_path_buf());
    inputs.source_steps = crate::own_files::folder_made_with_steps(dir)
        .map(|steps| steps.into_iter().collect())
        .unwrap_or_default();
    inputs.model_joins = ModelJoins::read(dir);
    inputs.add_chart_files(&crate::chart_files::chart_files_in(dir, None));
    inputs.attach_report_node(dir);
    inputs.typed = typed.iter().map(|t| (t.name.clone(), t.rows)).collect();
    inputs.adopt_newest_run(dir, &manifest.name);
    // A step file changed since that run no longer made what the record counts
    // (`a_step_changed_since_the_run_says_to_run_it` in `tests/step_loss.rs`).
    inputs.mark_stale_edits(&manifest_sql(&sources));
    Ok(inputs)
}

/// The kind arc's reading gives a name a `command:` step declares and no
/// other step holds, from its spelling: an address with a scheme is `remote`,
/// a name ending in a slash a `directory`, and any other a `file`. A name with
/// a wildcard stands for several files, which the reading calls a `table`
/// where a step produces it, and otherwise a `source`.
fn declared_kind(name: &str, produced: bool) -> &'static str {
    let remote = name.split_once("://").is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if remote {
        "remote"
    } else if name.contains(['*', '?', '[']) {
        if produced {
            "table"
        } else {
            "source"
        }
    } else if name.ends_with(['/', std::path::MAIN_SEPARATOR]) {
        "directory"
    } else {
        "file"
    }
}

/// Add the kept step `step` to `reading` as arc will read it once recorded:
/// an `op:` step with its resolved typed reads/produces assets and remote
/// sources, a `command:` step with what it declares, a `check:` step, or a SQL
/// step of one statement creating its table.
fn add_kept_step(reading: &mut arc::spec::ProtocolReading, step: &crate::typed_sql::TypedStep) {
    use arc::spec::{AssetReading, Declared, OperatorRef, StatementReading, StepKind, StepReading};
    // Before the hooks arc lists after the pipeline's steps, as a step of the
    // pipeline is.
    let at = reading
        .steps
        .iter()
        .rposition(|s| s.kind != StepKind::Hook)
        .map_or(0, |last| last + 1);

    if let Some(op) = &step.operator {
        let (raw_name, raw_ver) = op
            .op_ref
            .split_once('@')
            .map_or((op.op_ref.trim(), ""), |(n, v)| (n.trim(), v.trim()));
        let known = crate::unknown_operator::is_known(&op.op_ref);
        let mut sources = serde_yaml::to_value(&op.with)
            .ok()
            .and_then(|yaml| {
                brightfield_protocol::graph::operator_step_assets(&op.op_ref, Some(&yaml))
            })
            .map(|assets| assets.sources)
            .unwrap_or_default();
        let mut reads = Vec::new();
        let mut creates = Vec::new();
        let record_asset =
            |list: &mut Vec<AssetReading>, name: &str, kind: &str, creator: Option<&str>| {
                if let Some(existing) = list.iter_mut().find(|a| a.name == name) {
                    if let Some(c) = creator {
                        if !existing.created_by.iter().any(|s| s == c) {
                            existing.created_by.push(c.to_string());
                        }
                    }
                    if existing.kind == "source" && kind != "source" {
                        existing.kind = kind.to_string();
                    }
                } else {
                    list.push(AssetReading {
                        name: name.to_string(),
                        as_written: None,
                        kind: kind.to_string(),
                        created_by: creator.map(|c| vec![c.to_string()]).unwrap_or_default(),
                        changed_by: Vec::new(),
                    });
                }
            };
        for asset in &op.reads {
            if asset.kind.eq_ignore_ascii_case("remote") {
                if !sources.iter().any(|s| s == &asset.name) {
                    sources.push(asset.name.clone());
                }
                continue;
            }
            let lower = asset.name.to_lowercase();
            reads.push(lower.clone());
            record_asset(&mut reading.assets, &lower, &asset.kind, None);
        }
        for asset in &op.produces {
            let lower = asset.name.to_lowercase();
            creates.push(lower.clone());
            record_asset(&mut reading.assets, &lower, &asset.kind, Some(&step.name));
        }
        reads.sort();
        reads.dedup();
        creates.sort();
        creates.dedup();
        sources.sort();
        sources.dedup();
        reading.assets.sort_by(|a, b| a.name.cmp(&b.name));
        reading.steps.insert(
            at,
            StepReading {
                name: step.name.clone(),
                kind: StepKind::Op,
                block: None,
                operator: Some(OperatorRef {
                    name: raw_name.to_string(),
                    version: raw_ver.to_string(),
                    known,
                }),
                statements: Vec::new(),
                reads,
                creates,
                changes: Vec::new(),
                sources,
                depends_on: Declared::Absent,
                produces: Declared::Absent,
                connection: None,
                stage: arc::spec::default_stage_for_operator(&op.op_ref).map(str::to_string),
                stage_authored: false,
                group: None,
                tags: Vec::new(),
            },
        );
        return;
    }

    if let Some(command) = &step.command {
        // What arc reads of a `command:` step is what the step declares: each
        // name it reads and each it produces, a name no other step makes taken
        // as the file, folder or address its spelling says it is.
        let declared = |names: Vec<String>| {
            if names.is_empty() {
                Declared::Absent
            } else {
                Declared::Names(names)
            }
        };
        let mut reads = Vec::new();
        for name in command.declared_reads() {
            let lower = name.to_lowercase();
            if !reading.assets.iter().any(|a| a.name == lower) {
                reading.assets.push(AssetReading {
                    name: lower.clone(),
                    as_written: (name != lower).then(|| name.clone()),
                    kind: declared_kind(&name, false).to_string(),
                    created_by: Vec::new(),
                    changed_by: Vec::new(),
                });
            }
            reads.push(lower);
        }
        let mut creates = Vec::new();
        for name in command.declared_produces() {
            let lower = name.to_lowercase();
            let kind = declared_kind(&name, true);
            if let Some(held) = reading.assets.iter_mut().find(|a| a.name == lower) {
                if !held.created_by.iter().any(|s| s == &step.name) {
                    held.created_by.push(step.name.clone());
                }
                if held.kind == "source" {
                    held.kind = kind.to_string();
                }
            } else {
                reading.assets.push(AssetReading {
                    name: lower.clone(),
                    as_written: (name != lower).then(|| name.clone()),
                    kind: kind.to_string(),
                    created_by: vec![step.name.clone()],
                    changed_by: Vec::new(),
                });
            }
            creates.push(lower);
        }
        reads.sort();
        reads.dedup();
        creates.sort();
        creates.dedup();
        reading.assets.sort_by(|a, b| a.name.cmp(&b.name));
        reading.steps.insert(
            at,
            StepReading {
                name: step.name.clone(),
                kind: StepKind::Command,
                block: None,
                operator: None,
                statements: Vec::new(),
                reads,
                creates,
                changes: Vec::new(),
                sources: Vec::new(),
                depends_on: declared(command.declared_reads()),
                produces: declared(command.declared_produces()),
                connection: None,
                stage: None,
                stage_authored: false,
                group: None,
                tags: Vec::new(),
            },
        );
        return;
    }

    let is_check = step.check.is_some();
    let table = step.name.to_lowercase();
    // Before Save, a grid-edited `patch-rows` step's companion `read-file` step
    // does not exist yet, so match `lineage_model` and list the base table.
    let raw_reads: &[String] = if step.patch.is_some() {
        &step.reads[..step.reads.len().min(1)]
    } else {
        &step.reads
    };
    let mut reads: Vec<String> = raw_reads.iter().map(|t| t.to_lowercase()).collect();
    reads.sort();
    reads.dedup();
    let creates = if is_check {
        Vec::new()
    } else {
        vec![table.clone()]
    };
    reading.steps.insert(
        at,
        StepReading {
            name: step.name.clone(),
            kind: if is_check {
                StepKind::Check
            } else {
                StepKind::Sql
            },
            block: None,
            operator: None,
            statements: vec![StatementReading {
                index: 1,
                line: 1,
                byte_range: None,
                form: if is_check {
                    arc::spec::StatementForm::Query
                } else {
                    arc::spec::StatementForm::Create
                },
                reads: reads.clone(),
                creates: creates.clone(),
                changes: Vec::new(),
                destroys: Vec::new(),
                internal: Vec::new(),
                file_destination: None,
                dynamic_table_calls: false,
                read_by: "brightfield".to_string(),
                unread: None,
            }],
            reads,
            creates,
            changes: Vec::new(),
            sources: Vec::new(),
            depends_on: Declared::Absent,
            produces: Declared::Absent,
            connection: None,
            stage: None,
            stage_authored: false,
            group: None,
            tags: Vec::new(),
        },
    );
    if !is_check && !reading.assets.iter().any(|a| a.name == table) {
        reading.assets.push(AssetReading {
            name: table,
            as_written: None,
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
    load_manifest(&manifest, &embedded_sources(&manifest, models)?)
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
        .leaves()
        .into_iter()
        .filter_map(|step| {
            let model = step
                .sql
                .as_ref()
                .or(step.check.as_ref())
                .or(step.measure.as_ref())?;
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
/// the step's name: the load [`load_protocol_str`] ends in, reading the graph
/// through arc's own SQL reader (`arc::spec::read_protocol`).
///
/// # Errors
///
/// Arc's refusal text if `arc::spec::read_protocol` refuses the staged manifest,
/// or an I/O error if the temporary staging folder cannot be created.
pub(crate) fn load_manifest(
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> Result<ProtocolInputs, String> {
    inputs_from(manifest, sources)
}

/// [`load_manifest`], with `typed`, the steps kept in the window and not yet
/// recorded, overlaid onto arc's reading after the base manifest's steps (as
/// [`load_protocol_through_arc_with_typed`] does on the hand-written route).
///
/// # Errors
///
/// As [`load_manifest`], or if a kept step cannot form a manifest step.
pub(crate) fn load_manifest_with_typed(
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
    typed: &[crate::typed_sql::TypedStep],
) -> Result<ProtocolInputs, String> {
    let mut reading = read_protocol_in_memory(manifest, sources)?;
    let mut manifest = manifest.clone();
    let mut sql_by_step = manifest_sql(sources);
    for step in typed {
        let manifest_step = if let Some(check) = &step.check {
            sql_by_step.insert(step.name.clone(), step.statement.clone());
            crate::one_step::check_manifest_step(&step.name, &check.risk, check.severity)?
        } else if let Some(op) = &step.operator {
            crate::one_step::operator_manifest_step(&step.name, op)?
        } else if let Some(command) = &step.command {
            // What it reads and produces is on the step itself, so the graph
            // is handed no model for it.
            command.manifest_step()?
        } else {
            sql_by_step.insert(step.name.clone(), crate::typed_sql::lineage_model(step));
            crate::one_step::typed_manifest_step(&step.name)?
        };
        // top level: unsaved kept steps append to the top-level step list.
        manifest.top_level_steps_mut().push(manifest_step);
        add_kept_step(&mut reading, step);
    }
    remember_step_readings(&reading, &sql_by_step);
    let graph_full = brightfield_protocol::build_graph_from_reading_unmarked(&manifest, &reading);
    Ok(inputs_from_graph(
        manifest.name.clone(),
        graph_full,
        &sql_by_step,
        None,
        Some(&manifest),
    ))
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
    // The SQL each step ran, off the contract's own step records — the input
    // `manifest_sql` derives from a manifest's model files. A step with no SQL
    // (an `op`, a `command`) is skipped, which is what the manifest path's
    // `filter_map` over `step.sql` does too.
    let sql_sources: BTreeMap<StepId, String> = view
        .steps
        .iter()
        .filter_map(|(name, step)| step.sql_text.clone().map(|sql| (name.clone(), sql)))
        .collect();
    Ok(ProtocolInputs {
        protocol: view.graph.protocol.clone(),
        graph_full,
        sql_sources,
        step_files: BTreeMap::new(),
        source_steps: BTreeSet::new(),
        statuses: view.seam_statuses(),
        assets: view.assets.clone(),
        steps: view.steps.clone(),
        observed_run_copies: Some((view.run.run_id.clone(), view.run.possible_copies.clone())),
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
        held_chart: None,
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
/// a step whose [`SeamStatus`] is `NotRun`, and [`super::ProtocolModel::last_run_word`]
/// gives it for a document whose [`super::ProtocolModel::run`] is `None`. The strip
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

/// Derive the panel's inputs from a parsed manifest and its models' sources
/// through arc's reading ([`arc::spec::read_protocol`] and
/// [`brightfield_protocol::build_graph_from_reading_unmarked`]), so a start
/// that ships inside the binary, an in-memory one-step Protocol, and a
/// manifest read off disk derive their graph from arc's SQL reader.
fn inputs_from(
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> Result<ProtocolInputs, String> {
    load_manifest_with_typed(manifest, sources, &[])
}

/// Read a manifest file on disk through arc's reading without running any step.
///
/// When `spec_path` is `arcform.yaml`, reads `dir` directly so file and parent
/// directory permissions are observed verbatim. When `spec_path` carries
/// another filename (such as a standalone fixture like `degrade.yaml`), writes
/// a scratch `arcform.yaml` pointing pipeline steps' SQL files at their
/// absolute paths under `dir` and copying in-folder hook SQL files to the same
/// relative path under the scratch folder ([`crate::unknown_operator::stage_hook_sql`]),
/// because arc refuses a hook SQL path outside the folder it reads, then
/// restores the manifest-relative paths in warnings and unread messages.
fn read_protocol_from_path(
    spec_path: &str,
    text: &str,
    dir: &Path,
) -> Result<arc::spec::ProtocolReading, String> {
    let options = arc::spec::ReadOptions {
        duckdb: crate::run::reading_duckdb(),
    };
    if Path::new(spec_path)
        .file_name()
        .is_some_and(|name| name == arc::spec::MANIFEST_FILENAME)
    {
        return crate::unknown_operator::read_protocol(dir, &options).map_err(|e| e.to_string());
    }
    let abs_dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut raw: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| format!("protocol parse error: {e}"))?;
    let scratch = tempfile::tempdir().map_err(|e| format!("create scratch dir: {e}"))?;
    let mut pointed: Vec<(String, String)> = Vec::new();
    let mut hooks: Vec<&mut serde_yaml::Mapping> = Vec::new();
    if let Some(top) = raw.as_mapping_mut() {
        let mut steps = None;
        let mut declared_hooks = None;
        for (key, value) in top.iter_mut() {
            match key.as_str() {
                Some("steps") => steps = Some(value),
                Some("hooks") => declared_hooks = Some(value),
                _ => {}
            }
        }
        fn point_step_sql(
            step: &mut serde_yaml::Mapping,
            abs_dir: &Path,
            pointed: &mut Vec<(String, String)>,
        ) {
            if let Some(serde_yaml::Value::Sequence(inner)) = step.get_mut("steps") {
                for child in inner
                    .iter_mut()
                    .filter_map(serde_yaml::Value::as_mapping_mut)
                {
                    point_step_sql(child, abs_dir, pointed);
                }
                return;
            }
            for key in ["sql", "check", "measure"] {
                if let Some(serde_yaml::Value::String(file)) = step.get_mut(key) {
                    let path = abs_dir.join(&*file).to_string_lossy().into_owned();
                    pointed.push((path.clone(), std::mem::replace(file, path)));
                }
            }
        }
        for step in steps
            .and_then(serde_yaml::Value::as_sequence_mut)
            .into_iter()
            .flatten()
            .filter_map(serde_yaml::Value::as_mapping_mut)
        {
            point_step_sql(step, &abs_dir, &mut pointed);
        }
        if let Some(declared) = declared_hooks.and_then(serde_yaml::Value::as_mapping_mut) {
            for (key, value) in declared.iter_mut() {
                let is_hook = key.as_str().is_some_and(|key| {
                    ["on_init", "on_success", "on_failure", "on_exit"].contains(&key)
                });
                if let Some(step) = value.as_mapping_mut().filter(|_| is_hook) {
                    hooks.push(step);
                }
            }
        }
    }
    // arc reads a hook's SQL only from inside the folder it reads, so each is staged there.
    pointed.extend(crate::unknown_operator::stage_hook_sql(
        hooks,
        &abs_dir,
        scratch.path(),
    ));
    pointed.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    let restore = |msg: &mut String| {
        for (abs, rel) in &pointed {
            *msg = msg.replace(abs.as_str(), rel);
        }
    };
    let staged_yaml =
        serde_yaml::to_string(&raw).map_err(|e| format!("serialise manifest: {e}"))?;
    std::fs::write(
        scratch.path().join(arc::spec::MANIFEST_FILENAME),
        staged_yaml,
    )
    .map_err(|e| format!("write scratch manifest: {e}"))?;
    let mut reading =
        crate::unknown_operator::read_protocol(scratch.path(), &options).map_err(|e| {
            let mut msg = e.to_string();
            restore(&mut msg);
            msg
        })?;
    reading.warnings.iter_mut().for_each(&restore);
    for stmt in reading
        .steps
        .iter_mut()
        .flat_map(|s| s.statements.iter_mut())
    {
        if let Some(unread) = stmt.unread.as_mut() {
            restore(unread);
        }
    }
    Ok(reading)
}

/// Stage an in-memory `(manifest, sources)` pair into a temporary folder and
/// read it through [`crate::unknown_operator::read_protocol`].
///
/// Each SQL step's model path is mapped to a collision-free file under the
/// temporary folder and restored in warnings and unread messages afterwards.
/// Pre-classified `Err` entries in `sources` (carrying `absent:`, `unreadable:`
/// or `unavailable:` tags) are preserved in `reading.warnings` so
/// [`brightfield_protocol::build_graph_from_reading_unmarked`] keeps the same
/// degradation class.
fn read_protocol_in_memory(
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) -> Result<arc::spec::ProtocolReading, String> {
    let scratch = tempfile::tempdir().map_err(|e| format!("create scratch dir: {e}"))?;
    let models_dir = scratch.path().join("__bf_models");
    let mut staged = manifest.clone();
    let mut staged_paths: Vec<(String, String)> = Vec::new();
    let mut source_errors: Vec<(String, String)> = Vec::new();

    let mut idx = 0usize;
    let mut stage_step = |step: &mut brightfield_protocol::Step| -> Result<(), String> {
        let Some(slot) = step
            .sql
            .as_mut()
            .or(step.check.as_mut())
            .or(step.measure.as_mut())
        else {
            return Ok(());
        };
        let orig = slot.clone();
        let rel = format!("__bf_models/{idx}.sql");
        idx += 1;
        *slot = rel.clone();
        staged_paths.push((rel.clone(), orig.clone()));
        match sources.get(&step.name) {
            Some(Ok(sql)) => {
                std::fs::create_dir_all(&models_dir)
                    .map_err(|e| format!("create scratch models dir: {e}"))?;
                std::fs::write(scratch.path().join(&rel), sql)
                    .map_err(|e| format!("write scratch model {orig}: {e}"))?;
            }
            Some(Err(err)) => {
                source_errors.push((orig, err.clone()));
            }
            None => {
                source_errors.push((orig, "unavailable: model source not loaded".to_string()));
            }
        }
        Ok(())
    };
    // top level: rewrites model paths in place on both top-level and nested block steps for staging.
    for step in staged.top_level_steps_mut() {
        if let Some(inner) = step.steps.as_mut() {
            for child in inner {
                stage_step(child)?;
            }
        } else {
            stage_step(step)?;
        }
    }

    let staged_yaml =
        serde_yaml::to_string(&staged).map_err(|e| format!("serialise manifest: {e}"))?;
    std::fs::write(
        scratch.path().join(arc::spec::MANIFEST_FILENAME),
        staged_yaml,
    )
    .map_err(|e| format!("write scratch manifest: {e}"))?;

    staged_paths.sort_by_key(|(rel, _)| std::cmp::Reverse(rel.len()));
    let restore = |msg: &mut String| {
        for (rel, orig) in &staged_paths {
            *msg = msg.replace(rel.as_str(), orig);
        }
    };

    let options = arc::spec::ReadOptions {
        duckdb: crate::run::reading_duckdb(),
    };
    let mut reading =
        crate::unknown_operator::read_protocol(scratch.path(), &options).map_err(|e| {
            let mut msg = e.to_string();
            restore(&mut msg);
            msg
        })?;
    reading.warnings.iter_mut().for_each(&restore);
    for stmt in reading
        .steps
        .iter_mut()
        .flat_map(|s| s.statements.iter_mut())
    {
        if let Some(unread) = stmt.unread.as_mut() {
            restore(unread);
        }
    }
    for (orig, err) in source_errors {
        replace_read_warning(&mut reading, &orig, &err);
    }
    Ok(reading)
}

/// Overlay `Err` entries from `sources` (which carry `load_model_sources`'s
/// `classify_read_failure` degradation tags) onto `reading.warnings` so
/// `decode_step_from_reading` keeps exact `ModelUnreadable` / `ModelAbsent` /
/// `ModelUnavailable` verdicts.
fn overlay_source_errors(
    reading: &mut arc::spec::ProtocolReading,
    manifest: &brightfield_protocol::Manifest,
    sources: &BTreeMap<StepId, Result<String, String>>,
) {
    for step in manifest.leaves() {
        let Some(model) = step
            .sql
            .as_deref()
            .or(step.check.as_deref())
            .or(step.measure.as_deref())
        else {
            continue;
        };
        if let Some(Err(err)) = sources.get(&step.name) {
            replace_read_warning(reading, model, err);
        }
    }
}

fn replace_read_warning(reading: &mut arc::spec::ProtocolReading, model: &str, err: &str) {
    let prefix = format!("could not read {model}: ");
    let replacement = format!("{prefix}{err}");
    if let Some(existing) = reading.warnings.iter_mut().find(|w| w.starts_with(&prefix)) {
        *existing = replacement;
    } else {
        reading.warnings.push(replacement);
    }
}

/// Hand arc's reading of each SQL step of `reading` to [`crate::sql_reading`], by
/// the step's text in `sql_by_step`, so the sink checks a frame asks
/// ([`crate::protocol::ProtocolModel::is_sink_step`]) find the reading arc made on load rather
/// than asking DuckDB again. In a Protocol with connections arc reads its steps'
/// tables against them, which a reading of the text alone does not, so each step
/// whose SQL says `COPY` or `EXPORT` is read again here, on the load's thread,
/// rather than on the window's first frame.
fn remember_step_readings(
    reading: &arc::spec::ProtocolReading,
    sql_by_step: &BTreeMap<StepId, String>,
) {
    for step in &reading.steps {
        if step.kind == arc::spec::StepKind::Hook {
            continue;
        }
        let Some(sql) = sql_by_step.get(&step.name) else {
            continue;
        };
        if reading.connections.is_empty() && step.connection.is_none() {
            crate::sql_reading::remember(sql, &step.statements);
        } else if crate::sql_reading::may_write_a_file(sql) {
            let _ = crate::sql_reading::statements(sql);
        }
    }
}

pub(super) fn inputs_from_graph(
    protocol: String,
    graph_full: AssetGraph,
    sql_by_step: &BTreeMap<StepId, String>,
    reading: Option<arc::spec::ProtocolReading>,
    manifest: Option<&brightfield_protocol::Manifest>,
) -> ProtocolInputs {
    let sheet_rows = synth_sheet_rows(&graph_full);
    if let Some(reading) = &reading {
        remember_step_readings(reading, sql_by_step);
    }
    ProtocolInputs {
        protocol,
        graph_full,
        sql_sources: sql_by_step.clone(),
        step_files: BTreeMap::new(),
        source_steps: BTreeSet::new(),
        statuses: BTreeMap::new(),
        assets: BTreeMap::new(),
        steps: BTreeMap::new(),
        // A manifest is a declaration: there is no run behind it, which is what
        // the `(no run)` disclosure on the shipped start's own button says out
        // loud before the click.
        run: None,
        observed_run_copies: None,
        run_is_preview: false,
        previous_measures: BTreeMap::new(),
        sheet_rows,
        // A manifest declares relations, not columns: nothing here profiled a
        // table, so the outline lists assets alone. The data-file path fills
        // these in afterwards — `crate::one_step::OneStepProtocol::inputs`.
        columns: Vec::new(),
        tiles: Vec::new(),
        table: None,
        held_chart: None,
        source: None,
        generated: None,
        folder_refused: None,
        reading_refused: None,
        typed: BTreeMap::new(),
        model_joins: None,
        edits: EditOverlay::default(),
        marks: reading
            .as_ref()
            .map(|r| brightfield_protocol::marks::step_marks_for(r, manifest))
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

#[cfg(test)]
mod marked_step_staleness {
    use std::path::Path;

    use brightfield_workbench::subject::RunState;

    use super::super::run_state::EditOverlay;
    use super::{load_protocol_through_arc, ProtocolInputs};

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

    /// `load_protocol_str` reads through arc's reading rather than
    /// `extract_statement_assets`: an `UPDATE` statement wires a change edge
    /// into its target table (which `extract_statement_assets` does not
    /// extract) and an `engine: postgres` step reads in Postgres dialect.
    #[test]
    fn load_protocol_str_uses_arc_reading_for_dml_and_non_duckdb_dialects() {
        let update_yaml = "\
name: mutating
engine: duckdb
steps:
  - name: create_orders
    sql: models/create.sql
  - name: patch_orders
    sql: models/patch.sql
";
        let inputs = super::load_protocol_str(
            update_yaml,
            &[
                (
                    "models/create.sql",
                    "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id, 0 AS flag;\n",
                ),
                (
                    "models/patch.sql",
                    "UPDATE orders SET flag = 1 WHERE id = 1;\n",
                ),
            ],
        )
        .expect("loads through arc");
        assert!(
            inputs.degrade_report().is_empty(),
            "no degrades: {:?}",
            inputs.degrade_report()
        );
        assert!(
            inputs.graph_full.edges.iter().any(|e| {
                e.from == "asset.mutating.orders"
                    && e.to == "asset.mutating.orders"
                    && e.via.as_deref() == Some("patch_orders")
            }),
            "arc reading wires UPDATE change edge into orders: {:?}",
            inputs.graph_full.edges
        );
        assert!(
            inputs.marks.is_empty() && inputs.reading.is_none(),
            "in-memory route stays unmarked"
        );

        let pg_yaml = "\
name: pg_shop
engine: postgres
connections:
  app_db:
    type: postgres
    host: db.example.com
steps:
  - name: recent
    sql: models/recent.sql
    connection: app_db
";
        let pg_inputs = super::load_protocol_str(
            pg_yaml,
            &[(
                "models/recent.sql",
                "SELECT DISTINCT ON (id) id, placed::date FROM orders;\n",
            )],
        )
        .expect("postgres step reads through arc");
        assert!(
            pg_inputs.degrade_report().is_empty(),
            "postgres step has no degrades: {:?}",
            pg_inputs.degrade_report()
        );
        assert!(
            pg_inputs
                .graph_full
                .nodes
                .contains_key("asset.pg_shop.recent"),
            "postgres passthrough step creates its target table: {:?}",
            pg_inputs.graph_full.nodes.keys().collect::<Vec<_>>()
        );
    }

    /// `load_manifest` (via `read_protocol_in_memory`) preserves pre-tagged
    /// `unreadable:` / `absent:` errors and omitted (`None`) entries in
    /// `sources`, restoring manifest-relative model paths rather than leaking
    /// internal `__bf_models/<idx>.sql` staging names.
    #[test]
    fn load_manifest_preserves_in_memory_source_degradation_classes_and_paths() {
        use brightfield_protocol::graph::{degrades, Degradation};

        let yaml = "\
name: faults
engine: duckdb
steps:
  - name: refused
    sql: models/refused.sql
  - name: missing
    sql: models/missing.sql
  - name: omitted
    sql: models/omitted.sql
";
        let manifest = brightfield_protocol::parse_manifest_str(yaml).expect("manifest parses");
        let sources = std::collections::BTreeMap::from([
            (
                "refused".to_string(),
                Err(
                    "unreadable: models/refused.sql: Operation not permitted (os error 1)"
                        .to_string(),
                ),
            ),
            (
                "missing".to_string(),
                Err(
                    "absent: models/missing.sql: No such file or directory (os error 2)"
                        .to_string(),
                ),
            ),
        ]);
        let inputs = super::load_manifest(&manifest, &sources).expect("loads degraded manifest");
        let found = degrades(&inputs.graph_full);
        assert_eq!(
            found.len(),
            3,
            "every failed/omitted step degrades: {found:?}"
        );

        let by_step = |step: &str| {
            found
                .iter()
                .find(|d| d.step.as_deref() == Some(step))
                .unwrap_or_else(|| panic!("missing degrade for {step}: {found:?}"))
        };
        let refused = by_step("refused");
        assert_eq!(refused.class, Degradation::ModelUnreadable);
        assert!(refused.detail.contains("models/refused.sql"), "{refused:?}");
        assert!(!refused.detail.contains("__bf_models"), "{refused:?}");

        let missing = by_step("missing");
        assert_eq!(missing.class, Degradation::ModelAbsent);
        assert!(missing.detail.contains("models/missing.sql"), "{missing:?}");
        assert!(!missing.detail.contains("__bf_models"), "{missing:?}");

        let omitted = by_step("omitted");
        assert_eq!(omitted.class, Degradation::ModelUnavailable);
        assert!(!omitted.detail.contains("__bf_models"), "{omitted:?}");
        let omitted_node = &inputs.graph_full.nodes[&omitted.node];
        assert!(
            omitted_node.label.contains("models/omitted.sql"),
            "chip label keeps manifest path: {}",
            omitted_node.label
        );
    }

    /// Both `load_protocol_offline` and `load_protocol_through_arc` classify a
    /// missing model inside an execute-only (`0111`) directory (where `open`
    /// returns `ENOENT` but `read_dir` returns `PermissionDenied`) as
    /// `Degradation::ModelUnreadable` and surface its path in `refusals()`.
    #[cfg(unix)]
    #[test]
    fn offline_and_arc_routes_classify_unreadable_parent_dir_as_refusal() {
        use std::os::unix::fs::PermissionsExt;

        use brightfield_protocol::graph::{degrades, Degradation};

        let dir = tempfile::tempdir().expect("tempdir");
        let models = dir.path().join("models");
        std::fs::create_dir_all(&models).expect("create models dir");
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "name: hidden_parent\nengine: duckdb\nsteps:\n  - name: step_a\n    sql: models/missing.sql\n",
        )
        .expect("write manifest");

        struct Restore(std::path::PathBuf);
        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }
        std::fs::set_permissions(&models, std::fs::Permissions::from_mode(0o111))
            .expect("chmod 0111");
        let _guard = Restore(models.clone());

        if std::fs::read_dir(&models).is_ok() {
            return;
        }

        let spec = dir.path().join("arcform.yaml");
        let offline = super::load_protocol_offline(spec.to_str().expect("utf-8 path"))
            .expect("offline route opens");
        let through_arc =
            super::load_protocol_through_arc(dir.path(), None).expect("through-arc route opens");

        for (label, inputs) in [("offline", offline), ("through_arc", through_arc)] {
            let found = degrades(&inputs.graph_full);
            assert_eq!(found.len(), 1, "{label}: {found:?}");
            assert_eq!(
                found[0].class,
                Degradation::ModelUnreadable,
                "{label}: execute-only parent dir must classify as ModelUnreadable: {:?}",
                found[0]
            );
            let refusals = inputs.refusals();
            assert_eq!(refusals.len(), 1, "{label}: {refusals:?}");
            assert_eq!(
                refusals[0].path,
                dir.path().join("models/missing.sql"),
                "{label}: {refusals:?}"
            );
        }
    }
}

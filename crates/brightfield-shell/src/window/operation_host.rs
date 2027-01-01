//! The window's side of an operation: starting it, reading it as it is made,
//! keeping it, dropping it, and saying what it needs when it cannot start.
//!
//! **One entry point.** A key in the grid, a palette row, a header's gesture
//! and a menu item each come to [`MeridianApp::start_operation`], which works
//! in order and says the first thing in its way: no arc to record through, no
//! description from arc yet, a need the window does not meet
//! ([`availability`]), or the operation's own refusal to begin. The sentence
//! goes on the status band and stays until the next key or pointer press.
//!
//! **An operation that asks in the foot row** (`filter-rows`, `sort-rows`)
//! opens its field there, as its key did before. Any other becomes the
//! operation being made ([`Making`], on the document): its draft is read at
//! each edit ([`DraftReads`]), the grid shows the answer's page under the
//! preview label, and the Editor shows arc's model for it.
//!
//! **While an operation is being made**, Enter keeps it and Esc drops it. An
//! operation that asks for no value ([`Keeps::AtOnce`]) is kept on its first answer.
//! Keeping needs each value arc requires and an answer for the draft as it
//! stands; otherwise the status band says what is missing, or arc's or
//! DuckDB's reason, and the draft stays open. A kept draft is an unsaved step
//! ([`MeridianApp::keep_draft`]), and no file is written before a Save. A Save
//! pressed while a draft is open keeps it first when Enter would, and
//! otherwise saves the rest and leaves the draft open, saying why.
//!
//! **A column is spelled for the value it goes into**: bare for a value arc
//! takes as a name, and as SQL spells it for a value arc takes as SQL
//! ([`MeridianApp::quoted_columns`]).

use std::collections::{BTreeMap, BTreeSet};

use brightfield_workbench::{HideAffordance, StatusEntry, StatusSide, Tone};

use super::{AssetId, CanvasHolds, MeridianApp, NodeView};
use crate::app::Making;
use crate::grid_foot::FootField;
use crate::operation::{DescriptionState, Descriptions, OperationDescription};
use crate::operation_ui::header::HeaderHit;
use brightfield_keys::{Availability, Condition, Need};

use crate::operation_ui::open::{availability, InFront, OperationContext};
use crate::operation_ui::reads::DraftReads;
use crate::operation_ui::{self, BegunWith, Draft, HeaderPart, Keeps, OperationUi, Start};
use crate::spine_pick::{CandidateSource, ColumnReads, SpinePick};
use brightfield_workbench::PaneKey;

/// A filter or sort asked on an unrun recorded step's preview, waiting for the
/// Protocol run it started to land so the field opens on the run's real table.
pub(super) struct PendingFootAsk {
    /// The Protocol folder being run.
    pub(super) dir: std::path::PathBuf,
    /// The step table node the analyst asked to filter or sort.
    pub(super) node: AssetId,
    /// Which foot field was asked (`where` or `order by`).
    pub(super) field: FootField,
    /// The column the cursor or header was on, when started from one.
    pub(super) column: Option<String>,
    /// The row the cursor was on, when started from a cell.
    pub(super) row: Option<u64>,
    /// Set once the run of `dir` has finished and succeeded.
    pub(super) ready: bool,
}

/// The stable id of the status band's line for an operation: the handle a
/// test reads the line by.
pub const OPERATION_STATUS_ID: &str = "operation";

/// What an operation that removes duplicate rows says of a table that has no such rows.
pub const NO_DUPLICATE_ROWS: &str = "The table has no duplicate rows, so no step was kept.";

/// What the status band says when Enter asks to keep a draft whose read is still
/// out: the draft is kept once the read answers.
pub const KEEPING_ONCE_READ: &str = "Keeping the step once it is read.";

/// What the status band says once an operation that asks nothing has kept its
/// step `name`: what it did, and the key that takes it back. Hiding a column
/// says which column it hid; any other says the step it kept.
fn kept_at_once_words(draft: &Draft, name: &str) -> String {
    let done = match (draft.long_name, draft.value("column")) {
        ("hide-column", Some(column)) => format!("Hid {column}"),
        _ => format!("Kept {name}"),
    };
    let back = brightfield_keys::registry()
        .iter()
        .find(|entry| entry.longname == "remove-step")
        .and_then(|entry| entry.primary_key())
        .map_or_else(
            || "Remove step".to_string(),
            |key| format!("{key} in the sidebar"),
        );
    format!("{done} \u{b7} {back} takes it back")
}

/// A value's key as a `'static` name, which a [`Draft`] holds its keys as. A
/// draft begun from a kept step's request takes its keys from arc's
/// description, which is read at run time, so each distinct key is kept for
/// the life of the process: a few dozen short names at most.
fn static_key(key: &str) -> &'static str {
    static KEYS: std::sync::Mutex<BTreeSet<&'static str>> = std::sync::Mutex::new(BTreeSet::new());
    let mut keys = KEYS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(held) = keys.get(key) {
        return held;
    }
    let leaked: &'static str = Box::leak(key.to_string().into_boxed_str());
    keys.insert(leaked);
    leaked
}

/// The value an operation that writes a file takes its destination as: the one arc marks
/// as an output, which is `path` where arc marks none.
pub(super) fn destination_key(description: &OperationDescription) -> &'static str {
    description
        .parameters
        .iter()
        .find(|p| p.shape == crate::operation::ValueShape::OutputPath)
        .map_or("path", |p| static_key(&p.key))
}

/// The draft that corrects a kept step of `spec`'s, begun from what it asked arc to record.
pub(super) fn correcting(
    spec: &'static OperationUi,
    request: &crate::operation::StepRequest,
) -> Draft {
    Draft {
        long_name: spec.long_name,
        on: request.on.clone(),
        reads: request.reads.clone(),
        values: request
            .args
            .iter()
            .map(|(key, value)| (static_key(key), value.clone()))
            .collect(),
        focus: spec.field.as_ref().and_then(|f| f.keys.last().copied()),
        form_mode: None,
    }
}

/// How long a grid copy that was not current when a preview asked for it is
/// left before it is written again: long enough that a Protocol being run,
/// whose database changes as it runs, is not copied on each frame.
const COPY_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

/// What an operation that reads a second table of a model says while a run
/// this window started is writing the model's database.
pub const PICK_AFTER_THE_RUN: &str =
    "The Protocol is being run: pick a table once the run has ended.";

/// What a spine pick is choosing a table for: either a SQL catalogue operation
/// or a `Spine`-scoped packaged operator slot.
enum PickingTarget {
    Operation {
        spec: &'static OperationUi,
        start: Start,
    },
    Operator {
        slot: &'static crate::operator_ui::OperatorUi,
    },
}

impl PickingTarget {
    fn title(&self) -> String {
        match self {
            Self::Operation { spec, .. } => operation_ui::title(spec.long_name),
            Self::Operator { slot } => crate::operator_ui::title(slot.op_name),
        }
    }

    fn operation_spec(&self) -> Option<&'static OperationUi> {
        match self {
            Self::Operation { spec, .. } => Some(spec),
            Self::Operator { .. } => None,
        }
    }
}

/// **The spine's ask for an operation's table, while it is open**: the
/// operation waiting on it, the pick itself, and how the window stood before
/// the rail took the keys, so backing out puts it back.
pub(super) struct Picking {
    /// The operation or operator the table is picked for.
    target: PickingTarget,
    /// The column it started on.
    column: Option<String>,
    /// The pick.
    pick: SpinePick,
    /// The reads of the candidates' columns.
    columns: ColumnReads,
    /// The pane that held the keys before the rail took them.
    focus_before: Option<PaneKey>,
    /// The navigator spine's width before the pick opened it to List.
    width_before: crate::spine::SpineWidth,
    /// What the canvas held when the pick opened: the grid it is made over.
    began_over: CanvasHolds,
}

/// A table the spine handed an operation, with its columns.
pub(super) type Taken = (String, Vec<String>);

/// What an operation that matches columns by name says when no other table
/// shares a column's name with the table in front.
fn no_matching_table(spec: &OperationUi) -> String {
    operation_ui::open::sentence(spec, Need::Condition(Condition::AnotherTableSharingAColumn))
}

/// What the pick says when the table under its cursor, dimmed, is added or
/// taken by an operation that matches columns by name.
fn shares_no_column(spec: &OperationUi, table: &str, in_front: &str) -> String {
    format!(
        "{table} shares no column with {in_front}: {} matches columns by name.",
        operation_ui::title(spec.long_name)
    )
}

/// The spine pick's `(keystroke token, longname)` pairs: every binding the
/// registry declares in its SpinePick context, the arrow twins included.
fn spine_pick_bindings() -> Vec<(&'static str, &'static str)> {
    brightfield_keys::registry()
        .iter()
        .flat_map(|verb| {
            verb.binding_specs
                .iter()
                .filter(|spec| spec.context == brightfield_keys::BindingContext::SpinePick)
                .map(move |spec| (spec.keystrokes, verb.longname))
        })
        .collect()
}

/// Consume the press of the key a SpinePick binding's token names, if it is
/// down this frame. The five tokens are spelled here, since the pick is the
/// one caller that takes `enter`, `escape` and `space` together.
fn consume_pick_token(ctx: &egui::Context, token: &str) -> bool {
    use egui::{Key, Modifiers};
    let key = match token {
        "j" => Key::J,
        "k" => Key::K,
        "down" => Key::ArrowDown,
        "up" => Key::ArrowUp,
        "space" => Key::Space,
        "enter" => Key::Enter,
        "escape" => Key::Escape,
        _ => return false,
    };
    ctx.input_mut(|i| {
        let pressed = i.consume_key(Modifiers::NONE, key);
        if pressed {
            // The text the key made goes with it, so `j` typed over the pick
            // reaches no field and no other handler.
            i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
        }
        pressed
    })
}

/// The keys the registry binds to `longname` while the spine picks, as the
/// status band names them: `j`, or `j/down` for a verb with a twin.
fn pick_keys_of(longname: &str) -> String {
    spine_pick_bindings()
        .into_iter()
        .filter(|(_, name)| *name == longname)
        .map(|(token, _)| token)
        .collect::<Vec<_>>()
        .join("/")
}

/// One-shot background read sampling up to [`crate::by_example::MAX_SAMPLE_ROWS`]
/// rows of an unrun step table when its non-typed grid preview was displaced,
/// keeping DuckDB off the UI thread.
struct ByExampleSampleRead {
    rx: std::sync::mpsc::Receiver<Result<crate::by_example::ByExampleSample, String>>,
    stop: std::sync::Arc<brightfield_engine::PreviewStop>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ByExampleSampleRead {
    fn drop(&mut self) {
        self.stop.stop();
        crate::data_grid::join_preview_workers(self.worker.take());
    }
}

impl ByExampleSampleRead {
    fn start(
        source: crate::typed_sql::TypedSource,
        table: String,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(brightfield_engine::PreviewStop::default());
        let worker_stop = std::sync::Arc::clone(&stop);
        let worker = std::thread::Builder::new()
            .name("by-example-sample".into())
            .stack_size(super::WORKER_STACK_BYTES)
            .spawn(move || {
                let chain = source.chain_reading(std::slice::from_ref(&table));
                let (root, chain) = source.read_over(chain);
                let bounds = brightfield_engine::PreviewBounds::new(&worker_stop);
                let required = source.extensions_for_chain(&chain, &[], None);
                let ensure_ctx = source.ensure_context();
                let sample = match crate::extensions_ensure::run_with_extension_ensure(
                    &source.extensions.coordinator,
                    &ensure_ctx,
                    &required,
                    &worker_stop,
                    &mut |_| {},
                    |preview_exts| {
                        brightfield_engine::preview_first_page_traced(
                            &source.data,
                            source.reader,
                            &root,
                            &chain,
                            (&source.root_table, source.load_steps()),
                            crate::by_example::MAX_SAMPLE_ROWS as u64,
                            bounds,
                            preview_exts,
                        )
                    },
                ) {
                    Ok((batches, sources)) => {
                        let shown = source.shown_by(&sources, &batches);
                        let page = crate::data_grid::page_of(&batches, &shown);
                        Ok(crate::app::ChartDoc::sample_from_grid_page(
                            &page,
                            crate::by_example::MAX_SAMPLE_ROWS,
                        ))
                    }
                    Err(err) => Err(err.to_string()),
                };
                let _ = tx.send(sample);
                wake();
            })
            .ok();
        Self { rx, stop, worker }
    }

    fn stop(&self) {
        self.stop.stop();
    }

    fn poll(&self) -> Option<Result<crate::by_example::ByExampleSample, String>> {
        match self.rx.try_recv() {
            Ok(sample) => Some(sample),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("The sample preview stopped unexpectedly.".to_string()))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        }
    }
}

/// Outcome of ensuring the model table grid copies a step reads are current.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ModelCopiesStatus {
    /// Needed model table copies are current and ready to read.
    Ready,
    /// Refresh is deferred until an in-flight run finishes or a copy retry
    /// cooldown after a previous successful copy elapses.
    Waiting,
    /// Refreshing a model table's grid copy failed with this error.
    Failed(String),
}

/// What the window holds of an operation being made, beside the draft on the
/// document: its reads, and what of them the grid has been handed.
pub(super) struct OperationHost {
    /// The reads of the draft being made.
    reads: Option<DraftReads>,
    /// The sentence on the status band, and whether a press has been seen
    /// since it was said.
    said: Option<String>,
    /// Whether the sentence was said on this frame, so the press that caused
    /// it does not clear it.
    said_now: bool,
    /// What the grid was last handed: the answer's name, whether it was faded,
    /// and how many answers the reads had taken.
    in_grid: Option<(String, bool, u64)>,
    /// How many times the reads' answers have changed.
    answers: u64,
    /// What the canvas held when the draft began: the grid it is made over.
    began_over: Option<CanvasHolds>,
    /// Open chart draft canvas that `begin_making` temporarily switched to Grid
    /// when starting a non-split operation form, restored if the form is
    /// abandoned before moving elsewhere.
    draft_before_grid_switch: Option<CanvasHolds>,
    /// The spine's ask for the operation's table, while one is open.
    picking: Option<Picking>,
    /// When each grid copy of a model's table was last written, or tried, for
    /// a step's preview, alongside any error from that try: a preview is asked
    /// for on each frame, and a copy that cannot be written waits
    /// [`COPY_AGAIN_AFTER`] before it is tried again.
    copies_tried:
        std::cell::RefCell<BTreeMap<std::path::PathBuf, (std::time::Instant, Option<String>)>>,
    /// When a copy that is not current may next be tried: the frame after asks
    /// to be drawn again then, since a window nobody touches draws no frame.
    copy_due: std::cell::Cell<Option<std::time::Instant>>,
    /// Live SQL preview evaluator for the open check form.
    check_reads: Option<crate::check_form::CheckReads>,
    /// Last check preview pushed to the grid: `(step_name, faded, answer_seq)`.
    check_in_grid: Option<(String, bool, u64)>,
    /// How many times the check preview answers have changed.
    check_answers: u64,
    /// What the canvas held when the check form opened: dropping it if the grid leaves.
    check_began_over: Option<CanvasHolds>,
    /// Live `derive-column` preview evaluator for the open derive-by-example form.
    by_example_reads: Option<DraftReads>,
    /// Optional one-shot background sampler for an unrun step table whose
    /// non-typed preview was displaced before `derive-by-example` opened.
    by_example_sample: Option<ByExampleSampleRead>,
    /// Last derive-by-example preview pushed to the grid: `(step_name, faded, answer_seq)`.
    by_example_in_grid: Option<(String, bool, u64)>,
    /// How many times the derive-by-example preview answers have changed.
    by_example_answers: u64,
    /// What the canvas held when the derive-by-example form opened.
    by_example_began_over: Option<CanvasHolds>,
    /// Input table schema remembered when a kept step is recorded from a draft,
    /// keyed by lowercase kept step name -> `(on_table, columns, facts)`, so
    /// reopening a kept step over an unprofiled table offers its input table's
    /// columns and storage types instead of its result schema. Cleared on
    /// document swaps, pruned on Save/removal, and invalidated when its
    /// `on_table` is replaced in place.
    kept_input_schemas: BTreeMap<String, (String, Vec<String>, Vec<crate::one_step::ColumnFacts>)>,
    /// Output table schema remembered from a kept step's answered preview page,
    /// keyed by lowercase kept step name -> `(columns, facts)`, updated on
    /// every in-place replacement so downstream corrections see updated
    /// upstream columns.
    kept_output_schemas: BTreeMap<String, (Vec<String>, Vec<crate::one_step::ColumnFacts>)>,
    /// Upstream tables currently loaded in [`Self::reads`] for the open draft,
    /// so switching or toggling an optional table role (such as `patch-rows`'s
    /// existing table mode, `group-matches`'s optional `nodes` table, or
    /// `find-similar`'s optional `other` table) reopens
    /// the warm connection over the updated tables.
    reads_tables: Vec<String>,
    /// Armed `PatchState::revision` after Cmd+Enter / Keep edits committed a
    /// pending `patch-rows` cell edit and asked the worker to refresh; completes
    /// `keep_making` once the read answers at that same revision, and disarms if
    /// another edit changes `revision` in the meantime.
    pub(super) pending_patch_keep: Option<u64>,
    /// The draft as it stood when Enter asked to keep it while its read was still
    /// out: the draft is kept once that read answers, and the ask lapses if the
    /// draft is edited, dropped or refused first.
    pub(super) pending_keep: Option<operation_ui::Draft>,
    /// Whether `save_everything` (Cmd+S) armed `pending_keep` and should finish
    /// saving the Protocol once the deferred keep is made or refused.
    pub(super) pending_keep_save: bool,
    /// Whether `save_everything` (Cmd+S) triggered `pending_patch_keep` and
    /// should finish saving the Protocol once the deferred keep succeeds.
    pub(super) pending_patch_save: bool,
    /// Whether the latest `DraftReads` request carried `patch-rows`'s
    /// full-table key-uniqueness guard in `PatchMode::Grid`.
    patch_guard_sent: bool,
    /// Ordered `RowEdit::insert_id` values included in the latest `Grid`-mode
    /// `DraftReads` request, paired with `ans.rows` when that request answers.
    patch_sent_insert_ids: Vec<u64>,
    /// Whether `join-tables` is waiting on its initial overlap-ranked default
    /// key proposal from `DraftReads` before sending the first draft to `arc`.
    pending_join_key_proposal: bool,
    /// Operator slot waiting for its `arc operation describe` worker answer
    /// before opening the operator form (with any spine-picked tables or
    /// remote destination).
    pending_operator_start: Option<PendingOperatorStart>,
    /// Saved operator step waiting for its operator's `arc operation describe`
    /// worker answer before **Edit step** opens its form.
    pending_operator_edit: Option<(String, String)>,
    /// Slots a test adds to the built ones, for an operation the window has no form
    /// for yet ([`MeridianApp::with_operation_slot`]).
    pub(super) extra_slots: Vec<&'static OperationUi>,
}

/// An operator slot waiting for its `arc operation describe` worker answer
/// before opening the operator form.
#[derive(Clone)]
struct PendingOperatorStart {
    slot: &'static crate::operator_ui::OperatorUi,
    taken: Option<Vec<Taken>>,
    destination: Option<crate::destination_picker::ChosenDestination>,
}

impl OperationHost {
    pub(super) const fn new() -> Self {
        Self {
            reads: None,
            said: None,
            said_now: false,
            in_grid: None,
            answers: 0,
            began_over: None,
            draft_before_grid_switch: None,
            picking: None,
            copies_tried: std::cell::RefCell::new(BTreeMap::new()),
            copy_due: std::cell::Cell::new(None),
            check_reads: None,
            check_in_grid: None,
            check_answers: 0,
            check_began_over: None,
            by_example_reads: None,
            by_example_sample: None,
            by_example_in_grid: None,
            by_example_answers: 0,
            by_example_began_over: None,
            kept_input_schemas: BTreeMap::new(),
            kept_output_schemas: BTreeMap::new(),
            reads_tables: Vec::new(),
            pending_patch_keep: None,
            pending_keep: None,
            pending_keep_save: false,
            pending_patch_save: false,
            patch_guard_sent: false,
            patch_sent_insert_ids: Vec::new(),
            pending_join_key_proposal: false,
            pending_operator_start: None,
            pending_operator_edit: None,
            extra_slots: Vec::new(),
        }
    }

    /// Clear cached kept-step input and output schemas on document swaps.
    pub(super) fn clear_kept_schemas(&mut self) {
        self.kept_input_schemas.clear();
        self.kept_output_schemas.clear();
    }

    /// Prune cached kept-step schemas to steps still kept in `live_steps`.
    pub(super) fn prune_kept_schemas(&mut self, live_steps: &[crate::typed_sql::TypedStep]) {
        let live: BTreeSet<String> = live_steps.iter().map(|s| s.name.to_lowercase()).collect();
        self.kept_input_schemas
            .retain(|name, _| live.contains(name));
        self.kept_output_schemas
            .retain(|name, _| live.contains(name));
    }

    /// Invalidate cached output and downstream input schemas when a kept step
    /// `changed_step` is replaced in place, walking transitive downstream
    /// dependencies through `live_steps`'s `reads` and `operation.on`.
    pub(super) fn invalidate_kept_schemas_for(
        &mut self,
        changed_step: &str,
        live_steps: &[crate::typed_sql::TypedStep],
    ) {
        let mut affected: BTreeSet<String> = BTreeSet::new();
        affected.insert(changed_step.to_lowercase());
        loop {
            let mut grew = false;
            for step in live_steps {
                let step_lower = step.name.to_lowercase();
                if affected.contains(&step_lower) {
                    continue;
                }
                let reads_affected = step
                    .reads
                    .iter()
                    .any(|r| affected.contains(&r.to_lowercase()))
                    || step
                        .operation
                        .as_ref()
                        .and_then(|req| req.on.as_deref())
                        .is_some_and(|on| affected.contains(&on.to_lowercase()));
                if reads_affected {
                    affected.insert(step_lower);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        self.kept_output_schemas
            .retain(|name, _| !affected.contains(name));
        self.kept_input_schemas.retain(|name, (on_table, _, _)| {
            !affected.contains(name) && !affected.contains(&on_table.to_lowercase())
        });
    }

    /// Record the output columns and storage-only facts of kept step `name`
    /// from its answered preview `page`.
    pub(super) fn record_kept_output_schema(
        &mut self,
        name: &str,
        page: &crate::data_grid::GridPage,
    ) {
        if page.columns.is_empty() {
            return;
        }
        let cols: Vec<String> = page.columns.iter().map(|c| c.name.clone()).collect();
        let facts: Vec<crate::one_step::ColumnFacts> = page
            .columns
            .iter()
            .filter_map(|col| {
                let storage = col.storage.as_deref()?.trim();
                if storage.is_empty() {
                    return None;
                }
                Some(crate::one_step::ColumnFacts {
                    column: col.name.clone(),
                    label: None,
                    leaf: storage.to_string(),
                    storage: storage.to_string(),
                    tile: None,
                    because: String::new(),
                    paired: None,
                    coordinate: false,
                    rows: 0,
                    nulls: 0,
                    invalid: 0,
                    min: None,
                    max: None,
                    moments: None,
                    distinct: 0,
                    distinct_approximate: false,
                    top_values: Vec::new(),
                    temporal: None,
                    title: None,
                    icon: None,
                    representation: crate::representation::Representation::default(),
                    struct_path: Vec::new(),
                })
            })
            .collect();
        self.kept_output_schemas
            .insert(name.to_lowercase(), (cols, facts));
    }

    /// Whether the spine is picking a table for the operation, which holds the keys while it is.
    pub(super) const fn is_picking(&self) -> bool {
        self.picking.is_some()
    }

    /// Take [`KEEPING_ONCE_READ`] off the status band once the keep it promised
    /// is made, refused or withdrawn, so it neither lingers nor hides a refusal.
    fn unsay_keeping(&mut self) {
        if self.said.as_deref() == Some(KEEPING_ONCE_READ) {
            self.said = None;
            self.said_now = false;
        }
    }

    /// Clear `patch-rows` and pending join-key proposal host state without touching the open making.
    pub(super) fn clear_patch_state(&mut self) {
        self.reads_tables.clear();
        self.pending_patch_keep = None;
        if self.pending_keep.take().is_some() {
            self.unsay_keeping();
        }
        self.pending_keep_save = false;
        self.pending_patch_save = false;
        self.patch_guard_sent = false;
        self.patch_sent_insert_ids.clear();
        self.pending_join_key_proposal = false;
    }

    /// Clear check-form preview state and stop its worker without blocking.
    pub(super) fn clear_check_state(&mut self) {
        if let Some(reads) = &mut self.check_reads {
            reads.stop();
        }
        self.check_reads = None;
        self.check_in_grid = None;
        self.check_began_over = None;
    }

    /// Clear derive-by-example preview state and stop its workers without blocking.
    pub(super) fn clear_by_example_state(&mut self) {
        if let Some(reads) = &mut self.by_example_reads {
            reads.stop();
        }
        if let Some(sample) = &self.by_example_sample {
            sample.stop();
        }
        self.by_example_reads = None;
        self.by_example_sample = None;
        self.by_example_in_grid = None;
        self.by_example_began_over = None;
    }

    /// Take back what the status band says of an operation.
    pub(super) fn clear_said(&mut self) {
        self.said = None;
    }

    /// Clear any deferred operator-form start state.
    pub(super) fn clear_operator_state(&mut self) {
        self.pending_operator_start = None;
        self.pending_operator_edit = None;
    }

    /// Signal every preview worker under this host to stop without waiting, so
    /// teardown unblocks siblings waiting behind the shared preview gate.
    pub(super) fn stop_preview_workers(&mut self) {
        if let Some(reads) = &mut self.reads {
            reads.stop();
        }
        if let Some(picking) = &mut self.picking {
            picking.columns.stop();
        }
        if let Some(check) = &mut self.check_reads {
            check.stop();
        }
        if let Some(by_example) = &mut self.by_example_reads {
            by_example.stop();
        }
        if let Some(sample) = &self.by_example_sample {
            sample.stop();
        }
    }
}

impl MeridianApp {
    /// What the window holds now, as far as starting an operation asks.
    pub(crate) fn operation_context(&self) -> OperationContext {
        let model = &self.protocol.doc.model;
        let doc = &self.charts.doc;
        let source = model.source();
        // The table the grid lists: the Protocol's own, or, in a window with no Protocol of
        // its own, the one the session read.
        let root = source
            .map(|s| s.name.clone())
            .or_else(|| doc.operation_table().map(str::to_string));
        let preview = doc.grid_preview();
        // The table whose grid is in front: a step's, when the canvas holds
        // its grid, and otherwise the loaded table's.
        let step_in_front = match self.canvas_holds() {
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } => model
                .label_of(node)
                .filter(|label| {
                    root.as_deref().map(str::to_lowercase) != Some(label.to_lowercase())
                })
                .map(str::to_string),
            _ => None,
        };
        let step_held = match self.canvas_holds() {
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } => model.table() == Some(node) && doc.live_dashboard().is_some(),
            _ => false,
        };
        let loaded = (step_in_front.is_none() || step_held) && preview.is_none_or(|p| p.is_typed());
        let step = step_in_front.as_ref().and_then(|label| {
            crate::generated::find_step_for_label(
                &model.generated()?.steps,
                &label.to_lowercase(),
                |s| model.is_typed(&s.name),
            )
        });
        let table = match &step_in_front {
            Some(label) => step.map_or_else(
                || label.clone(),
                |s| crate::generated::step_display_table(s).unwrap_or_default(),
            ),
            None => root.clone().unwrap_or_default(),
        };
        // Its grid shows the rows it writes, which no table holds, so there is
        // nothing for an operation to be on.
        let writes_file = step.is_some_and(crate::generated::writes_file);
        // Nor does a table hold the rows a step lost.
        let lost = preview.filter(|p| p.lost_line().is_some());
        let of_no_table = writes_file || lost.is_some();
        let columns: Vec<String> = if loaded {
            doc.grid_foot().columns.clone()
        } else {
            preview
                .and_then(|p| p.page())
                .map(|page| page.columns.iter().map(|c| c.name.clone()).collect())
                .unwrap_or_default()
        };
        let rows = doc.grid_drawn().is_some();
        let cursor_column = doc.grid_cursor.and_then(|at| columns.get(at.col)).cloned();
        let runnable_step = !loaded
            && self.runner.is_some()
            && source.is_some()
            && self.restricted.is_none()
            && self.held_untrusted().is_none()
            && preview.is_some_and(|p| !p.is_typed() && p.recorded());
        let in_front =
            ((!table.is_empty() || !columns.is_empty()) && !of_no_table && !self.graph_on_canvas())
                .then(|| InFront {
                    table: table.clone(),
                    loaded,
                    runnable_step,
                    rows,
                    cell: rows && cursor_column.is_some(),
                    view_unrecorded: loaded && doc.grid_view_unrecorded(),
                    facts: if loaded {
                        model
                            .columns()
                            .iter()
                            .filter(|c| !c.is_struct_field())
                            .cloned()
                            .collect()
                    } else {
                        Vec::new()
                    },
                    cursor_column,
                    step_offer: preview
                        .filter(|p| !p.is_typed())
                        .map(crate::data_grid::GridPreview::offer),
                    where_held: doc.grid_condition_held().map(str::to_owned),
                    columns,
                });
        let mut tables: Vec<(String, Option<Vec<String>>)> = Vec::new();
        if let Some(source) = source {
            tables.push((
                source.name.clone(),
                Some(
                    source
                        .columns
                        .iter()
                        .filter(|c| !c.is_struct_field())
                        .map(|c| c.column.clone())
                        .collect(),
                ),
            ));
        }
        for step in model.generated().into_iter().flat_map(|g| &g.steps) {
            if let Some(table) = crate::generated::step_produced_table(step) {
                if !tables.iter().any(|(t, _)| t.eq_ignore_ascii_case(&table)) {
                    let known_cols = match &step.effect {
                        crate::generated::StepEffect::Generated(op)
                            if op == "train-text-classifier" =>
                        {
                            Some(
                                crate::operation_ui::classify_text::CLASSIFIER_MODEL_COLUMNS
                                    .iter()
                                    .map(|c| (*c).to_string())
                                    .collect(),
                            )
                        }
                        _ => None,
                    };
                    tables.push((table, known_cols));
                }
            }
        }
        // While the grid holds a table of a model, the Protocol's tables are the model's:
        // the ones the rail lists there, and so the ones the spine can offer an operation
        // that reads a second. A step kept on the grid's table has no row on that rail.
        let of_model = self.model_tables_beside_the_grid();
        if !of_model.is_empty() {
            tables = of_model
                .into_iter()
                .map(|table| {
                    let columns = tables
                        .iter()
                        .find(|(held, _)| held.eq_ignore_ascii_case(&table))
                        .and_then(|(_, columns)| columns.clone());
                    (table, columns)
                })
                .collect();
        }
        OperationContext {
            runner: self.runner.is_some(),
            protocol: source.map(|s| s.dir.clone()),
            takes_sources: self.protocol_taking_sources().is_some(),
            in_front,
            lost_rows: lost.is_some() && rows && !self.graph_on_canvas(),
            no_table: if self.graph_on_canvas() {
                None
            } else if let Some(lost) = lost {
                Some(lost.offer())
            } else {
                step.filter(|_| writes_file)
                    .map(|s| crate::generated::no_table_to(&s.name, "work on"))
            },
            tables,
        }
    }

    /// The window's situation with what `cx` holds for an operation started on
    /// `column`, from a context already gathered.
    fn situation_of(
        &self,
        cx: &OperationContext,
        column: Option<&str>,
    ) -> brightfield_keys::Situation {
        let mut situation = self.window_situation();
        crate::operation_ui::open::hold(&mut situation, cx, column);
        situation
    }

    /// Each column of the table in front as SQL spells it: bare when it is a
    /// plain name DuckDB does not read as a word, and quoted otherwise. A
    /// column this cannot ask the session about is quoted, which costs looks
    /// and reads the right column.
    pub(super) fn quoted_columns(&mut self, columns: &[String]) -> BTreeMap<String, String> {
        let mut spelled = BTreeMap::new();
        if let Some(coordinator) = self.charts.doc.live_coordinator() {
            let session = coordinator.session();
            for column in columns {
                spelled.insert(
                    column.clone(),
                    crate::grid_foot::column_sql(session, column),
                );
            }
        }
        spelled
    }

    /// arc's description of `long_name`, once it has come: `Err` with the
    /// sentence to say while it has not, or when arc gave no description.
    pub(super) fn description_of(
        &mut self,
        long_name: &str,
    ) -> Result<OperationDescription, String> {
        let Some(runner) = self.runner.clone() else {
            return Err(format!(
                "{} records through arc, and this window was started without it.",
                operation_ui::title(long_name)
            ));
        };
        let descriptions = self.descriptions.get_or_insert_with(Descriptions::default);
        match descriptions.get(&runner, long_name) {
            DescriptionState::Ready(description) => Ok(description.clone()),
            DescriptionState::Pending => {
                Err(format!("Reading arc's description of {long_name}\u{2026}"))
            }
            DescriptionState::Failed(why) => Err(format!("No description of {long_name}: {why}")),
        }
    }

    /// Put `sentence` on the status band until the next key or pointer press.
    pub(super) fn say_operation(&mut self, ctx: &egui::Context, sentence: String) {
        self.operation.said = Some(sentence);
        self.operation.said_now = true;
        ctx.request_repaint();
    }

    /// What the status band says of an operation that could not start, could
    /// not be kept, or kept no step.
    #[must_use]
    pub fn operation_said(&self) -> Option<&str> {
        self.operation.said.as_deref()
    }

    /// arc's or DuckDB's refusal of the draft being made as it stands, which
    /// the status band says while no sentence leads it.
    #[must_use]
    pub fn operation_refusal(&self) -> Option<&str> {
        self.charts.doc.making()?;
        self.operation.reads.as_ref()?.refusal()
    }

    /// The operation being made, while one is.
    #[must_use]
    pub fn making(&self) -> Option<&Making> {
        self.charts.doc.making()
    }

    /// The reads of the operation being made, while one is.
    #[doc(hidden)]
    #[must_use]
    pub fn draft_reads(&self) -> Option<&DraftReads> {
        self.operation.reads.as_ref()
    }

    /// Start the operation the registry verb `verb` names, from the grid's
    /// cursor: what a key, a palette row and a menu item come to. Whether it
    /// started; when it did not, [`Self::operation_said`] says why.
    pub(crate) fn start_operation_verb(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        let Some(spec) = operation_ui::by_verb(verb) else {
            return false;
        };
        let start = spec.starts.first().copied().unwrap_or(Start::Cell);
        self.start_operation(ctx, spec, start, None)
    }

    /// [`Self::start_operation`] for a spec a test holds, on `column`.
    #[doc(hidden)]
    pub fn start_operation_spec(
        &mut self,
        ctx: &egui::Context,
        spec: &'static OperationUi,
        start: Start,
        column: Option<&str>,
    ) -> bool {
        self.start_operation(ctx, spec, start, column.map(str::to_string))
    }

    /// **Start `spec` from `start`**, on `column` when it is started on one and
    /// on the cursor's column otherwise. Whether it started.
    ///
    /// An operation that asks in the foot row opens its field there once the
    /// window meets its needs. For any other, in order, saying the first that
    /// fails: the window meets the operation's needs; the window has arc; arc's
    /// description of the operation has come; the operation begins its draft.
    /// It then becomes the operation being made, with its first edit sent to
    /// be read.
    ///
    /// An operation that starts from the spine opens the spine's pick in place
    /// of its draft, and answers `true`: the draft begins once a table is taken
    /// ([`Self::take_pick`]).
    pub(crate) fn start_operation(
        &mut self,
        ctx: &egui::Context,
        spec: &'static OperationUi,
        start: Start,
        column: Option<String>,
    ) -> bool {
        self.start_operation_taking(ctx, spec, start, column, None, None)
    }

    /// [`Self::start_operation`], with the tables the spine took for it once
    /// it has, and where it writes once the Destination modal has answered:
    /// `None` for a start that has not asked them.
    pub(super) fn start_operation_taking(
        &mut self,
        ctx: &egui::Context,
        spec: &'static OperationUi,
        start: Start,
        column: Option<String>,
        taken: Option<Vec<Taken>>,
        destination: Option<crate::destination_picker::ChosenDestination>,
    ) -> bool {
        // A file is brought in through the sources browser, which begins no draft, so one
        // being made is left as it is. Over a Protocol that takes no sources, the browser's
        // own banner says why it stays closed.
        if start == Start::SourcesBrowser {
            self.open_sources_browser(ctx);
            return matches!(self.overlay, Some(super::Overlay::SourcesBrowser(_)));
        }
        if self.refuse_if_join_subgrid_readonly(ctx, "shape rows") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the operation acts on the full joined table.",
            );
        }
        // One operation, check, derive-by-example, or operator form is made at a time;
        // starting another drops the first and any open spine pick.
        self.close_open_forms(ctx);
        // A field of the foot row writes its own text and a Save records it, so it opens
        // with no description from arc, and in a window with no arc to ask: the operation
        // panel beside it says what arc gave, or that it gave no description.
        if let Start::FootField(field) = start {
            let on_step_preview = self
                .charts
                .doc
                .grid_preview()
                .is_some_and(|preview| !preview.is_typed());
            // Started on a column, as the inspector's Column section starts one, the field
            // reads that column's cell in the cursor's row rather than the cursor's column,
            // and opens on no other column when the grid does not show this one.
            if !on_step_preview {
                if let Some(column) = &column {
                    let shown = self
                        .charts
                        .doc
                        .grid_foot()
                        .columns
                        .iter()
                        .any(|c| c == column);
                    if !shown
                        || (self.charts.doc.grid_cursor.is_some()
                            && !self.charts.doc.put_grid_cursor_on_column(column))
                    {
                        let words = operation_ui::title(spec.long_name);
                        self.say_operation(ctx, operation_ui::header::not_shown(&words, column));
                        return false;
                    }
                }
            }
            let cx = self.operation_context();
            if let Availability::Missing(why) =
                availability(spec, &self.situation_of(&cx, column.as_deref()))
            {
                // Over a step's preview the foot row has its own line for the offer, which
                // the ask below raises; said here too it would stand on the band twice.
                let the_previews = cx
                    .in_front
                    .as_ref()
                    .and_then(|front| front.step_offer.as_deref())
                    == Some(why.as_str());
                if !the_previews {
                    self.say_operation(ctx, why);
                    return false;
                }
            }
            // Filtering or sorting an unrun recorded step starts a run of the
            // Protocol first, so the field opens on the run's real table and
            // never on a preview.
            if on_step_preview
                && cx
                    .in_front
                    .as_ref()
                    .is_some_and(|front| front.runnable_step)
            {
                let target_column = column.or_else(|| {
                    cx.in_front
                        .as_ref()
                        .and_then(|front| front.cursor_column.clone())
                });
                let row = self.charts.doc.grid_cursor.map(|at| at.row);
                return self.start_run_for_foot_field(ctx, field, target_column, row);
            }
            let asked = self.charts.doc.ask_foot_field(field, column.as_deref());
            if asked {
                if self.split_open
                    && matches!(
                        self.canvas_holds,
                        CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
                    )
                {
                    self.split_focus = crate::node_activity::NodeActivity::Grid;
                }
                self.open_rail_on_operation();
            }
            // A field that did not open says why on the foot row's own line.
            ctx.request_repaint();
            return asked;
        }
        // What the window lacks is said before arc's description is waited on,
        // so a key says what the palette row and the menus say.
        let cx = self.operation_context();
        if let Availability::Missing(why) =
            availability(spec, &self.situation_of(&cx, column.as_deref()))
        {
            self.say_operation(ctx, why);
            return false;
        }
        let description = match self.description_of(spec.long_name) {
            Ok(description) => description,
            Err(why) => {
                self.say_operation(ctx, why);
                return false;
            }
        };
        let front = cx.in_front.clone().unwrap_or_default();
        let column = column.or_else(|| front.cursor_column.clone());

        // A kept step of the same operation in front is corrected: the draft
        // begins from what was kept, on the table that step is on. An operation
        // kept at once with no form asks for nothing a correction could change, so
        // over its own step it makes a new step reading that one, as a second hide
        // hides another column (`hide_column_over_a_hidden_columns_step_hides_another_from_it`).
        // One kept at once with a form is corrected in its form, as a dedupe is.
        let corrects = self
            .typed_step_in_front()
            .filter(|_| spec.keeps == Keeps::OnEnter || spec.form.is_some())
            .filter(|step| {
                step.operation
                    .as_ref()
                    .is_some_and(|request| request.long_name == spec.long_name)
            })
            .cloned();
        // An operation that reads a second table asks for it in the spine first, from
        // whichever place it started: a key, a header's menu or the spine itself. A kept
        // step being corrected holds its tables already.
        let spine_role = match (start, spec.starts.first()) {
            (Start::Spine { role }, _) => Some(role),
            (_, Some(Start::Spine { role })) => Some(*role),
            _ => None,
        };
        if let (Some(role), None, None) = (spine_role, &taken, &corrects) {
            return self.open_pick(ctx, spec, (start, role), column, &description, &cx);
        }
        // An operation that writes a file asks where before its form opens. A kept step
        // being corrected holds its destination already.
        let writes = start
            .destination()
            .or_else(|| spec.starts.iter().find_map(|s| s.destination()));
        if let (Some(options), None, None) = (writes, &destination, &corrects) {
            self.ask_destination_to_start(ctx, options, &front.table, (spec, start, column, taken));
            return true;
        }
        let model = taken.as_ref().and_then(|_| self.relationship_model());
        // When correcting a kept step whose result schema differs from its
        // input (such as a trained model or statistical test), populate the
        // form's column selectors and facts from the original `on` table rather
        // than the kept step's output table currently shown in front.
        let (target_table, input_columns, input_facts) = match corrects.as_ref().and_then(|step| {
            step.operation
                .as_ref()
                .and_then(|request| request.on.as_deref())
                .map(|on_table| (step.name.as_str(), on_table))
        }) {
            Some((kept_name, on_table)) => {
                if let Some(source) = self
                    .protocol
                    .doc
                    .model
                    .source()
                    .filter(|s| s.name.eq_ignore_ascii_case(on_table))
                {
                    let facts: Vec<crate::one_step::ColumnFacts> = source
                        .columns
                        .iter()
                        .filter(|c| !c.is_struct_field())
                        .cloned()
                        .collect();
                    let cols: Vec<String> = facts.iter().map(|c| c.column.clone()).collect();
                    (on_table.to_string(), cols, facts)
                } else if self
                    .protocol
                    .doc
                    .model
                    .table_label()
                    .is_some_and(|label| label.eq_ignore_ascii_case(on_table))
                    && !self.protocol.doc.model.columns().is_empty()
                {
                    let facts: Vec<crate::one_step::ColumnFacts> = self
                        .protocol
                        .doc
                        .model
                        .columns()
                        .iter()
                        .filter(|c| !c.is_struct_field())
                        .cloned()
                        .collect();
                    let cols: Vec<String> = facts.iter().map(|c| c.column.clone()).collect();
                    (on_table.to_string(), cols, facts)
                } else if let Some(facts) = self
                    .peek_column_profile(on_table)
                    .filter(|facts| !facts.is_empty())
                {
                    let facts: Vec<crate::one_step::ColumnFacts> = facts
                        .iter()
                        .filter(|c| !c.is_struct_field())
                        .cloned()
                        .collect();
                    let cols: Vec<String> = facts.iter().map(|c| c.column.clone()).collect();
                    (on_table.to_string(), cols, facts)
                } else if let Some((cols, facts)) = self
                    .operation
                    .kept_output_schemas
                    .get(&on_table.to_lowercase())
                    .filter(|(cols, _)| !cols.is_empty())
                {
                    (on_table.to_string(), cols.clone(), facts.clone())
                } else if let Some((_, cols, facts)) = self
                    .operation
                    .kept_input_schemas
                    .get(&kept_name.to_lowercase())
                    .filter(|(stored_on, cols, _)| {
                        stored_on.eq_ignore_ascii_case(on_table) && !cols.is_empty()
                    })
                {
                    (on_table.to_string(), cols.clone(), facts.clone())
                } else if let Some(cols) = cx
                    .tables
                    .iter()
                    .find(|(t, _)| t.eq_ignore_ascii_case(on_table))
                    .and_then(|(_, cols)| cols.clone())
                {
                    (on_table.to_string(), cols, Vec::new())
                } else if on_table.eq_ignore_ascii_case(&front.table) {
                    (
                        front.table.clone(),
                        front.columns.clone(),
                        self.facts_for_front(&front),
                    )
                } else {
                    (on_table.to_string(), Vec::new(), Vec::new())
                }
            }
            None => (
                front.table.clone(),
                front.columns.clone(),
                self.facts_for_front(&front),
            ),
        };
        // Each name a draft may write as SQL: the table's columns, and for an
        // operation the spine fed, the tables taken and their columns, with the
        // table in front, as a join's condition names them.
        let mut names = input_columns.clone();
        for (table, columns) in taken.iter().flatten() {
            names.push(table.clone());
            names.extend(columns.iter().cloned());
        }
        if taken.is_some() && !target_table.is_empty() {
            names.push(target_table.clone());
        }
        // A correction skips the pick, so the tables its kept step reads are
        // spelled from that step.
        let kept_reads = corrects
            .as_ref()
            .and_then(|step| step.operation.as_ref())
            .map(|request| request.reads.iter().map(|(_, table)| table.clone()));
        names.extend(kept_reads.into_iter().flatten());
        let mut with = BegunWith {
            start,
            table: Some(target_table).filter(|t| !t.is_empty()),
            column: column.clone(),
            spelled: self.quoted_columns(&names),
            columns: input_columns,
            facts: input_facts,
            description,
            taken: taken.unwrap_or_default(),
            model,
            other_tables: Vec::new(),
        };
        let draft = match &corrects {
            Some(step) => Ok(correcting(
                spec,
                step.operation.as_ref().expect("filtered on it"),
            )),
            None => with.with_begin(|begin| (spec.begin)(begin)),
        };
        let mut draft = match draft {
            Ok(draft) => draft,
            Err(why) => {
                self.say_operation(ctx, why);
                return false;
            }
        };
        if let Some(chosen) = &destination {
            draft.set(destination_key(&with.description), chosen.path.clone());
        }
        let base_table = draft.on.as_deref().unwrap_or(&front.table);
        let later_steps: BTreeSet<&str> = corrects
            .as_ref()
            .map(|step| {
                self.charts
                    .doc
                    .typed_steps()
                    .iter()
                    .skip_while(|s| s.name != step.name)
                    .skip(1)
                    .map(|s| s.name.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let available_other_tables: Vec<(String, Option<Vec<String>>)> = cx
            .tables
            .iter()
            .filter(|(t, _)| {
                !t.eq_ignore_ascii_case(&front.table)
                    && !t.eq_ignore_ascii_case(base_table)
                    && !later_steps.contains(t.as_str())
            })
            .cloned()
            .collect();
        with.other_tables = available_other_tables
            .iter()
            .map(|(t, cols)| (t.clone(), cols.clone().unwrap_or_default()))
            .collect();
        let patch = if spec.long_name == "patch-rows" {
            let taken = self.taken_table_names();
            let other_tables = available_other_tables;
            let column_types = self.column_storage_types_for_patch(&front);
            match corrects.as_ref() {
                Some(step) => match &step.patch {
                    Some(kept_patch) => {
                        let state = operation_ui::patch_rows::PatchState::from_kept(
                            kept_patch,
                            column_types,
                            other_tables,
                        );
                        state.sync_draft(&mut draft, &front.columns);
                        Some(state)
                    }
                    None => {
                        let existing_table = draft
                            .reads
                            .iter()
                            .find(|(role, _)| role == "patch")
                            .map(|(_, table)| table.clone());
                        let draft_keys = draft.value("keys").unwrap_or_default().to_string();
                        Some(operation_ui::patch_rows::PatchState::from_existing_table(
                            operation_ui::patch_rows::PatchSeed {
                                table: base_table,
                                columns: &front.columns,
                                cursor_column: column.as_deref(),
                                sample_rows: &[],
                                facts: &front.facts,
                                column_types,
                                taken_tables: &taken,
                                other_tables,
                            },
                            existing_table,
                            &draft_keys,
                        ))
                    }
                },
                None => {
                    let sample_rows = self.sample_grid_rows_for_patch(&front.columns);
                    let state = operation_ui::patch_rows::PatchState::new(
                        operation_ui::patch_rows::PatchSeed {
                            table: &front.table,
                            columns: &front.columns,
                            cursor_column: column.as_deref(),
                            sample_rows: &sample_rows,
                            facts: &front.facts,
                            column_types,
                            taken_tables: &taken,
                            other_tables,
                        },
                    );
                    state.sync_draft(&mut draft, &front.columns);
                    Some(state)
                }
            }
        } else {
            None
        };
        // A kept step being corrected was given its destination, and the credentials
        // picked with it, when it was first made.
        let destination =
            destination.or_else(|| corrects.as_ref().and_then(|step| step.destination.clone()));
        self.begin_making(
            ctx,
            Making {
                spec,
                draft,
                start,
                column,
                corrects: corrects.map(|step| step.name),
                with,
                suggestions: Vec::new(),
                suggestion: None,
                whole: false,
                answer: None,
                form_event: operation_ui::FormEvent::None,
                patch,
                protocol_dir: self.held_protocol_dir(),
                destination,
                edits: None,
            },
        )
    }

    /// All table and step names currently taken in the Protocol (plus any
    /// existing `patches/*.parquet` stems on disk) so a generated patch step
    /// name never collides with an existing step or file.
    fn taken_table_names(&self) -> BTreeSet<String> {
        let model = &self.protocol.doc.model;
        let mut taken: BTreeSet<String> = model
            .generated()
            .map(|g| g.steps.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        taken.extend(model.source().map(|s| s.name.clone()));
        taken.extend(self.charts.doc.typed_steps().iter().map(|s| s.name.clone()));
        for step in self.charts.doc.typed_steps() {
            if let Some(patch) = &step.patch {
                taken.insert(patch.patch_table.clone());
            }
        }
        if let Some(dir) = model.source().map(|s| &s.dir) {
            if let Ok(entries) = std::fs::read_dir(dir.join("patches")) {
                for entry in entries.flatten() {
                    if let Some(stem) = entry.path().file_stem().and_then(|s| s.to_str()) {
                        taken.insert(stem.to_string());
                    }
                }
            }
        }
        taken
    }

    /// Column facts for the table in front: real profiled facts when loaded,
    /// or storage-only facts derived from the drawn preview page's Arrow schema
    /// when starting an operation or operator over an unrun kept/recorded step.
    fn facts_for_front(&mut self, front: &InFront) -> Vec<crate::one_step::ColumnFacts> {
        if !front.facts.is_empty() {
            return front.facts.clone();
        }
        let storage_by_col = self.column_storage_types_for_patch(front);
        front
            .columns
            .iter()
            .filter_map(|col| {
                let storage = storage_by_col.get(col)?;
                Some(crate::one_step::ColumnFacts {
                    column: col.clone(),
                    label: None,
                    leaf: storage.clone(),
                    storage: storage.clone(),
                    tile: None,
                    because: String::new(),
                    paired: None,
                    coordinate: false,
                    rows: 0,
                    nulls: 0,
                    invalid: 0,
                    min: None,
                    max: None,
                    moments: None,
                    distinct: 0,
                    distinct_approximate: false,
                    top_values: Vec::new(),
                    temporal: None,
                    title: None,
                    icon: None,
                    representation: crate::representation::Representation::default(),
                    struct_path: Vec::new(),
                })
            })
            .collect()
    }

    /// DuckDB storage types for the table in front, read from `front.facts`
    /// when loaded or from the drawn preview page's Arrow schema when patching
    /// a kept or recorded step table.
    fn column_storage_types_for_patch(&mut self, front: &InFront) -> BTreeMap<String, String> {
        let mut types = BTreeMap::new();
        for fact in &front.facts {
            let storage = fact.storage.trim();
            if !storage.is_empty() {
                types.insert(fact.column.clone(), storage.to_string());
            }
        }
        if let Some(page) = self
            .charts
            .doc
            .grid_preview()
            .and_then(crate::data_grid::GridPreview::page)
        {
            for col in &page.columns {
                if let Some(storage) = col
                    .storage
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    types
                        .entry(col.name.clone())
                        .or_insert_with(|| storage.to_string());
                }
            }
        }
        if types.len() < front.columns.len() {
            let mark = self
                .charts
                .doc
                .live_dashboard()
                .map_or(0, crate::pipeline::LiveDashboard::rows_mark);
            let view = self.charts.doc.grid_read_view().clone();
            if let Some(coordinator) = self.charts.doc.live_coordinator() {
                if let Ok(page) = crate::data_grid::fetch_page(
                    coordinator.session(),
                    mark,
                    0..1,
                    brightfield_engine::RowsAudience::Reader,
                    &view,
                ) {
                    for col in &page.columns {
                        if let Some(storage) = col
                            .storage
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            types
                                .entry(col.name.clone())
                                .or_insert_with(|| storage.to_string());
                        }
                    }
                }
            }
        }
        types
    }

    /// Sample up to 64 rows from the currently held grid (preview page or live
    /// coordinator) so `patch-rows` can propose a genuinely unique key column.
    fn sample_grid_rows_for_patch(
        &mut self,
        columns: &[String],
    ) -> Vec<BTreeMap<String, Option<String>>> {
        let mut out = Vec::new();
        if let Some(page) = self
            .charts
            .doc
            .grid_preview()
            .and_then(crate::data_grid::GridPreview::page)
        {
            for row in page.rows.iter().take(64) {
                let mut map = BTreeMap::new();
                for (col, cell) in page.columns.iter().zip(row.iter()) {
                    let val = if cell.ink == crate::data_grid::CellInk::Muted && cell.text == "NULL"
                    {
                        None
                    } else {
                        Some(cell.full().to_string())
                    };
                    map.insert(col.name.clone(), val);
                }
                out.push(map);
            }
            return out;
        }
        let mark = self
            .charts
            .doc
            .live_dashboard()
            .map_or(0, crate::pipeline::LiveDashboard::rows_mark);
        let view = self.charts.doc.grid_read_view().clone();
        let Some(coordinator) = self.charts.doc.live_coordinator() else {
            return out;
        };
        if let Ok(page) = crate::data_grid::fetch_page(
            coordinator.session(),
            mark,
            0..64,
            brightfield_engine::RowsAudience::Reader,
            &view,
        ) {
            for row in &page.rows {
                let mut map = BTreeMap::new();
                for (col, cell) in page.columns.iter().zip(row.iter()) {
                    if !columns.iter().any(|c| c.eq_ignore_ascii_case(&col.name)) {
                        continue;
                    }
                    let val = if cell.ink == crate::data_grid::CellInk::Muted && cell.text == "NULL"
                    {
                        None
                    } else {
                        Some(cell.full().to_string())
                    };
                    map.insert(col.name.clone(), val);
                }
                out.push(map);
            }
        }
        out
    }

    /// Gather column metadata (FineType labels and model primary keys) for
    /// ranking candidate default join keys when opening `join-tables` without an
    /// existing model relationship.
    fn build_join_key_seed(
        &mut self,
        with: &BegunWith,
    ) -> Option<operation_ui::join_tables::JoinKeySeed> {
        let left_table = with.table.as_deref()?.to_string();
        let (right_table, right_col_names) = with.taken.first()?;
        let right_table = right_table.clone();

        let left_cached = self.peek_column_profile(&left_table);
        let right_cached = self.peek_column_profile(&right_table);

        let model_dataset = |table: &str| {
            with.model.as_ref().and_then(|m| {
                m.datasets
                    .iter()
                    .find(|d| d.name.eq_ignore_ascii_case(table))
            })
        };
        let left_ds = model_dataset(&left_table);
        let right_ds = model_dataset(&right_table);

        let left_columns = with
            .columns
            .iter()
            .map(|col| {
                let finetype = with
                    .facts
                    .iter()
                    .find(|f| f.column.eq_ignore_ascii_case(col))
                    .and_then(|f| f.label.clone())
                    .or_else(|| {
                        left_ds
                            .and_then(|d| {
                                d.fields.iter().find(|f| f.name.eq_ignore_ascii_case(col))
                            })
                            .and_then(|f| f.meta.finetype.clone())
                    })
                    .or_else(|| {
                        left_cached
                            .as_ref()
                            .and_then(|facts| {
                                facts.iter().find(|f| f.column.eq_ignore_ascii_case(col))
                            })
                            .and_then(|f| f.label.clone())
                    });
                let is_primary_key = left_ds.is_some_and(|d| {
                    d.primary_key.len() == 1 && d.primary_key[0].eq_ignore_ascii_case(col)
                });
                operation_ui::join_tables::JoinColumnMeta {
                    name: col.clone(),
                    finetype,
                    is_primary_key,
                }
            })
            .collect();

        let right_columns = right_col_names
            .iter()
            .map(|col| {
                let finetype = right_ds
                    .and_then(|d| d.fields.iter().find(|f| f.name.eq_ignore_ascii_case(col)))
                    .and_then(|f| f.meta.finetype.clone())
                    .or_else(|| {
                        right_cached
                            .as_ref()
                            .and_then(|facts| {
                                facts.iter().find(|f| f.column.eq_ignore_ascii_case(col))
                            })
                            .and_then(|f| f.label.clone())
                    });
                let is_primary_key = right_ds.is_some_and(|d| {
                    d.primary_key.len() == 1 && d.primary_key[0].eq_ignore_ascii_case(col)
                });
                operation_ui::join_tables::JoinColumnMeta {
                    name: col.clone(),
                    finetype,
                    is_primary_key,
                }
            })
            .collect();

        Some(operation_ui::join_tables::JoinKeySeed {
            left_table,
            right_table,
            cursor_column: with.column.clone(),
            left_columns,
            right_columns,
            spelled: with.spelled.clone(),
        })
    }

    /// **Begin making `making`**: start the reads of its draft over the Protocol
    /// (less the kept step it corrects), and open the rail on its form when it has
    /// one. Whether it began; when it did not, the status band says why.
    pub(super) fn begin_making(&mut self, ctx: &egui::Context, mut making: Making) -> bool {
        let (spec, draft) = (making.spec, &making.draft);
        let reads_tables = if making
            .patch
            .as_ref()
            .is_some_and(|p| p.mode == operation_ui::patch_rows::PatchMode::Grid)
        {
            draft.on.clone().into_iter().collect()
        } else {
            crate::typed_sql::tables_read(&draft.request())
        };
        if let Err(why) = self.ensure_operator_table_copies(&reads_tables) {
            self.say_operation(ctx, why);
            return false;
        }
        let Some(source) = self.typed_source(making.corrects.as_deref()) else {
            self.say_operation(
                ctx,
                operation_ui::open::sentence(spec, Need::Condition(Condition::ProtocolSource)),
            );
            return false;
        };
        let needs_join_proposal = spec.long_name == "join-tables"
            && making.corrects.is_none()
            && draft.value("using").is_none_or(|v| v.trim().is_empty())
            && draft.value("condition").is_none_or(|v| v.trim().is_empty());
        let join_seed = needs_join_proposal
            .then(|| self.build_join_key_seed(&making.with))
            .flatten();
        self.operation.clear_patch_state();
        self.operation.reads_tables.clone_from(&reads_tables);
        let wake = ctx.clone();
        self.operation.reads = Some(if let Some(seed) = join_seed {
            self.operation.pending_join_key_proposal = true;
            DraftReads::start_behind_with_join_proposal(
                source,
                reads_tables,
                self.charts.doc.preview_hooks().clone(),
                seed,
                move || wake.request_repaint(),
            )
        } else {
            DraftReads::start_behind(
                source,
                reads_tables,
                self.charts.doc.preview_hooks().clone(),
                move || wake.request_repaint(),
            )
        });
        self.operation.draft_before_grid_switch = None;
        // A grid of its own, or one split beside the chart, shows the rows the
        // operation makes; the few listed beneath a chart are too few to judge
        // it by, and a short window lists none.
        let needs_grid_switch = !matches!(
            self.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ) && self.split_partner().is_none();
        if needs_grid_switch {
            let switched_from_draft = matches!(self.canvas_holds(), CanvasHolds::Draft { .. })
                .then(|| self.canvas_holds().clone());
            // Prefer the already-held table so `follow_the_canvas` does not
            // trigger a node switch or close question when another node is
            // selected on the graph or a chart is on the canvas; fall back to
            // focus or first viewable table for graph-only Protocols with no
            // held table.
            let grid_node = self
                .protocol
                .doc
                .model
                .table()
                .cloned()
                .filter(|n| self.protocol.doc.model.is_viewable(n))
                .or_else(|| {
                    self.node_in_focus()
                        .and_then(|f| f.table().cloned())
                        .filter(|n| self.protocol.doc.model.is_viewable(n))
                })
                .or_else(|| {
                    self.protocol
                        .doc
                        .model
                        .tables()
                        .into_iter()
                        .map(|(id, _, _)| id)
                        .find(|id| self.protocol.doc.model.is_viewable(id))
                });
            if let Some(node) = grid_node {
                self.operation.draft_before_grid_switch = switched_from_draft;
                self.graph_reached_from = None;
                self.canvas_holds = CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                };
            }
        }
        self.operation.in_grid = None;
        self.operation.began_over = Some(self.canvas_holds().clone());
        making.whole = spec.field.is_some_and(|field| {
            draft
                .focus
                .or_else(|| field.keys.first().copied())
                .and_then(|focus| draft.value(focus))
                .is_some_and(|value| !value.is_empty())
        });
        let form = making.form().is_some() && making.spec.long_name != "join-tables";
        self.charts.doc.set_making(making);
        if self.making_uses_join_workbench() {
            self.sync_join_draft_from_making();
        }
        if form {
            self.open_rail_on_form();
        }
        self.send_draft();
        ctx.request_repaint();
        true
    }

    /// The name the draft being made would be kept as: the kept step's it
    /// corrects, or the operation's rule over the draft, free of the names the
    /// Protocol and the kept steps hold.
    fn draft_name(&self, making: &Making) -> String {
        if let Some(name) = &making.corrects {
            return name.clone();
        }
        if let Some(edit) = &making.edits {
            return edit.step.clone();
        }
        let taken = self.taken_step_names();
        let rule = &making.spec.name;
        let (word, last_part) = rule.parts(&making.draft);
        crate::generated::effect_step_name(
            word,
            making.draft.on.as_deref(),
            last_part.as_deref(),
            rule.with_by,
            &taken,
        )
    }

    /// Apply a completed `join-tables` default-key proposal if one is waiting on
    /// `self.operation.reads`, regardless of which path polled the worker.
    fn apply_pending_join_proposal(&mut self) -> bool {
        let Some(proposed) = self
            .operation
            .reads
            .as_mut()
            .and_then(DraftReads::take_join_proposal)
        else {
            return false;
        };
        if self.operation.pending_join_key_proposal {
            self.operation.pending_join_key_proposal = false;
            if let Some(making) = self.charts.doc.making_mut() {
                let untouched = making.spec.long_name == "join-tables"
                    && making
                        .draft
                        .value("using")
                        .is_none_or(|v| v.trim().is_empty())
                    && making
                        .draft
                        .value("condition")
                        .is_none_or(|v| v.trim().is_empty())
                    && making
                        .draft
                        .value("kind")
                        .is_none_or(|v| v.trim() != "cross");
                if untouched {
                    operation_ui::join_tables::apply_proposed_keys(&mut making.draft, proposed);
                }
            }
            self.sync_join_draft_from_making();
        }
        true
    }

    /// Send the draft as it stands to be read. The reads take the same
    /// request twice as one.
    pub(super) fn send_draft(&mut self) {
        self.apply_pending_join_proposal();
        if self.operation.pending_join_key_proposal {
            return;
        }
        let Some(making) = self.charts.doc.making().cloned() else {
            return;
        };
        let (name, request) = (self.draft_name(&making), making.draft.request());
        let mut guard_sent = false;
        let mut sent_insert_ids = Vec::new();
        let join_draft = self.build_join_draft_read(&name, &making);
        let (prelude, join_read) = if let Some((join_prelude, join_read)) = join_draft {
            (join_prelude, Some(join_read))
        } else {
            let patch_prelude = making
                .patch
                .as_ref()
                .filter(|p| p.mode == operation_ui::patch_rows::PatchMode::Grid)
                .map(|p| {
                    sent_insert_ids = p.insert_ids();
                    let mut sql = p.setup_sql(&making.with.columns, &making.with.facts);
                    if let Some(base_table) = making.draft.on.as_deref() {
                        if p.needs_key_uniqueness_guard(base_table) {
                            if let Some(guard) = p.base_key_uniqueness_sql(base_table) {
                                sql.push_str(&guard);
                                guard_sent = true;
                            }
                        }
                    }
                    sql
                });
            (patch_prelude, None)
        };
        self.operation.patch_guard_sent = guard_sent;
        self.operation.patch_sent_insert_ids = sent_insert_ids;
        if let Some(reads) = &mut self.operation.reads {
            reads.edit_with_join(&name, request, prelude, join_read);
        }
    }

    /// Stop making the operation and keep no step: the reads end, the grid
    /// goes back to what it showed, and the rail a form moved goes back.
    pub(super) fn drop_making(&mut self, ctx: &egui::Context) {
        self.drop_making_inner(ctx, false);
    }

    /// Stop making the operation because the explorer cancelled, pressed Esc,
    /// navigated away, or started another operation without applying it.
    pub(super) fn drop_making_abandoned(&mut self, ctx: &egui::Context) {
        self.drop_making_inner(ctx, true);
    }

    fn drop_making_inner(&mut self, ctx: &egui::Context, abandoned: bool) {
        let Some(making) = self.charts.doc.take_making() else {
            return;
        };
        if abandoned {
            self.telemetry.record(
                crate::telemetry::events::UsageEvent::OperationFormAbandoned {
                    operation_id: making.spec.long_name,
                },
            );
        }
        let restore_draft = abandoned
            && self.operation.began_over.as_ref() == Some(self.canvas_holds())
            && self.charts.doc.foot_asking().is_none();
        let draft_before = self.operation.draft_before_grid_switch.take();
        self.operation.reads = None;
        self.operation.in_grid = None;
        self.operation.began_over = None;
        self.operation.clear_patch_state();
        if making.spec.long_name == "join-tables" {
            self.join_workbench.clear_grid_state();
        }
        self.typed_in_grid = None;
        if restore_draft {
            if let Some(CanvasHolds::Draft { table }) = draft_before {
                if self
                    .charts
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.table == table)
                {
                    self.canvas_holds = CanvasHolds::Draft { table };
                }
            }
        }
        self.restore_rail_after_ask();
        ctx.request_repaint();
    }

    /// **Keep the operation being made**, when it can be kept: each value arc
    /// requires is given, and the reads hold arc's model for the draft as it
    /// stands. Whether it was kept; when it was not, the status band says what
    /// is missing or why it was refused, and the draft stays open.
    pub(crate) fn keep_making(&mut self, ctx: &egui::Context) -> bool {
        let Some(making) = self.charts.doc.making().cloned() else {
            return false;
        };
        // A saved step open in its form is written in place, and keeps no new step.
        if making.edits.is_some() {
            return self.save_sink_edit(ctx);
        }
        if let Some(patch) = &making.patch {
            if let Some(why) = &patch.key_uniqueness_error {
                self.say_operation(ctx, why.clone());
                return false;
            }
            if patch.mode == operation_ui::patch_rows::PatchMode::Grid && patch.edits.is_empty() {
                self.say_operation(
                    ctx,
                    "Edit a cell, delete a row, or insert a row before keeping.".to_string(),
                );
                return false;
            }
        }
        self.send_draft();
        if self.operation.reads.as_mut().is_some_and(DraftReads::poll) {
            self.apply_polled_draft_answer();
        }
        let missing = match self.description_of(making.spec.long_name) {
            Ok(description) => making.draft.missing(&description),
            Err(why) => Some(why),
        };
        if let Some(what) = missing {
            self.say_operation(ctx, what);
            return false;
        }
        let Some(reads) = &self.operation.reads else {
            return false;
        };
        let Some(answer) = reads.current().cloned() else {
            // Enter while the edit before it is still being read keeps the draft once
            // that read answers, so a value added and kept in one breath is kept
            // (`a_value_added_and_kept_at_once_is_kept_once_read`).
            let why = match reads.refusal() {
                Some(why) => why.to_string(),
                None => {
                    self.operation.pending_keep = Some(making.draft.clone());
                    KEEPING_ONCE_READ.to_string()
                }
            };
            self.say_operation(ctx, why);
            return false;
        };
        if let Some(patch) = &making.patch {
            if patch.mode == operation_ui::patch_rows::PatchMode::Grid {
                let current_guarded = answer.unread.is_none() && self.operation.patch_guard_sent;
                if answer.unread.is_some()
                    || !patch.keys_verified_for(making.draft.on.as_deref(), current_guarded)
                {
                    let why = patch.key_uniqueness_error.clone().unwrap_or_else(|| {
                        format!(
                            "patch-rows: could not verify key ({}) uniqueness in preview; keep is disabled until the key is verified.",
                            patch.keys.join(", ")
                        )
                    });
                    self.say_operation(ctx, why);
                    return false;
                }
            }
        }
        let patch_step = making
            .patch
            .as_ref()
            .filter(|p| p.mode == operation_ui::patch_rows::PatchMode::Grid)
            .map(|p| crate::typed_sql::PatchStep {
                patch_table: p.patch_table.clone(),
                patch_rel_path: p.patch_rel_path.clone(),
                setup_sql: p.setup_sql(&making.with.columns, &making.with.facts),
                keys: p.keys.clone(),
                edits: p.edits.clone(),
                column_types: p.column_types.clone(),
            });
        let join_config = self.active_join_draft_commit_config(&answer.name);
        let destination = making.chosen_destination();
        let kept_name = answer.name.clone();
        let kept_on = answer.request.on.clone();
        let kept_page = answer.page;
        // A step the window refuses to keep, as over a join's rows, leaves the draft open
        // with what was typed; the banner says why.
        if !self.keep_draft_with_extras(
            ctx,
            answer.name,
            answer.request,
            answer.model.model,
            super::typed::DraftExtras {
                extensions: answer.model.extensions,
                patch: patch_step,
                join_config,
                destination,
            },
        ) {
            return false;
        }
        self.operation
            .record_kept_output_schema(&kept_name, &kept_page);
        if let Some(on_table) = kept_on {
            if !making.with.columns.is_empty() {
                self.operation.kept_input_schemas.insert(
                    kept_name.to_lowercase(),
                    (
                        on_table,
                        making.with.columns.clone(),
                        making.with.facts.clone(),
                    ),
                );
            }
        }
        self.drop_making(ctx);
        true
    }

    /// Whether an operation being made asks in place on a header, so its field
    /// takes the typing though no egui text field has the keyboard.
    pub(super) fn field_in_place_takes_typing(&self) -> bool {
        self.overlay.is_none()
            && self
                .charts
                .doc
                .making()
                .is_some_and(|making| making.spec.field.is_some())
    }

    /// **The keys of an operation being made**, ahead of the grid's foot row
    /// and the handlers after it: Enter keeps and Esc drops. An operation that
    /// asks in place on a header takes the typing too: text goes into the
    /// value in focus, Backspace takes a character back, and Tab moves to the
    /// next value its field edits.
    ///
    /// A sentence on the status band goes at the first key or pointer press
    /// after the frame it was said on.
    pub(super) fn operation_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        let pressed = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::PointerButton { pressed: true, .. }
                        | egui::Event::Text(_)
                )
            })
        });
        if pressed && !std::mem::take(&mut self.operation.said_now) {
            self.operation.said = None;
        }
        if !pressed {
            self.operation.said_now = false;
        }
        if self.overlay.is_some() {
            return;
        }
        if self.charts.doc.making_check().is_some() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.drop_check_form(ctx);
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                self.keep_check_form(ctx);
                return;
            }
            let singleline_focused = ctx.memory(|m| {
                m.has_focus(crate::check_form::name_id())
                    || m.has_focus(crate::check_form::risk_id())
            });
            if singleline_focused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                self.keep_check_form(ctx);
                return;
            }
            return;
        }
        // Enter is a new line in the command, so the chord alone keeps it.
        if self.charts.doc.making_command().is_some() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.drop_command_form(ctx);
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                self.keep_command_form(ctx);
            }
            return;
        }
        if self.charts.doc.making_by_example().is_some() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.drop_by_example_form(ctx);
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                self.keep_by_example_form(ctx);
                return;
            }
            return;
        }
        if let Some(making) = self.charts.doc.making_operator() {
            let mode = making.mode;
            let multiline_focused = making.has_focused_multiline(ctx);
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.drop_operator_form(ctx);
                return;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                if mode == crate::operator_form::OperatorFormMode::Create {
                    self.keep_operator_draft(ctx);
                }
                return;
            }
            // Bare Enter keeps a Create form unless a multiline YAML textarea
            // holds focus (in which case Enter inserts a newline there).
            if mode == crate::operator_form::OperatorFormMode::Create
                && !multiline_focused
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
            {
                self.keep_operator_draft(ctx);
                return;
            }
            return;
        }
        if self.charts.doc.making_settings().is_some() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.drop_settings_form(ctx);
            }
            return;
        }
        if self.charts.doc.making().is_none() {
            return;
        }
        if self.handle_patch_edit_keys(ctx) {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.drop_making_abandoned(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            // A suggestion the arrow keys are on is taken first, and Enter then keeps as it
            // would have.
            if let Some(making) = self.charts.doc.making_mut() {
                let taken = making
                    .suggestion
                    .take()
                    .and_then(|at| making.suggestions.get(at).cloned());
                let focus = making
                    .draft
                    .focus
                    .or_else(|| making.spec.field.and_then(|f| f.keys.first().copied()));
                if let (Some(taken), Some(focus)) = (taken, focus) {
                    set_and_follow(making, focus, taken);
                }
            }
            if self.charts.doc.making().is_some_and(|m| m.patch.is_some()) {
                self.commit_pending_patch_and_keep(ctx);
            } else {
                self.keep_making(ctx);
            }
            return;
        }
        // A form's own text fields hold the keyboard while one is edited.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let Some(making) = self.charts.doc.making_mut() else {
            return;
        };
        let Some(field) = making.spec.field else {
            return;
        };
        let Some(focus) = making.draft.focus.or_else(|| field.keys.first().copied()) else {
            return;
        };
        // egui reads Tab at the head of a pass as a request to move focus to the next widget
        // that takes it, which would then hold the keyboard and take the typing from the
        // field in place. The request is withdrawn ahead of the pass's widgets.
        if ctx.input(|i| i.events.iter().any(super::is_bare_tab)) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        let mut text = making.draft.value(focus).unwrap_or_default().to_string();
        let before = text.clone();
        let mut whole = making.whole;
        let mut next = None;
        let offered = making.suggestions.len();
        ctx.input_mut(|i| {
            // Down and Up move through what the field offers; Tab takes the one they are on,
            // or moves to the next value the field edits.
            if offered > 0 && i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                making.suggestion = Some(making.suggestion.map_or(0, |at| (at + 1) % offered));
            }
            if offered > 0 && i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                making.suggestion = Some(
                    making
                        .suggestion
                        .map_or(offered - 1, |at| (at + offered - 1) % offered),
                );
            }
            if i.consume_key(Modifiers::NONE, Key::Tab) {
                match making
                    .suggestion
                    .take()
                    .and_then(|at| making.suggestions.get(at))
                {
                    Some(taken) => {
                        text.clone_from(taken);
                        whole = false;
                    }
                    None => {
                        let at = field.keys.iter().position(|k| *k == focus).unwrap_or(0);
                        next = field.keys.get((at + 1) % field.keys.len()).copied();
                    }
                }
            }
            // Over a value selected whole, Backspace empties it and the first text typed
            // replaces it, as a name field does when it opens with its name selected.
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                if std::mem::take(&mut whole) {
                    text.clear();
                } else {
                    text.pop();
                }
            }
            // An arrow, Home or End lets go of a value selected whole and leaves the caret
            // after it, the one place the caret stands, so the typing then adds to the name.
            if whole {
                for key in [Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End] {
                    if i.consume_key(Modifiers::NONE, key) {
                        whole = false;
                    }
                }
            }
            // A keystroke that makes text is the field's and no other handler's: its text
            // goes into the value, and its key press goes with it, so `o` typed into a name
            // does not also sort the rows. ⌥ types characters on macOS, so a key held with ⌥
            // alone is the field's too: ⌥C typed into a name opens no ribbon tab. A key held
            // with Cmd or Ctrl is the window's.
            i.events.retain(|e| match e {
                egui::Event::Text(typed) => {
                    if std::mem::take(&mut whole) {
                        text.clear();
                    }
                    text.push_str(typed);
                    false
                }
                egui::Event::Key {
                    pressed: true,
                    modifiers,
                    ..
                } => modifiers.command || modifiers.ctrl || modifiers.mac_cmd,
                _ => true,
            });
        });
        if text != before {
            set_and_follow(making, focus, text);
        }
        // Tab to another value selects it whole.
        if let Some(next) = next {
            whole = making
                .draft
                .value(next)
                .is_some_and(|value| !value.is_empty());
        }
        making.whole = whole;
        making.draft.focus = Some(next.unwrap_or(focus));
        if next.is_some() {
            ctx.request_repaint();
        }
    }

    /// **An operation's frame**: ask arc for the description of each built
    /// operation once the window has arc; send the draft being made to be read
    /// when it changed; take the answers; hand the grid the page to show; and
    /// keep an operation that asks for no value on its first answer.
    pub(super) fn operation_frame(&mut self, ctx: &egui::Context) {
        self.spine_pick_frame(ctx);
        self.check_frame(ctx);
        self.command_form_frame(ctx);
        self.by_example_frame(ctx);
        self.operator_form_frame(ctx);
        self.settings_form_frame(ctx);
        // A grid copy that could not be written is tried again by a later frame, which is
        // asked for here: a window nobody touches draws none.
        if let Some(due) = self.operation.copy_due.take() {
            ctx.request_repaint_after(due.saturating_duration_since(std::time::Instant::now()));
        }
        if let Some(runner) = self.runner.clone() {
            let wake = ctx.clone();
            let descriptions = self
                .descriptions
                .get_or_insert_with(|| Descriptions::with_wake(move || wake.request_repaint()));
            for spec in operation_ui::built() {
                let _ = descriptions.get(&runner, spec.long_name);
            }
            for slot in crate::operator_ui::built() {
                let _ = descriptions.get_operator(&runner, slot.op_name);
            }
        }
        // A header's menu greys a row by what the window holds, told to it each frame an
        // operation starts from a header.
        let context = self
            .charts
            .doc
            .header_has_operations()
            .then(|| (self.window_situation(), self.operation_context()));
        self.charts.doc.set_header_context(context);
        // A gesture on a part of a header, or a choice from its menu, starts its operation.
        if let Some(hit) = self.charts.doc.take_header_hit() {
            self.header_hit(ctx, &hit);
        }
        // What a form asked for on the frame it was last drawn.
        let asked =
            self.charts.doc.making_mut().map(|making| {
                std::mem::replace(&mut making.form_event, operation_ui::FormEvent::None)
            });
        match asked {
            Some(operation_ui::FormEvent::Keep) => {
                if self.charts.doc.making().is_some_and(|m| m.patch.is_some()) {
                    self.commit_pending_patch_and_keep(ctx);
                } else {
                    self.keep_making(ctx);
                }
            }
            Some(operation_ui::FormEvent::Cancel) => self.drop_making_abandoned(ctx),
            Some(operation_ui::FormEvent::BrowseDestination(key, ask)) => {
                self.ask_destination_of_draft(ctx, key, ask);
            }
            Some(operation_ui::FormEvent::Changed) if self.operation.pending_join_key_proposal => {
                let user_set_keys = self.charts.doc.making().is_some_and(|m| {
                    m.spec.long_name == "join-tables"
                        && (m.draft.value("using").is_some_and(|v| !v.trim().is_empty())
                            || m.draft
                                .value("condition")
                                .is_some_and(|v| !v.trim().is_empty())
                            || m.draft.value("kind").is_some_and(|v| v.trim() == "cross"))
                });
                if user_set_keys {
                    self.operation.pending_join_key_proposal = false;
                }
            }
            _ => {}
        }
        if let Some(making) = self.charts.doc.making_mut() {
            // What the field in place offers for the draft as it stands.
            if let Some(field) = making.spec.field {
                let offered = making
                    .with
                    .with_begin(|begin| (field.suggestions)(begin, &making.draft));
                if offered != making.suggestions {
                    making.suggestions = offered;
                    making.suggestion = None;
                }
            }
        }
        // **A draft is made over the grid it began on, and goes when that grid does.** Its
        // keys and its page are that grid's: once the canvas holds another view, the graph, or
        // a field of the foot row takes the keyboard, the typing would go to a draft no longer
        // on screen, so the draft is dropped as Esc drops it
        // (`a_draft_goes_when_the_grid_it_began_over_does` in `tests/operation_start.rs`).
        if self.charts.doc.making().is_some() {
            let moved = self.operation.began_over.as_ref() != Some(self.canvas_holds())
                || (self.graph_on_canvas()
                    && self.operation.began_over != Some(CanvasHolds::Graph))
                || self.charts.doc.foot_asking().is_some();
            if moved {
                self.drop_making_abandoned(ctx);
            }
        }
        let Some(making) = self.charts.doc.making().cloned() else {
            self.operation.reads = None;
            self.operation.clear_patch_state();
            return;
        };
        // If the draft's upstream tables changed (e.g. `patch-rows` switching
        // to an existing table, `group-matches` selecting/clearing its optional
        // `nodes` table, or `find-similar` selecting/clearing its optional
        // `other` table), ensure any newly read model table has a current grid
        // copy (honouring the run-in-progress and retry-cooldown policy of
        // `chain_over_model_tables`) and reopen `DraftReads` once the copies
        // are current.
        let want_tables: Vec<String> = match &making.patch {
            Some(patch) if patch.mode == operation_ui::patch_rows::PatchMode::Grid => {
                making.draft.on.clone().into_iter().collect()
            }
            _ => crate::typed_sql::tables_read(&making.draft.request()),
        };
        if want_tables != self.operation.reads_tables {
            if let Some(source) = self.typed_source(making.corrects.as_deref()) {
                let model_ready = self.ensure_model_grid_copies(&want_tables);
                let op_status = self.ensure_operator_table_copies_status(&want_tables);
                let copies_ready = match op_status {
                    ModelCopiesStatus::Ready => model_ready,
                    ModelCopiesStatus::Waiting => false,
                    ModelCopiesStatus::Failed(err) => {
                        self.say_operation(ctx, err);
                        model_ready
                    }
                };
                if copies_ready {
                    let source = self
                        .typed_source(making.corrects.as_deref())
                        .unwrap_or(source);
                    let wake = ctx.clone();
                    self.operation.reads = Some(DraftReads::start_behind(
                        source,
                        want_tables.clone(),
                        self.charts.doc.preview_hooks().clone(),
                        move || wake.request_repaint(),
                    ));
                    self.operation.reads_tables = want_tables;
                }
            }
        }
        self.send_draft();
        let Some(polled) = self.operation.reads.as_mut().map(DraftReads::poll) else {
            return;
        };
        if polled {
            self.apply_polled_draft_answer();
            ctx.request_repaint();
        }
        let Some(reads) = &self.operation.reads else {
            return;
        };
        let (refusal, current) = (
            reads.refusal().map(str::to_string),
            reads.current().cloned(),
        );
        if let Some(armed_rev) = self.operation.pending_patch_keep {
            let current_rev = self
                .charts
                .doc
                .making()
                .and_then(|m| m.patch.as_ref())
                .map(|p| p.revision);
            if current_rev != Some(armed_rev) {
                self.operation.pending_patch_keep = None;
                self.operation.pending_patch_save = false;
            } else if current.is_some() {
                let pending_save = self.operation.pending_patch_save;
                self.operation.pending_patch_keep = None;
                self.operation.pending_patch_save = false;
                let _kept = self.keep_making(ctx);
                if pending_save {
                    self.save_everything_after_making(ctx);
                }
                return;
            } else if refusal.is_some() {
                let pending_save = self.operation.pending_patch_save;
                self.operation.pending_patch_keep = None;
                self.operation.pending_patch_save = false;
                if pending_save {
                    self.save_everything_after_making(ctx);
                }
            }
        }
        // A keep asked for while the draft was being read, once the read answers the
        // draft as it was then. A Cmd+S that asked for it saves once it is made, or
        // once the draft is refused or edited, as a Cmd+S over a draft that cannot be
        // kept saves the rest. The first draft of an operation kept at once is kept by
        // its own handler below, which says what it did or declines a dedupe that
        // found nothing, so the save waits for that.
        let at_once = making.spec.keeps == Keeps::AtOnce
            && making.corrects.is_none()
            && making.edits.is_none();
        let mut save_after = false;
        if let Some(armed) = &self.operation.pending_keep {
            let edited = *armed != making.draft;
            if edited || current.is_some() || refusal.is_some() {
                save_after = std::mem::take(&mut self.operation.pending_keep_save);
                self.operation.pending_keep = None;
                self.operation.unsay_keeping();
                if !at_once {
                    if !edited && current.is_some() {
                        self.keep_making(ctx);
                    }
                    if std::mem::take(&mut save_after) {
                        self.save_everything_after_making(ctx);
                    }
                    if self.charts.doc.making().is_none() {
                        return;
                    }
                }
            }
        }
        // A correction of a step kept at once is kept on Enter, from its form.
        if at_once {
            if let Some(why) = refusal {
                self.drop_making(ctx);
                self.say_operation(ctx, why);
                if save_after {
                    self.save_everything_after_making(ctx);
                }
                return;
            }
            if let Some(answer) = current {
                self.drop_making(ctx);
                // As many rows out as in: no duplicate was found.
                if making.spec.long_name == "dedupe-rows"
                    && answer.unread.is_none()
                    && answer.rows == answer.rows_in
                {
                    self.say_operation(ctx, NO_DUPLICATE_ROWS.to_string());
                } else {
                    // A refusal to keep is on a banner; the action asked for no value, so
                    // there is no draft to leave open.
                    let done = kept_at_once_words(&making.draft, &answer.name);
                    let (name, request, kept_page) =
                        (answer.name.clone(), answer.request.clone(), answer.page);
                    if self.keep_draft_with_extras(
                        ctx,
                        answer.name,
                        answer.request,
                        answer.model.model,
                        super::typed::DraftExtras {
                            extensions: answer.model.extensions,
                            ..Default::default()
                        },
                    ) {
                        self.operation.record_kept_output_schema(&name, &kept_page);
                        if let Some(on_table) = request.on.clone() {
                            if !making.with.columns.is_empty() {
                                self.operation.kept_input_schemas.insert(
                                    name.to_lowercase(),
                                    (
                                        on_table,
                                        making.with.columns.clone(),
                                        making.with.facts.clone(),
                                    ),
                                );
                            }
                        }
                        // An operation with a form opens its kept step in it, to refine
                        // it in place: a dedupe's key and order. Not when a Cmd+S waited on
                        // it, which records the step now, as a Cmd+S over the open form
                        // keeps and closes it.
                        if making.spec.form.is_some() && !save_after {
                            self.begin_making(
                                ctx,
                                Making {
                                    draft: correcting(making.spec, &request),
                                    corrects: Some(name),
                                    answer: None,
                                    patch: None,
                                    ..making.clone()
                                },
                            );
                        }
                        self.say_operation(ctx, done);
                    }
                }
            }
            if save_after {
                self.save_everything_after_making(ctx);
            }
            return;
        }
        // The grid is handed the last good page when it, or its fade, changes.
        let Some(reads) = &self.operation.reads else {
            return;
        };
        let Some(shown) = reads.shown() else {
            return;
        };
        let stamp = (shown.name.clone(), reads.faded(), self.operation.answers);
        if self.operation.in_grid.as_ref() != Some(&stamp) {
            let preview = crate::data_grid::GridPreview::of_draft(
                shown.name.clone(),
                shown.page.clone(),
                shown.missing.clone(),
                reads.faded(),
            );
            self.charts.doc.show_typed_preview(preview);
            self.typed_in_grid = Some(format!("operation {}", shown.name));
            self.operation.in_grid = Some(stamp);
            ctx.request_repaint();
        }
    }

    /// **Start the operation a header's gesture names**: the one built operation that starts
    /// from the part, on the header's column, or the one chosen from the header's menu. A
    /// secondary click starts no operation: it opened the menu.
    fn header_hit(&mut self, ctx: &egui::Context, hit: &HeaderHit) {
        let ops = self.charts.doc.header_operations();
        let spec = match hit.verb {
            Some(verb) => ops.iter().copied().find(|op| op.verb == verb),
            None if hit.part == HeaderPart::Menu => None,
            None => operation_ui::header::the_one_from(&ops, hit.part),
        };
        let Some(spec) = spec else {
            return;
        };
        // An operation chosen from the menu starts from the part it names, when it names one.
        // One chosen by name that starts from no header, as the inspector's Column section
        // offers the foot row's, starts from the first place it names.
        let start = spec
            .starts
            .iter()
            .copied()
            .find(|s| matches!(s, Start::Header(part) if *part == hit.part || hit.verb.is_some()))
            .or_else(|| hit.verb.and(spec.starts.first().copied()))
            .unwrap_or(Start::Header(hit.part));
        let dispatch = self.dispatch_context();
        if self.start_operation(ctx, spec, start, hit.column.clone()) {
            self.teach_for_verb(ctx, spec.verb, dispatch);
        }
    }

    /// Open the Inspector rail on its Operation section for a form, remembering how the rail
    /// stood so that keeping or dropping the operation puts it back.
    pub(super) fn open_rail_on_form(&mut self) {
        self.open_operation_section();
    }

    /// The step the grid shows a draft's page under, while it shows one.
    pub(super) fn making_grid_step(&self) -> Option<String> {
        if self.charts.doc.making_check().is_some() {
            return self
                .operation
                .check_in_grid
                .as_ref()
                .map(|(name, ..)| name.clone());
        }
        if self.charts.doc.making_by_example().is_some() {
            return self
                .operation
                .by_example_in_grid
                .as_ref()
                .map(|(name, ..)| name.clone());
        }
        self.charts.doc.making()?;
        self.operation
            .in_grid
            .as_ref()
            .map(|(name, ..)| name.clone())
    }

    /// The SQL of the draft being made, for the Editor: the name it would be
    /// kept as and arc's model for the last edit that read.
    pub(super) fn making_sql(&self) -> Option<(String, String)> {
        if let Some(making) = self.charts.doc.making_check() {
            return Some((making.draft.name.clone(), making.draft.sql.clone()));
        }
        if let Some(making) = self.charts.doc.making_by_example() {
            let _ = making.derive_draft()?;
            let shown = self.operation.by_example_reads.as_ref()?.shown()?;
            return Some((shown.name.clone(), shown.model.model.clone()));
        }
        self.charts.doc.making()?;
        let shown = self.operation.reads.as_ref()?.shown()?;
        Some((shown.name.clone(), shown.model.model.clone()))
    }

    /// **The status band's line for an operation.** A sentence said leads it.
    /// While an operation is being made: arc's or DuckDB's refusal of the
    /// draft as it stands, in the warning tone; else arc's notes; else why the
    /// rows were not read; else the operation, its table and how many rows it
    /// reads and makes.
    pub(super) fn operation_status_entry(&self) -> Option<StatusEntry> {
        let entry = |text: String, tone: Tone| StatusEntry {
            id: OPERATION_STATUS_ID,
            side: StatusSide::Leading,
            text,
            tone,
            hide: HideAffordance::WithRail,
        };
        if let Some(said) = &self.operation.said {
            return Some(entry(said.clone(), Tone::Warning));
        }
        if let Some(picking) = self.spine_pick_status() {
            // The operation's own line: the pick is the first thing the operation asks.
            return Some(entry(picking, Tone::Neutral));
        }
        if let Some(making) = self.charts.doc.making_check() {
            let (verdict, tone) = crate::check_form::verdict_line(
                making.draft.severity,
                making.answer.as_ref(),
                making.refusal.as_deref(),
            );
            return Some(entry(
                format!("check {} \u{b7} {verdict}", making.draft.name),
                tone,
            ));
        }
        if let Some(making) = self.charts.doc.making_command() {
            if let Some(fault) = making.first_fault() {
                return Some(entry(fault.to_string(), Tone::Warning));
            }
            return Some(entry(
                format!(
                    "{} \u{b7} {} \u{b7} ready to keep",
                    crate::command_form::COMMAND_TITLE,
                    making.draft.name
                ),
                Tone::Neutral,
            ));
        }
        if let Some(making) = self.charts.doc.making_by_example() {
            if let Some(why) = &making.refusal {
                return Some(entry(why.clone(), Tone::Warning));
            }
            if making.derive_draft().is_some() {
                if let Some(answer) = self
                    .operation
                    .by_example_reads
                    .as_ref()
                    .and_then(DraftReads::current)
                {
                    return Some(entry(
                        format!(
                            "derive-column on {} \u{b7} {} \u{2192} {} rows",
                            making.table,
                            crate::column_header::thousands(answer.rows_in),
                            crate::column_header::thousands(answer.rows)
                        ),
                        Tone::Neutral,
                    ));
                }
            }
            if let Some(why) = &making.sample_error {
                return Some(entry(
                    format!("Could not sample {}: {why}", making.table),
                    Tone::Warning,
                ));
            }
            return Some(entry(
                "Derive column by example \u{b7} type desired output for sample rows".to_string(),
                Tone::Neutral,
            ));
        }
        if let Some(making) = self.charts.doc.making_operator() {
            if let Some(fault) = making.first_fault() {
                return Some(entry(fault, Tone::Warning));
            }
            let action = match making.mode {
                crate::operator_form::OperatorFormMode::Create => "ready to keep",
                crate::operator_form::OperatorFormMode::Edit => "ready to save",
            };
            return Some(entry(
                format!(
                    "{} \u{b7} {} \u{b7} {action}",
                    making.title(),
                    making.draft.op_ref
                ),
                Tone::Neutral,
            ));
        }
        let making = self.charts.doc.making()?;
        let reads = self.operation.reads.as_ref()?;
        if let Some(status) = reads.status() {
            return Some(entry(status.to_string(), Tone::Neutral));
        }
        if let Some(why) = reads.refusal() {
            return Some(entry(why.to_string(), Tone::Warning));
        }
        let answer = reads.current()?;
        if !answer.model.notes.is_empty() {
            return Some(entry(answer.model.notes.join(" "), Tone::Neutral));
        }
        if let Some(unread) = &answer.unread {
            return Some(entry(unread.clone(), Tone::Neutral));
        }
        let text = match making.draft.on.as_deref() {
            Some(on) if !on.is_empty() => format!(
                "{} on {on} \u{b7} {} \u{2192} {} rows",
                making.spec.long_name,
                crate::column_header::thousands(answer.rows_in),
                crate::column_header::thousands(answer.rows),
            ),
            _ => format!(
                "{} \u{b7} {} rows",
                making.spec.long_name,
                crate::column_header::thousands(answer.rows),
            ),
        };
        Some(entry(text, Tone::Neutral))
    }

    /// **The Protocol's model of its tables' relationships**: the model pane's,
    /// while a table of its Protocol is in the grid, and otherwise the model
    /// file in the Protocol's folder, when it holds one Brightfield reads.
    fn relationship_model(&self) -> Option<brightfield_ossie::Model> {
        if self.model_behind_grid() {
            return self.model.as_ref().map(|m| m.doc.model.clone());
        }
        let dir = &self.protocol.doc.model.source()?.dir;
        let text = std::fs::read_to_string(dir.join(crate::discovery::MODEL_FILE)).ok()?;
        brightfield_ossie::read(&text).ok()
    }

    /// The model's tables that have rows to read, while the grid holds one of
    /// them: none while it holds a join's rows, whose spine the rail does not
    /// draw, and none in a window with no model pane.
    fn model_tables_beside_the_grid(&self) -> Vec<String> {
        let Some(model) = self.model.as_ref().filter(|m| m.grid_table.is_some()) else {
            return Vec::new();
        };
        let pane = &model.doc;
        pane.model
            .datasets
            .iter()
            .filter(|d| crate::model_inspector::materialised(&pane.model, &d.name))
            .map(|d| d.name.clone())
            .collect()
    }

    /// The Protocol whose model's table the grid holds, when it holds one.
    fn model_protocol_beside_the_grid(&self) -> Option<&crate::own_files::OwnProtocol> {
        self.model
            .as_ref()
            .filter(|m| m.grid_table.is_some())
            .map(|m| &m.doc.protocol)
    }

    /// **The tables the spine lists for an operation to read**, each with its
    /// columns where they are known and where its rows are read from: the
    /// tables `cx` holds, which are the ones the operation's needs were checked
    /// against (`availability`). A table of the model the grid's table belongs
    /// to is read from its grid copy. The grid's own table is loaded already,
    /// and is read as the loaded table and the steps after it are.
    fn pick_tables(&self, cx: &OperationContext) -> Vec<crate::spine_pick::Listed> {
        let of_model = self.model_file_roots();
        cx.tables
            .iter()
            .map(|(table, columns)| {
                let source = match of_model
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(table))
                {
                    Some((_, grid_copy)) => CandidateSource::ModelTable {
                        grid_copy: grid_copy.clone(),
                    },
                    None => CandidateSource::Step,
                };
                (table.clone(), columns.clone(), source)
            })
            .collect()
    }

    /// Names of tables produced by operator steps in the open Protocol (such as
    /// `sklearn_linear@1` or `model_store@1`), which run on Run rather than in
    /// preview and are bridged into previews via guarded Parquet snapshots once
    /// materialised in the Protocol's DuckDB database.
    fn operator_table_names(&self) -> Vec<String> {
        self.protocol
            .doc
            .model
            .generated()
            .into_iter()
            .flat_map(|g| &g.steps)
            .filter_map(|step| match &step.effect {
                crate::generated::StepEffect::Operator { produces_table, .. } => {
                    produces_table.clone()
                }
                _ => None,
            })
            .collect()
    }

    fn operator_table_snapshot_path(dir: &std::path::Path, table: &str) -> std::path::PathBuf {
        dir.join(crate::model_inspector::GRID_DIR)
            .join(format!("{table}.parquet"))
    }

    fn operator_table_snapshot_is_current(
        dir: &std::path::Path,
        table: &str,
        db_mtime: Option<std::time::SystemTime>,
    ) -> bool {
        let path = Self::operator_table_snapshot_path(dir, table);
        let Ok(meta) = std::fs::metadata(&path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let Ok(copy_mtime) = meta.modified() else {
            return false;
        };
        db_mtime.is_none_or(|db_time| copy_mtime >= db_time)
    }

    /// All operator-produced tables in the open single-file Protocol paired
    /// with their `.grid/<table>.parquet` snapshot paths.
    fn operator_table_file_roots(&self) -> Vec<(String, std::path::PathBuf)> {
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            return Vec::new();
        }
        let Some(source) = self.protocol.doc.model.source() else {
            return Vec::new();
        };
        self.operator_table_names()
            .into_iter()
            .map(|table| {
                let path = Self::operator_table_snapshot_path(&source.dir, &table);
                (table, path)
            })
            .collect()
    }

    /// Operator-produced tables reachable transitively through upstream step
    /// reads starting from `tables` (case-insensitive).
    fn transitive_operator_tables_for(&self, tables: &[String]) -> Vec<String> {
        let operator_tables = self.operator_table_names();
        if operator_tables.is_empty() || tables.is_empty() {
            return Vec::new();
        }
        let steps = self
            .protocol
            .doc
            .model
            .generated()
            .map(|g| g.steps.as_slice())
            .unwrap_or(&[]);
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
        for table in tables {
            if visited.insert(table.to_lowercase()) {
                queue.push_back(table.clone());
            }
        }
        let mut needed: Vec<String> = Vec::new();
        while let Some(table) = queue.pop_front() {
            if let Some(op_name) = operator_tables
                .iter()
                .find(|op| op.eq_ignore_ascii_case(&table))
            {
                if !needed.iter().any(|n| n.eq_ignore_ascii_case(op_name)) {
                    needed.push(op_name.clone());
                }
                continue;
            }
            for step in steps {
                if matches!(
                    step.effect,
                    crate::generated::StepEffect::Operator { .. }
                        | crate::generated::StepEffect::Check { .. }
                        | crate::generated::StepEffect::Command
                ) {
                    continue;
                }
                let produces = crate::generated::step_produced_table(step);
                if step.name.eq_ignore_ascii_case(&table)
                    || produces.is_some_and(|p| p.eq_ignore_ascii_case(&table))
                {
                    for read in &step.reads {
                        if visited.insert(read.to_lowercase()) {
                            queue.push_back(read.clone());
                        }
                    }
                }
            }
        }
        needed
    }

    /// Guarded Parquet snapshots of materialised operator-produced tables in
    /// the open single-file Protocol that are current with the Protocol's
    /// database, handed to [`crate::typed_sql::TypedSource::file_roots`] so previews (such as
    /// `apply-model` over a `model_store@1` or `sklearn_linear@1` table) can
    /// read them without re-running the operator.
    pub(super) fn current_operator_table_file_roots(&self) -> Vec<(String, std::path::PathBuf)> {
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            return Vec::new();
        }
        let Some(source) = self.protocol.doc.model.source() else {
            return Vec::new();
        };
        let dir = &source.dir;
        let running = self.runs_folder(dir);
        let db_mtime = arc::spec::protocol_db_path(dir)
            .ok()
            .and_then(|db| std::fs::metadata(db).ok())
            .and_then(|m| m.modified().ok());
        self.operator_table_names()
            .into_iter()
            .filter_map(|table| {
                let path = Self::operator_table_snapshot_path(dir, &table);
                let ready = Self::operator_table_snapshot_is_current(dir, &table, db_mtime)
                    || (running && path.is_file());
                ready.then_some((table, path))
            })
            .collect()
    }

    /// Best-effort refresh of snapshots for already-materialised operator
    /// tables before opening a spine pick, ignoring unrun tables so they remain
    /// selectable and give an actionable Run prompt if chosen.
    fn refresh_materialised_operator_table_copies(&self) {
        let names = self.operator_table_names();
        for table in names {
            let _ = self.ensure_operator_table_copies(std::slice::from_ref(&table));
        }
    }

    /// Ensure any operator-produced table reachable from `tables` has a current
    /// Parquet snapshot in `.grid/` read from the Protocol's DuckDB database.
    /// Returns an actionable Run message if an operator table has not been
    /// materialised yet.
    fn ensure_operator_table_copies(&self, tables: &[String]) -> Result<(), String> {
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            return Ok(());
        }
        let Some(source) = self.protocol.doc.model.source() else {
            return Ok(());
        };
        let dir = &source.dir;
        let needed = self.transitive_operator_tables_for(tables);
        if needed.is_empty() {
            return Ok(());
        }
        if self.runs_folder(dir) {
            return Err(PICK_AFTER_THE_RUN.to_string());
        }
        let db_path = arc::spec::protocol_db_path(dir)
            .map_err(|_| format!("Run the Protocol first so {} is built.", needed[0]))?;
        if !db_path.is_file() {
            return Err(format!(
                "Run the Protocol first so {} is built before previewing it.",
                needed[0]
            ));
        }
        let db_mtime = std::fs::metadata(&db_path)
            .ok()
            .and_then(|m| m.modified().ok());
        for table in needed {
            if Self::operator_table_snapshot_is_current(dir, &table, db_mtime) {
                continue;
            }
            let gate = brightfield_engine::ProtocolDbGate::for_db(&db_path);
            self.step_loss.give_way();
            let _attach = gate.lock_attach();
            if gate.is_run_active() {
                return Err(PICK_AFTER_THE_RUN.to_string());
            }
            let Some(_lock) = crate::own_files::try_protocol_database_lock(dir) else {
                return Err(PICK_AFTER_THE_RUN.to_string());
            };
            let quoted = format!("\"{}\"", table.replace('"', "\"\""));
            let sql = format!("SELECT * FROM {quoted}");
            crate::model_inspector::snapshot(dir, &table, &sql).map_err(|_| {
                format!("Run the Protocol first so {table} is built before previewing it.")
            })?;
        }
        Ok(())
    }

    /// Refresh snapshots for operator-produced tables reachable from `tables`
    /// with the same run-in-progress deferral and [`COPY_AGAIN_AFTER`] retry
    /// cooldown as [`Self::ensure_model_grid_copies_status`].
    fn ensure_operator_table_copies_status(&self, tables: &[String]) -> ModelCopiesStatus {
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            return ModelCopiesStatus::Ready;
        }
        let Some(source) = self.protocol.doc.model.source() else {
            return ModelCopiesStatus::Ready;
        };
        let needed = self.transitive_operator_tables_for(tables);
        if needed.is_empty() {
            return ModelCopiesStatus::Ready;
        }
        let dir = &source.dir;
        let running = self.runs_folder(dir);
        let db_path = arc::spec::protocol_db_path(dir).ok();
        let db_mtime = db_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        let mut waiting_for_copy = false;
        let mut first_error: Option<String> = None;
        for table in needed {
            let path = Self::operator_table_snapshot_path(dir, &table);
            if Self::operator_table_snapshot_is_current(dir, &table, db_mtime) {
                continue;
            }
            if running {
                self.operation
                    .copy_due
                    .set(Some(std::time::Instant::now() + COPY_AGAIN_AFTER));
                waiting_for_copy = true;
                continue;
            }
            let mut tried = self.operation.copies_tried.borrow_mut();
            let waiting = tried
                .get(&path)
                .map(|(at, err)| (*at + COPY_AGAIN_AFTER, err.clone()))
                .filter(|(due, _)| *due > std::time::Instant::now());
            if let Some((due, last_err)) = waiting {
                self.operation.copy_due.set(Some(due));
                if let Some(err) = last_err {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                } else {
                    waiting_for_copy = true;
                }
                continue;
            }
            let now = std::time::Instant::now();
            tried.insert(path.clone(), (now, None));
            drop(tried);
            let Some(db_path) = db_path.as_ref().filter(|p| p.is_file()) else {
                let err =
                    format!("Run the Protocol first so {table} is built before previewing it.");
                self.operation
                    .copies_tried
                    .borrow_mut()
                    .insert(path, (now, Some(err.clone())));
                self.operation.copy_due.set(Some(now + COPY_AGAIN_AFTER));
                if first_error.is_none() {
                    first_error = Some(err);
                }
                continue;
            };
            let gate = brightfield_engine::ProtocolDbGate::for_db(db_path);
            self.step_loss.give_way();
            let _attach = gate.lock_attach();
            if gate.is_run_active() {
                self.operation.copy_due.set(Some(now + COPY_AGAIN_AFTER));
                waiting_for_copy = true;
                continue;
            }
            let Some(_lock) = crate::own_files::try_protocol_database_lock(dir) else {
                self.operation.copy_due.set(Some(now + COPY_AGAIN_AFTER));
                waiting_for_copy = true;
                continue;
            };
            let quoted = format!("\"{}\"", table.replace('"', "\"\""));
            let sql = format!("SELECT * FROM {quoted}");
            if crate::model_inspector::snapshot(dir, &table, &sql).is_err() {
                let err =
                    format!("Run the Protocol first so {table} is built before previewing it.");
                self.operation
                    .copies_tried
                    .borrow_mut()
                    .insert(path, (now, Some(err.clone())));
                self.operation.copy_due.set(Some(now + COPY_AGAIN_AFTER));
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
        if let Some(err) = first_error {
            ModelCopiesStatus::Failed(err)
        } else if waiting_for_copy {
            ModelCopiesStatus::Waiting
        } else {
            ModelCopiesStatus::Ready
        }
    }

    /// **The model's tables a preview over the grid's table can read**, each
    /// with the grid copy it is loaded from: every table of the model that has
    /// rows, other than the one the grid holds, which is the preview's root.
    /// None unless the grid holds a table of a model.
    ///
    /// A preview loads the ones it reads and no other
    /// ([`crate::generated::with_file_roots`]). Which tables a step reads is
    /// the step's own record, so a step saved in an earlier session loads the
    /// same tables as one kept in this one.
    pub(super) fn model_file_roots(&self) -> Vec<(String, std::path::PathBuf)> {
        let Some(protocol) = self.model_protocol_beside_the_grid() else {
            return Vec::new();
        };
        let in_grid = self
            .model
            .as_ref()
            .and_then(|m| m.grid_table.clone())
            .unwrap_or_default();
        self.model_tables_beside_the_grid()
            .into_iter()
            .filter(|table| !table.eq_ignore_ascii_case(&in_grid))
            .map(|table| {
                let path = crate::own_files::grid_copy_path(protocol, &table);
                (table, path)
            })
            .collect()
    }

    /// Whether a run this window started is writing the database of the model
    /// whose table the grid holds. arc runs each step in a process of its own,
    /// so the database is free between two steps, and a read that opened it
    /// then would hold the lock the next step needs and fail the run. While this
    /// is true the spine opens no pick
    /// (`a_pick_over_a_models_tables_waits_for_the_run_to_end` in
    /// `tests/spine_beside_the_model.rs`). A take copies no table then, and a
    /// step's preview writes no grid copy.
    fn model_database_is_being_run(&self) -> bool {
        self.model_protocol_beside_the_grid()
            .is_some_and(|protocol| self.runs_folder(&protocol.dir))
    }

    /// [`Self::model_file_roots`], without each table whose grid copy the
    /// folder lacks or holds from before the Protocol's database last changed:
    /// what a read made off the frame, which cannot write a copy, may load.
    /// While a run this window started is writing the database, an existing
    /// copy on disk is kept so stored profiles and previews stay intact until
    /// the run lands.
    pub(super) fn current_model_file_roots(&self) -> Vec<(String, std::path::PathBuf)> {
        let Some(protocol) = self.model_protocol_beside_the_grid() else {
            return Vec::new();
        };
        let running = self.model_database_is_being_run();
        let database = crate::own_files::database_changed(protocol);
        self.model_file_roots()
            .into_iter()
            .filter(|(table, path)| {
                crate::own_files::grid_copy_is_current(protocol, table, database)
                    || (running && path.is_file())
            })
            .collect()
    }

    /// **`chain`, with the model's tables its steps read loaded ahead of it**,
    /// each from its grid copy. A copy the folder lacks, or one older than the
    /// Protocol's database, is written now: a step that reads a model's table
    /// may have been kept in an earlier session, and a run since may have
    /// replaced the table's rows. No copy is written while a run this window
    /// started is writing that database. A copy that could not be written is tried
    /// again after [`COPY_AGAIN_AFTER`], and until then the preview says what
    /// DuckDB says of the file.
    pub(super) fn chain_over_model_tables(
        &self,
        root_table: &str,
        steps: &[crate::generated::GeneratedStep],
        chain: Vec<(String, brightfield_engine::PreviewOp)>,
    ) -> Vec<(String, brightfield_engine::PreviewOp)> {
        let model_roots = self.model_file_roots();
        let op_roots = self.operator_table_file_roots();
        let mut roots = model_roots.clone();
        for (table, path) in &op_roots {
            if !roots.iter().any(|(t, _)| t.eq_ignore_ascii_case(table)) {
                roots.push((table.clone(), path.clone()));
            }
        }
        if roots.is_empty() {
            return chain;
        }
        let chain = crate::generated::with_file_roots(root_table, steps, chain, &[], &roots);
        let mut needed_model = Vec::new();
        let mut needed_op = Vec::new();
        for (table, op) in &chain {
            let brightfield_engine::PreviewOp::ReadFile { path, .. } = op else {
                continue;
            };
            if model_roots
                .iter()
                .any(|(name, copy)| name == table && copy == path)
            {
                needed_model.push(table.clone());
            } else if op_roots
                .iter()
                .any(|(name, copy)| name == table && copy == path)
            {
                needed_op.push(table.clone());
            }
        }
        if !needed_model.is_empty() {
            let _ = self.ensure_model_grid_copies_status(&needed_model);
        }
        if !needed_op.is_empty() {
            let _ = self.ensure_operator_table_copies_status(&needed_op);
        }
        chain
    }

    /// Clear the retry cooldown for refreshing model table grid copies, called after a run lands
    /// so stale copies refresh on the next frame instead of waiting out [`COPY_AGAIN_AFTER`].
    pub(super) fn clear_model_copy_cooldown(&self) {
        self.operation.copies_tried.borrow_mut().clear();
        self.operation.copy_due.set(None);
    }

    /// Ensure the model and operator tables read by `table`'s preview chain
    /// have current grid copies before a preview-backed read (such as the
    /// inspector's column profile) runs against [`Self::typed_source`].
    pub(super) fn ensure_model_copies_for_table(&self, table: &str) -> ModelCopiesStatus {
        let model = &self.protocol.doc.model;
        let Some(generated) = model.generated() else {
            return ModelCopiesStatus::Ready;
        };
        let label = table.to_lowercase();
        let Some(step) = crate::generated::find_step_for_label(&generated.steps, &label, |s| {
            model.is_typed(&s.name)
        }) else {
            return ModelCopiesStatus::Ready;
        };
        let Some(chain) = crate::generated::preview_chain(generated, &step.name) else {
            return ModelCopiesStatus::Ready;
        };
        let model_roots = self.model_file_roots();
        let op_roots = self.operator_table_file_roots();
        let mut roots = model_roots.clone();
        for (t, path) in &op_roots {
            if !roots.iter().any(|(name, _)| name.eq_ignore_ascii_case(t)) {
                roots.push((t.clone(), path.clone()));
            }
        }
        if roots.is_empty() {
            return ModelCopiesStatus::Ready;
        }
        let with_roots = crate::generated::with_file_roots(
            &generated.root_table,
            &generated.steps,
            chain,
            &[],
            &roots,
        );
        let mut needed_model = Vec::new();
        let mut needed_op = Vec::new();
        for (name, op) in &with_roots {
            let brightfield_engine::PreviewOp::ReadFile { path, .. } = op else {
                continue;
            };
            if model_roots
                .iter()
                .any(|(root_name, copy)| root_name == name && copy == path)
            {
                needed_model.push(name.clone());
            } else if op_roots
                .iter()
                .any(|(root_name, copy)| root_name == name && copy == path)
            {
                needed_op.push(name.clone());
            }
        }
        let model_status = if needed_model.is_empty() {
            ModelCopiesStatus::Ready
        } else {
            self.ensure_model_grid_copies_status(&needed_model)
        };
        let op_status = if needed_op.is_empty() {
            ModelCopiesStatus::Ready
        } else {
            self.ensure_operator_table_copies_status(&needed_op)
        };
        match (model_status, op_status) {
            (ModelCopiesStatus::Failed(err), _) | (_, ModelCopiesStatus::Failed(err)) => {
                ModelCopiesStatus::Failed(err)
            }
            (ModelCopiesStatus::Waiting, _) | (_, ModelCopiesStatus::Waiting) => {
                ModelCopiesStatus::Waiting
            }
            (ModelCopiesStatus::Ready, ModelCopiesStatus::Ready) => ModelCopiesStatus::Ready,
        }
    }

    /// Ensure model tables in `tables` beside the grid have current grid
    /// copies, applying the same run-in-progress deferral and
    /// [`COPY_AGAIN_AFTER`] retry cooldown as [`Self::chain_over_model_tables`].
    /// Returns `true` when the needed model table copies are current and ready.
    fn ensure_model_grid_copies(&self, tables: &[String]) -> bool {
        matches!(
            self.ensure_model_grid_copies_status(tables),
            ModelCopiesStatus::Ready
        )
    }

    /// [`Self::ensure_model_grid_copies`], distinguishing a deferral for an
    /// in-flight run from a copy failure so callers can surface errors rather
    /// than staying on a reading state indefinitely.
    fn ensure_model_grid_copies_status(&self, tables: &[String]) -> ModelCopiesStatus {
        let Some(protocol) = self.model_protocol_beside_the_grid() else {
            return ModelCopiesStatus::Ready;
        };
        let roots = self.model_file_roots();
        if roots.is_empty() {
            return ModelCopiesStatus::Ready;
        }
        let running = self.model_database_is_being_run();
        let mut database: Option<Option<std::time::SystemTime>> = None;
        let mut waiting_for_copy = false;
        let mut first_error: Option<String> = None;
        for table in tables {
            let Some((model_name, path)) = roots
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(table))
            else {
                continue;
            };
            let database =
                *database.get_or_insert_with(|| crate::own_files::database_changed(protocol));
            if crate::own_files::grid_copy_is_current(protocol, model_name, database) {
                continue;
            }
            if running {
                self.operation
                    .copy_due
                    .set(Some(std::time::Instant::now() + COPY_AGAIN_AFTER));
                waiting_for_copy = true;
                continue;
            }
            let mut tried = self.operation.copies_tried.borrow_mut();
            let waiting = tried
                .get(path)
                .map(|(at, err)| (*at + COPY_AGAIN_AFTER, err.clone()))
                .filter(|(due, _)| *due > std::time::Instant::now());
            if let Some((due, last_err)) = waiting {
                self.operation.copy_due.set(Some(due));
                if let Some(err) = last_err {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                } else {
                    waiting_for_copy = true;
                }
                continue;
            }
            let now = std::time::Instant::now();
            tried.insert(path.clone(), (now, None));
            drop(tried);
            if let Err(err) = crate::own_files::grid_copy(protocol, model_name) {
                self.operation
                    .copies_tried
                    .borrow_mut()
                    .insert(path.clone(), (now, Some(err.clone())));
                self.operation.copy_due.set(Some(now + COPY_AGAIN_AFTER));
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
        if let Some(err) = first_error {
            ModelCopiesStatus::Failed(err)
        } else if waiting_for_copy {
            ModelCopiesStatus::Waiting
        } else {
            ModelCopiesStatus::Ready
        }
    }

    /// **Open the spine's pick for `spec`**: the rail takes the keys, with its
    /// focus ring, and lists the tables the operation can read. Whether it
    /// opened; a Protocol with no other table says so and opens nothing.
    fn open_pick(
        &mut self,
        ctx: &egui::Context,
        spec: &'static OperationUi,
        (start, role): (Start, &'static str),
        column: Option<String>,
        description: &OperationDescription,
        cx: &OperationContext,
    ) -> bool {
        // A model's tables are read from the Protocol's database, which a run under way
        // is writing.
        if self.model_database_is_being_run() {
            self.say_operation(ctx, PICK_AFTER_THE_RUN.to_string());
            return false;
        }
        let front = cx.in_front.clone().unwrap_or_default();
        self.refresh_materialised_operator_table_copies();
        let tables = self.pick_tables(cx);
        let copies = self.model_protocol_beside_the_grid().cloned();
        let relationships: Vec<(String, String)> = self
            .relationship_model()
            .map(|model| {
                model
                    .relationships
                    .iter()
                    .map(|r| (r.from.clone(), r.to.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let found = crate::spine_pick::candidates(&tables, &front.table, &relationships);
        if found.is_empty() {
            self.say_operation(
                ctx,
                operation_ui::open::sentence(spec, Need::Condition(Condition::AnotherTable)),
            );
            return false;
        }
        let list = description
            .reads
            .iter()
            .find(|r| r.name == role)
            .is_some_and(|r| r.list);
        let mut pick = SpinePick::new(role, list, &front.table, column.as_deref(), found);
        if operation_ui::open::needs(spec)
            .iter()
            .any(|r| r.need == Need::Condition(Condition::AnotherTableSharingAColumn))
        {
            pick = pick.matching_columns(&front.columns);
            if pick.none_shares_a_column() {
                self.say_operation(ctx, no_matching_table(spec));
                return false;
            }
        }
        let wake = ctx.clone();
        let columns = crate::spine_pick::read_columns(
            self.typed_source(None),
            copies,
            pick.candidates(),
            self.charts.doc.preview_hooks().clone(),
            move || wake.request_repaint(),
        );
        // The band's line is the pick's now: a sentence said by an earlier
        // ask, as while arc's description was on its way, is over.
        self.operation.said = None;
        let rail = PaneKey::new(crate::protocol::OUTLINE);
        let focus_before = self.focused_pane();
        self.ws_mut().set_focus(rail);
        let width_before = self.spine_width;
        if self.spine_width != crate::spine::SpineWidth::List {
            self.set_spine_width(crate::spine::SpineWidth::List);
        }
        self.operation.picking = Some(Picking {
            target: PickingTarget::Operation { spec, start },
            column,
            pick,
            columns,
            focus_before,
            width_before,
            began_over: self.canvas_holds().clone(),
        });
        ctx.request_repaint();
        true
    }

    /// Open the spine pick for a `Spine`-scoped packaged operator slot.
    fn open_operator_pick(
        &mut self,
        ctx: &egui::Context,
        slot: &'static crate::operator_ui::OperatorUi,
        extra_role: &'static str,
        description: &crate::operation::OperatorDescription,
        cx: &OperationContext,
    ) -> bool {
        if self.model_database_is_being_run() {
            self.say_operation(ctx, PICK_AFTER_THE_RUN.to_string());
            return false;
        }
        let front = cx.in_front.clone().unwrap_or_default();
        self.refresh_materialised_operator_table_copies();
        let tables = self.pick_tables(cx);
        let copies = self.model_protocol_beside_the_grid().cloned();
        let relationships: Vec<(String, String)> = self
            .relationship_model()
            .map(|model| {
                model
                    .relationships
                    .iter()
                    .map(|r| (r.from.clone(), r.to.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let found = crate::spine_pick::candidates(&tables, &front.table, &relationships);
        if found.is_empty() {
            self.say_operation(
                ctx,
                format!(
                    "{} needs a second table in this Protocol.",
                    crate::operator_ui::title(slot.op_name)
                ),
            );
            return false;
        }
        let list = description
            .with_schema
            .pointer(&format!("/properties/{extra_role}/type"))
            .and_then(serde_json::Value::as_str)
            == Some("array")
            || description
                .reads
                .iter()
                .find(|r| r.name == extra_role || r.name.starts_with(&format!("{extra_role}.")))
                .is_some_and(|r| r.list);
        let pick = SpinePick::new(
            extra_role,
            list,
            &front.table,
            front.cursor_column.as_deref(),
            found,
        );
        let wake = ctx.clone();
        let columns = crate::spine_pick::read_columns(
            self.typed_source(None),
            copies,
            pick.candidates(),
            self.charts.doc.preview_hooks().clone(),
            move || wake.request_repaint(),
        );
        self.operation.said = None;
        let rail = PaneKey::new(crate::protocol::OUTLINE);
        let focus_before = self.focused_pane();
        self.ws_mut().set_focus(rail);
        let width_before = self.spine_width;
        if self.spine_width != crate::spine::SpineWidth::List {
            self.set_spine_width(crate::spine::SpineWidth::List);
        }
        self.operation.picking = Some(Picking {
            target: PickingTarget::Operator { slot },
            column: front.cursor_column,
            pick,
            columns,
            focus_before,
            width_before,
            began_over: self.canvas_holds().clone(),
        });
        ctx.request_repaint();
        true
    }

    /// The spine's pick, while it is open.
    #[must_use]
    pub fn spine_pick(&self) -> Option<&SpinePick> {
        self.operation.picking.as_ref().map(|p| &p.pick)
    }

    /// **Close the spine's pick and begin nothing**: the keys go back to the
    /// pane that held them, and the rail is put away again if it was.
    fn end_pick(&mut self, ctx: &egui::Context) {
        let Some(picking) = self.operation.picking.take() else {
            return;
        };
        let rail = PaneKey::new(crate::protocol::OUTLINE);
        // The keys go back only if the rail still holds them: a press on
        // another pane since has already said where they go.
        if self.focused_pane() == Some(rail) {
            self.ws_mut().clear_focus();
            if let Some(before) = picking.focus_before {
                self.ws_mut().set_focus(before);
            }
        }
        if self.spine_width == crate::spine::SpineWidth::List
            && picking.width_before != crate::spine::SpineWidth::List
        {
            self.set_spine_width(picking.width_before);
        }
        self.protocol.doc.spine_pick = None;
        ctx.request_repaint();
    }

    /// **Take the picked tables and begin the operation with them**: the added
    /// tables in order, or the one under the cursor. A table whose columns are
    /// still being read is not taken yet, and the status band says to press
    /// Enter again; the operation's `begin` is handed each table with its
    /// columns.
    fn take_pick(&mut self, ctx: &egui::Context) {
        let Some(picking) = self.operation.picking.as_mut() else {
            return;
        };
        let tables = picking.pick.would_take();
        if let Some(dimmed) = tables
            .iter()
            .find(|table| picking.pick.candidate(table).is_some_and(|c| c.disjoint))
        {
            if let Some(spec) = picking.target.operation_spec() {
                let why = shares_no_column(spec, dimmed, picking.pick.in_front());
                self.say_operation(ctx, why);
                return;
            }
        }
        if let Some(waiting) = tables
            .iter()
            .find(|table| picking.pick.columns_of(table).is_none())
        {
            let why =
                format!("Still reading {waiting}'s columns: press Enter again once they are read.");
            self.say_operation(ctx, why);
            return;
        }
        let taken: Vec<Taken> = tables
            .into_iter()
            .map(|table| {
                let columns = picking
                    .pick
                    .columns_of(&table)
                    .map(<[String]>::to_vec)
                    .unwrap_or_default();
                (table, columns)
            })
            .collect();
        let from_model: Vec<(String, std::path::PathBuf)> = taken
            .iter()
            .filter_map(|(table, _)| match &picking.pick.candidate(table)?.source {
                CandidateSource::ModelTable { grid_copy } => {
                    Some((table.clone(), grid_copy.clone()))
                }
                CandidateSource::Step => None,
            })
            .collect();
        let op_target = match picking.target {
            PickingTarget::Operation { spec, start } => Ok((spec, start, picking.column.clone())),
            PickingTarget::Operator { slot } => Err(slot),
        };
        if !from_model.is_empty() && self.model_database_is_being_run() {
            self.say_operation(ctx, PICK_AFTER_THE_RUN.to_string());
            return;
        }
        // A model's table is read from a copy of its rows, written afresh now for the
        // tables taken and no other, as opening a table's grid writes its own.
        if let Some(protocol) = self.model_protocol_beside_the_grid().cloned() {
            for (table, _) in &from_model {
                if let Err(why) = crate::own_files::grid_copy(&protocol, table) {
                    self.say_operation(ctx, format!("{table} could not be read: {why}"));
                    return;
                }
            }
        }
        self.end_pick(ctx);
        match op_target {
            Ok((spec, start, column)) => {
                self.start_operation_taking(ctx, spec, start, column, Some(taken), None);
            }
            Err(slot) => {
                self.start_operator_taking(slot, ctx, Some(taken), None);
            }
        }
    }

    /// **The spine pick's keys**, ahead of every other handler: `j` and `k`,
    /// and the arrows, move the cursor a table; `Space` adds the table under it
    /// to a list; `Enter` takes; `Esc` backs out. Each binding comes off the
    /// registry's SpinePick context, so the keys the status band names are the
    /// keys that act. A key is consumed whether or not the cursor could move,
    /// so a move off the list's end does not fall through to another pane's
    /// verb.
    pub(super) fn spine_pick_keys(&mut self, ctx: &egui::Context) {
        if self.operation.picking.is_none()
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
        {
            return;
        }
        for (token, longname) in spine_pick_bindings() {
            if !consume_pick_token(ctx, token) {
                continue;
            }
            self.answered(longname);
            // A sentence said by the key before stays until this one.
            self.operation.said = None;
            match longname {
                "take-picked-table" => {
                    self.take_pick(ctx);
                    return;
                }
                "back-out-of-pick" => {
                    self.end_pick(ctx);
                    return;
                }
                _ => {}
            }
            let Some(picking) = self.operation.picking.as_mut() else {
                return;
            };
            match longname {
                "pick-next-table" => picking.pick.next(),
                "pick-previous-table" => picking.pick.previous(),
                "add-table-to-pick" if !picking.pick.add() => {
                    let pick = &picking.pick;
                    let why = if pick.list() {
                        // A list's add fails only on a dimmed table.
                        pick.under_cursor().filter(|c| c.disjoint).and_then(|c| {
                            picking
                                .target
                                .operation_spec()
                                .map(|spec| shares_no_column(spec, &c.table, pick.in_front()))
                        })
                    } else {
                        Some(format!(
                            "{} reads one table: press Enter to take the one under the cursor.",
                            picking.target.title()
                        ))
                    };
                    if let Some(why) = why {
                        self.say_operation(ctx, why);
                    }
                }
                _ => {}
            }
            ctx.request_repaint();
        }
    }

    /// **The spine pick's frame**: the columns read since the last are noted,
    /// a click on a table's row puts the cursor on it (or, on the table
    /// already under the cursor, takes it), and the spine is told
    /// what to show. The pick closes, beginning nothing, once the grid it
    /// opened over is no longer on the canvas, another pane has taken the keys
    /// or the rail has been put away: its keys are the rail's, and the table
    /// it is for is that grid's.
    fn spine_pick_frame(&mut self, ctx: &egui::Context) {
        let clicked = self.protocol.doc.take_spine_pick_click();
        let Some(picking) = self.operation.picking.as_mut() else {
            self.protocol.doc.spine_pick = None;
            return;
        };
        for (table, columns) in picking.columns.poll() {
            picking.pick.set_columns(&table, columns);
            ctx.request_repaint();
        }
        // Once every table's columns are read and none matches the table in front's,
        // there is nothing to pick.
        if picking.pick.none_shares_a_column() {
            if let Some(spec) = picking.target.operation_spec() {
                let why = no_matching_table(spec);
                self.end_pick(ctx);
                self.say_operation(ctx, why);
                return;
            }
        }
        // A click on the table already under the cursor takes it, as Enter does; a click on
        // another puts the cursor there.
        let mut take = false;
        if let Some(table) = clicked {
            take = picking
                .pick
                .under_cursor()
                .is_some_and(|c| c.table.eq_ignore_ascii_case(&table));
            if !take {
                picking.pick.put_cursor_on(&table);
            }
        }
        let began_over = picking.began_over.clone();
        let moved = began_over != *self.canvas_holds()
            || self.graph_on_canvas()
            || self.charts.doc.foot_asking().is_some()
            || self.focused_pane() != Some(PaneKey::new(crate::protocol::OUTLINE))
            // A rail outside List width draws no spine list: the pick's keys
            // would act on a cursor that is not on screen.
            || self.spine_width != crate::spine::SpineWidth::List;
        if moved {
            self.end_pick(ctx);
            return;
        }
        if take {
            self.take_pick(ctx);
            if self.operation.picking.is_none() {
                self.protocol.doc.spine_pick_took_on_click = true;
                return;
            }
        }
        let Some(picking) = self.operation.picking.as_ref() else {
            return;
        };
        let pick = &picking.pick;
        self.protocol.doc.spine_pick = Some(crate::protocol::SpinePickRows {
            in_front: pick.in_front().to_string(),
            candidates: pick
                .candidates()
                .iter()
                .map(|c| (c.table.clone(), c.trail()))
                .collect(),
            dimmed: pick
                .candidates()
                .iter()
                .filter(|c| c.disjoint)
                .map(|c| c.table.clone())
                .collect(),
            cursor: pick.under_cursor().map(|c| c.table.clone()),
            added: pick.added().to_vec(),
        });
    }

    /// The status band's line while the spine picks: the operation, and the
    /// pick's five keys as the registry binds them.
    fn spine_pick_status(&self) -> Option<String> {
        let picking = self.operation.picking.as_ref()?;
        Some(format!(
            "{}: pick a table in the sidebar \u{b7} {} next \u{b7} {} previous \u{b7} {} add to a list \u{b7} {} take \u{b7} {} back",
            picking.target.title(),
            pick_keys_of("pick-next-table"),
            pick_keys_of("pick-previous-table"),
            pick_keys_of("add-table-to-pick"),
            pick_keys_of("take-picked-table"),
            pick_keys_of("back-out-of-pick"),
        ))
    }

    /// Start a run of the current Protocol so a filter or sort asked on an
    /// unrun recorded step's preview opens on the run's real table once it
    /// lands. Answers whether the run started.
    pub(super) fn start_run_for_foot_field(
        &mut self,
        ctx: &egui::Context,
        field: FootField,
        column: Option<String>,
        row: Option<u64>,
    ) -> bool {
        let Some(dir) = self.protocol.doc.model.source().map(|s| s.dir.clone()) else {
            return false;
        };
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = self.canvas_holds().clone()
        else {
            return false;
        };
        let protocol = self.protocol.doc.model.protocol.clone();
        let step_label = self
            .protocol
            .doc
            .model
            .label_of(&node)
            .unwrap_or(&node)
            .to_string();
        self.pending_foot_ask = Some(PendingFootAsk {
            dir,
            node,
            field,
            column,
            row,
            ready: false,
        });
        // Run the folder as it stands on disk so filtering or sorting an unrun
        // recorded step never silently commits unrelated pending edits into the
        // manifest.
        if !self.run_as_it_stands(ctx) {
            self.pending_foot_ask = None;
            return false;
        }
        let verb = match field {
            FootField::Where => "filter",
            FootField::OrderBy => "sort",
        };
        self.say_operation(
            ctx,
            format!("Running {protocol} to {verb} {step_label}\u{2026}"),
        );
        ctx.request_repaint();
        true
    }

    /// Handle a pointer click on the read-only `where` or `order by` box of a
    /// step's preview band: on a recorded unrun step in a runnable Protocol,
    /// start a run to materialise its table and open that field on it;
    /// otherwise raise the preview's status-band offer.
    pub(super) fn handle_preview_foot_click(&mut self, ctx: &egui::Context, field: FootField) {
        if self.refuse_if_join_subgrid_readonly(ctx, "filter or sort rows") {
            return;
        }
        let runnable = self
            .operation_context()
            .in_front
            .as_ref()
            .is_some_and(|front| front.runnable_step);
        if runnable {
            self.start_run_for_foot_field(ctx, field, None, None);
        } else {
            self.charts.doc.preview_refuses_ask();
            ctx.request_repaint();
        }
    }

    /// Once the run triggered by filtering or sorting an unrun recorded step
    /// has landed and the window holds that step's real table, open the
    /// requested foot field on it (never on a preview).
    pub(super) fn settle_pending_foot_ask(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.pending_foot_ask.as_ref() else {
            return;
        };
        let same_dir = self
            .protocol
            .doc
            .model
            .source()
            .is_some_and(|s| s.dir == ask.dir);
        let same_node = matches!(
            &self.canvas_holds,
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } if node == &ask.node
        );
        if !same_dir || !same_node {
            self.pending_foot_ask = None;
            return;
        }
        if !ask.ready {
            if !self.run_in_progress()
                && !self.runs_folder(&ask.dir)
                && !self.node_preview.runs_in(&ask.dir)
            {
                self.pending_foot_ask = None;
            }
            return;
        }
        if self.unreached.as_ref() == Some(&ask.node)
            || self.move_refused.as_ref() == Some(&ask.node)
            || self.preview_request().is_some()
        {
            self.pending_foot_ask = None;
            return;
        }
        if self.protocol.doc.model.table() != Some(&ask.node)
            || self.charts.doc.grid_preview().is_some()
            || self.charts.doc.live_dashboard().is_none()
            || self.charts.doc.grid_foot().columns.is_empty()
        {
            ctx.request_repaint();
            return;
        }
        let Some(ask) = self.pending_foot_ask.take() else {
            return;
        };
        self.operation.said = None;
        self.operation.said_now = false;
        let total_rows = self.charts.doc.grid_drawn().map_or(0, |d| d.rows);
        let col_idx = ask.column.as_deref().and_then(|target| {
            let cols = &self.charts.doc.grid_foot().columns;
            cols.iter()
                .position(|c| c == target)
                .or_else(|| cols.iter().position(|c| c.eq_ignore_ascii_case(target)))
        });
        if let (Some(col), true) = (col_idx, total_rows > 0) {
            let row = ask.row.unwrap_or(0).min(total_rows - 1);
            self.charts.doc.grid_cursor = Some(crate::data_grid::GridCursor { row, col });
        }
        let target_column = col_idx.and(ask.column.as_deref());
        let asked = self.charts.doc.ask_foot_field(ask.field, target_column);
        if asked {
            self.open_rail_on_operation();
        }
        ctx.request_repaint();
    }

    /// Propagate a freshly polled `DraftReads` answer, refusal, or initial
    /// `join-tables` key proposal onto the open making and `patch-rows` state.
    /// Called from both `poll` and `finish_operation_reads` so headless tests
    /// see the exact same state as a live frame.
    fn apply_polled_draft_answer(&mut self) {
        if self.apply_pending_join_proposal() {
            self.send_draft();
        }
        self.operation.answers += 1;
        let (answer, refusal) = match &self.operation.reads {
            Some(reads) => (
                reads.current().cloned(),
                reads.refusal().map(str::to_string),
            ),
            None => (None, None),
        };
        let (join_profile, join_subgrid) = answer
            .as_ref()
            .map(|a| (a.join_profile.clone(), a.join_subgrid.clone()))
            // A draft refused outright has no answer to carry the reason.
            .unwrap_or_else(|| (refusal.clone().map(Err), None));
        if let Some(making) = self.charts.doc.making_mut() {
            let base_table = making.draft.on.clone();
            if let Some(patch) = making.patch.as_mut() {
                if let Some(ans) = answer.as_ref() {
                    for col in &ans.page.columns {
                        if let Some(storage) = col
                            .storage
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            patch
                                .column_types
                                .entry(col.name.clone())
                                .or_insert_with(|| storage.to_string());
                        }
                    }
                    if patch.mode == operation_ui::patch_rows::PatchMode::Grid {
                        patch.apply_preview_answer(
                            base_table.as_deref(),
                            ans.rows,
                            &self.operation.patch_sent_insert_ids,
                            ans.unread.as_deref(),
                            self.operation.patch_guard_sent,
                        );
                    }
                } else if let Some(why) = refusal.as_deref() {
                    if patch.mode == operation_ui::patch_rows::PatchMode::Grid
                        && why.contains("patch-rows: key (")
                    {
                        patch.key_uniqueness_error = Some(why.to_string());
                        patch.verified_unique_keys = None;
                    }
                }
            }
            making.answer = answer;
        }
        self.apply_join_draft_answer(join_profile, join_subgrid);
    }

    /// Draw frames' worth of the operation's reads until the draft as it
    /// stands is answered or refused, for at most `patience`. Whether it
    /// settled.
    #[doc(hidden)]
    pub fn finish_operation_reads(&mut self, patience: std::time::Duration) -> bool {
        let until = std::time::Instant::now() + patience;
        loop {
            self.send_draft();
            let Some(reads) = &mut self.operation.reads else {
                return true;
            };
            if reads.poll() {
                self.apply_polled_draft_answer();
            }
            let Some(reads) = &self.operation.reads else {
                return true;
            };
            if reads.settled() {
                return true;
            }
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The open `check:` step form, if any.
    #[must_use]
    pub fn making_check(&self) -> Option<&crate::check_form::MakingCheck> {
        self.charts.doc.making_check()
    }

    /// Mutable access to the open `check:` step form, if any.
    pub fn making_check_mut(&mut self) -> Option<&mut crate::check_form::MakingCheck> {
        self.charts.doc.making_check_mut()
    }

    /// Step and table names already taken in the Protocol, kept typed steps,
    /// and waiting chart steps (including any stashed behind a draft).
    pub(super) fn taken_step_names(&self) -> BTreeSet<String> {
        let model = &self.protocol.doc.model;
        let mut taken: BTreeSet<String> = model
            .generated()
            .map(|g| g.steps.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        taken.extend(model.step_names());
        taken.extend(model.source().map(|s| s.name.clone()));
        taken.extend(self.charts.doc.typed_steps().iter().map(|s| s.name.clone()));
        taken.extend(
            self.charts
                .doc
                .waiting_steps()
                .iter()
                .map(|s| s.name.clone()),
        );
        if let Some(stash) = self.charts.draft_stash.as_ref() {
            taken.extend(stash.waiting_step_names().map(ToOwned::to_owned));
        }
        taken
    }

    /// **Open the check form in the inspector's Operation section** for the
    /// table in front in the grid. Answers whether it opened; when it could
    /// not, [`Self::operation_said`] holds the unmet-need sentence.
    pub fn start_check_form(&mut self, ctx: &egui::Context) -> bool {
        if self.refuse_if_join_subgrid_readonly(ctx, "add a check") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the check runs on the full joined table.",
            );
        }
        self.close_open_forms(ctx);

        let cx = self.operation_context();
        let situation = self.situation_of(&cx, None);
        if let Some(verb) = brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == crate::check_form::ADD_CHECK_VERB)
        {
            if let Availability::Missing(why) = operation_ui::verb_availability(verb, &situation) {
                self.say_operation(ctx, why);
                return false;
            }
        }
        let Some(front) = cx.in_front.clone() else {
            self.say_operation(
                ctx,
                "Add a check needs a table's rows in the grid.".to_string(),
            );
            return false;
        };
        let Some(source) = self.typed_source(None) else {
            self.say_operation(
                ctx,
                "Add a check needs a Protocol to record into.".to_string(),
            );
            return false;
        };
        let mut names = vec![front.table.clone()];
        if let Some(col) = &front.cursor_column {
            names.push(col.clone());
        }
        let spelled = self.quoted_columns(&names);
        let quote = |name: &str| {
            spelled
                .get(name)
                .cloned()
                .unwrap_or_else(|| format!("\"{}\"", name.replace('"', "\"\"")))
        };
        let table_sql = quote(&front.table);
        let column_sql = front.cursor_column.as_deref().map(quote);
        let taken = self.taken_step_names();
        let draft = crate::check_form::CheckDraft::begin(
            front.table.clone(),
            table_sql,
            front.cursor_column,
            column_sql,
            &taken,
        );
        let initial_sql = draft.sql.clone();
        let initial_table = draft.table.clone();
        let wake = ctx.clone();
        let mut reads = crate::check_form::CheckReads::start_behind(
            source,
            vec![initial_table.clone()],
            self.charts.doc.preview_hooks().clone(),
            move || wake.request_repaint(),
        );
        reads.edit(&initial_table, &initial_sql);
        self.operation.check_reads = Some(reads);
        self.operation.check_in_grid = None;
        self.operation.check_began_over = Some(self.canvas_holds().clone());
        self.charts
            .doc
            .set_making_check(crate::check_form::MakingCheck {
                draft,
                answer: None,
                refusal: None,
                event: crate::check_form::CheckFormEvent::None,
            });
        self.open_rail_on_form();
        ctx.request_repaint();
        true
    }

    /// Close the check form without keeping a step and restore the grid and rail.
    pub fn drop_check_form(&mut self, ctx: &egui::Context) {
        if self.charts.doc.take_making_check().is_none() {
            return;
        }
        self.operation.clear_check_state();
        self.typed_in_grid = None;
        self.restore_rail_after_ask();
        ctx.request_repaint();
    }

    /// Submit the open check form's SQL and drain any completed preview answers
    /// into `MakingCheck` and `check_answers`. Returns `true` when a new answer
    /// or refusal landed.
    fn poll_check_reads(&mut self) -> bool {
        let Some(making) = self.charts.doc.making_check().cloned() else {
            return false;
        };
        let Some(reads) = &mut self.operation.check_reads else {
            return false;
        };
        reads.edit(&making.draft.table, &making.draft.sql);
        if !reads.poll() {
            return false;
        }
        self.operation.check_answers += 1;
        let answer = reads.current().cloned();
        let refusal = reads.refusal().map(str::to_string);
        if let Some(m) = self.charts.doc.making_check_mut() {
            m.answer = answer;
            m.refusal = refusal;
        }
        true
    }

    /// Validate and keep the open check form as an unsaved `check:` step.
    /// Returns `true` if kept; otherwise leaves the form open with the reason
    /// on the status band.
    pub fn keep_check_form(&mut self, ctx: &egui::Context) -> bool {
        if self.poll_check_reads() {
            ctx.request_repaint();
        }
        let Some(making) = self.charts.doc.making_check().cloned() else {
            return false;
        };
        let taken = self.taken_step_names();
        if let Err(why) = making.draft.validate_fields(&taken) {
            self.say_operation(ctx, why);
            return false;
        }
        let Some(reads) = &self.operation.check_reads else {
            return false;
        };
        let Some(answer) = reads.current().cloned() else {
            let why = reads.refusal().map_or_else(
                || "Still checking the query: try again once it finishes.".to_string(),
                str::to_string,
            );
            self.say_operation(ctx, why);
            return false;
        };
        if !self.charts.doc.views_are_steps() {
            self.notifications.raise(
                meridian_egui::Notification::new(
                    meridian_egui::NotificationId::new("not-kept-on-a-join"),
                    meridian_egui::Severity::Warning,
                    "This check was not kept",
                )
                .body(super::NOT_KEPT_ON_A_JOIN_BODY),
            );
            ctx.request_repaint();
            return false;
        }
        let reads_removed: Vec<String> = {
            let model = &self.protocol.doc.model;
            let read: Vec<String> = answer.reads.iter().map(|t| t.to_lowercase()).collect();
            self.charts
                .doc
                .removing_steps()
                .into_iter()
                .filter(|step| model.tables_of_step(step).iter().any(|t| read.contains(t)))
                .collect()
        };
        if !reads_removed.is_empty() {
            let list = super::named_list(&reads_removed);
            self.notifications.raise(
                meridian_egui::Notification::new(
                    meridian_egui::NotificationId::new("remove-step"),
                    meridian_egui::Severity::Warning,
                    "This check was not kept",
                )
                .body(format!(
                    "It reads {list}, which is marked for removal. Put it back first."
                )),
            );
            ctx.request_repaint();
            return false;
        }
        let name = making.draft.name.trim().to_string();
        let sql = making.draft.sql.trim().to_string();
        let risk = making.draft.risk.trim().to_string();
        let severity = making.draft.severity;
        self.charts.doc.keep_typed(crate::typed_sql::TypedStep {
            name: name.clone(),
            statement: sql,
            reads: answer.reads,
            rows: None,
            operation: None,
            check: Some(crate::typed_sql::CheckStep { risk, severity }),
            patch: None,
            operator: None,
            extensions: Vec::new(),
            join_config: None,
            command: None,
            destination: None,
        });
        self.drop_check_form(ctx);
        self.lay_out_typed_steps();
        self.say_operation(
            ctx,
            format!("Kept check {name} \u{b7} {} to record", self.save_words()),
        );
        true
    }

    /// Commit any pending inline grid edit or modified Selected Cell editor
    /// value before keeping a `patch-rows` step (shared by Cmd+Enter and the
    /// Keep edits button). When a pending edit changes `patch.revision`, sends
    /// the updated draft to the worker and arms `pending_patch_keep` so Keep
    /// completes once the preview answers.
    pub(super) fn commit_pending_patch_and_keep(&mut self, ctx: &egui::Context) {
        let Some((cols, has_inline, has_pending_insert)) = self.charts.doc.making().and_then(|m| {
            m.patch.as_ref().map(|p| {
                let pending_insert = p.mode == operation_ui::patch_rows::PatchMode::Grid
                    && p.inserting
                        .as_ref()
                        .is_some_and(|fields| fields.values().any(|v| !v.trim().is_empty()));
                (
                    m.with.columns.clone(),
                    p.inline_edit.is_some(),
                    pending_insert,
                )
            })
        }) else {
            self.keep_making(ctx);
            return;
        };
        if has_pending_insert {
            const MSG: &str = "Add or cancel the new row first.";
            if let Some(patch) = self.charts.doc.making_mut().and_then(|m| m.patch.as_mut()) {
                patch.set_notice(MSG);
            }
            self.say_operation(ctx, MSG.to_string());
            ctx.request_repaint();
            return;
        }
        let mut commit_failed = false;
        let mut revision_changed = false;
        if has_inline {
            if let Some(making) = self.charts.doc.making_mut() {
                if let Some(patch) = making.patch.as_mut() {
                    let before = patch.revision;
                    patch.commit_inline_edit();
                    if patch.notice.is_some() {
                        commit_failed = true;
                    } else {
                        revision_changed = patch.revision != before;
                        patch.sync_draft(&mut making.draft, &cols);
                    }
                }
            }
            ctx.memory_mut(|m| m.surrender_focus(operation_ui::patch_rows::inline_cell_id()));
        } else {
            if let Some(making) = self.charts.doc.making_mut() {
                if let Some(patch) = making.patch.as_mut() {
                    if patch.mode == operation_ui::patch_rows::PatchMode::Grid {
                        if let Some(sel) = patch.selected_cell.clone() {
                            let synced = sel.synced_value.as_deref().unwrap_or("");
                            let editable = !patch.is_key(&sel.column)
                                || patch
                                    .resolve_insert_index(Some(sel.row), &sel.row_values)
                                    .is_some();
                            if editable && sel.editor_text != synced {
                                let before = patch.revision;
                                match patch.commit_cell_edit_at(
                                    Some(sel.row),
                                    &sel.row_values,
                                    &sel.column,
                                    Some(sel.editor_text),
                                ) {
                                    Ok(()) => {
                                        revision_changed = patch.revision != before;
                                        patch.sync_draft(&mut making.draft, &cols);
                                    }
                                    Err(why) => {
                                        patch.set_notice(why);
                                        commit_failed = true;
                                    }
                                }
                            }
                        }
                    }
                    patch.cell_value_was_focused = false;
                }
            }
            ctx.memory_mut(|m| m.surrender_focus(operation_ui::patch_rows::cell_value_id()));
        }
        if !commit_failed {
            self.send_draft();
            let waiting = self
                .operation
                .reads
                .as_ref()
                .is_some_and(|r| r.current().is_none() && r.refusal().is_none());
            if revision_changed || waiting {
                self.operation.pending_patch_keep = self
                    .charts
                    .doc
                    .making()
                    .and_then(|m| m.patch.as_ref())
                    .map(|p| p.revision);
            } else {
                self.operation.pending_patch_keep = None;
                self.keep_making(ctx);
            }
        }
        ctx.request_repaint();
    }

    /// Handle keyboard shortcuts specific to inline cell / row editing while
    /// `patch-rows` is open so Enter/Esc commit or cancel the cell edit rather
    /// than keeping or dropping the entire patch session.
    fn handle_patch_edit_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, Modifiers};
        let (
            has_inline,
            inline_was_focused,
            has_inserting,
            cell_was_focused,
            insert_was_focused,
            cols,
        ) = match self.charts.doc.making() {
            Some(making) => match &making.patch {
                Some(patch) => (
                    patch.inline_edit.is_some(),
                    patch.inline_was_focused,
                    patch.inserting.is_some(),
                    patch.cell_value_was_focused,
                    patch.insert_was_focused,
                    making.with.columns.clone(),
                ),
                None => return false,
            },
            None => return false,
        };
        let cell_has_focus_now =
            ctx.memory(|m| m.has_focus(operation_ui::patch_rows::cell_value_id()));
        let inline_has_focus_now =
            ctx.memory(|m| m.has_focus(operation_ui::patch_rows::inline_cell_id()));
        let inline_focused =
            has_inline && !cell_has_focus_now && (inline_has_focus_now || inline_was_focused);
        let cell_focused = cell_has_focus_now || cell_was_focused;
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
            self.commit_pending_patch_and_keep(ctx);
            return true;
        }
        if inline_focused {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                if let Some(patch) = self.charts.doc.making_mut().and_then(|m| m.patch.as_mut()) {
                    patch.cancel_inline_edit();
                }
                ctx.memory_mut(|m| m.surrender_focus(operation_ui::patch_rows::inline_cell_id()));
                ctx.request_repaint();
                return true;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                if let Some(making) = self.charts.doc.making_mut() {
                    if let Some(patch) = making.patch.as_mut() {
                        patch.commit_inline_edit();
                        patch.sync_draft(&mut making.draft, &cols);
                    }
                }
                ctx.memory_mut(|m| m.surrender_focus(operation_ui::patch_rows::inline_cell_id()));
                ctx.request_repaint();
                return true;
            }
            return false;
        }
        if cell_focused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(patch) = self.charts.doc.making_mut().and_then(|m| m.patch.as_mut()) {
                if let Some(sel) = patch.selected_cell.as_mut() {
                    sel.editor_text = sel.synced_value.clone().unwrap_or_default();
                }
                patch.cell_value_was_focused = false;
                patch.clear_notice();
            }
            ctx.memory_mut(|m| m.surrender_focus(operation_ui::patch_rows::cell_value_id()));
            ctx.request_repaint();
            return true;
        }
        if cell_focused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            if let Some(making) = self.charts.doc.making_mut() {
                if let Some(patch) = making.patch.as_mut() {
                    if let Some(sel) = patch.selected_cell.clone() {
                        match patch.commit_cell_edit_at(
                            Some(sel.row),
                            &sel.row_values,
                            &sel.column,
                            Some(sel.editor_text),
                        ) {
                            Ok(()) => patch.sync_draft(&mut making.draft, &cols),
                            Err(why) => patch.set_notice(why),
                        }
                    }
                }
            }
            ctx.request_repaint();
            return true;
        }
        if has_inserting {
            let insert_focused = ctx.memory(|m| {
                cols.iter()
                    .any(|col| m.has_focus(operation_ui::patch_rows::insert_field_id(col)))
            }) || insert_was_focused;
            if insert_focused {
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    if let Some(patch) = self.charts.doc.making_mut().and_then(|m| m.patch.as_mut())
                    {
                        patch.inserting = None;
                        patch.insert_was_focused = false;
                        patch.confirm_discard = false;
                    }
                    ctx.request_repaint();
                    return true;
                }
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                    return true;
                }
            }
        }
        // Protect staged grid edits from an accidental single Esc when nothing
        // is focused: first Esc asks for confirmation, second Esc discards
        // while that warning notice is still active
        // (`patch_rows_inline_edit_keeps_row_identity_across_refresh_and_keep_guards_pending_insert`).
        if let Some(patch) = self.charts.doc.making().and_then(|m| m.patch.as_ref()) {
            if patch.mode == operation_ui::patch_rows::PatchMode::Grid
                && !patch.edits.is_empty()
                && !patch.discard_prompt_active()
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                let count = patch.edits.len();
                if let Some(patch) = self.charts.doc.making_mut().and_then(|m| m.patch.as_mut()) {
                    patch.arm_discard_confirm(format!(
                        "Press Esc again to discard {count} staged edit(s)."
                    ));
                }
                ctx.request_repaint();
                return true;
            }
        }
        false
    }

    /// Drive the open check form each frame: take form button events, drop if
    /// the canvas moved away from its grid, send SQL edits, poll preview
    /// answers, and push failing rows to the grid.
    fn check_frame(&mut self, ctx: &egui::Context) {
        let asked = self.charts.doc.making_check_mut().map(|making| {
            std::mem::replace(&mut making.event, crate::check_form::CheckFormEvent::None)
        });
        match asked {
            Some(crate::check_form::CheckFormEvent::Keep) => {
                self.keep_check_form(ctx);
                return;
            }
            Some(crate::check_form::CheckFormEvent::Cancel) => {
                self.drop_check_form(ctx);
                return;
            }
            _ => {}
        }
        if self.charts.doc.making_check().is_some() {
            let moved = self.operation.check_began_over.as_ref() != Some(self.canvas_holds())
                || self.graph_on_canvas()
                || self.charts.doc.foot_asking().is_some();
            if moved {
                self.drop_check_form(ctx);
                return;
            }
        }
        let Some(making) = self.charts.doc.making_check().cloned() else {
            self.operation.check_reads = None;
            return;
        };
        if self.poll_check_reads() {
            ctx.request_repaint();
        }
        if let Some(reads) = &self.operation.check_reads {
            if let Some(shown) = reads.shown() {
                let step_name = making.draft.name.clone();
                let stamp = (
                    step_name.clone(),
                    reads.faded(),
                    self.operation.check_answers,
                );
                if self.operation.check_in_grid.as_ref() != Some(&stamp) {
                    let preview = crate::data_grid::GridPreview::of_draft(
                        step_name.clone(),
                        shown.page.clone(),
                        shown.missing.clone(),
                        reads.faded(),
                    );
                    self.charts.doc.show_typed_preview(preview);
                    self.typed_in_grid = Some(format!("check {step_name}"));
                    self.operation.check_in_grid = Some(stamp);
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Wait until the check form's preview worker settles on the latest SQL.
    #[doc(hidden)]
    pub fn finish_check_reads(&mut self, patience: std::time::Duration) -> bool {
        let until = std::time::Instant::now() + patience;
        loop {
            if self.charts.doc.making_check().is_none() {
                return true;
            }
            let _ = self.poll_check_reads();
            let settled = self
                .operation
                .check_reads
                .as_ref()
                .is_none_or(crate::check_form::CheckReads::settled);
            if settled {
                return true;
            }
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The open derive-by-example form, if any.
    #[must_use]
    pub fn making_by_example(&self) -> Option<&crate::by_example::MakingByExample> {
        self.charts.doc.making_by_example()
    }

    /// Mutable access to the open derive-by-example form, if any.
    pub fn making_by_example_mut(&mut self) -> Option<&mut crate::by_example::MakingByExample> {
        self.charts.doc.making_by_example_mut()
    }

    /// **Open the derive-by-example form in the inspector's Operation section**
    /// for the table in front in the grid. Answers whether it opened; when it
    /// could not, [`Self::operation_said`] holds the unmet-need sentence.
    pub fn start_by_example_form(&mut self, ctx: &egui::Context) -> bool {
        if self.refuse_if_join_subgrid_readonly(ctx, "derive a column") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the derivation acts on the full joined table.",
            );
        }
        self.close_open_forms(ctx);

        let cx = self.operation_context();
        let situation = self.situation_of(&cx, None);
        if let Some(verb) = brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == crate::by_example::DERIVE_BY_EXAMPLE_VERB)
        {
            if let Availability::Missing(why) = operation_ui::verb_availability(verb, &situation) {
                self.say_operation(ctx, why);
                return false;
            }
        }
        let Some(front) = cx.in_front.clone() else {
            self.say_operation(
                ctx,
                "Derive column by example needs a table's rows in the grid.".to_string(),
            );
            return false;
        };
        let Some(source) = self.typed_source(None) else {
            self.say_operation(
                ctx,
                "Derive column by example needs a Protocol to record into.".to_string(),
            );
            return false;
        };
        let sample = self.charts.doc.sample_rows_for_by_example(
            &front.table,
            front.loaded,
            crate::by_example::MAX_SAMPLE_ROWS,
        );
        // When opening over an unrun step whose non-typed preview was displaced
        // by another form's draft preview, sample its rows on a background
        // worker rather than blocking the UI thread or falling back to root.
        let async_sample = sample.columns.is_empty() && !front.loaded;
        let (columns, column_types) = if async_sample {
            (Vec::new(), Vec::new())
        } else if sample.columns.is_empty() {
            let types = front
                .columns
                .iter()
                .map(|c| {
                    front
                        .facts
                        .iter()
                        .find(|f| f.column.eq_ignore_ascii_case(c))
                        .map(|f| f.storage.clone())
                })
                .collect();
            (front.columns, types)
        } else {
            let types = sample
                .columns
                .iter()
                .enumerate()
                .map(|(idx, c)| {
                    sample.column_types.get(idx).cloned().flatten().or_else(|| {
                        front
                            .facts
                            .iter()
                            .find(|f| f.column.eq_ignore_ascii_case(c))
                            .map(|f| f.storage.clone())
                    })
                })
                .collect();
            (sample.columns, types)
        };
        let quoted = self.quoted_columns(&columns);
        let mut making = crate::by_example::MakingByExample::begin(
            front.table.clone(),
            columns,
            column_types,
            quoted,
            front.cursor_column,
            sample.rows,
        );
        if async_sample {
            making.sample_loading = true;
            let sample_wake = ctx.clone();
            self.operation.by_example_sample = Some(ByExampleSampleRead::start(
                source.clone(),
                front.table.clone(),
                move || sample_wake.request_repaint(),
            ));
        }
        let wake = ctx.clone();
        self.operation.by_example_reads = Some(DraftReads::start_behind(
            source,
            vec![front.table],
            self.charts.doc.preview_hooks().clone(),
            move || wake.request_repaint(),
        ));
        self.operation.by_example_in_grid = None;
        self.operation.by_example_began_over = Some(self.canvas_holds().clone());
        self.charts.doc.set_making_by_example(making);
        self.open_rail_on_form();
        ctx.request_repaint();
        true
    }

    /// Close the derive-by-example form without keeping a step and restore the
    /// grid and rail.
    pub fn drop_by_example_form(&mut self, ctx: &egui::Context) {
        if self.charts.doc.take_making_by_example().is_none() {
            return;
        }
        self.operation.clear_by_example_state();
        self.typed_in_grid = None;
        self.restore_rail_after_ask();
        ctx.request_repaint();
    }

    /// Step name for a derive-by-example `derive-column` draft, matching
    /// `derive-column`'s `<table>_with_<column>` naming rule.
    fn by_example_step_name(&self, making: &crate::by_example::MakingByExample) -> String {
        let taken = self.taken_step_names();
        let col = making.column_name.trim();
        crate::generated::effect_step_name(
            "with",
            Some(&making.table),
            (!col.is_empty()).then_some(col),
            false,
            &taken,
        )
    }

    /// Submit the open derive-by-example expression to `DraftReads`, drain any
    /// pending background sample read, and refresh refusal/readiness state.
    /// Returns `true` when visible state changed.
    fn poll_by_example_reads(&mut self) -> bool {
        let mut updated = false;
        if let Some(result) = self
            .operation
            .by_example_sample
            .as_ref()
            .and_then(ByExampleSampleRead::poll)
        {
            self.operation.by_example_sample = None;
            match result {
                Ok(loaded) => {
                    let quoted = self.quoted_columns(&loaded.columns);
                    if let Some(m) = self.charts.doc.making_by_example_mut() {
                        m.apply_sample(loaded, quoted);
                    }
                }
                Err(why) => {
                    if let Some(m) = self.charts.doc.making_by_example_mut() {
                        m.sample_loading = false;
                        m.sample_error = Some(why);
                    }
                }
            }
            updated = true;
        }
        let Some(making) = self.charts.doc.making_by_example().cloned() else {
            return updated;
        };
        let step_name = self.by_example_step_name(&making);
        let Some(reads) = &mut self.operation.by_example_reads else {
            return updated;
        };
        if let Some(draft) = making.derive_draft() {
            reads.edit(&step_name, draft.request());
            let polled = reads.poll();
            if polled {
                self.operation.by_example_answers += 1;
                updated = true;
            }
            let refusal = reads.refusal().map(str::to_string);
            let ready = reads.current().is_some();
            if let Some(m) = self.charts.doc.making_by_example_mut() {
                if m.refusal != refusal || m.preview_ready != ready {
                    m.refusal = refusal;
                    m.preview_ready = ready;
                    updated = true;
                }
            }
            return updated;
        }
        let had_preview = self.operation.by_example_in_grid.take().is_some();
        if had_preview {
            self.typed_in_grid = None;
            updated = true;
        }
        if let Some(m) = self.charts.doc.making_by_example_mut() {
            if m.refusal.is_some() || m.preview_ready {
                m.refusal = None;
                m.preview_ready = false;
                updated = true;
            }
        }
        let _ = reads.poll();
        updated
    }

    /// Validate and keep the open derive-by-example expression as an unsaved
    /// `derive-column` step. Returns `true` if kept; otherwise leaves the form
    /// open with the reason on the status band.
    pub fn keep_by_example_form(&mut self, ctx: &egui::Context) -> bool {
        if self.poll_by_example_reads() {
            ctx.request_repaint();
        }
        let Some(making) = self.charts.doc.making_by_example().cloned() else {
            return false;
        };
        if making.column_name.trim().is_empty() {
            self.say_operation(
                ctx,
                "Derive column by example needs a column name.".to_string(),
            );
            return false;
        }
        let Some(draft) = making.derive_draft() else {
            self.say_operation(
                ctx,
                "Derive column by example needs an expression: type an example first.".to_string(),
            );
            return false;
        };
        let expected_request = draft.request();
        let Some(reads) = &self.operation.by_example_reads else {
            return false;
        };
        let Some(answer) = reads
            .current()
            .filter(|a| a.request == expected_request)
            .cloned()
        else {
            let why = reads.refusal().map_or_else(
                || "Still previewing the expression: try again once it finishes.".to_string(),
                str::to_string,
            );
            self.say_operation(ctx, why);
            return false;
        };
        if self.keep_draft_with_extras(
            ctx,
            answer.name.clone(),
            answer.request,
            answer.model.model,
            super::typed::DraftExtras {
                extensions: answer.model.extensions,
                ..Default::default()
            },
        ) {
            self.operation
                .record_kept_output_schema(&answer.name, &answer.page);
            if !making.columns.is_empty() {
                let facts: Vec<crate::one_step::ColumnFacts> = making
                    .columns
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, col)| {
                        let storage = making
                            .column_types
                            .get(idx)
                            .and_then(Option::as_deref)?
                            .trim();
                        if storage.is_empty() {
                            return None;
                        }
                        Some(crate::one_step::ColumnFacts {
                            column: col.clone(),
                            label: None,
                            leaf: storage.to_string(),
                            storage: storage.to_string(),
                            tile: None,
                            because: String::new(),
                            paired: None,
                            coordinate: false,
                            rows: 0,
                            nulls: 0,
                            invalid: 0,
                            min: None,
                            max: None,
                            moments: None,
                            distinct: 0,
                            distinct_approximate: false,
                            top_values: Vec::new(),
                            temporal: None,
                            title: None,
                            icon: None,
                            representation: crate::representation::Representation::default(),
                            struct_path: Vec::new(),
                        })
                    })
                    .collect();
                self.operation.kept_input_schemas.insert(
                    answer.name.to_lowercase(),
                    (making.table.clone(), making.columns.clone(), facts),
                );
            }
            self.drop_by_example_form(ctx);
            self.say_operation(
                ctx,
                format!(
                    "Kept {} \u{b7} {} to record",
                    answer.name,
                    self.save_words()
                ),
            );
            return true;
        }
        false
    }

    /// Drive the open derive-by-example form each frame: take form button
    /// events, drop if the canvas moved away from its grid, send edits to
    /// `DraftReads`, and push live preview pages to the grid.
    fn by_example_frame(&mut self, ctx: &egui::Context) {
        let asked = self.charts.doc.making_by_example_mut().map(|making| {
            std::mem::replace(&mut making.event, crate::by_example::ByExampleEvent::None)
        });
        match asked {
            Some(crate::by_example::ByExampleEvent::Keep) => {
                self.keep_by_example_form(ctx);
                return;
            }
            Some(crate::by_example::ByExampleEvent::Cancel) => {
                self.drop_by_example_form(ctx);
                return;
            }
            _ => {}
        }
        if self.charts.doc.making_by_example().is_some() {
            let moved = self.operation.by_example_began_over.as_ref() != Some(self.canvas_holds())
                || self.graph_on_canvas()
                || self.charts.doc.foot_asking().is_some();
            if moved {
                self.drop_by_example_form(ctx);
                return;
            }
        }
        if self.charts.doc.making_by_example().is_none() {
            self.operation.by_example_reads = None;
            return;
        }
        if self.poll_by_example_reads() {
            ctx.request_repaint();
        }
        let has_draft = self
            .charts
            .doc
            .making_by_example()
            .is_some_and(|m| m.derive_draft().is_some());
        if has_draft {
            if let Some(reads) = &self.operation.by_example_reads {
                if let Some(shown) = reads.shown() {
                    let stamp = (
                        shown.name.clone(),
                        reads.faded(),
                        self.operation.by_example_answers,
                    );
                    if self.operation.by_example_in_grid.as_ref() != Some(&stamp) {
                        let preview = crate::data_grid::GridPreview::of_draft(
                            shown.name.clone(),
                            shown.page.clone(),
                            shown.missing.clone(),
                            reads.faded(),
                        );
                        self.charts.doc.show_typed_preview(preview);
                        self.typed_in_grid = Some(format!("operation {}", shown.name));
                        self.operation.by_example_in_grid = Some(stamp);
                        ctx.request_repaint();
                    }
                }
            }
        } else if self.operation.by_example_in_grid.take().is_some() {
            self.typed_in_grid = None;
            ctx.request_repaint();
        }
    }

    /// Wait until the derive-by-example form's preview worker settles on the
    /// latest proposed `derive-column` expression.
    #[doc(hidden)]
    pub fn finish_by_example_reads(&mut self, patience: std::time::Duration) -> bool {
        let until = std::time::Instant::now() + patience;
        loop {
            if self.charts.doc.making_by_example().is_none() {
                return true;
            }
            let _ = self.poll_by_example_reads();
            let settled = self.operation.by_example_sample.is_none()
                && self
                    .operation
                    .by_example_reads
                    .as_ref()
                    .is_none_or(DraftReads::settled);
            if settled {
                return true;
            }
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    // -----------------------------------------------------------------------
    // Packaged operator form (`op:` steps)
    // -----------------------------------------------------------------------

    /// The open `op:` operator step form, if any.
    #[must_use]
    pub fn making_operator(&self) -> Option<&crate::operator_form::MakingOperator> {
        self.charts.doc.making_operator()
    }

    /// Mutable access to the open `op:` operator step form, if any.
    pub fn making_operator_mut(&mut self) -> Option<&mut crate::operator_form::MakingOperator> {
        self.charts.doc.making_operator_mut()
    }

    /// Fetch or poll `arc operation describe <op_ref>` for a packaged operator.
    /// Returns `Ok(Some(desc))` when ready, `Ok(None)` while the worker is in
    /// flight, or `Err(sentence)` when arc refused or no runner is configured.
    pub(super) fn operator_description_state(
        &mut self,
        ctx: &egui::Context,
        op_ref: &str,
    ) -> Result<Option<crate::operation::OperatorDescription>, String> {
        let Some(runner) = self.runner.clone() else {
            return Err(format!(
                "{} records through arc, and this window was started without it.",
                crate::operator_ui::title(op_ref)
            ));
        };
        let wake = ctx.clone();
        let descriptions = self
            .descriptions
            .get_or_insert_with(|| Descriptions::with_wake(move || wake.request_repaint()));
        match descriptions.get_operator(&runner, op_ref) {
            DescriptionState::Ready(desc) => Ok(Some(desc.clone())),
            DescriptionState::Pending => Ok(None),
            DescriptionState::Failed(why) => {
                let bare = op_ref.split('@').next().unwrap_or(op_ref);
                Err(format!("No description of {bare}: {why}"))
            }
        }
    }

    /// Start a built packaged operator slot by its registry `verb` (for example
    /// `"op-parquet-export"`).
    ///
    /// Evaluates availability against the window's current situation, opens
    /// `SpinePick` first for [`crate::operator_ui::OperatorStart::Spine`],
    /// fetches `arc operation describe`, seeds defaults (or reopens an existing
    /// kept step of the same operator for correction), and opens
    /// [`crate::operator_form::MakingOperator`] in the Inspector's Operation
    /// section. Returns whether the operator started (or queued for its
    /// description worker / spine pick); otherwise [`Self::operation_said`]
    /// holds the refusal sentence.
    pub fn start_operator(&mut self, verb: &str, ctx: &egui::Context) -> bool {
        let Some(slot) = crate::operator_ui::by_verb(verb) else {
            return false;
        };
        self.start_operator_taking(slot, ctx, None, None)
    }

    pub(super) fn start_operator_taking(
        &mut self,
        slot: &'static crate::operator_ui::OperatorUi,
        ctx: &egui::Context,
        taken: Option<Vec<Taken>>,
        destination: Option<crate::destination_picker::ChosenDestination>,
    ) -> bool {
        self.close_open_forms(ctx);

        let cx = self.operation_context();
        let situation = self.situation_of(&cx, None);
        let entry = crate::operator_ui::verb_entry(slot);
        if let Availability::Missing(why) = operation_ui::verb_availability(&entry, &situation) {
            self.say_operation(ctx, why);
            return false;
        }

        let description = match self.operator_description_state(ctx, slot.op_ref) {
            Ok(Some(desc)) => desc,
            Ok(None) => {
                self.operation.pending_operator_start = Some(PendingOperatorStart {
                    slot,
                    taken,
                    destination,
                });
                self.say_operation(
                    ctx,
                    format!("Reading arc's description of {}\u{2026}", slot.op_name),
                );
                return true;
            }
            Err(why) => {
                self.say_operation(ctx, why);
                return false;
            }
        };

        // Reopen a kept step of the same operator when selected or in front.
        let corrects = self.kept_operator_to_correct(slot.op_name);

        if let (crate::operator_ui::OperatorStart::Spine { extra_role, .. }, None, None) =
            (slot.start, &taken, &corrects)
        {
            return self.open_operator_pick(ctx, slot, extra_role, &description, &cx);
        }

        if let (
            crate::operator_ui::OperatorStart::RemoteDestination {
                allow_directory, ..
            },
            None,
            None,
        ) = (slot.start, &destination, &corrects)
        {
            self.ask_destination_to_start_operator(ctx, slot, allow_directory);
            return true;
        }

        let front = cx.in_front.clone().unwrap_or_default();
        let protocol_dir = self.editable_protocol_dir();
        let protocol_name = (!self.protocol.doc.model.protocol.is_empty())
            .then(|| self.protocol.doc.model.protocol.clone());
        let taken_tables = taken.unwrap_or_default();

        let existing_step_names: Vec<String> = self.taken_step_names().into_iter().collect();

        let (draft, corrects_name, restored_picks) = if let Some(kept) = corrects {
            let op = kept.operator.as_ref().expect("filtered on operator");
            let with: BTreeMap<String, serde_json::Value> = op
                .with
                .as_object()
                .map(|obj| obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            (
                crate::operator_ui::OperatorDraft {
                    op_name: slot.op_name.to_string(),
                    op_ref: op.op_ref.clone(),
                    with,
                    step_name: kept.name.clone(),
                    description: op.description.clone().unwrap_or_default(),
                },
                Some(kept.name),
                op.secret_picks.clone(),
            )
        } else {
            let operator_facts = self.facts_for_front(&front);
            let begin = crate::operator_ui::OperatorBegin {
                table: (!front.table.is_empty()).then_some(front.table.as_str()),
                column: front.cursor_column.as_deref(),
                columns: &front.columns,
                facts: &operator_facts,
                taken: &taken_tables,
                protocol_name: protocol_name.as_deref(),
                protocol_dir: protocol_dir.as_deref(),
                description: &description,
            };
            let mut with = (slot.defaults)(&begin);
            match slot.start {
                crate::operator_ui::OperatorStart::Table { role } => {
                    if !front.table.is_empty() {
                        with.entry(role.to_string())
                            .or_insert_with(|| serde_json::Value::String(front.table.clone()));
                    }
                }
                crate::operator_ui::OperatorStart::Spine {
                    primary_role,
                    extra_role,
                } => {
                    if !front.table.is_empty() && !with.contains_key(primary_role) {
                        let primary_type = description
                            .with_schema
                            .pointer(&format!("/properties/{primary_role}/type"))
                            .and_then(serde_json::Value::as_str);
                        if primary_type == Some("string") {
                            with.insert(
                                primary_role.to_string(),
                                serde_json::Value::String(front.table.clone()),
                            );
                        }
                    }
                    if !taken_tables.is_empty() && !with.contains_key(extra_role) {
                        let role_type = description
                            .with_schema
                            .pointer(&format!("/properties/{extra_role}/type"))
                            .and_then(serde_json::Value::as_str);
                        if role_type == Some("string") {
                            with.insert(
                                extra_role.to_string(),
                                serde_json::Value::String(taken_tables[0].0.clone()),
                            );
                        }
                    }
                }
                crate::operator_ui::OperatorStart::Protocol => {}
                crate::operator_ui::OperatorStart::RemoteDestination { uri_role, .. } => {
                    if let Some(chosen) = &destination {
                        with.insert(
                            uri_role.to_string(),
                            serde_json::Value::String(chosen.path.clone()),
                        );
                    }
                }
            }
            let mut draft = crate::operator_ui::OperatorDraft {
                op_name: slot.op_name.to_string(),
                op_ref: slot.op_ref.to_string(),
                with,
                step_name: String::new(),
                description: String::new(),
            };
            let mut initial_picks = BTreeMap::new();
            if let Some(chosen) = &destination {
                if let (Some(entry_id), Some(service)) = (
                    chosen.credential.as_deref(),
                    crate::destination_picker::RemoteService::of_address(&chosen.path),
                ) {
                    if let Some(entry) = self.credentials_vault.entry(entry_id) {
                        if let crate::secrets::CredentialKind::Group { template, slots } =
                            &entry.kind
                        {
                            let group = crate::operator_ui::GroupCandidate {
                                id: entry.id.clone(),
                                label: entry.label.clone(),
                                template: *template,
                                slots: slots.keys().cloned().collect(),
                            };
                            crate::operator_ui::web_creds::apply_store_credential_group(
                                &mut draft,
                                &mut initial_picks,
                                service.credential_kind(),
                                &group,
                            );
                        }
                    }
                }
            }
            let base = (slot.name_rule)(&draft);
            draft.step_name = crate::operator_ui::unique_step_name(&base, &existing_step_names);
            (draft, None, initial_picks)
        };

        let tables = self.available_operator_tables(&cx);
        let assets = self.protocol.doc.model.file_assets();
        let mut making =
            crate::operator_form::MakingOperator::new(crate::operator_form::OperatorFormInit {
                mode: crate::operator_form::OperatorFormMode::Create,
                slot: Some(slot),
                description,
                draft,
                corrects: corrects_name,
                original_description: None,
                protocol_dir: protocol_dir.clone(),
                tables,
                columns: front.columns,
                assets,
                existing_step_names,
            });
        making.secret_picks = restored_picks;
        making.sync_vault_with_databases(
            &self.credentials_vault,
            &self.saved_databases,
            protocol_dir.as_deref(),
        );
        self.operation.said = None;
        self.charts.doc.set_making_operator(making);
        self.open_rail_on_form();
        ctx.request_repaint();
        true
    }

    /// Find an already-kept unsaved operator step matching `op_name` when it is
    /// selected on the spine or held in front on the canvas.
    fn kept_operator_to_correct(&self, op_name: &str) -> Option<crate::typed_sql::TypedStep> {
        let matches_op = |step: &crate::typed_sql::TypedStep| {
            step.operator.as_ref().is_some_and(|op| {
                let bare = op.op_ref.split('@').next().unwrap_or(op.op_ref.as_str());
                bare == op_name
            })
        };
        if let Some(step) = self.typed_step_in_front().filter(|s| matches_op(s)) {
            return Some(step.clone());
        }
        let selected_step = self.protocol.doc.model.removable_step()?;
        self.charts
            .doc
            .typed_steps()
            .iter()
            .find(|s| s.name == *selected_step && matches_op(s))
            .cloned()
    }

    /// Table names available in the open Protocol (combining `OperationContext`
    /// tables and the Protocol graph's tabular nodes, deduplicated in order).
    fn available_operator_tables(&self, cx: &OperationContext) -> Vec<String> {
        let mut out: Vec<String> = cx.tables.iter().map(|(t, _)| t.clone()).collect();
        for (_, label, _) in self.protocol.doc.model.tables() {
            if !out
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&label))
            {
                out.push(label);
            }
        }
        out
    }

    /// Close the open operator step form without keeping or saving and restore
    /// the Inspector rail.
    pub fn drop_operator_form(&mut self, ctx: &egui::Context) {
        self.operation.clear_operator_state();
        if self.charts.doc.take_making_operator().is_none() {
            return;
        }
        self.restore_rail_after_ask();
        ctx.request_repaint();
    }

    /// Validate and keep the open `Create`-mode operator form as an unsaved
    /// [`crate::typed_sql::OperatorStep`]. Returns `true` when kept; otherwise
    /// leaves the form open with the first refusal on the status band.
    pub fn keep_operator_draft(&mut self, ctx: &egui::Context) -> bool {
        // A key is handled before the form is drawn, and the form is not drawn
        // while its rail is closed, so what the slot's check reads on disk is
        // asked again here
        // (`a_script_changed_since_the_form_was_drawn_is_not_kept`).
        let Some(making) = self.charts.doc.making_operator_mut() else {
            return false;
        };
        making.revalidate_if_slot_check_moved();
        let making = making.clone();
        if making.mode != crate::operator_form::OperatorFormMode::Create {
            return false;
        }
        if self.editable_protocol_dir().is_none() {
            self.say_operation(
                ctx,
                format!(
                    "{} needs a Protocol you can edit. Open a data file or a trusted Protocol folder.",
                    making.title()
                ),
            );
            return false;
        }
        let op_step = match making.to_operator_step() {
            Ok(step) => step,
            Err(why) => {
                self.say_operation(ctx, why);
                return false;
            }
        };
        let target_name = making
            .corrects
            .clone()
            .unwrap_or_else(|| making.draft.step_name.trim().to_string());
        if making.corrects.is_none() {
            let taken = self.taken_step_names();
            if taken.iter().any(|t| t.eq_ignore_ascii_case(&target_name)) {
                self.say_operation(
                    ctx,
                    format!("The Protocol already has a step named {target_name}."),
                );
                return false;
            }
        }
        if !self.keep_operator_step(target_name.clone(), op_step, ctx) {
            return false;
        }
        self.drop_operator_form(ctx);
        self.say_operation(
            ctx,
            format!("Kept {target_name} \u{b7} {} to record", self.save_words()),
        );
        true
    }

    /// Why **Edit step** is unavailable on the Protocol this window holds, or
    /// `None` where a saved operator step may be rewritten in place: the
    /// sentence the Step section and a step row's menu draw it disabled with.
    #[must_use]
    pub fn edit_step_refusal(&self) -> Option<String> {
        if self.editable_protocol_dir().is_some() {
            return None;
        }
        if let Some(beyond) = self.restricted.as_ref().and_then(|r| r.beyond.as_ref()) {
            return Some(format!(
                "{} This window holds the Protocol read-only, so its steps cannot be edited here.",
                crate::beyond_edition::sentence(beyond)
            ));
        }
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            return Some(
                "Trust this Protocol in the banner over the canvas to edit its steps.".to_string(),
            );
        }
        Some("This Protocol is open read-only, so its steps cannot be edited here.".to_string())
    }

    /// **Edit step**: open the saved operator step `step_name` in the
    /// Inspector's Operation section, its `with:` and `description:` read from
    /// the manifest, in [`crate::operator_form::OperatorFormMode::Edit`].
    ///
    /// Works on any `op:` step arc can describe, with or without a built
    /// [`crate::operator_ui::OperatorUi`] slot: the form is drawn from arc's
    /// schema, and a slot adds its own widgets to it. The manifest is written
    /// by [`Self::save_operator_edit`] (`edit_step_opens_a_saved_step_and_cmd_s_saves_it_in_place`
    /// in `tests/operator_step_edit.rs`). An edit already open on the same
    /// step is kept as it is, and a refusal leaves any open form alone. Returns whether the form opened (or waits
    /// on arc's description of the operator); otherwise
    /// [`Self::operation_said`] holds why not: the Protocol is restricted,
    /// untrusted or read-only, the step is not a saved `op:` step, or arc does
    /// not know its operator.
    pub fn start_edit_operator_step(&mut self, step_name: &str, ctx: &egui::Context) -> bool {
        if self.charts.doc.making_operator().is_some_and(|m| {
            m.mode == crate::operator_form::OperatorFormMode::Edit && m.draft.step_name == step_name
        }) {
            self.open_rail_on_form();
            ctx.request_repaint();
            return true;
        }
        if let Some(refusal) = self.edit_step_refusal() {
            self.say_operation(ctx, refusal);
            return false;
        }
        let Some(dir) = self.editable_protocol_dir() else {
            return false;
        };
        if self.protocol.doc.model.is_typed(step_name) {
            self.say_operation(
                ctx,
                format!(
                    "{step_name} is not saved yet: {} records it first.",
                    self.save_words()
                ),
            );
            return false;
        }
        let manifest = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .map_err(|e| e.to_string())
            .and_then(|text| {
                brightfield_protocol::parse_manifest_str(&text).map_err(|e| e.to_string())
            });
        let manifest = match manifest {
            Ok(manifest) => manifest,
            Err(why) => {
                self.say_operation(ctx, format!("Could not read the Protocol file: {why}"));
                return false;
            }
        };
        if let Some(block) = manifest.block_of(step_name) {
            self.say_operation(
                ctx,
                format!(
                    "{step_name} sits inside block {} and is edited in arcform.yaml.",
                    block.name
                ),
            );
            return false;
        }
        let Some((op_ref, with, description_line)) = manifest
            .leaves()
            .into_iter()
            .find(|step| step.name == step_name)
            .and_then(|step| {
                Some((
                    step.op.clone()?,
                    step.with.clone(),
                    step.description.clone(),
                ))
            })
        else {
            self.say_operation(
                ctx,
                format!("{step_name} is not an operator step in the Protocol file."),
            );
            return false;
        };

        let description = match self.operator_description_state(ctx, &op_ref) {
            Ok(Some(desc)) => desc,
            Ok(None) => {
                // Open forms stay until the description arrives and the Edit
                // form is built, so a refusal then leaves them alone.
                self.say_operation(
                    ctx,
                    format!("Reading arc's description of {op_ref}\u{2026}"),
                );
                // The latest press wins: an operator start still waiting on its
                // description would open its own form and drop this edit.
                self.operation.pending_operator_start = None;
                self.operation.pending_operator_edit = Some((step_name.to_string(), op_ref));
                return true;
            }
            Err(why) => {
                self.say_operation(ctx, why);
                return false;
            }
        };

        self.close_open_forms(ctx);
        let with: BTreeMap<String, serde_json::Value> = with
            .and_then(|yaml| serde_json::to_value(yaml).ok())
            .and_then(|value| match value {
                serde_json::Value::Object(obj) => Some(obj.into_iter().collect()),
                _ => None,
            })
            .unwrap_or_default();
        let op_name = op_ref.split('@').next().unwrap_or(&op_ref).to_string();
        let draft = crate::operator_ui::OperatorDraft {
            op_name: op_name.clone(),
            op_ref,
            with,
            step_name: step_name.to_string(),
            description: description_line.clone().unwrap_or_default(),
        };
        let cx = self.operation_context();
        let tables = self.available_operator_tables(&cx);
        let input_table = draft.with.get("input").and_then(serde_json::Value::as_str);
        let columns = input_table
            .and_then(|name| {
                cx.tables
                    .iter()
                    .find(|(t, _)| t.eq_ignore_ascii_case(name))
                    .and_then(|(_, cols)| cols.clone())
            })
            .or_else(|| cx.in_front.as_ref().map(|f| f.columns.clone()))
            .unwrap_or_default();
        let assets = self.protocol.doc.model.file_assets();
        let existing_step_names: Vec<String> = self.taken_step_names().into_iter().collect();
        let mut making =
            crate::operator_form::MakingOperator::new(crate::operator_form::OperatorFormInit {
                mode: crate::operator_form::OperatorFormMode::Edit,
                slot: crate::operator_ui::by_op_name(&op_name),
                description,
                draft,
                corrects: None,
                original_description: description_line,
                protocol_dir: Some(dir.clone()),
                tables,
                columns,
                assets,
                existing_step_names,
            });
        making.sync_vault_with_databases(
            &self.credentials_vault,
            &self.saved_databases,
            Some(&dir),
        );
        self.operation.said = None;
        self.charts.doc.set_making_operator(making);
        self.open_rail_on_form();
        ctx.request_repaint();
        true
    }

    /// Close every form and pick open in the Operation section, which holds one
    /// at a time. **Edit step** and **Step settings** call it once they know
    /// they open, so a refused one leaves the reader's form.
    pub(super) fn close_open_forms(&mut self, ctx: &egui::Context) {
        self.drop_making_abandoned(ctx);
        self.drop_check_form(ctx);
        self.drop_command_form(ctx);
        self.drop_by_example_form(ctx);
        self.drop_operator_form(ctx);
        self.drop_settings_form(ctx);
        self.end_pick(ctx);
    }

    /// Write the open [`crate::operator_form::OperatorFormMode::Edit`] form
    /// into its step in place through `arc operator update`, which keeps the
    /// manifest's comments and other steps and records a version, then lay
    /// the Protocol out again from the folder so the Step section reads the
    /// step's new values. A `description:` left as it was is kept untouched,
    /// and one emptied is cleared. Returns `true` when saved (or when no Edit
    /// form is open); otherwise leaves the form open with the first fault or
    /// arc's refusal on the status band.
    pub fn save_operator_edit(&mut self, ctx: &egui::Context) -> bool {
        // As in `keep_operator_draft`: the slot's check is asked again as the
        // files stand now.
        let Some(making) = self.charts.doc.making_operator_mut() else {
            return true;
        };
        making.revalidate_if_slot_check_moved();
        let making = making.clone();
        if making.mode != crate::operator_form::OperatorFormMode::Edit {
            return true;
        }
        let Some(dir) = self.editable_protocol_dir() else {
            let refusal = self.edit_step_refusal().unwrap_or_default();
            self.say_operation(ctx, refusal);
            return false;
        };
        let op_step = match making.to_operator_step() {
            Ok(step) => step,
            Err(why) => {
                self.say_operation(ctx, why);
                return false;
            }
        };
        let Some(runner) = self.runner.clone() else {
            self.say_operation(
                ctx,
                format!(
                    "{} saves through arc, and this window was started without it.",
                    making.title()
                ),
            );
            return false;
        };
        let now = making.draft.description.trim();
        let was = making.original_description.as_deref().map_or("", str::trim);
        let description = if now == was {
            crate::operation::DescriptionUpdate::Keep
        } else if now.is_empty() {
            crate::operation::DescriptionUpdate::Clear
        } else {
            crate::operation::DescriptionUpdate::Set(now)
        };
        let step = making.draft.step_name.clone();
        if let Err(why) =
            crate::operation::update_operator(&runner, &dir, &step, &op_step.with, description)
        {
            self.say_operation(ctx, format!("Could not save {step}: {why}"));
            return false;
        }
        self.apply_operator_secret_picks(&dir, &op_step.secret_picks);
        self.drop_operator_form(ctx);
        self.adopt_edited_step();
        if self.protocol.doc.model.step_in_adopted_run(&step) {
            self.protocol
                .doc
                .model
                .mark_steps_edited(std::slice::from_ref(&step));
        }
        self.say_operation(
            ctx,
            format!("Saved {step} \u{b7} Run to see its new results"),
        );
        true
    }

    /// Lay the Protocol out again from its folder once a step was edited in
    /// place. That selects the newest step's table; the selection goes back to
    /// what was selected (the edited step's output when the edit came from the
    /// Step section), so the step's new values show
    /// (`edit_step_opens_a_saved_step_and_cmd_s_saves_it_in_place`).
    pub(super) fn adopt_edited_step(&mut self) {
        let model = &self.protocol.doc.model;
        let held = model.selected().cloned();
        let picked = model.picked_step().cloned();
        let chosen = model.has_choice();
        self.adopt_saved_protocol();
        let model = &mut self.protocol.doc.model;
        let mut put_back = true;
        if let Some(step) = picked.filter(|step| model.knows_step(step)) {
            model.select_step(step);
        } else if let Some(id) = held.filter(|id| model.label_of(id).is_some()) {
            model.select_id(id);
        } else {
            put_back = false;
        }
        model.keep_choice(chosen && put_back);
    }

    /// Drive the open operator form each frame: complete any pending
    /// description fetch, handle button events, and drop if a foot field took
    /// focus.
    fn operator_form_frame(&mut self, ctx: &egui::Context) {
        if let Some(pending) = self.operation.pending_operator_start.clone() {
            match self.operator_description_state(ctx, pending.slot.op_ref) {
                Ok(Some(_)) => {
                    self.operation.pending_operator_start = None;
                    self.start_operator_taking(
                        pending.slot,
                        ctx,
                        pending.taken,
                        pending.destination,
                    );
                }
                Ok(None) => {
                    ctx.request_repaint();
                }
                Err(why) => {
                    self.operation.pending_operator_start = None;
                    self.say_operation(ctx, why);
                }
            }
        }
        if let Some((step, op_ref)) = self.operation.pending_operator_edit.clone() {
            match self.operator_description_state(ctx, &op_ref) {
                Ok(Some(_)) => {
                    self.operation.pending_operator_edit = None;
                    self.start_edit_operator_step(&step, ctx);
                }
                Ok(None) => {
                    ctx.request_repaint();
                }
                Err(why) => {
                    self.operation.pending_operator_edit = None;
                    self.say_operation(ctx, why);
                }
            }
        }
        let picker_action = self
            .charts
            .doc
            .making_operator_mut()
            .and_then(|making| making.picker_action.take());
        if let Some(action) = picker_action {
            match action {
                crate::secrets_picker::PickerAction::NewSecret { env_var } => {
                    let suggested = (!env_var.is_empty()
                        && crate::secrets::is_valid_env_var_name(&env_var))
                    .then_some(env_var);
                    self.open_credentials_adding_single_unbound(ctx, suggested);
                }
                crate::secrets_picker::PickerAction::NewSet { template } => {
                    self.open_credentials_adding_group(ctx, template);
                }
                crate::secrets_picker::PickerAction::ManageCredentials => {
                    self.open_credentials(ctx);
                }
                crate::secrets_picker::PickerAction::Picked(_) => {}
            }
        }
        if let Some((key, ask)) = self
            .charts
            .doc
            .making_operator_mut()
            .and_then(|making| making.destination_ask.take())
        {
            self.ask_destination_of_operator(ctx, key, ask);
        }
        let asked = self.charts.doc.making_operator_mut().map(|making| {
            std::mem::replace(
                &mut making.event,
                crate::operator_form::OperatorFormEvent::None,
            )
        });
        match asked {
            Some(crate::operator_form::OperatorFormEvent::Keep) => {
                self.keep_operator_draft(ctx);
                return;
            }
            Some(crate::operator_form::OperatorFormEvent::Save) => {
                self.save_operator_edit(ctx);
                return;
            }
            Some(crate::operator_form::OperatorFormEvent::Cancel) => {
                self.drop_operator_form(ctx);
                return;
            }
            _ => {}
        }
        if self.charts.doc.making_operator().is_some() && self.charts.doc.foot_asking().is_some() {
            self.drop_operator_form(ctx);
        }
    }

    /// Persist explicit local-secrets bindings chosen in an operator form into
    /// `credentials.json` after `arc operator record` or `arc operator update`
    /// has written `arcform.yaml`. Surfaces any vault write error as a warning
    /// banner rather than failing silently.
    pub(super) fn apply_operator_secret_picks(
        &mut self,
        dir: &std::path::Path,
        picks: &BTreeMap<String, crate::secrets_picker::SecretPick>,
    ) {
        if picks.is_empty() {
            return;
        }
        if let Some(load_err) = self.credentials_load_error.clone() {
            self.notifications.raise(
                meridian_egui::Notification::new(
                    meridian_egui::NotificationId::new("operator-secret-bind"),
                    meridian_egui::Severity::Warning,
                    "Saved the step, but not its secret",
                )
                .body(format!(
                    "The step is in the Protocol file, but its secret could not be saved on this computer: {load_err}"
                )),
            );
            return;
        }
        if self.saved_databases_load_error.is_some() || self.saved_databases.is_degraded() {
            self.notifications.raise(
                meridian_egui::Notification::new(
                    meridian_egui::NotificationId::new("operator-secret-bind"),
                    meridian_egui::Severity::Warning,
                    "Saved the step, but not its secret",
                )
                .body(
                    "The step is in the Protocol file, but saved databases could not be loaded so \
                     database-owned credentials cannot be distinguished safely.",
                ),
            );
            return;
        }
        let mut errors = Vec::new();
        for pick in picks.values() {
            if !crate::secrets::is_valid_env_var_name(&pick.env_var) {
                errors.push(format!(
                    "'{}' is not a valid environment variable name",
                    pick.env_var
                ));
                continue;
            }
            if self.saved_databases.owns_credential(&pick.entry_id) {
                errors.push(format!(
                    "{}: database passwords cannot be bound to an operator step",
                    pick.env_var
                ));
                continue;
            }
            if let Err(err) = self.credentials_vault.bind_protocol_var(
                dir,
                &pick.env_var,
                &pick.entry_id,
                pick.slot.clone(),
            ) {
                errors.push(format!("{}: {err}", pick.env_var));
            }
        }
        self.refresh_credentials_protocol_context();
        self.check_secrets_on_open();
        if !errors.is_empty() {
            self.notifications.raise(
                meridian_egui::Notification::new(
                    meridian_egui::NotificationId::new("operator-secret-bind"),
                    meridian_egui::Severity::Warning,
                    "Saved the step, but not its secret",
                )
                .body(format!(
                    "The step is in the Protocol file, but its secret could not be saved on this computer: {}",
                    errors.join("; ")
                )),
            );
        }
    }
}

/// Set the value `key` of the draft being made to `text`, and let a value that follows it
/// follow, as a derived column's name follows its expression
/// (`a_name_typed_into_stops_following_the_expression`).
fn set_and_follow(making: &mut Making, key: &'static str, text: String) {
    let before = making.draft.value(key).unwrap_or_default().to_string();
    making.draft.set(key, text);
    if let Some(follows) = making.spec.field.and_then(|field| field.follows) {
        let draft = &mut making.draft;
        making
            .with
            .with_begin(|begin| follows(begin, draft, key, &before));
    }
}

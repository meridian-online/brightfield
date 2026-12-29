//! Chart shelf editing, worker-backed previews, axis settings edits, and shelf undo.

use std::collections::BTreeSet;

use brightfield_engine::{ColumnProfile, SqlPredicate};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::edit::{self, ChartEdit, UndoOutcome, UndoStack};
use brightfield_spec::layout::{
    plot_scale_key, PlotAxis, ScaleType, StackOffset, STACK_OFFSET_KEY,
};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::Activity;

use super::save::SteppedBack;
use super::{ChartDoc, ChartFault, ENGINE_REFUSED, GRID_CONTRIBUTOR};
use crate::design::Mode;
use crate::pipeline::{Composed, LiveDashboard};
use crate::shelf::{Binding, RowEdit, ShelfChannels};

mod change;

/// The headline over an edit to a chart a dashboard shows from a saved chart
/// file.
pub const NAMED_CHARTS_REFUSAL: &str = "Cannot change a saved chart here";

/// The line under [`NAMED_CHARTS_REFUSAL`]: why, and where the change is made.
const NAMED_CHARTS_NEXT: &str =
    "This chart comes from a saved chart file. Open that chart to change it.";

/// The headline over a column or a mark the shelf could not put on the chart,
/// the chart left as it was kept.
const SHELF_REFUSED: &str = "Could not update the chart";

/// What loading a page hands back: its live session, its composition, and any
/// waiting Protocol step materialised during the load.
type LoadedPage = Result<(LiveDashboard, Composed, Option<super::WaitingChartStep>), String>;

/// Inputs for running a waiting step's SQL model inside [`load_page`], writing
/// its preview rows to a temp Parquet file outside the Protocol folder before
/// applying `edits` and loading the page.
pub(super) struct WaitingStepJob {
    pub(super) step: crate::outcomes::PendingOperation,
    pub(super) edits: Vec<ChartEdit>,
    pub(super) output_parquet: std::path::PathBuf,
    pub(super) source_alias: Option<(String, String)>,
}

/// What keeping a [`ShelfLoad`] records once its worker page lands.
pub(super) enum ShelfKeep {
    /// Keeping a column or mark previewed on `plot`.
    Column { plot: usize },
    /// Keeping a settings-row edit applied on `plot` through
    /// [`ChartDoc::set_axis_row`].
    AxisRow(Box<AxisRowKeep>),
    /// Keeping edits no row, mark or column writes ([`change`]), named by what
    /// the outcome picked says it does.
    Edits { words: String },
}

/// One settings-row edit queued on [`AxisRowKeep`] so rapid consecutive steps
/// (for example pressing `l` twice before the worker finishes) compose without
/// blocking the UI thread and still record one undo step each.
struct AxisRowStep {
    before: brightfield_spec::ast::Spec,
    before_named_chart_paths: Vec<String>,
    channel: ShelfChannel,
    row: &'static str,
    was: String,
    now: String,
    range_note: String,
    applied: Vec<ChartEdit>,
}

/// The layer a settings row is written on, and the columns of the table that
/// layer reads.
#[derive(Clone, Copy)]
struct RowLayer<'a> {
    index: usize,
    table: &'a [ColumnProfile],
}

/// Pre-edit and pending-target state captured by [`ChartDoc::set_axis_row`] so
/// the open shelf reflects the edit immediately, rapid follow-up steps stack
/// onto the pending spec without blocking, and undo/pending edits commit once
/// the worker-loaded page lands.
pub(super) struct AxisRowKeep {
    plot: usize,
    spec: brightfield_spec::ast::Spec,
    current_path: ComponentPath,
    after_named_chart_paths: Vec<String>,
    steps: Vec<AxisRowStep>,
}

/// **A shelf page loading on a worker**, and what it is drawn as once it lands.
///
/// Loading a page opens a DuckDB session over the chart's data and runs every
/// mark, which over a table of some thousands of rows takes long enough for the
/// window to stop answering while it runs. A window that loads the shelf's pages
/// on a worker ([`ChartDoc::set_shelf_pages_on_a_worker`]) keeps drawing the page
/// it has until this lands.
pub(super) struct ShelfLoad {
    /// The editable layer index in `shelf_layers` this load targets.
    layer: usize,
    /// The channel the column is drawn on.
    channel: ShelfChannel,
    /// The column under the list's cursor. Empty where [`Self::row`] is held.
    column: String,
    /// The settings row whose value is drawn, when the load is a row's.
    row: Option<&'static str>,
    /// The edits that put a column, mark, or preview load there, onto the kept
    /// spec. Kept axis-row loads read their edits from `AxisRowKeep::steps`
    /// rather than this field.
    ///
    /// While this loads, a settings-row step on the same plot stacks onto a
    /// pending `AxisRowKeep` without settling it first
    /// (`two_rapid_axis_row_steps_in_worker_mode_advance_two_steps`); other
    /// edits to the kept page (a switch, an undo, another column, or a
    /// settings row over a column load), a version drawn, and a document handed
    /// over let a kept load land first or drop a preview's. What may change
    /// meanwhile is the page's layout, which the pane writes into its spec as
    /// it resizes, and a landed page takes the layout drawn now.
    edits: Vec<ChartEdit>,
    /// What to keep once the page lands, when a keep asked for it before it
    /// had.
    pub(super) keep: Option<ShelfKeep>,
    /// The choice of the Change section the keep was asked for by, and the
    /// layer it was made on ([`ChartDoc::name_shelf_keep`]).
    pub(super) named: Option<(String, usize)>,
    /// Where the worker sends the page.
    answer: std::sync::mpsc::Receiver<LoadedPage>,
}

/// Inputs to [`load_page`]: the spec to load, the base directory for relative
/// `file:` sources, and the window state carried onto the rebuilt dashboard.
struct PageLoad {
    spec: brightfield_spec::ast::Spec,
    dir: Option<std::path::PathBuf>,
    viewport: brightfield_spec::layout::Rect,
    mode: Mode,
    region_columns: Vec<crate::regions::KnownColumn>,
    /// The pictures already read, which the rebuilt page draws from too.
    pictures: crate::pictures::PictureStore,
    placements: Option<Vec<crate::pipeline::PlotPlacement>>,
    named_chart_paths: Vec<String>,
    /// The grid's `where`, as the page's selections hold it
    /// ([`ChartDoc::grid_clauses_for`]).
    clauses: Vec<(String, ComponentPath, SqlPredicate)>,
    /// Optional waiting Protocol step to materialise before loading the page.
    waiting_step: Option<WaitingStepJob>,
}

/// **Load a page from `load.spec`**, set to what the window decided about the
/// page it replaces: its viewport, ink mode, the profiled columns the region
/// names read, the component paths of any named chart entries, and which plots
/// are composed (`placements`, `None` for each). It is composed once under
/// `clauses` where it can be ([`LiveDashboard::present_holding`]). `dir`
/// is the base the first load resolved relative `file:` sources against.
fn load_page(mut load: PageLoad) -> LoadedPage {
    let waiting = if let Some(job) = load.waiting_step.take() {
        let built = job.step.operation_model()?;
        let alias = job
            .source_alias
            .as_ref()
            .map(|(from, to)| (from.as_str(), to.as_str()));
        let profiles = brightfield_engine::preview_chart_step_to_parquet(
            &load.spec,
            load.dir.as_deref(),
            alias,
            &job.step.step_name,
            &built.model,
            &job.output_parquet,
        )?;
        load.spec.data.insert(
            job.step.step_name.clone(),
            brightfield_spec::ast::DataSource {
                kind: brightfield_spec::ast::DataSourceKind::File(
                    job.output_parquet.to_string_lossy().into_owned(),
                ),
                extras: Default::default(),
            },
        );
        load.spec = crate::outcomes::apply_edits(&load.spec, &job.edits)
            .map_err(|e| e.to_string())?
            .unwrap_or(load.spec);
        Some(super::WaitingChartStep {
            name: job.step.step_name.clone(),
            request: job.step.step_request(),
            model: built.model,
            summary: job.step.spine_summary.clone(),
            parent_table: job.step.on.clone(),
            preview_parquet: job.output_parquet,
            profiles,
        })
    } else {
        None
    };
    LiveDashboard::load(load.spec, load.dir.as_deref()).and_then(|mut live| {
        live.set_viewport(load.viewport);
        live.set_mode(load.mode);
        live.set_region_columns(load.region_columns);
        live.set_pictures(load.pictures);
        live.set_named_chart_paths(load.named_chart_paths);
        let _ = live.set_plot_placements(load.placements);
        live.present_holding(load.clauses)
            .map(|composed| (live, composed, waiting))
    })
}

/// A page asked of [`ShelfWorker`]: what [`load_page`] takes, and where to send
/// the page.
struct PageRequest {
    load: PageLoad,
    send: std::sync::mpsc::Sender<LoadedPage>,
}

/// **The one thread the shelf's pages load on.**
///
/// A load opens a DuckDB session over the chart's data and runs every mark, and
/// one already running cannot be stopped. A cursor held down on a column list,
/// or a title typed into a settings row, asks for a page on almost every frame;
/// a thread for each would run dozens of loads at once, each holding its own
/// copy of the data, and the page finally wanted would wait behind them all. So
/// one load runs at a time, and a request made meanwhile waits in a single slot,
/// where a newer request replaces it. The thread ends when the slot is empty.
#[derive(Default)]
pub(super) struct ShelfWorker {
    /// The newest request not yet taken.
    next: std::sync::Arc<std::sync::Mutex<Option<PageRequest>>>,
    /// Whether a thread is serving the slot.
    busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// How many loads have begun, for a test that holds requests made during a
    /// load to one more.
    begun: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Each worker started and not yet seen to finish, so dropping the worker
    /// waits for any in-flight DuckDB load to finish.
    workers: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Drop for ShelfWorker {
    fn drop(&mut self) {
        self.withdraw();
        let workers = std::mem::take(
            &mut *self
                .workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        crate::data_grid::join_preview_workers(workers);
    }
}

impl ShelfWorker {
    /// Ask for `request`'s page, replacing any request still waiting. `Err`
    /// when no thread could be started to serve it; the request is withdrawn.
    fn ask(&self, request: PageRequest) -> std::io::Result<()> {
        use std::sync::atomic::Ordering;
        *self
            .next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(request);
        if self.busy.swap(true, Ordering::AcqRel) {
            // The thread serving the slot takes it once its load finishes.
            return Ok(());
        }
        let (next, busy, begun) = (self.next.clone(), self.busy.clone(), self.begun.clone());
        let spawned = std::thread::Builder::new()
            .name("shelf-page".to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || Self::serve(&next, &busy, &begun));
        match spawned {
            Ok(worker) => {
                let mut workers = self
                    .workers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                workers.retain(|w| !w.is_finished());
                workers.push(worker);
            }
            Err(e) => {
                self.next
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                self.busy.store(false, Ordering::Release);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Take back the request waiting in the slot, if one is: its page is no
    /// longer wanted. A load already running runs to its end.
    fn withdraw(&self) {
        self.next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    /// Load the slot's requests, newest first, until it is empty.
    fn serve(
        next: &std::sync::Mutex<Option<PageRequest>>,
        busy: &std::sync::atomic::AtomicBool,
        begun: &std::sync::atomic::AtomicUsize,
    ) {
        use std::sync::atomic::Ordering;
        let take = || {
            next.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        loop {
            if let Some(r) = take() {
                begun.fetch_add(1, Ordering::Relaxed);
                let PageRequest { load, send } = r;
                // A load that panics fails its own request and no other: the
                // thread goes on serving the slot, so a keep waiting on a later
                // load is not left waiting on a thread that has gone.
                let page =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_page(load)))
                        .unwrap_or_else(|_| Err("Could not load chart data".to_string()));
                // A request replaced since has dropped its receiver; remove
                // any preview Parquet it wrote once DuckDB releases it.
                if let Err(std::sync::mpsc::SendError(Ok((live, _, Some(waiting))))) =
                    send.send(page)
                {
                    drop(live);
                    let _ = std::fs::remove_file(&waiting.preview_parquet);
                }
                continue;
            }
            busy.store(false, Ordering::Release);
            // A request put in after the slot was found empty, whose asker saw
            // this thread still busy, is served here unless another thread has
            // since started for it.
            let waiting = next
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            if !waiting || busy.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    }
}

/// **A column the shelf's list is drawing on a channel and has not kept.**
///
/// The page is drawn from the previewed spec while the cursor is on the
/// column, and [`ChartDoc::live_dashboard`] is that page. What this holds is
/// what the preview replaced — the live session and the composition of the
/// kept spec — so backing out puts that page back as it stood, without a load,
/// and a cursor moved on to another column is put on the kept spec and not on
/// the column before it. A preview abandoned leaves the kept spec as it was,
/// because the kept spec was never edited: the preview's edits went onto a
/// copy.
pub(super) struct ShelfPreview {
    /// The editable layer index in `shelf_layers` this preview targets.
    layer: usize,
    /// The channel the column is drawn on.
    channel: ShelfChannel,
    /// The column under the list's cursor. Empty where [`Self::row`] is held.
    column: String,
    /// The settings row of `channel`'s axis whose typed value is drawn, when the
    /// preview is a row's and not a column's.
    row: Option<&'static str>,
    /// The edits that put it there, onto the kept spec, in the order
    /// [`crate::shelf_edit`] made them: what keeping it adds to the edits Save
    /// writes.
    edits: Vec<ChartEdit>,
    /// The page of the kept spec: its live session and its composition.
    pub(super) kept: (LiveDashboard, Composed),
    /// Slider drag handles belonging to `kept`, restored on `drop_shelf_preview`.
    kept_drags: crate::interval_drag::IntervalDrags,
    /// Waiting Protocol step materialised for this preview, kept when the
    /// preview is kept and discarded when the preview is dropped.
    pub(super) waiting_step: Option<super::WaitingChartStep>,
}

/// One column kept from the shelf's list, or one step back to a saved version,
/// as undo takes it back.
pub(super) struct KeptShelfEdit {
    /// What the edit did, in the shelf's words: `x axis: longitude →
    /// median_income`. What the status band names.
    pub(super) words: String,
    /// How many of [`ChartDoc::pending_edits`] keeping it added, which undo
    /// takes off the end again.
    pub(super) added: usize,
    /// For a step back, the unsaved change it went over, which undo puts back
    /// whole; `None` for a column kept.
    pub(super) unstep: Option<Unstep>,
    /// The dashboard's named-chart entry paths before this edit, restored on
    /// undo so a step back or legend move recovers the exact prior paths.
    pub(super) before_named_chart_paths: Vec<String>,
    /// Waiting Protocol step added by this move, removed together with the
    /// chart edits on one undo / Step back.
    pub(super) waiting_step: Option<String>,
    /// Whether this move added `waiting_step` to `ChartDoc::protocol_tables`.
    pub(super) added_protocol_table: bool,
}

/// **What a step back went over**: the edits held and the version stepped back
/// to before it, put back by `u` as they stood
/// (`enter_on_an_earlier_version_then_u_draws_the_unsaved_edit_again`).
pub(super) struct Unstep {
    pub(super) pending: Vec<ChartEdit>,
    pub(super) stepped: Option<SteppedBack>,
}

/// **The kept shelf edits since the last Save, and the page each began from.**
///
/// The spec crate's [`UndoStack`] holds the specs and the barrier a Save sets;
/// what it cannot hold is what the shell says about an edit and how many of the
/// document's pending edits it made, so those are kept beside it, one for one.
/// [`Self::push`], [`Self::take`] and [`Self::seal`] each change both, which is
/// what keeps [`Self::words`] naming the edit [`Self::take`] would hand back
/// (`u_takes_back_the_colour_and_a_second_u_takes_back_x`).
///
/// A Save seals the stack ([`Self::seal`]): the edits before it are in the
/// file, and a `u` after it takes back none of them
/// (`after_a_save_u_takes_back_nothing_made_before_it`). A tile's switch seals
/// it too, because the specs here are whole snapshots: restoring one older than
/// a switch would take the switch back as well, and the pending edit it made
/// would stay on the list Save writes
/// (`u_takes_back_nothing_across_a_tiles_switch`).
#[derive(Default)]
pub(super) struct ShelfUndo {
    stack: UndoStack,
    kept: Vec<KeptShelfEdit>,
}

impl ShelfUndo {
    /// Record a kept edit: `before` is the spec it was made to.
    pub(super) fn push(&mut self, before: brightfield_spec::ast::Spec, edit: KeptShelfEdit) {
        self.stack.push(before);
        self.kept.push(edit);
    }

    /// The last kept edit's words, or `None` where no kept edit is left to take
    /// back.
    pub(super) fn words(&self) -> Option<&str> {
        self.kept.last().map(|k| k.words.as_str())
    }

    /// Take back the last kept edit: the spec it was made to, and the edit.
    pub(super) fn take(&mut self) -> Option<(brightfield_spec::ast::Spec, KeptShelfEdit)> {
        match self.stack.undo() {
            UndoOutcome::Restored(spec) => self.kept.pop().map(|edit| (*spec, edit)),
            UndoOutcome::NothingToUndo | UndoOutcome::PastCommitBarrier => None,
        }
    }

    /// Seal what is kept: nothing before this can be taken back.
    pub(super) fn seal(&mut self) {
        self.stack.commit_barrier();
        self.kept.clear();
    }

    /// Take the current shelf undo stack aside and leave an empty sealed stack
    /// in place, so `Step back` over a subsequent `edit_plot` can restore it.
    pub(super) fn take_for_seal(&mut self) -> Self {
        let saved = std::mem::take(self);
        self.stack.commit_barrier();
        saved
    }

    /// Restore a shelf undo stack saved by [`Self::take_for_seal`].
    pub(super) fn restore_sealed(&mut self, saved: Self) {
        *self = saved;
    }
}

/// Pre-edit state for a single `edit_plot` move (axis scale, plot attribute, or
/// regions switch) so `Step back` restores the exact prior chart and shelf undo
/// stack.
pub(super) struct PlotEditSnapshot {
    pub(super) previous_spec: brightfield_spec::ast::Spec,
    pub(super) pending_len_before: usize,
    pub(super) sealed_undo: ShelfUndo,
    pub(super) summary: String,
}

/// The single plain column (or unscaled struct leaf field) binned by `channel`
/// across `layer`'s marks on `plot` (`{ bin: col }` or
/// `{ bin: { sql: '"struct"."field"' } }`), or `None` when no mark in `layer`
/// bins one, or when a mark binds a compound SQL expression or a different
/// column.
fn plain_bin_column<'a>(
    plot: &'a brightfield_spec::ast::PlotNode,
    layer: usize,
    channel: &str,
) -> Option<std::borrow::Cow<'a, str>> {
    use brightfield_spec::ast::{BinOperand, SpecValue, ValueOrParamRef};
    use std::borrow::Cow;
    let (_, ordinals) = crate::shelf_edit::mark_cell_marks(plot, layer)?;
    let marks = crate::shelf_edit::marks_of(plot);
    let mut found: Option<Cow<'a, str>> = None;
    for &i in &ordinals {
        let Some(mark) = marks.get(i) else {
            continue;
        };
        let Some(val) = mark.options.get(channel) else {
            continue;
        };
        let col: Cow<'a, str> = match val {
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column(col),
                ..
            }) => Cow::Borrowed(col.as_str()),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Expression(sql),
                ..
            }) => Cow::Owned(brightfield_spec::transform::parse_struct_sql_path(sql)?.join(".")),
            _ => return None,
        };
        match &found {
            None => found = Some(col),
            Some(prev) if prev.as_ref() == col.as_ref() => {}
            Some(_) => return None,
        }
    }
    found
}

/// Whether a mark of `plot` binds `channel` to an expression over `column` alone: the
/// columns the binding names (a bin's operand, an aggregate's column, the quoted or bare
/// identifiers of an SQL expression) are `column` and no other. `{ bin: { sql: '"revenue" / 1e9' } }`
/// qualifies for `revenue`, `"revenue" / "units"` does not, and `{ count: }` names no column.
fn expression_names_only(
    plot: &brightfield_spec::ast::PlotNode,
    channel: &str,
    column: &str,
) -> bool {
    let mut named = BTreeSet::new();
    for mark in crate::shelf_edit::marks_of(plot) {
        if let Some(brightfield_spec::ast::ValueOrParamRef::Value(value)) =
            mark.options.get(channel)
        {
            columns_named(value, &mut named);
        }
    }
    named.len() == 1 && named.contains(column)
}

/// Whether `plot` is a histogram of one column whose long right tail opens a generated tile on
/// a log x axis, by its profile in `table`. The generator writes that axis on no other shape,
/// so a log axis on a scatter or a line is the explorer's.
fn opened_on_log(plot: &brightfield_spec::ast::PlotNode, table: &[ColumnProfile]) -> bool {
    use brightfield_spec::ast::ValueOrParamRef;
    let binned = crate::shelf_edit::marks_of(plot).iter().any(|mark| {
        mark.kind == MarkKind::RectY
            && matches!(
                mark.options.get("x"),
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
            )
    });
    binned
        && table
            .iter()
            .chain(table.iter().flat_map(|c| c.struct_fields.iter()))
            .any(|c| crate::dashboard::opens_on_log(c) && expression_names_only(plot, "x", &c.name))
}

/// The columns `value` names, into `out`.
fn columns_named(value: &SpecValue, out: &mut BTreeSet<String>) {
    use brightfield_spec::ast::BinOperand;
    match value {
        SpecValue::String(text) => {
            out.insert(text.clone());
        }
        SpecValue::Aggregate { column, .. } => out.extend(column.clone()),
        SpecValue::Bin { operand, .. } => match operand {
            BinOperand::Column(name) => {
                out.insert(name.clone());
            }
            BinOperand::Expression(sql) => {
                sql_columns_with_structs(sql, out, true);
            }
        },
        SpecValue::Transform(computed) => {
            if let Some((path, _)) = computed.as_struct_field() {
                out.insert(path.join("."));
            } else if let Some((_, column)) = computed.as_simple_aggregate() {
                out.extend(column);
            } else {
                columns_named(&computed.written, out);
            }
        }
        SpecValue::Expression(node) => node.spans.iter().for_each(|span| sql_columns(span, out)),
        SpecValue::Array(items) => items.iter().for_each(|v| columns_named(v, out)),
        SpecValue::Object(map) => {
            for (key, v) in map {
                match v {
                    SpecValue::String(sql) if key == "sql" => sql_columns(sql, out),
                    _ => columns_named(v, out),
                }
            }
        }
        _ => {}
    }
}

/// The column names an SQL expression reads, as near as a scan without a parser can say: each
/// quoted identifier, with `""` read as a quote inside it, and each bare word, except a function
/// call (a word before `(`), a table's name before a `.`, the type after `::` or `AS`, and the
/// SQL keywords and type names in its list. Text in single quotes is a literal, and a number,
/// exponent and all, is no column.
fn sql_columns(sql: &str, out: &mut BTreeSet<String>) {
    sql_columns_with_structs(sql, out, false);
}

/// Scan `sql` for column references into `out`. When `join_quoted_paths` is
/// true (used for `{ bin: { sql: ... } }` expressions such as
/// `"category"."revenue" / 1e9`), consecutive double-quoted segments separated
/// by `.` are recorded as one dotted struct leaf name (`category.revenue`).
fn sql_columns_with_structs(sql: &str, out: &mut BTreeSet<String>, join_quoted_paths: bool) {
    const WORDS: [&str; 34] = [
        "and", "or", "not", "null", "case", "when", "then", "else", "end", "as", "cast", "is",
        "true", "false", "like", "ilike", "in", "between", "distinct", "interval", "exists",
        "similar", "glob", "escape", "double", "float", "real", "integer", "bigint", "smallint",
        "tinyint", "hugeint", "decimal", "varchar",
    ];
    let chars: Vec<char> = sql.chars().collect();
    let next_is = |from: usize, want: char| {
        chars[from.min(chars.len())..]
            .iter()
            .find(|c| !c.is_whitespace())
            == Some(&want)
    };
    let read_quoted = |from: usize, quote: char| -> (String, usize) {
        let mut text = String::new();
        let mut idx = from + 1;
        while idx < chars.len() {
            if chars[idx] == quote {
                if chars.get(idx + 1) == Some(&quote) {
                    text.push(quote);
                    idx += 2;
                    continue;
                }
                break;
            }
            text.push(chars[idx]);
            idx += 1;
        }
        (text, (idx + 1).min(chars.len()))
    };
    let mut at = 0;
    // The word after `::` or `AS` is a type.
    let mut typed = false;
    while at < chars.len() {
        match chars[at] {
            quote @ ('"' | '\'') => {
                let (text, next) = read_quoted(at, quote);
                at = next;
                if quote == '"' {
                    if join_quoted_paths && next_is(at, '.') {
                        let mut segments = vec![text];
                        loop {
                            let mut probe = at;
                            while probe < chars.len() && chars[probe].is_whitespace() {
                                probe += 1;
                            }
                            if chars.get(probe) != Some(&'.') {
                                break;
                            }
                            probe += 1;
                            while probe < chars.len() && chars[probe].is_whitespace() {
                                probe += 1;
                            }
                            if chars.get(probe) != Some(&'"') {
                                break;
                            }
                            let (seg, after_seg) = read_quoted(probe, '"');
                            segments.push(seg);
                            at = after_seg;
                        }
                        if segments.len() >= 2 && !next_is(at, '.') {
                            out.insert(segments.join("."));
                        }
                    } else if !next_is(at, '.') {
                        out.insert(text);
                    }
                }
                typed = false;
            }
            ':' if chars.get(at + 1) == Some(&':') => {
                typed = true;
                at += 2;
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = at;
                while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '_') {
                    at += 1;
                }
                let word: String = chars[start..at].iter().collect();
                let lower = word.to_lowercase();
                let named = !typed && !next_is(at, '(') && !next_is(at, '.');
                if named && !WORDS.contains(&lower.as_str()) {
                    out.insert(word);
                }
                typed = lower == "as";
            }
            c if c.is_ascii_digit() => {
                // A number, with its exponent: `1e9` is no column.
                while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '.') {
                    at += 1;
                }
                typed = false;
            }
            c => {
                at += 1;
                if !c.is_whitespace() {
                    typed = false;
                }
            }
        }
    }
}

/// Columns removed from the table by a previewed [`WaitingStepJob`] (the
/// wide measure columns of an `unpivot-table` operation).
fn dropped_columns_of_job(job: &WaitingStepJob) -> Vec<String> {
    if job.step.long_name != "unpivot-table" {
        return Vec::new();
    }
    job.step
        .args
        .iter()
        .find(|(k, _)| k == "columns")
        .and_then(|(_, v)| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Preview inputs bundled for [`ChartDoc::install_shelf_preview_with_step`]
/// and [`ChartDoc::begin_shelf_load`].
struct ShelfPreviewRequest {
    spec: brightfield_spec::ast::Spec,
    layer: usize,
    channel: ShelfChannel,
    column: String,
    row: Option<&'static str>,
    edits: Vec<ChartEdit>,
    waiting_step: Option<WaitingStepJob>,
}

impl ChartDoc {
    /// **Put `kind` on the plot's binned axis, and recompose the page from the
    /// rewritten spec.**
    ///
    /// The switch's whole effect, in one call. It is a document EDIT and not
    /// view state: [`ChartEdit::SetPlotAttribute`] writes `xScale: log` into
    /// the live AST through [`brightfield_spec::edit::apply`], and the page is
    /// then rebuilt by [`LiveDashboard::load`] over the rewritten spec — which
    /// re-analyses, re-lowers and re-queries, so the tile's bins are cut in
    /// the new space by the engine rather than redrawn from the old ones.
    ///
    /// **What survives the rebuild and what does not.** The viewport, the hero
    /// bound and the ink mode are put back onto the new dashboard before it
    /// presents, because they are facts about the window this page is drawn in
    /// and the edit did not change the window. The engine session does not
    /// survive: a committed selection is dropped, because the reload builds a
    /// fresh coordinator. Today the switch is thrown before a brush is swept.
    ///
    /// Returns whether the picture changed. `false` — with the previous page
    /// standing, the way a refused gesture leaves it — for a document with no
    /// live session behind it, a plot index off the end, an axis with no
    /// attribute key, an edit the reload gate refused, and a reload or a
    /// present the engine refused.
    pub fn set_plot_scale(&mut self, plot: usize, axis: PlotAxis, kind: ScaleType) -> bool {
        let Some(key) = plot_scale_key(axis) else {
            return false;
        };
        self.set_plot_attribute(plot, key, kind.wire_name(), "Cannot change the scale here")
    }

    /// **Toggle one plot's `stackOffset` (`count · share`) in memory and
    /// re-present the page.**
    ///
    /// This is a view-only interaction toggle: it updates the live spec and
    /// re-presents while preserving active crossfilter selections, leaving
    /// `pending_edits`, `shelf_undo`, and [`Self::has_unsaved_edit`] untouched
    /// (`throwing_the_normalise_control_leaves_the_title_unmarked`,
    /// `online_retail_count_share_toggle_preserves_colours_axis_crossfilter_and_clean_state`).
    ///
    /// Returns whether the picture updated cleanly, leaving the previous page
    /// standing and recording [`Self::chart_fault`] on refusal.
    pub fn set_plot_stack_offset(&mut self, plot: usize, offset: StackOffset) -> bool {
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let Some(path) = self.composed.plots.get(plot).map(|h| h.path.clone()) else {
            return false;
        };
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        self.activity.begin(Activity::EngineQuery);
        let result = live.set_plot_stack_offset(&path, offset);
        self.activity.end(Activity::EngineQuery);
        match result {
            Ok(Some(composed)) => {
                self.composed = composed;
                self.interaction_fault = None;
                self.canvas.invalidate();
                true
            }
            Ok(None) => false,
            Err(e) => {
                self.interaction_fault =
                    Some(ChartFault::engine("Cannot toggle normalise here", e));
                false
            }
        }
    }

    /// Write one string attribute onto one plot's node in the LIVE spec and
    /// rebuild the page from it.
    ///
    /// Shared by the saved tile controls (`set_plot_scale` and
    /// `set_plot_regions`; the view-only `count · share` normalise toggle goes
    /// through [`Self::set_plot_stack_offset`] instead), so what survives a
    /// pick — the viewport, the hero bound, the ink mode; not the engine
    /// session — stays consistent across them. It holds the edit for the next
    /// Save, which marks the document [`Self::has_unsaved_edit`], after the
    /// rebuild succeeds: a refused switch leaves the previous page standing,
    /// and a page rebuilt over the spec it already had is not an edit.
    fn set_plot_attribute(&mut self, plot: usize, key: &str, value: &str, refused: &str) -> bool {
        let edit = |plot| ChartEdit::SetPlotAttribute {
            plot,
            key: key.to_string(),
            value: SpecValue::String(value.to_string()),
        };
        self.edit_plot(plot, edit, refused)
    }

    /// **Turn one plot's regions off or on, and rebuild the page.** Off writes
    /// `regions: off` on the plot through the edit the scale switch makes, so
    /// Save keeps it; on takes the key out, so a spec turned off and on again
    /// saves as it was, with no key that is not plain Mosaic.
    ///
    /// Returns whether the picture changed. `false`, with the previous page
    /// standing, for a plot index off the end, a document with no live session
    /// behind it, an edit [`brightfield_spec::edit::apply`] refused, and a
    /// reload or a present the engine refused.
    pub fn set_plot_regions(&mut self, plot: usize, on: bool) -> bool {
        let refused = "Cannot toggle regions here";
        if on {
            let edit = |plot| ChartEdit::RemovePlotAttribute {
                plot,
                key: brightfield_spec::parse::REGIONS_KEY.to_string(),
            };
            self.edit_plot(plot, edit, refused)
        } else {
            self.set_plot_attribute(
                plot,
                brightfield_spec::parse::REGIONS_KEY,
                brightfield_spec::parse::REGIONS_OFF,
                refused,
            )
        }
    }

    /// Whether the plot at `path` comes from a `chart:` entry rather than from
    /// this dashboard file's own text, in which case the edit is refused with
    /// [`NAMED_CHARTS_REFUSAL`].
    fn refuse_edit_on_named_chart_path(&mut self, path: &str) -> bool {
        if !self
            .live
            .as_ref()
            .is_some_and(|live| live.is_named_chart_path(path))
        {
            return false;
        }
        self.interaction_fault = Some(ChartFault::new(NAMED_CHARTS_REFUSAL, NAMED_CHARTS_NEXT));
        true
    }

    /// Say that `column` went nowhere, because no layer of the chart reads the
    /// table it is in.
    pub(crate) fn refuse_column_of_no_layer(&mut self, column: &str) {
        self.interaction_fault = Some(ChartFault::new(
            SHELF_REFUSED,
            format!("No layer of this chart reads the table that holds {column}."),
        ));
    }

    /// Whether the kept page's plot at `plot` comes from a `chart:` entry,
    /// checked against the true kept ("now") page without disturbing any
    /// in-flight worker load. Raises [`NAMED_CHARTS_REFUSAL`] on refusal.
    fn refuse_edit_on_named_chart_plot(&mut self, plot: usize) -> bool {
        let kept = match &self.version_shown {
            Some(shown) => Some((&shown.kept.0, &shown.kept.1)),
            None => self.shelf_kept_page(),
        };
        let is_named = kept
            .and_then(|(live, composed)| {
                let path = &composed.plots.get(plot)?.path;
                Some(live.is_named_chart_path(path))
            })
            .unwrap_or(false);
        if !is_named {
            return false;
        }
        self.interaction_fault = Some(ChartFault::new(NAMED_CHARTS_REFUSAL, NAMED_CHARTS_NEXT));
        true
    }

    /// Apply `edit`, made for one plot's node, to the LIVE spec and rebuild the
    /// page from it: what [`Self::set_plot_attribute`] and
    /// [`Self::set_plot_regions`] share.
    fn edit_plot(
        &mut self,
        plot: usize,
        edit: impl FnOnce(ComponentPath) -> ChartEdit,
        refused: &str,
    ) -> bool {
        // A switch thrown while the shelf's list draws a column it has not
        // kept is made to the kept page: the preview is put back first, so the
        // switch's edit is not made on a spec whose other edit is never saved.
        // A version the Versions panel's cursor draws is put back for the same
        // reason.
        // A column kept while its page loads is on the page this edit is made to.
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let path = ComponentPath(handle.path.clone());
        if self.refuse_edit_on_named_chart_path(&path.0) {
            return false;
        }
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let mut spec = live.spec().clone();
        let clean_before = spec.clone();
        let edit = edit(path);
        if let Err(reason) = edit::apply(&mut spec, &edit) {
            self.interaction_fault = Some(ChartFault::new(refused, reason.reason().to_string()));
            return false;
        }
        // A pick of the state already showing writes the value the spec holds,
        // and that is not an edit: it rebuilds the page and leaves the file
        // exactly as it was.
        let changed = spec != clean_before;
        match self.rebuild(spec) {
            Ok((live, composed)) => {
                self.install_rebuilt_live(live, composed);
                self.publish_grid_condition();
                if changed {
                    let pending_len_before = self.pending_edits.len();
                    let summary = self.describe_edit(&edit);
                    self.pending_edits.push(edit);
                    // The shelf's snapshots are whole specs, so one older than
                    // this switch would take the switch back with it; stash the
                    // sealed stack inside `plot_edit_undo` so `Step back` can
                    // reverse this switch and expose earlier shelf tweaks again.
                    let sealed_undo = self.shelf_undo.take_for_seal();
                    self.plot_edit_undo.push(PlotEditSnapshot {
                        previous_spec: clean_before,
                        pending_len_before,
                        sealed_undo,
                        summary: summary.clone(),
                    });
                    self.exploratory_moves
                        .push(super::ExploratoryMove::PlotEdit { summary });
                }
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                false
            }
        }
    }

    /// Forget the gestures this document recorded, keeping the grid's: what a
    /// page drawn from a fresh session needs, since that session holds no
    /// gesture's clause and the grid's is published to it again. Without it
    /// the document would report a selection held over a session holding
    /// none, and Escape would be spent clearing nothing.
    pub(super) fn forget_gestures(&mut self) {
        self.active_selections
            .retain(|(_, c)| c.0 == GRID_CONTRIBUTOR);
        self.explorer_filter.clear();
    }

    /// **The plots a page loaded from `spec` composes on its first `present`**:
    /// for a generated tile grid (a shown version of one included) its first
    /// plot alone, by the rule a data file opens with
    /// ([`crate::pipeline::opening_placements`]), and `None`, each plot, for
    /// any other page, so an authored dashboard and its versions compose
    /// their whole page
    /// (`a_page_loaded_again_composes_its_hero_alone_only_on_a_generated_tile_grid`).
    /// The window's own placements replace these at its next reflow.
    pub(crate) fn opening_placements_for(
        &self,
        spec: &brightfield_spec::ast::Spec,
    ) -> Option<Vec<crate::pipeline::PlotPlacement>> {
        self.supports_plot_placements().then(|| {
            crate::pipeline::opening_placements(
                brightfield_spec::layout::collect_plot_nodes(spec).len(),
            )
        })
    }

    /// **Load the page again from `spec`**, with what the window decided about
    /// the page it replaces put back onto it: the viewport, the ink mode, the
    /// table's profiled columns the region names read, and the plots it
    /// composes ([`Self::opening_placements_for`]).
    /// The engine session is the new load's, so a committed selection is not
    /// carried. `Err` with the engine's words for a spec it would not load or
    /// present. The one rebuild the tile switches and the shelf both take.
    pub(super) fn rebuild(
        &mut self,
        spec: brightfield_spec::ast::Spec,
    ) -> Result<(LiveDashboard, Composed), String> {
        let named_chart_paths = self
            .live
            .as_ref()
            .map(|live| live.named_chart_paths().to_vec())
            .unwrap_or_default();
        self.rebuild_with_named_charts(spec, named_chart_paths)
    }

    /// As [`Self::rebuild`], installing `named_chart_paths` on the rebuilt
    /// dashboard instead of copying the current dashboard's paths: used when a
    /// version with a different set of `chart:` entries is shown or when a
    /// legend move shifts or restores sibling paths.
    pub(super) fn rebuild_with_named_charts(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        named_chart_paths: Vec<String>,
    ) -> Result<(LiveDashboard, Composed), String> {
        // A column kept while its page loads lands before another page replaces
        // the one it was kept over.
        self.settle_shelf_keep();
        let Some(live) = self.live.as_ref() else {
            return Err("This chart has no live data connection.".to_string());
        };
        let viewport = live.viewport();
        let mode = live.mode();
        // The open profiled the table once; the spec's edit did not change it,
        // so the region names keep reading the columns as typed.
        let region_columns = live.region_columns().to_vec();
        let pictures = live.pictures().clone();
        // The base the FIRST load resolved this spec's relative `file:` sources
        // against, carried on the dashboard itself — see
        // [`LiveDashboard::base_dir`]. NOT the parent of `spec_path`, which for
        // a dashboard generated from a data file is the scratch directory that
        // generated spec was written to: a file named by a relative path was
        // then looked for underneath it, and the switch replaced the picture
        // with the engine's refusal to query a file that is not there.
        let dir = live.base_dir().map(std::path::Path::to_path_buf);
        self.activity.begin(Activity::EngineQuery);
        let placements = self.opening_placements_for(&spec);
        let clauses = self.grid_clauses_for(&spec);
        let rebuilt = load_page(PageLoad {
            spec,
            dir,
            viewport,
            mode,
            region_columns,
            pictures,
            placements,
            named_chart_paths,
            clauses,
            waiting_step: None,
        });
        self.activity.end(Activity::EngineQuery);
        // A page that drew is a new picture, and the fault described the last.
        if rebuilt.is_ok() {
            self.interaction_fault = None;
        }
        rebuilt.map(|(l, c, _)| (l, c)).map_err(|e| e.to_string())
    }

    /// **Draw the plot at `plot` with `column` on `channel`, as a preview**: the
    /// page is loaded from the kept spec with the column put on the channel,
    /// and nothing is added to the edits Save writes, so the window is not
    /// marked unsaved by it.
    ///
    /// The column is put on the **kept** spec, not on the one drawn: a cursor
    /// moved from one column to the next previews the next one alone. A column
    /// the kept spec already has on the channel puts the kept page back, which
    /// is how a cursor moved back to the channel's own column draws the chart
    /// as it was. x and y are put by [`crate::shelf_edit::put_column`] and
    /// colour by [`crate::shelf_edit::put_colour`], a label and a size by
    /// [`crate::shelf_edit::put_label_layer`] and
    /// [`crate::shelf_edit::put_size_layer`], against `table`, the
    /// profile of the table the chart reads; the mark's cell takes no column.
    ///
    /// Returns whether the page drawn changed. A refusal — a column the table
    /// does not have, a plot with no mark, a spec the engine will not load —
    /// puts the kept page back and says why in [`Self::chart_fault`], so the
    /// chart is not left drawn with a column the cursor is not on.
    pub fn preview_shelf_column(
        &mut self,
        plot: usize,
        channel: ShelfChannel,
        column: &str,
        table: &[ColumnProfile],
    ) -> bool {
        self.preview_shelf_column_layer(plot, 0, channel, column, table)
    }

    /// As [`Self::preview_shelf_column`], targeting `layer` in
    /// [`crate::shelf_edit::shelf_layers`].
    pub fn preview_shelf_column_layer(
        &mut self,
        plot: usize,
        layer: usize,
        channel: ShelfChannel,
        column: &str,
        table: &[ColumnProfile],
    ) -> bool {
        if self.shelf_load.as_ref().is_some_and(|l| {
            l.layer == layer && l.row.is_none() && l.channel == channel && l.column == column
        }) {
            // Its page is already loading, as a preview or kept: asked for
            // again, as a chip still under the pointer after its click asks, it
            // is not waited for.
            return false;
        }
        // A column kept while its page loads is part of the spec this one is
        // put on, so it lands first.
        self.settle_shelf_keep();
        // A version the Versions panel's cursor draws is not the chart the
        // shelf edits: the chart as it is now is put back first.
        self.return_to_now();
        if self.shelf_preview.as_ref().is_some_and(|p| {
            p.layer == layer && p.row.is_none() && p.channel == channel && p.column == column
        }) {
            // The cursor came back to the column drawn: a page loading for
            // another is not wanted.
            self.cancel_shelf_load();
            return false;
        }
        let Some((path, mut spec)) = self.shelf_kept_target(plot) else {
            return false;
        };
        if self.refuse_edit_on_named_chart_plot(plot) {
            self.drop_shelf_preview();
            return false;
        }
        let put = match channel {
            ShelfChannel::X | ShelfChannel::Y => {
                let axis = if channel == ShelfChannel::X {
                    PlotAxis::X
                } else {
                    PlotAxis::Y
                };
                let old = if layer == 0 {
                    self.rule_written(plot, &spec, &path, axis, table)
                } else {
                    crate::shelf_edit::RuleWritten::default()
                };
                crate::shelf_edit::put_column_layer(
                    &mut spec, &path, layer, axis, column, table, &old,
                )
            }
            ShelfChannel::Colour => {
                crate::shelf_edit::put_colour_layer(&mut spec, &path, layer, column, table)
            }
            ShelfChannel::Label => {
                crate::shelf_edit::put_label_layer(&mut spec, &path, layer, column, table)
            }
            ShelfChannel::Size => {
                crate::shelf_edit::put_size_layer(&mut spec, &path, layer, column, table)
            }
            ShelfChannel::Mark => return false,
        };
        let edits = match put {
            Ok(edits) => edits,
            Err(refusal) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault::new(SHELF_REFUSED, refusal.to_string()));
                return false;
            }
        };
        if edits.is_empty() {
            // The kept spec already has the column there.
            return self.drop_shelf_preview();
        }
        self.install_shelf_preview(spec, layer, channel, column.to_string(), None, edits)
    }

    /// **Preview `kind` as the mark of `plot`**, without marking the window
    /// unsaved or writing into Save's pending edits.
    ///
    /// Applies [`crate::shelf_edit::put_mark`] onto the kept spec (so moving
    /// across marks previews each mark against the kept chart alone). Asking
    /// for the kind the kept plot already holds drops the preview and restores
    /// the kept page.
    pub fn preview_shelf_mark(
        &mut self,
        plot: usize,
        kind: MarkKind,
        table: &[ColumnProfile],
    ) -> bool {
        self.preview_shelf_mark_layer(plot, 0, kind, table)
    }

    /// As [`Self::preview_shelf_mark`], targeting `layer` in
    /// [`crate::shelf_edit::shelf_layers`].
    pub fn preview_shelf_mark_layer(
        &mut self,
        plot: usize,
        layer: usize,
        kind: MarkKind,
        table: &[ColumnProfile],
    ) -> bool {
        let wire = kind.wire_name();
        if self.shelf_load.as_ref().is_some_and(|l| {
            l.layer == layer
                && l.row.is_none()
                && l.channel == ShelfChannel::Mark
                && l.column == wire
        }) {
            return false;
        }
        self.settle_shelf_keep();
        self.return_to_now();
        if self.shelf_preview.as_ref().is_some_and(|p| {
            p.layer == layer
                && p.row.is_none()
                && p.channel == ShelfChannel::Mark
                && p.column == wire
        }) {
            self.cancel_shelf_load();
            return false;
        }
        let Some((path, mut spec)) = self.shelf_kept_target(plot) else {
            return false;
        };
        if self.refuse_edit_on_named_chart_plot(plot) {
            self.drop_shelf_preview();
            return false;
        }
        let edits = match crate::shelf_edit::put_mark_layer(&mut spec, &path, layer, kind, table) {
            Ok(edits) => edits,
            Err(refusal) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault::new(SHELF_REFUSED, refusal.to_string()));
                return false;
            }
        };
        if edits.is_empty() {
            return self.drop_shelf_preview();
        }
        self.install_shelf_preview(
            spec,
            layer,
            ShelfChannel::Mark,
            wire.to_string(),
            None,
            edits,
        )
    }

    /// The kept page: the one a preview standing replaced, or else the page
    /// drawn. What the shelf's band and an open list read as the channels the
    /// plot holds, since a preview is not kept.
    pub(crate) fn shelf_kept_page(&self) -> Option<(&LiveDashboard, &Composed)> {
        match &self.shelf_preview {
            Some(preview) => Some((&preview.kept.0, &preview.kept.1)),
            None => self.live.as_ref().map(|live| (live, &self.composed)),
        }
    }

    /// Plot path and kept spec for the page a shelf preview edits:
    /// `preview.kept` when a preview is already up, or `self.live` otherwise.
    fn shelf_kept_target(
        &self,
        plot: usize,
    ) -> Option<(ComponentPath, brightfield_spec::ast::Spec)> {
        match (&self.shelf_preview, &self.live) {
            (Some(preview), _) => preview
                .kept
                .1
                .plots
                .get(plot)
                .map(|h| (ComponentPath(h.path.clone()), preview.kept.0.spec().clone())),
            (None, Some(live)) => self
                .composed
                .plots
                .get(plot)
                .map(|h| (ComponentPath(h.path.clone()), live.spec().clone())),
            (None, None) => None,
        }
    }

    /// **Draw the page loaded from `spec` as the shelf's preview**, keeping the
    /// page it replaces so backing out puts it back as it stood: the tail a
    /// column's preview and a typed row's share. A spec the engine will not load
    /// puts the kept page back and says why in [`Self::chart_fault`].
    ///
    /// Where the shelf's pages load on a worker
    /// ([`Self::set_shelf_pages_on_a_worker`]) the page is asked for here and
    /// drawn on the frame it lands ([`Self::poll_shelf_load`]); until then the
    /// page drawn stays up and the window answers input. Returns whether the
    /// page drawn changed, or whether its load began.
    fn install_shelf_preview(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        layer: usize,
        channel: ShelfChannel,
        column: String,
        row: Option<&'static str>,
        edits: Vec<ChartEdit>,
    ) -> bool {
        self.install_shelf_preview_with_step(ShelfPreviewRequest {
            spec,
            layer,
            channel,
            column,
            row,
            edits,
            waiting_step: None,
        })
    }

    fn install_shelf_preview_with_step(&mut self, req: ShelfPreviewRequest) -> bool {
        if self.shelf_pages_on_a_worker {
            return self.begin_shelf_load(req);
        }
        let ShelfPreviewRequest {
            spec,
            layer,
            channel,
            column,
            row,
            edits,
            waiting_step,
        } = req;
        let rebuilt = if let Some(job) = waiting_step {
            let Some(live) = self.live.as_ref() else {
                return false;
            };
            let dropped = dropped_columns_of_job(&job);
            let load = PageLoad {
                dir: live.base_dir().map(std::path::Path::to_path_buf),
                viewport: live.viewport(),
                mode: live.mode(),
                region_columns: live.region_columns().to_vec(),
                pictures: live.pictures().clone(),
                placements: self.opening_placements_for(&spec),
                named_chart_paths: live.named_chart_paths().to_vec(),
                clauses: self.grid_clauses_for_with_dropped(&spec, &dropped),
                spec,
                waiting_step: Some(job),
            };
            self.activity.begin(Activity::EngineQuery);
            let page = load_page(load);
            self.activity.end(Activity::EngineQuery);
            page
        } else {
            self.rebuild(spec).map(|(l, c)| (l, c, None))
        };
        self.show_shelf_page(rebuilt, layer, channel, column, row, edits)
    }

    /// Benchmark hook exposing `install_shelf_preview` so the benchmark
    /// harness can drive worker-backed shelf previews directly.
    #[cfg(feature = "bench-hooks")]
    pub fn bench_install_shelf_preview(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        channel: ShelfChannel,
        column: String,
        row: Option<&'static str>,
        edits: Vec<ChartEdit>,
    ) -> bool {
        let ok = self.install_shelf_preview(spec, 0, channel, column, row, edits);
        self.bench_preview_pinned = ok;
        ok
    }

    /// Whether a preview or in-flight load installed by
    /// [`Self::bench_install_shelf_preview`] is still active.
    #[cfg(feature = "bench-hooks")]
    #[must_use]
    pub(crate) fn bench_preview_pinned(&self) -> bool {
        self.bench_preview_pinned && (self.shelf_load.is_some() || self.shelf_preview.is_some())
    }

    /// Draw `page`, when it loaded, as the shelf's preview of `column` (or of
    /// `row`) on `channel`, keeping the page it replaces; put the kept page
    /// back and say why when it did not.
    fn show_shelf_page(
        &mut self,
        page: LoadedPage,
        layer: usize,
        channel: ShelfChannel,
        column: String,
        row: Option<&'static str>,
        edits: Vec<ChartEdit>,
    ) -> bool {
        match page {
            Ok((live, composed, waiting_step)) => {
                let (shown_live, shown_drags) = self.replace_live(live);
                let shown_composed = std::mem::replace(&mut self.composed, composed);
                // The page before this one is the kept page when no preview
                // was up, and the previous preview's — dropped — when one was.
                let (kept, kept_drags) = match self.shelf_preview.take() {
                    Some(previous) => {
                        self.discard_preview_parquet(previous.waiting_step.as_ref());
                        (previous.kept, previous.kept_drags)
                    }
                    None => match shown_live {
                        Some(live) => ((live, shown_composed), shown_drags),
                        None => {
                            self.discard_preview_parquet(waiting_step.as_ref());
                            return false;
                        }
                    },
                };
                self.shelf_preview = Some(ShelfPreview {
                    layer,
                    channel,
                    column,
                    row,
                    edits,
                    kept,
                    kept_drags,
                    waiting_step,
                });
                self.publish_grid_condition();
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                false
            }
        }
    }

    /// **Load the shelf's pages on a worker**, `on`, or on the window's thread
    /// before the call that asked for one returns, which is what a test that
    /// reads the page in the next line needs. The window `main` builds turns it
    /// on: a page's load opens a DuckDB session over the chart's data and runs
    /// every mark, and over a file of thousands of rows the window stopped
    /// answering for as long as each column under the list's cursor took.
    pub fn set_shelf_pages_on_a_worker(&mut self, on: bool) {
        self.shelf_pages_on_a_worker = on;
    }

    /// How many of the shelf's pages have begun loading on its worker.
    #[must_use]
    pub fn shelf_pages_begun(&self) -> usize {
        self.shelf_worker
            .begun
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether a shelf page is loading on a worker.
    #[must_use]
    pub fn shelf_page_loading(&self) -> bool {
        self.shelf_load.is_some()
    }

    /// The target spec and plot path of an in-flight worker-backed
    /// [`Self::set_axis_row`] edit on `plot`, when one is pending. Lets the
    /// shelf band and open settings list reflect the edit immediately so rapid
    /// `h`/`l` steps stack instead of reading pre-edit values.
    #[must_use]
    pub(crate) fn pending_axis_row_spec(
        &self,
        plot: usize,
    ) -> Option<(&brightfield_spec::ast::Spec, &str)> {
        match self.shelf_load.as_ref()?.keep.as_ref()? {
            ShelfKeep::AxisRow(keep) if keep.plot == plot => {
                Some((&keep.spec, keep.current_path.0.as_str()))
            }
            _ => None,
        }
    }

    /// Ask a worker for the page `spec` draws, as the shelf's preview of
    /// `column` (or of `row`) on `channel`. A load already under way is
    /// dropped: the last page asked for is the one drawn.
    fn begin_shelf_load(&mut self, req: ShelfPreviewRequest) -> bool {
        let ShelfPreviewRequest {
            spec,
            layer,
            channel,
            column,
            row,
            edits,
            waiting_step,
        } = req;
        // A keep under way is never replaced: it lands first.
        self.settle_shelf_keep();
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let viewport = live.viewport();
        let mode = live.mode();
        let region_columns = live.region_columns().to_vec();
        let pictures = live.pictures().clone();
        let named_chart_paths = live.named_chart_paths().to_vec();
        let dir = live.base_dir().map(std::path::Path::to_path_buf);
        let placements = self.opening_placements_for(&spec);
        let dropped = waiting_step
            .as_ref()
            .map(dropped_columns_of_job)
            .unwrap_or_default();
        let clauses = self.grid_clauses_for_with_dropped(&spec, &dropped);
        let (send, answer) = std::sync::mpsc::channel();
        let asked = self.shelf_worker.ask(PageRequest {
            load: PageLoad {
                spec,
                dir,
                viewport,
                mode,
                region_columns,
                pictures,
                placements,
                named_chart_paths,
                clauses,
                waiting_step,
            },
            send,
        });
        if let Err(e) = asked {
            // No thread to load on: the page drawn stays, and the preview is not drawn.
            eprintln!("warning: no thread to load the chart's page on: {e}");
            self.cancel_shelf_load();
            return false;
        }
        if self.shelf_load.is_none() {
            self.activity.begin(Activity::EngineQuery);
        }
        self.shelf_load = Some(ShelfLoad {
            layer,
            channel,
            column,
            row,
            edits,
            keep: None,
            named: None,
            answer,
        });
        true
    }

    /// Drop the shelf page loading on a worker as a preview, if one is: its
    /// page is not drawn when it lands. A page whose keep was asked for is an
    /// edit made, not a preview, and is left to land.
    pub(super) fn cancel_shelf_load(&mut self) {
        if self.shelf_load.as_ref().is_some_and(|l| l.keep.is_none()) {
            self.forget_shelf_load();
        }
    }

    /// Drop the shelf page loading on a worker, kept or not: what a document
    /// replaced by another does, since the edit was the replaced document's.
    pub(super) fn forget_shelf_load(&mut self) {
        if self.shelf_load.take().is_some() {
            // The slot holds this load's request, if any: the newest asked for.
            self.shelf_worker.withdraw();
            self.activity.end(Activity::EngineQuery);
        }
    }

    /// **Draw the shelf's page if its worker has loaded it**: called once a
    /// frame. The page is drawn at the viewport and ink the window has now, and
    /// a keep asked for while it loaded is kept. Nothing compares specs here:
    /// every edit to the kept page, a version drawn and a document replaced
    /// either lets a kept load land first or drops a preview's. Returns whether
    /// a page landed, drawn or not.
    pub fn poll_shelf_load(&mut self) -> bool {
        let Some(load) = self.shelf_load.as_ref() else {
            return false;
        };
        let page = match load.answer.try_recv() {
            Ok(page) => page,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("The chart's data stopped loading before it finished.".to_string())
            }
        };
        self.land_shelf_load(page);
        true
    }

    /// Whether a keep asked for while its page loaded has landed since the
    /// last call, by [`Self::poll_shelf_load`] or [`Self::settle_shelf_keep`]:
    /// the edit kept changed the channels the page binds, and the shelf's band
    /// and an open list read them before it. The window rebinds them when this
    /// answers true. Clears what it reports.
    pub fn take_shelf_keep_landed(&mut self) -> bool {
        std::mem::take(&mut self.shelf_keep_landed)
    }

    /// Whether a keep has landed that [`Self::take_shelf_keep_landed`] has
    /// not yet reported.
    #[must_use]
    pub fn shelf_keep_landed(&self) -> bool {
        self.shelf_keep_landed
    }

    /// Wait for a shelf page whose keep was asked for, and keep it: what Save
    /// and undo need before they read the edits kept.
    pub fn settle_shelf_keep(&mut self) {
        let Some(load) = self.shelf_load.as_ref().filter(|l| l.keep.is_some()) else {
            return;
        };
        let page = load.answer.recv().unwrap_or_else(|_| {
            Err("The chart's data stopped loading before it finished.".to_string())
        });
        self.land_shelf_load(page);
    }

    /// Draw `page`, the one [`Self::shelf_load`] asked for, and keep it where a
    /// keep was asked for, which [`Self::take_shelf_keep_landed`] then reports.
    fn land_shelf_load(&mut self, page: LoadedPage) {
        let Some(load) = self.shelf_load.take() else {
            return;
        };
        self.activity.end(Activity::EngineQuery);
        // The window may have resized or changed its ink while the page loaded.
        let page = page.map(|(mut live, mut composed, waiting)| {
            if let Some(shown) = self.live.as_ref() {
                let moved = live.set_viewport(shown.viewport());
                let inked = live.set_mode(shown.mode());
                if moved || inked {
                    if let Ok(again) = live.present() {
                        composed = again;
                    }
                }
            }
            (live, composed, waiting)
        });
        if page.is_ok() {
            self.interaction_fault = None;
        }
        let ShelfLoad {
            layer,
            channel,
            column,
            row,
            edits,
            keep,
            ..
        } = load;
        match keep {
            Some(ShelfKeep::AxisRow(axis_keep)) => {
                // Any standing preview from an earlier typed keystroke is
                // superseded when the kept page lands; on failure restore the
                // kept page rather than leaving a stale preview on screen.
                if page.is_ok() {
                    if let Some(previous) = self.shelf_preview.take() {
                        self.discard_preview_parquet(previous.waiting_step.as_ref());
                    }
                } else {
                    self.drop_shelf_preview();
                }
                self.apply_axis_row_page(page.map(|(l, c, _)| (l, c)), *axis_keep);
                // Rebind on both success and failure: success updates scales
                // and marks from the landed page, while failure reverts any
                // optimistic display of the pending spec in the open list.
                self.shelf_keep_landed = true;
            }
            Some(ShelfKeep::Column { plot }) => {
                let shown = self.show_shelf_page(page, layer, channel, column.clone(), row, edits);
                if shown && self.keep_standing_preview(plot, layer, channel, &column) {
                    self.shelf_keep_landed = true;
                }
            }
            Some(ShelfKeep::Edits { words }) => {
                if self.show_shelf_page(page, layer, channel, column, row, edits) {
                    if let Some(preview) = self.shelf_preview.take() {
                        self.keep_preview_as(preview, words);
                        self.shelf_keep_landed = true;
                    }
                }
            }
            None => {
                self.show_shelf_page(page, layer, channel, column, row, edits);
            }
        }
    }

    /// **Keep `column` on `channel`**: the page is drawn with it, as
    /// [`Self::preview_shelf_column`] draws it, and its edits join the edits
    /// Save writes, which marks the window [`Self::has_unsaved_edit`].
    ///
    /// A column already previewed there is kept without loading the page
    /// again. A column the kept spec already has on the channel is no edit, and
    /// keeping it adds nothing. A column whose page is loading on a worker is
    /// kept when the page lands ([`Self::poll_shelf_load`]). Returns whether an
    /// edit was kept, or will be once its page lands.
    pub fn keep_shelf_column(
        &mut self,
        plot: usize,
        channel: ShelfChannel,
        column: &str,
        table: &[ColumnProfile],
    ) -> bool {
        self.keep_shelf_column_layer(plot, 0, channel, column, table)
    }

    /// As [`Self::keep_shelf_column`], targeting `layer` in
    /// [`crate::shelf_edit::shelf_layers`].
    pub fn keep_shelf_column_layer(
        &mut self,
        plot: usize,
        layer: usize,
        channel: ShelfChannel,
        column: &str,
        table: &[ColumnProfile],
    ) -> bool {
        if self.refuse_edit_on_named_chart_plot(plot) {
            return false;
        }
        self.preview_shelf_column_layer(plot, layer, channel, column, table);
        if let Some(load) = self.shelf_load.as_mut().filter(|l| {
            l.layer == layer && l.row.is_none() && l.channel == channel && l.column == column
        }) {
            // Its page is loading on a worker: it is kept when it lands.
            load.keep = Some(ShelfKeep::Column { plot });
            return true;
        }
        self.keep_standing_preview(plot, layer, channel, column)
    }

    /// **Keep `kind` as the mark of `plot`**: the page is drawn with it, as
    /// [`Self::preview_shelf_mark`] draws it, and its [`ChartEdit::ChangeMarkType`]
    /// edits join the edits Save writes, marking the window
    /// [`Self::has_unsaved_edit`].
    pub fn keep_shelf_mark(
        &mut self,
        plot: usize,
        kind: MarkKind,
        table: &[ColumnProfile],
    ) -> bool {
        self.keep_shelf_mark_layer(plot, 0, kind, table)
    }

    /// As [`Self::keep_shelf_mark`], targeting `layer` in
    /// [`crate::shelf_edit::shelf_layers`].
    pub fn keep_shelf_mark_layer(
        &mut self,
        plot: usize,
        layer: usize,
        kind: MarkKind,
        table: &[ColumnProfile],
    ) -> bool {
        if self.refuse_edit_on_named_chart_plot(plot) {
            return false;
        }
        let wire = kind.wire_name();
        self.preview_shelf_mark_layer(plot, layer, kind, table);
        if let Some(load) = self.shelf_load.as_mut().filter(|l| {
            l.layer == layer
                && l.row.is_none()
                && l.channel == ShelfChannel::Mark
                && l.column == wire
        }) {
            load.keep = Some(ShelfKeep::Column { plot });
            return true;
        }
        self.keep_standing_preview(plot, layer, ShelfChannel::Mark, wire)
    }

    /// **Append a mark layer reading `table_name` onto `plot`**, rebuild the live
    /// session, record the edit for Save and `u` undo under `label`, and return
    /// the new layer's index in [`crate::shelf_edit::shelf_layers`].
    ///
    /// `data_path` is the file `table_name`'s rows are loaded from, and `None`
    /// for a table the plot reads already, whose rows the session holds under
    /// `table_name`.
    ///
    /// # Errors
    ///
    /// Returns a plain-English refusal when `plot` comes from a named chart,
    /// has no live session or plot at `plot`, or the engine rejects the spec.
    pub fn add_shelf_layer(
        &mut self,
        plot: usize,
        table_name: &str,
        label: &str,
        data_path: Option<&std::path::Path>,
        table_profiles: &[ColumnProfile],
    ) -> Result<usize, String> {
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let Some(handle) = self.composed.plots.get(plot) else {
            return Err("There is no chart to add a layer to.".to_string());
        };
        let path = ComponentPath(handle.path.clone());
        if self.refuse_edit_on_named_chart_path(&path.0) {
            return Err(NAMED_CHARTS_NEXT.to_string());
        }
        let Some(live) = self.live.as_ref() else {
            return Err("This chart has no live data connection.".to_string());
        };
        let before = live.spec().clone();
        let before_named_chart_paths = live.named_chart_paths().to_vec();
        let mut spec = before.clone();
        let already_in_data = spec.data.keys().any(|k| k.eq_ignore_ascii_case(table_name));
        if let Some(data_path) = data_path.filter(|_| !already_in_data) {
            spec.data.insert(
                table_name.to_string(),
                brightfield_spec::ast::DataSource {
                    kind: brightfield_spec::ast::DataSourceKind::File(
                        data_path.to_string_lossy().into_owned(),
                    ),
                    extras: Default::default(),
                },
            );
        }
        let (edits, new_layer_index) =
            crate::shelf_edit::add_layer(&mut spec, &path, table_name, table_profiles)
                .map_err(|e| e.to_string())?;
        let added = edits.len();
        match self.rebuild(spec) {
            Ok((live, composed)) => {
                self.install_rebuilt_live(live, composed);
                self.publish_grid_condition();
                if let Some(data_path) = data_path {
                    self.hold_layer_table(table_name, data_path, table_profiles);
                }
                let words = format!("add layer: {label}");
                self.shelf_undo.push(
                    before,
                    KeptShelfEdit {
                        words: words.clone(),
                        added,
                        unstep: None,
                        before_named_chart_paths,
                        waiting_step: None,
                        added_protocol_table: false,
                    },
                );
                self.exploratory_moves
                    .push(super::ExploratoryMove::ChartTweak { summary: words });
                self.pending_edits.extend(edits);
                self.canvas.invalidate();
                Ok(new_layer_index)
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e.clone()));
                Err(e)
            }
        }
    }

    /// Keep what a layer over a table new to the page brought with it: its
    /// columns, its name for Save to write in place of its file, and its rows'
    /// file.
    fn hold_layer_table(
        &mut self,
        table_name: &str,
        data_path: &std::path::Path,
        table_profiles: &[ColumnProfile],
    ) {
        self.layer_profiles
            .insert(table_name.to_lowercase(), Some(table_profiles.to_vec()));
        if !self
            .protocol_tables
            .iter()
            .any(|t| t.eq_ignore_ascii_case(table_name))
        {
            self.protocol_tables.push(table_name.to_string());
        }
        if let Some(drawn) = self.drawn_over.as_mut() {
            if !drawn
                .rows
                .iter()
                .any(|(t, _)| t.eq_ignore_ascii_case(table_name))
            {
                drawn
                    .rows
                    .push((table_name.to_string(), data_path.to_path_buf()));
            }
        }
    }

    /// **Remove `layer` from `plot`**, rebuild the live session, and record
    /// the edit for Save and `u` undo under `label`. Returns whether a layer was
    /// removed.
    pub fn remove_shelf_layer(&mut self, plot: usize, layer: usize, label: &str) -> bool {
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let path = ComponentPath(handle.path.clone());
        if self.refuse_edit_on_named_chart_path(&path.0) {
            return false;
        }
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let before = live.spec().clone();
        let before_named_chart_paths = live.named_chart_paths().to_vec();
        let mut spec = before.clone();
        let edits = match crate::shelf_edit::remove_layer(&mut spec, &path, layer) {
            Ok(edits) => edits,
            Err(refusal) => {
                self.interaction_fault = Some(ChartFault::new(SHELF_REFUSED, refusal.to_string()));
                return false;
            }
        };
        let added = edits.len();
        match self.rebuild(spec) {
            Ok((live, composed)) => {
                self.install_rebuilt_live(live, composed);
                self.publish_grid_condition();
                let words = format!("remove layer: {label}");
                self.shelf_undo.push(
                    before,
                    KeptShelfEdit {
                        words: words.clone(),
                        added,
                        unstep: None,
                        before_named_chart_paths,
                        waiting_step: None,
                        added_protocol_table: false,
                    },
                );
                self.exploratory_moves
                    .push(super::ExploratoryMove::ChartTweak { summary: words });
                self.pending_edits.extend(edits);
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                false
            }
        }
    }

    /// Cached or lazily-profiled column profiles for a table loaded in this
    /// chart's live DuckDB session (e.g. a second table layered on a reopened
    /// saved chart). Failed or unsupported outcomes are stored as `None` so
    /// subsequent frames do not repeat DuckDB profiling until reload or rebuild.
    pub(crate) fn layer_table_profiles(&mut self, table_name: &str) -> Option<&[ColumnProfile]> {
        let key = table_name.to_lowercase();
        if !self.layer_profiles.contains_key(&key) {
            let live = self.live.as_mut()?;
            let source_name = live
                .spec()
                .data
                .keys()
                .find(|k| k.eq_ignore_ascii_case(table_name))
                .cloned()
                .unwrap_or_else(|| table_name.to_string());
            let outcome = live.coordinator().session().profile_source(&source_name);
            let cached = match outcome {
                brightfield_engine::ProfileOutcome::Profiled { columns, .. } => Some(columns),
                _ => None,
            };
            self.layer_profiles.insert(key.clone(), cached);
        }
        self.layer_profiles.get(&key)?.as_deref()
    }

    /// Keep the shelf's preview of `column` on `channel` standing on the plot at
    /// `plot`: the tail of [`Self::keep_shelf_column`]. Returns whether an edit
    /// was kept; a preview standing of another column is backed out of.
    fn keep_standing_preview(
        &mut self,
        plot: usize,
        layer: usize,
        channel: ShelfChannel,
        column: &str,
    ) -> bool {
        let Some(preview) = self.shelf_preview.take() else {
            return false;
        };
        if preview.layer != layer || preview.channel != channel || preview.column != column {
            // The preview standing is another column's: put it back.
            self.shelf_preview = Some(preview);
            self.drop_shelf_preview();
            return false;
        }
        let before = preview.kept.0.spec();
        let words = format!(
            "{}{}",
            Self::shelf_words(plot, layer, channel, &preview.kept.1, before, column),
            self.range_note(plot, channel, &preview.kept.1, before, &preview.edits)
        );
        self.keep_preview_as(preview, words);
        true
    }

    /// Keep the page `preview` drew, which is on screen, as one move that
    /// `words` name: one entry on the shelf's undo, and its edits join the
    /// edits Save writes.
    fn keep_preview_as(&mut self, preview: ShelfPreview, words: String) {
        let before = preview.kept.0.spec().clone();
        let before_named_chart_paths = preview.kept.0.named_chart_paths().to_vec();
        let (waiting_step_name, added_protocol_table, exploratory) =
            if let Some(step) = preview.waiting_step {
                let added_pt = !self
                    .protocol_tables
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&step.name));
                if added_pt {
                    self.protocol_tables.push(step.name.clone());
                }
                self.kept_step_rows
                    .retain(|(name, _)| !name.eq_ignore_ascii_case(&step.name));
                self.kept_step_rows
                    .push((step.name.clone(), step.preview_parquet.clone()));
                if let Some(dir) = self.waiting_steps_dir.clone() {
                    self.kept_step_dirs.push(dir);
                }
                if let Some(drawn_over) = self.drawn_over.as_mut() {
                    drawn_over
                        .rows
                        .retain(|(name, _)| !name.eq_ignore_ascii_case(&step.name));
                    drawn_over
                        .rows
                        .push((step.name.clone(), step.preview_parquet.clone()));
                }
                self.layer_profiles
                    .insert(step.name.to_lowercase(), Some(step.profiles.clone()));
                let mv = super::ExploratoryMove::ChartWithStep {
                    step_name: step.name.clone(),
                    summary: step.summary.clone(),
                    parent_table: step.parent_table.clone(),
                };
                let step_name = step.name.clone();
                self.waiting_steps.push(step);
                (Some(step_name), added_pt, mv)
            } else {
                (
                    None,
                    false,
                    super::ExploratoryMove::ChartTweak {
                        summary: words.clone(),
                    },
                )
            };
        self.shelf_undo.push(
            before,
            KeptShelfEdit {
                words,
                added: preview.edits.len(),
                unstep: None,
                before_named_chart_paths,
                waiting_step: waiting_step_name,
                added_protocol_table,
            },
        );
        self.exploratory_moves.push(exploratory);
        self.pending_edits.extend(preview.edits);
        // The preview's page, drawn from a fresh session, is now the kept one.
        self.forget_gestures();
        self.register_seeded_selections();
    }

    /// **Write one settings row of the plot's `channel` axis and draw the chart**:
    /// a step of `h` `l`, a click on the row's value, a value typed into a row,
    /// or the `⌫` that puts it back to auto.
    ///
    /// The write is the shelf's edit path ([`crate::shelf_edit::put_setting`]):
    /// the value goes in as the type the key takes (a string, a switch, a
    /// number), a value equal to brightfield's own comes out as the key taken
    /// out, and the edit is applied as a fresh load applies it, so a title needs
    /// no writer of its own. The edit is kept at once, joins the edits Save
    /// writes, and is one `u` takes back; unlike a tile's switch it does not
    /// seal the shelf's undo, so a `u` steps over it to the edits before it.
    /// A scale change on the axis puts a range the file set back to auto in the
    /// same edit, so the one `u` takes both back.
    ///
    /// When [`Self::set_shelf_pages_on_a_worker`] is enabled, the DuckDB reload
    /// and composition run on the shelf worker thread (or promote a matching
    /// standing or in-flight preview) so the main thread stays responsive.
    /// Returns whether the edit was accepted (applied immediately or queued on
    /// the worker).
    pub fn set_axis_row(&mut self, plot: usize, edit: &RowEdit) -> bool {
        self.set_axis_row_layer(plot, 0, edit, &[])
    }

    /// As [`Self::set_axis_row`], with the mark's rows written on `layer` in
    /// [`crate::shelf_edit::shelf_layers`]. The rows of x, y and colour are the
    /// plot's and read no layer. `table` is the columns of the table the layer
    /// reads, which say what a text's label can be beside a new summary.
    pub fn set_axis_row_layer(
        &mut self,
        plot: usize,
        layer: usize,
        edit: &RowEdit,
        table: &[ColumnProfile],
    ) -> bool {
        let layer = RowLayer {
            index: layer,
            table,
        };
        // When worker mode is on and an earlier axis-row edit on this same plot
        // is still loading, stack the new edit directly onto its pending spec
        // and replace the worker slot so rapid `h`/`l` presses accumulate
        // without blocking the UI thread in `settle_shelf_keep`.
        if self.shelf_pages_on_a_worker
            && matches!(
                self.shelf_load.as_ref().and_then(|l| l.keep.as_ref()),
                Some(ShelfKeep::AxisRow(prev)) if prev.plot == plot
            )
        {
            return self.chain_pending_axis_row(plot, layer, edit);
        }
        // A column or axis edit kept while its page loads is on the page this
        // edit is made to.
        self.settle_shelf_keep();
        self.return_to_now();
        let Some((path, before, before_named_chart_paths)) =
            self.shelf_kept_page().and_then(|(live, composed)| {
                let handle = composed.plots.get(plot)?;
                Some((
                    ComponentPath(handle.path.clone()),
                    live.spec().clone(),
                    live.named_chart_paths().to_vec(),
                ))
            })
        else {
            return false;
        };
        if self.refuse_edit_on_named_chart_plot(plot) {
            self.drop_shelf_preview();
            return false;
        }
        let Some((spec, current_path, after_named_chart_paths, step)) =
            self.prepare_axis_row_step(plot, layer, &path, before, before_named_chart_paths, edit)
        else {
            self.drop_shelf_preview();
            return false;
        };
        let paths_unchanged = after_named_chart_paths == step.before_named_chart_paths;
        // Fast path 1: an in-flight preview load already matches this exact
        // row edit — promote it to a keep without starting a second load.
        if paths_unchanged
            && self.shelf_load.as_ref().is_some_and(|l| {
                l.keep.is_none()
                    && l.row == Some(edit.row)
                    && l.channel == edit.channel
                    && l.edits == step.applied
            })
        {
            let keep = AxisRowKeep {
                plot,
                spec,
                current_path,
                after_named_chart_paths,
                steps: vec![step],
            };
            if let Some(load) = self.shelf_load.as_mut() {
                load.keep = Some(ShelfKeep::AxisRow(Box::new(keep)));
            }
            return true;
        }
        // Fast path 2: the standing preview already holds this exact page —
        // keep it directly without re-querying DuckDB.
        if paths_unchanged
            && self.shelf_preview.as_ref().is_some_and(|p| {
                p.row == Some(edit.row) && p.channel == edit.channel && p.edits == step.applied
            })
        {
            self.cancel_shelf_load();
            if let Some(previous) = self.shelf_preview.take() {
                self.discard_preview_parquet(previous.waiting_step.as_ref());
            }
            let keep = AxisRowKeep {
                plot,
                spec,
                current_path,
                after_named_chart_paths,
                steps: vec![step],
            };
            if let Some(live) = self.live.take() {
                let composed = std::mem::replace(&mut self.composed, Composed::empty());
                return self.apply_axis_row_page(Ok((live, composed)), keep);
            }
            return false;
        }
        self.drop_shelf_preview();
        let keep = AxisRowKeep {
            plot,
            spec: spec.clone(),
            current_path,
            after_named_chart_paths: after_named_chart_paths.clone(),
            steps: vec![step],
        };
        if self.shelf_pages_on_a_worker {
            return self.begin_axis_row_load(
                spec,
                after_named_chart_paths,
                keep,
                edit.channel,
                edit.row,
            );
        }
        let page = self.rebuild_with_named_charts(spec, after_named_chart_paths);
        self.apply_axis_row_page(page, keep)
    }

    /// Apply `edit` onto an already in-flight worker-backed [`AxisRowKeep`]
    /// for `plot`, replacing the worker request without blocking the UI thread.
    fn chain_pending_axis_row(&mut self, plot: usize, layer: RowLayer<'_>, edit: &RowEdit) -> bool {
        let Some((path, before, before_named_chart_paths)) =
            self.shelf_load
                .as_ref()
                .and_then(|l| match l.keep.as_ref() {
                    Some(ShelfKeep::AxisRow(prev)) if prev.plot == plot => Some((
                        prev.current_path.clone(),
                        prev.spec.clone(),
                        prev.after_named_chart_paths.clone(),
                    )),
                    _ => None,
                })
        else {
            return false;
        };
        let Some((spec, current_path, after_named_chart_paths, step)) =
            self.prepare_axis_row_step(plot, layer, &path, before, before_named_chart_paths, edit)
        else {
            return false;
        };
        let Some(mut prev_load) = self.shelf_load.take() else {
            return false;
        };
        let Some(ShelfKeep::AxisRow(mut prev_keep)) = prev_load.keep.take() else {
            self.shelf_load = Some(prev_load);
            return false;
        };
        // `self.shelf_load` was just taken while `Activity::EngineQuery` is
        // still active for it; enqueue the stacked spec on the worker, or fall
        // back to rebuilding synchronously if thread dispatch fails so kept
        // steps apply instead of dropping.
        if let Some(answer) =
            self.enqueue_axis_row_worker(spec.clone(), after_named_chart_paths.clone())
        {
            prev_keep.spec = spec;
            prev_keep.current_path = current_path;
            prev_keep.after_named_chart_paths = after_named_chart_paths;
            prev_keep.steps.push(step);
            self.shelf_load = Some(ShelfLoad {
                layer: 0,
                channel: edit.channel,
                column: String::new(),
                row: Some(edit.row),
                edits: Vec::new(),
                keep: Some(ShelfKeep::AxisRow(prev_keep)),
                named: None,
                answer,
            });
            true
        } else {
            self.activity.end(Activity::EngineQuery);
            self.shelf_worker.withdraw();
            prev_keep.spec = spec.clone();
            prev_keep.current_path = current_path;
            prev_keep.after_named_chart_paths = after_named_chart_paths.clone();
            prev_keep.steps.push(step);
            let page = self.rebuild_with_named_charts(spec, after_named_chart_paths);
            let applied = self.apply_axis_row_page(page, *prev_keep);
            if applied {
                self.shelf_keep_landed = true;
            }
            applied
        }
    }

    /// Build the rewritten spec, updated plot path, named-chart paths, and
    /// [`AxisRowStep`] metadata for one [`RowEdit`] against `before`.
    fn prepare_axis_row_step(
        &mut self,
        plot: usize,
        layer: RowLayer<'_>,
        path: &ComponentPath,
        before: brightfield_spec::ast::Spec,
        before_named_chart_paths: Vec<String>,
        edit: &RowEdit,
    ) -> Option<(
        brightfield_spec::ast::Spec,
        ComponentPath,
        Vec<String>,
        AxisRowStep,
    )> {
        let rule = self.row_rule_written(plot, &before, path, edit);
        let (spec, applied) = match Self::axis_row_written(
            &before,
            path,
            layer,
            edit,
            !before_named_chart_paths.is_empty(),
            &rule,
        ) {
            Ok(Some(written)) => written,
            Ok(None) => return None,
            Err(refusal) => {
                self.interaction_fault = Some(ChartFault::new(SHELF_REFUSED, refusal.to_string()));
                return None;
            }
        };
        let mut after_named_chart_paths = before_named_chart_paths.clone();
        if !after_named_chart_paths.is_empty() {
            let mut cur_spec = before.clone();
            for applied_edit in &applied {
                after_named_chart_paths =
                    edit::component_paths_after(&cur_spec, applied_edit, &after_named_chart_paths);
                let _ = edit::apply_for_fresh_load(&mut cur_spec, applied_edit);
            }
        }
        let current_path = brightfield_spec::layout::collect_plot_nodes(&spec)
            .get(plot)
            .map_or_else(|| path.clone(), |(p, _)| ComponentPath(p.clone()));
        let was = self.setting_text(plot, layer.index, &before, path, edit.channel, edit.row);
        let now = self.setting_text(
            plot,
            layer.index,
            &spec,
            &current_path,
            edit.channel,
            edit.row,
        );
        // Only an axis has a range, which a scale or a summary changed there
        // puts back to auto; colour's domain is no range. The row is read before
        // and after, since a range from `plotDefaults:` goes by a null written on
        // the plot and not by a key taken out.
        let axis = matches!(edit.channel, ShelfChannel::X | ShelfChannel::Y);
        let range = |spec, path| {
            self.setting_text(
                plot,
                layer.index,
                spec,
                path,
                edit.channel,
                crate::shelf::RANGE_ROW,
            )
        };
        let range_note = if axis && edit.row != crate::shelf::RANGE_ROW {
            let ends = range(&before, path);
            if !ends.is_empty() && range(&spec, &current_path).is_empty() {
                format!(", and its range {ends} \u{2192} auto")
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        Some((
            spec,
            current_path,
            after_named_chart_paths,
            AxisRowStep {
                before,
                before_named_chart_paths,
                channel: edit.channel,
                row: edit.row,
                was,
                now,
                range_note,
                applied,
            },
        ))
    }

    /// Enqueue a page rebuild onto [`Self::shelf_worker`] and return its answer
    /// channel, or `None` when no live session exists or thread spawn fails.
    fn enqueue_axis_row_worker(
        &self,
        spec: brightfield_spec::ast::Spec,
        named_chart_paths: Vec<String>,
    ) -> Option<std::sync::mpsc::Receiver<LoadedPage>> {
        let live = self.live.as_ref()?;
        let viewport = live.viewport();
        let mode = live.mode();
        let region_columns = live.region_columns().to_vec();
        let pictures = live.pictures().clone();
        let dir = live.base_dir().map(std::path::Path::to_path_buf);
        let placements = self.opening_placements_for(&spec);
        let clauses = self.grid_clauses_for(&spec);
        let (send, answer) = std::sync::mpsc::channel();
        if let Err(e) = self.shelf_worker.ask(PageRequest {
            load: PageLoad {
                spec,
                dir,
                viewport,
                mode,
                region_columns,
                pictures,
                placements,
                named_chart_paths,
                clauses,
                waiting_step: None,
            },
            send,
        }) {
            eprintln!("warning: no thread to load the chart's page on: {e}");
            return None;
        }
        Some(answer)
    }

    /// Dispatch a kept axis-row rebuild onto [`Self::shelf_worker`] so the main
    /// thread stays unblocked while DuckDB queries and composition run.
    fn begin_axis_row_load(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        named_chart_paths: Vec<String>,
        keep: AxisRowKeep,
        channel: ShelfChannel,
        row: &'static str,
    ) -> bool {
        let Some(answer) = self.enqueue_axis_row_worker(spec.clone(), named_chart_paths.clone())
        else {
            self.cancel_shelf_load();
            let page = self.rebuild_with_named_charts(spec, named_chart_paths);
            return self.apply_axis_row_page(page, keep);
        };
        if self.shelf_load.is_none() {
            self.activity.begin(Activity::EngineQuery);
        }
        self.shelf_load = Some(ShelfLoad {
            layer: 0,
            channel,
            column: String::new(),
            row: Some(row),
            edits: Vec::new(),
            keep: Some(ShelfKeep::AxisRow(Box::new(keep))),
            named: None,
            answer,
        });
        true
    }

    /// Commit a loaded page produced for [`Self::set_axis_row`], updating
    /// `self.live`, `self.composed`, undo history, and `pending_edits`.
    fn apply_axis_row_page(
        &mut self,
        page: Result<(LiveDashboard, Composed), String>,
        keep: AxisRowKeep,
    ) -> bool {
        match page {
            Ok((live, composed)) => {
                self.install_rebuilt_live(live, composed);
                self.interaction_fault = None;
                self.publish_grid_condition();
                for step in keep.steps {
                    let words = format!(
                        "{} {}: {} \u{2192} {}{}",
                        step.channel.word(),
                        step.row,
                        step.was,
                        step.now,
                        step.range_note
                    );
                    self.shelf_undo.push(
                        step.before,
                        KeptShelfEdit {
                            words: words.clone(),
                            added: step.applied.len(),
                            unstep: None,
                            before_named_chart_paths: step.before_named_chart_paths,
                            waiting_step: None,
                            added_protocol_table: false,
                        },
                    );
                    self.exploratory_moves
                        .push(super::ExploratoryMove::ChartTweak { summary: words });
                    self.pending_edits.extend(step.applied);
                }
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                false
            }
        }
    }

    /// **Draw the plot at `plot` with a settings row set to what is being typed
    /// into it, as a preview**: the title's words or the tick count, drawn on the
    /// axis as they are typed, with nothing added to the edits Save writes and
    /// the window not marked unsaved.
    ///
    /// The value is written onto the **kept** spec by the path [`Self::set_axis_row`]
    /// keeps it by, so what the preview draws is what keeping it draws, and a
    /// value typed after another previews the new one alone. A value that is no
    /// edit — brightfield's own, or what the file already says — puts the kept
    /// page back, which is how a field typed back to the title the axis already
    /// has draws the chart as it was. Returns whether the page drawn changed.
    pub fn preview_axis_row(&mut self, plot: usize, edit: &RowEdit) -> bool {
        self.preview_axis_row_layer(plot, 0, edit, &[])
    }

    /// As [`Self::preview_axis_row`], with the mark's rows written on `layer`,
    /// as [`Self::set_axis_row_layer`] writes them.
    pub fn preview_axis_row_layer(
        &mut self,
        plot: usize,
        layer: usize,
        edit: &RowEdit,
        table: &[ColumnProfile],
    ) -> bool {
        self.settle_shelf_keep();
        self.return_to_now();
        let Some((path, kept_spec)) = self.shelf_kept_target(plot) else {
            return false;
        };
        if self.refuse_edit_on_named_chart_plot(plot) {
            self.drop_shelf_preview();
            return false;
        }
        let has_named_charts = self
            .shelf_kept_page()
            .is_some_and(|(live, _)| live.names_charts());
        let rule = self.row_rule_written(plot, &kept_spec, &path, edit);
        let on = RowLayer {
            index: layer,
            table,
        };
        match Self::axis_row_written(&kept_spec, &path, on, edit, has_named_charts, &rule) {
            Ok(Some((spec, applied))) => self.install_shelf_preview(
                spec,
                layer,
                edit.channel,
                String::new(),
                Some(edit.row),
                applied,
            ),
            Ok(None) => self.drop_shelf_preview(),
            Err(refusal) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault::new(SHELF_REFUSED, refusal.to_string()));
                false
            }
        }
    }

    /// `edit` written onto `before`, the plot at `path`: the spec it makes and the
    /// edit applied, or `None` where the spec already reads as asked or the row
    /// has no key to write.
    ///
    /// The value goes in as the type the key takes, and one equal to brightfield's
    /// own comes out as the key taken out. For the title brightfield's own is the
    /// column's name, which only the plot knows, so it is read off the plot's
    /// binding; a plot that binds no column has no derived title, and no typed
    /// words equal it.
    fn axis_row_written(
        before: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        layer: RowLayer<'_>,
        edit: &RowEdit,
        has_named_charts: bool,
        rule: &crate::shelf_edit::RuleWritten,
    ) -> Result<
        Option<(brightfield_spec::ast::Spec, Vec<ChartEdit>)>,
        crate::shelf_edit::ShelfRefusal,
    > {
        use crate::shelf::SettingValue;
        use crate::shelf_edit::SettingWrite;
        if edit.row == crate::shelf::SUMMARY_ROW {
            let axis = match edit.channel {
                ShelfChannel::X => PlotAxis::X,
                ShelfChannel::Y => PlotAxis::Y,
                _ => return Ok(None),
            };
            let func = match &edit.value {
                SettingValue::Auto => edit::plot_at_path(before, &path.0)
                    .and_then(|p| crate::shelf_edit::axis_summary(p, layer.index, axis))
                    .and_then(|held| held.starts_on()),
                SettingValue::Word(word) => {
                    match crate::shelf_edit::SUMMARY_STEPS
                        .iter()
                        .find(|(w, _)| w == word)
                    {
                        Some((_, func)) => *func,
                        None => return Ok(None),
                    }
                }
                _ => return Ok(None),
            };
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_summary(
                &mut spec,
                path,
                layer.index,
                axis,
                func,
                rule,
                layer.table,
            )?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        if let SettingValue::ColourScale(write) = &edit.value {
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_colour_scale(&mut spec, path, write)?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        if edit.channel == ShelfChannel::Colour
            && edit.row == crate::shelf::SCALE_ROW
            && edit.value == SettingValue::Auto
        {
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_colour_scale(
                &mut spec,
                path,
                &crate::shelf::ColourScaleWrite::Linear,
            )?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        // A count typed into the steps row is always written: Mosaic's
        // thresholds differ from the default's, so the file names the count the
        // scale is drawn with, and auto is the default count by name.
        if let (ShelfChannel::Colour, crate::shelf::STEPS_ROW) = (edit.channel, edit.row) {
            let quantile = edit::plot_at_path(before, &path.0).is_some_and(|plot| {
                brightfield_spec::layout::resolve_colour_scale_quantile(plot, &before.params)
            });
            let count = match &edit.value {
                SettingValue::Count(count) => *count,
                SettingValue::Auto if quantile => brightfield_spec::layout::DEFAULT_QUANTILE_STEPS,
                SettingValue::Auto => brightfield_spec::layout::DEFAULT_COLOUR_STEPS,
                _ => return Ok(None),
            };
            let write = if quantile {
                crate::shelf::ColourScaleWrite::Quantile { count }
            } else {
                crate::shelf::ColourScaleWrite::Steps { count }
            };
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_colour_scale(&mut spec, path, &write)?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        // The pivot is written by name for the same reason: Mosaic's is 0. Its
        // auto is a number only the column's profile knows, which the list sends
        // as one, so an auto with no number has nothing to write.
        if edit.channel == ShelfChannel::Colour
            && edit.row == crate::shelf::PIVOT_ROW
            && edit.value == SettingValue::Auto
        {
            return Ok(None);
        }
        // On a diverging scale the scheme row chooses between brightfield's
        // pair, held as its colours, and `rdbu`, which the pair's `colorRange`
        // would otherwise cover. Either replaces colours of the analyst's own.
        if edit.channel == ShelfChannel::Colour && edit.row == crate::shelf::SCHEME_ROW {
            let rdbu = match &edit.value {
                SettingValue::Word(word) if word == "rdbu" => Some(true),
                SettingValue::Auto => Some(false),
                _ => None,
            };
            let diverging = edit::plot_at_path(before, &path.0).is_some_and(|plot| {
                brightfield_spec::layout::resolve_colour_scale_diverging(plot, &before.params)
                    && brightfield_render::scene::colour_diverging_applies(
                        &crate::shelf::coloured_marks_of(plot, None),
                    )
            });
            if let (true, Some(rdbu)) = (diverging, rdbu) {
                let mut spec = before.clone();
                let edits = crate::shelf_edit::put_diverging_scheme(&mut spec, path, rdbu)?;
                return Ok((!edits.is_empty()).then_some((spec, edits)));
            }
            // On any non-diverging scale over a rendered `colorRange` (including
            // a leftover diverging pair on a mark that ignores diverging), a
            // scheme chosen, or `⌫`, takes the colours out: they are drawn in
            // place of any scheme.
            let custom_range = edit::plot_at_path(before, &path.0)
                .is_some_and(|plot| crate::shelf::drawn_colour_range(before, plot).is_some());
            if !diverging && custom_range {
                let scheme = match &edit.value {
                    SettingValue::Word(word) => {
                        match brightfield_render::scale::SequentialScheme::from_wire(word) {
                            Some(scheme) => Some(scheme),
                            None => return Ok(None),
                        }
                    }
                    SettingValue::Auto => None,
                    _ => return Ok(None),
                };
                let mut spec = before.clone();
                let edits = crate::shelf_edit::put_scheme_over_range(&mut spec, path, scheme)?;
                return Ok((!edits.is_empty()).then_some((spec, edits)));
            }
        }
        // Colour's legend row places the legend. Right is what the colour edit
        // writes, so a file with no legend node is given one at the right
        // rather than the choice being dropped as a default.
        if edit.channel == ShelfChannel::Colour && edit.row == crate::shelf::LEGEND_ROW {
            if has_named_charts
                && brightfield_spec::layout::collect_legend_nodes(before)
                    .into_iter()
                    .any(|(_, legend)| {
                        legend.channel == brightfield_spec::vocab::LegendChannel::Color
                            && !legend.options.contains_key("for")
                    })
            {
                return Err(crate::shelf_edit::ShelfRefusal::AmbiguousColourLegend);
            }
            let at = match &edit.value {
                SettingValue::Word(word) => edit::LegendPlacement::from_wire(word),
                SettingValue::Auto => Some(edit::LegendPlacement::Right),
                _ => None,
            };
            let Some(at) = at else { return Ok(None) };
            if edit::colour_legend_placement(before, &path.0) == at {
                return Ok(None);
            }
            let mut spec = before.clone();
            let mut edits = Vec::new();
            // When moving an unnamed inline plot's legend below on a dashboard
            // with `chart:` entries, pin the fresh name chosen against the
            // resolved spec (which sees plot names inside named charts) before
            // `PlaceColourLegend` runs, so `write_chart_edit` writes that exact
            // name rather than re-picking `chart` against stand-in entries.
            let needs_pinned_name = has_named_charts
                && at == edit::LegendPlacement::Below
                && edit::colour_legends_below(before, &path.0).is_none()
                && edit::plot_at_path(before, &path.0).is_some_and(|p| {
                    !matches!(p.attributes.get("name"), Some(SpecValue::String(_)))
                });
            if needs_pinned_name {
                let name_edit = ChartEdit::SetPlotAttribute {
                    plot: path.clone(),
                    key: "name".to_string(),
                    value: SpecValue::String(edit::fresh_plot_name(before)),
                };
                edit::apply_for_fresh_load(&mut spec, &name_edit)
                    .map_err(crate::shelf_edit::ShelfRefusal::Edit)?;
                edits.push(name_edit);
            }
            let placed = ChartEdit::PlaceColourLegend {
                plot: path.clone(),
                at,
            };
            edit::apply_for_fresh_load(&mut spec, &placed)
                .map_err(crate::shelf_edit::ShelfRefusal::Edit)?;
            edits.push(placed);
            return Ok(Some((spec, edits)));
        }
        let Some(key) = crate::shelf::row_key(edit.channel, edit.row) else {
            return Ok(None);
        };
        let default = if edit.row == crate::shelf::TITLE_ROW {
            SpecValue::String(Self::derived_title(before, path, edit.channel).unwrap_or_default())
        } else if let Some(default) = crate::shelf::row_default(edit.row) {
            default
        } else {
            return Ok(None);
        };
        // `⌫` on colour's scheme row names viridis where the plot names a scheme
        // and is no edit where it names none: a saved file names the scheme it
        // is drawn in, since brightfield's default is not Mosaic's.
        if edit.row == crate::shelf::SCHEME_ROW && edit.value == SettingValue::Auto {
            let names_one =
                edit::plot_at_path(before, &path.0).is_some_and(|p| p.attributes.contains_key(key));
            if !names_one {
                return Ok(None);
            }
        }
        let write = match &edit.value {
            SettingValue::Auto if edit.row == crate::shelf::SCHEME_ROW => {
                SettingWrite::Value(SpecValue::String(
                    brightfield_render::scale::SequentialScheme::default()
                        .wire_name()
                        .to_string(),
                ))
            }
            // Mosaic reads `Fixed` with its capital.
            SettingValue::Word(word)
                if edit.row == crate::shelf::DOMAIN_ROW && word == crate::shelf::FIXED_DOMAIN =>
            {
                SettingWrite::Value(SpecValue::String("Fixed".to_string()))
            }
            SettingValue::Word(word) => SettingWrite::Value(SpecValue::String(word.clone())),
            SettingValue::Text(words) => SettingWrite::Value(SpecValue::String(words.clone())),
            SettingValue::Switch(on) => SettingWrite::Value(SpecValue::Bool(*on)),
            SettingValue::Count(n) => {
                SettingWrite::Value(SpecValue::Integer(i64::try_from(*n).unwrap_or(i64::MAX)))
            }
            SettingValue::Ends(ends) => SettingWrite::Value(SpecValue::Array(vec![
                crate::shelf_edit::number_value(ends.lo),
                crate::shelf_edit::number_value(ends.hi),
            ])),
            SettingValue::Number(n) => {
                SettingWrite::Value(crate::shelf_edit::number_value(n.get()))
            }
            // Written whole above.
            SettingValue::ColourScale(_) => return Ok(None),
            SettingValue::Auto => SettingWrite::Auto,
        };
        let mut spec = before.clone();
        // The mark's rows are options of the layer's marks.
        if edit.channel == ShelfChannel::Mark {
            let edits = crate::shelf_edit::put_mark_setting(
                &mut spec,
                path,
                layer.index,
                key,
                &default,
                &write,
            )?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        // `⌫` on the range row takes the axis's ends out wherever the file holds
        // them: a pair under `xyDomain` is handed to the other axis, which the
        // axis's own key does not name.
        if edit.row == crate::shelf::RANGE_ROW && write == SettingWrite::Auto {
            let axis = match edit.channel {
                ShelfChannel::X => PlotAxis::X,
                ShelfChannel::Y => PlotAxis::Y,
                _ => return Ok(None),
            };
            let edits = crate::shelf_edit::put_range_to_auto(&mut spec, path, axis)?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        let Some(applied) = crate::shelf_edit::put_setting(&mut spec, path, key, &default, &write)?
        else {
            return Ok(None);
        };
        let mut edits = vec![applied];
        // A scale change puts a range the file set back to auto, in the same edit.
        if edit.row == crate::shelf::SCALE_ROW {
            let axis = match edit.channel {
                ShelfChannel::X => Some(PlotAxis::X),
                ShelfChannel::Y => Some(PlotAxis::Y),
                _ => None,
            };
            if let Some(axis) = axis {
                edits.extend(crate::shelf_edit::put_range_to_auto(&mut spec, path, axis)?);
            }
        }
        Ok(Some((spec, edits)))
    }

    /// The words that add a range put back to auto to an edit's, from the spec
    /// `before` it: empty where `edits` take no range out. The range is the
    /// edited axis's own, or one named by its axis where the edit, of the other
    /// axis or of the mark, changed whether or how that axis is summarised.
    fn range_note(
        &self,
        plot: usize,
        channel: ShelfChannel,
        composed: &Composed,
        before: &brightfield_spec::ast::Spec,
        edits: &[ChartEdit],
    ) -> String {
        let Some(handle) = composed.plots.get(plot) else {
            return String::new();
        };
        // Only an axis has a range: a column put on colour takes the old
        // column's domain out, which is no range. A mark has neither axis of its
        // own, so its words name whichever range went.
        let axes = match channel {
            ShelfChannel::X => [(ShelfChannel::X, "its"), (ShelfChannel::Y, "the y")],
            ShelfChannel::Y => [(ShelfChannel::Y, "its"), (ShelfChannel::X, "the x")],
            ShelfChannel::Mark => [(ShelfChannel::X, "the x"), (ShelfChannel::Y, "the y")],
            ShelfChannel::Colour | ShelfChannel::Label | ShelfChannel::Size => {
                return String::new();
            }
        };
        let path = ComponentPath(handle.path.clone());
        let mut after = before.clone();
        for e in edits {
            if edit::apply_for_fresh_load(&mut after, e).is_err() {
                return String::new();
            }
        }
        let mut note = String::new();
        for (axis, whose) in axes {
            let range =
                |spec| self.setting_text(plot, 0, spec, &path, axis, crate::shelf::RANGE_ROW);
            // Read with no scales drawn, a range that is not set has no words.
            let ends = range(before);
            if !ends.is_empty() && range(&after).is_empty() {
                note.push_str(&format!(", and {whose} range {ends} \u{2192} auto"));
            }
        }
        note
    }

    /// The title brightfield draws on `channel`'s axis of the plot at `path` when
    /// the file names none: the name of the column the axis holds.
    fn derived_title(
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        channel: ShelfChannel,
    ) -> Option<String> {
        let plot = edit::plot_at_path(spec, &path.0)?;
        let channels = ShelfChannels::of_plot(plot)?;
        let held = match channel {
            ShelfChannel::X => channels.x,
            ShelfChannel::Y => channels.y,
            _ => return None,
        };
        held.derived_title().map(str::to_string)
    }

    /// What `channel`'s settings row `row` reads on the plot at `path` in `spec`,
    /// which stands as the page's plot number `plot`: the words the shelf names an
    /// edit by. The rows are read as the inspector reads them, with the formats the
    /// rule gives each axis's column.
    fn setting_text(
        &self,
        plot: usize,
        layer: usize,
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        channel: ShelfChannel,
        row: &str,
    ) -> String {
        edit::plot_at_path(spec, &path.0)
            .and_then(|node| {
                let channels = ShelfChannels::of_plot(node)?;
                let (x, y) = self.rule_formats(plot, layer, node, &channels);
                let marks = crate::shelf::coloured_marks_of(node, None);
                let settings = crate::shelf::ChannelSettings::of_plot_marked(
                    spec,
                    node,
                    &path.0,
                    &channels,
                    &brightfield_render::scale::ScaleSet::new(),
                    &marks,
                )
                .with_mark_layer(node, layer, &brightfield_render::scale::ScaleSet::new())
                .with_rule_formats(x.as_deref(), y.as_deref());
                settings
                    .rows(channel)
                    .iter()
                    .find(|r| r.name == row)
                    .map(|r| r.value.clone())
            })
            .unwrap_or_else(|| crate::shelf::AUTO.to_string())
    }

    /// The column each of `node`'s axes draws for on `layer`, for the page's plot number `plot`:
    /// the held column, a plain binned column (`{ bin: col }`), or, on an axis drawn from a SQL
    /// expression, the tile column when the expression names that column and no other.
    pub(crate) fn rule_columns(
        &self,
        plot: usize,
        layer: usize,
        node: &brightfield_spec::ast::PlotNode,
        channels: &ShelfChannels,
    ) -> (Option<String>, Option<String>) {
        (
            self.rule_column(plot, layer, node, &channels.x, "x")
                .map(std::borrow::Cow::into_owned),
            self.rule_column(plot, layer, node, &channels.y, "y")
                .map(std::borrow::Cow::into_owned),
        )
    }

    /// The format the rule gives each of `node`'s axes on `layer` from its column's type, for the
    /// page's plot number `plot`.
    pub(crate) fn rule_formats(
        &self,
        plot: usize,
        layer: usize,
        node: &brightfield_spec::ast::PlotNode,
        channels: &ShelfChannels,
    ) -> (Option<String>, Option<String>) {
        let rule = |axis: &Binding, key: &str| {
            let column = self.rule_column(plot, layer, node, axis, key)?;
            self.column_facts
                .get(column.as_ref())?
                .representation
                .tick_format
                .clone()
        };
        (rule(&channels.x, "x"), rule(&channels.y, "y"))
    }

    /// The column the rule reads for an axis of `node` on `layer`, the page's plot number `plot`,
    /// that holds `binding` under the channel `key`: the held column, a plain binned column
    /// (`{ bin: col }` or `{ bin: { sql: '"struct"."field"' } }`, even on draft or saved charts
    /// with no `tile_columns`), or, for a compound SQL expression, the tile column when the
    /// expression names that column and no other.
    fn rule_column<'a>(
        &'a self,
        plot: usize,
        layer: usize,
        node: &'a brightfield_spec::ast::PlotNode,
        binding: &'a Binding,
        key: &str,
    ) -> Option<std::borrow::Cow<'a, str>> {
        use std::borrow::Cow;
        match binding {
            Binding::Column(name) => Some(Cow::Borrowed(name.as_str())),
            // A count is a number of rows, whatever its column holds.
            Binding::Summary {
                func: brightfield_spec::ast::AggregateFunc::Count,
                ..
            } => None,
            Binding::Summary { column, .. } => column.as_deref().map(Cow::Borrowed),
            Binding::Expression => plain_bin_column(node, layer, key).or_else(|| {
                self.tile_columns()
                    .get(plot)
                    .map(|c| c.column.as_str())
                    .filter(|t| expression_names_only(node, key, t))
                    .map(Cow::Borrowed)
            }),
            Binding::Unset => None,
        }
    }

    /// What a generated tile writes on `axis` of the plot at `path` in `spec`, the page's plot
    /// number `plot`, for the column the axis holds: the rule's tick format for it, its name
    /// with and without the rule's unit (including any original generated unit from before an
    /// in-place preference update). Empty where the axis holds no column the rule reads.
    /// The log x axis is read apart from those ([`opened_on_log`]), off the profiles in
    /// `table`, so a page with no tile columns finds it too.
    fn rule_written(
        &self,
        plot: usize,
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        axis: PlotAxis,
        table: &[ColumnProfile],
    ) -> crate::shelf_edit::RuleWritten {
        let Some(node) = edit::plot_at_path(spec, &path.0) else {
            return crate::shelf_edit::RuleWritten::default();
        };
        let Some(channels) = ShelfChannels::of_plot(node) else {
            return crate::shelf_edit::RuleWritten::default();
        };
        let log_x = axis == PlotAxis::X && opened_on_log(node, table);
        let (binding, key) = match axis {
            PlotAxis::X => (&channels.x, "x"),
            PlotAxis::Y => (&channels.y, "y"),
        };
        let Some(column) = self.rule_column(plot, 0, node, binding, key) else {
            return crate::shelf_edit::RuleWritten {
                log_x,
                ..Default::default()
            };
        };
        let shown = self
            .column_facts
            .get(column.as_ref())
            .map(|f| &f.representation);
        let mut titles = vec![column.to_string()];
        if let Some(unit) = shown.and_then(|r| r.title_unit.as_ref()) {
            titles.push(format!("{column} ({unit})"));
        }
        if let Some(unit) = self.generated_title_unit(&column) {
            let generated = format!("{column} ({unit})");
            if !titles.contains(&generated) {
                titles.push(generated);
            }
        }
        crate::shelf_edit::RuleWritten {
            tick_format: shown.and_then(|r| r.tick_format.clone()),
            titles,
            log_x,
        }
    }

    /// What a generated tile wrote on the axis `edit` is of, which a summary that
    /// comes to count takes out. Empty for any other row, which reads none.
    fn row_rule_written(
        &self,
        plot: usize,
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        edit: &RowEdit,
    ) -> crate::shelf_edit::RuleWritten {
        let axis = match edit.channel {
            ShelfChannel::X => PlotAxis::X,
            ShelfChannel::Y => PlotAxis::Y,
            _ => return crate::shelf_edit::RuleWritten::default(),
        };
        if edit.row == crate::shelf::SUMMARY_ROW {
            // No profiles: an axis with a summary row holds no bins, so its
            // tile never opened on a log axis.
            self.rule_written(plot, spec, path, axis, &[])
        } else {
            crate::shelf_edit::RuleWritten::default()
        }
    }

    /// **The shelf's words for putting `column` on `channel`**, from the spec
    /// `before` the edit: `x axis: longitude → median_income`. A channel that
    /// held no column reads `none` and one that held an expression reads
    /// [`crate::shelf::AN_EXPRESSION`].
    fn shelf_words(
        plot: usize,
        layer: usize,
        channel: ShelfChannel,
        composed: &Composed,
        before: &brightfield_spec::ast::Spec,
        column: &str,
    ) -> String {
        if channel == ShelfChannel::Mark {
            let was = composed
                .plots
                .get(plot)
                .and_then(|h| edit::plot_at_path(before, &h.path))
                .and_then(|p| ShelfChannels::of_plot_layer(p, layer))
                .map(|c| c.mark)
                .unwrap_or_else(|| "none".to_string());
            return format!("{}: {was} \u{2192} {column}", channel.word());
        }
        let was = composed
            .plots
            .get(plot)
            .and_then(|h| edit::plot_at_path(before, &h.path))
            .and_then(|p| ShelfChannels::of_plot_layer(p, layer))
            .map(|c| c.says(channel))
            .filter(|(_, empty)| !empty)
            .map_or_else(|| "none".to_string(), |(held, _)| held);
        format!("{}: {was} \u{2192} {column}", channel.word())
    }

    /// **Take back the last column kept from the shelf**: the page is drawn
    /// from the spec the column was kept onto, and the edits it added come off
    /// the edits Save writes, so a window with no other edit is no longer marked
    /// [`Self::has_unsaved_edit`] and a Save writes no trace of it
    /// (`after_the_only_edit_is_taken_back_the_title_is_clean_and_save_writes_no_trace`).
    ///
    /// A column the list is previewing and has not kept is backed out of first,
    /// so what `u` takes back is a kept edit and not the preview. Where the shelf
    /// has no column kept since the last Save, the document is as it was; so it
    /// is where the engine would not load the page the edit began from, which
    /// leaves the edit kept and says why in [`Self::chart_fault`]. Returns
    /// the words of the edit taken back.
    pub fn undo_shelf_edit(&mut self) -> Option<String> {
        self.undo_shelf_edit_inner(true)
    }

    /// Take back the last shelf edit without touching `exploratory_moves`
    /// (called by `Step back` after it has already popped the top `ChartTweak`).
    pub(crate) fn undo_shelf_edit_from_step_back(&mut self) -> Option<String> {
        self.undo_shelf_edit_inner(false)
    }

    /// Copy each plot's current view-only `stackOffset` from `self.live` into
    /// `restored` so taking back a shelf or plot edit does not silently flip
    /// `count · share`.
    fn preserve_stack_offsets(&self, restored: &mut brightfield_spec::ast::Spec) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let current_offsets: Vec<(String, Option<SpecValue>)> =
            brightfield_spec::layout::collect_plot_nodes(live.spec())
                .into_iter()
                .map(|(path, node)| (path, node.attributes.get(STACK_OFFSET_KEY).cloned()))
                .collect();
        for (path, current_offset) in current_offsets {
            if let Some(plot) = edit::plot_at_path_mut(restored, &path) {
                match current_offset {
                    Some(val) => {
                        plot.attributes.insert(STACK_OFFSET_KEY.to_string(), val);
                    }
                    None => {
                        plot.attributes.shift_remove(STACK_OFFSET_KEY);
                    }
                }
            }
        }
    }

    fn undo_shelf_edit_inner(&mut self, sync_moves: bool) -> Option<String> {
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let (before, edit) = self.shelf_undo.take()?;
        let mut restored = before.clone();
        self.preserve_stack_offsets(&mut restored);
        let named_chart_paths = edit.before_named_chart_paths.clone();
        match self.rebuild_with_named_charts(restored, named_chart_paths) {
            Ok((live, composed)) => {
                self.install_rebuilt_live(live, composed);
                self.publish_grid_condition();
                let KeptShelfEdit {
                    words,
                    added,
                    unstep,
                    waiting_step,
                    added_protocol_table,
                    ..
                } = edit;
                if let Some(unstep) = unstep {
                    // A step back taken back: the change it went over is held
                    // again, as it stood.
                    self.pending_edits = unstep.pending;
                    self.stepped_back = unstep.stepped;
                } else {
                    let kept = self.pending_edits.len().saturating_sub(added);
                    self.pending_edits.truncate(kept);
                }
                if let Some(step_name) = waiting_step {
                    if let Some(pos) = self
                        .waiting_steps
                        .iter()
                        .rposition(|s| s.name.eq_ignore_ascii_case(&step_name))
                    {
                        self.waiting_steps.remove(pos);
                    }
                    if added_protocol_table {
                        if let Some(pos) = self
                            .protocol_tables
                            .iter()
                            .rposition(|t| t.eq_ignore_ascii_case(&step_name))
                        {
                            self.protocol_tables.remove(pos);
                        }
                        if let Some(drawn_over) = self.drawn_over.as_mut() {
                            drawn_over
                                .rows
                                .retain(|(name, _)| !name.eq_ignore_ascii_case(&step_name));
                        }
                    }
                    self.layer_profiles.remove(&step_name.to_lowercase());
                    if sync_moves {
                        if let Some(pos) = self.exploratory_moves.iter().rposition(|m| {
                            matches!(
                                m,
                                super::ExploratoryMove::ChartWithStep { step_name: s, .. }
                                    if s.eq_ignore_ascii_case(&step_name)
                            )
                        }) {
                            self.exploratory_moves.remove(pos);
                        } else if let Some(pos) = self
                            .exploratory_moves
                            .iter()
                            .rposition(|m| matches!(m, super::ExploratoryMove::ChartTweak { .. }))
                        {
                            self.exploratory_moves.remove(pos);
                        }
                    }
                } else if sync_moves {
                    if let Some(pos) = self
                        .exploratory_moves
                        .iter()
                        .rposition(|m| matches!(m, super::ExploratoryMove::ChartTweak { .. }))
                    {
                        self.exploratory_moves.remove(pos);
                    }
                }
                self.canvas.invalidate();
                Some(words)
            }
            Err(e) => {
                self.shelf_undo.push(before, edit);
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                None
            }
        }
    }

    /// Take back the latest plot-level chart edit (`edit_plot`) popped by
    /// `Step back`, restoring the pre-edit spec, pending edits, and sealed
    /// shelf undo stack.
    pub fn undo_plot_edit_from_step_back(&mut self) -> Option<String> {
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let snapshot = self.plot_edit_undo.pop()?;
        let mut restored = snapshot.previous_spec.clone();
        self.preserve_stack_offsets(&mut restored);
        match self.rebuild(restored) {
            Ok((live, composed)) => {
                self.install_rebuilt_live(live, composed);
                self.publish_grid_condition();
                self.pending_edits.truncate(snapshot.pending_len_before);
                self.shelf_undo.restore_sealed(snapshot.sealed_undo);
                self.canvas.invalidate();
                Some(snapshot.summary)
            }
            Err(e) => {
                self.plot_edit_undo.push(snapshot);
                self.interaction_fault = Some(ChartFault::engine(ENGINE_REFUSED, e));
                None
            }
        }
    }

    /// The sentence the status band says while an open settings field refuses
    /// its text.
    #[must_use]
    pub fn shelf_refusal(&self) -> Option<&str> {
        self.shelf_refusal.as_deref()
    }

    /// Record this frame's open-field refusal for the status band, or clear it.
    pub fn set_shelf_refusal(&mut self, sentence: Option<String>) {
        self.shelf_refusal = sentence;
    }

    /// Note that a key performed `verb` in one of the document's panes.
    pub fn note_key_answered(&mut self, verb: &'static str) {
        self.keys_answered.push(verb);
    }

    /// The verbs a key performed in the document's panes since this was last
    /// called.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// The last column kept from the shelf since the last Save, in the shelf's
    /// words — what `u` would take back, which the status band names.
    #[must_use]
    pub fn last_shelf_edit(&self) -> Option<&str> {
        self.shelf_undo.words()
    }

    /// **Back out of the column previewed**: the kept page is put back as it
    /// stood, the viewport and ink mode the window has now carried onto it,
    /// and nothing is added to the edits Save writes. Returns whether a
    /// preview was up to back out of.
    pub fn drop_shelf_preview(&mut self) -> bool {
        self.cancel_shelf_load();
        let Some(preview) = self.shelf_preview.take() else {
            return false;
        };
        self.put_back(preview.kept, preview.kept_drags);
        self.discard_preview_parquet(preview.waiting_step.as_ref());
        true
    }

    /// Put `kept` back as the page drawn, the viewport and ink mode the window
    /// has now carried onto it: what backing out of a preview does, the
    /// shelf's column or the Versions panel's version.
    pub(super) fn put_back(
        &mut self,
        kept: (LiveDashboard, Composed),
        kept_drags: crate::interval_drag::IntervalDrags,
    ) {
        let (mut live, mut composed) = kept;
        if let Some(shown) = self.live.as_ref() {
            let moved = live.set_viewport(shown.viewport());
            let inked = live.set_mode(shown.mode());
            if moved || inked {
                self.activity.begin(Activity::EngineQuery);
                if let Ok(again) = live.present() {
                    composed = again;
                }
                self.activity.end(Activity::EngineQuery);
            }
        }
        let _ = self.replace_live(live);
        self.interval_drags = kept_drags;
        self.composed = composed;
        self.publish_grid_condition();
        self.canvas.invalidate();
        self.session_put_back = true;
    }

    /// Whether a kept session was put back as the page drawn since this was
    /// last called. A read the window could not start while that session was
    /// away (a column card's log picture) waits on it, and an idle window
    /// draws no frame to start it, so the window asks for one when this says
    /// so.
    pub fn take_session_put_back(&mut self) -> bool {
        std::mem::take(&mut self.session_put_back)
    }

    /// The column the shelf's list is drawing and has not kept, and the
    /// channel it is drawn on. The column is empty for a preview of a settings
    /// row, or of an outcome of the Change section that no row writes.
    #[must_use]
    pub fn shelf_preview(&self) -> Option<(ShelfChannel, &str)> {
        self.shelf_preview
            .as_ref()
            .map(|p| (p.channel, change::previewed_column(&p.column)))
    }
}

#[cfg(test)]
mod tests {
    use super::{expression_names_only, sql_columns};
    use brightfield_spec::edit;
    use std::collections::BTreeSet;

    /// The plot of `yaml`'s one histogram-shaped mark, with `x` written as `x`.
    fn plot_with_x(x: &str) -> brightfield_spec::ast::Spec {
        let text = format!(
            "data:\n  t:\n    - {{ revenue: 1, units: 2 }}\nplot:\n  - mark: rectY\n    data: {{ from: t }}\n    x: {x}\n    y: {{ count: }}\nwidth: 600\nheight: 300\n"
        );
        brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
            .expect("the spec parses")
            .spec
    }

    fn names_only(x: &str, column: &str) -> bool {
        let spec = plot_with_x(x);
        let plot = edit::plot_at_path(&spec, "root").expect("a plot");
        expression_names_only(plot, "x", column)
    }

    /// A bin over one column's expression follows that column; Debug-only names such as
    /// `steps` or `operand` match nothing, and a second column in the expression
    /// takes the claim away.
    #[test]
    fn an_expression_names_the_tile_column_only_when_it_names_no_other() {
        assert!(names_only(
            "{ bin: { sql: '\"revenue\" / 1e9' } }",
            "revenue"
        ));
        assert!(names_only("{ bin: revenue }", "revenue"));
        assert!(
            !names_only("{ bin: { sql: '\"revenue\" / 1e9' } }", "operand"),
            "a name the expression does not hold, even one the AST's own words spell"
        );
        assert!(!names_only("{ bin: { sql: '\"revenue\" / 1e9' } }", "sql"));
        assert!(
            !names_only("{ bin: { sql: '\"revenue\" / \"units\"' } }", "revenue"),
            "a ratio of two columns is neither's"
        );
        assert!(!names_only("{ count: }", "revenue"));
    }

    fn columns_of(sql: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        sql_columns(sql, &mut out);
        out.into_iter().collect()
    }

    /// The scan reads a quote escaped inside an identifier, as the generator writes one, and
    /// counts no type, keyword or table name as a column.
    #[test]
    fn an_sql_expression_names_its_columns_and_no_keyword_type_or_table() {
        assert_eq!(columns_of(r#""a""b" / 1e9"#), [r#"a"b"#]);
        assert!(names_only(r#"{ bin: { sql: '"a""b" / 1e9' } }"#, r#"a"b"#));
        assert!(names_only(
            r#"{ bin: { sql: '"category"."revenue" / 1e9' } }"#,
            "category.revenue"
        ));
        assert!(!names_only(
            r#"{ bin: { sql: '"category"."revenue" / 1e9' } }"#,
            "revenue"
        ));
        assert!(!names_only(
            r#"{ bin: { sql: '"category"."revenue" / "units"' } }"#,
            "category.revenue"
        ));
        assert_eq!(columns_of("revenue::FLOAT / 1e9"), ["revenue"]);
        assert_eq!(columns_of("CAST(revenue AS VARCHAR)"), ["revenue"]);
        assert_eq!(columns_of("CAST(revenue AS DECIMAL(18, 2))"), ["revenue"]);
        assert_eq!(
            columns_of("revenue IS NOT NULL AND flag = TRUE"),
            ["flag", "revenue"]
        );
        assert_eq!(columns_of("t.revenue / 1e9"), ["revenue"]);
        assert_eq!(columns_of(r#""t"."revenue" / 1e9"#), ["revenue"]);
        assert_eq!(columns_of("'it''s' || name"), ["name"]);
        assert_eq!(
            columns_of(r#""rev"#),
            ["rev"],
            "an unclosed quote ends the text"
        );
    }

    #[test]
    fn plain_bin_column_recognises_unscaled_struct_field_bin_only() {
        let plain_struct = plot_with_x(r#"{ bin: { sql: '"category"."margin"' } }"#);
        let plot = edit::plot_at_path(&plain_struct, "root").expect("plot");
        assert_eq!(
            super::plain_bin_column(plot, 0, "x").as_deref(),
            Some("category.margin")
        );

        let scaled_struct = plot_with_x(r#"{ bin: { sql: '"category"."margin" / 1e9' } }"#);
        let plot = edit::plot_at_path(&scaled_struct, "root").expect("plot");
        assert_eq!(super::plain_bin_column(plot, 0, "x"), None);
    }
}

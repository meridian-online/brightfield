//! The reads of a draft as it is edited: arc's model for it, run at each edit
//! on a preview connection kept open, the latest answer winning.
//!
//! **One worker, one connection.** [`DraftReads::start`] starts a worker that
//! opens a [`WarmPreview`] over the data file and the steps the draft reads,
//! and holds it until the reads are dropped. Opening is the slow part, the
//! file's load, and it happens once, when the draft starts.
//!
//! **An edit is read at once.** [`DraftReads::edit`] sends the request to the
//! worker with no pause. A read has two halves: arc is asked for the draft's
//! model ([`draft_model`], a child process), and then DuckDB runs that model
//! on the warm connection. The worker takes one request at a time, so one arc
//! child runs at a time. When it comes back for the next request it takes the
//! newest one waiting and drops the ones before it, which is why the last edit
//! of a burst is read however fast the burst was
//! (`the_last_edit_of_a_burst_is_always_read` in `tests/operation_reads.rs`).
//! An edit also stops the DuckDB half of the read before it, through that
//! read's [`PreviewStop`].
//!
//! **The answer shown is for the text as it stands.** Each request carries a
//! number, and an answer is taken when its number is the newest sent. An
//! answer for a request since changed is dropped where it arrives
//! (`an_answer_for_text_since_changed_is_never_shown`).
//!
//! **A refused edit keeps the last good rows.** When arc or DuckDB refuses the
//! request as it stands, [`DraftReads::refusal`] holds the reason and
//! [`DraftReads::shown`] still holds the last answer that read, which the grid
//! draws faded ([`DraftReads::faded`]). While a newer request is being read
//! and has not been refused, the last good rows are drawn as they were: a
//! fade at each keystroke would flicker for the tenth of a second arc takes.
//!
//! **A table too large or too slow to preview still answers.** arc's model is
//! in the answer, for the Editor and for keeping the draft, with an empty page
//! and [`DraftAnswer::unread`] saying why there are no rows.

use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;

use brightfield_engine::{
    preview_ddl_stoppable, preview_local_model_stoppable, preview_standalone_model_stoppable,
    DdlPreview, PreviewBounds, PreviewExtensionRequest, PreviewOp, PreviewRefusal, PreviewStop,
    WarmPreview, PREVIEW_DEADLINE, PREVIEW_FILE_LIMIT_BYTES,
};

use super::draft::{draft_model, DraftModel};
use crate::data_grid::{GridPage, PreviewHooks, PREVIEW_ROWS};
use crate::extensions_ensure::run_inside_gate_with_ensure;
use crate::operation::StepRequest;
use crate::typed_sql::TypedSource;

/// Additional join-workbench inputs passed to [`DraftReads::edit_with_join`]
/// for a live `join-tables` draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinDraftRead {
    /// Join profile request evaluated on the open `WarmPreview` connection.
    pub profile_req: brightfield_engine::join_profile::JoinProfileRequest,
    /// Optional CTAS SQL replacing `arc`'s generated join model while pre-join
    /// key cleaning is active on the draft.
    pub override_sql: Option<String>,
    /// Optional ephemeral `WHERE` predicate for an active
    /// `TabMode::SurvivingSlice` tab, applied to preview rows without altering
    /// `DraftAnswer::model`.
    pub slice_where: Option<String>,
    /// Optional read-only diagnostic sub-grid query evaluated when a
    /// `TabMode::ReadOnlySubGrid` tab is active.
    pub subgrid_sql: Option<String>,
}

/// What a read of a draft answered.
#[derive(Clone, Debug)]
pub struct DraftAnswer {
    /// The request that was read.
    pub request: StepRequest,
    /// The step's name the request was read under.
    pub name: String,
    /// arc's model for it, with arc's notes.
    pub model: DraftModel,
    /// The first page of the rows the model makes.
    pub page: GridPage,
    /// How many rows the model makes.
    pub rows: u64,
    /// How many rows the table the draft is on holds.
    pub rows_in: u64,
    /// Each column the model makes with its count of missing values.
    pub missing: Vec<(String, u64)>,
    /// Why the page is empty, when the rows were not read: the table is too
    /// large to preview, the read ran past its deadline, or the draft reads a
    /// file, whose rows are read once it is kept.
    pub unread: Option<String>,
    /// Live join quality profile computed on the warm connection for a
    /// `join-tables` draft, when available.
    /// `Err` carries why the join could not be profiled.
    pub join_profile: Option<Result<brightfield_engine::join_profile::JoinProfile, String>>,
    /// Read-only diagnostic sub-grid page computed on the warm connection when
    /// a `TabMode::ReadOnlySubGrid` tab is active on a `join-tables` draft.
    pub join_subgrid: Option<GridPage>,
}

/// One request sent to the worker.
struct Ask {
    number: u64,
    name: String,
    request: StepRequest,
    prelude: Option<String>,
    join: Option<JoinDraftRead>,
    stop: PreviewStop,
}

/// What the worker sends back: calm progress updates while installing a missing
/// DuckDB extension, an initial overlap-ranked key proposal for `join-tables`,
/// or the final answer / refusal for `number`. A read that was stopped sends no
/// answer.
enum WorkerMsg {
    Status(u64, Option<String>),
    JoinProposal(Option<super::join_tables::Keys>),
    Answer(u64, Result<Box<DraftAnswer>, String>),
}

/// The newest draft request sent to the worker, kept so unchanged frames skip
/// re-running it.
type AskedDraft = (
    String,
    StepRequest,
    Option<String>,
    Option<JoinDraftRead>,
    PreviewStop,
);

/// **The reads of one draft**, from its start to its being kept or dropped.
/// Dropping it ends the worker and closes the preview connection.
pub struct DraftReads {
    asks: Option<Sender<Ask>>,
    told: Receiver<WorkerMsg>,
    /// The number of the newest request sent; 0 before the first.
    newest: u64,
    /// The newest request sent, with its name, optional prelude SQL, optional
    /// join profile inputs, and the switch that stops it.
    asked: Option<AskedDraft>,
    current: Option<DraftAnswer>,
    shown: Option<DraftAnswer>,
    refusal: Option<String>,
    /// Calm non-blocking progress message while Studio installs a missing
    /// DuckDB extension (for example `"Installing webbed…"`).
    status: Option<String>,
    /// Status from the worker's initial warm-connection open (`number == 0`),
    /// kept visible across edits until the initial open finishes.
    warming_status: Option<String>,
    /// Whether the worker is still sampling candidate join keys on initial open.
    join_proposal_pending: bool,
    /// Ranked default join keys returned by the worker, waiting for the host to take.
    join_proposal: Option<Option<super::join_tables::Keys>>,
    read_count: Arc<std::sync::atomic::AtomicUsize>,
    /// Stopped when the reads are dropped: it ends the open, if the table is
    /// still loading, and tells the worker to read no more.
    over: PreviewStop,
    hooks: PreviewHooks,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for DraftReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftReads")
            .field("newest", &self.newest)
            .field("answered", &self.current.is_some())
            .field("refusal", &self.refusal)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// The warm connection, once it has been asked for: open, closed pending
/// reopen (for example after an extension growth refusal on an earlier edit),
/// or why it cannot preview.
enum Warm {
    /// Boxed, as a connection is much larger than a reason.
    Open(Box<WarmPreview>),
    /// Closed so the next edit reopens with its required extensions.
    Closed,
    /// The table cannot be previewed, and a read answers with no rows and
    /// this reason.
    Unread(String),
    /// The connection could not be opened, in DuckDB's words.
    Refused(String),
}

impl DraftReads {
    /// Start the reads of a draft against `source`. `upstream_of` names the
    /// tables the draft reads, so the worker makes the steps those come from,
    /// and theirs, once. `wake` is called from the worker when an answer is
    /// ready.
    pub fn start(
        source: TypedSource,
        upstream_of: Vec<String>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_under(source, upstream_of, PREVIEW_FILE_LIMIT_BYTES, wake)
    }

    /// [`Self::start`] under a file-size limit of `file_limit` bytes, so a test
    /// can reach a table too large to preview without a large file.
    #[doc(hidden)]
    pub fn start_under(
        source: TypedSource,
        upstream_of: Vec<String>,
        file_limit: u64,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_with(
            source,
            upstream_of,
            file_limit,
            PreviewHooks::default(),
            None,
            wake,
        )
    }

    /// [`Self::start`], with the worker reading behind `hooks`: the gate a
    /// document's own previews read behind, so a draft's reads take turns with
    /// them.
    pub(crate) fn start_behind(
        source: TypedSource,
        upstream_of: Vec<String>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_with(
            source,
            upstream_of,
            PREVIEW_FILE_LIMIT_BYTES,
            hooks,
            None,
            wake,
        )
    }

    /// [`Self::start_behind`], additionally sampling candidate join keys on the
    /// warm connection right after it opens for `join-tables`.
    pub(crate) fn start_behind_with_join_proposal(
        source: TypedSource,
        upstream_of: Vec<String>,
        hooks: PreviewHooks,
        join_seed: super::join_tables::JoinKeySeed,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_with(
            source,
            upstream_of,
            PREVIEW_FILE_LIMIT_BYTES,
            hooks,
            Some(join_seed),
            wake,
        )
    }

    fn start_with(
        source: TypedSource,
        upstream_of: Vec<String>,
        file_limit: u64,
        hooks: PreviewHooks,
        join_seed: Option<super::join_tables::JoinKeySeed>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let join_proposal_pending = join_seed.is_some();
        let (asks, asked) = channel::<Ask>();
        let (tell, told) = channel::<WorkerMsg>();
        let over = PreviewStop::default();
        let dropped = over.clone();
        let read_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = read_count.clone();
        let worker_hooks = hooks.clone();
        let worker = crate::window::spawn_worker("draft-reads", move || {
            let emit_status = |number: u64, msg: Option<String>| {
                let _ = tell.send(WorkerMsg::Status(number, msg));
                wake();
            };
            let initial_upstream = source.chain_reading(&upstream_of);
            let initial_exts = source.extensions_for_chain(&initial_upstream, &[], None);
            let initial_xy = initial_upstream
                .iter()
                .any(|(_, op)| brightfield_engine::op_needs_geometry_always_xy(op));
            let worker_ctx = DraftWorkerCtx {
                source: &source,
                upstream_of: &upstream_of,
                file_limit,
                dropped: &dropped,
                hooks: &worker_hooks,
            };
            let Some(initial_open) = open_warm_with_ensure(
                &worker_ctx,
                &initial_exts,
                initial_xy,
                &dropped,
                &mut |msg| emit_status(0, Some(msg.to_owned())),
            ) else {
                return;
            };
            emit_status(0, None);
            let mut warm = match initial_open {
                OpenWarm::Open(preview) => Warm::Open(preview),
                OpenWarm::Unread(why) => Warm::Unread(why),
                // Keep transient extension refusals (e.g. offline install
                // failure) as `Warm::Closed` so subsequent edits retry once the
                // analyst reconnects or installs the extension.
                OpenWarm::Refused {
                    transient: true, ..
                } => Warm::Closed,
                OpenWarm::Refused {
                    why,
                    transient: false,
                } => Warm::Refused(why),
            };
            if dropped.is_stopped() {
                return;
            }
            if let Some(seed) = join_seed {
                let proposed = match &warm {
                    Warm::Open(preview) => {
                        let left_names = seed.left_column_names();
                        let right_names = seed.right_column_names();
                        let left_priority = seed.left_priority_columns();
                        let right_priority = seed.right_priority_columns();
                        let semantic_pairs = seed.semantic_pairs();
                        let req = brightfield_engine::JoinSampleRequest {
                            left_table: &seed.left_table,
                            right_table: &seed.right_table,
                            left_columns: &left_names,
                            right_columns: &right_names,
                            left_priority: &left_priority,
                            right_priority: &right_priority,
                            semantic_pairs: &semantic_pairs,
                            cursor_column: seed.cursor_column.as_deref(),
                        };
                        match worker_hooks.read_inside_until(
                            || dropped.is_stopped(),
                            || preview.sample_join_candidates(&req, &dropped),
                        ) {
                            Some(Ok(sampled)) => {
                                super::join_tables::rank_join_keys(&seed, &sampled)
                            }
                            Some(Err(_)) => super::join_tables::fallback_unmeasured_keys(&seed),
                            None => return,
                        }
                    }
                    _ => super::join_tables::fallback_unmeasured_keys(&seed),
                };
                if dropped.is_stopped() {
                    return;
                }
                if tell.send(WorkerMsg::JoinProposal(proposed)).is_err() {
                    return;
                }
                wake();
            }
            while let Ok(mut ask) = asked.recv() {
                // The newest request waiting is the one read; the ones before
                // it are for text since changed.
                loop {
                    match asked.try_recv() {
                        Ok(newer) => ask = newer,
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                // The reads were dropped while this request waited: no arc
                // child is started for a draft that is gone.
                if dropped.is_stopped() {
                    return;
                }
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let ask_number = ask.number;
                let answer = read(&worker_ctx, &mut warm, &ask, &mut |msg| {
                    emit_status(ask_number, Some(msg.to_owned()))
                });
                if let Some(answer) = answer {
                    if tell.send(WorkerMsg::Answer(ask.number, answer)).is_err() {
                        return;
                    }
                    wake();
                }
            }
        });
        Self {
            asks: Some(asks),
            told,
            newest: 0,
            asked: None,
            current: None,
            shown: None,
            refusal: None,
            status: None,
            warming_status: None,
            join_proposal_pending,
            join_proposal: None,
            read_count,
            over,
            hooks,
            worker: Some(worker),
        }
    }

    /// Note that the draft is now `request`, to be recorded as `name`, and
    /// read it at once. The same request under the same name as the last is
    /// not read again. A read under way for the request before it is stopped,
    /// and its answer is dropped when it comes.
    pub fn edit(&mut self, name: &str, request: StepRequest) {
        self.edit_with_prelude(name, request, None);
    }

    /// [`Self::edit`], with optional in-memory DuckDB SQL (`prelude`) executed
    /// ahead of arc's model on the warm connection (used by `patch-rows` to
    /// materialise staged grid edits without writing to disk).
    pub fn edit_with_prelude(&mut self, name: &str, request: StepRequest, prelude: Option<String>) {
        self.edit_with_join(name, request, prelude, None);
    }

    /// [`Self::edit_with_prelude`], additionally carrying live join profile /
    /// diagnostic sub-grid parameters for `join-tables` drafts.
    pub fn edit_with_join(
        &mut self,
        name: &str,
        request: StepRequest,
        prelude: Option<String>,
        join: Option<JoinDraftRead>,
    ) {
        if let Some((last_name, last, last_prelude, last_join, stop)) = &self.asked {
            if last_name == name
                && *last == request
                && *last_prelude == prelude
                && *last_join == join
            {
                return;
            }
            stop.stop();
        }
        self.newest += 1;
        self.current = None;
        self.refusal = None;
        self.status = None;
        let stop = PreviewStop::default();
        self.asked = Some((
            name.to_string(),
            request.clone(),
            prelude.clone(),
            join.clone(),
            stop.clone(),
        ));
        // A worker that has gone leaves the request unanswered, which the
        // window shows as a read still under way.
        if let Some(asks) = &self.asks {
            let _ = asks.send(Ask {
                number: self.newest,
                name: name.to_string(),
                request,
                prelude,
                join,
                stop,
            });
        }
    }

    /// Take what the worker has answered. `true` when what [`Self::current`],
    /// [`Self::shown`], [`Self::refusal`], or [`Self::status`] answers has changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.told.try_recv() {
            match msg {
                WorkerMsg::Status(0, status) => {
                    if self.warming_status != status {
                        self.warming_status = status;
                        changed = true;
                    }
                }
                WorkerMsg::Status(number, status) => {
                    if number == self.newest && self.status != status {
                        self.status = status;
                        changed = true;
                    }
                }
                WorkerMsg::JoinProposal(proposed) => {
                    self.join_proposal_pending = false;
                    self.join_proposal = Some(proposed);
                    changed = true;
                }
                WorkerMsg::Answer(number, answer) => {
                    self.warming_status = None;
                    if number != self.newest {
                        continue;
                    }
                    changed = true;
                    self.status = None;
                    match answer {
                        Ok(answer) => {
                            self.shown = Some((*answer).clone());
                            self.current = Some(*answer);
                            self.refusal = None;
                        }
                        Err(why) => {
                            self.current = None;
                            self.refusal = Some(why);
                        }
                    }
                }
            }
        }
        changed
    }

    /// Calm progress text while Studio installs a missing DuckDB extension for
    /// the current draft read (for example `"Installing webbed…"`).
    #[must_use]
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref().or(self.warming_status.as_deref())
    }

    /// The answer for the request as it stands, once it has come.
    #[must_use]
    pub fn current(&self) -> Option<&DraftAnswer> {
        self.current.as_ref()
    }

    /// The last answer that read, which may be for an earlier request.
    #[must_use]
    pub fn shown(&self) -> Option<&DraftAnswer> {
        self.shown.as_ref()
    }

    /// arc's or DuckDB's words for refusing the request as it stands.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// Whether the grid draws [`Self::shown`] faded: the request as it stands
    /// was refused, and the rows are an earlier request's.
    #[must_use]
    pub fn faded(&self) -> bool {
        self.refusal.is_some() && self.shown.is_some()
    }

    /// Take the worker's ranked default join-key proposal, once ready.
    pub(crate) fn take_join_proposal(&mut self) -> Option<Option<super::join_tables::Keys>> {
        self.join_proposal.take()
    }

    /// Whether the request as it stands has been answered or refused.
    #[must_use]
    pub fn settled(&self) -> bool {
        !self.join_proposal_pending
            && (self.asked.is_none() || self.current.is_some() || self.refusal.is_some())
    }

    /// How many requests the worker has started to read: fewer than the edits
    /// sent, when a burst of them arrived while one was being read.
    #[doc(hidden)]
    #[must_use]
    pub fn reads_started(&self) -> usize {
        self.read_count.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Signal the worker to stop and close its request channel without waiting
    /// for it.
    pub(crate) fn stop(&mut self) {
        self.over.stop();
        if let Some((_, _, _, _, stop)) = &self.asked {
            stop.stop();
        }
        self.asks.take();
    }
}

impl Drop for DraftReads {
    fn drop(&mut self) {
        // The open and the read under way are of no more use, and the gate
        // they hold is another preview's to take
        // (`dropping_the_reads_ends_the_work_under_way` in
        // `tests/operation_reads.rs`). Waiting for the worker keeps it out of
        // DuckDB at process exit.
        self.stop();
        if !self.hooks.is_held() {
            crate::data_grid::join_preview_workers(self.worker.take());
        }
    }
}

/// What a draft that reads a local CSV or Parquet file says in place of rows.
pub const READ_WHEN_KEPT: &str = "The file's rows are read once the step is kept.";

/// Shared worker inputs passed to [`open_warm_with_ensure`] and [`read`].
struct DraftWorkerCtx<'a> {
    source: &'a TypedSource,
    upstream_of: &'a [String],
    file_limit: u64,
    dropped: &'a PreviewStop,
    hooks: &'a PreviewHooks,
}

enum OpenWarm {
    Open(Box<WarmPreview>),
    Unread(String),
    Refused { why: String, transient: bool },
}

/// Open the warm connection over `worker.source` and `worker.upstream_of`,
/// pre-loading `extensions` (and auto-installing missing extensions via `arc`
/// on trusted Studio Protocols, releasing the preview gate during install).
/// Returns `None` when stopped via `stop`.
fn open_warm_with_ensure(
    worker: &DraftWorkerCtx<'_>,
    extensions: &[PreviewExtensionRequest],
    geometry_always_xy: bool,
    stop: &PreviewStop,
    on_status: &mut dyn FnMut(&str),
) -> Option<OpenWarm> {
    let source = worker.source;
    let (root, upstream) = source.read_over(source.chain_reading(worker.upstream_of));
    let ctx = source.ensure_context();
    let result = run_inside_gate_with_ensure(
        worker.hooks,
        &source.extensions.coordinator,
        &ctx,
        extensions,
        stop,
        on_status,
        |preview_exts| {
            WarmPreview::open_stoppable_with_xy(
                &source.data,
                source.reader,
                &root,
                &upstream,
                worker.file_limit,
                stop,
                preview_exts,
                geometry_always_xy,
            )
        },
    )?;
    Some(match result {
        Ok(warm) => OpenWarm::Open(Box::new(warm)),
        Err(PreviewRefusal::Superseded) => return None,
        Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
            OpenWarm::Unread(why.to_string())
        }
        Err(why @ (PreviewRefusal::ExtensionsMissing(_) | PreviewRefusal::ExtensionRefused(_))) => {
            OpenWarm::Refused {
                why: why.to_string(),
                transient: true,
            }
        }
        Err(why) => OpenWarm::Refused {
            why: why.to_string(),
            transient: false,
        },
    })
}

/// Read `ask`: arc's model for it, then that model run on `warm` (reopening
/// `warm` automatically when `model.extensions` adds an extension not yet
/// loaded on the warm connection). `None` when the read was stopped.
fn read(
    worker: &DraftWorkerCtx<'_>,
    warm: &mut Warm,
    ask: &Ask,
    on_status: &mut dyn FnMut(&str),
) -> Option<Result<Box<DraftAnswer>, String>> {
    let source = worker.source;
    let upstream_of = worker.upstream_of;
    let file_limit = worker.file_limit;
    let dropped = worker.dropped;
    let hooks = worker.hooks;
    let is_stopped = || dropped.is_stopped() || ask.stop.is_stopped();
    if is_stopped() {
        return None;
    }
    let Some(runner) = &source.runner else {
        return Some(Err(
            "An operation is recorded through arc, and this window was started without it."
                .to_string(),
        ));
    };
    let model = if let Some(custom_sql) = ask.join.as_ref().and_then(|j| j.override_sql.as_ref()) {
        DraftModel {
            model: custom_sql.clone(),
            notes: Vec::new(),
            extensions: Vec::new(),
            preview_sql: None,
            outputs: Vec::new(),
        }
    } else {
        match draft_model(runner, &ask.name, &ask.request) {
            Ok(model) => model,
            Err(why) => return Some(Err(why)),
        }
    };
    if is_stopped() {
        return None;
    }
    let answer = |page: GridPage, rows, rows_in, missing, unread| {
        Some(Ok(Box::new(DraftAnswer {
            request: ask.request.clone(),
            name: ask.name.clone(),
            model: model.clone(),
            page,
            rows,
            rows_in,
            missing,
            unread,
            join_profile: None,
            join_subgrid: None,
        })))
    };
    let empty = || GridPage {
        window: 0..0,
        columns: Vec::new(),
        rows: Vec::new(),
    };
    let hidden = source.raw_columns();
    let answer_page = |page: brightfield_engine::WarmPage,
                       sources: brightfield_engine::ColumnSources| {
        let missing = page
            .missing
            .into_iter()
            .filter(|(column, _)| !hidden.contains(column))
            .collect();
        let shown = source.shown_by(&sources, &page.batches);
        answer(
            crate::data_grid::page_of_hiding(&page.batches, &shown, &hidden),
            page.rows,
            page.rows_in,
            missing,
            None,
        )
    };
    let bounds = PreviewBounds {
        file_limit_bytes: file_limit,
        deadline: PREVIEW_DEADLINE,
        stop: &ask.stop,
    };
    let draft_sql = match &ask.prelude {
        Some(prelude) => format!("{prelude}\n{}", model.model),
        None => model.model.clone(),
    };
    let upstream_chain = source.chain_reading(upstream_of);
    let required_extensions =
        source.extensions_for_chain(&upstream_chain, &model.extensions, Some(&draft_sql));
    let needs_xy = upstream_chain
        .iter()
        .any(|(_, op)| brightfield_engine::op_needs_geometry_always_xy(op))
        || brightfield_engine::model_needs_geometry_always_xy(&draft_sql);
    let ctx = source.ensure_context();

    let sink = model.sink_op();
    if let Some(PreviewOp::NotPreviewed(why)) = sink {
        return answer(empty(), 0, 0, Vec::new(), Some(why));
    }
    // A draft that reads a file makes its table from that file, which the
    // warm connection, shut since it opened, cannot reach. It answers with
    // arc's model and no rows, and says when the rows are read.
    if ask.request.long_name == "read-file" {
        let why = match crate::generated::read_file_op(&model.model, source.protocol_dir()) {
            PreviewOp::NotPreviewed(why) => why,
            _ => READ_WHEN_KEPT.to_string(),
        };
        return answer(empty(), 0, 0, Vec::new(), Some(why));
    }
    // The file reads (`read-delimited`, `list-files`, `read-columnar` and the
    // readers beside them) read local paths, folders, or globs with no
    // upstream table, so they preview on a bounded fresh in-memory connection
    // (loading declared extensions before lock). One that reads an address,
    // or that Brightfield does not preview, says Run reads it.
    if crate::generated::is_file_read(&ask.request.long_name) {
        let op = crate::generated::file_read_op(
            &ask.request.long_name,
            &model.model,
            source.protocol_dir(),
        );
        if let PreviewOp::NotPreviewed(why) = op {
            return answer(empty(), 0, 0, Vec::new(), Some(why));
        }
        let local_exts = crate::extensions_ensure::collect_preview_extensions(
            model.extensions.clone(),
            &[],
            Some(&model.model),
            None,
            &source.extensions.pins,
        );
        let result = run_inside_gate_with_ensure(
            hooks,
            &source.extensions.coordinator,
            &ctx,
            &local_exts,
            &ask.stop,
            on_status,
            |preview_exts| {
                preview_local_model_stoppable(&ask.name, &op, PREVIEW_ROWS, bounds, preview_exts)
            },
        )?;
        return match result {
            Ok(page) => answer_page(page, Default::default()),
            Err(PreviewRefusal::Superseded) => None,
            Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
                answer(empty(), 0, 0, Vec::new(), Some(why.to_string()))
            }
            Err(why) => Some(Err(why.to_string())),
        };
    }
    // `generate-rows` reads no upstream table, so it previews on a fresh
    // shut-and-locked in-memory connection even when the Protocol's root data
    // file exceeds the preview size limit.
    if ask.request.long_name == "generate-rows" {
        let op = PreviewOp::Model(model.model.clone());
        let standalone_exts = crate::extensions_ensure::collect_preview_extensions(
            model.extensions.clone(),
            &[],
            Some(&model.model),
            None,
            &source.extensions.pins,
        );
        let result = run_inside_gate_with_ensure(
            hooks,
            &source.extensions.coordinator,
            &ctx,
            &standalone_exts,
            &ask.stop,
            on_status,
            |preview_exts| {
                preview_standalone_model_stoppable(
                    &ask.name,
                    &op,
                    PREVIEW_ROWS,
                    bounds,
                    preview_exts,
                )
            },
        )?;
        return match result {
            Ok(Some(page)) => answer_page(page, Default::default()),
            Ok(None) => answer(empty(), 0, 0, Vec::new(), None),
            Err(PreviewRefusal::Superseded) => None,
            Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
                answer(empty(), 0, 0, Vec::new(), Some(why.to_string()))
            }
            Err(why) => Some(Err(why.to_string())),
        };
    }
    // `manage-ddl` may alter, truncate, drop, or index an existing table.
    // Table-less DDL (`create_table`, `drop_index` without target, `if_exists`
    // drops) runs on a fresh shut-and-locked empty connection without loading
    // the root file; DDL over tables already loaded on `warm` runs inside a
    // rolled-back transaction; DDL referencing another step's table falls back
    // to an isolated connection.
    if ask.request.long_name == "manage-ddl" {
        let op = crate::generated::manage_ddl_op_for_request(&ask.name, &ask.request, &model.model);
        let summary = match &op {
            PreviewOp::Ddl { summary, .. } => summary.clone(),
            _ => "DDL validated; Run applies this step.".to_string(),
        };
        let tables = crate::typed_sql::tables_read(&ask.request);
        let result = if tables.is_empty() {
            let standalone_exts = crate::extensions_ensure::collect_preview_extensions(
                model.extensions.clone(),
                &[],
                Some(&model.model),
                None,
                &source.extensions.pins,
            );
            run_inside_gate_with_ensure(
                hooks,
                &source.extensions.coordinator,
                &ctx,
                &standalone_exts,
                &ask.stop,
                on_status,
                |preview_exts| {
                    preview_standalone_model_stoppable(
                        &ask.name,
                        &op,
                        PREVIEW_ROWS,
                        bounds,
                        preview_exts,
                    )
                },
            )?
        } else {
            if matches!(warm, Warm::Closed)
                || matches!(warm, Warm::Open(p) if !p.has_extensions(&required_extensions) || p.has_geometry_always_xy() != needs_xy)
            {
                *warm = Warm::Closed;
                match open_warm_with_ensure(
                    worker,
                    &required_extensions,
                    needs_xy,
                    &ask.stop,
                    on_status,
                )? {
                    OpenWarm::Open(reopened) => *warm = Warm::Open(reopened),
                    OpenWarm::Unread(why) => {
                        *warm = Warm::Unread(why.clone());
                        return answer(empty(), 0, 0, Vec::new(), Some(why));
                    }
                    OpenWarm::Refused { why, .. } => return Some(Err(why)),
                }
            }
            match warm {
                Warm::Open(warm) if tables.iter().all(|t| warm.has_table(t)) => hooks
                    .read_inside_until(is_stopped, || {
                        warm.read_ddl(&op, PREVIEW_ROWS, &ask.stop)
                    })?,
                Warm::Unread(why) => {
                    return answer(empty(), 0, 0, Vec::new(), Some(why.clone()));
                }
                Warm::Refused(why) => {
                    return Some(Err(why.clone()));
                }
                Warm::Open(_) | Warm::Closed => {
                    let (root, upstream) = source.read_over(source.chain_reading(&tables));
                    let ddl_exts = source.extensions_for_chain(
                        &upstream,
                        &model.extensions,
                        Some(&model.model),
                    );
                    run_inside_gate_with_ensure(
                        hooks,
                        &source.extensions.coordinator,
                        &ctx,
                        &ddl_exts,
                        &ask.stop,
                        on_status,
                        |preview_exts| {
                            preview_ddl_stoppable(DdlPreview {
                                data: &source.data,
                                reader: source.reader,
                                root_table: &root,
                                upstream: &upstream,
                                name: &ask.name,
                                op: &op,
                                limit: PREVIEW_ROWS,
                                bounds,
                                extensions: preview_exts,
                            })
                        },
                    )?
                }
            }
        };
        return match result {
            Ok(Some(page)) => answer_page(page, Default::default()),
            Ok(None) => answer(empty(), 0, 0, Vec::new(), Some(summary)),
            Err(PreviewRefusal::Superseded) => None,
            Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
                answer(empty(), 0, 0, Vec::new(), Some(why.to_string()))
            }
            Err(why) => Some(Err(why.to_string())),
        };
    }

    // Reopen `WarmPreview` automatically when a draft edit adds an extension
    // not yet loaded before the warm connection locked, changes whether the
    // connection needs `geometry_always_xy = true`, or if an earlier extension
    // growth left `warm` closed. Edits that change neither reuse the existing
    // connection with zero reopen cost.
    if matches!(warm, Warm::Closed)
        || matches!(warm, Warm::Open(preview) if !preview.has_extensions(&required_extensions) || preview.has_geometry_always_xy() != needs_xy)
    {
        *warm = Warm::Closed;
        match open_warm_with_ensure(worker, &required_extensions, needs_xy, &ask.stop, on_status)? {
            OpenWarm::Open(reopened) => *warm = Warm::Open(reopened),
            OpenWarm::Unread(why) => {
                *warm = Warm::Unread(why.clone());
                return answer(empty(), 0, 0, Vec::new(), Some(why));
            }
            OpenWarm::Refused { why, .. } => return Some(Err(why)),
        }
    }

    let warm = match warm {
        Warm::Open(warm) => warm,
        Warm::Unread(why) => return answer(empty(), 0, 0, Vec::new(), Some(why.clone())),
        Warm::Refused(why) => return Some(Err(why.clone())),
        Warm::Closed => return None,
    };
    let preview_sql = match ask
        .join
        .as_ref()
        .and_then(|j| j.slice_where.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(pred) => wrap_ctas_with_ephemeral_where(&draft_sql, pred).unwrap_or(draft_sql),
        None => draft_sql,
    };
    let op = sink.unwrap_or(PreviewOp::Model(preview_sql));
    let read_result = hooks.read_inside_until(is_stopped, || {
        warm.read(
            &ask.name,
            ask.request.on.as_deref(),
            &op,
            PREVIEW_ROWS,
            &ask.stop,
        )
    })?;
    let mut out = match read_result {
        Ok(page) => {
            // Asked while the tables this read made are still there.
            let mut chain = upstream_chain.clone();
            chain.push((ask.name.clone(), op.clone()));
            let sources = warm.column_sources(&source.root_table, &chain);
            answer_page(page, sources)?
        }
        Err(PreviewRefusal::Superseded) => return None,
        Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
            answer(empty(), 0, 0, Vec::new(), Some(why.to_string()))?
        }
        Err(why) => {
            return Some(Err(match (why, &ask.join) {
                (PreviewRefusal::Engine(raw), Some(join)) => hooks
                    .read_inside_until(is_stopped, || {
                        warm.explain_join_error(&join.profile_req, &raw, &ask.stop)
                    })?,
                (why, _) => why.to_string(),
            }))
        }
    };
    if let (Ok(ref mut ans), Some(join)) = (&mut out, &ask.join) {
        ans.join_profile = match hooks.read_inside_until(is_stopped, || {
            warm.compute_join_profile(&join.profile_req, &ask.stop)
        })? {
            Ok(profile) => Some(Ok(profile)),
            Err(PreviewRefusal::Superseded) => return None,
            Err(why) => Some(Err(why.to_string())),
        };
        if let Some(sub_sql) = join.subgrid_sql.as_ref() {
            let ctas = format!("CREATE OR REPLACE TABLE \"__bf_subgrid\" AS {sub_sql}");
            let sub_op = PreviewOp::Model(ctas);
            ans.join_subgrid = match hooks.read_inside_until(is_stopped, || {
                warm.read("__bf_subgrid", None, &sub_op, PREVIEW_ROWS, &ask.stop)
            })? {
                Ok(sub_page) if !sub_page.batches.is_empty() => Some(crate::data_grid::page_of(
                    &sub_page.batches,
                    &crate::data_grid::Shown::new(),
                )),
                Ok(_) => warm
                    .describe_sql_columns(sub_sql)
                    .ok()
                    .map(|cols| GridPage {
                        window: 0..0,
                        columns: cols
                            .into_iter()
                            .map(|(name, storage)| crate::data_grid::GridColumn {
                                name,
                                numeric: false,
                                unit: None,
                                storage: Some(storage),
                            })
                            .collect(),
                        rows: Vec::new(),
                    }),
                Err(_) => None,
            };
        }
    }
    Some(out)
}

/// Wrap the final `CREATE OR REPLACE TABLE ... AS <select>` in `sql` with an
/// outer `SELECT * FROM (<select>) AS __bf_slice WHERE (<pred>)` so preview
/// pages reflect an ephemeral surviving-output diagnostic slice without
/// modifying `DraftAnswer::model`.
fn wrap_ctas_with_ephemeral_where(sql: &str, pred: &str) -> Option<String> {
    let mut last_ctas_end = None;
    let mut offset = 0usize;
    for line in sql.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        if !upper.starts_with("CREATE OR REPLACE TABLE ") {
            continue;
        }
        if upper.ends_with(" AS") {
            last_ctas_end = Some(offset);
        } else if let Some(as_pos) = upper.find(" AS ") {
            let lead_ws = line.len() - line.trim_start().len();
            last_ctas_end = Some(line_start + lead_ws + as_pos + 4);
        }
    }
    let body_start = last_ctas_end?;
    let head = &sql[..body_start];
    let body = sql[body_start..].trim().trim_end_matches(';').trim();
    if body.is_empty() {
        return None;
    }
    Some(format!(
        "{head}SELECT * FROM ({body}) AS __bf_slice WHERE ({pred});\n"
    ))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Dropping [`DraftReads`] while its worker is opening a warm connection
    /// over a slow upstream step stops the open and joins the worker before
    /// `drop` returns.
    #[test]
    fn dropping_draft_reads_waits_for_its_worker_to_leave_the_gate() {
        let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing.parquet");
        let source = TypedSource {
            data,
            reader: brightfield_engine::FileReader::Parquet,
            root_table: "california_housing".to_owned(),
            steps: vec![crate::generated::GeneratedStep {
                name: "slow".to_owned(),
                effect: crate::generated::StepEffect::Sql,
                on: "california_housing".to_owned(),
                reads: vec!["california_housing".to_owned()],
                argument: "select count(*) as n from range(1000000) a, range(1000000) b".to_owned(),
                extensions: Vec::new(),
            }],
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let hooks = PreviewHooks::isolated();
        let reads = DraftReads::start_behind(source, vec!["slow".to_owned()], hooks.clone(), || {});
        let deadline = Instant::now() + Duration::from_secs(10);
        while hooks.gate_live_count() == 0 {
            assert!(
                Instant::now() < deadline,
                "draft worker never entered the gate"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(reads);
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "worker still inside DuckDB after DraftReads dropped"
        );
        assert_eq!(
            hooks.live_count(),
            0,
            "worker still live after DraftReads dropped"
        );
    }

    #[test]
    fn join_proposal_falls_back_to_shared_column_when_warm_preview_is_unread() {
        use super::super::join_tables::{JoinColumnMeta, JoinKeySeed, Keys};
        let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let source = TypedSource {
            data,
            reader: brightfield_engine::FileReader::Csv,
            root_table: "california_housing_sample".to_owned(),
            steps: Vec::new(),
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let seed = JoinKeySeed {
            left_table: "california_housing_sample".to_owned(),
            right_table: "by_age".to_owned(),
            cursor_column: Some("house_age".to_owned()),
            left_columns: vec![
                JoinColumnMeta {
                    name: "median_income".to_owned(),
                    finetype: None,
                    is_primary_key: false,
                },
                JoinColumnMeta {
                    name: "house_age".to_owned(),
                    finetype: None,
                    is_primary_key: false,
                },
            ],
            right_columns: vec![JoinColumnMeta {
                name: "house_age".to_owned(),
                finetype: None,
                is_primary_key: false,
            }],
            spelled: std::collections::BTreeMap::new(),
        };
        // A 1-byte file limit forces `Warm::Unread`, simulating a table too
        // large to preview; the worker must fall back to the shared column
        // rather than discarding the default key without evidence.
        let mut reads = DraftReads::start_with(
            source,
            vec!["california_housing_sample".to_owned()],
            1,
            PreviewHooks::isolated(),
            Some(seed),
            || {},
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !reads.settled() {
            assert!(
                Instant::now() < deadline,
                "unread join proposal did not settle"
            );
            reads.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            reads.take_join_proposal(),
            Some(Some(Keys::Using(vec!["house_age".to_owned()])))
        );
    }
}

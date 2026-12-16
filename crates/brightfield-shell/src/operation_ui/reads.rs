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
    DdlPreview, PreviewBounds, PreviewExtensions, PreviewOp, PreviewRefusal, PreviewStop,
    WarmPreview, PREVIEW_DEADLINE, PREVIEW_FILE_LIMIT_BYTES,
};

use super::draft::{draft_model, DraftModel};
use crate::data_grid::{GridPage, PreviewHooks, PREVIEW_ROWS};
use crate::operation::StepRequest;
use crate::typed_sql::TypedSource;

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
}

/// One request sent to the worker.
struct Ask {
    number: u64,
    name: String,
    request: StepRequest,
    prelude: Option<String>,
    stop: PreviewStop,
}

/// What the worker sends back for the request `number`: the answer, or why it
/// was refused. A read that was stopped sends no answer.
type Told = (u64, Result<Box<DraftAnswer>, String>);

/// **The reads of one draft**, from its start to its being kept or dropped.
/// Dropping it ends the worker and closes the preview connection.
pub struct DraftReads {
    asks: Option<Sender<Ask>>,
    told: Receiver<Told>,
    /// The number of the newest request sent; 0 before the first.
    newest: u64,
    /// The newest request sent, with its name, optional prelude SQL, and the
    /// switch that stops it.
    asked: Option<(String, StepRequest, Option<String>, PreviewStop)>,
    current: Option<DraftAnswer>,
    shown: Option<DraftAnswer>,
    refusal: Option<String>,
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
            .finish_non_exhaustive()
    }
}

/// The warm connection, once it has been asked for: open, or why it is not.
enum Warm {
    /// Boxed, as a connection is much larger than a reason.
    Open(Box<WarmPreview>),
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
        Self::start_with(source, upstream_of, PREVIEW_FILE_LIMIT_BYTES, hooks, wake)
    }

    fn start_with(
        source: TypedSource,
        upstream_of: Vec<String>,
        file_limit: u64,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (asks, asked) = channel::<Ask>();
        let (tell, told) = channel::<Told>();
        let over = PreviewStop::default();
        let dropped = over.clone();
        let read_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = read_count.clone();
        let worker_hooks = hooks.clone();
        let worker = std::thread::spawn(move || {
            let Some(mut warm) = worker_hooks.read_inside_until(
                || dropped.is_stopped(),
                || open(&source, &upstream_of, file_limit, &dropped),
            ) else {
                return;
            };
            if dropped.is_stopped() {
                return;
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
                let answer = worker_hooks
                    .read_inside_until(
                        || dropped.is_stopped() || ask.stop.is_stopped(),
                        || read(&source, &mut warm, &ask, file_limit),
                    )
                    .flatten();
                if let Some(answer) = answer {
                    if tell.send((ask.number, answer)).is_err() {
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
        if let Some((last_name, last, last_prelude, stop)) = &self.asked {
            if last_name == name && *last == request && *last_prelude == prelude {
                return;
            }
            stop.stop();
        }
        self.newest += 1;
        self.current = None;
        self.refusal = None;
        let stop = PreviewStop::default();
        self.asked = Some((
            name.to_string(),
            request.clone(),
            prelude.clone(),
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
                stop,
            });
        }
    }

    /// Take what the worker has answered. `true` when what [`Self::current`],
    /// [`Self::shown`] or [`Self::refusal`] answers has changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((number, answer)) = self.told.try_recv() {
            if number != self.newest {
                continue;
            }
            changed = true;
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
        changed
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

    /// Whether the request as it stands has been answered or refused.
    #[must_use]
    pub fn settled(&self) -> bool {
        self.asked.is_none() || self.current.is_some() || self.refusal.is_some()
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
        if let Some((_, _, _, stop)) = &self.asked {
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

/// Open the warm connection over `source` and the steps that make `tables`.
fn open(source: &TypedSource, tables: &[String], file_limit: u64, stop: &PreviewStop) -> Warm {
    let (root, upstream) = source.read_over(source.chain_reading(tables));
    match WarmPreview::open_stoppable(
        &source.data,
        source.reader,
        &root,
        &upstream,
        file_limit,
        stop,
        PreviewExtensions::none(),
    ) {
        Ok(warm) => Warm::Open(Box::new(warm)),
        Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
            Warm::Unread(why.to_string())
        }
        Err(why) => Warm::Refused(why.to_string()),
    }
}

/// Read `ask`: arc's model for it, then that model run on `warm`. `None` when
/// the read was stopped, since its request has changed.
fn read(
    source: &TypedSource,
    warm: &mut Warm,
    ask: &Ask,
    file_limit: u64,
) -> Option<Result<Box<DraftAnswer>, String>> {
    let Some(runner) = &source.runner else {
        return Some(Err(
            "An operation is recorded through arc, and this window was started without it."
                .to_string(),
        ));
    };
    let model = match draft_model(runner, &ask.name, &ask.request) {
        Ok(model) => model,
        Err(why) => return Some(Err(why)),
    };
    if ask.stop.is_stopped() {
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
        })))
    };
    let empty = || GridPage {
        window: 0..0,
        columns: Vec::new(),
        rows: Vec::new(),
    };
    let hidden = source.raw_columns();
    let answer_page = |page: brightfield_engine::WarmPage| {
        let missing = page
            .missing
            .into_iter()
            .filter(|(column, _)| !hidden.contains(column))
            .collect();
        answer(
            crate::data_grid::page_of_hiding(&page.batches, &source.shown, &hidden),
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
    // `read-delimited` and `list-files` read local paths/globs with no upstream
    // table, so they preview on a bounded fresh in-memory connection.
    if matches!(
        ask.request.long_name.as_str(),
        "read-delimited" | "list-files"
    ) {
        let op = if ask.request.long_name == "read-delimited" {
            crate::generated::read_delimited_op(&model.model, source.protocol_dir())
        } else {
            crate::generated::list_files_op(&model.model, source.protocol_dir())
        };
        if let PreviewOp::NotPreviewed(why) = op {
            return answer(empty(), 0, 0, Vec::new(), Some(why));
        }
        return match preview_local_model_stoppable(
            &ask.name,
            &op,
            PREVIEW_ROWS,
            bounds,
            PreviewExtensions::none(),
        ) {
            Ok(page) => answer_page(page),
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
        return match preview_standalone_model_stoppable(
            &ask.name,
            &op,
            PREVIEW_ROWS,
            bounds,
            PreviewExtensions::none(),
        ) {
            Ok(Some(page)) => answer_page(page),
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
            preview_standalone_model_stoppable(
                &ask.name,
                &op,
                PREVIEW_ROWS,
                bounds,
                PreviewExtensions::none(),
            )
        } else {
            match warm {
                Warm::Open(warm) if tables.iter().all(|t| warm.has_table(t)) => {
                    warm.read_ddl(&op, PREVIEW_ROWS, &ask.stop)
                }
                Warm::Unread(why) => {
                    return answer(empty(), 0, 0, Vec::new(), Some(why.clone()));
                }
                Warm::Refused(why) => {
                    return Some(Err(why.clone()));
                }
                Warm::Open(_) => {
                    let (root, upstream) = source.read_over(source.chain_reading(&tables));
                    preview_ddl_stoppable(DdlPreview {
                        data: &source.data,
                        reader: source.reader,
                        root_table: &root,
                        upstream: &upstream,
                        name: &ask.name,
                        op: &op,
                        limit: PREVIEW_ROWS,
                        bounds,
                        extensions: PreviewExtensions::none(),
                    })
                }
            }
        };
        return match result {
            Ok(Some(page)) => answer_page(page),
            Ok(None) => answer(empty(), 0, 0, Vec::new(), Some(summary)),
            Err(PreviewRefusal::Superseded) => None,
            Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
                answer(empty(), 0, 0, Vec::new(), Some(why.to_string()))
            }
            Err(why) => Some(Err(why.to_string())),
        };
    }
    let warm = match warm {
        Warm::Open(warm) => warm,
        Warm::Unread(why) => return answer(empty(), 0, 0, Vec::new(), Some(why.clone())),
        Warm::Refused(why) => return Some(Err(why.clone())),
    };
    let op = match &ask.prelude {
        Some(prelude) => PreviewOp::Model(format!("{prelude}\n{}", model.model)),
        None => PreviewOp::Model(model.model.clone()),
    };
    match warm.read(
        &ask.name,
        ask.request.on.as_deref(),
        &op,
        PREVIEW_ROWS,
        &ask.stop,
    ) {
        Ok(page) => answer_page(page),
        Err(PreviewRefusal::Superseded) => None,
        Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
            answer(empty(), 0, 0, Vec::new(), Some(why.to_string()))
        }
        Err(why) => Some(Err(why.to_string())),
    }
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
            }],
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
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
}

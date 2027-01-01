//! What the window reads to say what each step lost ([`crate::step_loss`]):
//! the kind of each SQL step, how many values a step fitted to a layout could
//! not convert, the rows or values themselves when they are asked for, and
//! whether a change of a column's type would read them.
//!
//! Each is read on a worker. The database is opened read-only, with no
//! network, file or extension access, behind the gate a run takes, so a run
//! interrupts a count rather than waiting for it. Nothing is read from it
//! while the Protocol is restricted, or while its trust has been taken away and
//! a draft holds it on the canvas (`a_restricted_protocol_starts_no_query` and
//! `a_protocol_whose_trust_was_withdrawn_starts_no_query` in
//! `tests/step_loss.rs`). A step's kind is read from its text alone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use brightfield_engine::{with_run_params, PreviewStop, ProtocolDbGate};
use brightfield_protocol::silver::{retype_fit_sql, retype_preview_sql, FinetypeTransforms};
use meridian_egui::{Severity, Toast};

use crate::data_grid::{page_of, GridPage, GridPreview, Shown, PREVIEW_ROWS};
use crate::model_summary::{QueryWatchdog, READ_ONLY_SETTINGS};
use crate::protocol::{LossAsk, LossOffer, NodeView, ProtocolModel, Repair, Showing};
use crate::sql_ident::quote;
use crate::step_loss::{Held, Loss, StepKind, StepReadings, ValueCount};

use super::{spawn_worker, CanvasHolds, MeridianApp};

/// How long one read may take before it is given up.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long a read a run held up waits before it is tried again.
const RETRY: Duration = Duration::from_millis(250);

/// Why a repair is not kept while something writes in the Protocol's folder.
pub const REPAIR_WAITS: &str = "The Protocol is running, or a file is being added to it. Keep the \
     change once that finishes.";

/// The finished run whose counts are held: the Protocol folder and the run's id.
type RunKey = (PathBuf, String);

/// What came of one read of a Protocol's database.
enum Read<T> {
    Done(T),
    Failed(String),
    /// A run held the database, or the read was called off.
    Deferred,
}

/// A worker's read, called off when it is dropped.
struct Flight<K, T> {
    key: K,
    stop: PreviewStop,
    rx: Receiver<T>,
}

impl<K, T> Drop for Flight<K, T> {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl<K: PartialEq, T> Flight<K, T> {
    /// Its answer: `Ok(None)` while it is still reading, and an error once the
    /// worker has gone without one.
    fn poll(&self) -> Result<Option<T>, ()> {
        match self.rx.try_recv() {
            Ok(answer) => Ok(Some(answer)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(()),
        }
    }
}

/// The rows or values the grid was asked to show, and what has been read.
pub(super) struct Asked {
    dir: PathBuf,
    run: String,
    step: String,
    showing: Showing,
    /// The query of them.
    sql: String,
    /// The line over the rows.
    line: String,
    /// The node whose grid they are shown in.
    node: brightfield_protocol::graph::AssetId,
    read: Option<Result<GridPage, String>>,
    /// Whether the grid holds what `read` holds.
    in_grid: bool,
}

/// A SQL step on screen: its text, whether the run's tables can still say what
/// it lost, and whether a later step changes the table it makes.
struct SqlStep {
    name: String,
    sql: String,
    stands: bool,
    output_changed_later: bool,
}

/// What each step's text does, and the views it makes.
type Kinds = BTreeMap<String, (StepKind, Vec<String>)>;

/// A step's count and the text of the step it was made for.
type Counts = BTreeMap<String, (String, ValueCount)>;

/// The step a repair was looked for, and in which run.
type RepairKey = (RunKey, String);

/// What the window holds of the steps' losses.
#[derive(Default)]
pub(super) struct StepLossHost {
    /// Each step text's kind.
    kinds: Kinds,
    kinds_flight: Option<Flight<(), Kinds>>,
    counts: Option<(RunKey, Counts)>,
    count_flight: Option<Flight<(RunKey, String, String), Read<u64>>>,
    asked: Option<Asked>,
    asked_flight: Option<Flight<(), Read<GridPage>>>,
    refused: Option<(String, String)>,
    repair: Option<(RepairKey, Option<Repair>)>,
    repair_flight: Option<Flight<RepairKey, Read<Option<Repair>>>>,
    retry: Option<Instant>,
    /// Whether a frame was asked for to read a model pane's steps once its
    /// spine is drawn.
    awaits_spine: bool,
    /// How many reads of a Protocol's database this window has started.
    reads_started: usize,
    /// The workers started and not known to have ended.
    workers: Vec<std::thread::JoinHandle<()>>,
}

/// The window waits for its workers to leave DuckDB as it goes. A process that
/// ends with one inside DuckDB frees what the worker is using, and aborts
/// (`the_window_waits_for_its_workers_as_it_goes`).
impl Drop for StepLossHost {
    fn drop(&mut self) {
        self.kinds_flight = None;
        self.count_flight = None;
        self.asked_flight = None;
        self.repair_flight = None;
        crate::data_grid::join_preview_workers(self.workers.drain(..));
    }
}

impl StepLossHost {
    /// Whether the grid shows what the repair on offer would read.
    fn shows_the_repair(&self) -> bool {
        self.asked.as_ref().is_some_and(|asked| {
            asked.showing == Showing::Repair && asked.in_grid && matches!(asked.read, Some(Ok(_)))
        })
    }

    /// Call off the reads under way, so a caller on the window's thread can
    /// take the database now. Each is started again once it may be.
    pub(super) fn give_way(&self) {
        let counting = self.count_flight.as_ref().map(|flight| &flight.stop);
        let showing = self.asked_flight.as_ref().map(|flight| &flight.stop);
        let repairing = self.repair_flight.as_ref().map(|flight| &flight.stop);
        for stop in [counting, showing, repairing].into_iter().flatten() {
            stop.stop();
        }
    }

    /// Hold `worker` until it ends, so the window can wait for it.
    fn hold(&mut self, worker: std::thread::JoinHandle<()>) {
        self.workers.retain(|held| !held.is_finished());
        self.workers.push(worker);
    }

    /// Forget what was asked of the document that was here. A count that
    /// failed is tried again, and one that stands is kept for its run.
    ///
    /// Where the same document is read again, as when the window takes the
    /// table whose rows were just asked for, the ask stands and its rows are
    /// put in the new grid
    /// (`the_rows_left_out_open_at_the_first_click_from_the_graph`).
    /// [`MeridianApp::lost_rows_grid_step`] lets it go where it no longer fits.
    pub(super) fn reset(&mut self, same_document: bool) {
        if same_document {
            if let Some(asked) = &mut self.asked {
                asked.in_grid = false;
            }
        } else {
            self.asked = None;
            self.asked_flight = None;
        }
        self.count_flight = None;
        self.awaits_spine = false;
        self.refused = None;
        self.repair = None;
        self.repair_flight = None;
        self.retry = None;
        if let Some((_, counts)) = &mut self.counts {
            counts.retain(|_, (_, count)| matches!(count, ValueCount::Counted(_)));
        }
    }

    /// Take what the grid was asked to show, so it outlasts the change of
    /// document that opens its table ([`Self::ask_again`]).
    pub(super) fn take_ask(&mut self) -> Option<Asked> {
        self.asked_flight = None;
        self.asked.take()
    }

    /// Ask for `asked` once more, in the grid of `node`, whose document has
    /// just been opened for it
    /// (`rows_asked_for_in_a_step_open_over_another_tables_grid`).
    pub(super) fn ask_again(
        &mut self,
        asked: Option<Asked>,
        node: &brightfield_protocol::graph::AssetId,
    ) {
        self.asked = asked.map(|asked| Asked {
            node: node.clone(),
            in_grid: false,
            ..asked
        });
    }

    /// Whether a read held up by a run may be tried again yet.
    fn may_read(&mut self, ctx: &egui::Context) -> bool {
        if let Some(at) = self.retry {
            let now = Instant::now();
            if now < at {
                ctx.request_repaint_after(at - now);
                return false;
            }
            self.retry = None;
        }
        true
    }

    fn hold_off(&mut self, ctx: &egui::Context) {
        self.retry = Some(Instant::now() + RETRY);
        ctx.request_repaint_after(RETRY);
    }
}

/// Start `read` over the database of the Protocol in `dir` on a worker.
fn start<K, T: Send + 'static>(
    key: K,
    dir: &Path,
    ctx: &egui::Context,
    read: impl FnOnce(&duckdb::Connection) -> Result<T, String> + Send + 'static,
) -> (Flight<K, Read<T>>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let stop = PreviewStop::default();
    let (worker_stop, dir, ctx) = (stop.clone(), dir.to_path_buf(), ctx.clone());
    let worker = spawn_worker("bf-step-loss", move || {
        let _ = tx.send(read_database(&dir, &worker_stop, read));
        ctx.request_repaint();
    });
    (Flight { key, stop, rx }, worker)
}

/// Run `read` over the database in `dir`, unless a run holds it.
fn read_database<T>(
    dir: &Path,
    stop: &PreviewStop,
    read: impl FnOnce(&duckdb::Connection) -> Result<T, String>,
) -> Read<T> {
    let db = match arc::spec::protocol_db_path(dir) {
        Ok(db) if db.is_file() => db,
        Ok(_) => return Read::Failed("The last run's database is not in the folder.".to_string()),
        Err(e) => return Read::Failed(sentence(&e.to_string())),
    };
    let gate = ProtocolDbGate::for_db(&db);
    let _stop_guard = gate.register_stop_guard(stop);
    let _attach_guard = gate.lock_attach();
    if gate.is_run_active() || stop.is_stopped() {
        return Read::Deferred;
    }
    let Some(_lock) = crate::own_files::try_protocol_database_lock(dir) else {
        return Read::Deferred;
    };
    let conn = match duckdb::Config::default()
        .access_mode(duckdb::AccessMode::ReadOnly)
        .and_then(|config| duckdb::Connection::open_with_flags(&db, config))
    {
        Ok(conn) => conn,
        Err(e) => return Read::Failed(sentence(&e.to_string())),
    };
    let watchdog = QueryWatchdog::start(&conn, stop.clone(), DEADLINE);
    let answer = conn
        .execute_batch(READ_ONLY_SETTINGS)
        .map_err(|e| e.to_string())
        .and_then(|()| read(&conn));
    match answer {
        _ if stop.is_stopped() => Read::Deferred,
        Ok(answer) => Read::Done(answer),
        Err(_) if watchdog.was_interrupted() => Read::Failed(format!(
            "It took longer than {} seconds.",
            DEADLINE.as_secs()
        )),
        Err(e) => Read::Failed(sentence(&e)),
    }
}

/// The first line of DuckDB's message, as a sentence.
fn sentence(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default().trim();
    if line.ends_with(['.', '!', '?']) {
        line.to_string()
    } else {
        format!("{line}.")
    }
}

/// The first page of `sql`.
fn page(conn: &duckdb::Connection, sql: &str) -> Result<GridPage, String> {
    let mut statement = conn
        .prepare(&format!("SELECT * FROM ({sql}) LIMIT {PREVIEW_ROWS}"))
        .map_err(|e| e.to_string())?;
    let batches: Vec<_> = statement
        .query_arrow([])
        .map_err(|e| e.to_string())?
        .collect();
    Ok(page_of(&batches, &Shown::new()))
}

/// The types a column's values may be read as where its step could not convert
/// them: the type, how the values it is for are written, as a regular
/// expression, and how to say that. A percentage is not among them, since
/// reading a column as one rescales the values it already holds. A currency
/// amount is kept to two decimal places, so one written with more is not of its
/// kind: reading it would round it
/// (`an_amount_the_repair_would_round_is_not_one_it_is_for`).
const REPAIRS: &[(&str, &str, &str)] = &[
    (
        "finance.currency.amount",
        r"\s*-?[$£€¥]\s?-?(\d{1,3}(,\d{3})+|\d+)(\.\d{1,2})?\s*",
        "with a currency sign",
    ),
    (
        "representation.numeric.decimal_number",
        r"\s*-?\d{1,3}(,\d{3})+(\.\d+)?\s*",
        "with commas between the thousands",
    ),
];

/// The repair of `table`, the first that reads values its step could not
/// convert and leaves each value it reads now as it is. A folded dataset's
/// columns are typed by that dataset's own step, so none is offered here.
fn repair_of(
    conn: &duckdb::Connection,
    model: &brightfield_ossie::Model,
    step: &str,
    table: &str,
) -> Result<Option<Repair>, String> {
    let columns: Vec<String> = conn
        .prepare(&format!(
            "SELECT DISTINCT \"column\" FROM {} ORDER BY 1",
            quote(&format!("{table}__failed"))
        ))
        .and_then(|mut read| read.query_map([], |r| r.get(0))?.collect())
        .map_err(|e| e.to_string())?;
    let transforms = FinetypeTransforms::vendored();
    for column in &columns {
        for &(finetype, written_as, written) in REPAIRS {
            let Some(sql) =
                retype_fit_sql(model, table, column, (finetype, written_as), &transforms)
            else {
                continue;
            };
            // A column of dates has no number to compare, and DuckDB refuses
            // the query: there is no repair for it here.
            let fit = conn.query_row(&sql, [], |r| Ok((r.get::<_, u64>(0)?, r.get::<_, u64>(1)?)));
            if let Ok((converts, 0)) = fit {
                if converts > 0 {
                    return Ok(Some(Repair {
                        step: step.to_string(),
                        dataset: table.to_string(),
                        column: column.clone(),
                        finetype: finetype.to_string(),
                        written,
                        converts,
                    }));
                }
            }
        }
    }
    Ok(None)
}

impl MeridianApp {
    /// How many reads of a Protocol's database the window has started to say
    /// what a step lost: a test hook.
    #[must_use]
    pub fn step_loss_reads_started(&self) -> usize {
        self.step_loss.reads_started
    }

    /// Why no query is started over the Protocol's tables, while none is.
    fn step_queries_held(&self) -> Option<Held> {
        let beyond = self.restricted.as_ref().and_then(|r| r.beyond.as_ref());
        if let Some(beyond) = beyond {
            let row = if !beyond.wants_newer() && !beyond.full_edition_runs_it() {
                "not counted: Brightfield cannot run this Protocol"
            } else if beyond.wants_newer() {
                "not counted: this Protocol needs a newer Brightfield"
            } else {
                "not counted: this edition cannot run this Protocol"
            };
            return Some(Held {
                row,
                said: format!(
                    "{} Its tables are not read.",
                    crate::beyond_edition::sentence(beyond)
                ),
            });
        }
        (self.restricted.is_some() || self.held_untrusted().is_some()).then(|| Held {
            row: "not counted until this Protocol is trusted",
            said: "This Protocol is not trusted, so its tables are not read. Trust it in the \
                   banner above the canvas to see what this step lost."
                .to_string(),
        })
    }

    /// The Protocol whose steps the spine lists, and its folder: the model
    /// pane's own reading of it while the model is on the canvas.
    fn steps_on_screen(&self) -> Option<(&ProtocolModel, PathBuf)> {
        if let Some(pane) = self.model.as_ref().filter(|pane| pane.shown()) {
            let model = pane.spine_protocol()?;
            return Some((model, pane.doc.protocol.dir.clone()));
        }
        let model = &self.protocol.doc.model;
        let dir = self
            .open_protocol_dir()
            .or_else(|| model.protocol_dir().map(Path::to_path_buf))?;
        Some((model, dir))
    }

    /// Read what the steps on screen lost, a worker at a time, and hand what is
    /// known to the spine and the Step section.
    pub(super) fn poll_step_loss(&mut self, ctx: &egui::Context) {
        let held = self.step_queries_held();
        if held.is_some() {
            let host = &mut self.step_loss;
            host.count_flight = None;
            host.repair_flight = None;
            host.repair = None;
            host.asked = None;
            host.asked_flight = None;
        }
        let Some((model, dir)) = self.steps_on_screen() else {
            // The model pane reads its Protocol as its spine is first drawn,
            // later in this frame, so the steps are read on the next.
            if self.model.as_ref().is_some_and(|pane| pane.shown())
                && !std::mem::replace(&mut self.step_loss.awaits_spine, true)
            {
                ctx.request_repaint();
            }
            self.offer_reads_links();
            return;
        };
        let texts: Vec<(String, String)> = model
            .sql_steps()
            .map(|(step, sql)| (step.into(), sql.into()))
            .collect();
        let run = model.run().map(|run| (dir, run.run_id.clone()));
        let params = model.last_run_params();
        self.step_loss.awaits_spine = false;
        self.take_step_kinds(ctx, &texts);
        // The counts stay as they were until this frame's are put in, so the
        // spine is drawn again only where something changed.
        let mut readings = StepReadings {
            held,
            counts: self.protocol.doc.model.step_readings().counts.clone(),
            ..StepReadings::default()
        };
        let mut all_read = true;
        for (step, sql) in &texts {
            if let Some((kind, views)) = self.step_loss.kinds.get(sql) {
                readings.kinds.insert(step.clone(), kind.clone());
                readings.views.extend(views.iter().cloned());
            } else {
                all_read = false;
            }
        }
        // Which counts can be made turns on what the steps are, so the model
        // is told that first.
        self.set_step_readings(&readings);
        let Some((model, _)) = self.steps_on_screen() else {
            return;
        };
        let steps: Vec<SqlStep> = texts
            .into_iter()
            .map(|(name, sql)| SqlStep {
                stands: model.step_counts_stand(&name) && !model.input_is_gone(&name),
                output_changed_later: model.output_changed_later(&name),
                name,
                sql,
            })
            .collect();
        if let Some(run) = &run {
            // A step not read yet may make a view another reads through.
            let waits = readings.held.is_some() || !all_read;
            self.take_counts(ctx, run, &steps, &params, waits);
        }
        readings.counts.clear();
        let host = &self.step_loss;
        let counted = host
            .counts
            .as_ref()
            .filter(|(of, _)| Some(of) == run.as_ref());
        for SqlStep {
            name: step, sql, ..
        } in &steps
        {
            if let Some((_, count)) = counted
                .and_then(|(_, counts)| counts.get(step))
                .filter(|(of, _)| of == sql)
            {
                readings.counts.insert(step.clone(), count.clone());
            }
        }
        // The spine is drawn after this, so what changed is on this frame.
        self.set_step_readings(&readings);
        self.offer_reads_links();
        self.take_asked_rows(ctx);
        self.sync_repair(ctx);
        self.sync_loss_offer();
    }

    fn set_step_readings(&mut self, readings: &StepReadings) {
        self.protocol.doc.model.set_step_readings(readings);
        if let Some(pane) = self.model.as_mut() {
            pane.set_step_readings(readings);
        }
    }

    /// Read the kind of each step text not read yet.
    fn take_step_kinds(&mut self, ctx: &egui::Context, steps: &[(String, String)]) {
        let host = &mut self.step_loss;
        if let Some(flight) = &host.kinds_flight {
            match flight.poll() {
                Ok(None) => return,
                Ok(Some(kinds)) => {
                    // Only the texts on screen are kept, so typing into a step
                    // does not grow this.
                    host.kinds
                        .retain(|sql, _| steps.iter().any(|(_, held)| held == sql));
                    host.kinds.extend(kinds);
                }
                Err(()) => {}
            }
            host.kinds_flight = None;
        }
        let unread: Vec<String> = steps
            .iter()
            .map(|(_, sql)| sql.clone())
            .filter(|sql| !host.kinds.contains_key(sql))
            .collect();
        if unread.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let stop = PreviewStop::default();
        let worker_stop = stop.clone();
        let worker = spawn_worker("bf-step-kinds", move || {
            let kinds = unread
                .into_iter()
                .take_while(|_| !worker_stop.is_stopped())
                .map(|sql| {
                    let kind = crate::step_loss::kind_of(&sql);
                    let views = brightfield_engine::sql_ast::views_made(&sql);
                    let views = views.iter().map(|view| view.to_lowercase()).collect();
                    (sql, (kind, views))
                })
                .collect();
            let _ = tx.send(kinds);
            ctx.request_repaint();
        });
        host.kinds_flight = Some(Flight { key: (), stop, rx });
        host.hold(worker);
    }

    /// Count the values each layout step of `run` could not convert, and the
    /// rows a filter left out where the run's record cannot say, once for the
    /// run, whoever started it.
    fn take_counts(
        &mut self,
        ctx: &egui::Context,
        run: &RunKey,
        steps: &[SqlStep],
        params: &BTreeMap<String, String>,
        held: bool,
    ) {
        let host = &mut self.step_loss;
        if host.counts.as_ref().is_none_or(|(of, _)| of != run) {
            host.counts = Some((run.clone(), Counts::new()));
        }
        if let Some(flight) = host.count_flight.take() {
            if flight.key.0 == *run {
                match flight.poll() {
                    Ok(None) => {
                        host.count_flight = Some(flight);
                        return;
                    }
                    Ok(Some(Read::Deferred)) | Err(()) => host.hold_off(ctx),
                    Ok(Some(answer)) => {
                        let count = match answer {
                            Read::Done(n) => ValueCount::Counted(n),
                            Read::Failed(why) => ValueCount::Failed(why),
                            Read::Deferred => unreachable!("taken above"),
                        };
                        let (_, step, sql) = flight.key.clone();
                        if let Some((_, counts)) = &mut host.counts {
                            counts.insert(step, (sql, count));
                        }
                    }
                }
            }
        }
        if held {
            return;
        }
        let next = steps.iter().filter(|step| step.stands).find_map(|held| {
            let (step, sql) = (&held.name, &held.sql);
            let count = match &host.kinds.get(sql)?.0 {
                StepKind::Layout(casts) => casts.count_sql(),
                StepKind::Filter {
                    left_out: Some(left_out),
                    ..
                } if held.output_changed_later => {
                    let left_out = with_run_params(left_out, params);
                    format!("SELECT count(*) FROM ({left_out})")
                }
                _ => return None,
            };
            let (_, counts) = host.counts.as_ref()?;
            let counted = counts.get(step).is_some_and(|(of, _)| of == sql);
            (!counted).then(|| (step.clone(), sql.clone(), count))
        });
        let Some((step, sql, count)) = next else {
            return;
        };
        if !host.may_read(ctx) {
            return;
        }
        host.reads_started += 1;
        let (flight, worker) = start((run.clone(), step, sql), &run.0, ctx, move |conn| {
            conn.query_row(&count, [], |r| r.get(0))
                .map_err(|e| e.to_string())
        });
        host.count_flight = Some(flight);
        host.hold(worker);
    }

    /// Take the page of the rows or values asked for, when it has been read.
    fn take_asked_rows(&mut self, ctx: &egui::Context) {
        let host = &mut self.step_loss;
        if let Some(flight) = host.asked_flight.take() {
            match flight.poll() {
                Ok(None) => host.asked_flight = Some(flight),
                Ok(Some(Read::Deferred)) | Err(()) => host.hold_off(ctx),
                Ok(Some(Read::Done(page))) => {
                    if let Some(asked) = &mut host.asked {
                        asked.read = Some(Ok(page));
                    }
                }
                Ok(Some(Read::Failed(why))) => {
                    if let Some(asked) = host.asked.take() {
                        host.refused = Some((asked.step, why));
                    }
                }
            }
        }
        let wanted = host.asked.as_ref().filter(|asked| asked.read.is_none());
        let Some((dir, sql)) = wanted
            .filter(|_| host.asked_flight.is_none())
            .map(|asked| (asked.dir.clone(), asked.sql.clone()))
        else {
            return;
        };
        if host.may_read(ctx) {
            host.reads_started += 1;
            let (flight, worker) = start((), &dir, ctx, move |conn| page(conn, &sql));
            host.asked_flight = Some(flight);
            host.hold(worker);
        }
    }

    /// The model the open Protocol's sources are typed from: the model pane's,
    /// or, for one source, the one its data package gives.
    fn typing_model(&self) -> Option<brightfield_ossie::Model> {
        match (&self.model, &self.own_protocol) {
            (Some(pane), _) => Some(pane.doc.model.clone()),
            (None, Some(protocol)) => crate::data_file::one_table_model(protocol).ok(),
            (None, None) => None,
        }
    }

    /// Look for a repair of the typed source the Step section describes.
    fn sync_repair(&mut self, ctx: &egui::Context) {
        if self.step_loss.repair_flight.is_some() {
            let flight = self.step_loss.repair_flight.take().expect("held above");
            match flight.poll() {
                Ok(None) => self.step_loss.repair_flight = Some(flight),
                Ok(Some(Read::Deferred)) | Err(()) => self.step_loss.hold_off(ctx),
                Ok(Some(Read::Done(found))) => {
                    self.step_loss.repair = Some((flight.key.clone(), found));
                }
                Ok(Some(Read::Failed(_))) => {
                    self.step_loss.repair = Some((flight.key.clone(), None));
                }
            }
        }
        let model = &self.protocol.doc.model;
        let wanted = self.step_queries_held().is_none().then(|| {
            let step = model.inspected_step(self.canvas_holds.node())?;
            model.not_converted_table(step)?;
            let loss = model.step_loss(step)?.loss;
            if !matches!(loss, Loss::ValuesNotConverted(n) if n > 0) {
                return None;
            }
            let table = model.label_of(model.table_made_by(step)?)?.to_string();
            let dir = self.open_protocol_dir()?;
            let run = model.run()?.run_id.clone();
            Some((((dir, run), step.to_string()), table))
        });
        let Some((key, table)) = wanted.flatten() else {
            self.step_loss.repair = None;
            self.step_loss.repair_flight = None;
            return;
        };
        let host = &mut self.step_loss;
        let known = host.repair.as_ref().is_some_and(|(of, _)| *of == key)
            || host.repair_flight.as_ref().is_some_and(|f| f.key == key);
        if known || !host.may_read(ctx) {
            return;
        }
        host.repair = None;
        let Some(model) = self.typing_model() else {
            self.step_loss.repair = Some((key, None));
            return;
        };
        let pane = self.model.as_ref().map(|pane| &pane.doc.protocol);
        let protocol = pane.or(self.own_protocol.as_ref()).cloned();
        let host = &mut self.step_loss;
        host.reads_started += 1;
        let (dir, step) = (key.0 .0.clone(), key.1.clone());
        let (flight, worker) = start(key, &dir, ctx, move |conn| {
            // Keeping it writes each typed source's files again, and what was
            // typed in one since would go.
            if protocol.is_some_and(|p| crate::own_files::any_silver_edited(&p, &model)) {
                return Ok(None);
            }
            repair_of(conn, &model, &step, &table)
        });
        host.repair_flight = Some(flight);
        host.hold(worker);
    }

    /// Say in the Step section what stands beside the counts.
    fn sync_loss_offer(&mut self) {
        let model = &self.protocol.doc.model;
        let step = model
            .inspected_step(self.canvas_holds.node())
            .map(str::to_owned);
        let host = &self.step_loss;
        let asked = host
            .asked
            .as_ref()
            .filter(|asked| Some(&asked.step) == step.as_ref());
        let repair = host.repair.as_ref().and_then(|(_, found)| found.clone());
        self.protocol.doc.loss_offer = LossOffer {
            showing: asked.map(|asked| asked.showing),
            reading: asked.is_some_and(|asked| asked.read.is_none()),
            repair_shown: host.shows_the_repair(),
            refused: host
                .refused
                .as_ref()
                .filter(|(of, _)| Some(of) == step.as_ref())
                .map(|(_, why)| why.clone()),
            repair_refused: repair.is_some().then(|| self.repair_refusal()).flatten(),
            repair,
        };
    }

    /// Why the repair on offer cannot be kept, or `None` where it can.
    fn repair_refusal(&self) -> Option<String> {
        if let Some(why) = self.edit_step_refusal() {
            return Some(why);
        }
        if self
            .editable_protocol_dir()
            .is_some_and(|dir| self.folder_is_written(&dir))
        {
            return Some(REPAIR_WAITS.to_string());
        }
        self.has_unsaved_work()
            .then(|| "Save your other changes first, or undo them.".to_string())
    }

    /// Whether a run, a preview, an add of sources or an open is writing in
    /// the Protocol folder `dir`.
    fn folder_is_written(&self, dir: &Path) -> bool {
        self.run_in_progress()
            || self.runs_folder(dir)
            || self.node_preview.runs_in(dir)
            || self.being_added_to(dir)
            || self.open_writing()
            || crate::own_files::reopen_running(dir)
    }

    /// Carry out what was asked of the Step section's account of a loss.
    pub(super) fn take_loss_ask(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.protocol.doc.take_loss_ask() else {
            return;
        };
        ctx.request_repaint();
        match ask {
            LossAsk::Show(step) => self.show_lost(&step),
            LossAsk::Back => self.close_lost_rows(),
            LossAsk::PreviewRepair => self.preview_repair(),
            LossAsk::KeepRepair => self.keep_repair(ctx),
        }
    }

    /// Put the step's own table back in the grid.
    pub(super) fn close_lost_rows(&mut self) {
        self.step_loss.asked = None;
        self.step_loss.asked_flight = None;
        self.step_loss.refused = None;
    }

    /// Open the rows `step` left out, or the values it did not convert.
    fn show_lost(&mut self, step: &str) {
        self.close_lost_rows();
        if self.step_queries_held().is_some() {
            return;
        }
        let model = &self.protocol.doc.model;
        // The values a typed source could not convert are a table of their own.
        if let Some(failed) = model.not_converted_table(step).cloned() {
            self.open_table_grid(&failed);
            return;
        }
        let Some(lost) = model.step_loss(step).and_then(|loss| match loss.loss {
            Loss::RowsLeftOut(n) => Some(crate::step_loss::rows_left_out(n)),
            Loss::ValuesNotConverted(n) => Some(crate::step_loss::values_not_converted(n)),
            _ => None,
        }) else {
            return;
        };
        let sql = match model.step_readings().kinds.get(step) {
            // The rows are of the run on screen, so the values are that run's
            // and not those typed since.
            Some(StepKind::Filter {
                left_out: Some(left_out),
                ..
            }) => with_run_params(left_out, &model.last_run_params()),
            Some(StepKind::Layout(casts)) => casts.values_sql(),
            _ => return,
        };
        self.ask_rows(step, Showing::Lost, sql, format!("{step} \u{b7} {lost}"));
    }

    /// Show the values the repair on offer would read, as it would read them.
    fn preview_repair(&mut self) {
        let Some((_, Some(repair))) = self.step_loss.repair.clone() else {
            return;
        };
        let Some(sql) = self.typing_model().and_then(|model| {
            retype_preview_sql(
                &model,
                &repair.dataset,
                &repair.column,
                &repair.finetype,
                &FinetypeTransforms::vendored(),
            )
        }) else {
            return;
        };
        self.close_lost_rows();
        let line = format!(
            "Preview \u{b7} {} in {} as this change would read them",
            crate::step_loss::values(repair.converts),
            repair.column
        );
        self.ask_rows(&repair.step, Showing::Repair, sql, line);
    }

    /// Ask for the page of `sql`, to show in the grid of the table `step` makes.
    fn ask_rows(&mut self, step: &str, showing: Showing, sql: String, line: String) {
        let model = &self.protocol.doc.model;
        let Some(node) = model.table_made_by(step).cloned() else {
            return;
        };
        let Some(run) = model.run().map(|run| run.run_id.clone()) else {
            return;
        };
        let Some(dir) = self
            .open_protocol_dir()
            .or_else(|| model.protocol_dir().map(Path::to_path_buf))
        else {
            return;
        };
        if !self.open_table_grid(&node) {
            return;
        }
        self.step_loss.asked = Some(Asked {
            dir,
            run,
            step: step.to_string(),
            showing,
            sql,
            line,
            node,
            read: None,
            in_grid: false,
        });
    }

    /// The node of the table named `table` that a step makes and the grid can
    /// show: what the Reads line links to, and what a click on it opens.
    fn step_table_named(&self, table: &str) -> Option<brightfield_protocol::graph::AssetId> {
        let model = &self.protocol.doc.model;
        model.step_tables().find_map(|(id, label)| {
            (model.has_views() && label.eq_ignore_ascii_case(table)).then(|| id.clone())
        })
    }

    /// Say which tables the inspector's Reads line may link to.
    fn offer_reads_links(&self) {
        let model = &self.protocol.doc.model;
        let links = if model.has_views() {
            model
                .step_tables()
                .map(|(_, label)| label.to_lowercase())
                .collect()
        } else {
            std::collections::BTreeSet::new()
        };
        self.charts.inspector_sections.set_links(links);
    }

    /// Go to the table the Reads line was clicked for, with the step that made
    /// it picked.
    pub(super) fn take_reads_ask(&mut self, ctx: &egui::Context) {
        let Some(table) = self.charts.inspector_sections.take_reads_ask() else {
            return;
        };
        if let Some(node) = self.step_table_named(&table) {
            self.open_table_grid(&node);
            ctx.request_repaint();
        }
    }

    /// Put the grid of `node` on the canvas with the node picked, as a click on
    /// its row does. Whether it went, which unsaved work on a chart can stop.
    fn open_table_grid(&mut self, node: &brightfield_protocol::graph::AssetId) -> bool {
        if self.canvas_shows_grid_of(node) {
            return true;
        }
        if !self.prepare_leave_panel_for_grid() {
            return false;
        }
        self.graph_reached_from = None;
        self.protocol.doc.model.select_id(node.clone());
        self.canvas_holds = CanvasHolds::View {
            node: node.clone(),
            view: NodeView::Grid,
        };
        true
    }

    fn canvas_shows_grid_of(&self, node: &brightfield_protocol::graph::AssetId) -> bool {
        matches!(&self.canvas_holds, CanvasHolds::View { node: held, view: NodeView::Grid }
            if held == node)
    }

    /// **Hand the grid the rows or values asked for**, once they are read, and
    /// name the step they are of. They are let go when the canvas moves off the
    /// step's grid or another run finishes.
    pub(super) fn lost_rows_grid_step(&mut self) -> Option<String> {
        let asked = self.step_loss.asked.as_ref()?;
        let run = self.protocol.doc.model.run().map(|run| &run.run_id);
        if !self.canvas_shows_grid_of(&asked.node)
            || run != Some(&asked.run)
            || !self.protocol.doc.model.step_counts_stand(&asked.step)
        {
            self.close_lost_rows();
            return None;
        }
        let step = asked.step.clone();
        let page = asked.read.as_ref()?.as_ref().ok()?;
        if !asked.in_grid || self.charts.doc.grid_preview().is_none() {
            let preview = GridPreview::of_lost(step.clone(), page.clone(), asked.line.clone());
            self.charts.doc.show_typed_preview(preview);
            if let Some(asked) = &mut self.step_loss.asked {
                asked.in_grid = true;
            }
            // The rail is drawn after the grid, on this same frame.
            self.protocol.doc.loss_offer.repair_shown = self.step_loss.shows_the_repair();
        }
        Some(step)
    }

    /// Whether the grid shows rows a step left out, or values it could not
    /// convert, in place of its table.
    #[must_use]
    pub fn shows_lost_rows(&self) -> bool {
        self.step_loss
            .asked
            .as_ref()
            .is_some_and(|asked| asked.in_grid)
    }

    /// **Keep the repair on offer**: the column's type is changed in the model,
    /// as the inspector's own type picker changes it, and the step that types
    /// the source runs again.
    fn keep_repair(&mut self, ctx: &egui::Context) {
        let Some((_, Some(repair))) = self.step_loss.repair.clone() else {
            return;
        };
        if !self.step_loss.shows_the_repair()
            || self.repair_refusal().is_some()
            || self.refuse_if_the_folder_is_gone(ctx)
        {
            return;
        }
        let not_changed = |why: &str| {
            Toast::new(
                Severity::Error,
                format!("{} was not changed: {why}", repair.column),
            )
        };
        if let (Some(pane), Some(model)) = (&self.model, self.typing_model()) {
            if crate::own_files::any_silver_edited(&pane.doc.protocol, &model) {
                self.toasts.push(not_changed(
                    "the SQL of a step that types a table has been edited, and this would write \
                     over it.",
                ));
                return;
            }
        }
        self.close_lost_rows();
        if self.model.is_some() {
            let edit = crate::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::Retype {
                dataset: repair.dataset.clone(),
                field: repair.column.clone(),
                finetype: repair.finetype.clone(),
            });
            self.charts.inspector_retype.choose(edit);
            self.take_inspector_retype(ctx);
            return;
        }
        // A Protocol of one source has no model file, and keeps the choice in
        // its table's data package.
        let Some(protocol) = self.own_protocol.clone() else {
            return;
        };
        let dir = protocol.dir.clone();
        self.join_workbench.worker.drain_dir(&dir);
        self.reference_joins.drain_dir(&dir);
        let before =
            match crate::data_file::retype_one_table(&protocol, &repair.column, &repair.finetype) {
                Ok(before) => before,
                Err(e) => {
                    self.toasts.push(not_changed(&e));
                    return;
                }
            };
        match self.reopen_stepped_back(ctx, &dir) {
            Ok(()) => self.toasts.push(Toast::new(
                Severity::Success,
                format!("{} is read as numbers {}", repair.column, repair.written),
            )),
            Err(e) => {
                before.restore();
                self.toasts.push(not_changed(
                    &super::protocol_versions::concise_open_failure(&e),
                ));
                // The run that failed may have made the table with the new type,
                // so the Protocol is run again as it was.
                if let Err(e) = self.reopen_stepped_back(ctx, &dir) {
                    self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_the_repair_would_round_is_not_one_it_is_for() {
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let (_, written_as, _) = REPAIRS[0];
        let is_one = |value: &str| -> bool {
            conn.query_row("SELECT regexp_full_match(?, ?)", [value, written_as], |r| {
                r.get(0)
            })
            .unwrap()
        };
        for value in ["£20", "$1,234.50", "-€3.5", "¥ 100"] {
            assert!(is_one(value), "{value}");
        }
        for value in ["£1.459", "€1.234", "20", "£"] {
            assert!(!is_one(value), "{value}");
        }
    }

    /// A Protocol's folder with a database, and a read of it that would take
    /// many minutes, under way.
    fn long_read(name: &str) -> (PathBuf, PreviewStop, Receiver<bool>) {
        let dir = std::env::temp_dir().join(format!("bf-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("arcform.yaml"),
            "name: slow\nengine: duckdb\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();
        let db = arc::spec::protocol_db_path(&dir).unwrap();
        drop(duckdb::Connection::open(&db).unwrap());
        let (started, reading) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let stop = PreviewStop::default();
        let (read_dir, read_stop) = (dir.clone(), stop.clone());
        spawn_worker("bf-long-read", move || {
            let read = read_database(&read_dir, &read_stop, |conn| {
                started.send(()).unwrap();
                conn.query_row(
                    "SELECT sum(a.i * b.i) FROM range(10000000) a(i), range(10000000) b(i)",
                    [],
                    |r| r.get::<_, f64>(0),
                )
                .map_err(|e| e.to_string())
            });
            tx.send(matches!(read, Read::Deferred)).unwrap();
        });
        reading.recv_timeout(Duration::from_secs(30)).unwrap();
        (dir, stop, rx)
    }

    #[test]
    fn an_edit_does_not_wait_for_a_long_read() {
        let (dir, _stop, read) = long_read("edit");
        let protocol = crate::own_files::OwnProtocol {
            dir: dir.clone(),
            sources: Default::default(),
            profiles: Vec::new(),
        };
        let model = brightfield_ossie::read(include_str!(
            "../../../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml"
        ))
        .unwrap();
        let asked = Instant::now();
        let _ = crate::own_files::drop_unmade_silver(&protocol, &model);
        assert!(asked.elapsed() < Duration::from_secs(20));
        // The read is to be made again, and is not a count that failed.
        assert!(read.recv_timeout(Duration::from_secs(20)).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_read_gives_way_when_it_is_asked_to() {
        let (dir, stop, read) = long_read("way");
        let (_tx, rx) = mpsc::channel();
        let mut host = StepLossHost::default();
        host.asked_flight = Some(Flight { key: (), stop, rx });
        host.give_way();
        assert!(read.recv_timeout(Duration::from_secs(20)).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_window_waits_for_its_workers_as_it_goes() {
        let left = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = PreviewStop::default();
        let (worker_stop, worker_left) = (stop.clone(), left.clone());
        let worker = spawn_worker("bf-step-loss-test", move || {
            while !worker_stop.is_stopped() {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(50));
            worker_left.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let (_tx, rx) = mpsc::channel();
        let mut host = StepLossHost::default();
        host.asked_flight = Some(Flight { key: (), stop, rx });
        host.hold(worker);
        drop(host);
        assert!(left.load(std::sync::atomic::Ordering::SeqCst));
    }
}

//! Brightfield's client for `arc database serve`: one long-lived browsing
//! session over JSON lines on stdin and stdout.
//!
//! Brightfield does not open remote databases itself. Instead,
//! [`DatabaseSession::open`] starts this same binary as `arc`
//! (`BRIGHTFIELD_RUN_AS_ARC=1`, arguments `database serve`), sends the
//! connection settings and any secrets on the first line of stdin (never in
//! arguments or environment variables;
//! `no_secret_is_in_the_childs_arguments_or_environment`), and exchanges one
//! JSON request and reply per line after `{"ready": true}`.
//!
//! Each session owns one user-private directory under [`std::env::temp_dir`],
//! `brightfield-samples-<pid>-…`, where `sample` and `query` Parquet files
//! land. Dropping the session closes stdin, ends and reaps the child, deletes
//! the directory, and wipes every in-memory secret buffer. On launch,
//! [`sweep_orphaned_samples`] removes any sample folders whose owning process
//! has exited (for example after a crash).
//!
//! When `arc database serve` exits cleanly after its idle timeout, the
//! session moves to [`SessionState::Ended`]`(None)` and automatically reopens
//! on the next [`DatabaseSession::ask`].

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use arc::spec::{
    Connection, ConnectionType, DatabaseError, DatabaseErrorCode, Limits, QueryIn, Sample,
    TableDescription, TableEntry, TableRef,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::grants::GrantHold;
use crate::run::{arc_command, without_colour_codes, Runner};
use crate::secrets::SecretBinding;

/// Prefix of per-session sample directories under [`std::env::temp_dir`].
pub const SAMPLES_DIR_PREFIX: &str = "brightfield-samples-";

/// Per-session lock file inside a sample directory, held for the lifetime of
/// the [`DatabaseSession`] so [`sweep_orphaned_samples`] can distinguish live
/// sessions from crashed ones across macOS, Linux, and Windows.
const SAMPLES_LOCK_FILE: &str = ".session.lock";

/// Monotonic counter keeping sample folders unique within one process.
static SAMPLES_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

/// How long [`Drop`] waits for `arc database serve` to exit cleanly after
/// closing stdin before sending SIGKILL.
const DROP_GRACE: Duration = Duration::from_millis(500);

/// How long the reader thread polls for a child's exit status after stdout
/// closes before concluding the child is still alive or gone.
const EXIT_WAIT: Duration = Duration::from_secs(2);

/// Poll interval used while waiting for a child process to exit.
const WAIT_POLL: Duration = Duration::from_millis(5);

/// Monotonic identifier of one request sent over a [`DatabaseSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub u64);

/// One secret value sent on the opening line of a [`DatabaseSession`], with
/// the credential binding it came from so a later refreshed token can be saved
/// back to the same Keychain entry.
///
/// The secret text is wiped from memory on drop and redacted in [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq)]
pub struct Sent {
    pub value: String,
    pub from: SecretBinding,
}

impl Drop for Sent {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

impl fmt::Debug for Sent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sent")
            .field("value", &"<redacted>")
            .field("from", &self.from)
            .finish()
    }
}

/// What opens a [`DatabaseSession`]: the connections `arc` will attach
/// read-only, any resolved secrets keyed by environment variable name,
/// optionally the Protocol's DuckDB file path for `QueryIn::DuckDb` joins,
/// and optionally the Protocol folder (`dir`) against which relative local
/// database paths resolve.
#[derive(Clone)]
pub struct Opening {
    pub connections: BTreeMap<String, Connection>,
    pub secrets: BTreeMap<String, Sent>,
    pub protocol: Option<PathBuf>,
    pub dir: Option<PathBuf>,
}

impl fmt::Debug for Opening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secret_keys: Vec<&str> = self.secrets.keys().map(String::as_str).collect();
        f.debug_struct("Opening")
            .field("connections", &self.connections)
            .field("secrets", &secret_keys)
            .field("protocol", &self.protocol)
            .field("dir", &self.dir)
            .finish()
    }
}

/// Lifecycle state of a [`DatabaseSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    /// Child started and opening line sent; waiting for `{"ready": true}`.
    Opening,
    /// Handshake succeeded; requests are being served.
    Ready,
    /// Session ended cleanly (`None`, e.g. idle timeout) or with an error
    /// (`Some(err)`).
    Ended(Option<DatabaseError>),
}

/// One browsing request sent over a [`DatabaseSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Tables,
    Describe(TableRef),
    Sample {
        table: TableRef,
        with: Vec<TableRef>,
        limits: Limits,
    },
    Query {
        sql: String,
        r#in: QueryIn,
    },
    Estimate(String),
}

/// Decoded answer to a [`Request`].
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Tables(Vec<TableEntry>),
    Described(TableDescription),
    Sampled(Sample),
    Estimated(Option<u64>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Tables,
    Describe,
    Sample,
    Query,
    Estimate,
}

impl Request {
    const fn kind(&self) -> RequestKind {
        match self {
            Self::Tables => RequestKind::Tables,
            Self::Describe(_) => RequestKind::Describe,
            Self::Sample { .. } => RequestKind::Sample,
            Self::Query { .. } => RequestKind::Query,
            Self::Estimate(_) => RequestKind::Estimate,
        }
    }
}

struct PendingRequest {
    id: RequestId,
    on: Option<String>,
    request: Request,
}

/// Wire error shape written by `arc database serve` inside `{"error": {...}}`.
#[derive(Deserialize)]
struct WireError {
    code: DatabaseErrorCode,
    message: String,
}

impl From<WireError> for DatabaseError {
    fn from(wire: WireError) -> Self {
        Self {
            code: wire.code,
            message: wire.message,
        }
    }
}

enum TransportEvent {
    Ready,
    OpeningFailed(DatabaseError),
    Reply {
        id: RequestId,
        payload: Result<Value, DatabaseError>,
    },
    ClosedCleanly,
    Crashed(DatabaseError),
}

struct ActiveTransport {
    writer: Option<Box<dyn Write + Send>>,
    events_rx: Receiver<TransportEvent>,
    reader_handle: Option<JoinHandle<()>>,
    child: Option<Arc<Mutex<Option<Child>>>>,
    shutting_down: Arc<AtomicBool>,
}

type Spawner =
    Box<dyn Fn(&Opening, &Path) -> Result<ActiveTransport, DatabaseError> + Send + 'static>;

/// Client handle to one `arc database serve` browsing session.
pub struct DatabaseSession {
    opening: Opening,
    wake: Arc<dyn Fn() + Send + Sync + 'static>,
    spawner: Option<Spawner>,
    samples_dir: PathBuf,
    sample_lock: Option<File>,
    _grant_hold: Option<GrantHold<'static>>,
    transport: Option<ActiveTransport>,
    state: SessionState,
    next_id: u64,
    pending_send: VecDeque<PendingRequest>,
    in_flight: BTreeMap<RequestId, RequestKind>,
    ready_answers: Vec<(RequestId, Result<Answer, DatabaseError>)>,
}

impl DatabaseSession {
    /// Start `arc database serve` through `runner`, send `opening` on stdin,
    /// and wake the caller via `wake` whenever the session changes state or an
    /// answer arrives.
    ///
    /// If the child later exits cleanly after an idle timeout
    /// ([`SessionState::Ended`]`(None)`), the next [`Self::ask`] opens a fresh
    /// child with the same `opening`.
    #[must_use]
    pub fn open(runner: &Runner, opening: Opening, wake: impl Fn() + Send + 'static) -> Self {
        let wake = shared_wake(wake);
        let base_dir = base_dir_for_opening(&opening);
        let grant_hold = hold_local_folders(&opening, base_dir.as_deref());
        let runner_clone = runner.clone();
        let wake_for_spawn = Arc::clone(&wake);
        let spawner: Spawner = Box::new(move |open_cfg, samples_dir| {
            spawn_child_transport(
                &runner_clone,
                open_cfg,
                base_dir.as_deref(),
                samples_dir,
                Arc::clone(&wake_for_spawn),
            )
        });

        let (samples_dir, sample_lock) = match create_samples_dir() {
            Ok((dir, lock)) => (dir, lock),
            Err(err) => {
                wake();
                return Self {
                    opening,
                    wake,
                    spawner: None,
                    samples_dir: PathBuf::new(),
                    sample_lock: None,
                    _grant_hold: grant_hold,
                    transport: None,
                    state: SessionState::Ended(Some(err)),
                    next_id: 1,
                    pending_send: VecDeque::new(),
                    in_flight: BTreeMap::new(),
                    ready_answers: Vec::new(),
                };
            }
        };

        let (transport, state) = match spawner(&opening, &samples_dir) {
            Ok(transport) => (Some(transport), SessionState::Opening),
            Err(err) => {
                wake();
                (None, SessionState::Ended(Some(err)))
            }
        };

        Self {
            opening,
            wake,
            spawner: Some(spawner),
            samples_dir,
            sample_lock,
            _grant_hold: grant_hold,
            transport,
            state,
            next_id: 1,
            pending_send: VecDeque::new(),
            in_flight: BTreeMap::new(),
            ready_answers: Vec::new(),
        }
    }

    /// Connect to an existing stream pair (`to` for stdin, `from` for stdout):
    /// used by tests to drive [`DatabaseSession`] over a scripted server
    /// without spawning `arc`.
    #[must_use]
    pub fn over(
        opening: Opening,
        to: impl Write + Send + 'static,
        from: impl Read + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let wake = shared_wake(wake);
        let (samples_dir, sample_lock) = match create_samples_dir() {
            Ok((dir, lock)) => (dir, lock),
            Err(err) => {
                wake();
                return Self {
                    opening,
                    wake,
                    spawner: None,
                    samples_dir: PathBuf::new(),
                    sample_lock: None,
                    _grant_hold: None,
                    transport: None,
                    state: SessionState::Ended(Some(err)),
                    next_id: 1,
                    pending_send: VecDeque::new(),
                    in_flight: BTreeMap::new(),
                    ready_answers: Vec::new(),
                };
            }
        };

        let base_dir = base_dir_for_opening(&opening);
        let (transport, state) = match open_stream_transport(
            &opening,
            base_dir.as_deref(),
            Box::new(to),
            from,
            Arc::clone(&wake),
        ) {
            Ok(transport) => (Some(transport), SessionState::Opening),
            Err(err) => {
                wake();
                (None, SessionState::Ended(Some(err)))
            }
        };

        Self {
            opening,
            wake,
            spawner: None,
            samples_dir,
            sample_lock,
            _grant_hold: None,
            transport,
            state,
            next_id: 1,
            pending_send: VecDeque::new(),
            in_flight: BTreeMap::new(),
            ready_answers: Vec::new(),
        }
    }

    /// The per-session user-private folder where sample and query Parquet files
    /// are written. Deleted when this session drops.
    #[must_use]
    pub fn samples_dir(&self) -> &Path {
        &self.samples_dir
    }

    /// Queue or send `request` on the session's default connection and return
    /// its [`RequestId`].
    pub fn ask(&mut self, request: Request) -> RequestId {
        self.ask_inner(None, request)
    }

    /// Queue or send `request` targeting the named `connection` in a
    /// multi-connection session and return its [`RequestId`].
    pub fn ask_on(&mut self, connection: impl Into<String>, request: Request) -> RequestId {
        self.ask_inner(Some(connection.into()), request)
    }

    fn ask_inner(&mut self, on: Option<String>, request: Request) -> RequestId {
        self.pump();
        let id = RequestId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);

        match &self.state {
            SessionState::Opening => {
                self.in_flight.insert(id, request.kind());
                self.pending_send
                    .push_back(PendingRequest { id, on, request });
            }
            SessionState::Ready => {
                let kind = request.kind();
                self.in_flight.insert(id, kind);
                let pending = PendingRequest { id, on, request };
                if let Err(io_err) = self.write_request(&pending) {
                    // The child may have just exited cleanly on its idle timer
                    // before our reader thread observed EOF. Drain the ended
                    // transport so we know whether to reopen or report a crash.
                    self.in_flight.remove(&id);
                    self.drain_after_write_failure(io_err);
                    if self.state == SessionState::Ended(None) && self.spawner.is_some() {
                        self.reopen_with(pending);
                    } else {
                        let err = match &self.state {
                            SessionState::Ended(Some(err)) => err.clone(),
                            _ => DatabaseError {
                                code: DatabaseErrorCode::Failed,
                                message: "the database session has ended".to_string(),
                            },
                        };
                        self.ready_answers.push((id, Err(err)));
                        (self.wake)();
                    }
                }
            }
            SessionState::Ended(None) => {
                if self.spawner.is_some() {
                    self.reopen_with(PendingRequest { id, on, request });
                } else {
                    self.ready_answers.push((
                        id,
                        Err(DatabaseError {
                            code: DatabaseErrorCode::Failed,
                            message: "the database session has ended".to_string(),
                        }),
                    ));
                    (self.wake)();
                }
            }
            SessionState::Ended(Some(err)) => {
                self.ready_answers.push((id, Err(err.clone())));
                (self.wake)();
            }
        }

        id
    }

    /// Ask `arc` to stop the request `id`.
    ///
    /// If `id` has not been written to the child yet (because the session is
    /// still opening), it is cancelled locally and answered on the next
    /// [`Self::poll`] without ever being sent, even if `{"ready": true}` has
    /// already arrived on the reader thread.
    pub fn cancel(&mut self, id: RequestId) {
        if let Some(pos) = self.pending_send.iter().position(|req| req.id == id) {
            self.pending_send.remove(pos);
            self.in_flight.remove(&id);
            self.ready_answers.push((
                id,
                Err(DatabaseError {
                    code: DatabaseErrorCode::Cancelled,
                    message: "the request was cancelled".to_string(),
                }),
            ));
            (self.wake)();
            return;
        }
        self.pump();
        if !self.in_flight.contains_key(&id) {
            return;
        }
        let line = json!({ "do": "cancel", "id": id.0 });
        if let Some(writer) = self
            .transport
            .as_mut()
            .and_then(|transport| transport.writer.as_mut())
        {
            let _ = write_json_line(writer.as_mut(), &line);
        }
    }

    /// Drain pending answers that have arrived since the last poll, updating
    /// [`Self::state`] as handshake or termination events arrive.
    pub fn poll(&mut self) -> Vec<(RequestId, Result<Answer, DatabaseError>)> {
        self.pump();
        std::mem::take(&mut self.ready_answers)
    }

    /// Current lifecycle state of the session, as observed at the last
    /// [`Self::poll`], [`Self::ask`], or [`Self::cancel`].
    #[must_use]
    pub fn state(&self) -> &SessionState {
        &self.state
    }

    /// Drain all pending transport events without losing buffered answers.
    fn pump(&mut self) {
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(transport) = self.transport.as_ref() {
            loop {
                match transport.events_rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }

        for event in events {
            self.apply_event(event);
        }

        if disconnected && !matches!(self.state, SessionState::Ended(_)) {
            self.apply_event(TransportEvent::Crashed(DatabaseError {
                code: DatabaseErrorCode::Failed,
                message: "the database session stopped unexpectedly".to_string(),
            }));
        }
    }

    fn apply_event(&mut self, event: TransportEvent) {
        match event {
            TransportEvent::Ready => {
                if self.state == SessionState::Opening {
                    self.state = SessionState::Ready;
                    self.flush_pending();
                }
            }
            TransportEvent::OpeningFailed(err) => {
                let err = self.scrub_error(err);
                self.state = SessionState::Ended(Some(err.clone()));
                self.fail_all_outstanding(&err);
                self.teardown_transport();
            }
            TransportEvent::Reply { id, payload } => {
                let Some(kind) = self.in_flight.remove(&id) else {
                    return;
                };
                let decoded = match payload {
                    Ok(value) => decode_answer(kind, value, &self.opening),
                    Err(err) => Err(self.scrub_error(err)),
                };
                self.ready_answers.push((id, decoded));
            }
            TransportEvent::ClosedCleanly => {
                if !self.in_flight.is_empty() || !self.pending_send.is_empty() {
                    let err = DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: "the database session ended before answering".to_string(),
                    };
                    self.fail_all_outstanding(&err);
                }
                // Keep a clean exit (such as arc's idle timeout) recoverable
                // so the next `ask` reopens cleanly without replaying any
                // unanswered request.
                self.state = SessionState::Ended(None);
                self.teardown_transport();
            }
            TransportEvent::Crashed(err) => {
                let err = self.scrub_error(err);
                self.state = SessionState::Ended(Some(err.clone()));
                self.fail_all_outstanding(&err);
                self.teardown_transport();
            }
        }
    }

    fn flush_pending(&mut self) {
        while let Some(pending) = self.pending_send.pop_front() {
            if let Err(io_err) = self.write_request(&pending) {
                let err = self.scrub_error(DatabaseError {
                    code: DatabaseErrorCode::Failed,
                    message: format!("could not send request to database session: {io_err}"),
                });
                // Re-insert `pending` before failing all outstanding so it gets
                // reported once alongside every other queued request.
                self.pending_send.push_front(pending);
                self.state = SessionState::Ended(Some(err.clone()));
                self.fail_all_outstanding(&err);
                self.teardown_transport();
                (self.wake)();
                break;
            }
        }
    }

    fn write_request(&mut self, pending: &PendingRequest) -> std::io::Result<()> {
        let value = encode_request(
            pending.id,
            pending.on.as_deref(),
            &pending.request,
            &self.samples_dir,
        );
        let writer = self
            .transport
            .as_mut()
            .and_then(|transport| transport.writer.as_mut())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "database session writer is closed",
                )
            })?;
        write_json_line(writer.as_mut(), &value)
    }

    /// After a write to stdin fails (typically `BrokenPipe` when `arc` exited
    /// on its idle timer), close our writer, let the reader thread deliver the
    /// final `ClosedCleanly` or `Crashed` event, and fold it into `self.state`.
    fn drain_after_write_failure(&mut self, io_err: std::io::Error) {
        if let Some(transport) = self.transport.as_mut() {
            transport.writer = None;
        }
        if self.transport.is_some() {
            let deadline = Instant::now() + EXIT_WAIT;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let next = self.transport.as_ref().map(|transport| {
                    transport
                        .events_rx
                        .recv_timeout(remaining.min(Duration::from_millis(50)))
                });
                match next {
                    Some(Ok(event)) => {
                        self.apply_event(event);
                        if matches!(self.state, SessionState::Ended(_)) {
                            return;
                        }
                    }
                    Some(Err(mpsc::RecvTimeoutError::Timeout)) => continue,
                    Some(Err(mpsc::RecvTimeoutError::Disconnected)) | None => break,
                }
            }
        }
        if !matches!(self.state, SessionState::Ended(_)) {
            let err = self.scrub_error(DatabaseError {
                code: DatabaseErrorCode::Failed,
                message: format!("could not send request to database session: {io_err}"),
            });
            self.state = SessionState::Ended(Some(err.clone()));
            self.fail_all_outstanding(&err);
            self.teardown_transport();
        }
    }

    fn reopen_with(&mut self, pending: PendingRequest) {
        self.teardown_transport();
        let Some(spawner) = self.spawner.as_ref() else {
            return;
        };
        match spawner(&self.opening, &self.samples_dir) {
            Ok(transport) => {
                self.transport = Some(transport);
                self.state = SessionState::Opening;
                self.in_flight.insert(pending.id, pending.request.kind());
                self.pending_send.push_back(pending);
            }
            Err(err) => {
                let err = self.scrub_error(err);
                self.state = SessionState::Ended(Some(err.clone()));
                self.ready_answers.push((pending.id, Err(err)));
                (self.wake)();
            }
        }
    }

    fn fail_all_outstanding(&mut self, err: &DatabaseError) {
        self.pending_send.clear();
        let ids: Vec<RequestId> = self.in_flight.keys().copied().collect();
        self.in_flight.clear();
        for id in ids {
            self.ready_answers.push((id, Err(err.clone())));
        }
    }

    fn scrub_error(&self, mut err: DatabaseError) -> DatabaseError {
        err.message = scrub_secrets(&err.message, &self.opening);
        err
    }

    fn teardown_transport(&mut self) {
        let Some(mut transport) = self.transport.take() else {
            return;
        };
        transport.shutting_down.store(true, Ordering::Release);
        // Closing stdin asks `arc database serve` to exit cleanly.
        transport.writer = None;

        if let Some(child_slot) = transport.child.take() {
            let deadline = Instant::now() + DROP_GRACE;
            let mut exited = false;
            while Instant::now() < deadline {
                let done = child_slot
                    .lock()
                    .ok()
                    .and_then(|mut guard| {
                        guard
                            .as_mut()
                            .map(|child| matches!(child.try_wait(), Ok(Some(_)) | Err(_)))
                    })
                    .unwrap_or(true);
                if done {
                    if let Ok(mut guard) = child_slot.lock() {
                        *guard = None;
                    }
                    exited = true;
                    break;
                }
                std::thread::sleep(WAIT_POLL);
            }
            if !exited {
                if let Ok(mut guard) = child_slot.lock() {
                    if let Some(mut child) = guard.take() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            }
        }

        if let Some(handle) = transport.reader_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DatabaseSession {
    fn drop(&mut self) {
        self.teardown_transport();
        // Release the lock file before deleting the directory so removal
        // succeeds on Windows as well as Unix.
        self.sample_lock = None;
        if !self.samples_dir.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.samples_dir);
        }
    }
}

/// Base directory against which `arc database serve` resolves relative local
/// database paths: the explicit Protocol folder `opening.dir` when supplied,
/// or this process's current working directory when no Protocol folder is set.
fn base_dir_for_opening(opening: &Opening) -> Option<PathBuf> {
    opening.dir.clone().or_else(|| std::env::current_dir().ok())
}

/// Wrap a caller's `Fn() + Send + 'static` wake closure so multiple worker
/// threads can share it safely.
fn shared_wake(wake: impl Fn() + Send + 'static) -> Arc<dyn Fn() + Send + Sync + 'static> {
    let lock = Mutex::new(wake);
    Arc::new(move || {
        if let Ok(cb) = lock.lock() {
            cb();
        }
    })
}

/// Hold App Sandbox security-scoped folder grants for any local database files
/// or Protocol database referenced by `opening`. Relative connection paths are
/// resolved against `base_dir` before taking their parent folder.
fn hold_local_folders(opening: &Opening, base_dir: Option<&Path>) -> Option<GrantHold<'static>> {
    let mut folders = Vec::new();
    if let Some(dir) = opening.dir.as_deref() {
        if !dir.as_os_str().is_empty() {
            folders.push(dir.to_path_buf());
        }
    }
    if let Some(parent) = opening.protocol.as_deref().and_then(Path::parent) {
        if !parent.as_os_str().is_empty() && !folders.contains(&parent.to_path_buf()) {
            folders.push(parent.to_path_buf());
        }
    }
    for conn in opening.connections.values() {
        if matches!(conn.r#type, ConnectionType::Sqlite | ConnectionType::Duckdb) {
            if let Some(raw_path) = conn.path.as_deref() {
                if conn.r#type.is_local_file(Some(raw_path)) {
                    let path = Path::new(raw_path);
                    let resolved = if path.is_relative() {
                        base_dir.map_or_else(|| path.to_path_buf(), |base| base.join(path))
                    } else {
                        path.to_path_buf()
                    };
                    if let Some(parent) = resolved.parent() {
                        if !parent.as_os_str().is_empty()
                            && !folders.contains(&parent.to_path_buf())
                        {
                            folders.push(parent.to_path_buf());
                        }
                    }
                }
            }
        }
    }
    if folders.is_empty() {
        return None;
    }
    Some(crate::grants::store().hold(&folders))
}

/// Spawn `arc database serve` via `runner`, write the opening line on stdin,
/// and start stdout/stderr reader threads.
fn spawn_child_transport(
    runner: &Runner,
    opening: &Opening,
    base_dir: Option<&Path>,
    samples_dir: &Path,
    wake: Arc<dyn Fn() + Send + Sync + 'static>,
) -> Result<ActiveTransport, DatabaseError> {
    let mut cmd = arc_command(runner.program(), samples_dir, ["database", "serve"]);
    cmd.env_remove(crate::discovery::DOVETAIL_ENV)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Secrets go strictly down stdin, never via inherited environment variables.
    for key in opening.secrets.keys() {
        cmd.env_remove(key);
    }

    let mut child = cmd.spawn().map_err(|e| DatabaseError {
        code: DatabaseErrorCode::Failed,
        message: scrub_secrets(
            &format!("Brightfield could not start its background engine: {e}"),
            opening,
        ),
    })?;

    let mut stdin = child.stdin.take().ok_or_else(|| DatabaseError {
        code: DatabaseErrorCode::Failed,
        message: "database session stdin was not piped".to_string(),
    })?;
    let stdout = child.stdout.take().ok_or_else(|| DatabaseError {
        code: DatabaseErrorCode::Failed,
        message: "database session stdout was not piped".to_string(),
    })?;
    let stderr = child.stderr.take();

    let opening_line = serialise_opening_line(opening, base_dir)?;
    let write_res = stdin
        .write_all(opening_line.as_slice())
        .and_then(|()| stdin.flush());
    drop(opening_line);

    let stderr_handle = stderr.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            without_colour_codes(&String::from_utf8_lossy(&buf))
        })
    });

    if let Err(e) = write_res {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        let stderr_text = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let detail = if stderr_text.trim().is_empty() {
            format!("could not send opening line to database session: {e}")
        } else {
            stderr_text.trim().to_string()
        };
        return Err(DatabaseError {
            code: DatabaseErrorCode::Failed,
            message: scrub_secrets(&detail, opening),
        });
    }

    let child_slot = Arc::new(Mutex::new(Some(child)));
    let shutting_down = Arc::new(AtomicBool::new(false));
    let (events_tx, events_rx) = mpsc::channel();
    let secret_values = secret_values_of(opening);

    let reader_child = Arc::clone(&child_slot);
    let reader_shutdown = Arc::clone(&shutting_down);
    let reader_handle = std::thread::spawn(move || {
        read_session_stdout(
            stdout,
            events_tx,
            wake,
            secret_values,
            Some((reader_child, stderr_handle)),
            reader_shutdown,
        );
    });

    Ok(ActiveTransport {
        writer: Some(Box::new(stdin)),
        events_rx,
        reader_handle: Some(reader_handle),
        child: Some(child_slot),
        shutting_down,
    })
}

/// Wire a [`DatabaseSession`] over arbitrary `to` / `from` streams (tests).
fn open_stream_transport(
    opening: &Opening,
    base_dir: Option<&Path>,
    mut to: Box<dyn Write + Send>,
    from: impl Read + Send + 'static,
    wake: Arc<dyn Fn() + Send + Sync + 'static>,
) -> Result<ActiveTransport, DatabaseError> {
    let opening_line = serialise_opening_line(opening, base_dir)?;
    let write_res = to
        .write_all(opening_line.as_slice())
        .and_then(|()| to.flush());
    drop(opening_line);

    if let Err(e) = write_res {
        return Err(DatabaseError {
            code: DatabaseErrorCode::Failed,
            message: scrub_secrets(
                &format!("could not send opening line to database session: {e}"),
                opening,
            ),
        });
    }

    let shutting_down = Arc::new(AtomicBool::new(false));
    let (events_tx, events_rx) = mpsc::channel();
    let secret_values = secret_values_of(opening);
    let reader_shutdown = Arc::clone(&shutting_down);

    let reader_handle = std::thread::spawn(move || {
        read_session_stdout(from, events_tx, wake, secret_values, None, reader_shutdown);
    });

    Ok(ActiveTransport {
        writer: Some(to),
        events_rx,
        reader_handle: Some(reader_handle),
        child: None,
        shutting_down,
    })
}

type ChildMonitor = (Arc<Mutex<Option<Child>>>, Option<JoinHandle<String>>);

/// Background stdout loop reading JSON lines from `arc database serve` (or a
/// scripted stream) until EOF.
fn read_session_stdout<R: Read>(
    from: R,
    events_tx: Sender<TransportEvent>,
    wake: Arc<dyn Fn() + Send + Sync + 'static>,
    secret_values: Vec<Zeroizing<String>>,
    child_monitor: Option<ChildMonitor>,
    shutting_down: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(from);
    let mut line = String::new();
    let mut ready_seen = false;
    let mut terminal_sent = false;

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed: Value = match serde_json::from_str(trimmed) {
                    Ok(v) => v,
                    Err(e) => {
                        let msg = scrub_with_values(
                            &format!(
                                "database session sent invalid JSON{}: {e}",
                                if ready_seen { "" } else { " during opening" }
                            ),
                            &secret_values,
                        );
                        let err = DatabaseError {
                            code: DatabaseErrorCode::Failed,
                            message: msg,
                        };
                        let event = if ready_seen {
                            TransportEvent::Crashed(err)
                        } else {
                            TransportEvent::OpeningFailed(err)
                        };
                        let _ = events_tx.send(event);
                        wake();
                        terminal_sent = true;
                        break;
                    }
                };
                if !ready_seen {
                    if parsed.get("ready").and_then(Value::as_bool) == Some(true) {
                        ready_seen = true;
                        let _ = events_tx.send(TransportEvent::Ready);
                        wake();
                    } else if let Some(err_val) = parsed.get("error") {
                        let mut err = parse_wire_error(err_val);
                        err.message = scrub_with_values(&err.message, &secret_values);
                        let _ = events_tx.send(TransportEvent::OpeningFailed(err));
                        wake();
                        terminal_sent = true;
                        break;
                    } else {
                        let msg = scrub_with_values(
                            "database session sent an unexpected opening reply",
                            &secret_values,
                        );
                        let _ = events_tx.send(TransportEvent::OpeningFailed(DatabaseError {
                            code: DatabaseErrorCode::Failed,
                            message: msg,
                        }));
                        wake();
                        terminal_sent = true;
                        break;
                    }
                    continue;
                }

                let Some(id) = parsed.get("id").and_then(Value::as_u64) else {
                    if let Some(err_val) = parsed.get("error") {
                        let mut err = parse_wire_error(err_val);
                        err.message = scrub_with_values(&err.message, &secret_values);
                        let _ = events_tx.send(TransportEvent::Crashed(err));
                        wake();
                        terminal_sent = true;
                        break;
                    }
                    if parsed.get("replaced_secrets").is_some() {
                        continue;
                    }
                    let msg = scrub_with_values(
                        "database session sent an unexpected line without a request id",
                        &secret_values,
                    );
                    let _ = events_tx.send(TransportEvent::Crashed(DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: msg,
                    }));
                    wake();
                    terminal_sent = true;
                    break;
                };
                let payload = if let Some(err_val) = parsed.get("error") {
                    let mut err = parse_wire_error(err_val);
                    err.message = scrub_with_values(&err.message, &secret_values);
                    Err(err)
                } else if let Some(ok_val) = parsed.get("ok") {
                    Ok(ok_val.clone())
                } else {
                    Err(DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: "database session reply had neither ok nor error".to_string(),
                    })
                };
                let _ = events_tx.send(TransportEvent::Reply {
                    id: RequestId(id),
                    payload,
                });
                wake();
            }
            Err(e) => {
                if !shutting_down.load(Ordering::Acquire) && !terminal_sent {
                    let msg = scrub_with_values(
                        &format!("could not read from database session: {e}"),
                        &secret_values,
                    );
                    let err = DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: msg,
                    };
                    let event = if ready_seen {
                        TransportEvent::Crashed(err)
                    } else {
                        TransportEvent::OpeningFailed(err)
                    };
                    let _ = events_tx.send(event);
                    wake();
                    terminal_sent = true;
                }
                break;
            }
        }
    }

    if shutting_down.load(Ordering::Acquire) || terminal_sent {
        if let Some((_, Some(stderr_handle))) = child_monitor {
            let _ = stderr_handle.join();
        }
        return;
    }

    let event = match child_monitor {
        Some((child_slot, stderr_handle)) => {
            let stderr_text = stderr_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            let status = wait_for_child_exit(&child_slot, &shutting_down);
            if shutting_down.load(Ordering::Acquire) {
                return;
            }
            match status {
                Some(s) if s.success() && ready_seen => TransportEvent::ClosedCleanly,
                other => {
                    let reason = format_exit_reason(other, &stderr_text, ready_seen);
                    let err = DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: scrub_with_values(&reason, &secret_values),
                    };
                    if ready_seen {
                        TransportEvent::Crashed(err)
                    } else {
                        TransportEvent::OpeningFailed(err)
                    }
                }
            }
        }
        None => {
            if ready_seen {
                TransportEvent::ClosedCleanly
            } else {
                TransportEvent::OpeningFailed(DatabaseError {
                    code: DatabaseErrorCode::Failed,
                    message: "the database session ended before it was ready".to_string(),
                })
            }
        }
    };

    let _ = events_tx.send(event);
    wake();
}

/// Poll `child_slot` briefly after stdout closes so we observe its exit status
/// without ever holding the mutex across a blocking wait.
fn wait_for_child_exit(
    child_slot: &Arc<Mutex<Option<Child>>>,
    shutting_down: &AtomicBool,
) -> Option<ExitStatus> {
    let deadline = Instant::now() + EXIT_WAIT;
    while Instant::now() < deadline && !shutting_down.load(Ordering::Acquire) {
        let polled = child_slot.lock().ok().and_then(|mut guard| {
            let child = guard.as_mut()?;
            match child.try_wait() {
                Ok(Some(status)) => {
                    *guard = None;
                    Some(Some(status))
                }
                Ok(None) => Some(None),
                Err(_) => {
                    *guard = None;
                    Some(None)
                }
            }
        });
        match polled {
            Some(Some(status)) => return Some(status),
            Some(None) => std::thread::sleep(WAIT_POLL),
            None => return None,
        }
    }
    None
}

fn format_exit_reason(status: Option<ExitStatus>, stderr: &str, ready_seen: bool) -> String {
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return match status {
            Some(s) if !s.success() => format!("the database session ended ({s}): {stderr}"),
            _ => format!("the database session ended: {stderr}"),
        };
    }
    match status {
        Some(s) if !s.success() => format!("the database session ended unexpectedly ({s})"),
        _ if !ready_seen => "the database session ended before it was ready".to_string(),
        _ => "the database session ended unexpectedly".to_string(),
    }
}

fn parse_wire_error(value: &Value) -> DatabaseError {
    if let Ok(wire) = serde_json::from_value::<WireError>(value.clone()) {
        return wire.into();
    }
    if let Ok(direct) = serde_json::from_value::<DatabaseError>(value.clone()) {
        return direct;
    }
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("the database session reported an error")
        .to_string();
    DatabaseError {
        code: DatabaseErrorCode::Failed,
        message,
    }
}

/// Borrowed wire shape for the opening line, serialised directly into a
/// preallocated [`Zeroizing`] buffer so no unzeroized owned `String` copies of
/// secret values are created on the heap.
#[derive(Serialize)]
struct WireOpening<'a> {
    connections: &'a BTreeMap<String, Connection>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dir: Option<String>,
}

fn serialise_opening_line(
    opening: &Opening,
    base_dir: Option<&Path>,
) -> Result<Zeroizing<Vec<u8>>, DatabaseError> {
    // Non-secret portion sized first so the secret-bearing buffer below is
    // allocated once and does not reallocate (leaving no unzeroized copy behind).
    let conns_len = serde_json::to_vec(&opening.connections)
        .map(|bytes| bytes.len())
        .map_err(|e| DatabaseError {
            code: DatabaseErrorCode::Refused,
            message: format!("could not encode database connections: {e}"),
        })?;
    let protocol = opening
        .protocol
        .as_deref()
        .map(|p| p.to_string_lossy().into_owned());
    let dir = base_dir.map(|d| d.to_string_lossy().into_owned());
    let secrets: BTreeMap<&str, &str> = opening
        .secrets
        .iter()
        .map(|(k, sent)| (k.as_str(), sent.value.as_str()))
        .collect();
    let secrets_room: usize = secrets
        .iter()
        .map(|(k, v)| k.len() * 6 + v.len() * 6 + 16)
        .sum();
    let paths_room =
        protocol.as_deref().map_or(0, str::len) * 6 + dir.as_deref().map_or(0, str::len) * 6;
    let wire = WireOpening {
        connections: &opening.connections,
        secrets,
        protocol,
        dir,
    };
    let mut payload = Zeroizing::new(Vec::with_capacity(
        conns_len + secrets_room + paths_room + 128,
    ));
    serde_json::to_writer(&mut *payload, &wire).map_err(|_| DatabaseError {
        code: DatabaseErrorCode::Failed,
        message: "could not prepare database session opening".to_string(),
    })?;
    payload.push(b'\n');
    Ok(payload)
}

fn encode_request(id: RequestId, on: Option<&str>, request: &Request, samples_dir: &Path) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("id".to_string(), json!(id.0));
    if let Some(conn) = on {
        map.insert("on".to_string(), json!(conn));
    }
    match request {
        Request::Tables => {
            map.insert("do".to_string(), json!("tables"));
        }
        Request::Describe(table) => {
            map.insert("do".to_string(), json!("describe"));
            map.insert("table".to_string(), json!(table.to_string()));
        }
        Request::Sample {
            table,
            with,
            limits,
        } => {
            let into = samples_dir.join(format!("req-{}", id.0));
            map.insert("do".to_string(), json!("sample"));
            map.insert("table".to_string(), json!(table.to_string()));
            if !with.is_empty() {
                let also: Vec<String> = with.iter().map(ToString::to_string).collect();
                map.insert("with".to_string(), json!(also));
            }
            map.insert("into".to_string(), json!(into.to_string_lossy()));
            map.insert("rows".to_string(), json!(limits.rows));
            map.insert("seconds".to_string(), json!(limits.seconds));
            map.insert("bytes".to_string(), json!(limits.bytes));
        }
        Request::Query { sql, r#in } => {
            let into = samples_dir.join(format!("req-{}", id.0));
            map.insert("do".to_string(), json!("query"));
            map.insert("in".to_string(), json!(r#in));
            map.insert("sql".to_string(), json!(sql));
            map.insert("into".to_string(), json!(into.to_string_lossy()));
        }
        Request::Estimate(sql) => {
            map.insert("do".to_string(), json!("estimate"));
            map.insert("sql".to_string(), json!(sql));
        }
    }
    Value::Object(map)
}

fn decode_answer(
    kind: RequestKind,
    value: Value,
    opening: &Opening,
) -> Result<Answer, DatabaseError> {
    let bad = |e: serde_json::Error| DatabaseError {
        code: DatabaseErrorCode::Failed,
        message: scrub_secrets(
            &format!("could not read database session reply: {e}"),
            opening,
        ),
    };
    match kind {
        RequestKind::Tables => serde_json::from_value::<Vec<TableEntry>>(value)
            .map(Answer::Tables)
            .map_err(bad),
        RequestKind::Describe => serde_json::from_value::<TableDescription>(value)
            .map(Answer::Described)
            .map_err(bad),
        RequestKind::Sample | RequestKind::Query => serde_json::from_value::<Sample>(value)
            .map(Answer::Sampled)
            .map_err(bad),
        RequestKind::Estimate => {
            let bytes = match value {
                Value::Null => None,
                Value::Number(n) => Some(n.as_u64().ok_or_else(|| DatabaseError {
                    code: DatabaseErrorCode::Failed,
                    message: "database estimate was not a whole number".to_string(),
                })?),
                Value::Object(mut obj) => match obj.remove("bytes") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(n)) => Some(n.as_u64().ok_or_else(|| DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: "database estimate was not a whole number".to_string(),
                    })?),
                    Some(_) => {
                        return Err(DatabaseError {
                            code: DatabaseErrorCode::Failed,
                            message: "database estimate was not a whole number".to_string(),
                        });
                    }
                },
                _ => {
                    return Err(DatabaseError {
                        code: DatabaseErrorCode::Failed,
                        message: "database estimate had an unexpected shape".to_string(),
                    });
                }
            };
            Ok(Answer::Estimated(bytes))
        }
    }
}

fn write_json_line(out: &mut dyn Write, value: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *out, value).map_err(std::io::Error::other)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn secret_values_of(opening: &Opening) -> Vec<Zeroizing<String>> {
    let mut values: Vec<Zeroizing<String>> = opening
        .secrets
        .values()
        .filter(|sent| !sent.value.trim().is_empty())
        .map(|sent| Zeroizing::new(sent.value.clone()))
        .collect();
    // Longest first so a shorter secret that is a substring of a longer one
    // cannot leave the remainder of the longer secret unredacted.
    values.sort_by_key(|s| std::cmp::Reverse(s.len()));
    values
}

fn scrub_secrets(text: &str, opening: &Opening) -> String {
    let values = secret_values_of(opening);
    scrub_with_values(text, &values)
}

fn scrub_with_values(text: &str, values: &[Zeroizing<String>]) -> String {
    let mut out = text.to_string();
    for secret in values {
        if !secret.is_empty() && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

/// Create one user-private (`0700` on Unix) directory for this session's
/// sample Parquet files under [`std::env::temp_dir`], together with its held
/// ownership lock file.
fn create_samples_dir() -> Result<(PathBuf, Option<File>), DatabaseError> {
    create_samples_dir_in(&std::env::temp_dir())
}

fn create_samples_dir_in(root: &Path) -> Result<(PathBuf, Option<File>), DatabaseError> {
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = SAMPLES_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let nonce = uuid::Uuid::new_v4().simple();
        let name = format!("{SAMPLES_DIR_PREFIX}{pid}-{seq}-{nonce}");
        let path = root.join(name);
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                let lock = acquire_samples_lock(&canon);
                return Ok((canon, lock));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(DatabaseError {
                    code: DatabaseErrorCode::Failed,
                    message: format!("could not create sample folder: {e}"),
                });
            }
        }
    }
    Err(DatabaseError {
        code: DatabaseErrorCode::Failed,
        message: "could not pick a unique sample folder name".to_string(),
    })
}

/// Open and take a non-blocking exclusive OS lock on `dir/.session.lock`.
/// The OS releases this lock automatically when the owning process exits or
/// crashes, across macOS, Linux, and Windows.
fn acquire_samples_lock(dir: &Path) -> Option<File> {
    let path = dir.join(SAMPLES_LOCK_FILE);
    let mut opts = OpenOptions::new();
    opts.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let file = opts.open(path).ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(_) => None,
    }
}

/// Parse a directory name generated by [`create_samples_dir_in`]:
/// `brightfield-samples-<pid>-<seq>-<32-hex-uuid>`, returning `<pid>`.
///
/// Rejects any similarly prefixed name that does not match the full generated
/// shape (such as `brightfield-samples-2026-backup`).
fn parse_samples_dir_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(SAMPLES_DIR_PREFIX)?;
    let mut parts = rest.split('-');
    let pid_str = parts.next()?;
    let seq_str = parts.next()?;
    let uuid_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if pid_str.is_empty()
        || !pid_str.bytes().all(|b| b.is_ascii_digit())
        || seq_str.is_empty()
        || !seq_str.bytes().all(|b| b.is_ascii_digit())
        || uuid_str.len() != 32
        || !uuid_str
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let pid: u32 = pid_str.parse().ok()?;
    let seq: u64 = seq_str.parse().ok()?;
    (pid != 0 && seq != 0).then_some(pid)
}

/// **Remove sample folders left behind by an earlier Brightfield process that
/// crashed or was killed**, under [`std::env::temp_dir`].
///
/// Called at launch beside [`crate::protocol_archive::sweep_staging`]. Returns
/// how many folders were removed.
pub fn sweep_orphaned_samples() -> usize {
    sweep_orphaned_samples_in(&std::env::temp_dir())
}

/// [`sweep_orphaned_samples`] over an explicit directory `root`, so tests can
/// verify orphan cleanup without touching sibling processes' temporary files.
pub fn sweep_orphaned_samples_in(root: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let own_pid = std::process::id();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(parse_samples_dir_pid) else {
            continue;
        };
        if pid == own_pid {
            continue;
        }
        // `file_type()` does not follow symlinks, so a symlink under `root` is
        // skipped rather than treated as a directory.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        if sample_dir_is_orphaned(&dir, pid) && std::fs::remove_dir_all(&dir).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Whether the sample directory `dir` (owned by `pid`) belongs to a process
/// that is no longer running.
///
/// When `.session.lock` is present, probes its OS lock first: this works
/// identically on macOS, Linux, and Windows and is immune to PID reuse. If no
/// lock file was created before a crash, falls back to checking `pid`.
fn sample_dir_is_orphaned(dir: &Path, pid: u32) -> bool {
    let lock_path = dir.join(SAMPLES_LOCK_FILE);
    match OpenOptions::new().read(true).write(true).open(&lock_path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => {
                // No live process holds the lock; drop before removal.
                drop(file);
                true
            }
            Err(TryLockError::WouldBlock) => false,
            Err(TryLockError::Error(_)) => !pid_is_alive(pid),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => !pid_is_alive(pid),
        Err(_) => false,
    }
}

/// Whether a process with id `pid` is still alive. On Unix this uses signal 0
/// (`rustix::process::test_kill_process`), which spawns no subprocess and works
/// under App Sandbox; `EPERM` means the process exists under another user.
#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return true;
    };
    let Some(pid) = rustix::process::Pid::from_raw(raw) else {
        return true;
    };
    match rustix::process::test_kill_process(pid) {
        Ok(()) | Err(rustix::io::Errno::PERM) => true,
        Err(rustix::io::Errno::SRCH) => false,
        Err(_) => true,
    }
}

#[cfg(not(unix))]
fn pid_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sent_and_opening_debug_redact_secret_values() {
        let sent = Sent {
            value: "p@ss/w:rd#1'".to_string(),
            from: SecretBinding {
                entry_id: "entry-1".to_string(),
                slot: Some("password".to_string()),
                grant: None,
            },
        };
        let opening = Opening {
            connections: BTreeMap::new(),
            secrets: BTreeMap::from([("SHOP_PASSWORD".to_string(), sent.clone())]),
            protocol: None,
            dir: None,
        };
        let sent_dbg = format!("{sent:?}");
        let opening_dbg = format!("{opening:?}");
        assert!(!sent_dbg.contains("p@ss/w:rd#1'"), "{sent_dbg}");
        assert!(sent_dbg.contains("<redacted>"), "{sent_dbg}");
        assert!(!opening_dbg.contains("p@ss/w:rd#1'"), "{opening_dbg}");
        assert!(opening_dbg.contains("SHOP_PASSWORD"), "{opening_dbg}");
    }

    #[test]
    fn samples_dir_is_user_private() {
        let root = tempfile::tempdir().expect("tempdir");
        let (dir, _lock) = create_samples_dir_in(root.path()).expect("samples dir");
        assert!(dir.is_dir());
        let name = dir.file_name().unwrap().to_string_lossy();
        assert_eq!(parse_samples_dir_pid(&name), Some(std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "samples dir mode should be 0700, got {mode:o}");
        }
    }

    #[test]
    fn scrub_redacts_overlapping_secrets_longest_first() {
        let opening = Opening {
            connections: BTreeMap::new(),
            secrets: BTreeMap::from([
                (
                    "A_SHORT".to_string(),
                    Sent {
                        value: "abc".to_string(),
                        from: SecretBinding {
                            entry_id: "e1".to_string(),
                            slot: None,
                            grant: None,
                        },
                    },
                ),
                (
                    "B_LONG".to_string(),
                    Sent {
                        value: "abc-private-token".to_string(),
                        from: SecretBinding {
                            entry_id: "e2".to_string(),
                            slot: None,
                            grant: None,
                        },
                    },
                ),
            ]),
            protocol: None,
            dir: None,
        };
        let scrubbed = scrub_secrets("failed with abc-private-token and also abc", &opening);
        assert_eq!(scrubbed, "failed with [redacted] and also [redacted]");
        assert!(!scrubbed.contains("private-token"), "{scrubbed}");
    }

    #[test]
    fn sample_dir_name_parser_rejects_unrelated_names() {
        assert_eq!(
            parse_samples_dir_pid("brightfield-samples-2026-1-0123456789abcdef0123456789abcdef"),
            Some(2026)
        );
        for bad in [
            "brightfield-samples-2026-backup",
            "brightfield-samples-2026-1-short",
            "brightfield-samples-2026-1-0123456789ABCDEF0123456789ABCDEF",
            "brightfield-samples-0-1-0123456789abcdef0123456789abcdef",
            "brightfield-samples-2026-0-0123456789abcdef0123456789abcdef",
            "brightfield-samples-2026-1-0123456789abcdef0123456789abcdef-extra",
        ] {
            assert_eq!(parse_samples_dir_pid(bad), None, "{bad}");
        }
    }

    #[test]
    fn sweep_uses_lock_file_to_preserve_held_session_and_remove_unlocked_orphan() {
        let root = tempfile::tempdir().expect("tempdir");
        let uuid_held = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let uuid_dead = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let other_pid = std::process::id().wrapping_add(100_000).max(1);

        let held_dir = root
            .path()
            .join(format!("{SAMPLES_DIR_PREFIX}{other_pid}-1-{uuid_held}"));
        std::fs::create_dir_all(&held_dir).unwrap();
        let held_lock = acquire_samples_lock(&held_dir).expect("acquire held lock");

        let orphan_dir = root
            .path()
            .join(format!("{SAMPLES_DIR_PREFIX}{other_pid}-2-{uuid_dead}"));
        std::fs::create_dir_all(&orphan_dir).unwrap();
        let unlocked = acquire_samples_lock(&orphan_dir).expect("acquire then drop lock");
        drop(unlocked);

        let removed = sweep_orphaned_samples_in(root.path());
        assert_eq!(removed, 1);
        assert!(held_dir.is_dir(), "locked sample folder must stay");
        assert!(
            !orphan_dir.exists(),
            "unlocked sample folder must be removed"
        );
        drop(held_lock);
    }
}

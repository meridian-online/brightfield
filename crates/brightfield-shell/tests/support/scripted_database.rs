//! Scripted in-process `arc database serve` fake for tests.
//!
//! Lets tests drive [`brightfield_shell::database_session::DatabaseSession`]
//! (and later the Add sources database browser and step forms) without
//! spawning a real `arc` process or touching a network database:
//!
//! ```ignore
//! let script = Script::new().answer("tables", json!([...]));
//! let mut session = script.session();
//! // ask / poll ...
//! assert_eq!(script.asked().len(), 1);
//! ```

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arc::spec::{Connection, ConnectionType, DatabaseErrorCode};
use brightfield_shell::database_session::{DatabaseSession, Opening};
use serde_json::{json, Value};

/// One programmed outcome for a verb in [`Script`].
#[derive(Clone)]
enum StepReply {
    Ok(Value),
    Err {
        code: DatabaseErrorCode,
        message: String,
    },
    /// Close the server stream immediately without replying (simulates a crash
    /// or unexpected EOF mid-request).
    Die,
}

/// Builder for a scripted `arc database serve` server.
#[derive(Clone)]
pub struct Script {
    opening: Opening,
    open_error: Option<(DatabaseErrorCode, String)>,
    replies: HashMap<String, VecDeque<StepReply>>,
    delays: HashMap<String, Duration>,
    close_after: Option<usize>,
    asked: Arc<Mutex<Vec<Value>>>,
    opened: Arc<Mutex<Vec<Value>>>,
}

impl Default for Script {
    fn default() -> Self {
        Self::new()
    }
}

impl Script {
    /// Start an empty script with one default SQLite connection named `shop_db`.
    #[must_use]
    pub fn new() -> Self {
        let conn: Connection = serde_json::from_value(json!({
            "type": "sqlite",
            "path": "shop.sqlite",
        }))
        .expect("default sqlite connection parses");
        let mut connections = BTreeMap::new();
        connections.insert("shop_db".to_string(), conn);
        Self {
            opening: Opening {
                connections,
                secrets: BTreeMap::new(),
                protocol: None,
                dir: None,
            },
            open_error: None,
            replies: HashMap::new(),
            delays: HashMap::new(),
            close_after: None,
            asked: Arc::new(Mutex::new(Vec::new())),
            opened: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Override the [`Opening`] handed to [`DatabaseSession::over`].
    #[must_use]
    pub fn with_opening(mut self, opening: Opening) -> Self {
        self.opening = opening;
        self
    }

    /// Queue a successful `ok` payload for requests whose `"do"` equals `verb`.
    ///
    /// Multiple answers for the same verb are served in order; once only one
    /// answer remains, it is repeated for any further calls to that verb.
    #[must_use]
    pub fn answer(mut self, verb: &str, payload: Value) -> Self {
        self.replies
            .entry(verb.to_string())
            .or_default()
            .push_back(StepReply::Ok(payload));
        self
    }

    /// Queue an error reply for requests whose `"do"` equals `verb`.
    #[must_use]
    pub fn fail(mut self, verb: &str, code: DatabaseErrorCode, message: impl Into<String>) -> Self {
        self.replies
            .entry(verb.to_string())
            .or_default()
            .push_back(StepReply::Err {
                code,
                message: message.into(),
            });
        self
    }

    /// Make the opening handshake fail with `code` and `message` and close the
    /// stream immediately.
    #[must_use]
    pub fn fail_open(mut self, code: DatabaseErrorCode, message: impl Into<String>) -> Self {
        self.open_error = Some((code, message.into()));
        self
    }

    /// Drop the server stream without answering when a request for `verb`
    /// arrives.
    #[must_use]
    pub fn die_on(mut self, verb: &str) -> Self {
        self.replies
            .entry(verb.to_string())
            .or_default()
            .push_back(StepReply::Die);
        self
    }

    /// Delay answering `verb` by `duration` (interruptible by `cancel`).
    #[must_use]
    pub fn delay(mut self, verb: &str, duration: Duration) -> Self {
        self.delays.insert(verb.to_string(), duration);
        self
    }

    /// Close the server stream cleanly after serving `count` requests (to
    /// simulate an idle exit).
    #[must_use]
    pub fn close_after(mut self, count: usize) -> Self {
        self.close_after = Some(count);
        self
    }

    /// Start the scripted server on a background thread and return a
    /// [`DatabaseSession`] wired to it.
    #[must_use]
    pub fn session(&self) -> DatabaseSession {
        self.session_with_wake(|| {})
    }

    /// Like [`Self::session`], forwarding a custom wake callback.
    #[must_use]
    pub fn session_with_wake(&self, wake: impl Fn() + Send + 'static) -> DatabaseSession {
        let (server_in, client_out) = std::io::pipe().expect("stdin pipe");
        let (client_in, server_out) = std::io::pipe().expect("stdout pipe");

        let open_error = self.open_error.clone();
        let replies = self.replies.clone();
        let delays = self.delays.clone();
        let close_after = self.close_after;
        let asked = Arc::clone(&self.asked);
        let opened = Arc::clone(&self.opened);

        std::thread::spawn(move || {
            run_scripted_server(
                server_in,
                server_out,
                open_error,
                replies,
                delays,
                close_after,
                asked,
                opened,
            );
        });

        DatabaseSession::over(self.opening.clone(), client_out, client_in, wake)
    }

    /// Every request JSON object received by the scripted server after the
    /// opening handshake, in arrival order.
    #[must_use]
    pub fn asked(&self) -> Vec<Value> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Every opening handshake JSON object received by the scripted server.
    #[must_use]
    pub fn opened(&self) -> Vec<Value> {
        self.opened
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[allow(clippy::too_many_arguments)]
fn run_scripted_server(
    server_in: std::io::PipeReader,
    mut server_out: std::io::PipeWriter,
    open_error: Option<(DatabaseErrorCode, String)>,
    mut replies: HashMap<String, VecDeque<StepReply>>,
    delays: HashMap<String, Duration>,
    close_after: Option<usize>,
    asked: Arc<Mutex<Vec<Value>>>,
    opened: Arc<Mutex<Vec<Value>>>,
) {
    let mut reader = BufReader::new(server_in);
    let mut first = String::new();
    match reader.read_line(&mut first) {
        Ok(0) | Err(_) => return,
        Ok(_) => {
            if let Ok(val) = serde_json::from_str::<Value>(first.trim()) {
                opened.lock().unwrap_or_else(|e| e.into_inner()).push(val);
            }
        }
    }

    if let Some((code, message)) = open_error {
        let _ = write_line(
            &mut server_out,
            &json!({ "error": { "code": code, "message": message } }),
        );
        return;
    }

    if write_line(&mut server_out, &json!({ "ready": true })).is_err() {
        return;
    }

    let cancelled_ids: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    let cancel_reader = Arc::clone(&cancelled_ids);
    let asked_reader = Arc::clone(&asked);
    let reader_done = Arc::new(AtomicBool::new(false));
    let reader_done_flag = Arc::clone(&reader_done);

    std::thread::spawn(move || {
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    asked_reader
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(val.clone());
                    if val.get("do").and_then(Value::as_str) == Some("cancel") {
                        if let Some(id) = val.get("id").and_then(Value::as_u64) {
                            cancel_reader
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(id);
                        }
                        continue;
                    }
                    if tx.send(val).is_err() {
                        break;
                    }
                }
            }
        }
        reader_done_flag.store(true, Ordering::Release);
    });

    let mut served = 0usize;
    while let Ok(req) = rx.recv() {
        let Some(id) = req.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let verb = req
            .get("do")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        if let Some(delay) = delays.get(&verb).copied() {
            let deadline = Instant::now() + delay;
            while Instant::now() < deadline {
                let was_cancelled = cancelled_ids
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&id);
                if was_cancelled {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        let was_cancelled = {
            let mut ids = cancelled_ids.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = ids.iter().position(|&c| c == id) {
                ids.remove(pos);
                true
            } else {
                false
            }
        };
        if was_cancelled {
            let _ = write_line(
                &mut server_out,
                &json!({
                    "id": id,
                    "error": { "code": "cancelled", "message": "the request was cancelled" }
                }),
            );
            served += 1;
            if close_after.is_some_and(|n| served >= n) {
                break;
            }
            continue;
        }

        let reply = match replies.get_mut(&verb) {
            Some(queue) if queue.len() > 1 => queue.pop_front(),
            Some(queue) => queue.front().cloned(),
            None => None,
        };

        match reply {
            Some(StepReply::Ok(val)) => {
                if write_line(&mut server_out, &json!({ "id": id, "ok": val })).is_err() {
                    break;
                }
            }
            Some(StepReply::Err { code, message }) => {
                if write_line(
                    &mut server_out,
                    &json!({
                        "id": id,
                        "error": { "code": code, "message": message }
                    }),
                )
                .is_err()
                {
                    break;
                }
            }
            Some(StepReply::Die) => {
                // Close stdout without replying.
                break;
            }
            None => {
                if write_line(
                    &mut server_out,
                    &json!({
                        "id": id,
                        "error": {
                            "code": "refused",
                            "message": format!("script has no answer for \"{verb}\"")
                        }
                    }),
                )
                .is_err()
                {
                    break;
                }
            }
        }

        served += 1;
        if close_after.is_some_and(|n| served >= n) {
            break;
        }
    }
    let _ = reader_done.load(Ordering::Acquire);
}

fn write_line(out: &mut impl Write, val: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *out, val).map_err(std::io::Error::other)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// Build a simple SQLite [`Connection`] pointing at `path` for tests.
#[must_use]
pub fn sqlite_connection(path: &std::path::Path) -> Connection {
    let conn: Connection = serde_json::from_value(json!({
        "type": "sqlite",
        "path": path.to_string_lossy(),
    }))
    .expect("sqlite connection parses");
    debug_assert_eq!(conn.r#type, ConnectionType::Sqlite);
    conn
}

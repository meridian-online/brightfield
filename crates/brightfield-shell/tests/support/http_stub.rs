//! A small HTTP server on the loopback interface, for tests whose sources
//! are fetched: it serves one body at every path, can hold that body back
//! until a test lets it go, and counts the connections it takes.
//!
//! A `HEAD` is answered with the headers alone, and a `GET` that names a byte
//! range with that range, as a server of static files answers them, so a
//! reader that asks for a file's length and then its parts (DuckDB's) reads
//! it as it would read one on the web.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// How many chunks a trickling stub cuts its body into.
///
/// Enough that a fetch spans several frames at [`TRICKLE`] apart, few enough
/// that the whole test is under a second.
pub const CHUNKS: usize = 6;

/// The pause between one chunk and the next.
pub const TRICKLE: Duration = Duration::from_millis(30);

/// How long a test will drive frames waiting for a fetch before calling it
/// hung. Generous: a loaded CI runner is slow and the cost of a wrong answer
/// here is a flake, not a missed defect.
pub const PATIENCE: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// The stub
// ---------------------------------------------------------------------------

/// A one-shot HTTP server on the loopback interface that answers slowly.
pub struct Stub {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    gate: Arc<Gate>,
}

/// Whether a stub may send its body yet, and whether it has finished sending.
///
/// A stub made by [`Stub::held`] sends its headers and then waits here until
/// the test calls [`Stub::release`], so a fetch stays outstanding for as long
/// as the test needs it to rather than for as long as the trickle happens to
/// take. Timing the trickle against the frames was not enough: on a busy
/// machine one frame could outlast the whole body, and the fetch landed before
/// the test had counted a second frame or clicked the card it meant to click
/// while the fetch was still outstanding.
pub struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
    sent: AtomicBool,
}

impl Gate {
    pub fn new(open: bool) -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(open),
            opened: Condvar::new(),
            sent: AtomicBool::new(false),
        })
    }

    pub fn open(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.opened.notify_all();
    }

    /// Wait until the gate is open, or until [`PATIENCE`] has gone by. The
    /// bound is for a regression that fetches inside the click, which would
    /// otherwise wait here for ever on a release the blocked test never
    /// reaches: it sends its body late instead, and the test fails on what it
    /// counted rather than hanging.
    pub fn wait(&self) {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .opened
            .wait_timeout_while(open, PATIENCE, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

impl Stub {
    /// Serve `body` in [`CHUNKS`] pieces, declaring its total length.
    pub fn declaring_length(body: Vec<u8>) -> Self {
        Self::serve(body, true, Gate::new(true))
    }

    /// [`Stub::declaring_length`], holding the body back until
    /// [`Stub::release`] — see [`Gate`].
    pub fn held(body: Vec<u8>) -> Self {
        Self::serve(body, true, Gate::new(false))
    }

    /// Let a [`Stub::held`] stub send its body.
    pub fn release(&self) {
        self.gate.open();
    }

    /// Whether the stub has written the whole of its body.
    pub fn sent(&self) -> bool {
        self.gate.sent.load(Ordering::SeqCst)
    }

    /// Serve `body` in [`CHUNKS`] pieces with no `Content-Length` — the case a
    /// readout has no denominator for, which is a real server behaviour and
    /// not a contrivance: a body streamed under `Connection: close` carries no
    /// length by definition.
    pub fn silent_about_length(body: Vec<u8>) -> Self {
        Self::serve(body, false, Gate::new(true))
    }

    /// A server that accepts and answers nothing this fetch can use — bound so
    /// the port is real, then never written to. Used for the URL of a source
    /// nothing serves: the listener is dropped immediately, so a connection to
    /// this address is refused rather than routed off the machine.
    pub fn nothing_listening() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let addr = listener.local_addr().expect("the bound address");
        drop(listener);
        addr
    }

    pub fn serve(body: Vec<u8>, declare_length: bool, gate: Arc<Gate>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let addr = listener.local_addr().expect("the bound address");
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let held = Arc::clone(&gate);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                answer(stream, &body, declare_length, &held);
            }
        });
        Self {
            addr,
            hits,
            stop,
            gate,
        }
    }

    /// The URL a spec would name this server's file under. The `.parquet` tail
    /// is not decoration: `brightfield_sql`'s DDL dispatch reads the
    /// extension, and `remote::Fetch` keeps it on the local name for that
    /// reason.
    pub fn url(&self) -> String {
        self.url_of("table.parquet")
    }

    /// The URL of the file `name` on this server, which serves its one body
    /// whatever the name.
    pub fn url_of(&self, name: &str) -> String {
        format!("http://{}/{name}", self.addr)
    }

    /// How many connections this server has accepted.
    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    /// Stop answering: the listener is closed, so a later connection to this
    /// address is refused.
    ///
    /// What it is for is the one claim a running server cannot carry — that the
    /// open left a **file** behind and not a live connection to this port.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        // The accept loop only notices between connections, so knock once.
        std::net::TcpStream::connect(self.addr).ok();
    }
}

/// Read the request off `stream` and trickle `body` back once `gate` is open.
fn answer(mut stream: TcpStream, body: &[u8], declare_length: bool, gate: &Gate) {
    // The request has to be drained before the response, or the client sees a
    // reset instead of an answer.
    let mut reader = BufReader::new(stream.try_clone().expect("clone the socket"));
    let mut line = String::new();
    let mut head_only = false;
    let mut range = None;
    let mut first = true;
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if line == "\r\n" || line == "\n" {
            break;
        }
        if first {
            head_only = line.starts_with("HEAD ");
            first = false;
        } else if let Some(value) = header_value(&line, "range") {
            range = byte_range(value, body.len());
        }
        line.clear();
    }
    let (status, body) = match range {
        Some((from, to)) => (
            format!(
                "206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}",
                body.len()
            ),
            &body[from..=to],
        ),
        None => ("200 OK".to_string(), body),
    };
    let head = if declare_length {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\n\
             Accept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
    } else {
        // No length, so the body ends where the connection does. `ureq` reads
        // to EOF here, which is what leaves the readout with a numerator and
        // no denominator.
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\n\
             Connection: close\r\n\r\n"
        )
    };
    if stream.write_all(head.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }
    if head_only {
        return;
    }
    gate.wait();
    let per = body.len().div_ceil(CHUNKS).max(1);
    for chunk in body.chunks(per) {
        if stream.write_all(chunk).is_err() {
            return;
        }
        if stream.flush().is_err() {
            return;
        }
        std::thread::sleep(TRICKLE);
    }
    gate.sent.store(true, Ordering::SeqCst);
}

/// The value of the header `name` when `line` is that header, its name read
/// without regard to case.
fn header_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (key, value) = line.split_once(':')?;
    key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
}

/// The first and last byte a `Range: bytes=a-b` value asks for of a body
/// `len` long, clamped to it; `None` for a range this stub does not serve.
fn byte_range(value: &str, len: usize) -> Option<(usize, usize)> {
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let from: usize = from.trim().parse().ok()?;
    let last = len.checked_sub(1)?;
    let to = match to.trim() {
        "" => last,
        to => to.parse::<usize>().ok()?.min(last),
    };
    (from <= to).then_some((from, to))
}

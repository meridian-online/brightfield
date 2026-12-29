//! **A column binned again on a `log` or `symlog` scale, read on a worker.**
//!
//! An open numeric card in the column explorer draws its histogram from the
//! column's profile, whose bins are equal widths in the column's own units. A
//! card whose scale resolves to `log` or `symlog` ([`crate::grid_scale::resolve`],
//! the card's own rule) asks for the column's values
//! binned again in that scale's space, and draws the linear bins until the
//! answer lands.
//!
//! **Where the rows are read.** The answer covers the rows the card's linear
//! picture describes: the table the window's session holds, under the
//! condition whose kept rows the picture describes, if any. It is read on a
//! second connection to the session's database
//! ([`brightfield_engine::Session::region_reader`]), as the grid reads ahead of a scroll,
//! so the session's own connection keeps serving the grid, and the preview
//! gate the grid's previews and the column profiles take turns at is not
//! touched. A statement that filters the loaded table keeps rows the session
//! holds, and is read under its condition. Rows no connection holds (an unrun
//! step's preview, any other statement's rows) have nowhere to be read again:
//! the card says why and stays linear ([`RebinFrom::Nowhere`]).
//!
//! **What an answer is kept against** ([`RebinKey`]): the session (its serial),
//! the table, the data file as it stood (path, modified time and length), the
//! condition, the column, the scale, and the counts and extremes of the
//! column's linear profile, so rows that changed under the same session are
//! read again. The data file is looked at only for a card that asks, and at
//! most once each [`STAMP_POLL`], the file watcher's own cadence
//! (`a_data_file_is_looked_at_only_for_a_card_and_once_a_poll`). At most
//! [`KEPT`] answers are kept, those no card looked up on the last frame going
//! first, oldest first; answers every card on screen still shows are all kept,
//! however many, so none is read twice. A failure is kept like an answer, so
//! it is said and not asked again until a card asks under another key.
//!
//! **One read at a time, and only for a card that is drawn.** The cards drawn
//! on a frame say which keys they looked up; a read whose key no card looked up
//! is stopped (interrupted, and its answer dropped), and the next key looked up
//! with no answer starts once the read under way has its answer, so two open
//! cards are each answered in turn rather than stopping each other. A card
//! waiting behind the read under way reads as waiting, and the window is asked
//! for another frame only when that frame can start a read
//! ([`ExplorerRebins::can_start`],
//! `a_card_waiting_behind_a_read_waits_and_asks_for_no_frame`); the worker
//! wakes the window when its answer lands. A hidden Columns tab draws no
//! card, so it starts nothing and stops what it started. A window closing
//! starts no read, says so on each card still waiting, and interrupts the
//! read under way, so a close never waits on one. A key whose rows the
//! window could not read as the read was to start (the session swapped out
//! for a shelf's preview, say) says so, and is tried again at the head of
//! each later frame, so it is read once the session is back; it asks for no
//! frame of its own.
//!
//! **A stop that sticks.** An interrupt sent before the read's statement
//! starts is lost, so a stopped worker is interrupted again until it has
//! gone; the explorer's teardown does this, bounded by the wait every
//! preview worker is given, rather than waiting out a statement that was
//! never stopped.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use brightfield_engine::{ColumnProfile, NumericRebin, RebinScale};

use crate::column_explorer::RebinState;

/// How many answers are kept when no card on screen holds more.
pub const KEPT: usize = 16;

/// How long a data file's modified time and length are taken as they were
/// last read: the file watcher's poll.
pub const STAMP_POLL: std::time::Duration = crate::watch::WATCH_POLL;

/// What a card says while a statement's rows are shown: they were read as a
/// preview, on a connection that is not kept.
pub const NO_CONNECTION_STATEMENT: &str =
    "the statement's rows are read as a preview, and no connection keeps them";

/// What a card says over an unrun step's preview.
pub const NO_CONNECTION_PREVIEW: &str =
    "an unrun step's rows are read as a preview, and no connection keeps them";

/// What a card says over rows the window's session does not hold: a document
/// with no session or data file behind it.
pub const NO_CONNECTION_HELD: &str = "the window holds no connection to these rows";

/// What a card says while the session's rows cannot be read as its read is
/// to start; it is read once they can be.
pub const ROWS_CHANGED: &str = "the window's rows cannot be read just now";

/// What a card still waiting says while the window closes.
pub const WINDOW_CLOSING: &str = "the window is closing";

/// A data file's modified time and length, `None` when it cannot be read.
pub type FileStamp = Option<(Option<SystemTime>, u64)>;

/// The rows the window's session holds that a card's linear picture
/// describes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRows {
    /// The session's serial: another session is another table, even at the
    /// same path.
    pub serial: u64,
    /// The table or view the session reads them from.
    pub table: String,
    /// The data file the session loaded.
    pub data: PathBuf,
    /// The condition whose kept rows the picture describes, or `None` for
    /// the whole table.
    pub condition: Option<String>,
}

/// Where a card's rows can be read again, or why they cannot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebinFrom {
    /// The table the window's session holds.
    Session(SessionRows),
    /// No connection holds the rows: why, as the card says it.
    Nowhere(&'static str),
}

/// What an answer is kept against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebinKey {
    /// The rows it was read from.
    pub rows: SessionRows,
    /// The data file's modified time and length as the card looked it up.
    pub stamp: FileStamp,
    /// The column.
    pub column: String,
    /// Struct leaf field path when re-binning a field inside a `STRUCT`
    /// column; empty for top-level columns.
    pub struct_path: Vec<String>,
    /// The scale its values were binned in.
    pub scale: RebinScale,
    /// The column's linear profile as the card drew it: its type, non-null
    /// and null counts, and extremes.
    pub profile: (String, u64, u64, Option<String>, Option<String>),
}

impl RebinKey {
    /// The key for `profile`'s column of `rows`, whose data file stood as
    /// `stamp`, on `scale`.
    #[must_use]
    pub fn of(
        rows: &SessionRows,
        stamp: FileStamp,
        profile: &ColumnProfile,
        scale: RebinScale,
    ) -> Self {
        Self {
            rows: rows.clone(),
            stamp,
            column: profile.name.clone(),
            struct_path: profile.struct_path.clone(),
            scale,
            profile: (
                profile.type_name.clone(),
                profile.non_null,
                profile.nulls,
                profile.min.clone(),
                profile.max.clone(),
            ),
        }
    }
}

/// A read, run on the worker: the column binned again, or why not.
pub type RebinRead = Box<dyn FnOnce() -> Result<NumericRebin, String> + Send>;

/// The read under way.
struct Reading {
    key: RebinKey,
    answer: Receiver<Result<NumericRebin, String>>,
    stop: Arc<AtomicBool>,
    interrupt: Option<Arc<duckdb::InterruptHandle>>,
}

impl Reading {
    /// Stop it: its answer, if one still comes, is not sent.
    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(interrupt) = &self.interrupt {
            interrupt.interrupt();
        }
    }
}

/// A worker started and not yet seen to finish, with the handle that
/// interrupts its read.
struct Worker {
    thread: std::thread::JoinHandle<()>,
    interrupt: Option<Arc<duckdb::InterruptHandle>>,
}

/// The explorer's re-binned pictures: those kept, the read under way, and the
/// keys the cards looked up on the frame being drawn.
#[derive(Default)]
pub struct ExplorerRebins {
    kept: VecDeque<(RebinKey, Result<NumericRebin, String>)>,
    reading: Option<Reading>,
    /// The keys the cards drawn this frame looked up, in the order they did.
    looked: RefCell<Vec<RebinKey>>,
    /// The keys the cards looked up on the last frame that ended.
    wanted: Vec<RebinKey>,
    /// Whether the window was closing as the last frame began.
    closing: bool,
    /// The keys whose rows could not be read as their read was to start,
    /// tried again at each frame's head.
    refused: Vec<RebinKey>,
    /// The time a test says it is, in place of the clock.
    #[cfg(test)]
    now: Cell<Option<Instant>>,
    /// Each data file's stamp, and when it was read.
    stamps: RefCell<Vec<(PathBuf, Instant, FileStamp)>>,
    /// How many times a data file's stamp was read.
    stamps_read: Cell<usize>,
    /// Each worker started and not yet seen to finish.
    workers: Vec<Worker>,
    /// How many reads were started.
    started: usize,
    /// Holds a worker before it reads, for a test that needs one under way.
    held: Arc<AtomicBool>,
}

impl Drop for ExplorerRebins {
    fn drop(&mut self) {
        if let Some(reading) = self.reading.take() {
            reading.stop();
        }
        self.held.store(false, Ordering::SeqCst);
        // Every worker here was stopped. One whose interrupt landed before
        // its statement began is still reading, so it is interrupted again
        // until it has gone, and is not waited out.
        // One deadline for the interrupts and the joins together.
        let until = Instant::now() + crate::data_grid::PREVIEW_WORKERS_AWAITED;
        while self.workers.iter().any(|w| !w.thread.is_finished()) && Instant::now() < until {
            for worker in &self.workers {
                if let Some(interrupt) = &worker.interrupt {
                    interrupt.interrupt();
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for worker in self.workers.drain(..) {
            if worker.thread.is_finished() {
                let _ = worker.thread.join();
            }
        }
    }
}

impl ExplorerRebins {
    /// **Where `profile`'s column stands on `scale`**, read from `from`, and
    /// note that a card looked it up this frame.
    pub fn state_of(
        &self,
        from: &RebinFrom,
        profile: &ColumnProfile,
        scale: RebinScale,
    ) -> RebinState<'_> {
        let rows = match from {
            RebinFrom::Session(rows) => rows,
            RebinFrom::Nowhere(why) => return RebinState::Failed(why),
        };
        let key = RebinKey::of(rows, self.stamp_of(&rows.data), profile, scale);
        let state = match self.kept.iter().find(|(kept, _)| *kept == key) {
            Some((_, Ok(rebin))) => RebinState::Ready(rebin),
            Some((_, Err(why))) => RebinState::Failed(why),
            None if self.closing => RebinState::Failed(WINDOW_CLOSING),
            None if self.refused.contains(&key) => RebinState::Failed(ROWS_CHANGED),
            // Under way, or waiting behind the read that is.
            None if self.reading.is_some() => RebinState::Pending,
            None => RebinState::None,
        };
        let mut looked = self.looked.borrow_mut();
        if !looked.contains(&key) {
            looked.push(key);
        }
        state
    }

    /// The stamp of `data`, read again once [`STAMP_POLL`] has passed since
    /// it was last read.
    fn stamp_of(&self, data: &Path) -> FileStamp {
        let mut stamps = self.stamps.borrow_mut();
        let now = self.now();
        if let Some((_, read, stamp)) = stamps.iter().find(|(path, _, _)| path == data) {
            if now.duration_since(*read) < STAMP_POLL {
                return *stamp;
            }
        }
        self.stamps_read.set(self.stamps_read.get() + 1);
        let stamp = std::fs::metadata(data)
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()));
        stamps.retain(|(path, _, _)| path != data);
        stamps.push((data.to_path_buf(), now, stamp));
        stamp
    }

    /// The time it is: the clock's, or in a test the time it was told.
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = self.now.get() {
            return now;
        }
        Instant::now()
    }

    /// **Before a frame draws**: keep the answer of the read under way if it
    /// has landed and a card still looked its key up on the last frame, and
    /// forget the last frame's lookups.
    pub fn begin_frame(&mut self) {
        if let Some(reading) = &self.reading {
            let landed = match reading.answer.try_recv() {
                Ok(answer) => Some(answer),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err("the read stopped without an answer".to_owned()))
                }
            };
            if let Some(answer) = landed {
                let reading = self.reading.take().expect("a read is under way");
                if self.wanted.contains(&reading.key) {
                    self.keep(reading.key, answer);
                }
            }
        }
        self.looked.get_mut().clear();
    }

    /// **Whether the next frame can start a read**: a card drawn this frame
    /// looked up a key with no answer, and no read a card still looks up is
    /// under way, while the window is not closing. Only then is the window
    /// asked for another frame; a card waiting behind a read is woken by
    /// that read's answer.
    #[must_use]
    pub fn can_start(&self) -> bool {
        if self.closing {
            return false;
        }
        let looked = self.looked.borrow();
        let busy = self
            .reading
            .as_ref()
            .is_some_and(|reading| looked.contains(&reading.key));
        !busy
            && looked
                .iter()
                .any(|key| !self.holds(key) && !self.refused.contains(key))
    }

    /// Whether a key looked up could not be read as its read was to start,
    /// and waits to be tried again.
    #[must_use]
    pub fn refuses_any(&self) -> bool {
        !self.refused.is_empty()
    }

    /// Whether an answer is kept under `key`.
    fn holds(&self, key: &RebinKey) -> bool {
        self.kept.iter().any(|(kept, _)| kept == key)
    }

    /// **After a frame drew**: stop the read whose key no card looked up,
    /// and start one for the first key looked up with no answer, through
    /// `read_for`, unless the window is `closing`. `read_for` gives the read
    /// and the handle that interrupts it, or `None` when the rows cannot be
    /// read as the key says just now: that key says so, and is tried again
    /// on the next frame, while the next key looked up is tried in its place.
    pub fn end_frame(
        &mut self,
        closing: bool,
        mut read_for: impl FnMut(&RebinKey) -> Option<(RebinRead, Option<Arc<duckdb::InterruptHandle>>)>,
        wake: Option<egui::Context>,
    ) {
        self.wanted = std::mem::take(self.looked.get_mut());
        self.closing = closing;
        self.workers.retain(|worker| !worker.thread.is_finished());
        if closing {
            self.stop_reading();
            return;
        }
        if self
            .reading
            .as_ref()
            .is_some_and(|reading| !self.wanted.contains(&reading.key))
        {
            self.stop_reading();
        }
        if self.reading.is_some() {
            return;
        }
        // A refusal lasts as long as the state that caused it: a key no card
        // looks up is let go, and one still looked up is tried again.
        let wanted = &self.wanted;
        self.refused.retain(|key| wanted.contains(key));
        let unanswered: Vec<RebinKey> = self
            .wanted
            .iter()
            .filter(|key| !self.holds(key))
            .cloned()
            .collect();
        for key in unanswered {
            match read_for(&key) {
                Some((read, interrupt)) => {
                    self.refused.retain(|refused| *refused != key);
                    self.start(key, read, interrupt, wake);
                    return;
                }
                None => {
                    if !self.refused.contains(&key) {
                        self.refused.push(key);
                    }
                }
            }
        }
    }

    /// Start `read` for `key` on a worker that wakes `wake` when it ends.
    fn start(
        &mut self,
        key: RebinKey,
        read: RebinRead,
        interrupt: Option<Arc<duckdb::InterruptHandle>>,
        wake: Option<egui::Context>,
    ) {
        let (send, answer) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, held) = (Arc::clone(&stop), Arc::clone(&self.held));
        let spawned = std::thread::Builder::new()
            .name("explorer-rebin".to_owned())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || {
                // Wakes the window however the worker ends, after the answer
                // is sent or the channel dropped.
                struct Wake(Option<egui::Context>);
                impl Drop for Wake {
                    fn drop(&mut self) {
                        if let Some(ctx) = &self.0 {
                            ctx.request_repaint();
                        }
                    }
                }
                let _wake = Wake(wake);
                let send = send;
                while held.load(Ordering::SeqCst) && !stopped.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let answer = read();
                if !stopped.load(Ordering::SeqCst) {
                    let _ = send.send(answer);
                }
            });
        match spawned {
            Ok(thread) => {
                self.started += 1;
                self.workers.push(Worker {
                    thread,
                    interrupt: interrupt.clone(),
                });
                self.reading = Some(Reading {
                    key,
                    answer,
                    stop,
                    interrupt,
                });
            }
            Err(e) => self.keep(key, Err(format!("could not start the read: {e}"))),
        }
    }

    /// Keep `answer` under `key`. Past [`KEPT`], the oldest answer no card
    /// looked up on the last frame goes; one a card did stays.
    fn keep(&mut self, key: RebinKey, answer: Result<NumericRebin, String>) {
        self.kept.retain(|(kept, _)| *kept != key);
        self.kept.push_back((key, answer));
        while self.kept.len() > KEPT {
            let Some(unwanted) = self
                .kept
                .iter()
                .position(|(kept, _)| !self.wanted.contains(kept))
            else {
                break;
            };
            self.kept.remove(unwanted);
        }
    }

    /// Stop the read under way, if there is one.
    fn stop_reading(&mut self) {
        if let Some(reading) = self.reading.take() {
            reading.stop();
        }
    }

    /// **Forget everything**: another document or table. The read under way
    /// is stopped and nothing kept is shown again.
    pub fn forget(&mut self) {
        self.stop_reading();
        self.kept.clear();
        self.refused.clear();
        self.wanted.clear();
        self.looked.get_mut().clear();
        self.stamps.get_mut().clear();
    }

    /// How many reads were started.
    #[must_use]
    pub const fn started(&self) -> usize {
        self.started
    }

    /// How many times a data file's stamp was read.
    #[must_use]
    pub fn stamps_read(&self) -> usize {
        self.stamps_read.get()
    }

    /// Whether a read is under way.
    #[must_use]
    pub const fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// The answers kept, oldest first.
    pub fn kept(&self) -> impl Iterator<Item = (&RebinKey, &Result<NumericRebin, String>)> {
        self.kept.iter().map(|(key, answer)| (key, answer))
    }

    /// Hold each worker before it reads, or let it go: a test's hook.
    #[doc(hidden)]
    pub fn hold(&self, held: bool) {
        self.held.store(held, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::profile::DISPLAY_BINS;

    fn rows(serial: u64) -> SessionRows {
        SessionRows {
            serial,
            table: "t".to_owned(),
            data: PathBuf::from("t.csv"),
            condition: None,
        }
    }

    fn profile(name: &str) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: "DOUBLE".to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 10,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn rebin(included: u64) -> NumericRebin {
        NumericRebin {
            scale: RebinScale::Log,
            edges: [0.0; DISPLAY_BINS + 1],
            bins: [0; DISPLAY_BINS],
            included,
            excluded_non_positive: 0,
            t_min: 0.0,
            t_max: 0.0,
        }
    }

    /// One frame in which cards look up `columns` on `from`, ending with
    /// reads that answer through `answer`.
    fn frame(
        rebins: &mut ExplorerRebins,
        from: &RebinFrom,
        columns: &[&str],
        answer: impl Fn(&RebinKey) -> Result<NumericRebin, String> + Send + Sync + 'static,
    ) -> Vec<String> {
        rebins.begin_frame();
        let states: Vec<String> = columns
            .iter()
            .map(|c| format!("{:?}", rebins.state_of(from, &profile(c), RebinScale::Log)))
            .collect();
        let answer = Arc::new(answer);
        rebins.end_frame(
            false,
            |key| {
                let (key, answer) = (key.clone(), Arc::clone(&answer));
                let read: RebinRead = Box::new(move || answer(&key));
                Some((read, None))
            },
            None,
        );
        states
    }

    /// One frame as [`frame`], and whether it asked for the next.
    fn frame_asking(
        rebins: &mut ExplorerRebins,
        from: &RebinFrom,
        columns: &[&str],
    ) -> (Vec<String>, bool) {
        rebins.begin_frame();
        let states: Vec<String> = columns
            .iter()
            .map(|c| format!("{:?}", rebins.state_of(from, &profile(c), RebinScale::Log)))
            .collect();
        let asks = rebins.can_start();
        rebins.end_frame(
            false,
            |_| {
                let read: RebinRead = Box::new(|| Ok(rebin(10)));
                Some((read, None))
            },
            None,
        );
        (states, asks)
    }

    /// Frames until no read is under way.
    fn settle(rebins: &mut ExplorerRebins, from: &RebinFrom, columns: &[&str]) -> Vec<String> {
        let started = std::time::Instant::now();
        loop {
            let states = frame(rebins, from, columns, |_| Ok(rebin(10)));
            if !rebins.is_reading() && states.iter().all(|s| !s.contains("Pending") && s != "None")
            {
                return states;
            }
            assert!(
                started.elapsed().as_secs() < 30,
                "never settled: {states:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn rows_no_connection_holds_say_why_and_start_nothing() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Nowhere(NO_CONNECTION_PREVIEW);
        let states = frame(&mut rebins, &from, &["x"], |_| Ok(rebin(1)));
        assert_eq!(states, [format!("Failed({NO_CONNECTION_PREVIEW:?})")]);
        assert_eq!(rebins.started(), 0);
    }

    #[test]
    fn one_key_is_asked_once_and_its_answer_kept() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        assert_eq!(
            frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10))),
            ["None"]
        );
        let states = settle(&mut rebins, &from, &["x"]);
        assert!(states[0].starts_with("Ready"), "{states:?}");
        for _ in 0..5 {
            frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10)));
        }
        assert_eq!(rebins.started(), 1);
    }

    #[test]
    fn two_cards_are_each_answered_in_turn() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        let states = settle(&mut rebins, &from, &["x", "y"]);
        assert!(states.iter().all(|s| s.starts_with("Ready")), "{states:?}");
        assert_eq!(rebins.started(), 2, "neither read restarted the other");
    }

    #[test]
    fn a_failure_is_kept_and_asked_again_only_under_another_key() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        frame(&mut rebins, &from, &["x"], |_| Err("refused".to_owned()));
        let started = std::time::Instant::now();
        loop {
            let states = frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10)));
            if states[0] == "Failed(\"refused\")" {
                break;
            }
            assert!(started.elapsed().as_secs() < 30, "{states:?}");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for _ in 0..5 {
            assert_eq!(
                frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10))),
                ["Failed(\"refused\")"]
            );
        }
        assert_eq!(rebins.started(), 1, "a failure is not asked again");

        let mut other = rows(1);
        other.condition = Some("x > 1".to_owned());
        let other = RebinFrom::Session(other);
        let states = settle(&mut rebins, &other, &["x"]);
        assert!(states[0].starts_with("Ready"), "{states:?}");
        assert_eq!(rebins.started(), 2, "another key asks again");
    }

    #[test]
    fn a_read_no_card_looks_up_is_stopped_and_its_answer_dropped() {
        let mut rebins = ExplorerRebins::default();
        rebins.hold(true);
        let from = RebinFrom::Session(rows(1));
        frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10)));
        assert!(rebins.is_reading());
        // The card closed: nothing looks the key up.
        frame(&mut rebins, &from, &[], |_| Ok(rebin(10)));
        assert!(!rebins.is_reading(), "the read was stopped");
        rebins.hold(false);
        for _ in 0..20 {
            frame(&mut rebins, &from, &[], |_| Ok(rebin(10)));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            rebins.kept().count(),
            0,
            "the stopped read's answer was dropped"
        );
    }

    #[test]
    fn forgetting_drops_the_read_under_way_and_what_was_kept() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        settle(&mut rebins, &from, &["x"]);
        assert_eq!(rebins.kept().count(), 1);
        rebins.hold(true);
        frame(&mut rebins, &from, &["y"], |_| Ok(rebin(10)));
        assert!(rebins.is_reading());
        rebins.forget();
        assert!(!rebins.is_reading());
        assert_eq!(rebins.kept().count(), 0);
        rebins.hold(false);
        // Another session's card is not answered by the read that was under way.
        let next = RebinFrom::Session(rows(2));
        let states = frame(&mut rebins, &next, &["y"], |_| Ok(rebin(10)));
        assert_eq!(states, ["None"]);
    }

    #[test]
    fn a_closing_window_starts_nothing_and_stops_its_read() {
        let mut rebins = ExplorerRebins::default();
        rebins.hold(true);
        let from = RebinFrom::Session(rows(1));
        frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10)));
        assert!(rebins.is_reading());
        rebins.begin_frame();
        let _ = rebins.state_of(&from, &profile("y"), RebinScale::Log);
        rebins.end_frame(true, |_| panic!("a closing window starts no read"), None);
        assert!(!rebins.is_reading());
    }

    #[test]
    fn no_more_than_kept_answers_are_kept() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        let names: Vec<String> = (0..=KEPT).map(|i| format!("c{i}")).collect();
        for name in &names {
            settle(&mut rebins, &from, &[name.as_str()]);
        }
        assert_eq!(rebins.kept().count(), KEPT);
        assert!(
            rebins.kept().all(|(key, _)| key.column != "c0"),
            "the oldest went first"
        );
    }

    #[test]
    fn a_card_waiting_behind_a_read_waits_and_asks_for_no_frame() {
        let mut rebins = ExplorerRebins::default();
        rebins.hold(true);
        let from = RebinFrom::Session(rows(1));
        let (states, asks) = frame_asking(&mut rebins, &from, &["x", "y"]);
        assert_eq!(states, ["None", "None"]);
        assert!(asks, "the next frame starts a read");
        assert_eq!(rebins.started(), 1);
        for _ in 0..10 {
            let (states, asks) = frame_asking(&mut rebins, &from, &["x", "y"]);
            assert_eq!(states, ["Pending", "Pending"], "y waits behind x");
            assert!(!asks, "a frame asked for another while nothing can start");
        }
        assert_eq!(rebins.started(), 1);
        rebins.hold(false);
        let states = settle(&mut rebins, &from, &["x", "y"]);
        assert!(states.iter().all(|s| s.starts_with("Ready")), "{states:?}");
        assert_eq!(rebins.started(), 2);
        let (_, asks) = frame_asking(&mut rebins, &from, &["x", "y"]);
        assert!(!asks, "every card is answered");
    }

    #[test]
    fn a_card_whose_rows_changed_before_its_read_says_why_until_they_are_back() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        for _ in 0..3 {
            rebins.begin_frame();
            let _ = rebins.state_of(&from, &profile("x"), RebinScale::Log);
            rebins.end_frame(false, |_| None, None);
        }
        rebins.begin_frame();
        let state = format!(
            "{:?}",
            rebins.state_of(&from, &profile("x"), RebinScale::Log)
        );
        assert_eq!(state, format!("Failed({ROWS_CHANGED:?})"));
        assert!(
            !rebins.can_start(),
            "a card whose rows cannot be read asks for no frame"
        );
        assert_eq!(rebins.started(), 0);
        // The session is back with the same serial: the next frame reads it.
        rebins.end_frame(
            false,
            |_| {
                let read: RebinRead = Box::new(|| Ok(rebin(10)));
                Some((read, None))
            },
            None,
        );
        assert_eq!(rebins.started(), 1, "the refusal outlived its cause");
        let states = settle(&mut rebins, &from, &["x"]);
        assert!(states[0].starts_with("Ready"), "{states:?}");
    }

    #[test]
    fn a_refused_card_does_not_hold_up_the_next() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        rebins.begin_frame();
        let _ = rebins.state_of(&from, &profile("x"), RebinScale::Log);
        let _ = rebins.state_of(&from, &profile("y"), RebinScale::Log);
        rebins.end_frame(
            false,
            |key| {
                (key.column == "y").then(|| {
                    let read: RebinRead = Box::new(|| Ok(rebin(10)));
                    (read, None)
                })
            },
            None,
        );
        assert_eq!(rebins.started(), 1, "y was not read behind a refused x");
    }

    #[test]
    fn a_card_waiting_as_the_window_closes_says_so() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        rebins.begin_frame();
        let _ = rebins.state_of(&from, &profile("x"), RebinScale::Log);
        rebins.end_frame(true, |_| panic!("a closing window starts no read"), None);
        rebins.begin_frame();
        let state = format!(
            "{:?}",
            rebins.state_of(&from, &profile("x"), RebinScale::Log)
        );
        assert_eq!(state, format!("Failed({WINDOW_CLOSING:?})"));
        assert!(!rebins.can_start());
    }

    #[test]
    fn more_cards_on_screen_than_kept_are_each_read_once() {
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        let names: Vec<String> = (0..KEPT + 4).map(|i| format!("c{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut ready = false;
        for _ in 0..5000 {
            let states = frame(&mut rebins, &from, &names, |_| Ok(rebin(10)));
            if states.iter().all(|s| s.starts_with("Ready")) {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(ready, "not every card was answered");
        for _ in 0..20 {
            frame(&mut rebins, &from, &names, |_| Ok(rebin(10)));
        }
        assert_eq!(
            rebins.started(),
            KEPT + 4,
            "an answer on screen was read twice"
        );
        assert_eq!(rebins.kept().count(), KEPT + 4);
    }

    #[test]
    fn a_data_file_is_looked_at_only_for_a_card_and_once_a_poll() {
        let dir = std::env::temp_dir().join(format!("bf-rebin-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let data = dir.join("t.csv");
        std::fs::write(&data, "x\n1\n").expect("the file writes");
        let start = Instant::now();
        let mut rebins = ExplorerRebins::default();
        rebins.now.set(Some(start));
        let mut rows = rows(1);
        rows.data.clone_from(&data);
        let from = RebinFrom::Session(rows);
        for _ in 0..5 {
            frame(&mut rebins, &from, &[], |_| Ok(rebin(10)));
            frame(
                &mut rebins,
                &RebinFrom::Nowhere(NO_CONNECTION_HELD),
                &["x"],
                |_| Ok(rebin(10)),
            );
        }
        assert_eq!(rebins.stamps_read(), 0, "no card asked for the file");
        let states = settle(&mut rebins, &from, &["x"]);
        assert!(states[0].starts_with("Ready"), "{states:?}");
        rebins.now.set(Some(
            start + STAMP_POLL - std::time::Duration::from_millis(1),
        ));
        for _ in 0..20 {
            frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10)));
        }
        assert_eq!(
            rebins.stamps_read(),
            1,
            "the file was looked at inside a poll"
        );

        // The file rewritten: once the poll has passed, it is looked at
        // again, and the card asks again.
        std::fs::write(&data, "x\n1\n2\n").expect("the file writes again");
        rebins.now.set(Some(start + STAMP_POLL));
        let states = frame(&mut rebins, &from, &["x"], |_| Ok(rebin(10)));
        assert_eq!(rebins.stamps_read(), 2);
        assert_eq!(
            states,
            ["None"],
            "the old answer was shown for the new file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_worker_wakes_the_window_when_its_answer_lands() {
        let woken = Arc::new(AtomicBool::new(false));
        let ctx = egui::Context::default();
        {
            let woken = Arc::clone(&woken);
            ctx.set_request_repaint_callback(move |_| woken.store(true, Ordering::SeqCst));
        }
        let mut rebins = ExplorerRebins::default();
        rebins.hold(true);
        let from = RebinFrom::Session(rows(1));
        rebins.begin_frame();
        let _ = rebins.state_of(&from, &profile("x"), RebinScale::Log);
        rebins.end_frame(
            false,
            |_| {
                let read: RebinRead = Box::new(|| Ok(rebin(10)));
                Some((read, None))
            },
            Some(ctx.clone()),
        );
        assert!(rebins.is_reading());
        woken.store(false, Ordering::SeqCst);
        rebins.hold(false);
        let started = std::time::Instant::now();
        while !woken.load(Ordering::SeqCst) {
            assert!(
                started.elapsed().as_secs() < 30,
                "the worker never woke the window"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// An interrupt sent before the read's statement starts is lost; the
    /// teardown interrupts again until the worker has gone, rather than
    /// waiting out the statement.
    #[test]
    fn teardown_does_not_wait_out_a_read_whose_interrupt_was_lost() {
        let conn = duckdb::Connection::open_in_memory().expect("a connection");
        let reader = conn.try_clone().expect("a second connection");
        let interrupt = reader.interrupt_handle();
        let entered = Arc::new(AtomicBool::new(false));
        let mut rebins = ExplorerRebins::default();
        let from = RebinFrom::Session(rows(1));
        rebins.begin_frame();
        let _ = rebins.state_of(&from, &profile("x"), RebinScale::Log);
        let mut once = Some((Arc::clone(&entered), reader, interrupt));
        rebins.end_frame(
            false,
            move |_| {
                let (inside, reader, interrupt) = once.take()?;
                let read: RebinRead = Box::new(move || {
                    inside.store(true, Ordering::SeqCst);
                    // The stop lands while the worker is still on its way to
                    // the statement.
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    reader
                        .query_row(
                            "SELECT sum(i * i % 7) FROM range(100000000000) t(i)",
                            [],
                            |row| row.get::<_, i128>(0),
                        )
                        .map_err(|e| e.to_string())?;
                    Ok(rebin(10))
                });
                Some((read, Some(interrupt)))
            },
            None,
        );
        assert!(rebins.is_reading());
        while !entered.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let dropped = std::time::Instant::now();
        drop(rebins);
        assert!(
            dropped.elapsed() < std::time::Duration::from_secs(5),
            "the teardown waited {:?} on a stopped read",
            dropped.elapsed()
        );
    }
}

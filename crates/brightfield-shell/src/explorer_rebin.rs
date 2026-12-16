//! **A column binned again on a `log` or `symlog` scale, read on a worker.**
//!
//! An open numeric card in the column explorer draws its histogram from the
//! column's profile, whose bins are equal widths in the column's own units. A
//! card whose scale resolves to `log` or `symlog` ([`crate::grid_scale::resolve`],
//! the rule the grid's header band follows) asks for the column's values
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
//! read again. At most [`KEPT`] answers are kept, the oldest going first. A
//! failure is kept like an answer, so it is said and not asked again until a
//! card asks under another key.
//!
//! **One read at a time, and only for a card that is drawn.** The cards drawn
//! on a frame say which keys they looked up; a read whose key no card looked up
//! is stopped (interrupted, and its answer dropped), and the next key looked up
//! with no answer starts once the read under way has its answer, so two open
//! cards are each answered in turn rather than stopping each other. A hidden
//! Columns tab draws no card, so it starts nothing and stops what it started.
//! A window closing starts no read, and a read under way is interrupted, so a
//! close never waits on one.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::SystemTime;

use brightfield_engine::{ColumnProfile, NumericRebin, RebinScale};

use crate::column_explorer::RebinState;

/// How many answers are kept, the oldest going first.
pub const KEPT: usize = 16;

/// What a card says while a statement's rows are shown: they were read as a
/// preview, on a connection that is not kept.
pub const NO_CONNECTION_STATEMENT: &str =
    "the statement's rows are read as a preview, and no connection keeps them";

/// What a card says over an unrun step's preview.
pub const NO_CONNECTION_PREVIEW: &str =
    "an unrun step's rows are read as a preview, and no connection keeps them";

/// What a card says over rows the window's session does not hold, such as a
/// model's join or a document with no session behind it.
pub const NO_CONNECTION_HELD: &str = "the window holds no connection to these rows";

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
    /// Its modified time and length as it stands, `None` when it cannot be
    /// read.
    pub stamp: Option<(Option<SystemTime>, u64)>,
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
    /// The column.
    pub column: String,
    /// The scale its values were binned in.
    pub scale: RebinScale,
    /// The column's linear profile as the card drew it: its type, non-null
    /// and null counts, and extremes.
    pub profile: (String, u64, u64, Option<String>, Option<String>),
}

impl RebinKey {
    /// The key for `profile`'s column of `rows` on `scale`.
    #[must_use]
    pub fn of(rows: &SessionRows, profile: &ColumnProfile, scale: RebinScale) -> Self {
        Self {
            rows: rows.clone(),
            column: profile.name.clone(),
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
    /// Each worker started and not yet seen to finish.
    workers: Vec<std::thread::JoinHandle<()>>,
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
        crate::data_grid::join_preview_workers(self.workers.drain(..));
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
        let key = RebinKey::of(rows, profile, scale);
        let state = match self.kept.iter().find(|(kept, _)| *kept == key) {
            Some((_, Ok(rebin))) => RebinState::Ready(rebin),
            Some((_, Err(why))) => RebinState::Failed(why),
            None if self.reading.as_ref().is_some_and(|r| r.key == key) => RebinState::Pending,
            None => RebinState::None,
        };
        let mut looked = self.looked.borrow_mut();
        if !looked.contains(&key) {
            looked.push(key);
        }
        state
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

    /// **After a frame drew**: stop the read whose key no card looked up,
    /// and start one for the first key looked up with no answer, through
    /// `read_for`, unless the window is `closing`. `read_for` gives the read
    /// and the handle that interrupts it, or `None` when the rows can no
    /// longer be read as the key says.
    pub fn end_frame(
        &mut self,
        closing: bool,
        read_for: impl FnOnce(&RebinKey) -> Option<(RebinRead, Option<Arc<duckdb::InterruptHandle>>)>,
        wake: Option<egui::Context>,
    ) {
        self.wanted = std::mem::take(self.looked.get_mut());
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
        let Some(key) = self
            .wanted
            .iter()
            .find(|key| !self.kept.iter().any(|(kept, _)| kept == *key))
            .cloned()
        else {
            return;
        };
        let Some((read, interrupt)) = read_for(&key) else {
            return;
        };
        self.start(key, read, interrupt, wake);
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
        self.started += 1;
        self.workers.retain(|worker| !worker.is_finished());
        match spawned {
            Ok(worker) => {
                self.workers.push(worker);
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

    /// Keep `answer` under `key`, letting the oldest go past [`KEPT`].
    fn keep(&mut self, key: RebinKey, answer: Result<NumericRebin, String>) {
        self.kept.retain(|(kept, _)| *kept != key);
        self.kept.push_back((key, answer));
        while self.kept.len() > KEPT {
            self.kept.pop_front();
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
        self.wanted.clear();
        self.looked.get_mut().clear();
    }

    /// How many reads were started.
    #[must_use]
    pub const fn started(&self) -> usize {
        self.started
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

    /// Hold each worker before it reads, or let it go.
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
            stamp: None,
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
                let key = key.clone();
                let read: RebinRead = Box::new(move || answer(&key));
                Some((read, None))
            },
            None,
        );
        states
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
}

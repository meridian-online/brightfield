//! **The profiles of the rows a filter keeps**, read on a worker over a
//! connection kept warm between reads.
//!
//! The grid's header band and the Columns tab describe the rows the grid
//! shows. While something narrows them (the grid's `where`, a brush on a
//! chart, a value clicked or a range brushed in the column explorer) those
//! rows are profiled here: once under the whole condition, and once more,
//! one column wide, for each column the explorer filters, under the
//! conditions apart from that column's own (`FilterAsk`).
//!
//! **One connection per source.** The data file is loaded once, on a
//! [`brightfield_engine::WarmPreview`] the reads share, so a drag or a run of
//! clicks runs each condition over the loaded table and does not load the file
//! again. The connection is kept against the file as it stood (path, modified
//! time, length, casts): another file, or the same one rewritten, opens a new
//! one.
//!
//! **The newest ask is the one read.** An ask made while a pointer is held down
//! waits [`DRAG_PAUSE`] before it is read, and is replaced by any ask made
//! meanwhile; one made with no button down is read at once. A read under way
//! for an older ask is stopped, and its answer never lands: each read carries
//! the revision it was started under, and an answer is kept only while that
//! revision is still the one being read.
//!
//! **An answer is kept against what it was read for**, so going back to a
//! condition already read reads nothing, and with no condition at all the
//! caller draws the whole table's profiles it already holds. A read that
//! cannot be made (a file over the preview's size, a condition DuckDB refuses,
//! a read that runs out of time) is kept the same way and said as
//! `FilterRead::Refused`, and is not tried again until the ask changes.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_engine::{ColumnProfile, PreviewOp, PreviewRefusal, PreviewStop};

use crate::column_profiles::ProfileKey;
use crate::data_grid::PreviewHooks;
use crate::explorer_filter::{quote_column_path, quote_ident};
use crate::typed_sql::{on_warm, TypedSource, WarmAsk, WarmSlot};

/// How long an ask made during a drag waits before it is read.
pub const DRAG_PAUSE: Duration = Duration::from_millis(100);

/// The most answers kept at once: the conditions a reader goes back and
/// forth between while toggling a few values.
const ANSWERS_KEPT: usize = 12;

/// The name the rows the whole condition keeps are made under on the warm
/// connection. Chosen to stay clear of a step's name: arc names a step after
/// its table, in plain words.
const ROWS_TABLE: &str = "__brightfield_grid_rows";

/// What is profiled: the rows the whole condition keeps, and for each column
/// the explorer filters, that column over the rows every other condition
/// keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilterAsk {
    /// The whole condition.
    pub(crate) condition: String,
    /// Each filtered column that some other condition also narrows, with its
    /// optional struct leaf path and that other condition. A column nothing
    /// else narrows is not here: the whole table's profile of it stands.
    pub(crate) own: Vec<(String, Vec<String>, String)>,
}

/// What an answer is kept against.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    /// The file the rows are read from, as it stood, and its casts.
    source: ProfileKey,
    /// The largest file the connection opens over.
    file_limit: u64,
    ask: FilterAsk,
}

/// The profiles one ask was answered with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FilterAnswer {
    /// Every column over the rows the whole condition keeps.
    pub(crate) rows: Arc<[ColumnProfile]>,
    /// Each column of [`FilterAsk::own`] over the rows the other conditions
    /// keep, by name.
    pub(crate) own: Arc<BTreeMap<String, ColumnProfile>>,
}

/// Where the profiles of an ask stand.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FilterRead {
    /// They are here.
    Read(FilterAnswer),
    /// They are being read, or wait out a drag.
    Reading,
    /// The rows could not be profiled, for this reason.
    Refused(String),
}

/// How the Columns tab's figures stand against the filter that holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterProfileStatus {
    /// They describe the rows the filter keeps, or no filter holds.
    #[default]
    Current,
    /// The rows the filter keeps are being read; the figures are the last
    /// answer's, or the whole table's before the first.
    Loading,
    /// The rows the filter keeps could not be profiled, so the figures are
    /// the whole table's.
    LimitFallback,
}

/// One frame's ask of [`FilterProfiles::read`].
pub(crate) struct FilterRequest<'a> {
    /// What the source is kept against.
    pub(crate) source_key: ProfileKey,
    /// What to profile.
    pub(crate) ask: FilterAsk,
    /// The file the rows are read from, and its casts.
    pub(crate) source: &'a TypedSource,
    /// The largest file the read opens over.
    pub(crate) file_limit: u64,
    /// The preview gate the read waits its turn at.
    pub(crate) hooks: &'a PreviewHooks,
    /// Whether to read at once: false while a drag is under way.
    pub(crate) immediate: bool,
    /// The moment of the ask.
    pub(crate) now: Instant,
    /// The window to draw again when the answer lands or the pause ends.
    pub(crate) wake: Option<&'a egui::Context>,
}

type Answer = Result<FilterAnswer, PreviewRefusal>;

struct Reading {
    key: Key,
    revision: u64,
    answer: Receiver<(u64, Answer)>,
    stop: PreviewStop,
}

/// An ask waiting out a drag. The caller asks again on each frame, so the
/// frame on which it falls due starts it.
struct Waiting {
    key: Key,
    due: Instant,
}

/// The profiles of the rows a filter keeps: those read, the read under way
/// and the ask waiting out a drag.
#[derive(Default)]
pub struct FilterProfiles {
    kept: Vec<(Key, Result<FilterAnswer, String>)>,
    reading: Option<Reading>,
    waiting: Option<Waiting>,
    /// The connection the reads share, and the source it was opened over.
    warm: Option<(ProfileKey, u64, WarmSlot)>,
    /// Counts the asks read, so an answer is matched to the read it is of.
    revision: u64,
    started: usize,
    discarded: usize,
    workers: Vec<std::thread::JoinHandle<()>>,
    last_hooks: Option<PreviewHooks>,
}

impl FilterProfiles {
    /// **Where the profiles of the request's ask over its source stand**,
    /// starting a read of them unless they are kept or being read. With
    /// `immediate` false the read waits [`DRAG_PAUSE`] from `now`, and a
    /// later ask takes its place.
    pub(crate) fn read(&mut self, request: FilterRequest<'_>) -> FilterRead {
        let FilterRequest {
            source_key,
            ask,
            source,
            file_limit,
            hooks,
            immediate,
            now,
            wake,
        } = request;
        self.poll();
        let key = Key {
            source: source_key,
            file_limit,
            ask,
        };
        if let Some((_, kept)) = self.kept.iter().find(|(k, _)| *k == key) {
            // What the reader is looking at is here: an older ask still
            // waiting or being read is no longer wanted.
            let kept = kept.clone();
            self.waiting = None;
            self.stop_reading();
            return match kept {
                Ok(answer) => FilterRead::Read(answer),
                Err(why) => FilterRead::Refused(why),
            };
        }
        if self.reading.as_ref().is_some_and(|r| r.key == key) {
            self.waiting = None;
            return FilterRead::Reading;
        }
        // An ask repeated while it waits keeps the moment it was first due.
        let due = match &self.waiting {
            _ if immediate => now,
            Some(waiting) if waiting.key == key => waiting.due,
            _ => now + DRAG_PAUSE,
        };
        if due <= now {
            self.waiting = None;
            self.start(key, source, hooks.clone(), wake.cloned());
        } else {
            // The read under way is of an older ask than the one waiting:
            // it stops now, not when the pause ends.
            self.stop_reading();
            self.waiting = Some(Waiting { key, due });
            if let Some(ctx) = wake {
                ctx.request_repaint_after(due - now);
            }
        }
        FilterRead::Reading
    }

    /// Nothing narrows the rows: stop the read under way and forget the ask
    /// waiting, keeping the answers already read.
    pub(crate) fn rest(&mut self) {
        self.waiting = None;
        self.stop_reading();
    }

    /// The rows are another document's: forget the answers, the connection
    /// and anything under way.
    pub(crate) fn forget(&mut self) {
        self.rest();
        self.kept.clear();
        self.warm = None;
    }

    /// Whether an ask is being read or waits out a drag.
    #[must_use]
    pub const fn is_reading(&self) -> bool {
        self.reading.is_some() || self.waiting.is_some()
    }

    /// How many reads have been started.
    #[must_use]
    pub const fn started(&self) -> usize {
        self.started
    }

    /// How many reads were stopped before their answer was kept, because a
    /// newer ask, a cleared filter or another document took their place.
    #[must_use]
    pub const fn discarded(&self) -> usize {
        self.discarded
    }

    /// Signal the read under way to stop without waiting for its worker.
    pub(crate) fn stop_all(&mut self) {
        self.rest();
    }

    fn stop_reading(&mut self) {
        if let Some(reading) = self.reading.take() {
            reading.stop.stop();
            self.discarded += 1;
        }
    }

    /// Keep the answer of the read under way, once it has one.
    fn poll(&mut self) {
        let Some(reading) = &self.reading else {
            return;
        };
        let (revision, answer) = match reading.answer.try_recv() {
            Ok(landed) => landed,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => (reading.revision, Err(PreviewRefusal::Superseded)),
        };
        let Some(reading) = self.reading.take() else {
            return;
        };
        // An answer of another revision is an older read's: it is dropped.
        if revision != reading.revision {
            self.discarded += 1;
            return;
        }
        let entry = match answer {
            Ok(answer) => Ok(answer),
            // A read that was stopped says nothing about the rows.
            Err(PreviewRefusal::Superseded) => {
                self.discarded += 1;
                return;
            }
            Err(why) => Err(format!("The rows could not be profiled: {why}.")),
        };
        if self.kept.len() >= ANSWERS_KEPT {
            drop(self.kept.remove(0));
        }
        self.kept.push((reading.key, entry));
    }

    /// The connection reads of `key`'s source share, a new one when the
    /// source is not the one the last was opened over.
    fn warm_for(&mut self, key: &Key) -> WarmSlot {
        match &self.warm {
            Some((source, limit, slot)) if *source == key.source && *limit == key.file_limit => {
                Arc::clone(slot)
            }
            _ => {
                let slot = WarmSlot::default();
                self.warm = Some((key.source.clone(), key.file_limit, Arc::clone(&slot)));
                slot
            }
        }
    }

    fn start(
        &mut self,
        key: Key,
        source: &TypedSource,
        hooks: PreviewHooks,
        wake: Option<egui::Context>,
    ) {
        self.stop_reading();
        self.revision += 1;
        let revision = self.revision;
        let slot = self.warm_for(&key);
        let (tell, answer) = channel();
        let stop = PreviewStop::default();
        let stopped = stop.clone();
        let source = source.clone();
        let (root, upstream) = key.source.chain.clone();
        let extensions = key.source.extensions.clone();
        let ask = key.ask.clone();
        let file_limit = key.file_limit;
        self.last_hooks = Some(hooks.clone());
        self.workers.retain(|worker| !worker.is_finished());
        let worker = crate::window::spawn_worker("filter-profiles", move || {
            let warm = WarmAsk {
                hooks: &hooks,
                slot: &slot,
                source: &source,
                root: &root,
                upstream: &upstream,
                required_extensions: &extensions,
                over: &stopped,
                stop: &stopped,
                only_if_empty: false,
                file_limit,
            };
            let answer = profile(&warm, &ask, &root, &upstream, &source, &stopped);
            let _ = tell.send((revision, answer));
            if let Some(ctx) = wake {
                ctx.request_repaint();
            }
        });
        self.workers.push(worker);
        self.reading = Some(Reading {
            key,
            revision,
            answer,
            stop,
        });
        self.started += 1;
    }
}

/// Profile `ask` on the warm connection: the rows its whole condition keeps,
/// then each filtered column over the rows the other conditions keep.
fn profile(
    warm: &WarmAsk<'_>,
    ask: &FilterAsk,
    root: &str,
    upstream: &[(String, PreviewOp)],
    source: &TypedSource,
    stop: &PreviewStop,
) -> Answer {
    let hidden = source.raw_columns();
    let rows_step = [(
        ROWS_TABLE.to_owned(),
        PreviewOp::Where(ask.condition.clone()),
    )];
    let (_, rows) = on_warm(warm, |preview| {
        preview.chain_profile(&rows_step, ROWS_TABLE, stop)
    })?;
    let rows: Vec<ColumnProfile> = rows
        .into_iter()
        .filter(|column| !hidden.contains(&column.name))
        .collect();
    // The table the condition is read over: the last the connection was
    // opened with, which is the root table under its casts when it has any.
    let over = upstream.last().map_or(root, |(name, _)| name.as_str());
    let mut own = BTreeMap::new();
    for (i, (column, struct_path, condition)) in ask.own.iter().enumerate() {
        let table = format!("{ROWS_TABLE}_{i}");
        let projection = if struct_path.is_empty() {
            quote_ident(column)
        } else {
            format!(
                "{} AS {}",
                quote_column_path(column, struct_path),
                quote_ident(column)
            )
        };
        let step = [(
            table.clone(),
            PreviewOp::Statement(format!(
                "SELECT {projection} FROM {} WHERE (\n{condition}\n)",
                quote_ident(over),
            )),
        )];
        let (_, mut columns) = on_warm(warm, |preview| preview.chain_profile(&step, &table, stop))?;
        if let Some(mut profile) = columns.pop() {
            profile.struct_path = struct_path.clone();
            own.insert(column.clone(), profile);
        }
    }
    Ok(FilterAnswer {
        rows: rows.into(),
        own: Arc::new(own),
    })
}

/// Dropping the profiles stops the read under way and waits for every worker
/// to finish: a worker still inside DuckDB when the process exits crashes it
/// on the way out.
impl Drop for FilterProfiles {
    fn drop(&mut self) {
        self.stop_all();
        if !self.last_hooks.as_ref().is_some_and(PreviewHooks::is_held) {
            crate::data_grid::join_preview_workers(self.workers.drain(..));
        }
    }
}

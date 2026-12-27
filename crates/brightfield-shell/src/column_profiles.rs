//! **The column profiles of any table the inspector is asked about.**
//!
//! The window's session holds one table, the one the file opened as, and its
//! columns are profiled when the file opens. A table a later step makes has no
//! profile until something asks for one. The first ask starts a read on a
//! worker, and the answer is kept, so a second ask of the same table is served
//! from what was read.
//!
//! **The read is a preview's**: the data file is loaded on a connection of its
//! own, the steps the table is made through are run on it, and the table is
//! profiled there by the engine's own profile pass
//! ([`brightfield_engine::preview_profile_stoppable`]). Nothing reaches the
//! window's session, and the read is held to the preview's size, memory and
//! time limits.
//!
//! **What a kept profile is kept against** ([`ProfileKey`]): the table's name,
//! the content hash the run record gives it, the steps it is made through, and
//! the modified time and length of each file it reads. A run that changes the
//! table changes its hash, an edit to one of its steps changes the steps, and
//! another data file or one rewritten changes the files, so each reads the
//! table again (`a_rewritten_data_file_profiles_the_table_again` in
//! `tests/inspector_contract.rs`).
//!
//! **A read under way is said to be under way** ([`ProfileRead::Reading`]), so
//! the inspector draws a line saying so rather than drawing nothing while the
//! worker reads (`a_profile_still_reading_says_so_rather_than_showing_nothing`
//! in `tests/inspector_contract.rs`).

use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use brightfield_engine::semantic::SchemaCatalogue;
use brightfield_engine::{ColumnProfile, PreviewOp, PreviewStop};

use crate::dashboard::{ChosenBy, Dashboard};
use crate::one_step::ColumnFacts;
use crate::type_glyph::{glyph_for, Glyph};
use crate::typed_sql::TypedSource;

/// What the inspector knows about a table's columns.
#[derive(Clone, Debug, PartialEq)]
pub enum ProfileRead {
    /// The table's columns are being read.
    Reading,
    /// The table's columns, in the table's order.
    Read(Rc<[ColumnFacts]>),
    /// Why the table's columns could not be read, in a sentence.
    Failed(String),
}

/// Per-column display metadata derived from a previewed table's profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreviewColumnMeta {
    pub(crate) glyph: Glyph,
    pub(crate) is_histogram: bool,
    pub(crate) omission: Option<String>,
}

/// Complete preview profile of a table for the grid's columns view.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PreviewTableProfile {
    pub(crate) profiles: Arc<[ColumnProfile]>,
    pub(crate) meta: Arc<[PreviewColumnMeta]>,
}

/// What the grid's columns view knows about an unrun step's preview table.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PreviewProfilesRead {
    /// The preview table's profiles are still being read.
    Reading,
    /// Full profiles and generator metadata for each column.
    Read(PreviewTableProfile),
    /// Why the preview profile read failed or was refused.
    Failed(String),
}

/// What a kept profile was read for: the table, the content hash the run
/// record gives it, the steps it is made through, and the files it was read
/// from as they stood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileKey {
    /// The table's name.
    pub table: String,
    /// The run record's content hash of the table, when it gives one.
    pub content_hash: Option<String>,
    /// The table the data file loads as, and each step the read makes after
    /// it, in order.
    pub chain: (String, Vec<(String, PreviewOp)>),
    /// The data file the table loads from.
    pub data: std::path::PathBuf,
    /// The modified time and length of the data file, then of each file a
    /// [`PreviewOp::ReadFile`] of the chain loads, in the chain's order;
    /// `None` for one that is not there. A file opened in its place, or
    /// rewritten, reads the table again.
    pub files: Vec<Option<(Option<std::time::SystemTime>, u64)>>,
    /// DuckDB extensions required to preview this chain (with resolved pins).
    pub extensions: Vec<brightfield_engine::PreviewExtensionRequest>,
    /// Whether the Protocol is trusted (invalidates cached refusals on trust).
    pub protocol_trusted: bool,
    /// Active Brightfield edition.
    pub edition: crate::edition::Edition,
}

/// The modified time and length of the file at `path`, or `None` when its
/// metadata cannot be read.
fn stamp_of(path: &std::path::Path) -> Option<(Option<std::time::SystemTime>, u64)> {
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.modified().ok(), meta.len()))
}

/// File metadata stamp for cache keys of preview steps that read from disk.
/// Returns `None` for steps that do not read external files, `Some(None)` when
/// the backing path is missing, and `Some(Some((mtime, size_or_digest)))` when
/// present.
pub(crate) fn op_file_stamp(
    op: &PreviewOp,
) -> Option<Option<(Option<std::time::SystemTime>, u64)>> {
    match op {
        PreviewOp::ReadFile { path, .. } | PreviewOp::ReadDelimited { path, .. } => {
            Some(stamp_of(path))
        }
        PreviewOp::ListFiles { path, .. }
        | PreviewOp::ReadColumnar { path, .. }
        | PreviewOp::ReadLocal { path, .. } => Some(list_files_stamp(path)),
        _ => None,
    }
}

type FileStamp = Option<(Option<std::time::SystemTime>, u64)>;

const LIST_FILES_STAMP_TTL: std::time::Duration = std::time::Duration::from_millis(500);
const LIST_FILES_STAMP_CACHE_CAP: usize = 64;

type ListFilesStampCache =
    std::collections::HashMap<std::path::PathBuf, (std::time::Instant, FileStamp)>;

fn list_files_stamp_cache() -> &'static std::sync::Mutex<ListFilesStampCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ListFilesStampCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

#[cfg(test)]
fn clear_list_files_stamp_cache() {
    if let Ok(mut guard) = list_files_stamp_cache().lock() {
        guard.clear();
    }
}

/// Metadata stamp for a `list-files` local path or glob, memoised with a short
/// TTL ([`LIST_FILES_STAMP_TTL`]) so per-frame UI checks avoid repeated
/// directory walks while external edits still invalidate preview caches promptly.
fn list_files_stamp(pattern: &std::path::Path) -> FileStamp {
    let now = std::time::Instant::now();
    if let Ok(guard) = list_files_stamp_cache().lock() {
        if let Some((at, stamp)) = guard.get(pattern) {
            if now.saturating_duration_since(*at) < LIST_FILES_STAMP_TTL {
                return *stamp;
            }
        }
    }
    let stamp = list_files_stamp_uncached(pattern);
    let finished = std::time::Instant::now();
    if let Ok(mut guard) = list_files_stamp_cache().lock() {
        if guard.len() >= LIST_FILES_STAMP_CACHE_CAP {
            guard.retain(|_, (at, _)| {
                finished.saturating_duration_since(*at) < LIST_FILES_STAMP_TTL
            });
            if guard.len() >= LIST_FILES_STAMP_CACHE_CAP {
                guard.clear();
            }
        }
        guard.insert(pattern.to_path_buf(), (finished, stamp));
    }
    stamp
}

/// Uncached directory walk backing [`list_files_stamp`], sorting each
/// directory's entries before truncation so the digest is independent of
/// filesystem iteration order.
fn list_files_stamp_uncached(pattern: &std::path::Path) -> FileStamp {
    let raw = pattern.to_string_lossy();
    let has_glob = raw.contains(['*', '?', '[']);
    if !has_glob {
        let meta = std::fs::metadata(pattern).ok()?;
        if !meta.is_dir() {
            return Some((meta.modified().ok(), meta.len()));
        }
    }
    let mut base = std::path::PathBuf::new();
    let mut comps = pattern.components();
    let mut remaining: usize = 0;
    let mut hit_glob = false;
    for comp in &mut comps {
        let s = comp.as_os_str().to_string_lossy();
        if s.contains(['*', '?', '[']) {
            hit_glob = true;
            remaining = 1 + comps.count();
            break;
        }
        base.push(comp);
    }
    if base.as_os_str().is_empty() {
        base.push(".");
    }
    let max_depth = if raw.contains("**") {
        usize::MAX
    } else if hit_glob {
        remaining.max(1)
    } else {
        1
    };
    let base_meta = std::fs::metadata(&base).ok()?;
    let mut max_mtime = base_meta.modified().ok();
    let mut entries: Vec<(String, u64, u128)> = Vec::new();
    let mut stack = vec![(base, 1usize)];
    const MAX_ENTRIES: usize = 4096;
    while let Some((dir, depth)) = stack.pop() {
        if entries.len() >= MAX_ENTRIES {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<(std::path::PathBuf, std::fs::DirEntry)> =
            rd.flatten().map(|item| (item.path(), item)).collect();
        children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut subdirs: Vec<std::path::PathBuf> = Vec::new();
        for (path, item) in children {
            if entries.len() >= MAX_ENTRIES {
                break;
            }
            let Ok(meta) = item.metadata() else {
                continue;
            };
            let mtime = meta.modified().ok();
            if let Some(t) = mtime {
                if max_mtime.is_none_or(|cur| t > cur) {
                    max_mtime = Some(t);
                }
            }
            let nanos = mtime
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            entries.push((path.to_string_lossy().into_owned(), meta.len(), nanos));
            if depth < max_depth && meta.is_dir() {
                subdirs.push(path);
            }
        }
        for sub in subdirs.into_iter().rev() {
            stack.push((sub, depth + 1));
        }
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for (name, len, nanos) in entries {
        mix(&mut hash, name.as_bytes());
        mix(&mut hash, &len.to_le_bytes());
        mix(&mut hash, &nanos.to_le_bytes());
    }
    Some((max_mtime, hash))
}

/// Why a worker found no columns: the sentence the inspector shows, and
/// whether asking again could answer otherwise.
struct Refused {
    sentence: String,
    /// A read that ran out of time, was stopped, or ended without an answer:
    /// the table is not what failed, so the next ask reads it again.
    passing: bool,
}

/// The answer a worker sends: the table's profiles, or why there are none.
type Answer = Result<(Vec<ColumnFacts>, PreviewTableProfile), Refused>;

/// The most profiles kept at once. A profile is a table's worth of column
/// facts, and the inspector is asked about the tables a reader visits, so a
/// handful covers going back and forth between them.
const PROFILES_KEPT: usize = 8;

/// A kept entry in [`ColumnProfiles`]: both the inspector's [`ColumnFacts`] and
/// the full [`PreviewTableProfile`] for the grid's preview columns view.
#[derive(Clone, Debug, PartialEq)]
enum KeptEntry {
    Read {
        facts: Rc<[ColumnFacts]>,
        preview: PreviewTableProfile,
    },
    Failed(String),
}

impl KeptEntry {
    fn as_profile_read(&self) -> ProfileRead {
        match self {
            Self::Read { facts, .. } => ProfileRead::Read(Rc::clone(facts)),
            Self::Failed(sentence) => ProfileRead::Failed(sentence.clone()),
        }
    }

    fn as_preview_read(&self) -> PreviewProfilesRead {
        match self {
            Self::Read { preview, .. } => PreviewProfilesRead::Read(preview.clone()),
            Self::Failed(sentence) => PreviewProfilesRead::Failed(sentence.clone()),
        }
    }
}

/// A read under way.
struct Reading {
    key: ProfileKey,
    answer: Receiver<Answer>,
    stop: PreviewStop,
    /// Whether the inspector started it, so the inspector may stop it once
    /// the canvas no longer holds the table. A read a caller asked for by name
    /// is left to finish.
    for_inspector: bool,
}

/// The profiles read so far, and the one being read.
#[derive(Default)]
pub struct ColumnProfiles {
    /// Each profile read, or the refusal that will not change by asking again.
    kept: Vec<(ProfileKey, KeptEntry)>,
    /// A refusal that may: shown until the table is next asked about afresh
    /// (see [`is_fresh_ask`]), then read again.
    passing: Option<(ProfileKey, String)>,
    /// The table the inspector has been describing since the canvas came to
    /// it. The inspector asks on each frame it draws, and only the first of
    /// those asks is a fresh one.
    viewing: Option<ProfileKey>,
    reading: Option<Reading>,
    /// Cached FineType schema catalogue for the open document's bundle.
    catalogue: Option<Arc<SchemaCatalogue>>,
    /// Each worker started and not yet seen to finish, the stopped ones
    /// among them, so dropping the profiles can wait for them.
    workers: Vec<std::thread::JoinHandle<()>>,
    /// The preview hooks passed to the most recent read, so dropping while a
    /// test hold is active stops the read without blocking on the hold.
    last_hooks: Option<crate::data_grid::PreviewHooks>,
    started: usize,
}

impl ColumnProfiles {
    /// Set the FineType schema catalogue inherited from the open document.
    pub(crate) fn set_catalogue(&mut self, catalogue: Option<Arc<SchemaCatalogue>>) {
        self.catalogue = catalogue;
    }
    /// What a profile of `table` of `source` is kept against, profiling the
    /// specific displayed table or step without executing later mutating DDL
    /// steps that modify it downstream.
    pub(crate) fn key(table: &str, content_hash: Option<&str>, source: &TypedSource) -> ProfileKey {
        Self::key_with_chain(table, content_hash, source, source.chain_for_display(table))
    }

    /// What a profile of the exact displayed step `step_name` (labelled
    /// `table`) is kept against, matching the grid's resolved step even when an
    /// unsaved replacing DDL step targets the same table name.
    pub(crate) fn key_for_step(
        step_name: &str,
        table: &str,
        content_hash: Option<&str>,
        source: &TypedSource,
    ) -> ProfileKey {
        Self::key_with_chain(
            table,
            content_hash,
            source,
            source.chain_for_exact_step(step_name),
        )
    }

    /// What a profile of the live unmutated root table of `source` is kept
    /// against (used when applying a foot-row `where` condition over the root
    /// grid, without executing any later `manage-ddl` steps).
    pub(crate) fn root_key(source: &TypedSource) -> ProfileKey {
        Self::key_with_chain(&source.root_table, None, source, Vec::new())
    }

    fn key_with_chain(
        table: &str,
        content_hash: Option<&str>,
        source: &TypedSource,
        steps: Vec<(String, PreviewOp)>,
    ) -> ProfileKey {
        let chain = source.read_over(steps);
        let extensions = source.extensions_for_chain(&chain.1, &[], None);
        let files = std::iter::once(stamp_of(&source.data))
            .chain(chain.1.iter().filter_map(|(_, op)| op_file_stamp(op)))
            .collect();
        ProfileKey {
            table: table.to_string(),
            content_hash: content_hash.map(str::to_owned),
            chain,
            data: source.data.clone(),
            files,
            extensions,
            protocol_trusted: source.extensions.protocol_trusted,
            edition: source.extensions.edition,
        }
    }

    fn peek_entry(&mut self, key: &ProfileKey) -> Option<KeptEntry> {
        self.poll();
        if let Some((_, entry)) = self.kept.iter().find(|(k, _)| k == key) {
            return Some(entry.clone());
        }
        if self.reading.as_ref().is_some_and(|r| r.key == *key) {
            return None;
        }
        self.passing
            .as_ref()
            .filter(|(k, _)| k == key)
            .map(|(_, sentence)| KeptEntry::Failed(sentence.clone()))
    }

    /// Where the profile under `key` stands, without starting a read: what is
    /// kept for it, that a read of it is under way, or the refusal held for
    /// it that may pass; `None` when there is no such answer.
    pub(crate) fn peek(&mut self, key: &ProfileKey) -> Option<ProfileRead> {
        if let Some(entry) = self.peek_entry(key) {
            return Some(entry.as_profile_read());
        }
        self.reading
            .as_ref()
            .is_some_and(|r| r.key == *key)
            .then_some(ProfileRead::Reading)
    }

    /// Where the full preview profile under `key` stands, without starting a
    /// read: what is kept for it, or that a read of it is under way; `None`
    /// when there is no such answer.
    pub(crate) fn peek_profiles(&mut self, key: &ProfileKey) -> Option<PreviewProfilesRead> {
        if let Some(entry) = self.peek_entry(key) {
            return Some(entry.as_preview_read());
        }
        self.reading
            .as_ref()
            .is_some_and(|r| r.key == *key)
            .then_some(PreviewProfilesRead::Reading)
    }

    /// Return the standing profile under `key` when [`Self::read`] would not
    /// start a worker (a kept entry, an in-flight read of `key`, or a passing
    /// refusal on a non-fresh inspector ask), updating `viewing` to match
    /// [`Self::read`]. Returns `None` when a new read is needed, leaving
    /// `viewing` unchanged until [`Self::read`] starts it.
    pub(crate) fn read_cached(
        &mut self,
        key: &ProfileKey,
        for_inspector: bool,
    ) -> Option<ProfileRead> {
        let known = self.peek_entry(key);
        let in_flight = self.reading.as_ref().is_some_and(|r| r.key == *key);
        let passing_here = self.passing.as_ref().is_some_and(|(k, _)| k == key);
        let fresh = is_fresh_ask(self.viewing.as_ref(), key, for_inspector);
        if in_flight {
            if for_inspector {
                self.viewing = Some(key.clone());
            }
            return Some(ProfileRead::Reading);
        }
        if let Some(entry) = known.filter(|_| !(passing_here && fresh)) {
            if for_inspector {
                self.viewing = Some(key.clone());
            }
            return Some(entry.as_profile_read());
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn seed_passing_for_test(&mut self, key: ProfileKey, sentence: &str, viewed: bool) {
        self.passing = Some((key.clone(), sentence.to_string()));
        self.viewing = viewed.then_some(key);
    }

    /// Shared read driver for both inspector facts and preview table profiles.
    fn read_entry(
        &mut self,
        key: ProfileKey,
        source: &TypedSource,
        hooks: &crate::data_grid::PreviewHooks,
        for_inspector: bool,
        wake: Option<egui::Context>,
    ) -> Option<KeptEntry> {
        let known = self.peek_entry(&key);
        let in_flight = self.reading.as_ref().is_some_and(|r| r.key == key);
        let passing_here = self.passing.as_ref().is_some_and(|(k, _)| *k == key);
        let fresh = is_fresh_ask(self.viewing.as_ref(), &key, for_inspector);
        if for_inspector {
            self.viewing = Some(key.clone());
        }
        if in_flight {
            return None;
        }
        if let Some(entry) = known.filter(|_| !(passing_here && fresh)) {
            return Some(entry);
        }
        self.passing = None;
        self.start(key, source, hooks.clone(), for_inspector, wake);
        None
    }

    /// Where the profile under `key` stands, starting a read of it on a worker
    /// unless a profile is kept for it or a read of it is under way.
    ///
    /// A refusal that may pass is shown, and read again only on a fresh ask
    /// ([`is_fresh_ask`], whose cases `only_a_new_ask_reads_a_passing_refusal_again`
    /// holds), so a table whose profile keeps running out of time
    /// says so rather than being read again on each frame. A read under way
    /// for another table is stopped: one table is asked about at a time, and
    /// the one asked about now is the one wanted.
    pub(crate) fn read(
        &mut self,
        key: ProfileKey,
        source: &TypedSource,
        hooks: &crate::data_grid::PreviewHooks,
        for_inspector: bool,
    ) -> ProfileRead {
        match self.read_entry(key, source, hooks, for_inspector, None) {
            Some(entry) => entry.as_profile_read(),
            None => ProfileRead::Reading,
        }
    }

    /// Where the full preview profile under `key` stands, starting a worker read
    /// unless one is already kept or in flight.
    pub(crate) fn read_profiles(
        &mut self,
        key: ProfileKey,
        source: &TypedSource,
        hooks: &crate::data_grid::PreviewHooks,
        for_inspector: bool,
        wake: Option<egui::Context>,
    ) -> PreviewProfilesRead {
        match self.read_entry(key, source, hooks, for_inspector, wake) {
            Some(entry) => entry.as_preview_read(),
            None => PreviewProfilesRead::Reading,
        }
    }

    /// Stop the read under way when the inspector started it: the canvas has
    /// moved off the table it was reading, and a preview of the table now in
    /// view should not wait behind it.
    pub(crate) fn stop_the_inspectors(&mut self) {
        self.viewing = None;
        if self.reading.as_ref().is_some_and(|r| r.for_inspector) {
            if let Some(reading) = self.reading.take() {
                reading.stop.stop();
            }
        }
    }

    /// Signal any read under way to stop without waiting for its worker.
    pub(crate) fn stop_all(&mut self) {
        if let Some(reading) = self.reading.take() {
            reading.stop.stop();
        }
    }

    /// The kept columns `read` holds, borrowed from the cache.
    #[must_use]
    pub fn kept(&self, read: &Rc<[ColumnFacts]>) -> Option<&[ColumnFacts]> {
        self.kept.iter().find_map(|(_, kept)| match kept {
            KeptEntry::Read { facts, .. } if Rc::ptr_eq(facts, read) => Some(&**facts),
            _ => None,
        })
    }

    /// How many reads have been started, which a test reads to see a second
    /// ask served from the profile already read.
    #[must_use]
    pub const fn started(&self) -> usize {
        self.started
    }

    /// Whether a read is under way.
    #[must_use]
    pub const fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Keep the answer of the read under way, once it has one.
    fn poll(&mut self) {
        let Some(reading) = &self.reading else {
            return;
        };
        let answer = match reading.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Refused {
                sentence: "The read of the columns stopped without an answer.".into(),
                passing: true,
            }),
        };
        let key = self.reading.take().expect("a read is under way").key;
        let entry = match answer {
            Ok((facts, preview)) => KeptEntry::Read {
                facts: facts.into(),
                preview,
            },
            Err(Refused {
                sentence,
                passing: true,
            }) => {
                self.passing = Some((key, sentence));
                return;
            }
            Err(Refused { sentence, .. }) => KeptEntry::Failed(sentence),
        };
        if self.kept.len() >= PROFILES_KEPT {
            self.kept.remove(0);
        }
        self.kept.push((key, entry));
    }

    fn start(
        &mut self,
        key: ProfileKey,
        source: &TypedSource,
        hooks: crate::data_grid::PreviewHooks,
        for_inspector: bool,
        wake: Option<egui::Context>,
    ) {
        if let Some(reading) = self.reading.take() {
            reading.stop.stop();
        }
        let (tell, answer) = channel();
        let stop = PreviewStop::default();
        let (root, chain) = key.chain.clone();
        let table = key.table.clone();
        let data = source.data.clone();
        let reader = source.reader;
        let hidden = source.raw_columns();
        let catalogue = self.catalogue.clone();
        let required_exts = key.extensions.clone();
        let runner = source.runner.clone();
        let protocol_dir = source.protocol_dir().map(std::path::Path::to_path_buf);
        let ext_config = source.extensions.clone();
        let stopped = stop.clone();
        self.last_hooks = Some(hooks.clone());
        self.workers.retain(|worker| !worker.is_finished());
        let worker = crate::window::spawn_worker("column-profiles", move || {
            let ctx = crate::extensions_ensure::EnsureContext {
                runner: runner.as_ref(),
                protocol_dir: protocol_dir.as_deref(),
                protocol_trusted: ext_config.protocol_trusted,
                edition: ext_config.edition,
            };
            let Some(raw) = crate::extensions_ensure::run_inside_gate_with_ensure(
                &hooks,
                &ext_config.coordinator,
                &ctx,
                &required_exts,
                &stopped,
                &mut |_| {},
                |preview_exts| {
                    brightfield_engine::preview_profile_stoppable(
                        &data,
                        reader,
                        &root,
                        &chain,
                        &table,
                        brightfield_engine::PreviewBounds::new(&stopped),
                        preview_exts,
                    )
                },
            ) else {
                return;
            };
            let answer: Answer = raw
                .map(|(_, columns)| {
                    let profiles: Vec<ColumnProfile> = columns
                        .into_iter()
                        .filter(|column| !hidden.contains(&column.name))
                        .collect();
                    let facts: Vec<ColumnFacts> = profiles
                        .iter()
                        .map(crate::one_step::facts_of_column)
                        .collect();
                    let preview = preview_table_profile(&data, profiles, catalogue.as_deref());
                    (facts, preview)
                })
                .map_err(|refusal| Refused {
                    passing: matches!(
                        refusal,
                        brightfield_engine::PreviewRefusal::TookTooLong { .. }
                            | brightfield_engine::PreviewRefusal::Superseded
                            | brightfield_engine::PreviewRefusal::ExtensionsMissing(_)
                            | brightfield_engine::PreviewRefusal::ExtensionRefused(_)
                    ),
                    sentence: format!("The columns could not be read: {refusal}."),
                });
            let _ = tell.send(answer);
            if let Some(ctx) = wake {
                ctx.request_repaint();
            }
        });
        self.workers.push(worker);
        self.reading = Some(Reading {
            key,
            answer,
            stop,
            for_inspector,
        });
        self.started += 1;
    }
}

/// Build full column profiles and dashboard omission/coordinate metadata once on
/// the worker thread so a preview's columns are drawn from them on UI frames.
fn preview_table_profile(
    data: &std::path::Path,
    profiles: Vec<ColumnProfile>,
    catalogue: Option<&SchemaCatalogue>,
) -> PreviewTableProfile {
    let dash = Dashboard::of(data, &profiles);
    let meta: Vec<PreviewColumnMeta> = profiles
        .iter()
        .map(|profile| {
            let coordinate = dash.tiles().iter().any(|t| {
                matches!(t.chosen_by(), ChosenBy::CoordinatePair { .. })
                    && (t.column() == profile.name
                        || t.paired_column() == Some(profile.name.as_str()))
            });
            let omission = dash
                .omitted()
                .iter()
                .find(|o| o.column == profile.name)
                .map(|o| o.because.to_string());
            PreviewColumnMeta {
                glyph: glyph_for(&profile.semantic, &profile.type_name, catalogue, coordinate),
                is_histogram: omission.is_none() && profile.moments.is_some(),
                omission,
            }
        })
        .collect();
    PreviewTableProfile {
        profiles: profiles.into(),
        meta: meta.into(),
    }
}

/// Whether an ask for `key` is a fresh one: a caller's ask by name always is,
/// and the inspector's is when the table it describes has changed since it
/// last asked, which includes the canvas coming back to the table after
/// leaving it (`only_a_new_ask_reads_a_passing_refusal_again`).
fn is_fresh_ask(viewing: Option<&ProfileKey>, key: &ProfileKey, for_inspector: bool) -> bool {
    !for_inspector || viewing != Some(key)
}

/// Dropping the profiles stops the read under way and waits for every
/// worker to finish: a worker still inside DuckDB when the process exits
/// crashes it on the way out.
impl Drop for ColumnProfiles {
    fn drop(&mut self) {
        self.stop_all();
        if !self
            .last_hooks
            .as_ref()
            .is_some_and(crate::data_grid::PreviewHooks::is_held)
        {
            crate::data_grid::join_preview_workers(self.workers.drain(..));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(table: &str) -> ProfileKey {
        ProfileKey {
            table: table.to_string(),
            content_hash: None,
            chain: (table.to_string(), Vec::new()),
            data: std::path::PathBuf::from("data.csv"),
            files: Vec::new(),
            extensions: Vec::new(),
            protocol_trusted: false,
            edition: crate::edition::current(),
        }
    }

    /// The inspector's ask on each frame after the first is not fresh, so a
    /// refusal that may pass is shown rather than read again at once; a new
    /// table, a return to the table, and a caller's ask by name are fresh.
    #[test]
    fn only_a_new_ask_reads_a_passing_refusal_again() {
        let old = key("old");
        assert!(is_fresh_ask(None, &old, true), "the canvas came to old");
        assert!(
            !is_fresh_ask(Some(&old), &old, true),
            "the inspector asking again, frame after frame"
        );
        assert!(is_fresh_ask(Some(&key("top")), &old, true), "another table");
        assert!(
            is_fresh_ask(Some(&old), &old, false),
            "a caller asking by name"
        );
    }

    /// A refusal that may pass, held for the table in view, is answered as it
    /// is while the inspector keeps asking: no read is started for it.
    #[test]
    fn a_passing_refusal_is_shown_while_the_inspector_keeps_asking() {
        let old = key("old");
        let mut profiles = ColumnProfiles::default();
        profiles.passing = Some((old.clone(), "took too long".to_string()));
        profiles.viewing = Some(old.clone());
        assert_eq!(
            profiles.peek(&old),
            Some(ProfileRead::Failed("took too long".to_string()))
        );
        let passing_here = profiles.passing.as_ref().is_some_and(|(k, _)| *k == old);
        assert!(passing_here && !is_fresh_ask(profiles.viewing.as_ref(), &old, true));
        profiles.stop_the_inspectors();
        assert!(
            is_fresh_ask(profiles.viewing.as_ref(), &old, true),
            "leaving the table makes the next ask a fresh one"
        );
    }

    #[test]
    fn read_cached_retries_passing_refusal_on_fresh_ask_and_updates_viewing() {
        let old = key("old");
        let other = key("other");
        let mut profiles = ColumnProfiles::default();
        profiles.kept.push((
            other.clone(),
            KeptEntry::Read {
                facts: Vec::new().into(),
                preview: PreviewTableProfile {
                    profiles: Vec::new().into(),
                    meta: Vec::new().into(),
                },
            },
        ));
        profiles.passing = Some((old.clone(), "took too long".to_string()));
        profiles.viewing = Some(old.clone());

        // Same inspector visit keeps showing the passing refusal.
        assert_eq!(
            profiles.read_cached(&old, true),
            Some(ProfileRead::Failed("took too long".to_string()))
        );
        // Caller asking by name (`for_inspector: false`) is a fresh ask and
        // must fall through to start a new read without clobbering `viewing`.
        assert_eq!(profiles.read_cached(&old, false), None);
        assert_eq!(profiles.viewing.as_ref(), Some(&old));

        // Visiting another kept table via `read_cached` updates `viewing`, so
        // returning to `old` is then a fresh inspector ask that retries it.
        assert!(matches!(
            profiles.read_cached(&other, true),
            Some(ProfileRead::Read(_))
        ));
        assert_eq!(profiles.viewing.as_ref(), Some(&other));
        assert_eq!(profiles.read_cached(&old, true), None);
        assert_eq!(
            profiles.viewing.as_ref(),
            Some(&other),
            "falling through must leave viewing unchanged until read starts"
        );
    }

    #[test]
    fn op_file_stamp_tracks_read_delimited_and_list_files_changes() {
        let dir = std::env::temp_dir().join(format!(
            "bf-op-file-stamp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let file = dir.join("a.txt");
        std::fs::write(&file, "k;v\n1;a\n").expect("write initial file");

        let delim = PreviewOp::ReadDelimited {
            path: file.clone(),
            model: String::new(),
        };
        let s1 = op_file_stamp(&delim);
        assert_eq!(s1, op_file_stamp(&delim), "unchanged file is a cache hit");
        std::fs::write(&file, "k;v\n1;a\n2;bb\n").expect("update file");
        let s2 = op_file_stamp(&delim);
        assert_ne!(s1, s2, "modified read-delimited file invalidates stamp");

        let list = PreviewOp::ListFiles {
            path: dir.join("*.txt"),
            model: String::new(),
        };
        clear_list_files_stamp_cache();
        let l1 = op_file_stamp(&list);
        assert_eq!(l1, op_file_stamp(&list), "unchanged folder is a cache hit");
        std::fs::write(dir.join("b.txt"), "hello").expect("add second file");
        // Within TTL, the memoised stamp avoids a synchronous directory walk.
        assert_eq!(l1, op_file_stamp(&list), "TTL cache avoids per-frame walk");
        clear_list_files_stamp_cache();
        let l2 = op_file_stamp(&list);
        assert_ne!(l1, l2, "adding a file invalidates list-files stamp");

        // Multi-level non-`**` globs (e.g. `dir/*/*.txt`) descend to the
        // glob's depth so editing a nested file invalidates the stamp.
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).expect("create subdir");
        let nested = sub.join("nested.txt");
        std::fs::write(&nested, "v1").expect("write nested file");
        let multi = PreviewOp::ListFiles {
            path: dir.join("*").join("*.txt"),
            model: String::new(),
        };
        clear_list_files_stamp_cache();
        let m1 = op_file_stamp(&multi);
        assert_eq!(m1, op_file_stamp(&multi), "unchanged nested glob hits");
        std::fs::write(&nested, "v2-longer").expect("edit nested file");
        clear_list_files_stamp_cache();
        let m2 = op_file_stamp(&multi);
        assert_ne!(
            m1, m2,
            "editing a file matched by a multi-level glob invalidates stamp"
        );

        // `ReadColumnar` over a local file or glob invalidates when a matched
        // file changes or is added.
        let pq_stub = dir.join("part1.parquet");
        std::fs::write(&pq_stub, "v1").expect("write parquet stub");
        let columnar = PreviewOp::ReadColumnar {
            path: dir.join("*.parquet"),
            model: String::new(),
        };
        clear_list_files_stamp_cache();
        let c1 = op_file_stamp(&columnar);
        std::fs::write(dir.join("part2.parquet"), "v2-extra").expect("write second parquet stub");
        clear_list_files_stamp_cache();
        let c2 = op_file_stamp(&columnar);
        assert_ne!(
            c1, c2,
            "adding a file matched by a ReadColumnar glob invalidates stamp"
        );

        // `ReadLocal` over a local file invalidates when the file is rewritten.
        let log_stub = dir.join("access.log");
        std::fs::write(&log_stub, "v1").expect("write log stub");
        let local = PreviewOp::ReadLocal {
            reader: brightfield_engine::LocalReader::Log,
            path: log_stub.clone(),
            model: String::new(),
        };
        clear_list_files_stamp_cache();
        let l1 = op_file_stamp(&local);
        std::fs::write(&log_stub, "v2-longer").expect("rewrite log stub");
        clear_list_files_stamp_cache();
        let l2 = op_file_stamp(&local);
        assert!(l1.is_some_and(|stamp| stamp.is_some()));
        assert_ne!(l1, l2, "rewriting a ReadLocal file invalidates stamp");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_key_builds_chain_for_step_named_and_custom_target_manage_ddl() {
        use brightfield_engine::{
            preview_profile_stoppable, FileReader, PreviewBounds, PreviewExtensions,
            PreviewRefusal, PreviewStop,
        };
        let dir = std::env::temp_dir().join(format!(
            "bf-ddl-profile-key-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let csv = dir.join("items.csv");
        std::fs::write(&csv, "a,b\n1,x\n2,y\n").expect("write csv");

        let alter = crate::generated::parse_generated(
            "table_ddl_alter_table",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"alter_table\",\"target\":\"items\",\"alter_action\":\"add_column\",\"column\":\"extra\",\"column_type\":\"INTEGER\"}}\nALTER TABLE \"items\" ADD COLUMN \"extra\" INTEGER;\n",
        )
        .expect("alter parses");
        let view = crate::generated::parse_generated(
            "table_ddl_create_view",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"create_view\",\"source\":\"items\",\"target\":\"summary_view\"}}\nCREATE OR REPLACE VIEW \"summary_view\" AS SELECT a FROM \"items\";\n",
        )
        .expect("view parses");
        let drop = crate::generated::parse_generated(
            "table_ddl_drop_table",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"drop_table\",\"target\":\"items\"}}\nDROP TABLE \"items\";\n",
        )
        .expect("drop parses");

        let source = TypedSource {
            data: csv.clone(),
            reader: FileReader::Csv,
            root_table: "items".to_string(),
            steps: vec![alter, view, drop],
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::default(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let stop = PreviewStop::default();
        let bounds = PreviewBounds::new(&stop);

        // Step-named `alter_table` profiles the altered relation (`a`, `b`, `extra`).
        let alter_key = ColumnProfiles::key("table_ddl_alter_table", None, &source);
        let (rows, cols) = preview_profile_stoppable(
            &source.data,
            source.reader,
            &alter_key.chain.0,
            &alter_key.chain.1,
            &alter_key.table,
            bounds,
            PreviewExtensions::none(),
        )
        .expect("alter_table profiles via step name");
        assert_eq!(rows, 2);
        let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "extra"]);

        // Custom-target `create_view` profiles by both relation name and step name.
        for label in ["summary_view", "table_ddl_create_view"] {
            let k = ColumnProfiles::key(label, None, &source);
            let (rows, cols) = preview_profile_stoppable(
                &source.data,
                source.reader,
                &k.chain.0,
                &k.chain.1,
                &k.table,
                bounds,
                PreviewExtensions::none(),
            )
            .unwrap_or_else(|e| panic!("view profiles via {label}: {e}"));
            assert_eq!(rows, 2);
            let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, ["a"]);
        }

        // Step-named `drop_table` returns its calm Run summary instead of a missing-table error.
        let drop_key = ColumnProfiles::key("table_ddl_drop_table", None, &source);
        assert_eq!(
            preview_profile_stoppable(
                &source.data,
                source.reader,
                &drop_key.chain.0,
                &drop_key.chain.1,
                &drop_key.table,
                bounds,
                PreviewExtensions::none(),
            )
            .expect_err("drop_table returns calm summary"),
            PreviewRefusal::Engine("DDL validated; Run drops the table.".to_string())
        );

        // Profiling the live root table (`root_key` or `key("items")`) does not
        // execute later mutating DDL steps (`alter_table` / `drop_table`), and
        // profiling an earlier step `filtered` before a later `truncate_table`
        // on `filtered` still profiles `filtered`'s pre-DDL rows.
        let root_k = ColumnProfiles::root_key(&source);
        assert!(root_k.chain.1.is_empty());
        let (rows, cols) = preview_profile_stoppable(
            &source.data,
            source.reader,
            &root_k.chain.0,
            &root_k.chain.1,
            &root_k.table,
            bounds,
            PreviewExtensions::none(),
        )
        .expect("root_key profiles live unmutated root table");
        assert_eq!(rows, 2);
        let root_names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(root_names, ["a", "b"]);

        let filtered = crate::generated::parse_generated(
            "filtered",
            "-- generated: filter-rows on items\n-- operation: {\"arguments\":{\"where\":\"a > 1\"},\"on\":\"items\",\"operation\":\"filter-rows\"}\nCREATE OR REPLACE TABLE \"filtered\" AS\nSELECT *\nFROM items\nWHERE a > 1;\n",
        )
        .expect("filtered parses");
        let trunc = crate::generated::parse_generated(
            "table_ddl_truncate_table",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"truncate_table\",\"target\":\"filtered\"}}\nTRUNCATE TABLE \"filtered\";\n",
        )
        .expect("truncate parses");
        let source_with_trunc = TypedSource {
            steps: vec![filtered, trunc],
            ..source
        };
        let filtered_k = ColumnProfiles::key("filtered", None, &source_with_trunc);
        let (rows, _) = preview_profile_stoppable(
            &source_with_trunc.data,
            source_with_trunc.reader,
            &filtered_k.chain.0,
            &filtered_k.chain.1,
            &filtered_k.table,
            bounds,
            PreviewExtensions::none(),
        )
        .expect("pre-DDL step profiles without running later truncate_table");
        assert_eq!(rows, 1);

        // `key_for_step` (used by `MeridianApp::profile_key_for` when `is_typed`
        // excludes an unsaved replacing DDL step) keeps the chain ending at the
        // earlier step rather than executing the unsaved replacement view.
        let replacing = crate::generated::parse_generated(
            "table_ddl_create_view",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"create_view\",\"source\":\"items\",\"target\":\"filtered\"}}\nCREATE OR REPLACE VIEW \"filtered\" AS SELECT a FROM \"items\";\n",
        )
        .expect("replacing view parses");
        let source_with_replacing = TypedSource {
            steps: vec![source_with_trunc.steps[0].clone(), replacing],
            ..source_with_trunc
        };
        let exact_k =
            ColumnProfiles::key_for_step("filtered", "filtered", None, &source_with_replacing);
        let (rows, cols) = preview_profile_stoppable(
            &source_with_replacing.data,
            source_with_replacing.reader,
            &exact_k.chain.0,
            &exact_k.chain.1,
            &exact_k.table,
            bounds,
            PreviewExtensions::none(),
        )
        .expect("key_for_step profiles earlier filtered step without unsaved replacement");
        assert_eq!(rows, 1);
        assert_eq!(cols.len(), 2);

        // A recorded replacing DDL step targeting `root_table` matches through
        // `find_step_for_label(..., |_| false)` and profiles that step, while a
        // mutating `truncate_table` or unsaved (`is_typed`) replacing step
        // targeting `root_table` does not match and keeps the empty root chain.
        let replace_root = crate::generated::parse_generated(
            "table_ddl_replace_root",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"create_table\",\"target\":\"items\",\"columns\":[{\"name\":\"only_col\",\"type\":\"INTEGER\"}]}}\nCREATE OR REPLACE TABLE \"items\" (\"only_col\" INTEGER);\n",
        )
        .expect("replace root parses");
        let trunc_root = crate::generated::parse_generated(
            "table_ddl_trunc_root",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"truncate_table\",\"target\":\"items\"}}\nTRUNCATE TABLE \"items\";\n",
        )
        .expect("truncate root parses");
        let root_steps = vec![replace_root];
        assert_eq!(
            crate::generated::find_step_for_label(&root_steps, "items", |_| false)
                .map(|s| s.name.as_str()),
            Some("table_ddl_replace_root")
        );
        assert_eq!(
            crate::generated::find_step_for_label(&root_steps, "items", |_| true),
            None
        );
        assert_eq!(
            crate::generated::find_step_for_label(
                std::slice::from_ref(&trunc_root),
                "items",
                |_| false
            ),
            None
        );
        let source_replacing_root = TypedSource {
            steps: root_steps,
            ..source_with_replacing
        };
        assert!(
            ColumnProfiles::key("items", None, &source_replacing_root)
                .chain
                .1
                .is_empty(),
            "fallback ColumnProfiles::key keeps empty root chain for root_table"
        );
        let source_trunc_root = TypedSource {
            steps: vec![trunc_root],
            ..source_replacing_root.clone()
        };
        assert!(
            ColumnProfiles::key("items", None, &source_trunc_root)
                .chain
                .1
                .is_empty(),
            "root-targeted truncate_table keeps empty root chain in ColumnProfiles::key"
        );
        let replaced_k = ColumnProfiles::key_for_step(
            "table_ddl_replace_root",
            "items",
            None,
            &source_replacing_root,
        );
        let (_, replaced_cols) = preview_profile_stoppable(
            &source_replacing_root.data,
            source_replacing_root.reader,
            &replaced_k.chain.0,
            &replaced_k.chain.1,
            &replaced_k.table,
            bounds,
            PreviewExtensions::none(),
        )
        .expect("recorded replacing DDL on root_table profiles the replacement schema");
        let replaced_names: Vec<&str> = replaced_cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(replaced_names, ["only_col"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn extension_refusal_is_passing_and_retried_on_fresh_ask() {
        use std::os::unix::fs::PermissionsExt;

        struct HomeGuard(Option<std::ffi::OsString>);
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(prev) => std::env::set_var("HOME", prev),
                    None => std::env::remove_var("HOME"),
                }
            }
        }

        let dir = tempfile::tempdir().expect("temp dir");
        let fake_home = dir.path().join("home");
        std::fs::create_dir_all(&fake_home).expect("create fake home");
        let _home_guard = HomeGuard(std::env::var_os("HOME"));
        std::env::set_var("HOME", &fake_home);

        let csv = dir.path().join("items.csv");
        std::fs::write(&csv, "v\n1\n2\n").expect("write csv");
        let count_file = dir.path().join("count.txt");
        let stub_path = dir.path().join("stub-arc");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, sys\n\
             n = 1\n\
             if os.path.exists({count:?}):\n\
             \x20   n = int(open({count:?}).read().strip()) + 1\n\
             open({count:?}, 'w').write(str(n))\n\
             msg = f'DuckDB extension fts attempt {{n}} offline.'\n\
             print(json.dumps({{'event':'refused','extension':'fts','code':'offline_missing','message':msg}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':False}}), flush=True)\n\
             sys.exit(1)\n",
            count = count_file.to_string_lossy(),
        );
        std::fs::write(&stub_path, script).expect("write stub");
        let mut perms = std::fs::metadata(&stub_path)
            .expect("stub metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub_path, perms).expect("chmod stub");

        let source = TypedSource {
            data: csv,
            reader: brightfield_engine::FileReader::Csv,
            root_table: "items".to_owned(),
            steps: Vec::new(),
            order: None,
            runner: Some(crate::run::Runner::at(&stub_path)),
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: vec!["fts".to_owned()],
            extensions: crate::extensions_ensure::PreviewExtensionConfig {
                protocol_trusted: true,
                edition: crate::edition::Edition::Full,
                coordinator: crate::extensions_ensure::ExtensionEnsureCoordinator::new(),
                ..Default::default()
            },
        };
        let hooks = crate::data_grid::PreviewHooks::isolated();
        let key = ColumnProfiles::key("items", None, &source);
        let mut profiles = ColumnProfiles::default();

        // First visit: fails and records as passing (not permanently kept).
        let wait_failed = |profiles: &mut ColumnProfiles| -> String {
            let deadline = std::time::Instant::now() + brightfield_engine::PREVIEW_DEADLINE;
            loop {
                match profiles.read(key.clone(), &source, &hooks, true) {
                    ProfileRead::Failed(sentence) => return sentence,
                    ProfileRead::Reading => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "profile never settled"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    ProfileRead::Read(_) => panic!("expected refusal"),
                }
            }
        };

        let first = wait_failed(&mut profiles);
        assert!(first.contains("attempt 1 offline"), "got: {first}");
        assert_eq!(profiles.started(), 1);

        // Same visit (another frame while viewing the same key) must not retry.
        assert!(matches!(
            profiles.read(key.clone(), &source, &hooks, true),
            ProfileRead::Failed(_)
        ));
        assert_eq!(profiles.started(), 1);

        // Leaving and revisiting starts a fresh attempt instead of reusing the
        // earlier refusal.
        profiles.stop_the_inspectors();
        let second = wait_failed(&mut profiles);
        assert!(second.contains("attempt 2 offline"), "got: {second}");
        assert_eq!(profiles.started(), 2);
    }
}

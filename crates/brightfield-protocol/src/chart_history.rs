//! A chart file's versions, kept in arcform's local history.
//!
//! brightfield writes a chart file beside a Protocol's spec, and until this
//! module nothing kept the text a Save replaced: after two Saves the first
//! Save's text was gone. arcform's local history keeps each file's own list of
//! versions, keyed by the file's path ([`LocalHistory::record_save_for_file`]
//! and its siblings), and this module is the one place brightfield calls it.
//!
//! **Three kinds of entry, all for the chart file only.** The text a Save
//! replaces is recorded as a checkpoint before the write, and the text it
//! writes is recorded as a save after. The text a Save would have written,
//! when a window closes without saving, is recorded as arcform's unsaved kind
//! ([`record_unsaved`]), which leaves the chart file as it was. The Protocol's
//! own `arcform.yaml` is not recorded here, so its history lists what it listed
//! before.
//!
//! **The steps a close without saving drops ride with the chart.** A grid view
//! or a typed statement kept in a window is a step for `arcform.yaml`, which
//! only arc writes. The unsaved version of the chart carries them as a block
//! of YAML comments after the chart's own text ([`PendingStep`]), so the chart
//! still parses, steps back and draws as it would have, and the Versions panel
//! reads the steps back off the version ([`ChartVersion::kept`]).
//!
//! **A Save is not blocked by the history.** A store that cannot be opened, or
//! an entry that cannot be written, leaves the chart written and is returned as
//! [`NotRecorded`] for the window to say. arcform's own edit roads refuse the
//! write when the checkpoint fails, because their write is a machine's; a Save
//! is the analyst's, and a chart they could not keep is the worse outcome.
//!
//! **Where the store is.** [`HistoryStore::Arcform`] is arcform's conventional
//! root, `$ARCFORM_HISTORY_DIR` when set and `~/.arcform/history` otherwise,
//! and outside the Protocol's folder. [`HistoryStore::At`] names a root,
//! which is how a test keeps its entries out of the home directory.
//! Opening the store makes its root when the root is missing.
//!
//! **Listing and reading back.** [`HistoryStore::versions`] lists a chart
//! file's versions newest first, each with what changed since the version
//! before it and who made it, and [`HistoryStore::read_version`] returns one
//! version's text. The list joins the store with the version log arc keeps in
//! the Protocol's folder: the log travels with the folder and the store's
//! snapshots do not, and the store prunes its oldest versions, so a version
//! the log names and the store lacks is listed as having no text on this
//! machine.
//! Neither writes under the chart file's folder: a listing reads the store,
//! whose root opening it makes when that is missing, and the chart file's
//! folder is not touched. The change is data, a [`ChartChange`], and the words for it are
//! the window's.
//!
//! # Why a Save is recorded with the merge off
//!
//! arcform's plain save merges into the newest entry when that entry is itself
//! a save no older than its merge window: rapid saves debounce to one entry.
//! Two Saves of a chart within that window would then fold the first Save's
//! text away, because the first Save's text is both the newest entry (a save)
//! and the text the second Save replaces (a checkpoint arcform skips as a
//! duplicate of it). So [`ChartVersions::finish`] records the written text
//! with arcform's unmerged save, as arcform's own roads record their
//! after-image, and each Save's text stays a version of its own.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use arc::spec::{
    read_versions, VersionLine, HISTORY_MAX_ENTRIES, MANIFEST_FILENAME, VERSIONS_FILENAME,
};
use brightfield_spec::layout::collect_plot_nodes;
use brightfield_spec::{
    serialise_value, Component, Mark, PlotNode, Spec, SpecValue, ValueOrParamRef,
};
use sha2::{Digest, Sha256};

// Re-exported so a caller that reads the store back, as a test does, names
// arcform's types through this crate and not through a second `arc` pin.
pub use arc::spec::{HistoryEntry, HistoryKind, HistoryWay, LocalHistory};

/// The legacy version log filename arc used before [`VERSIONS_FILENAME`].
/// arc keeps it private, still reads it, and renames it on the next write;
/// moving a file's history rewrites lines in it too when present.
const OLD_VERSIONS_FILENAME: &str = "arcform-log.txt";

/// The marker file inside each per-file snapshot directory naming the canonical
/// file path the directory snapshots. Mirrors arc's private `SPEC_PATH_FILE`.
pub(crate) const SPEC_PATH_FILE: &str = "spec-path";

/// The word brightfield names itself by in the store, so a version written
/// here is listed as reached by brightfield and not by arcform's terminal.
pub const WAY: &str = "brightfield";

/// Where a window keeps the versions of the files it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryStore {
    /// arcform's conventional store: `$ARCFORM_HISTORY_DIR` when set, else
    /// `~/.arcform/history`.
    Arcform,
    /// A store at a chosen root.
    At(PathBuf),
}

/// Why a Save's version was not recorded. The Save itself wrote the chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotRecorded {
    reason: String,
}

impl NotRecorded {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// What went wrong, in the words the window says.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl std::fmt::Display for NotRecorded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for NotRecorded {}

/// Why a chart file's versions could not be listed or one read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotListed {
    reason: String,
}

impl NotListed {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// What went wrong, in the words the window says.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl std::fmt::Display for NotListed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for NotListed {}

impl HistoryStore {
    /// Open the store, creating its root if it is not there, and name
    /// brightfield as the way the versions it records were reached.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] when no root resolves or the root cannot be made a
    /// folder.
    pub fn open(&self) -> Result<LocalHistory, NotRecorded> {
        let history = match self {
            Self::Arcform => LocalHistory::open_default().map_err(|e| {
                NotRecorded::new(format!("the history folder cannot be opened: {e}"))
            })?,
            Self::At(root) => LocalHistory::at_root(root),
        };
        let way = HistoryWay::new(WAY)
            .map_err(|e| NotRecorded::new(format!("the history cannot name brightfield: {e}")))?;
        let history = history.reached_by(way);
        std::fs::create_dir_all(history.root()).map_err(|e| {
            NotRecorded::new(format!(
                "the history folder {} cannot be opened: {e}",
                history.root().display()
            ))
        })?;
        Ok(history)
    }
}

/// One Save's claim on the versions of one chart file: begun before the write,
/// finished after it.
#[derive(Debug)]
pub struct ChartVersions {
    file: PathBuf,
    /// `None` when the store could not be opened.
    history: Option<LocalHistory>,
    /// The first thing that went wrong, if anything has.
    failure: Option<NotRecorded>,
}

impl ChartVersions {
    /// Record `replaced`, the text on disk the coming write replaces, as a
    /// checkpoint in `file`'s own history. `None` is a write that replaces no
    /// text, the first Save of a chart file.
    ///
    /// Call it before the write. It returns no error: a store that cannot be opened
    /// or an entry that cannot be written is held and answered by
    /// [`Self::finish`].
    #[must_use]
    pub fn begin(store: &HistoryStore, file: &Path, replaced: Option<&str>) -> Self {
        let mut versions = Self {
            file: file.to_path_buf(),
            history: None,
            failure: None,
        };
        match store.open() {
            Ok(history) => versions.history = Some(history),
            Err(e) => {
                versions.failure = Some(e);
                return versions;
            }
        }
        if let Some(text) = replaced {
            versions.keep_replaced(text);
        }
        versions
    }

    fn keep_replaced(&mut self, text: &str) {
        let Some(history) = &self.history else {
            return;
        };
        // `Ok(None)` is the newest entry already holding this text, which the
        // unmerged save in `finish` leaves where it is.
        if let Err(e) = history.record_checkpoint_for_file(&self.file, text) {
            self.fail(&e);
        }
    }

    /// Record `written`, the text the Save wrote, and answer whether the
    /// versions of this Save were all recorded.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] with the first reason, for a store that could not be
    /// opened or an entry that could not be written.
    pub fn finish(mut self, written: &str) -> Result<(), NotRecorded> {
        if let Some(history) = &self.history {
            if let Err(e) = history.record_save_unmerged_for_file(&self.file, written) {
                self.fail(&e);
            }
        }
        match self.failure {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }

    fn fail(&mut self, error: &dyn std::fmt::Display) {
        if self.failure.is_none() {
            self.failure = Some(NotRecorded::new(error.to_string()));
        }
    }
}

/// **Record `text`, the chart as a Save would have written it, as a version of
/// the chart file at `file` that was never written to it**: arcform's unsaved
/// kind, recorded when a window closes without saving.
///
/// The chart file keeps its bytes, and a chart file that is not there is not
/// made. arcform keys a file's versions by its folder's canonical path, so a
/// folder that is not there yet, as `panels/` is before a Protocol's first
/// Save, is made empty to key the version by, and taken away again when the
/// version could not be recorded. A text the newest version already holds is
/// not recorded again, and that is not a failure: the store holds it.
///
/// `pending` is each step the window held and no file did, a grid view or a
/// typed statement, written after the chart's text as [`PendingStep`] says.
/// With none the version is the chart's text alone, byte for byte.
///
/// # Errors
///
/// [`NotRecorded`] with the reason, for a store that cannot be opened, a
/// folder that cannot be made, and an entry that cannot be written.
pub fn record_unsaved(
    store: &HistoryStore,
    file: &Path,
    text: &str,
    pending: &[PendingStep],
) -> Result<(), NotRecorded> {
    let history = store.open()?;
    let text = with_pending_steps(text, pending);
    let folder = file
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let mut made: Vec<&Path> = Vec::new();
    if let Some(folder) = folder {
        let mut missing = Vec::new();
        let mut cur = Some(folder);
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() || dir.exists() {
                break;
            }
            missing.push(dir);
            cur = dir.parent();
        }
        for dir in missing.into_iter().rev() {
            if let Err(e) = std::fs::create_dir(dir) {
                for created in made.into_iter().rev() {
                    let _ = std::fs::remove_dir(created);
                }
                return Err(NotRecorded::new(format!(
                    "the folder {} cannot be made: {e}",
                    dir.display()
                )));
            }
            made.push(dir);
        }
    }
    match history.record_unsaved_for_file(file, &text) {
        Ok(_) => Ok(()),
        Err(e) => {
            for created in made.into_iter().rev() {
                // Only the folders made here, and only while each is empty.
                let _ = std::fs::remove_dir(created);
            }
            Err(NotRecorded::new(e.to_string()))
        }
    }
}

/// **A step a window held and no file did when it closed without saving**: a
/// grid view or a typed statement, which a Save would have recorded into
/// `arcform.yaml` through arc.
///
/// The unsaved version of the chart carries each as YAML comments after the
/// chart's own text, under [`PENDING_STEPS_HEADING`]: a `# - ` line with the
/// step in the window's words, then the step's SQL a line at a time, each line
/// led by `#   `. Comments, so the version is still the chart, and stepping
/// back to it draws the chart and no step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingStep {
    /// The step as the close question words it: `Grid view · where
    /// house_age > 28`, `SQL step · housing_sql_by_age`.
    pub words: String,
    /// The SQL the step would have run: a view's condition and order, or the
    /// statement typed.
    pub sql: String,
}

/// The comment line the pending steps follow in an unsaved version.
pub const PENDING_STEPS_HEADING: &str =
    "# Steps this window held when it closed without saving, not recorded in arcform.yaml:";

/// `text` with `pending` written after it as comments, or `text` itself when
/// there are none.
///
/// A block already in `text`, as a version stepped back to and saved again may
/// carry, is taken out first, so a version carries one block, of its own steps.
fn with_pending_steps(text: &str, pending: &[PendingStep]) -> String {
    let mut out = without_pending_steps(text);
    if pending.is_empty() {
        return out;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(PENDING_STEPS_HEADING);
    out.push('\n');
    for step in pending {
        out.push_str("# - ");
        out.push_str(&step.words);
        out.push('\n');
        for line in step.sql.lines() {
            out.push_str("#   ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// **`text` without the pending steps a close without saving wrote after the
/// chart**: the chart's own text, which is what stepping back to an unsaved
/// version draws and what a Save of it writes. A text without them is
/// returned as it is.
#[must_use]
pub fn without_pending_steps(text: &str) -> String {
    if !text.lines().any(|line| line == PENDING_STEPS_HEADING) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut in_block = false;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare == PENDING_STEPS_HEADING {
            in_block = true;
            continue;
        }
        if in_block && (bare.starts_with("# - ") || bare.starts_with("#   ")) {
            continue;
        }
        in_block = false;
        out.push_str(line);
    }
    out
}

/// **The steps an unsaved version carries**, in the order written, read back
/// from the comments [`record_unsaved`] wrote after the chart
/// (`an_unsaved_chart_carries_the_steps_the_window_held`): an empty list for a
/// text without them.
#[must_use]
pub fn pending_steps_in(text: &str) -> Vec<PendingStep> {
    let mut lines = text.lines();
    if !lines.any(|line| line == PENDING_STEPS_HEADING) {
        return Vec::new();
    }
    let mut steps: Vec<PendingStep> = Vec::new();
    for line in lines {
        if let Some(words) = line.strip_prefix("# - ") {
            steps.push(PendingStep {
                words: words.to_string(),
                sql: String::new(),
            });
        } else if let (Some(sql), Some(step)) = (line.strip_prefix("#   "), steps.last_mut()) {
            if !step.sql.is_empty() {
                step.sql.push('\n');
            }
            step.sql.push_str(sql);
        } else {
            break;
        }
    }
    steps
}

// ------------------------------------------------------------ listing a file's versions

/// A chart file's versions as the store holds them, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionList {
    /// The versions kept for the file, the newest first.
    pub versions: Vec<ChartVersion>,
    /// The most versions the store keeps for one file; recording past it
    /// drops the file's oldest.
    pub bound: usize,
    /// The store's folder. arcform's store is outside the chart file's own
    /// folder; a store rooted at a chosen folder ([`HistoryStore::At`]) is
    /// wherever that folder is, inside the chart file's own or not.
    pub folder: PathBuf,
}

impl VersionList {
    /// How many versions are kept for the file.
    #[must_use]
    pub fn kept(&self) -> usize {
        self.versions.len()
    }
}

/// One version of a chart file: what the store recorded, and what changed in
/// it since the version before.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartVersion {
    /// The id that [`HistoryStore::read_version`] reads this version by.
    pub id: String,
    /// A save, or the text before a write, as the store recorded it. A Save
    /// within the merge window of the Save before it is recorded as the text
    /// before a write ([`ChartVersions::finish`]), and the store does not say
    /// which it was.
    pub kind: HistoryKind,
    /// The way it was reached: `brightfield`, `terminal`, `mcp`, or no way for
    /// an entry written by a handle that was not given one. For a version only
    /// the log names, the log line's interface word.
    pub way: Option<String>,
    /// The time the store recorded it, or the log line names, to the
    /// millisecond.
    pub at: SystemTime,
    /// The version's size in bytes: 0 for a version not on this machine,
    /// whose text the store does not hold.
    pub bytes: u64,
    /// What changed since the version before. A version not on this machine,
    /// and one whose version before is not, has nothing to compare with.
    pub change: VersionChange,
    /// Who made it, read from the log line's interface word and, for a store
    /// entry the log does not name, from the way the store recorded. arc's log
    /// does not yet name the person or agent behind a version, so this names
    /// the route only.
    pub who: Who,
    /// Whether the store on this machine holds the version's text, so it can
    /// be shown and restored. A version the Protocol's log names and the store
    /// lacks was made on another machine or before a fresh clone, or was made
    /// here and has since been pruned from the store, which keeps at most
    /// `HISTORY_MAX_ENTRIES` versions of a file.
    pub on_this_machine: bool,
    /// The steps a window held when it closed without saving, which this
    /// unsaved version carries after the chart ([`PendingStep`]), read off
    /// its text. Empty for a save, a checkpoint, and a version whose text is
    /// not on this machine.
    pub kept: Vec<PendingStep>,
}

/// The route a version was made by: the interface word arc wrote on its log
/// line, or the way the store recorded.
///
/// The route is not the maker. An agent driving arc from a terminal comes
/// through as [`Self::ArcCommandLine`], as a person typing would.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// Brightfield's own Save, or a step Brightfield had arc record.
    Brightfield,
    /// arc's command line (`terminal`).
    ArcCommandLine,
    /// arc's MCP server (`mcp`).
    ArcMcp,
    /// A library caller that named itself by another word.
    Other(String),
    /// No word was written.
    Unknown,
}

impl Who {
    /// The route `word` names: `brightfield`, `terminal`, `mcp`, any other
    /// word, or none.
    #[must_use]
    pub fn from_interface(word: Option<&str>) -> Self {
        match word {
            Some(WAY) => Self::Brightfield,
            Some("terminal") => Self::ArcCommandLine,
            Some("mcp") => Self::ArcMcp,
            Some(other) => Self::Other(other.to_string()),
            None => Self::Unknown,
        }
    }
}

/// What changed in a version since the version before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionChange {
    /// The oldest version kept: no version before it to compare with.
    NoPredecessor,
    /// The version before it is listed but not on this machine: the
    /// Protocol's log names it, and the store here holds no text of it to
    /// compare with.
    PredecessorNotHere,
    /// The changes since the version before, in the order the chart reads: each
    /// plot in turn, its attributes and then its marks' channels, and the
    /// edit outside them last. Empty when the two texts are the same.
    Changes(Vec<ChartChange>),
}

/// One change between two versions of a chart file. A value is as the chart
/// writes it: a column on a channel is the column's name, and `None` is a
/// channel or attribute the chart does not carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChartChange {
    /// A mark's channel moved to another column, gained one, or lost it.
    Channel {
        /// The plot's path, as `root/hconcat[0]/vconcat[1]` names it.
        plot: String,
        /// The mark's ordinal among the plot's data marks, from 0, excluding
        /// any automatic countries backdrop layer (`is_countries_backdrop`); on
        /// a map carrying that backdrop this ordinal is shifted relative to raw
        /// YAML layer indices and `ChartEdit` mark ordinals.
        mark: usize,
        /// The channel's key, as the chart spells it (`x`).
        channel: String,
        /// The column before.
        before: Option<String>,
        /// The column after.
        after: Option<String>,
    },
    /// A plot's own attribute changed, was added, or was taken out.
    PlotAttribute {
        /// The plot's path, as [`Self::Channel`] names it.
        plot: String,
        /// The attribute's key, as the chart spells it (`yScale`).
        key: String,
        /// The value before.
        before: Option<String>,
        /// The value after.
        after: Option<String>,
    },
    /// The text changed somewhere other than a channel or a plot attribute: a
    /// comment, a mark added or removed, the data, or a text one of the two
    /// versions could not be read as a chart from.
    EditedOutsideChannels {
        /// How many lines changed. The two texts are compared by longest
        /// common subsequence, and a run of lines taken out and put in between
        /// lines that stay counts as the larger of the two numbers, so three
        /// comment lines changed in place are three.
        lines: usize,
    },
}

impl HistoryStore {
    /// List the versions of the chart file at `file`, the newest first, each
    /// with what changed since the version before it and who made it.
    ///
    /// A file with no recorded version lists none. The listing reads the store,
    /// each version's text, and the version log of the Protocol `file` is in,
    /// and writes nothing under the chart file's folder.
    ///
    /// **The store joined with the log.** A version is listed when the store
    /// holds it or the log names it. One the store holds is on this machine,
    /// and its [`Who`] is the log line's interface word, or the way the store
    /// recorded when the log does not name it, as for an entry an arc from
    /// before the log recorded (`a_store_entry_missing_from_the_log_is_listed`).
    /// A version the log names and the store lacks is not on this machine: its
    /// size is 0 and it has nothing to compare with, so it is
    /// [`VersionChange::NoPredecessor`]; a version of this machine listed
    /// after it is [`VersionChange::PredecessorNotHere`]
    /// (`a_save_here_is_listed_once_newest_first_after_the_logs_older_version`).
    /// A log line whose kind or time does not read is passed over, and a log
    /// that cannot be read names no version, so the store's are listed alone
    /// (`an_unreadable_log_lists_the_stores_versions`).
    ///
    /// **What a change is.** Two versions are parsed as charts. A plot is the
    /// same plot in both when its path is the same, and a mark is the same mark
    /// when its ordinal among the plot's marks is the same. For each such
    /// plot, each attribute and each channel whose value differs is a
    /// [`ChartChange`] naming it. The text changed outside them, and is
    /// reported as [`ChartChange::EditedOutsideChannels`], when the two charts
    /// differ somewhere other than those attributes and channels (a mark
    /// added, the data, a legend), when no attribute or channel differs and the
    /// text does, or when either text does not parse as a chart. When a
    /// version carries both kinds, its count is of the lines that differ,
    /// the lines of the named changes included. A comment edited beside a
    /// named change is not counted: the chart does not carry it, so a comment
    /// is reported by a version whose named changes are empty.
    ///
    /// # Errors
    ///
    /// [`NotListed`] with the reason the store gives for a store that cannot be
    /// opened, and with the reason reading gives for a chart file whose folder
    /// does not exist or a version whose text cannot be read.
    pub fn versions(&self, file: &Path) -> Result<VersionList, NotListed> {
        let history = self.open().map_err(|e| NotListed::new(e.reason()))?;
        let entries = history
            .entries_for_file(file)
            .map_err(|e| NotListed::new(e.to_string()))?;
        let logged = logged_for(file);

        // Each version oldest first, with its text when the store holds it:
        // the store's entries, then the versions only the log names, placed
        // by time. The sort is stable, so entries of one time keep their order.
        let mut listed: Vec<(ChartVersion, Option<String>)> =
            Vec::with_capacity(entries.len() + logged.len());
        for entry in &entries {
            let text = history
                .read_for_file(file, &entry.id)
                .map_err(|e| NotListed::new(e.to_string()))?;
            let way = entry.way.as_ref().map(|way| way.as_str().to_string());
            let interface = logged
                .iter()
                .find(|line| line.version == entry.id)
                .map_or(way.as_deref(), |line| line.interface.as_deref());
            listed.push((
                ChartVersion {
                    id: entry.id.clone(),
                    kind: entry.kind,
                    who: Who::from_interface(interface),
                    way,
                    at: entry.at,
                    bytes: entry.bytes,
                    change: VersionChange::NoPredecessor,
                    on_this_machine: true,
                    kept: if entry.kind == HistoryKind::Unsaved {
                        pending_steps_in(&text)
                    } else {
                        Vec::new()
                    },
                },
                Some(text),
            ));
        }
        for line in &logged {
            if entries.iter().any(|entry| entry.id == line.version) {
                continue;
            }
            let (Some(kind), Some(at)) = (kind_of(&line.kind), time_of(&line.at)) else {
                continue;
            };
            listed.push((
                ChartVersion {
                    id: line.version.clone(),
                    kind,
                    way: line.interface.clone(),
                    at,
                    bytes: 0,
                    change: VersionChange::NoPredecessor,
                    who: Who::from_interface(line.interface.as_deref()),
                    on_this_machine: false,
                    kept: Vec::new(),
                },
                None,
            ));
        }
        listed.sort_by_key(|(version, _)| version.at);

        // Each version of this machine is compared with the one listed
        // before it, when that one's text is here too.
        let mut versions = Vec::with_capacity(listed.len());
        let mut before: Option<Option<String>> = None;
        for (mut version, text) in listed {
            if let (Some(before), Some(text)) = (&before, &text) {
                version.change = match before {
                    Some(before) => VersionChange::Changes(changes_between(before, text)),
                    None => VersionChange::PredecessorNotHere,
                };
            }
            before = Some(text);
            versions.push(version);
        }
        versions.reverse();
        Ok(VersionList {
            versions,
            bound: HISTORY_MAX_ENTRIES,
            folder: history.root().to_path_buf(),
        })
    }

    /// The exact bytes the version `id` of the chart file at `file` recorded,
    /// read from the id [`Self::versions`] lists.
    ///
    /// # Errors
    ///
    /// [`NotListed`] with the reason the store gives for a store that cannot be
    /// opened, and with the reason reading gives for an id the file has no
    /// version under.
    pub fn read_version(&self, file: &Path, id: &str) -> Result<String, NotListed> {
        let history = self.open().map_err(|e| NotListed::new(e.reason()))?;
        history
            .read_for_file(file, id)
            .map_err(|e| NotListed::new(e.to_string()))
    }

    /// **Move the local snapshots and Protocol version log entries of `from` to
    /// `to`**, so a renamed chart or dashboard keeps its version history under
    /// its new path.
    ///
    /// First asks arc's store for `from`'s entries while the log still names
    /// `from`, so any snapshots still keyed under an earlier Protocol folder
    /// path (after a Protocol rename or move) are adopted before the key moves.
    /// Then moves `from`'s snapshot directory to `to`'s key (merging cleanly
    /// and pruning to [`HISTORY_MAX_ENTRIES`] if `to` already had snapshots),
    /// updates its `spec-path` marker, and rewrites matching `"file"` entries
    /// in the Protocol folder's version log (`protocol-versions.jsonl`, and
    /// `arcform-log.txt` if present) without touching other lines.
    ///
    /// A file with no recorded snapshots and no matching log lines is a no-op.
    /// If moving the local snapshot directory fails, the version log is left
    /// untouched so snapshots and log stay aligned. Moving the snapshot
    /// directory leaves the old path empty so a later file of the old name
    /// starts fresh; a copy of the Protocol folder made before the rename whose
    /// chart history has not yet been read therefore lists those entries as not
    /// on this machine.
    ///
    /// # Errors
    ///
    /// [`NotRecorded`] when the store cannot be opened, either path's parent
    /// cannot be canonicalised, the snapshot directory cannot be moved, or the
    /// version log cannot be updated.
    pub fn move_file(&self, from: &Path, to: &Path) -> Result<(), NotRecorded> {
        let from_canonical = canonical_file_path(from)?;
        let to_canonical = canonical_file_path(to)?;
        if from_canonical == to_canonical {
            return Ok(());
        }
        let history = self.open()?;
        // Materialise any snapshots still under an earlier Protocol folder path
        // while the version log still names `from`.
        let _ = history.entries_for_file(from).map_err(|e| {
            NotRecorded::new(format!(
                "could not read history for {}: {e}",
                from.display()
            ))
        })?;
        move_store_dir(history.root(), &from_canonical, &to_canonical)?;
        rewrite_version_logs(from, to)
    }
}

/// **Move a chart or dashboard file's version history from `from` to `to`**,
/// updating the local history store when `store` is `Some` and the Protocol
/// folder's version log either way.
///
/// # Errors
///
/// [`NotRecorded`] with the reason if the snapshots or version log could not be
/// moved.
pub fn move_file_versions(
    store: Option<&HistoryStore>,
    from: &Path,
    to: &Path,
) -> Result<(), NotRecorded> {
    match store {
        Some(store) => store.move_file(from, to),
        None => rewrite_version_logs(from, to),
    }
}

/// The canonical key path for `file`: its file name joined onto its
/// canonicalised parent directory. Mirrors arc's `LocalHistory::file_key`.
pub(crate) fn canonical_file_path(file: &Path) -> Result<PathBuf, NotRecorded> {
    let name = file
        .file_name()
        .ok_or_else(|| NotRecorded::new(format!("{} names no file", file.display())))?;
    if file.is_dir() {
        return Err(NotRecorded::new(format!(
            "{} is a directory; local history keeps a file's versions",
            file.display()
        )));
    }
    let parent = match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let canonical = std::fs::canonicalize(parent)
        .map_err(|e| NotRecorded::new(format!("{}: {e}", parent.display())))?;
    Ok(canonical.join(name))
}

/// The per-file snapshot directory for `canonical_file` under `root`: the first
/// 16 lowercase hex digits of `SHA-256(canonical_file)`. Mirrors arc's private
/// `LocalHistory::key_for`.
pub(crate) fn store_key_dir(root: &Path, canonical_file: &Path) -> PathBuf {
    use std::fmt::Write as _;

    let digest = Sha256::digest(canonical_file.as_os_str().as_encoded_bytes());
    let mut key = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(key, "{byte:02x}");
    }
    root.join(key)
}

/// Move `from_canonical`'s snapshot directory under `root` to `to_canonical`'s
/// key and update its `spec-path` marker. If `to_canonical`'s key directory
/// already exists, merge snapshots into it (preferring `from_canonical` on an
/// id clash), prune oldest-first to [`HISTORY_MAX_ENTRIES`], and remove the old
/// directory.
fn move_store_dir(
    root: &Path,
    from_canonical: &Path,
    to_canonical: &Path,
) -> Result<(), NotRecorded> {
    let old_dir = store_key_dir(root, from_canonical);
    let new_dir = store_key_dir(root, to_canonical);
    if old_dir == new_dir || !old_dir.exists() {
        return Ok(());
    }
    if !old_dir.is_dir() {
        return Err(NotRecorded::new(format!(
            "history entry {} is not a folder",
            old_dir.display()
        )));
    }
    let marker = format!("{}\n", to_canonical.display());
    if !new_dir.exists() {
        std::fs::rename(&old_dir, &new_dir).map_err(|e| {
            NotRecorded::new(format!(
                "could not move history from {} to {}: {e}",
                old_dir.display(),
                new_dir.display()
            ))
        })?;
        write_atomic(&new_dir.join(SPEC_PATH_FILE), marker.as_bytes())?;
        return Ok(());
    }
    if !new_dir.is_dir() {
        return Err(NotRecorded::new(format!(
            "history target {} is not a folder",
            new_dir.display()
        )));
    }
    let old_entries = snapshot_files_in(&old_dir)?;
    let existing_new = snapshot_files_in(&new_dir)?;
    for (_, _, id, file_name) in &old_entries {
        // Remove any prior file for the same entry id in `new_dir` (which may
        // carry a different `.way` suffix) before writing the moved snapshot.
        for (_, _, new_id, new_name) in &existing_new {
            if new_id == id && new_name != file_name {
                let _ = std::fs::remove_file(new_dir.join(new_name));
            }
        }
        let bytes = std::fs::read(old_dir.join(file_name)).map_err(|e| {
            NotRecorded::new(format!(
                "could not read snapshot {}: {e}",
                old_dir.join(file_name).display()
            ))
        })?;
        write_atomic(&new_dir.join(file_name), &bytes)?;
    }
    write_atomic(&new_dir.join(SPEC_PATH_FILE), marker.as_bytes())?;
    prune_store_dir(&new_dir)?;
    std::fs::remove_dir_all(&old_dir).map_err(|e| {
        NotRecorded::new(format!(
            "could not remove old history folder {}: {e}",
            old_dir.display()
        ))
    })
}

/// Snapshot files under `key_dir`, sorted oldest first by `(millis, seq)`.
/// Each tuple is `(millis, seq, entry_id, file_name)`.
fn snapshot_files_in(key_dir: &Path) -> Result<Vec<(u64, u32, String, String)>, NotRecorded> {
    let read = std::fs::read_dir(key_dir)
        .map_err(|e| NotRecorded::new(format!("could not read {}: {e}", key_dir.display())))?;
    let mut found = Vec::new();
    for entry in read {
        let entry = entry
            .map_err(|e| NotRecorded::new(format!("could not read {}: {e}", key_dir.display())))?;
        let name = entry.file_name();
        let Some(file_name) = name.to_str() else {
            continue;
        };
        let Some(stem) = file_name.strip_suffix(".yaml") else {
            continue;
        };
        let id = stem.split_once('.').map_or(stem, |(id, _)| id);
        let Some((millis, seq)) = parse_entry_stamp(id) else {
            continue;
        };
        found.push((millis, seq, id.to_string(), file_name.to_string()));
    }
    found.sort_by_key(|(millis, seq, _, _)| (*millis, *seq));
    Ok(found)
}

/// Parse `<millis>-<seq>-<kind>` into `(millis, seq)`. Mirrors arc's `parse_id`.
fn parse_entry_stamp(id: &str) -> Option<(u64, u32)> {
    let mut parts = id.splitn(3, '-');
    let millis = parts.next()?.parse().ok()?;
    let seq = parts.next()?.parse().ok()?;
    kind_of(parts.next()?)?;
    Some((millis, seq))
}

/// Prune `key_dir` to at most [`HISTORY_MAX_ENTRIES`] snapshots, dropping the
/// oldest first. Mirrors arc's `prune`.
fn prune_store_dir(key_dir: &Path) -> Result<(), NotRecorded> {
    let entries = snapshot_files_in(key_dir)?;
    if entries.len() > HISTORY_MAX_ENTRIES {
        for (_, _, _, file_name) in &entries[..entries.len() - HISTORY_MAX_ENTRIES] {
            let _ = std::fs::remove_file(key_dir.join(file_name));
        }
    }
    Ok(())
}

/// Rewrite every matching `"file"` entry in the Protocol folder's version log
/// (`protocol-versions.jsonl` and, if present, `arcform-log.txt`) from `from`'s
/// relative path to `to`'s relative path.
fn rewrite_version_logs(from: &Path, to: &Path) -> Result<(), NotRecorded> {
    let (Some((old_folder, old_inside)), Some((new_folder, new_inside))) =
        (log_place(from), log_place(to))
    else {
        return Ok(());
    };
    if old_folder != new_folder || old_inside == new_inside {
        return Ok(());
    }
    for filename in [VERSIONS_FILENAME, OLD_VERSIONS_FILENAME] {
        let path = old_folder.join(filename);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(NotRecorded::new(format!(
                    "could not read {}: {e}",
                    path.display()
                )));
            }
        };
        if let Some(updated) = rewrite_log_text(&text, &old_inside, &new_inside) {
            write_atomic(&path, updated.as_bytes())?;
        }
    }
    Ok(())
}

/// Rewrite matching JSON log lines in `text` whose top-level `"file"` equals
/// `old` so their `"file"` becomes `new`, returning `None` when no line
/// matched.
fn rewrite_log_text(text: &str, old: &str, new: &str) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let ending = &line[body.len()..];
        if let Some(rewritten) = rewrite_log_line_file(body, old, new) {
            out.push_str(&rewritten);
            out.push_str(ending);
            changed = true;
        } else {
            out.push_str(line);
        }
    }
    changed.then_some(out)
}

/// Rewrite the top-level `"file"` JSON string value in `line` from `old` to
/// `new`, preserving key order, spacing, and other fields byte-for-byte
/// (`rewrite_log_line_file_preserves_key_order_and_ignores_unrelated_fields`).
/// Returns `None` when `line` is not a JSON object with `"file" == old`.
fn rewrite_log_line_file(line: &str, old: &str, new: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
    if parsed.get("file").and_then(serde_json::Value::as_str) != Some(old) {
        return None;
    }
    let encoded_new = serde_json::to_string(new).ok()?;
    let bytes = line.as_bytes();
    let mut i = skip_ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let mut spans = Vec::new();
    loop {
        i = skip_ws(bytes, i);
        if bytes.get(i) == Some(&b'}') {
            break;
        }
        let (k_start, k_end) = scan_json_string(bytes, i)?;
        let key: String = serde_json::from_str(&line[k_start..k_end]).ok()?;
        i = skip_ws(bytes, k_end);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(bytes, i + 1);
        let (v_start, v_end) = scan_json_value(bytes, i)?;
        if key == "file" {
            if let Ok(val) = serde_json::from_str::<String>(&line[v_start..v_end]) {
                if val == old {
                    spans.push((v_start, v_end));
                }
            }
        }
        i = skip_ws(bytes, v_end);
        match bytes.get(i) {
            Some(&b',') => i += 1,
            Some(&b'}') => break,
            _ => return None,
        }
    }
    if spans.is_empty() {
        return None;
    }
    let mut rewritten = line.to_string();
    for (start, end) in spans.into_iter().rev() {
        rewritten.replace_range(start..end, &encoded_new);
    }
    Some(rewritten)
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn scan_json_string(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some((start, i + 1)),
            _ => i += 1,
        }
    }
    None
}

fn scan_json_value(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    match bytes.get(start)? {
        b'"' => scan_json_string(bytes, start),
        b'{' | b'[' => {
            let mut i = start;
            let mut depth = 0usize;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        let (_, end) = scan_json_string(bytes, i)?;
                        i = end;
                    }
                    b'{' | b'[' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' => {
                        depth = depth.checked_sub(1)?;
                        i += 1;
                        if depth == 0 {
                            return Some((start, i));
                        }
                    }
                    _ => i += 1,
                }
            }
            None
        }
        _ => {
            let mut i = start;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b',' | b'}' | b']')
            {
                i += 1;
            }
            (i > start).then_some((start, i))
        }
    }
}

/// Write `bytes` to `target` via a sibling temporary file and atomic rename.
pub(crate) fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), NotRecorded> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map_or_else(|| "tmp".to_string(), |n| n.to_string_lossy().into_owned());
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp-{}-{seq}", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(NotRecorded::new(format!(
            "could not write {}: {e}",
            target.display()
        )));
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(NotRecorded::new(format!(
            "could not update {}: {e}",
            target.display()
        )));
    }
    Ok(())
}

/// The lines of the version log of `file`'s Protocol that name `file`, in the
/// log's order and each version once. A file in no Protocol's folder, a
/// Protocol with no log, and a log that cannot be read name none, as arc's
/// own `logged_versions` reads a log
/// (`an_unreadable_log_lists_the_stores_versions`).
///
/// The log is the one arc appends a line to as it records a version of
/// `file`. arc keeps the rules that find it private, so they are mirrored
/// here, each beside the arc function it copies, and
/// `arc_s_own_records_are_found_under_the_same_file` in the crate's
/// `chart_history` tests fails if they drift.
pub(crate) fn logged_for(file: &Path) -> Vec<VersionLine> {
    let Some((folder, inside)) = log_place(file) else {
        return Vec::new();
    };
    let Ok(lines) = read_versions(&folder) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    lines
        .into_iter()
        .filter(|line| line.file == inside && seen.insert(line.version.clone()))
        .collect()
}

/// The Protocol folder whose log names the versions of `file`, and the name a
/// line gives `file` there: its path inside that folder, with `/` between its
/// parts. `None` for a file in no Protocol's folder.
///
/// Mirrors arc's `LocalHistory::file_key` (the folder canonicalised, the name
/// not), `protocol_folder` (an `arcform.yaml` belongs to its own folder; any
/// other file to the nearest folder above it holding one) and `log_place`.
fn log_place(file: &Path) -> Option<(PathBuf, String)> {
    let name = file.file_name()?;
    let parent = match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let dir = std::fs::canonicalize(parent).ok()?;
    let file = dir.join(name);
    let folder = if name == MANIFEST_FILENAME {
        dir.as_path()
    } else {
        dir.ancestors()
            .find(|dir| dir.join(MANIFEST_FILENAME).is_file())?
    };
    let inside = file
        .strip_prefix(folder)
        .unwrap_or(&file)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    Some((folder.to_path_buf(), inside))
}

/// The kind a log line's kind word names, or `None` for a word arc does not
/// write. Mirrors arc's `HistoryKind::from_tag`.
fn kind_of(word: &str) -> Option<HistoryKind> {
    match word {
        "save" => Some(HistoryKind::Save),
        "checkpoint" => Some(HistoryKind::Checkpoint),
        "unsaved" => Some(HistoryKind::Unsaved),
        _ => None,
    }
}

/// The time a log line's `at` names, which arc writes as RFC 3339, or `None`
/// for one that does not read as a time.
fn time_of(at: &str) -> Option<SystemTime> {
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    let millis = u64::try_from(at.timestamp_millis()).ok()?;
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(millis))
}

/// What changed from `before` to `after`, as [`HistoryStore::versions`] says.
///
/// Public so a surface that holds a text no version records yet, the chart as
/// an unsaved edit would write it, names its change by the same rule a listed
/// version does.
#[must_use]
pub fn changes_between(before: &str, after: &str) -> Vec<ChartChange> {
    let parsed = (
        crate::chart_text::parse_for_edit(before),
        crate::chart_text::parse_for_edit(after),
    );
    let (Ok(old), Ok(new)) = parsed else {
        return outside(before, after);
    };
    let (old, new) = (old.spec, new.spec);
    let mut changes = named_changes(&old, &new);
    let beyond = without_channels(&old) != without_channels(&new)
        || backdrop_edited_outside_projection_switch(&old, &new);
    if beyond || (changes.is_empty() && before != after) {
        changes.extend(outside(before, after));
    }
    changes
}

/// The one change of a text that differs beyond what the chart names, or an
/// empty list when the texts are the same.
fn outside(before: &str, after: &str) -> Vec<ChartChange> {
    if before == after {
        return Vec::new();
    }
    vec![ChartChange::EditedOutsideChannels {
        lines: lines_changed(before, after),
    }]
}

/// Every plot attribute and mark channel that differs between two charts, for
/// the plots and marks the two share.
fn named_changes(old: &Spec, new: &Spec) -> Vec<ChartChange> {
    let new_plots = collect_plot_nodes(new);
    let mut changes = Vec::new();
    for (path, old_plot) in collect_plot_nodes(old) {
        let Some((_, new_plot)) = new_plots.iter().find(|(p, _)| *p == path) else {
            continue;
        };
        for (key, before, after) in diff_keys(
            old_plot.attributes.iter().map(|(k, v)| (k, show(v))),
            new_plot.attributes.iter().map(|(k, v)| (k, show(v))),
        ) {
            changes.push(ChartChange::PlotAttribute {
                plot: path.clone(),
                key,
                before,
                after,
            });
        }
        for (ordinal, (old_mark, new_mark)) in marks(old_plot).zip(marks(new_plot)).enumerate() {
            for (channel, before, after) in diff_keys(
                old_mark.options.iter().map(|(k, v)| (k, show_option(v))),
                new_mark.options.iter().map(|(k, v)| (k, show_option(v))),
            ) {
                changes.push(ChartChange::Channel {
                    plot: path.clone(),
                    mark: ordinal,
                    channel,
                    before,
                    after,
                });
            }
        }
    }
    changes
}

/// Whether any paired plot edited its countries backdrop layer directly (its
/// fill, stroke, filter, or presence without a matching `projectionType`
/// switch between a map and a non-map).
fn backdrop_edited_outside_projection_switch(old: &Spec, new: &Spec) -> bool {
    fn backdrops(plot: &PlotNode) -> Vec<&Mark> {
        plot.items
            .iter()
            .filter_map(|item| match item {
                Component::Mark(mark) if brightfield_spec::vocab::is_countries_backdrop(mark) => {
                    Some(mark)
                }
                _ => None,
            })
            .collect()
    }
    let new_plots = collect_plot_nodes(new);
    for (path, old_plot) in collect_plot_nodes(old) {
        let Some((_, new_plot)) = new_plots.iter().find(|(p, _)| *p == path) else {
            continue;
        };
        let old_b = backdrops(old_plot);
        let new_b = backdrops(new_plot);
        if old_b == new_b {
            continue;
        }
        let projection_switched =
            old_plot.attributes.get("projectionType") != new_plot.attributes.get("projectionType");
        let switched_presence = old_b.is_empty() != new_b.is_empty();
        if !(switched_presence && projection_switched) {
            return true;
        }
    }
    false
}

/// The data marks among a plot's items, in order, excluding any automatic
/// countries backdrop layer. A legend or an interactor is not a mark.
fn marks(plot: &PlotNode) -> impl Iterator<Item = &Mark> {
    plot.items.iter().filter_map(|item| match item {
        Component::Mark(mark) if !brightfield_spec::vocab::is_countries_backdrop(mark) => {
            Some(mark)
        }
        _ => None,
    })
}

/// The keys whose shown value differs between two maps, with the value before
/// and after: the keys of the first map in its order, then the keys the
/// second map adds.
fn diff_keys<'a>(
    old: impl Iterator<Item = (&'a String, String)>,
    new: impl Iterator<Item = (&'a String, String)>,
) -> Vec<(String, Option<String>, Option<String>)> {
    let old: Vec<(&String, String)> = old.collect();
    let new: Vec<(&String, String)> = new.collect();
    let value_in = |side: &[(&String, String)], key: &String| {
        side.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, shown)| shown.clone())
    };
    let keys = old.iter().map(|(k, _)| *k).chain(
        new.iter()
            .map(|(k, _)| *k)
            .filter(|k| value_in(&old, k).is_none()),
    );
    keys.filter_map(|key| {
        let (before, after) = (value_in(&old, key), value_in(&new, key));
        (before != after).then(|| (key.clone(), before, after))
    })
    .collect()
}

/// A value as the chart writes it: a string is itself, which makes a column the
/// column's name.
fn show(value: &SpecValue) -> String {
    match value {
        SpecValue::String(text) => text.clone(),
        SpecValue::Param(param) => param.to_wire(),
        SpecValue::Aggregate { func, column } => {
            format!("{}({})", func.wire_name(), column.as_deref().unwrap_or(""))
        }
        other => serialise_value(other)
            .map_or_else(|_| format!("{other:?}"), |text| text.trim().to_string()),
    }
}

fn show_option(value: &ValueOrParamRef<SpecValue>) -> String {
    match value {
        ValueOrParamRef::Value(value) => show(value),
        ValueOrParamRef::Param(param) => param.to_wire(),
    }
}

/// `spec` with the plot attributes and mark channels that
/// [`named_changes`] compares taken out, so what remains is what the two
/// charts must share for the named changes to be their whole difference.
fn without_channels(spec: &Spec) -> Spec {
    let mut stripped = spec.clone();
    if let Some(root) = &mut stripped.root {
        strip(root);
    }
    stripped
}

/// Takes the attributes and channels out of the plots [`collect_plot_nodes`]
/// reaches, which are the plots [`named_changes`] pairs by path.
fn strip(component: &mut Component) {
    match component {
        Component::Plot(plot) => {
            plot.attributes.clear();
            plot.items.retain(|item| {
                !matches!(item, Component::Mark(mark) if brightfield_spec::vocab::is_countries_backdrop(mark))
            });
            for item in &mut plot.items {
                if let Component::Mark(mark) = item {
                    mark.options.clear();
                }
            }
        }
        Component::HConcat(concat) | Component::VConcat(concat) => {
            concat.items.iter_mut().for_each(strip);
        }
        _ => {}
    }
}

/// The most cells the line comparison builds before it stops comparing.
const LINE_COMPARE_CELLS: usize = 4_000_000;

/// How many lines changed from `before` to `after`.
///
/// The lines are compared by longest common subsequence, so a line added or
/// taken out does not read as every line below it changing. The lines that
/// differ fall into runs between lines that stay, and a run of `r` lines taken
/// out and `a` lines put in counts as the larger of the two: a line changed in
/// place is one line, and three comment lines changed in place are three.
///
/// Past [`LINE_COMPARE_CELLS`] cells of comparison, the lines between the first
/// and the last that differ count as one run.
fn lines_changed(before: &str, after: &str) -> usize {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    if a.len().saturating_mul(b.len()) > LINE_COMPARE_CELLS {
        return a.len().max(b.len());
    }
    let width = b.len() + 1;
    let mut common = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i * width + j] = if a[i] == b[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut taken, mut put, mut total) = (0, 0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            total += taken.max(put);
            (taken, put) = (0, 0);
            i += 1;
            j += 1;
        } else if j == b.len()
            || (i < a.len() && common[(i + 1) * width + j] >= common[i * width + j + 1])
        {
            taken += 1;
            i += 1;
        } else {
            put += 1;
            j += 1;
        }
    }
    total + taken.max(put)
}

#[cfg(test)]
mod concat_title_tests {
    use super::*;

    #[test]
    fn concat_title_edit_alongside_plot_attribute_reports_edited_outside_channels() {
        let before = "\
title: First title
hconcat:
  - plot:
      - mark: dot
        x: a
        y: b
    width: 300
";
        let after = "\
title: Second title
hconcat:
  - plot:
      - mark: dot
        x: a
        y: b
    width: 400
";
        let changes = changes_between(before, after);
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, ChartChange::EditedOutsideChannels { .. })),
            "expected EditedOutsideChannels for concat title edit: {changes:?}"
        );
    }

    #[test]
    fn rewrite_log_line_file_preserves_key_order_and_ignores_unrelated_fields() {
        let line = r#"{"at":"2026-10-03T07:15:02.123Z","protocol":"charts/a.yaml","file":"charts/a.yaml","kind":"save","interface":"brightfield","version":"1791011702123-000-save","steps":[{"step":"s1","change":"added"}]}"#;
        let rewritten =
            rewrite_log_line_file(line, "charts/a.yaml", "charts/spread.yaml").expect("matches");
        assert_eq!(
            rewritten,
            r#"{"at":"2026-10-03T07:15:02.123Z","protocol":"charts/a.yaml","file":"charts/spread.yaml","kind":"save","interface":"brightfield","version":"1791011702123-000-save","steps":[{"step":"s1","change":"added"}]}"#
        );
        // Non-matching file and non-JSON lines are untouched.
        assert_eq!(
            rewrite_log_line_file(line, "charts/other.yaml", "charts/spread.yaml"),
            None
        );
        assert_eq!(
            rewrite_log_line_file("not json", "charts/a.yaml", "charts/spread.yaml"),
            None
        );
    }

    #[test]
    fn editing_backdrop_style_alongside_named_change_reports_edited_outside_channels() {
        let before = "\
plot:
  - mark: geo
    data: { from: countries, filter: \"iso_a3 <> 'ATA'\" }
    fill: \"#7f7a7530\"
  - mark: dot
    data: { from: pts }
    x: longitude
    y: latitude
projectionType: equirectangular
";
        let after_backdrop_edit = "\
plot:
  - mark: geo
    data: { from: countries, filter: \"iso_a3 <> 'ATA'\" }
    fill: \"#cccccc\"
  - mark: dot
    data: { from: pts }
    x: lon_2
    y: latitude
projectionType: equirectangular
";
        let changes = changes_between(before, after_backdrop_edit);
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, ChartChange::Channel { channel, .. } if channel == "x")),
            "expected named x channel change: {changes:?}"
        );
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, ChartChange::EditedOutsideChannels { .. })),
            "editing the backdrop fill must still report EditedOutsideChannels: {changes:?}"
        );

        let after_projection_switch = "\
plot:
  - mark: dot
    data: { from: pts }
    x: income
    y: latitude
";
        let switched = changes_between(before, after_projection_switch);
        assert!(
            !switched
                .iter()
                .any(|c| matches!(c, ChartChange::EditedOutsideChannels { .. })),
            "removing the automatic backdrop alongside projectionType must not report EditedOutsideChannels: {switched:?}"
        );
    }
}

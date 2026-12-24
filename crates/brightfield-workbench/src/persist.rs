//! The layout file: what it holds, where it lives, and when it is written.
//!
//! # A bad file must never take the window down
//!
//! Every failure mode of the file — absent, unreadable, not JSON, JSON of the
//! wrong shape, the right shape at a version this build does not understand,
//! or naming a pane this build cannot construct — resolves to the same thing:
//! [`LoadOutcome`] says why, and the caller gets the default arrangement. No
//! migration and no prompt, which is the policy the gpui-era shell already
//! settled on and had no reason to revisit.
//!
//! One failure mode is **not** on that list, and it is the quiet one.
//! [`Workspace`] derives `Deserialize`, so a load does not run `Workspace::new`,
//! and a tile tree saved by a build with fewer panes parses perfectly well: a
//! window whose arrangement declares a pane the file has no tile for draws
//! that region **empty**, silently, for as long as the file survives. So
//! [`from_json`] compares the loaded tree's panes with the default
//! arrangement's and, when the file is short one, reports
//! [`LoadOutcome::Incomplete`] and replaces the **arrangement** with the
//! default. That costs the user their splitter positions on the one upgrade
//! that adds a pane, which is a smaller price than a region that is blank and
//! says nothing about why.
//!
//! The rest of the envelope is kept: the window geometry, the start to reopen
//! and the recents were not what was wrong, and resizing somebody's window
//! because an upgrade added a pane is a second change they did not ask for.
//!
//! **The price of that check is building the default arrangement on every
//! successful load**, because the comparison needs something to compare
//! against. It is two registries' worth of tiles, once, at boot.
//!
//! The pane-naming failure mode is not this module's doing.
//! [`ItemId`](crate::ItemId)'s `Deserialize` rejects an id no registry
//! published, so a layout naming a renamed pane fails to *load* rather than
//! materialising a pane nothing can draw. It surfaces here as
//! [`LoadOutcome::Corrupt`], and the ordering that makes it work is that every
//! registry must publish before the file is read.
//!
//! # When it is written
//!
//! `egui_tiles` 0.16 has no layout-changed callback of any kind: `Behavior`
//! exposes only per-pane and per-tab hooks, and `Tree::ui` returns `()`. So
//! the signal is an equality check against the last-written clone —
//! [`DirtyTracker`]. `Tiles`' `PartialEq` is hand-written and deliberately
//! ignores the per-frame `rects` and the `next_tile_id` counter, and
//! [`Workspace`] excludes focus for the same reason, so the compare is exact:
//! a layout pass alone cannot make it true.
//!
//! A drag produces a change per frame, so writes are debounced. The debounce
//! is self-arming — [`DirtyTracker::poll`] re-arms whenever the layout moved
//! since the previous tick — because the alternative is a `layout_changed()`
//! call every caller has to remember at every mutation site, and the one that
//! gets forgotten loses a layout silently.
//!
//! # The bug the spike had, written down so it is not inherited
//!
//! The spike cleared its dirty marker before checking that the write
//! succeeded, so a failed write lost that layout change permanently: the
//! tracker believed the bytes were on disk and never tried again.
//! [`DirtyTracker::poll`] and [`DirtyTracker::flush`] advance `saved` only on
//! `Ok`, and they advance it to *the snapshot that was written* rather than
//! to whatever `live` has since become.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::subject::RunState;
use crate::workspace::Workspace;

/// The layout file's name, under whichever config directory applies.
pub const LAYOUT_FILE: &str = "workspace-layout.json";

/// Bump when the persisted shape changes incompatibly. A mismatch discards
/// the file and rebuilds the default arrangement.
///
/// **2** since a pane's address stopped naming a view. Version 1 wrote each
/// pane as `{"view": …, "item": …}` under a map of one tree per view; version
/// 2 writes one tree, and a pane as the bare item string — see [`PaneKey`].
/// The shapes are incompatible in the way this constant exists for: a
/// version-1 file parses as neither, and without the bump it would report
/// [`LoadOutcome::Corrupt`] — the log line that sends whoever reads it looking
/// for a disk fault instead of an upgrade.
///
/// [`PaneKey`]: crate::PaneKey
pub const LAYOUT_VERSION: u32 = 2;

/// **The hero pane's share of the canvas** in a layout file that never
/// recorded one, and the share a fresh open draws: half of it.
///
/// The number lives here rather than beside the canvas that draws it because
/// `#[serde(default = "…")]` on [`SavedLayout::canvas_split`] has to name a
/// function this crate can see, and this crate cannot see the shell.
/// `brightfield_shell::window::EVEN_CANVAS_SPLIT` is this constant under the
/// name the canvas reads it by, the way `CANVAS_PANE_GAP` is
/// [`crate::chrome::region_gap`]: one number, two names, and the reasoning
/// about why half is written where the canvas draws it.
pub const EVEN_CANVAS_SPLIT: f32 = 0.5;

/// The serde default for [`SavedLayout::canvas_split`] — see the field.
fn even_canvas_split() -> f32 {
    EVEN_CANVAS_SPLIT
}

/// The serde default for [`SavedLayout::ribbon_collapsed`] — see the field.
fn default_true() -> bool {
    true
}

/// How long the layout must sit still before it is written, in milliseconds.
///
/// The same 10s window the gpui-era shell used, and the same one
/// `egui_tiles`' own dock example uses. A quit flushes immediately regardless
/// — see [`DirtyTracker::flush`].
pub const SAVE_DEBOUNCE_MS: u64 = 10_000;

// ---------------------------------------------------------------------------
// What is on disk
// ---------------------------------------------------------------------------

/// The window's size and position, in points.
///
/// `position` is optional because a first boot has none and because a display
/// that has since been unplugged should not pin the window off-screen; the
/// shell is free to ignore a position it cannot honour.
///
/// # Why equality is at whole-point resolution
///
/// This type is inside the [`PartialEq`] the [`DirtyTracker`] compares, and
/// the shell will feed it live window size and position every frame. Window
/// geometry arrives through a scale factor, so a window nobody is touching
/// can report `819.9999` one frame and `820.0001` the next; compared exactly,
/// that is a layout change, and a layout change that never settles is a write
/// every debounce window for the rest of the session.
///
/// So equality is on the values rounded to whole points — an exact
/// equivalence on the rounded value, not a tolerance, so it stays transitive.
/// It bounds the damage to sub-point jitter and nothing more: a window
/// genuinely in motion produces real point-sized changes and *should*
/// eventually be written. That case is the debounce's, not this one's — a
/// drag writes once, when it stops.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct WindowGeometry {
    /// Inner size, in points.
    pub size: [f32; 2],
    /// Outer position, in points, if known.
    pub position: Option<[f32; 2]>,
}

impl PartialEq for WindowGeometry {
    fn eq(&self, other: &Self) -> bool {
        fn points(v: [f32; 2]) -> [i64; 2] {
            [v[0].round() as i64, v[1].round() as i64]
        }
        points(self.size) == points(other.size)
            && self.position.map(points) == other.position.map(points)
    }
}

/// The size a window opens at when nothing was saved for it, in points.
pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [1280.0, 820.0];

impl Default for WindowGeometry {
    fn default() -> Self {
        Self {
            size: DEFAULT_WINDOW_SIZE,
            position: None,
        }
    }
}

/// The smallest inner size the window takes, in points. Every region holds its contents at this
/// size: the title band its name, tabs, Share and Run, the grid four columns, the status band
/// its count, run status and keys hint.
pub const MIN_WINDOW_SIZE: [f32; 2] = [960.0, 640.0];

/// `size` with each side no smaller than [`MIN_WINDOW_SIZE`]'s: what a saved size, or one a
/// document asks for, is raised to before a window is made at it. A side that is not a number
/// takes the minimum.
#[must_use]
pub fn at_least_min_window_size(size: [f32; 2]) -> [f32; 2] {
    [
        MIN_WINDOW_SIZE[0].max(size[0]),
        MIN_WINDOW_SIZE[1].max(size[1]),
    ]
}

/// The whole persisted envelope: the version, the window, the workspace
/// (which carries the window's tile tree), and what the window was last
/// opened on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    /// See [`LAYOUT_VERSION`].
    pub version: u32,
    /// Where and how big the window was.
    pub window: WindowGeometry,
    /// The arrangement.
    pub workspace: Workspace,
    /// The shipped starting point the window last opened, if any.
    ///
    /// # Why the arrangement is not enough
    ///
    /// The rest of this envelope restores *where the panes are*, not *what is
    /// in them*: a shell that restored only [`Self::workspace`] would come up
    /// with the user's splitter positions around panes that are all still
    /// empty. That is not a restored session, and a surface that invites a
    /// first action would be right to go on inviting one.
    ///
    /// So the id of a starting point the binary ships is recorded here and
    /// re-opened at boot. An id rather than a path, deliberately: a path drags
    /// in a file that has since moved or been deleted, and a boot that can
    /// fail is a boot that needs a policy for failing. A shipped start cannot
    /// go missing, and an id this build does not recognise means the same
    /// thing as `None` — open on nothing.
    ///
    /// # Why this is not a [`LAYOUT_VERSION`] bump
    ///
    /// Every file written before this field existed still parses as
    /// [`LoadOutcome::Restored`], so nothing is discarded on upgrade. The
    /// version's own rule is to bump "when the persisted shape changes
    /// incompatibly", and this change is compatible.
    ///
    /// **`#[serde(default)]` is the thing not to drop the day this field stops
    /// being an `Option`.** On an `Option<T>` the attribute is redundant:
    /// serde's derive already reads a missing one as `None`, so removing it
    /// here changes nothing any test can see. On any other type it is the
    /// whole mechanism — a field added at a non-optional type *without* it
    /// makes every file already on every machine fail to parse, which surfaces
    /// as [`LoadOutcome::Corrupt`]: a log line blaming the user's file for a
    /// change this build made, and everybody's arrangement gone. Which is the
    /// opposite way round from how it reads, so it is written down.
    ///
    /// Both halves watched, by adding a second field beside this one at
    /// `u32` and stripping it from a saved file the way
    /// `a_layout_from_before_this_field_existed_still_loads` strips this one:
    /// without the attribute the load reports `Corrupt`, with it `Restored`.
    /// And removing the attribute from this field, an `Option`, leaves that
    /// test green.
    #[serde(default)]
    pub opened: Option<String>,
    /// **The Protocol folder the window was on when the app last ended**, to reopen at the next
    /// launch as it was last saved, or `None`. At most one of this and [`Self::opened`] is set:
    /// [`Self::reopen_start`], [`Self::reopen_protocol_at`] and [`Self::reopen_nothing`] are the
    /// setters, and each clears the other.
    ///
    /// Drafts are not carried across a launch, because the quit's close question settled each
    /// one. Going to the door, by Home or by closing the window, clears both, so the next launch
    /// starts on the door.
    ///
    /// # Why a field of its own and not a second shape of `opened`
    ///
    /// A build from before this field reads `opened` as a string. A Protocol written into it in
    /// any other shape would fail that build's parse and discard the whole layout file on a
    /// downgrade; a field it does not know is ignored instead, since no persisted struct here
    /// denies unknown fields. `a_layout_naming_a_protocol_still_reads_in_the_old_shape` in
    /// `tests/relaunch_restores.rs` holds that. Unlike `opened`, this is a path: a folder can go
    /// missing, and the boot's policy for that is the door with no banner
    /// (`a_restored_protocol_that_was_deleted_opens_the_door`).
    #[serde(default)]
    pub reopen_protocol: Option<PathBuf>,
    /// The Protocols this window has opened, most recent first — what the
    /// front door's Protocols section draws a row from.
    ///
    /// # Why this is not [`Self::opened`] with a longer name
    ///
    /// They answer different questions. `opened` is *what to restore on the
    /// next launch*, so it is one id and the boot path reads it before a
    /// window exists. This is *what the analyst has been working on*, so it is
    /// a list, it outlives the restore, and nothing boots from it. A window
    /// that restores its work and is then sent Home has `opened` cleared, so
    /// the next launch is on the door, and this still naming what it restored
    /// plus everything before it.
    ///
    /// `#[serde(default)]` is load-bearing here in the way the comment on
    /// `opened` says it is **not** load-bearing there: this is a `Vec`, not an
    /// `Option`, so without the attribute every layout file written before
    /// this field existed fails to parse and reports
    /// [`LoadOutcome::Corrupt`] — everybody's arrangement discarded by an
    /// upgrade. `a_layout_from_before_recents_existed_still_loads` strips the
    /// field from a saved file and holds that.
    ///
    /// One thing to know before adding a variant to [`RunState`] — a layout
    /// file naming a state this build does not have fails to *parse*, and that
    /// discards the whole envelope, not just the recent. Growing that enum is a
    /// [`LAYOUT_VERSION`] question even though the enum lives nowhere near this
    /// file.
    #[serde(default)]
    pub recents: Vec<Recent>,
    /// **Where the reader last left the edge between the canvas's two panes**,
    /// as the hero pane's share of the room the pane gap leaves.
    ///
    /// Part of the arrangement, which is what this envelope is for: the edge
    /// is a pane boundary a person drags, and a boundary that came back at
    /// the middle every launch would be a splitter the window forgets. It is
    /// the window's, not the document's — the same two panes stand in it
    /// whatever is open, and a reader who has made the grid wide to read
    /// columns wants it wide for the next file too.
    ///
    /// # Why this is not a [`LAYOUT_VERSION`] bump
    ///
    /// The same reason [`Self::opened`] is not: a file written before this
    /// field existed still parses as [`LoadOutcome::Restored`], so no
    /// arrangement is discarded by the upgrade. The version's rule is to bump
    /// when the shape changes *incompatibly*, and an added field with a
    /// default is compatible.
    ///
    /// # Why the default is a function and not `#[serde(default)]`
    ///
    /// This is an `f32`, and serde's own default for `f32` is **zero** — a
    /// hero pane one point wide and a grid pane taking the whole canvas, on
    /// every layout file written before today. So the attribute names
    /// the private `even_canvas_split` instead, and what an old file restores to is
    /// [`EVEN_CANVAS_SPLIT`]: the split the canvas draws on a fresh open,
    /// which is what those files were last looking at.
    /// `a_layout_from_before_the_canvas_split_existed_opens_at_the_even_split`
    /// strips the field and holds that; dropping the `= "even_canvas_split"`
    /// and leaving a bare `#[serde(default)]` is what it watches redden.
    #[serde(default = "even_canvas_split")]
    pub canvas_split: f32,
    /// **Whether the ribbon was collapsed to its tabs**, so it comes back the
    /// way the analyst left it. Like the canvas split, it is the window's and
    /// not the document's.
    ///
    /// Defaults to `true` (collapsed to the title-band stage tabs), including
    /// for files written before this field existed, while honouring an
    /// explicit `false` when saved. Because this is a `bool` and not an
    /// `Option`, `#[serde(default = "default_true")]` lets older files parse
    /// without a [`LAYOUT_VERSION`] bump;
    /// `legacy_layout_file_without_ribbon_field_defaults_collapsed` in
    /// `tests/layout_file.rs` holds it.
    #[serde(default = "default_true")]
    pub ribbon_collapsed: bool,
}

/// Parse a lowercase word field leniently so a layout file written by a later
/// build carrying a word this build does not know still loads cleanly, while
/// non-string JSON still fails the parse.
fn deserialise_word<'de, T, D>(d: D, parse: impl FnOnce(&str) -> T) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let word = std::borrow::Cow::<'_, str>::deserialize(d)?;
    Ok(parse(&word))
}

/// The field a table's columns are ordered by in the Columns tab.
///
/// Spelled in lowercase in a layout file, as the heading says it. An unknown
/// word, one from a future build or one an earlier build sorted by and this
/// one does not (`median`, `range`), falls back to [`Self::Index`] so the
/// layout file still loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SortField {
    /// The file's own column order.
    #[default]
    Index,
    /// The column's name, ignoring case.
    Name,
    /// The share of rows that are valid: a null or a value that fails the
    /// column's type counts against it.
    Valid,
    /// How many distinct values the column holds.
    Distinct,
}

impl SortField {
    /// The field `word` names in a layout file, or `None` for a word this
    /// build does not sort by.
    fn of_word(word: &str) -> Option<Self> {
        match word {
            "index" => Some(Self::Index),
            "name" => Some(Self::Name),
            "valid" => Some(Self::Valid),
            "distinct" => Some(Self::Distinct),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for SortField {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        deserialise_word(d, |word| Self::of_word(word).unwrap_or_default())
    }
}

/// How a table's columns are ordered in the Columns tab: by which field, and
/// which way.
///
/// A saved order on a field this build does not sort by reads as source
/// order, ascending, whichever way it was turned: the reader's order cannot
/// be kept, and a reversed source order would be a choice nobody made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize)]
pub struct GridSort {
    /// The field the columns are ordered by.
    pub field: SortField,
    /// Whether the order is reversed.
    pub descending: bool,
}

impl<'de> Deserialize<'de> for GridSort {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Saved {
            field: Option<String>,
            descending: bool,
        }
        let saved = Saved::deserialize(d)?;
        Ok(match saved.field.as_deref().map(SortField::of_word) {
            Some(None) => Self::default(),
            Some(Some(field)) => Self {
                field,
                descending: saved.descending,
            },
            None => Self {
                field: SortField::Index,
                descending: saved.descending,
            },
        })
    }
}

/// One remembered Protocol: what the front door's Protocols section draws a
/// row from, without reopening anything.
///
/// Everything the row needs is *recorded*, not derived at draw time, and that
/// is the point: drawing the door must not load five documents to find out
/// what they say. The name is what the window was titled by while it was
/// open, and the run state is what the run contract said then, which is what
/// [`RunState`]'s own doc asks of a surface: read the recorded value rather
/// than deriving one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    /// The shipped starting point this was opened from — the same id
    /// [`SavedLayout::opened`] records, and the id a click on the row
    /// reopens through. An id this build does not recognise is a row that
    /// cannot be reopened, so the door draws no row for it.
    pub id: String,
    /// What to call it: the Protocol's own name, as the window was titled by
    /// while it was open. Recorded rather than looked up from the start,
    /// because a start's `label` is a *verb* for a button ("Open the EDGAR ↔
    /// GLEIF crosswalk") and a row is a noun.
    pub name: String,
    /// The run state the Protocol was last seen in, ingested from the run
    /// contract that was open — never recomputed here. Absent from a file
    /// written before this field existed, which reads as
    /// [`RunState::NeverRun`]: the safe direction, exactly as that enum's
    /// default is.
    #[serde(default)]
    pub run: RunState,
    /// **How this document's columns are ordered in the Columns tab.** Absent
    /// from an older layout file, which restores in source order
    /// ([`SortField::Index`], ascending).
    #[serde(default)]
    pub grid_sort: GridSort,
    // A layout file may carry `grid_layout` and `grid_scale` beside this,
    // fields this build does not read: the grid draws its rows, and a column
    // card keeps its scale unsaved. No persisted struct here denies unknown
    // fields, so such a file loads, and saving it again leaves them out.
    // A build that let the grid move to the ledger wrote where it was, as
    // `grid_spot`. The grid lives on the canvas now, and no persisted struct
    // here denies unknown fields, so a file carrying that field still loads and
    // the field is read as nothing: the grid opens on the canvas.
    /// When it was last opened, in whole seconds since the Unix epoch — what
    /// the row's relative time is measured from.
    ///
    /// Seconds rather than a timestamp type so the file stays plain JSON any
    /// build can read, and a clock that has since gone backwards produces a
    /// row reading *just now* rather than a panic — see the shell's
    /// `relative_time`.
    pub opened_at: u64,
}

/// How many [`Recent`]s the layout file keeps.
///
/// Small on purpose. The front door draws all of them, and a door listing
/// twenty rows is a file browser rather than a way back into the last thing
/// you were doing; the cap is also what stops a file that is written on every
/// open from growing without bound.
/// `the_recents_list_is_capped_and_most_recent_first` pins both halves.
pub const RECENTS_KEPT: usize = 6;

impl SavedLayout {
    /// A layout at the current version, around `workspace`, opened on nothing.
    #[must_use]
    pub fn new(workspace: Workspace) -> Self {
        Self {
            version: LAYOUT_VERSION,
            window: WindowGeometry::default(),
            workspace,
            opened: None,
            reopen_protocol: None,
            recents: Vec::new(),
            canvas_split: EVEN_CANVAS_SPLIT,
            ribbon_collapsed: true,
        }
    }

    /// Reopen the start `id` at the next launch, and no Protocol.
    pub fn reopen_start(&mut self, id: &str) {
        self.opened = Some(id.to_string());
        self.reopen_protocol = None;
    }

    /// Reopen the Protocol in `dir` at the next launch, and no start.
    pub fn reopen_protocol_at(&mut self, dir: &Path) {
        self.reopen_protocol = Some(dir.to_path_buf());
        self.opened = None;
    }

    /// Reopen nothing at the next launch: the front door.
    pub fn reopen_nothing(&mut self) {
        self.opened = None;
        self.reopen_protocol = None;
    }

    /// Record `recent` at the head of [`Self::recents`].
    ///
    /// Reopening something already in the list **moves** it rather than
    /// adding a second row: two rows for one Protocol is a list of events,
    /// and the door offers a list of Protocols. The name, the run state and
    /// the column order are overwritten with what was just seen, because the
    /// older three are by construction the more stale.
    ///
    /// [`Recent`]'s `grid_sort` field is supplied by the caller rather than
    /// read off the existing row, and that is deliberate: the row is replaced
    /// whole, and [`Recent`] has no `Default`, so a caller that omitted it
    /// would fail to compile rather than silently resetting the document to
    /// source order on the next save.
    ///
    /// Trimmed to [`RECENTS_KEPT`] from the tail, so the entry dropped is the
    /// least recently opened one —
    /// `the_recents_list_is_capped_and_most_recent_first` holds the length and
    /// which entry went.
    pub fn remember(&mut self, recent: Recent) {
        self.recents.retain(|r| r.id != recent.id);
        self.recents.insert(0, recent);
        self.recents.truncate(RECENTS_KEPT);
    }

    /// Update the remembered column order for `id` if it already sits in
    /// [`Self::recents`], without altering order or creating an entry for an
    /// unsaved document.
    pub fn record_grid_sort(&mut self, id: &str, grid_sort: GridSort) {
        if let Some(recent) = self.recents.iter_mut().find(|r| r.id == id) {
            recent.grid_sort = grid_sort;
        }
    }

    /// **Point the rows and the restored documents that name a path inside
    /// the folder `from` at the same path inside `to`**: a Protocol renamed
    /// or moved keeps its row, its place in the list and its grid's state,
    /// rather than leaving a row whose file is gone beside a new one. Answers
    /// how many were repointed. An id that is not a path inside `from` is
    /// left as it is.
    pub fn repoint(&mut self, from: &Path, to: &Path) -> usize {
        let moved = |id: &str| {
            Path::new(id)
                .strip_prefix(from)
                .ok()
                .map(|rest| to.join(rest).to_string_lossy().into_owned())
        };
        let mut count = 0;
        for recent in &mut self.recents {
            if let Some(id) = moved(&recent.id) {
                recent.id = id;
                count += 1;
            }
        }
        if let Some(id) = self.opened.as_deref().and_then(moved) {
            self.opened = Some(id);
            count += 1;
        }
        if let Some(dir) = &mut self.reopen_protocol {
            if let Ok(rest) = dir.strip_prefix(from) {
                *dir = to.join(rest);
                count += 1;
            }
        }
        count
    }

    /// How the Columns tab ordered the columns of the document `id` names, or
    /// `None` when no row exists for it.
    #[must_use]
    pub fn grid_sort_of(&self, id: &str) -> Option<GridSort> {
        self.recents
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.grid_sort)
    }

    /// Serialise to pretty JSON.
    ///
    /// # Errors
    ///
    /// If serialisation fails. Every field is plain data, so in practice it
    /// does not — but a layout file is not worth an `unwrap`.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Write to `path`, creating the directory.
    ///
    /// Written to a temporary file beside `path` and renamed over it, so the
    /// file at `path` is only ever the whole of some layout. `std::fs::write`
    /// truncates in place, which means a crash or a full disk part-way
    /// through leaves a half-written file — recoverable, since the load path
    /// degrades to [`LoadOutcome::Corrupt`] and the default arrangement, but
    /// recoverable by discarding the *previous* good layout, which a rename
    /// keeps. `rename` is atomic within a filesystem on every platform this
    /// ships to, and the temporary sits in the same directory to stay on the
    /// same filesystem.
    ///
    /// A failure leaves the temporary behind; it is a fixed name, so the next
    /// successful write reuses and consumes it rather than accumulating.
    ///
    /// # Errors
    ///
    /// On any serialisation or I/O failure, with the path in the message —
    /// the caller logs it and, because [`DirtyTracker`] stays dirty, retries.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let json = self.to_json().map_err(|e| e.to_string())?;
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".tmp");
        let tmp = path.with_file_name(name);
        std::fs::write(&tmp, json).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", path.display())
        })
    }
}

/// Why a load produced what it produced.
///
/// Reported rather than swallowed so a boot can log the reason. "Your layout
/// was reset" with no cause is the kind of thing nobody ever debugs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadOutcome {
    /// The file was restored as saved.
    Restored,
    /// The file parsed at the current version but did not carry every pane
    /// the window draws, so the default arrangement was used instead. What a
    /// layout written before a pane was added looks like.
    Incomplete,
    /// There is no file yet — a first boot.
    NoFile,
    /// The file exists but could not be read.
    Unreadable,
    /// The file did not parse as the current envelope. Includes a layout that
    /// names a pane this build does not have, which
    /// [`ItemId`](crate::ItemId)'s `Deserialize` rejects.
    Corrupt,
    /// The file parsed but carries a different [`LAYOUT_VERSION`].
    VersionMismatch,
}

impl LoadOutcome {
    /// Whether the saved arrangement was used **as saved**.
    ///
    /// [`LoadOutcome::Incomplete`] reports `false`: something the user did not
    /// arrange is now on screen, which is the thing a caller asking this
    /// question wants to know.
    #[must_use]
    pub const fn restored(self) -> bool {
        matches!(self, LoadOutcome::Restored)
    }

    /// A line for the boot log.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            LoadOutcome::Restored => "restored the saved layout",
            LoadOutcome::Incomplete => {
                "the saved layout was missing a pane, rebuilt from the default"
            }
            LoadOutcome::NoFile => "no saved layout",
            LoadOutcome::Unreadable => "the saved layout could not be read",
            LoadOutcome::Corrupt => "the saved layout did not parse",
            LoadOutcome::VersionMismatch => "the saved layout is from another version",
        }
    }
}

/// Parse a layout from JSON text, falling back to `default` on any problem.
///
/// `default` is a closure rather than a value so the two early returns above
/// the parse — absent text, and text that is not JSON — do not build an
/// arrangement they may not reach. A load that gets as far as a
/// parsed envelope **does** build it, because the completeness check below
/// has nothing to compare against otherwise; see the module docs.
///
/// The version is read out of the raw JSON *before* the envelope is
/// deserialised. Checking `saved.version` after a successful parse only works
/// while every version shares a shape: the day one does not, the parse fails
/// first and reports [`LoadOutcome::Corrupt`], which is the wrong answer and
/// the wrong log line for a file that is merely from another build. Reading
/// the field first is what gives [`LoadOutcome::VersionMismatch`] its meaning
/// — and [`LAYOUT_VERSION`] 2 is exactly such a day.
///
/// `default` is also the yardstick for [`LoadOutcome::Incomplete`]: a file
/// whose tree lacks a pane the default arrangement places has its
/// **arrangement** replaced by `default`'s rather than being restored with an
/// empty region. The rest of the file stands — see the module docs.
#[must_use]
pub fn from_json(
    raw: Option<&str>,
    default: impl FnOnce() -> SavedLayout,
) -> (SavedLayout, LoadOutcome) {
    let Some(raw) = raw else {
        return (default(), LoadOutcome::NoFile);
    };
    // Version first, off the raw value: a future shape may not parse as this
    // build's envelope at all, and "from another version" is the honest
    // reason for it rather than "did not parse".
    match serde_json::from_str::<serde_json::Value>(raw) {
        Err(_) => return (default(), LoadOutcome::Corrupt),
        Ok(value) => match value.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v == u64::from(LAYOUT_VERSION) => {}
            Some(_) => return (default(), LoadOutcome::VersionMismatch),
            // No version field at all is not a version this build understands
            // either, but it is also not a well-formed envelope — a file
            // written by something that is not this program. Corrupt.
            None => return (default(), LoadOutcome::Corrupt),
        },
    }
    let Ok(mut saved) = serde_json::from_str::<SavedLayout>(raw) else {
        return (default(), LoadOutcome::Corrupt);
    };
    let fallback = default();
    if saved
        .workspace
        .panes_missing_from(&fallback.workspace)
        .is_empty()
    {
        return (saved, LoadOutcome::Restored);
    }
    // The arrangement, and only the arrangement.
    saved.workspace = fallback.workspace;
    (saved, LoadOutcome::Incomplete)
}

/// Read the layout from `path`, falling back to `default`.
///
/// Each registry must have published its ids *before* this runs, or a
/// perfectly good file is read as [`LoadOutcome::Corrupt`] —
/// `a_boot_publishes_before_it_reads_and_the_window_opens_where_it_was_left`
/// in the shell's `tests/startup.rs` is what holds the ordering.
#[must_use]
pub fn load(path: &Path, default: impl FnOnce() -> SavedLayout) -> (SavedLayout, LoadOutcome) {
    match std::fs::read_to_string(path) {
        Ok(raw) => from_json(Some(&raw), default),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (default(), LoadOutcome::NoFile),
        Err(_) => (default(), LoadOutcome::Unreadable),
    }
}

/// The directory this machine keeps brightfield's own files in.
///
/// An explicit override wins, for tests and portable installs; otherwise the
/// platform config directory — macOS `Application Support`, else
/// `$XDG_CONFIG_HOME`, else `~/.config`. That policy is
/// `brightfield-model`'s `dock_state_file::dock_state_path`, reimplemented
/// rather than imported: only the policy is shared, and it is small enough
/// that duplicating it costs less than the cross-crate dependency.
///
/// Pure in its inputs — the environment is passed, never read — so the
/// selection is testable on every platform's rule at once, and `None` (no
/// home, no config dir) is a real answer rather than a panic.
///
/// **The directory rather than the layout file**, because the layout file is
/// no longer the only thing the application owns here: a start that ships a
/// data file writes those bytes under this directory too, and the two have to
/// land on one policy or a portable install relocates one of them and not the
/// other. [`layout_path`] is this plus [`LAYOUT_FILE`].
#[must_use]
pub fn config_dir(
    env_override: Option<&str>,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if let Some(dir) = env_override.filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if cfg!(target_os = "macos") {
        home.filter(|s| !s.is_empty())
            .map(|h| PathBuf::from(h).join("Library/Application Support/Brightfield"))
    } else if let Some(xdg) = xdg_config_home.filter(|s| !s.is_empty()) {
        Some(PathBuf::from(xdg).join("brightfield"))
    } else {
        home.filter(|s| !s.is_empty())
            .map(|h| PathBuf::from(h).join(".config/brightfield"))
    }
}

/// Where the layout file lives — [`config_dir`] and [`LAYOUT_FILE`].
#[must_use]
pub fn layout_path(
    env_override: Option<&str>,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    config_dir(env_override, xdg_config_home, home).map(|dir| dir.join(LAYOUT_FILE))
}

// ---------------------------------------------------------------------------
// Dirty tracking
// ---------------------------------------------------------------------------

/// Holds the live layout plus a clone of what is durably on disk, and decides
/// when to reconcile them.
///
/// See the module docs for why the signal is an equality check and why the
/// debounce arms itself.
#[derive(Debug)]
pub struct DirtyTracker {
    live: SavedLayout,
    /// A clone of what the last **successful** write put on disk.
    saved: SavedLayout,
    /// What `live` looked like at the previous poll, and when its deadline
    /// falls. `None` means nothing is armed.
    armed: Option<(SavedLayout, u64)>,
}

impl DirtyTracker {
    /// Start tracking, treating `layout` as already on disk.
    ///
    /// That is the right assumption for both entry points: a restored layout
    /// literally is on disk, and a defaulted one is what a *missing* file
    /// means, so writing it out before the user has arranged anything would
    /// only create a file that says nothing.
    #[must_use]
    pub fn new(layout: SavedLayout) -> Self {
        Self {
            saved: layout.clone(),
            live: layout,
            armed: None,
        }
    }

    /// The live layout — what the UI reads.
    #[must_use]
    pub const fn live(&self) -> &SavedLayout {
        &self.live
    }

    /// The live layout — what the UI mutates.
    pub fn live_mut(&mut self) -> &mut SavedLayout {
        &mut self.live
    }

    /// The live workspace, mutably. The common case of [`Self::live_mut`].
    pub fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.live.workspace
    }

    /// Whether the live layout differs from what is durably on disk.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.live != self.saved
    }

    /// Whether a debounced write is armed and has not fired.
    #[must_use]
    pub const fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    /// Tick the debounce at `now_ms`, writing to `path` when the layout has
    /// been dirty and still for [`SAVE_DEBOUNCE_MS`].
    ///
    /// Returns `None` when nothing was written, and the write's result when
    /// something was attempted. The marker advances **only** on `Ok`: a
    /// failed write leaves the tracker dirty, so the exit flush or a later
    /// tick retries it rather than losing that layout change for good. That
    /// is the spike's bug, not inherited.
    ///
    /// A failure re-arms the countdown rather than leaving the deadline in
    /// the past, so a disk that is full or read-only is retried once per
    /// debounce window instead of once per frame.
    ///
    /// There is **no maximum-staleness cap**: because the countdown restarts
    /// on every observed change, a layout that keeps moving is never written,
    /// however long it keeps moving. A drag held for a minute writes nothing
    /// until the mouse stops. That is deliberate rather than overlooked — a
    /// cap would write a layout mid-drag, which is a state the user never
    /// chose and would be restored into if the process died a moment later —
    /// and it is survivable because the only thing that loses the pending
    /// change is a crash *during* the drag: [`DirtyTracker::flush`] covers
    /// quitting, and any ordinary pause writes.
    ///
    /// Costs one clone of the layout per tick while the layout is moving, and
    /// nothing at all while it is still — that clone is the price of not
    /// requiring every mutation site to remember to announce itself, and a
    /// layout is a handful of tiles.
    pub fn poll(&mut self, now_ms: u64, path: &Path) -> Option<Result<(), String>> {
        if !self.is_dirty() {
            self.armed = None;
            return None;
        }
        match &self.armed {
            // Still moving: restart the countdown so a drag burst collapses
            // into one write at the end rather than one per frame.
            Some((snapshot, _)) if *snapshot != self.live => {
                self.armed = Some((self.live.clone(), now_ms + SAVE_DEBOUNCE_MS));
                None
            }
            Some((_, due)) if now_ms >= *due => {
                let result = self.write_to(path);
                if result.is_err() {
                    // Still dirty, and the deadline is now in the past — leave
                    // it there and this would retry on every frame for as long
                    // as the disk stays unwritable.
                    self.armed = Some((self.live.clone(), now_ms + SAVE_DEBOUNCE_MS));
                }
                Some(result)
            }
            Some(_) => None,
            None => {
                self.armed = Some((self.live.clone(), now_ms + SAVE_DEBOUNCE_MS));
                None
            }
        }
    }

    /// Write now if there is anything to write, debounce or not.
    ///
    /// The quit path: a drag followed immediately by a close must not lose
    /// the arrangement to a countdown that had ten seconds left.
    pub fn flush(&mut self, path: &Path) -> Option<Result<(), String>> {
        if !self.is_dirty() {
            self.armed = None;
            return None;
        }
        Some(self.write_to(path))
    }

    fn write_to(&mut self, path: &Path) -> Result<(), String> {
        // Snapshot first: the marker must describe the bytes that actually
        // landed, not whatever `live` becomes afterwards.
        let snapshot = self.live.clone();
        snapshot.save(path)?;
        self.saved = snapshot;
        self.armed = None;
        Ok(())
    }
}

#[cfg(test)]
mod min_size_tests {
    use super::{at_least_min_window_size, DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE};

    #[test]
    fn a_size_below_the_minimum_is_raised_one_side_at_a_time() {
        assert_eq!(at_least_min_window_size([400.0, 300.0]), MIN_WINDOW_SIZE);
        assert_eq!(at_least_min_window_size([1200.0, 300.0]), [1200.0, 640.0]);
        assert_eq!(at_least_min_window_size([400.0, 900.0]), [960.0, 900.0]);
    }

    #[test]
    fn a_size_at_or_over_the_minimum_is_kept() {
        assert_eq!(at_least_min_window_size(MIN_WINDOW_SIZE), MIN_WINDOW_SIZE);
        assert_eq!(at_least_min_window_size([1440.0, 900.0]), [1440.0, 900.0]);
        assert_eq!(
            at_least_min_window_size(DEFAULT_WINDOW_SIZE),
            DEFAULT_WINDOW_SIZE,
            "the size a window opens at by default is under the minimum"
        );
    }

    #[test]
    fn a_side_that_is_not_a_number_takes_the_minimum() {
        assert_eq!(
            at_least_min_window_size([f32::NAN, f32::NAN]),
            MIN_WINDOW_SIZE
        );
    }
}

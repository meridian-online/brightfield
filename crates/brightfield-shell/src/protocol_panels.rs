//! An arc Protocol's panels, loaded headless: one outcome per `panels/*.yaml`.
//!
//! A Protocol an agent wrote draws its charts as panel files, each a Mosaic spec
//! whose marks read the tables the Protocol's run made, by name: `data: { from:
//! T }` is the table `T` in the Protocol's database whenever the panel's own
//! top-level `data:` does not define `T`. That is the rule arc's panel check
//! applies, and [`load`] reads the panels the same way, so a tile that cannot
//! draw says the same thing arc's report says about it.
//!
//! **The database is never held open.** DuckDB lets several processes read a
//! file but refuses a writer while any reader holds it, so a handle kept for as
//! long as the Protocol is open would make the agent's `arc run`, and
//! Brightfield's own Run, fail. Past arc's panel check, which opens and closes
//! it read-only, [`load`] opens the database once: it attaches it
//! read-only to an in-memory DuckDB, copies each table a panel reads into that
//! in-memory database, detaches, and writes the copies to Parquet in a temp
//! directory [`ProtocolPanels`] owns. Each panel is then composed against those
//! files ([`with_protocol_tables`]), so no chart's session touches the
//! `.duckdb` file either.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use arc::spec::{ChartFinding, MANIFEST_FILENAME};
use brightfield_model::panel_capture::{panel_file, CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_spec::layout::Rect;
use serde_yaml::{Mapping, Value};

use crate::design::Mode;
use crate::pictures::PictureStore;
use crate::pipeline::{Composed, LiveDashboard};
use crate::sql_ident::quote;

/// The panels folder of a Protocol, relative to it.
pub(crate) const PANELS_DIR: &str = "panels";

/// The folder [`load`] looks in for chart files.
const PANELS_ONLY_DIRS: &[&str] = &[PANELS_DIR];

/// The folders [`load_shipped`] looks in for chart files, in drawing order.
const SHIPPED_CHART_DIRS: &[&str] = &[DASHBOARDS_DIR, CHARTS_DIR, PANELS_DIR];

/// The schema name the Protocol's database is attached under while it is copied.
const ATTACHED: &str = "__protocol";

/// DuckDB's wording when another process holds the file: the same two phrases
/// arc's own read-only open recognises.
const LOCK_WORDING: [&str; 2] = ["Could not set lock on file", "Conflicting lock is held"];

/// arc's wording when its read-only open meets that lock.
const ARC_LOCK_WORDING: &str = "is in use by another process";

/// A Protocol folder opened for its panels.
pub struct ProtocolPanels {
    /// The Protocol folder.
    pub dir: PathBuf,
    /// The Protocol's `name:`.
    pub name: String,
    /// Where the Protocol's database is, by arc's rules.
    pub db: PathBuf,
    /// The newest run's id, when arc can name one; a reload is due when it changes.
    pub run_id: Option<String>,
    /// One tile per panel, in file-name order.
    pub tiles: Vec<PanelTile>,
    /// The Parquet snapshot the tiles read, shared with any worker thread
    /// loading a tile live and removed once every holder drops.
    tables: Arc<tempfile::TempDir>,
    /// The tables the snapshot could not copy, by their names in lower case, with what stopped
    /// each: a panel reading one holds that as its problem, and the other panels draw.
    skipped: BTreeMap<String, String>,
    /// The pictures the tiles draw, read once however often a tile is composed.
    pictures: PictureStore,
    /// Whether the tiles are composed with DuckDB confined to the snapshot, as a Protocol nobody
    /// has trusted is drawn ([`load_shipped`]).
    pub confined: bool,
    /// The light or dark mode the tiles were composed in.
    pub mode: Mode,
}

impl ProtocolPanels {
    /// The directory holding the Parquet snapshot the tiles were composed against.
    #[must_use]
    pub fn tables_dir(&self) -> &Path {
        self.tables.path()
    }

    /// Compose each tile again, into `viewport` and in `mode`'s ink, from the
    /// same snapshot: what a tile does when the box it is drawn in changes, or
    /// the window's mode does. A tile whose problems came from Brightfield's
    /// own composition is composed again too, so one that failed at one size
    /// can draw at another. A tile holding arc's findings keeps them: those
    /// are about the panel against the database, which a size cannot change.
    pub fn compose_tiles_at(&mut self, viewport: Rect, mode: Mode) {
        let tables = self.tables.path().to_path_buf();
        for tile in &mut self.tiles {
            let ours = match &tile.outcome {
                Ok(_) => true,
                Err(problems) => problems
                    .iter()
                    .all(|p| matches!(p, PanelProblem::Failed(_) | PanelProblem::Unsupported(_))),
            };
            if ours {
                let (outcome, notes) = split(compose_tile(
                    &tile.source,
                    &self.dir,
                    &tables,
                    &self.skipped,
                    viewport,
                    mode,
                    &self.pictures,
                ));
                tile.outcome = outcome;
                tile.notes = notes;
            }
        }
    }

    /// Compose `source` in place of the panel at `index`, into `viewport` and in
    /// `mode`'s ink, from the same snapshot, without touching any other tile or
    /// the tile itself: what an export does to draw one panel a little
    /// differently from the file, such as without its title.
    ///
    /// # Errors
    ///
    /// No tile at `index`, or the problem that kept `source` from drawing.
    pub fn compose_source_at(
        &self,
        index: usize,
        source: &str,
        viewport: Rect,
        mode: Mode,
    ) -> Result<Composed, PanelProblem> {
        if index >= self.tiles.len() {
            return Err(PanelProblem::Failed(no_chart_at(index)));
        }
        compose_tile(
            source,
            &self.dir,
            self.tables.path(),
            &self.skipped,
            viewport,
            mode,
            &self.pictures,
        )
        .map(|(composed, _)| composed)
    }

    /// The tile at `index` as a live dashboard over the snapshot, with its
    /// first picture: what opening a tile as the chart document draws, so a
    /// brush, a click or an axis edit re-queries as on any chart.
    ///
    /// # Errors
    ///
    /// No tile at `index`, or the panel does not parse or load.
    pub fn live_tile(&self, index: usize) -> Result<(LiveDashboard, Composed), String> {
        self.prepare_live_tile(index)?.load(None, Mode::Light)
    }

    /// Validate tile `index` and capture owned inputs so a worker thread can
    /// load and present the live dashboard without borrowing `self` or racing
    /// with snapshot teardown.
    ///
    /// # Errors
    ///
    /// Restricted Protocol, missing tile at `index`, or an unreadable table.
    pub(crate) fn prepare_live_tile(&self, index: usize) -> Result<LiveTileJob, String> {
        // A live chart queries again on every brush and edit, through a session this module
        // does not confine, so a Protocol drawn confined keeps its charts as pictures until it
        // is trusted.
        if self.confined {
            return Err(format!(
                "{} is restricted, so its charts show the results it came with and cannot be \
                 changed. Trust it to work with them.",
                self.name
            ));
        }
        let tile = self.tiles.get(index).ok_or_else(|| no_chart_at(index))?;
        if let Some(problem) = unreadable_table(&tile.source, &self.skipped) {
            return Err(problem.message());
        }
        Ok(LiveTileJob {
            dir: self.dir.clone(),
            file: tile.file.clone(),
            source: tile.source.clone(),
            tables: Arc::clone(&self.tables),
        })
    }
}

/// Owned inputs for loading a panel tile into a [`LiveDashboard`] off the UI
/// thread while keeping the Parquet snapshot directory alive.
pub(crate) struct LiveTileJob {
    dir: PathBuf,
    file: PathBuf,
    source: String,
    tables: Arc<tempfile::TempDir>,
}

impl LiveTileJob {
    /// Parse, load, and present the panel tile against the snapshot at
    /// `viewport` (when known) and in `mode`.
    pub(crate) fn load(
        self,
        viewport: Option<Rect>,
        mode: Mode,
    ) -> Result<(LiveDashboard, Composed), String> {
        let text = with_protocol_tables(&self.source, self.tables.path())?;
        let parsed = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
            .map_err(|e| unread_chart(&e))?;
        let name = self
            .file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let mut live = LiveDashboard::load_parsed(parsed, name, Some(&self.dir))?;
        if let Some(vp) = viewport {
            live.set_viewport(vp);
        }
        live.set_mode(mode);
        let composed = live.present()?;
        Ok((live, composed))
    }
}

/// What is said of a tile index the Protocol has no chart at.
fn no_chart_at(index: usize) -> String {
    format!("The Protocol has no chart at position {}.", index + 1)
}

/// What is said of a chart file the parser would not read, with its reason.
fn unread_chart(error: &dyn std::fmt::Display) -> String {
    format!("Could not read this chart's file: {error}")
}

/// A Mosaic feature this build does not draw, as a sentence names it: its
/// plain name with the word the author wrote beside it, as the blocking banner
/// pairs them, or the word alone where it has no plain name.
fn feature_phrase(wire_name: &str) -> String {
    match brightfield_conformance::plain_feature_name(wire_name) {
        Some(plain) => format!("the {plain} (`{wire_name}`)"),
        None => format!("`{wire_name}`"),
    }
}

/// One panel file and what came of drawing it.
pub struct PanelTile {
    /// The file, relative to the Protocol: `panels/x.yaml`, or, for a Protocol drawn confined,
    /// `charts/x.yaml` or `dashboards/x.yaml` too.
    pub file: PathBuf,
    /// The panel's own `title:`, when it declares one.
    pub title: Option<String>,
    /// The file's text as written, with each `chart:` entry replaced by the chart it names when
    /// the Protocol is drawn confined ([`load_shipped`]).
    pub source: String,
    /// The composed chart, or every problem that kept it from drawing: all of
    /// arc's findings for the panel, else what Brightfield refused. Never an
    /// empty list.
    pub outcome: Result<Composed, Vec<PanelProblem>>,
    /// The notes the tile draws above its chart, read when the chart was
    /// composed and for the box it was composed into, so the band drawn is
    /// always the one the chart left room for, even while a resize waits for
    /// the next composition. Empty for a tile holding its problems.
    pub notes: NoteBand,
}

/// Why one panel did not draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelProblem {
    /// The file is not YAML, or holds no `plot`.
    Unreadable(String),
    /// A mark reads a table that is neither in the panel's data nor in the database.
    MissingTable {
        /// The table the mark names.
        from: String,
    },
    /// A mark reads a column its table does not have.
    MissingColumn {
        /// The table the mark reads.
        from: String,
        /// The column it names.
        column: String,
    },
    /// The panel uses components Brightfield does not draw, by their wire names.
    Unsupported(Vec<String>),
    /// A table the panel reads is in the database but could not be copied out of it for
    /// drawing, such as one holding a type Parquet cannot store.
    UnreadableTable {
        /// The table, as the panel names it.
        from: String,
        /// What stopped the copy, in DuckDB's words or Brightfield's.
        reason: String,
    },
    /// Anything else the composition refused, in its own words.
    Failed(String),
}

impl PanelProblem {
    /// The problem in plain words, as a tile's card and the export's stderr
    /// both say it. The three arc's chart check finds are worded here, not as
    /// arc's report prints them.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::Unreadable(reason) => {
                format!("This chart's file could not be checked: {reason}")
            }
            Self::MissingTable { from } => format!(
                "This chart reads the table {from}, which is neither in the chart's own data \
                 nor made by the Protocol."
            ),
            Self::MissingColumn { from, column } => format!(
                "This chart reads the column {column} from {from}, but {from} has no column of \
                 that name."
            ),
            Self::Unsupported(names) => {
                let features: Vec<String> = names.iter().map(|n| feature_phrase(n)).collect();
                format!("Brightfield cannot show {} yet.", features.join(", "))
            }
            Self::UnreadableTable { from, reason } => {
                format!(
                    "The table {from} could not be read for this chart. Check the step that \
                     makes it, then run the Protocol. The reason given: {reason}"
                )
            }
            Self::Failed(reason) => reason.clone(),
        }
    }

    fn from_finding(finding: &ChartFinding) -> Self {
        match finding {
            ChartFinding::MissingTable { from } => Self::MissingTable { from: from.clone() },
            ChartFinding::MissingColumn { from, column } => Self::MissingColumn {
                from: from.clone(),
                column: column.clone(),
            },
            ChartFinding::Unreadable { reason } => Self::Unreadable(reason.clone()),
            ChartFinding::MissingChart {
                name,
                unreadable: false,
            } => Self::Failed(format!(
                "This dashboard names the chart {name}, which has no file {CHARTS_DIR}/{name}.yaml."
            )),
            ChartFinding::MissingChart {
                name,
                unreadable: true,
            } => Self::Failed(format!(
                "This dashboard names the chart {name}, but its file {CHARTS_DIR}/{name}.yaml \
                 is not a valid chart."
            )),
        }
    }
}

/// Why a Protocol folder did not open for its panels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenProblem {
    /// The folder has no `arcform.yaml`.
    NotAProtocol(PathBuf),
    /// The Protocol has no database yet: it has never run.
    NotRun {
        /// The Protocol folder.
        dir: PathBuf,
    },
    /// The Protocol has no `.yaml` files in the chart folders that were looked in.
    NoPanels {
        /// The Protocol folder.
        dir: PathBuf,
        /// The folders looked in, relative to `dir`.
        folders: &'static [&'static str],
    },
    /// Another process holds the database for writing: a run is in progress.
    Locked {
        /// The database file.
        db: PathBuf,
    },
    /// The database was written by a DuckDB whose storage this one cannot read.
    EngineMismatch {
        /// The database file.
        db: PathBuf,
        /// DuckDB's own error.
        detail: String,
    },
    /// arc refused, or the database could not be read for another reason.
    Arc(String),
}

impl OpenProblem {
    /// The problem in plain words, naming the folder or file it is about.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::NotAProtocol(dir) => {
                format!("{} is not a Protocol: it has no {MANIFEST_FILENAME}", dir.display())
            }
            Self::NotRun { dir } => format!(
                "The Protocol at {} has not run yet, so there are no tables to draw. Run it to create them.",
                dir.display()
            ),
            Self::NoPanels { dir, folders } => format!(
                "The Protocol at {} has no charts to show{}.",
                dir.display(),
                format_empty_folders(folders),
            ),
            Self::Locked { db } => format!(
                "The Protocol is being run, so its database {} is in use. Open it again when the run has finished.",
                db.display()
            ),
            Self::EngineMismatch { db, detail } => {
                let versions = storage_versions(detail).map_or_else(
                    || first_line(detail).to_string(),
                    |(file, readable)| {
                        format!("the file's storage version is {file}, and this version of Brightfield reads {readable}")
                    },
                );
                format!(
                    "The Protocol's database {} was written by a version of DuckDB that this version of Brightfield cannot read: {versions}",
                    db.display()
                )
            }
            Self::Arc(message) => message.clone(),
        }
    }
}

/// Describe which chart folders held no `.yaml` files, matching the list the caller looked in.
fn format_empty_folders(folders: &[&str]) -> String {
    match folders {
        [] => String::new(),
        [only] => format!(": {only}/ holds no .yaml file"),
        [first, last] => format!(": {first}/ and {last}/ hold no .yaml files"),
        [head @ .., last] => {
            let leading: Vec<String> = head.iter().map(|folder| format!("{folder}/")).collect();
            format!(": {} and {last}/ hold no .yaml files", leading.join(", "))
        }
    }
}

/// Whether `panels/` in `dir` holds a panel other than the one chart file
/// Brightfield itself writes for the Protocol, `panel_file(dir, name)`: the
/// sign of panels someone else wrote.
#[must_use]
pub fn agent_panels_in(dir: &Path) -> bool {
    let own = crate::unknown_operator::load_manifest(dir)
        .ok()
        .map(|manifest| panel_file(dir, &manifest.name));
    panel_paths(dir)
        .into_iter()
        .any(|path| Some(&path) != own.as_ref())
}

/// How many panels the Protocol in `dir` holds: the tiles [`load`] makes for it.
#[must_use]
pub fn panel_count(dir: &Path) -> usize {
    panel_paths(dir).len()
}

/// How many charts the Protocol in `dir` holds that can be drawn before it is trusted: the tiles
/// [`load_shipped`] makes for it.
#[must_use]
pub fn shipped_chart_count(dir: &Path) -> usize {
    shipped_chart_paths(dir).len()
}

/// Every chart file a Protocol drawn confined shows: its `dashboards/*.yaml`, then its
/// `charts/*.yaml`, then its `panels/*.yaml`, each folder in file-name order. A `panels/` file
/// that is a byte-for-byte copy of a chart or dashboard is left out, so an archive that carries
/// its charts in both places, for a Brightfield that drew `panels/` alone, shows each once.
fn shipped_chart_paths(dir: &Path) -> Vec<PathBuf> {
    let mut paths = yaml_paths(dir, DASHBOARDS_DIR);
    paths.extend(yaml_paths(dir, CHARTS_DIR));
    let panels = panel_paths(dir);
    if paths.is_empty() || panels.is_empty() {
        paths.extend(panels);
        return paths;
    }
    let Ok(root) = dir.canonicalize() else {
        paths.extend(panels);
        return paths;
    };
    // A file that links outside the folder is never read here: it stays in the list, for the
    // load to refuse in its own tile, and hides no panel.
    let inside = |path: &PathBuf| {
        let canon = path.canonicalize().ok()?;
        (canon.starts_with(&root) && canon.is_file())
            .then(|| std::fs::read(canon).ok())
            .flatten()
    };
    let drawn: BTreeSet<Vec<u8>> = paths.iter().filter_map(inside).collect();
    paths.extend(
        panels
            .into_iter()
            .filter(|panel| inside(panel).is_none_or(|text| !drawn.contains(&text))),
    );
    paths
}

/// Cancellation token shared between the UI thread and a panel-reload worker.
///
/// Setting it stops the worker between steps and interrupts any in-flight
/// DuckDB query (table copy or Parquet export) so the worker detaches and
/// exits promptly when the user navigates away, opens a tile, starts a run, or
/// triggers a newer reload.
#[derive(Clone, Default)]
pub(crate) struct ReloadCancel {
    cancelled: Arc<AtomicBool>,
    interrupt: Arc<Mutex<Option<Arc<duckdb::InterruptHandle>>>>,
}

impl ReloadCancel {
    /// Request cancellation and interrupt any DuckDB query currently running.
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(handle) = self
            .interrupt
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            handle.interrupt();
        }
    }

    /// Whether cancellation has been requested.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Register `handle` to be interrupted if cancellation is requested while
    /// the returned guard lives. If already cancelled, interrupts immediately.
    fn attach(&self, handle: Arc<duckdb::InterruptHandle>) -> ClearInterrupt<'_> {
        *self
            .interrupt
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&handle));
        if self.is_cancelled() {
            handle.interrupt();
        }
        ClearInterrupt(self)
    }

    fn clear(&self) {
        *self
            .interrupt
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }
}

struct ClearInterrupt<'a>(&'a ReloadCancel);

impl Drop for ClearInterrupt<'_> {
    fn drop(&mut self) {
        self.0.clear();
    }
}

fn cancelled_error() -> OpenProblem {
    OpenProblem::Arc("Reloading the charts was cancelled.".to_string())
}

/// Process-wide tracker of active panel-load database reads, keyed by canonical
/// Protocol directory. `Run::begin` waits on its worker thread for any active
/// read of the same directory to finish releasing the database before spawning
/// `arc run`, preventing POSIX lock conflicts after a reload is cancelled
/// (`starting_a_run_while_a_panel_reload_is_in_flight_succeeds_without_a_lock_conflict`).
fn active_db_reads() -> &'static (Mutex<HashMap<PathBuf, usize>>, Condvar) {
    static ACTIVE: OnceLock<(Mutex<HashMap<PathBuf, usize>>, Condvar)> = OnceLock::new();
    ACTIVE.get_or_init(|| (Mutex::new(HashMap::new()), Condvar::new()))
}

fn canonical_dir(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

pub(crate) struct DbReadGuard {
    dir: PathBuf,
}

impl DbReadGuard {
    pub(crate) fn enter(dir: &Path) -> Self {
        let dir = canonical_dir(dir);
        let (lock, _) = active_db_reads();
        let mut counts = lock.lock().unwrap_or_else(PoisonError::into_inner);
        *counts.entry(dir.clone()).or_insert(0) += 1;
        Self { dir }
    }
}

impl Drop for DbReadGuard {
    fn drop(&mut self) {
        let (lock, cvar) = active_db_reads();
        let mut counts = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.dir) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.dir);
            }
        }
        cvar.notify_all();
    }
}

/// Block the calling worker thread until no panel load in this process holds
/// `dir`'s database open for reading.
pub(crate) fn wait_for_db_reads(dir: &Path) {
    let key = canonical_dir(dir);
    let (lock, cvar) = active_db_reads();
    let mut counts = lock.lock().unwrap_or_else(PoisonError::into_inner);
    while counts.get(&key).copied().unwrap_or(0) > 0 {
        counts = cvar.wait(counts).unwrap_or_else(PoisonError::into_inner);
    }
}

/// [`wait_for_db_reads`], returning `false` if `cancelled` is raised before
/// active reads of `dir` finish.
pub(crate) fn wait_for_db_reads_unless_cancelled(dir: &Path, cancelled: &AtomicBool) -> bool {
    let key = canonical_dir(dir);
    let (lock, cvar) = active_db_reads();
    let mut counts = lock.lock().unwrap_or_else(PoisonError::into_inner);
    while counts.get(&key).copied().unwrap_or(0) > 0 {
        if cancelled.load(Ordering::Acquire) {
            return false;
        }
        let (guard, _) = cvar
            .wait_timeout(counts, std::time::Duration::from_millis(10))
            .unwrap_or_else(PoisonError::into_inner);
        counts = guard;
    }
    !cancelled.load(Ordering::Acquire)
}

/// Open the Protocol in `dir` and compose each of its panels into `viewport`.
///
/// A panel that cannot draw is a tile holding its problem; the others draw.
///
/// # Errors
///
/// An [`OpenProblem`] when the folder does not open for its panels.
pub fn load(dir: &Path, viewport: Rect) -> Result<ProtocolPanels, OpenProblem> {
    load_in(dir, viewport, Mode::Light, &ReloadCancel::default())
}

/// [`load`], composing tiles directly in `mode` and stopping early when
/// `cancel` is triggered.
pub(crate) fn load_in(
    dir: &Path,
    viewport: Rect,
    mode: Mode,
    cancel: &ReloadCancel,
) -> Result<ProtocolPanels, OpenProblem> {
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    if !dir.join(MANIFEST_FILENAME).is_file() {
        return Err(OpenProblem::NotAProtocol(dir.to_path_buf()));
    }
    // arc's strict load: this live open goes on to arc's database path and panel check, which
    // refuse a step whose operator arc does not know however the manifest is read here.
    let manifest = arc::spec::Manifest::load(dir).map_err(|e| OpenProblem::Arc(e.to_string()))?;
    let db = arc::spec::protocol_db_path(dir).map_err(|e| OpenProblem::Arc(e.to_string()))?;
    let paths = panel_paths(dir);
    if paths.is_empty() {
        return Err(OpenProblem::NoPanels {
            dir: dir.to_path_buf(),
            folders: PANELS_ONLY_DIRS,
        });
    }
    if !db.is_file() {
        return Err(OpenProblem::NotRun {
            dir: dir.to_path_buf(),
        });
    }

    // Every table any panel reads from the database. A panel that does not
    // parse reads none; one that names a table the database lacks gets arc's
    // finding below, and nothing is copied for it.
    let mut wanted = BTreeSet::new();
    for path in &paths {
        if let Some(panel) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_yaml::from_str::<Value>(&text).ok())
        {
            wanted.extend(database_tables(&panel));
        }
    }
    let tables = tempfile::Builder::new()
        .prefix(crate::node_rows::PROTOCOL_TABLES_FOLDER)
        .tempdir()
        .map_err(|e| {
            OpenProblem::Arc(format!(
                "Could not create a folder for the charts' tables: {e}"
            ))
        })?;
    let (checked, skipped, db_columns) = {
        let _db_read = DbReadGuard::enter(dir);
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        // arc's check opens the database read-only and closes it, and it goes
        // first: a POSIX record lock is the process's, so closing any handle on the
        // file releases every lock this process holds on it, and a check after the
        // snapshot would hide a snapshot that failed to let go
        // (`arc_can_run_while_the_protocol_is_open`).
        let (_, checked) =
            arc::spec::check_charts(dir).map_err(|e| check_problem(dir, &db, &e.to_string()))?;
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let has_param_table_finding = checked.iter().any(|(file, findings)| {
            file.starts_with(PANELS_DIR)
                && findings.iter().any(|finding| {
                    matches!(
                        finding,
                        ChartFinding::MissingTable { from }
                            if brightfield_spec::ast::table_param(from).is_some()
                    )
                })
        });
        let db_columns = if has_param_table_finding {
            database_table_columns(&db)?
        } else {
            BTreeMap::new()
        };
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let skipped = snapshot_tables_cancellable(
            &db,
            &wanted,
            tables.path(),
            false,
            SnapshotColumns::All,
            cancel,
        )?;
        (checked, skipped, db_columns)
    };
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    let run_id = arc::spec::run_tables(dir, None).ok().map(|run| run.run_id);

    let pictures = PictureStore::new(Some(dir), false);
    let mut tiles = Vec::new();
    for (file, findings) in checked
        .into_iter()
        .filter(|(file, _)| file.starts_with(PANELS_DIR))
    {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let source = std::fs::read_to_string(dir.join(&file)).unwrap_or_default();
        let parsed_yaml = serde_yaml::from_str::<Value>(&source).ok();
        let findings = resolve_param_table_findings(
            findings,
            parsed_yaml.as_ref(),
            parsed_yaml.as_ref(),
            |table| find_table_columns(&db_columns, table),
        );
        let title = parsed_yaml
            .as_ref()
            .and_then(|panel| panel.get("title")?.as_str().map(str::to_string));
        let (outcome, notes) = if findings.is_empty() {
            split(compose_tile(
                &source,
                dir,
                tables.path(),
                &skipped,
                viewport,
                mode,
                &pictures,
            ))
        } else {
            (
                Err(findings.iter().map(PanelProblem::from_finding).collect()),
                NoteBand::default(),
            )
        };
        tiles.push(PanelTile {
            file,
            title,
            source,
            outcome,
            notes,
        });
    }

    Ok(ProtocolPanels {
        dir: dir.to_path_buf(),
        name: manifest.name,
        db,
        run_id,
        tiles,
        tables: Arc::new(tables),
        skipped,
        pictures,
        confined: false,
        mode,
    })
}

/// Open the Protocol in `dir` for its charts as a Protocol nobody has trusted opens: one tile per
/// file in `dashboards/`, `charts/` and `panels/`, drawn from the results it carries and
/// nothing else: the database its manifest's `db:` names inside its own folder, or the
/// `.results/` Parquet files written beside its charts when no database sits inside the folder.
///
/// A database is read with DuckDB confined to that file and the snapshot folder, with external
/// access, the network and extension loading off, so a view in it that reads another file is
/// refused rather than run. Shipped `.results/` files are copied into the snapshot folder only
/// when they stay inside the Protocol folder once links are followed, and a chart file, or a chart
/// a dashboard names, that does not is a tile saying so. Each chart is composed confined to the
/// snapshot. arc's panel check is not run, since it opens the database without
/// that bound; a panel naming a table the snapshot lacks says so as its own problem.
///
/// # Errors
///
/// An [`OpenProblem`] when the folder does not open for its panels, and
/// [`OpenProblem::NotRun`] for one that carries neither a database nor `.results/` Parquet files
/// inside its folder.
pub fn load_shipped(dir: &Path, viewport: Rect) -> Result<ProtocolPanels, OpenProblem> {
    load_shipped_in(dir, viewport, Mode::Light, &ReloadCancel::default())
}

/// [`load_shipped`], composing tiles directly in `mode` and stopping early when
/// `cancel` is triggered.
pub(crate) fn load_shipped_in(
    dir: &Path,
    viewport: Rect,
    mode: Mode,
    cancel: &ReloadCancel,
) -> Result<ProtocolPanels, OpenProblem> {
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    if !dir.join(MANIFEST_FILENAME).is_file() {
        return Err(OpenProblem::NotAProtocol(dir.to_path_buf()));
    }
    let manifest =
        crate::unknown_operator::load_manifest(dir).map_err(|e| OpenProblem::Arc(e.to_string()))?;
    let paths = shipped_chart_paths(dir);
    if paths.is_empty() {
        return Err(OpenProblem::NoPanels {
            dir: dir.to_path_buf(),
            folders: SHIPPED_CHART_DIRS,
        });
    }
    let canon_dir = dir
        .canonicalize()
        .map_err(|e| OpenProblem::Arc(format!("Could not read {}: {e}", dir.display())))?;
    let mut wanted = BTreeSet::new();
    let mut read = Vec::with_capacity(paths.len());
    for path in &paths {
        let file = path.strip_prefix(dir).unwrap_or(path).to_path_buf();
        let source = read_chart_source(dir, &canon_dir, &file, &file.to_string_lossy())
            .map(|(_, resolved)| resolved.text);
        if let Ok(source) = &source {
            wanted.extend(protocol_tables(source));
        }
        read.push((file, source));
    }
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    let tables = tempfile::Builder::new()
        .prefix(crate::node_rows::PROTOCOL_TABLES_FOLDER)
        .tempdir()
        .map_err(|e| {
            OpenProblem::Arc(format!(
                "Could not create a folder for the charts' tables: {e}"
            ))
        })?;
    let (db, skipped) = if let Some(db) = shipped_database(dir, &manifest) {
        let _db_read = DbReadGuard::enter(dir);
        let skipped = snapshot_tables_cancellable(
            &db,
            &wanted,
            tables.path(),
            true,
            SnapshotColumns::All,
            cancel,
        )?;
        (db, skipped)
    } else if let Some(results_dir) = shipped_results_dir(dir) {
        let skipped = copy_shipped_results(dir, &results_dir, &wanted, tables.path(), cancel)?;
        let db = arc::spec::protocol_db_path(dir).unwrap_or(results_dir);
        (db, skipped)
    } else {
        return Err(OpenProblem::NotRun {
            dir: dir.to_path_buf(),
        });
    };
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    let run_id = arc::spec::run_tables(dir, None).ok().map(|run| run.run_id);
    let pictures = PictureStore::new(Some(dir), true);
    let mut tiles = Vec::with_capacity(paths.len());
    for (file, source) in read {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let source = match source {
            Ok(source) => source,
            Err(reason) => {
                // Held as unreadable, which composing the tiles at another size leaves as it is.
                tiles.push(PanelTile {
                    file,
                    title: None,
                    source: String::new(),
                    outcome: Err(vec![PanelProblem::Unreadable(reason)]),
                    notes: NoteBand::default(),
                });
                continue;
            }
        };
        let title = serde_yaml::from_str::<Value>(&source)
            .ok()
            .and_then(|panel| panel.get("title")?.as_str().map(str::to_string));
        let (outcome, notes) = split(compose_tile(
            &source,
            dir,
            tables.path(),
            &skipped,
            viewport,
            mode,
            &pictures,
        ));
        tiles.push(PanelTile {
            file,
            title,
            source,
            outcome,
            notes,
        });
    }
    Ok(ProtocolPanels {
        dir: dir.to_path_buf(),
        name: manifest.name,
        db,
        run_id,
        tiles,
        tables: Arc::new(tables),
        skipped,
        pictures,
        confined: true,
        mode,
    })
}

/// Where report chart data should be loaded from when composing report embeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportChartSource<'a> {
    /// Validate with `arc::spec::check_chart` and snapshot tables from the Protocol's DuckDB
    /// database for unconfined reports.
    Database(&'a Path),
    /// Confined mode: copy shipped Parquet files strictly from `.results/` inside the Protocol
    /// folder and compose with DuckDB confined to that snapshot.
    ParquetResults(&'a Path),
}

/// One composed chart, dashboard, or panel ready to render into a bound report.
pub struct ReportChartTile {
    /// Protocol-relative chart path (`charts/...`, `dashboards/...`, or `panels/...`).
    pub path: String,
    /// Composed scene (with top-level `title:` stripped when `strip_title` was requested).
    pub composed: Composed,
}

/// Remove the top-level `title:` from YAML `source`, returning the text unchanged if it has none
/// or is not a YAML mapping.
#[must_use]
pub(crate) fn without_top_level_title(source: &str) -> String {
    let Ok(mut doc) = serde_yaml::from_str::<Value>(source) else {
        return source.to_string();
    };
    let removed = doc
        .as_mapping_mut()
        .is_some_and(|top| top.remove("title").is_some());
    if removed {
        serde_yaml::to_string(&doc).unwrap_or_else(|_| source.to_string())
    } else {
        source.to_string()
    }
}

pub(crate) fn validate_report_chart_rel(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty()
        || rel.contains('\\')
        || rel.contains('\0')
        || rel
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("{rel}: invalid chart path"));
    }
    let path = Path::new(rel);
    let mut comps = path.components();
    let allowed = matches!(
        comps.next(),
        Some(std::path::Component::Normal(dir))
            if dir == CHARTS_DIR || dir == DASHBOARDS_DIR || dir == PANELS_DIR
    );
    if !allowed
        || !comps.all(|c| matches!(c, std::path::Component::Normal(_)))
        || path.extension().is_none_or(|e| e != "yaml")
    {
        return Err(format!(
            "{rel}: chart path must be a relative .yaml file under {CHARTS_DIR}/, {DASHBOARDS_DIR}/, or {PANELS_DIR}/"
        ));
    }
    Ok(path.to_path_buf())
}

/// Check that `chart: <name>` entries named by a dashboard YAML resolve inside `canon_dir` and
/// are regular files before reading `charts/<name>.yaml`
/// (`load_report_charts_refuses_dot_chart_name_symlink_escaping_folder`).
pub(crate) fn ensure_dashboard_charts_contained(
    dir: &Path,
    canon_dir: &Path,
    raw_source: &str,
    rel_display: &str,
) -> Result<(), String> {
    let charts_dir = dir.join(CHARTS_DIR);
    for name in crate::dashboard_file::chart_names(raw_source) {
        if name.is_empty() || name.contains(['/', '\\']) || name == ".." {
            continue;
        }
        let child = charts_dir.join(format!("{name}.yaml"));
        if std::fs::symlink_metadata(&child).is_ok() {
            let canon = child.canonicalize().map_err(|e| {
                format!("{rel_display}: could not read {CHARTS_DIR}/{name}.yaml: {e}")
            })?;
            if !canon.starts_with(canon_dir) || !canon.is_file() {
                return Err(format!(
                    "{rel_display}: chart {CHARTS_DIR}/{name}.yaml resolves outside the Protocol folder"
                ));
            }
        }
    }
    Ok(())
}

/// The text of the chart or dashboard file at `rel_path` under `dir`, and that text with each
/// `chart:` entry replaced by the chart it names, once the file and those charts are known to sit
/// inside `canon_dir`.
///
/// # Errors
///
/// One line starting with `rel_str`: the file or a chart it names resolves outside the folder, or
/// the file could not be read as a YAML mapping.
fn read_chart_source(
    dir: &Path,
    canon_dir: &Path,
    rel_path: &Path,
    rel_str: &str,
) -> Result<(String, crate::dashboard_file::Resolved), String> {
    let unread = |e: std::io::Error| format!("{rel_str}: could not read chart file: {e}");
    let canon_file = dir.join(rel_path).canonicalize().map_err(unread)?;
    if !canon_file.starts_with(canon_dir) || !canon_file.is_file() {
        return Err(format!(
            "{rel_str}: chart path resolves outside the Protocol folder"
        ));
    }
    let raw = std::fs::read_to_string(&canon_file).map_err(unread)?;
    ensure_dashboard_charts_contained(dir, canon_dir, &raw, rel_str)?;
    let resolved = crate::dashboard_file::resolve(&raw, &dir.join(CHARTS_DIR))
        .map_err(|e| format!("{rel_str}: {e}"))?;
    Ok((raw, resolved))
}

/// The tables the chart or dashboard at `rel_str` (`charts/x.yaml` or `dashboards/x.yaml`) reads
/// from the Protocol's database at `db`, as [`protocol_tables`] lists them. Nothing is composed,
/// so a chart Brightfield cannot draw still answers.
///
/// arc's check of a dashboard looks at the dashboard's own marks and not at those of the charts it
/// names, so each named chart is checked as well. Only the missing tables and columns of tables the
/// dashboard as a whole reads from the database count there: the dashboard's own `data:` may define
/// a table a chart reads by name.
///
/// # Errors
///
/// One line per problem: the file could not be read, a mark reads a table or column the database
/// lacks, or the dashboard names a chart with no file. A table only a `data:` query names is
/// answered whether or not the database holds it.
pub(crate) fn chart_tables(
    dir: &Path,
    db: &Path,
    rel_str: &str,
) -> Result<Vec<String>, Vec<String>> {
    let rel_path = validate_report_chart_rel(rel_str).map_err(|e| vec![e])?;
    let canon_dir = dir
        .canonicalize()
        .map_err(|e| vec![format!("could not read {}: {e}", dir.display())])?;
    let (raw, resolved) =
        read_chart_source(dir, &canon_dir, &rel_path, rel_str).map_err(|e| vec![e])?;
    let tables = protocol_tables(&resolved.text);

    let _db_read = DbReadGuard::enter(dir);
    let mut problems = chart_problems(dir, db, &rel_path, rel_str, &resolved.text, |_| true);
    if rel_path.starts_with(DASHBOARDS_DIR) {
        let named: BTreeSet<String> = crate::dashboard_file::chart_names(&raw)
            .into_iter()
            .filter(|name| !resolved.missing.contains(name))
            .collect();
        for name in named {
            let chart = format!("{CHARTS_DIR}/{name}.yaml");
            problems.extend(chart_problems(
                dir,
                db,
                Path::new(&chart),
                &chart,
                &resolved.text,
                |finding| match finding {
                    ChartFinding::MissingTable { from } => {
                        brightfield_spec::ast::table_param(from).is_some() || tables.contains(from)
                    }
                    ChartFinding::MissingColumn { from, .. } => tables.contains(from),
                    _ => false,
                },
            ));
        }
    }
    if problems.is_empty() {
        Ok(tables)
    } else {
        Err(problems)
    }
}

/// arc's findings on the chart file at `rel_path` that `counts` keeps, one line each starting with
/// `rel_str`; or the one line saying why it could not be checked. The caller holds the
/// [`DbReadGuard`].
fn chart_problems(
    dir: &Path,
    db: &Path,
    rel_path: &Path,
    rel_str: &str,
    context_source: &str,
    counts: impl Fn(&ChartFinding) -> bool,
) -> Vec<String> {
    let findings = match arc::spec::check_chart(dir, rel_path) {
        Ok(findings) => findings,
        Err(e) => {
            return vec![format!(
                "{rel_str}: {}",
                check_problem(dir, db, &e.to_string()).message()
            )];
        }
    };
    let context_panel = serde_yaml::from_str::<Value>(context_source).ok();
    let needs_db_lookup = context_panel.as_ref().is_some_and(|panel| {
        let inline = inline_tables(panel);
        findings.iter().any(|finding| match finding {
            ChartFinding::MissingTable { from } => brightfield_spec::ast::table_param(from)
                .is_some_and(|param| {
                    param_table_values(panel, param)
                        .into_iter()
                        .any(|t| !inline.contains(t.as_str()) && t.matches('.').count() < 2)
                }),
            _ => false,
        })
    });
    let db_columns = if needs_db_lookup {
        match database_table_columns(db) {
            Ok(columns) => columns,
            Err(problem) => return vec![format!("{rel_str}: {}", problem.message())],
        }
    } else {
        BTreeMap::new()
    };
    let own_panel = std::fs::read_to_string(dir.join(rel_path))
        .ok()
        .and_then(|text| serde_yaml::from_str::<Value>(&text).ok());
    resolve_param_table_findings(
        findings,
        own_panel.as_ref().or(context_panel.as_ref()),
        context_panel.as_ref(),
        |table| find_table_columns(&db_columns, table),
    )
    .into_iter()
    .filter(|finding| counts(finding))
    .map(|finding| {
        format!(
            "{rel_str}: {}",
            PanelProblem::from_finding(&finding).message()
        )
    })
    .collect()
}

/// Load and compose the specific report chart, dashboard, or panel paths (`charts/*.yaml`,
/// `dashboards/*.yaml`, `panels/*.yaml`) referenced by a bound report.
///
/// # Errors
///
/// One line per problem: invalid/escaping chart path, unreadable YAML, `arc::spec::check_chart`
/// findings (in [`ReportChartSource::Database`] mode), missing table/column, or composition error.
pub fn load_report_charts(
    dir: &Path,
    chart_paths: &[String],
    source: ReportChartSource<'_>,
    viewport: Rect,
    mode: Mode,
    strip_title: bool,
) -> Result<Vec<ReportChartTile>, Vec<String>> {
    if chart_paths.is_empty() {
        return Ok(Vec::new());
    }
    let canon_dir = dir
        .canonicalize()
        .map_err(|e| vec![format!("could not read {}: {e}", dir.display())])?;

    struct PendingChart {
        rel_str: String,
        rel_path: PathBuf,
        source: String,
    }

    let mut pending = Vec::with_capacity(chart_paths.len());
    let mut wanted = BTreeSet::new();
    let mut problems = Vec::new();

    for rel_str in chart_paths {
        let rel_path = match validate_report_chart_rel(rel_str) {
            Ok(p) => p,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let resolved = match read_chart_source(dir, &canon_dir, &rel_path, rel_str) {
            Ok((_, resolved)) => resolved,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        if matches!(source, ReportChartSource::ParquetResults(_)) && !resolved.missing.is_empty() {
            for missing in &resolved.missing {
                problems.push(format!(
                    "{rel_str}: the dashboard names the chart {missing}, which has no file {CHARTS_DIR}/{missing}.yaml"
                ));
            }
            continue;
        }
        let resolved_text = resolved.text;
        let final_source = if strip_title {
            without_top_level_title(&resolved_text)
        } else {
            resolved_text
        };
        if let Ok(yaml) = serde_yaml::from_str::<Value>(&final_source) {
            wanted.extend(database_tables(&yaml));
        }
        pending.push(PendingChart {
            rel_str: rel_str.clone(),
            rel_path,
            source: final_source,
        });
    }
    if !problems.is_empty() {
        return Err(problems);
    }

    let tables = tempfile::Builder::new()
        .prefix("brightfield-report-tables-")
        .tempdir()
        .map_err(|e| {
            vec![format!(
                "Could not create a folder for the report's tables: {e}"
            )]
        })?;

    let (skipped, confined_compose) = match source {
        ReportChartSource::Database(db_path) => {
            let _db_read = DbReadGuard::enter(dir);
            for item in &pending {
                problems.extend(chart_problems(
                    dir,
                    db_path,
                    &item.rel_path,
                    &item.rel_str,
                    &item.source,
                    |_| true,
                ));
            }
            if !problems.is_empty() {
                return Err(problems);
            }
            let skipped = snapshot_tables(db_path, &wanted, tables.path(), false)
                .map_err(|p| vec![p.message()])?;
            (skipped, false)
        }
        ReportChartSource::ParquetResults(results_dir) => {
            let canon_results = results_dir
                .canonicalize()
                .map_err(|e| vec![format!("could not read {}: {e}", results_dir.display())])?;
            if !canon_results.starts_with(&canon_dir) || !canon_results.is_dir() {
                return Err(vec![format!(
                    "{}: results directory resolves outside the Protocol folder",
                    results_dir.display()
                )]);
            }
            let skipped = copy_shipped_results(
                dir,
                &canon_results,
                &wanted,
                tables.path(),
                &ReloadCancel::default(),
            )
            .map_err(|p| vec![p.message()])?;
            (skipped, true)
        }
    };

    let pictures = PictureStore::new(Some(dir), confined_compose);
    let mut composed_tiles = Vec::with_capacity(pending.len());
    for item in pending {
        match compose_tile(
            &item.source,
            dir,
            tables.path(),
            &skipped,
            viewport,
            mode,
            &pictures,
        ) {
            Ok((composed, _notes)) => composed_tiles.push(ReportChartTile {
                path: item.rel_str,
                composed,
            }),
            Err(problem) => problems.push(format!("{}: {}", item.rel_str, problem.message())),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(composed_tiles)
}

/// The database the manifest's `db:` names, when it is a file inside the Protocol's own folder
/// once links are followed: the results a Protocol carries. `None` for a manifest with no `db:`,
/// which keeps its database in arc's own folder, and for one that names a place outside.
#[must_use]
pub fn shipped_database(dir: &Path, manifest: &arc::spec::Manifest) -> Option<PathBuf> {
    let named = manifest.db.as_ref()?;
    let root = dir.canonicalize().ok()?;
    let db = root.join(named).canonicalize().ok()?;
    (db.starts_with(&root) && db.is_file()).then_some(db)
}

/// The `.results/` folder inside `dir` once links are followed, when it sits inside `dir` and
/// holds at least one regular `.parquet` file inside `dir`.
fn shipped_results_dir(dir: &Path) -> Option<PathBuf> {
    let root = dir.canonicalize().ok()?;
    let results = root
        .join(crate::share_protocol::RESULTS_DIR)
        .canonicalize()
        .ok()?;
    if !results.starts_with(&root) || !results.is_dir() {
        return None;
    }
    let has_parquet = std::fs::read_dir(&results).ok()?.flatten().any(|entry| {
        let path = entry.path();
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("parquet"))
            && path
                .canonicalize()
                .is_ok_and(|canon| canon.starts_with(&root) && canon.is_file())
    });
    has_parquet.then_some(results)
}

/// Copy each wanted table's shipped Parquet file from `results_dir` into `out`, verifying that
/// each read stays inside `dir` once links are followed
/// (`load_shipped_refuses_symlinks_escaping_the_protocol_folder`).
fn copy_shipped_results(
    dir: &Path,
    results_dir: &Path,
    wanted: &BTreeSet<String>,
    out: &Path,
    cancel: &ReloadCancel,
) -> Result<BTreeMap<String, String>, OpenProblem> {
    let root = dir.canonicalize().map_err(|e| {
        OpenProblem::Arc(format!(
            "Could not read the Protocol's folder {}: {e}",
            dir.display()
        ))
    })?;
    let mut skipped = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for name in wanted {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let lowered = name.to_lowercase();
        if !seen.insert(lowered.clone()) {
            continue;
        }
        let file_name = parquet_name(&lowered);
        let src = results_dir.join(&file_name);
        if std::fs::symlink_metadata(&src).is_err() {
            continue;
        }
        let Ok(canon) = src.canonicalize() else {
            skipped.insert(
                lowered,
                "its shipped results file could not be read".to_string(),
            );
            continue;
        };
        if !canon.starts_with(&root) || !canon.is_file() {
            skipped.insert(
                lowered,
                "reading outside the Protocol's folder is disabled by configuration".to_string(),
            );
            continue;
        }
        if let Err(e) = std::fs::copy(&canon, out.join(&file_name)) {
            skipped.insert(lowered, format!("copying its shipped results: {e}"));
        }
    }
    Ok(skipped)
}

/// `panel` with a `T: { file: <tables_dir>/t.parquet }` entry added to its
/// top-level `data:` for each table `T` it reads from the database, so the
/// existing Parquet source loads the snapshot [`load`] wrote. The file is
/// named for the table's name in lower case, the one copy [`load`] makes
/// however many spellings the panels use: DuckDB matches names without regard
/// to case, as arc's check does. Entries the panel defines itself are left as
/// they are. Nothing is written to disk.
///
/// # Errors
///
/// The panel is not YAML, or is not a mapping.
pub fn with_protocol_tables(panel: &str, tables_dir: &Path) -> Result<String, String> {
    let mut doc: Value = serde_yaml::from_str(panel)
        .map_err(|e| format!("The chart's file is not valid YAML: {e}"))?;
    // A name a query reads is only a guess at a table: one the snapshot holds
    // no copy of is left to the query, rather than pointed at a missing file.
    let mut reads = marked_tables(&doc);
    reads.extend(queried_tables(&doc).into_iter().filter(|table| {
        tables_dir
            .join(parquet_name(&table.to_lowercase()))
            .is_file()
    }));
    let Some(top) = doc.as_mapping_mut() else {
        return Err("The chart's file is not a YAML mapping.".to_string());
    };
    if !reads.is_empty() {
        let data = top
            .entry(Value::from("data"))
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        // A `data:` that is not a mapping defines no table (arc's check reads
        // it the same way), so it is replaced rather than added to.
        if !data.is_mapping() {
            *data = Value::Mapping(Mapping::new());
        }
        let data = data.as_mapping_mut().expect("made a mapping above");
        // First, since the entries are made in order and a query among the
        // panel's own may read one of these tables by name.
        let mut first = Mapping::new();
        for table in reads {
            let file = tables_dir.join(parquet_name(&table.to_lowercase()));
            let mut source = Mapping::new();
            source.insert(
                Value::from("file"),
                Value::from(file.to_string_lossy().into_owned()),
            );
            first.insert(Value::from(table), Value::Mapping(source));
        }
        first.extend(std::mem::take(data));
        *data = first;
    }
    serde_yaml::to_string(&doc)
        .map_err(|e| format!("The chart's file could not be written back: {e}"))
}

/// The tables [`with_protocol_tables`] adds an entry for in `panel`: those its
/// marks read that its own top-level `data:` does not define, as written.
/// None when the panel is not YAML.
#[must_use]
pub fn protocol_tables(panel: &str) -> Vec<String> {
    serde_yaml::from_str::<Value>(panel)
        .map(|doc| database_tables(&doc).into_iter().collect())
        .unwrap_or_default()
}

/// `text` with the `data:` entries [`with_protocol_tables`] added for the
/// tables named in `injected` taken out again, so a panel opened against the
/// snapshot is saved as the panel it was.
///
/// An entry is taken out when it is one [`with_protocol_tables`] writes, or
/// one a draft is given its node's rows by
/// ([`with_node_rows`](crate::draft::with_node_rows)): a table named in
/// `injected` whose source is a mapping holding a `file:` naming a `.parquet`
/// file or an absolute path as its one key. A `data:` left empty by that is
/// taken out too, since the panel read those tables from the database and
/// declared no `data:` of its own. A text holding no such entry is handed back
/// byte for byte; one that does is written back through YAML, as
/// [`with_protocol_tables`] wrote it.
#[must_use]
pub fn strip_protocol_tables(text: &str, injected: &[String]) -> String {
    let Ok(mut doc) = serde_yaml::from_str::<Value>(text) else {
        return text.to_string();
    };
    let Some(top) = doc.as_mapping_mut() else {
        return text.to_string();
    };
    let Some(data) = top.get_mut("data").and_then(Value::as_mapping_mut) else {
        return text.to_string();
    };
    let ours = |source: &Value| {
        source.as_mapping().is_some_and(|m| {
            m.len() == 1
                && m.get("file")
                    .and_then(Value::as_str)
                    .is_some_and(|f| f.ends_with(".parquet") || Path::new(f).is_absolute())
        })
    };
    let before = data.len();
    data.retain(|name, source| {
        !(name
            .as_str()
            .is_some_and(|n| injected.iter().any(|i| i == n))
            && ours(source))
    });
    if data.len() == before {
        return text.to_string();
    }
    if data.is_empty() {
        top.remove("data");
    }
    serde_yaml::to_string(&doc).unwrap_or_else(|_| text.to_string())
}

/// Remove automatic countries backdrop `geo` layers (`from: countries`, literal
/// or absent `fill`) from `text`, so a saved chart never names a `countries`
/// table the Protocol does not hold. Returns `text` unchanged when no backdrop
/// layer is present or when `text` is not YAML.
#[must_use]
pub fn strip_countries_backdrop_layers(text: &str) -> String {
    fn is_yaml_countries_backdrop(item: &Value) -> bool {
        let Some(map) = item.as_mapping() else {
            return false;
        };
        if map.get("mark").and_then(Value::as_str) != Some("geo") {
            return false;
        }
        let reads_countries = map
            .get("data")
            .and_then(Value::as_mapping)
            .and_then(|d| d.get("from"))
            .and_then(Value::as_str)
            == Some(crate::boundaries::COUNTRIES);
        if !reads_countries {
            return false;
        }
        match map.get("fill") {
            None => true,
            Some(Value::String(fill)) => brightfield_spec::vocab::is_colour_literal(fill),
            Some(_) => false,
        }
    }

    fn strip_in_value(value: &mut Value) -> bool {
        let Some(map) = value.as_mapping_mut() else {
            return false;
        };
        let mut removed = false;
        if let Some(plot) = map.get_mut("plot").and_then(Value::as_sequence_mut) {
            let before = plot.len();
            plot.retain(|item| !is_yaml_countries_backdrop(item));
            if plot.len() != before {
                removed = true;
            }
        }
        for key in ["hconcat", "vconcat"] {
            if let Some(items) = map.get_mut(key).and_then(Value::as_sequence_mut) {
                for item in items {
                    if strip_in_value(item) {
                        removed = true;
                    }
                }
            }
        }
        removed
    }

    let Ok(mut doc) = serde_yaml::from_str::<Value>(text) else {
        return text.to_string();
    };
    if !strip_in_value(&mut doc) {
        return text.to_string();
    }
    serde_yaml::to_string(&doc).unwrap_or_else(|_| text.to_string())
}

/// The height a tile gives each line of its notes above the chart (that its
/// colours repeat, that a mark sets an option nothing draws): two rows of the
/// interface text, so a note that wraps in a narrow tile still fits its line.
pub const NOTE_HEIGHT: f64 = 36.0;

/// The most lines of notes a tile shows above its chart. A panel with more
/// shows the first `MAX_NOTE_LINES - 1` and a line saying how many more there
/// are; the tile's tooltip and a headless export's stderr carry every one.
pub const MAX_NOTE_LINES: usize = 3;

/// The least height a tile keeps for its chart under the notes. A tile shorter
/// than that and one note line shows no band, and its notes are in its
/// tooltip only.
pub const MIN_CHART_HEIGHT: f64 = 120.0;

/// The notes a tile shows above its chart and the band they take, for a tile
/// whose body is `height` tall. Read once, when the tile is composed, and kept
/// on the tile ([`PanelTile::notes`]), so the chart is composed into exactly
/// the room the drawn band leaves it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteBand {
    /// The lines drawn, one [`NOTE_HEIGHT`] each: notes, and, when some did
    /// not fit, a last line saying how many more there are.
    pub lines: Vec<String>,
    /// Whether some notes are not among [`Self::lines`].
    pub cut: bool,
}

impl NoteBand {
    /// The band for `composed`'s notes in a tile body `height` tall.
    #[must_use]
    pub fn of(composed: &Composed, height: f64) -> Self {
        let notes = composed.diagnostics.notes();
        let room = ((height - MIN_CHART_HEIGHT) / NOTE_HEIGHT).floor().max(0.0) as usize;
        let max = room.min(MAX_NOTE_LINES);
        if notes.len() <= max {
            return Self {
                lines: notes.iter().map(|n| (*n).to_string()).collect(),
                cut: false,
            };
        }
        if max == 0 {
            return Self {
                lines: Vec::new(),
                cut: !notes.is_empty(),
            };
        }
        let shown = max - 1;
        let more = notes.len() - shown;
        let mut lines: Vec<String> = notes[..shown].iter().map(|n| (*n).to_string()).collect();
        lines.push(format!(
            "…and {more} more notes about this chart: hover to read all"
        ));
        Self { lines, cut: true }
    }

    /// The height the band takes above the chart.
    #[must_use]
    pub fn height(&self) -> f64 {
        NOTE_HEIGHT * self.lines.len() as f64
    }
}

/// A tile's composition as its outcome and its note band.
fn split(
    composed: Result<(Composed, NoteBand), PanelProblem>,
) -> (Result<Composed, Vec<PanelProblem>>, NoteBand) {
    match composed {
        Ok((composed, notes)) => (Ok(composed), notes),
        Err(problem) => (Err(vec![problem]), NoteBand::default()),
    }
}

/// Compose one panel that arc's check found nothing wrong with, with the note
/// band the tile draws above it. A panel with notes is composed again into
/// what is left under the band, so the notes cover none of the chart.
fn compose_tile(
    source: &str,
    dir: &Path,
    tables_dir: &Path,
    skipped: &BTreeMap<String, String>,
    viewport: Rect,
    mode: Mode,
    pictures: &PictureStore,
) -> Result<(Composed, NoteBand), PanelProblem> {
    if let Some(problem) = unreadable_table(source, skipped) {
        return Err(problem);
    }
    // Spelled as the system spells it, so the folder DuckDB is confined to and the files the
    // panel is given are one path.
    let tables_dir = &tables_dir
        .canonicalize()
        .unwrap_or_else(|_| tables_dir.to_path_buf());
    let text = with_protocol_tables(source, tables_dir).map_err(PanelProblem::Failed)?;
    let allowed = pictures.is_confined().then(|| tables_dir.clone());
    let compose = |viewport: Rect| {
        crate::pipeline::compose_panel(
            &text,
            Some(dir),
            viewport,
            mode,
            allowed.as_ref().map(std::slice::from_ref),
            pictures,
        )
    };
    let parsed = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
        .map_err(|e| PanelProblem::Failed(unread_chart(&e)))?;
    let mut blocking: Vec<String> = Vec::new();
    for entry in brightfield_conformance::preflight(&parsed.spec).blocking() {
        let name = entry.identity.wire_name().to_string();
        if !blocking.contains(&name) {
            blocking.push(name);
        }
    }
    if !blocking.is_empty() {
        return Err(PanelProblem::Unsupported(blocking));
    }
    let composed = compose(viewport).map_err(PanelProblem::Failed)?;
    let notes = NoteBand::of(&composed, viewport.height);
    let band = notes.height();
    if band > 0.0 {
        let below_notes = Rect {
            height: viewport.height - band,
            ..viewport
        };
        let composed = compose(below_notes).map_err(PanelProblem::Failed)?;
        return Ok((composed, notes));
    }
    Ok((composed, notes))
}

/// Whether arc's `finding` is a column it read off a colour written as a CSS variable, such as
/// `var(--plot-background)`, which the countries behind a map are stroked in. Observable Plot, and
/// Brightfield's renderer, take such a value as a colour; arc's check knows hex, functional and
/// named colours only, and reads it as a column the table lacks
/// (`a_colour_written_as_a_css_variable_is_not_a_missing_column`).
fn is_css_variable_colour(finding: &ChartFinding) -> bool {
    match finding {
        ChartFinding::MissingColumn { column, .. } => {
            let value = column.trim();
            value.starts_with("var(--") && value.ends_with(')')
        }
        _ => false,
    }
}

/// The problem of the first table `source` reads from the database that the snapshot could not
/// copy, by `skipped`, which [`snapshot_tables`] answers.
fn unreadable_table(source: &str, skipped: &BTreeMap<String, String>) -> Option<PanelProblem> {
    protocol_tables(source).into_iter().find_map(|from| {
        let reason = skipped.get(&from.to_lowercase())?.clone();
        Some(PanelProblem::UnreadableTable { from, reason })
    })
}

/// Every `panels/*.yaml` file of the Protocol in `dir`, sorted: the files arc's
/// panel check reads, with the same test.
pub(crate) fn panel_paths(dir: &Path) -> Vec<PathBuf> {
    yaml_paths(dir, PANELS_DIR)
}

/// Every `<folder>/*.yaml` file of the Protocol in `dir`, sorted.
pub(crate) fn yaml_paths(dir: &Path, folder: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "yaml"))
        .collect();
    paths.sort();
    paths
}

/// The tables `panel`'s marks read that its own top-level `data:` does not
/// define, as written, and the tables a query among its `data:` entries reads
/// by name that it does not define either ([`queried_tables`]): a dashboard
/// whose marks read a query over a table, as one with a derived column does,
/// reads that table. A `catalog.schema.table` name is left out, as arc's check
/// leaves it.
fn database_tables(panel: &Value) -> BTreeSet<String> {
    let mut tables = marked_tables(panel);
    tables.extend(queried_tables(panel));
    tables
}

/// The names of `panel`'s top-level `data:` entries.
fn inline_tables(panel: &Value) -> BTreeSet<&str> {
    panel
        .get("data")
        .and_then(Value::as_mapping)
        .map(|m| m.keys().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The Mosaic mark channel keys whose bare-string values name columns,
/// matching `arc::spec::check_charts`.
const MARK_CHANNEL_KEYS: [&str; 28] = [
    "fill",
    "fillOpacity",
    "fontSize",
    "fx",
    "fy",
    "geometry",
    "height",
    "href",
    "length",
    "opacity",
    "path",
    "r",
    "rotate",
    "src",
    "stroke",
    "strokeOpacity",
    "strokeWidth",
    "text",
    "title",
    "weight",
    "width",
    "x",
    "x1",
    "x2",
    "y",
    "y1",
    "y2",
    "z",
];

/// Channel keys where a bare string may be a CSS colour literal rather than a
/// column name.
const COLOUR_CHANNEL_KEYS: [&str; 2] = ["fill", "stroke"];

/// Bare-string column references on `mark`, excluding `$param` refs and CSS
/// colour literals on `fill`/`stroke`.
fn mark_channel_columns(mark: &Value) -> Vec<String> {
    MARK_CHANNEL_KEYS
        .iter()
        .filter_map(|key| {
            let value = mark.get(*key)?.as_str()?;
            let literal = value.starts_with('$')
                || (COLOUR_CHANNEL_KEYS.contains(key)
                    && brightfield_spec::vocab::is_colour_literal(value));
            (!literal).then(|| value.to_string())
        })
        .collect()
}

/// Filter `arc::spec::check_charts` / `check_chart` findings for CSS variable
/// colours and marks whose `from:` names a parameter (`data: { from: $param }`).
///
/// `arc`'s chart check reads `$param` as a literal table name and reports it
/// missing. When `context_panel` declares an initial table for `param` in
/// `params:`, replace the `$param` finding with `MissingTable` for resolved
/// non-inline database tables absent from the database, and `MissingColumn` for
/// bare-string channel columns of `own_panel`'s marks reading `from` that a
/// resolved database table lacks. When `params:` declares no starting table for
/// `param`, keep the `$param` finding as written.
fn resolve_param_table_findings<'a>(
    findings: Vec<ChartFinding>,
    own_panel: Option<&Value>,
    context_panel: Option<&Value>,
    table_columns: impl Fn(&str) -> Option<&'a BTreeSet<String>>,
) -> Vec<ChartFinding> {
    let inline = context_panel.map(inline_tables).unwrap_or_default();
    let mut own_marks = Vec::new();
    if let Some(panel) = own_panel {
        collect_marks(panel, &mut own_marks);
    }
    let mut out = Vec::with_capacity(findings.len());
    for finding in findings {
        if is_css_variable_colour(&finding) {
            continue;
        }
        if let (Some(context), ChartFinding::MissingTable { from }) = (context_panel, &finding) {
            if let Some(param) = brightfield_spec::ast::table_param(from) {
                let candidates = param_table_values(context, param);
                if !candidates.is_empty() {
                    let channels: Vec<String> = own_marks
                        .iter()
                        .filter(|mark| {
                            mark.get("data")
                                .and_then(|d| d.get("from"))
                                .and_then(Value::as_str)
                                == Some(from.as_str())
                        })
                        .flat_map(|mark| mark_channel_columns(mark))
                        .collect();
                    for table in candidates {
                        if inline.contains(table.as_str()) || table.matches('.').count() >= 2 {
                            continue;
                        }
                        match table_columns(&table) {
                            None => {
                                let replacement = ChartFinding::MissingTable { from: table };
                                if !out.contains(&replacement) {
                                    out.push(replacement);
                                }
                            }
                            Some(columns) => {
                                for column in &channels {
                                    if !columns.contains(&column.to_lowercase()) {
                                        let replacement = ChartFinding::MissingColumn {
                                            from: table.clone(),
                                            column: column.clone(),
                                        };
                                        if !out.contains(&replacement) {
                                            out.push(replacement);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
            }
        }
        if !out.contains(&finding) {
            out.push(finding);
        }
    }
    out
}

/// The parameter name an input widget's `as:` targets (`$name`,
/// `{ param: name }`, or `{ selection: name }`).
fn input_target_param(input: &Value) -> Option<&str> {
    match input.get("as")? {
        Value::String(s) => brightfield_spec::ast::table_param(s),
        Value::Mapping(m) if m.len() == 1 => m
            .get("param")
            .or_else(|| m.get("selection"))
            .and_then(Value::as_str),
        _ => None,
    }
}

/// Input widgets in `node` that write a plain value (no `select:`): at the root
/// or inside `hconcat`, `vconcat`, or `plot`.
fn collect_inputs<'a>(node: &'a Value, into: &mut Vec<&'a Value>) {
    if node.get("input").is_some() && node.get("select").is_none() {
        into.push(node);
    }
    for key in ["hconcat", "vconcat", "plot"] {
        for child in node
            .get(key)
            .and_then(Value::as_sequence)
            .into_iter()
            .flatten()
        {
            collect_inputs(child, into);
        }
    }
}

/// The initial table name `params:` declares for `param`, when it is a plain
/// non-empty string (not a `$param` ref).
fn declared_param_table(panel: &Value, param: &str) -> Option<String> {
    let name = panel
        .get("params")
        .and_then(Value::as_mapping)?
        .get(param)?
        .as_str()?;
    (!name.is_empty() && brightfield_spec::ast::table_param(name).is_none())
        .then(|| name.to_string())
}

/// Inline row array of a `data:` entry, matching `brightfield-spec`'s
/// `walk_data_source`: either a bare YAML sequence or a mapping carrying
/// `data: [...]` with no `file`/`query` and `type:` absent or `"json"`.
fn inline_data_rows(entry: &Value) -> Option<&Vec<Value>> {
    if let Some(rows) = entry.as_sequence() {
        return Some(rows);
    }
    let map = entry.as_mapping()?;
    if map.contains_key("file") || map.contains_key("query") {
        return None;
    }
    let type_ok = match map.get("type") {
        None => true,
        Some(value) => value.as_str() == Some("json"),
    };
    type_ok
        .then(|| map.get("data").and_then(Value::as_sequence))
        .flatten()
}

/// Distinct plain table names from an inline `data:` table backing a derived
/// menu (`from:` + `column:`), ordered and capped at
/// [`brightfield_model::menu_resolve::MENU_OPTIONS_CAP`].
fn derived_inline_menu_tables(panel: &Value, source: &str, column: &str) -> Vec<String> {
    let Some(entry) = panel
        .get("data")
        .and_then(Value::as_mapping)
        .and_then(|data| data.get(source))
    else {
        return Vec::new();
    };
    let Some(rows) = inline_data_rows(entry) else {
        return Vec::new();
    };
    let distinct: BTreeSet<String> = rows
        .iter()
        .filter_map(|row| row.as_mapping()?.get(column)?.as_str())
        .filter(|name| !name.is_empty() && brightfield_spec::ast::table_param(name).is_none())
        .map(str::to_string)
        .collect();
    distinct
        .into_iter()
        .take(brightfield_model::menu_resolve::MENU_OPTIONS_CAP)
        .collect()
}

/// The plain table names `param` resolves to in `panel`: the starting table
/// declared under `params:`, plus string tables an input widget targeting
/// `$param` can switch to (from literal `options:`, `value:`, or an inline
/// derived menu's `from:` + `column:`). Empty when `params:` declares no
/// starting table for `param`.
fn param_table_values(panel: &Value, param: &str) -> BTreeSet<String> {
    let Some(initial) = declared_param_table(panel, param) else {
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    out.insert(initial);
    let mut push_name = |name: &str| {
        if !name.is_empty() && brightfield_spec::ast::table_param(name).is_none() {
            out.insert(name.to_string());
        }
    };
    let mut inputs = Vec::new();
    collect_inputs(panel, &mut inputs);
    for input in inputs {
        if input_target_param(input) != Some(param) {
            continue;
        }
        if let Some(value) = input.get("value").and_then(Value::as_str) {
            push_name(value);
        }
        let literal_options = input
            .get("options")
            .and_then(Value::as_sequence)
            .filter(|items| !items.is_empty());
        if let Some(options) = literal_options {
            for option in options {
                let value = option
                    .as_str()
                    .or_else(|| option.as_mapping()?.get("value")?.as_str());
                if let Some(name) = value {
                    push_name(name);
                }
            }
        } else if input.get("input").and_then(Value::as_str) == Some("menu") {
            if let (Some(source), Some(column)) = (
                input.get("from").and_then(Value::as_str),
                input.get("column").and_then(Value::as_str),
            ) {
                for name in derived_inline_menu_tables(panel, source, column) {
                    push_name(&name);
                }
            }
        }
    }
    out
}

/// The tables `panel`'s marks read that its own `data:` does not define.
///
/// A mark written `data: { from: $param }` resolves to the starting table
/// `params:` declares for `param` and the tables an input widget targeting
/// `$param` can switch to, omitting `$param` itself so no `$param` entry is
/// added to `data:`.
fn marked_tables(panel: &Value) -> BTreeSet<String> {
    let inline = inline_tables(panel);
    let mut marks = Vec::new();
    collect_marks(panel, &mut marks);
    let mut tables = BTreeSet::new();
    for from in marks
        .into_iter()
        .filter_map(|mark| mark.get("data")?.get("from")?.as_str())
    {
        if let Some(param) = brightfield_spec::ast::table_param(from) {
            for name in param_table_values(panel, param) {
                if !inline.contains(name.as_str()) && name.matches('.').count() < 2 {
                    tables.insert(name);
                }
            }
        } else if !inline.contains(from) && from.matches('.').count() < 2 {
            tables.insert(from.to_string());
        }
    }
    tables
}

/// The tables a query among `panel`'s `data:` entries reads by name
/// ([`query_tables`]) that its own `data:` does not define.
fn queried_tables(panel: &Value) -> BTreeSet<String> {
    let inline = inline_tables(panel);
    panel
        .get("data")
        .and_then(Value::as_mapping)
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(Value::as_str)
        .flat_map(query_tables)
        .filter(|name| !inline.contains(name.as_str()) && name.matches('.').count() < 2)
        .collect()
}

/// One token of a query, as [`query_tables`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A bare word, which may be dotted: a keyword or a name.
    Word(String),
    /// A double-quoted identifier, unquoted.
    Quoted(String),
    Open,
    Close,
    Comma,
    Other,
}

impl Token {
    /// The token's name, when it is one: a bare word or a quoted identifier.
    fn name(&self) -> Option<&str> {
        match self {
            Self::Word(w) | Self::Quoted(w) => Some(w),
            _ => None,
        }
    }

    fn is_keyword(&self, keyword: &str) -> bool {
        matches!(self, Self::Word(w) if w.eq_ignore_ascii_case(keyword))
    }
}

/// `sql` as tokens, with its string literals and comments left out, so a
/// `from` inside either names nothing.
fn tokens(sql: &str) -> Vec<Token> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c.is_whitespace() {
            at += 1;
        } else if c == '-' && chars.get(at + 1) == Some(&'-') {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
        } else if c == '/' && chars.get(at + 1) == Some(&'*') {
            at += 2;
            while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/')) {
                at += 1;
            }
            at += 2;
        } else if c == '\'' || c == '"' {
            let mut text = String::new();
            at += 1;
            while at < chars.len() {
                if chars[at] == c {
                    if chars.get(at + 1) == Some(&c) {
                        text.push(c);
                        at += 2;
                        continue;
                    }
                    break;
                }
                text.push(chars[at]);
                at += 1;
            }
            at += 1;
            if c == '"' {
                out.push(Token::Quoted(text));
            } else {
                out.push(Token::Other);
            }
        } else if c.is_alphanumeric() || c == '_' {
            let start = at;
            while at < chars.len()
                && (chars[at].is_alphanumeric() || chars[at] == '_' || chars[at] == '.')
            {
                at += 1;
            }
            out.push(Token::Word(chars[start..at].iter().collect()));
        } else {
            out.push(match c {
                '(' => Token::Open,
                ')' => Token::Close,
                ',' => Token::Comma,
                _ => Token::Other,
            });
            at += 1;
        }
    }
    out
}

/// Words that may stand before a parenthesis that opens a subquery or a list
/// rather than a function call's arguments.
const NOT_CALLS: [&str; 12] = [
    "from", "join", "in", "as", "exists", "select", "where", "on", "and", "or", "not", "union",
];

/// The names a SQL query reads after `FROM` or `JOIN`: a quoted identifier
/// unquoted, or a bare one, which may be dotted.
///
/// String literals and comments are left out first. A `FROM` inside a
/// function call's parentheses (`EXTRACT(year FROM d)`, `TRIM(… FROM s)`) or
/// after `DISTINCT` (`a IS DISTINCT FROM b`) names no table, nor does a
/// function call or a subquery standing after it. A name the query defines
/// itself with `WITH … AS` is its own, and is left out.
pub(crate) fn query_tables(sql: &str) -> Vec<String> {
    let tokens = tokens(sql);
    // Whether each parenthesis open around a token is a function call's.
    let mut calls: Vec<bool> = Vec::new();
    let mut defined: Vec<String> = Vec::new();
    let mut names = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        let before = at.checked_sub(1).and_then(|b| tokens.get(b));
        match token {
            Token::Open => {
                // A parenthesis that opens a query is a subquery, whatever
                // word stands before it (`UNION ALL (`, `= ANY (`, `THEN (`).
                let query = tokens.get(at + 1).is_some_and(|next| {
                    ["select", "with", "from", "values"]
                        .iter()
                        .any(|k| next.is_keyword(k))
                });
                let call = !query
                    && matches!(before, Some(Token::Word(w))
                        if !NOT_CALLS.iter().any(|k| w.eq_ignore_ascii_case(k)));
                calls.push(call);
                continue;
            }
            Token::Close => {
                calls.pop();
                continue;
            }
            _ => {}
        }
        // A name the query defines: `WITH name AS (` or `, name AS (`.
        if token.is_keyword("as")
            && matches!(tokens.get(at + 1), Some(Token::Open))
            && at >= 2
            && (tokens[at - 2].is_keyword("with")
                || tokens[at - 2].is_keyword("recursive")
                || tokens[at - 2] == Token::Comma)
        {
            if let Some(name) = before.and_then(Token::name) {
                defined.push(name.to_string());
            }
        }
        if !(token.is_keyword("from") || token.is_keyword("join")) {
            continue;
        }
        if calls.last() == Some(&true) || before.is_some_and(|b| b.is_keyword("distinct")) {
            continue;
        }
        let Some(name) = tokens.get(at + 1).and_then(Token::name) else {
            continue;
        };
        if matches!(tokens.get(at + 2), Some(Token::Open)) {
            continue;
        }
        names.push(name.to_string());
    }
    names.retain(|name| !defined.iter().any(|d| d.eq_ignore_ascii_case(name)));
    names
}

/// The marks under `plot`, and under the `plot` of each `hconcat`/`vconcat`
/// child: where arc's check looks.
fn collect_marks<'a>(node: &'a Value, into: &mut Vec<&'a Value>) {
    if let Some(list) = node.get("plot").and_then(Value::as_sequence) {
        into.extend(list);
    }
    for key in ["hconcat", "vconcat"] {
        for child in node
            .get(key)
            .and_then(Value::as_sequence)
            .into_iter()
            .flatten()
        {
            collect_marks(child, into);
        }
    }
}

/// The Parquet file name the table `table` is written to: the name itself when
/// it is a plain identifier, and every other byte as `%XX`, so no name reaches
/// outside the snapshot folder. Callers pass the name in lower case, so two
/// names differing only in case, which are one table to DuckDB, are one file,
/// and a case-insensitive file system cannot fold two copies together.
pub(crate) fn parquet_name(table: &str) -> String {
    let mut name = String::with_capacity(table.len() + 8);
    for byte in table.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("%{byte:02X}"));
        }
    }
    name.push_str(".parquet");
    name
}

/// `text` as a SQL string literal.
pub(crate) fn sql_string(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Whether a table snapshot keeps columns verbatim or omits Brightfield's
/// internal staging lineage columns (`__source_file`, `__source_part`,
/// `__source_row`) on non-quarantine, non-raw tables.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SnapshotColumns<'a> {
    /// Keep columns verbatim (agent panels, saved charts naming lineage, and share verification).
    All,
    /// Exclude internal staging lineage columns from tables outside
    /// `raw_tables` and `*__failed` quarantine tables whenever at least one
    /// other column remains (grid, charts, export).
    ExcludeLineage(&'a BTreeSet<String>),
}

/// The raw load tables of the Protocol in `dir`, in lower case: `raw_<name>`
/// for every source in `.sources.json`, plus any `raw_<suffix>` table declared
/// in `produces:` by a `load_<suffix>` step in `arcform.yaml`.
///
/// Matching against the Protocol's declared load steps rather than a bare
/// `raw_` name prefix keeps a source file named `raw_orders.csv` (whose silver
/// table is `raw_orders` and whose raw load table is `raw_raw_orders`) from
/// leaking internal staging columns.
#[must_use]
pub(crate) fn raw_load_tables(dir: &Path) -> BTreeSet<String> {
    let mut raw = BTreeSet::new();
    if let Ok(sources) = crate::own_files::read_sources(dir) {
        for table in sources.tables {
            raw.insert(format!("raw_{}", table.name).to_ascii_lowercase());
        }
    }
    if let Ok(manifest) = arc::spec::Manifest::load(dir) {
        for step in manifest.leaves() {
            let lower_step = step.name.to_ascii_lowercase();
            if let Some(suffix) = lower_step.strip_prefix("load_") {
                if suffix.is_empty() {
                    continue;
                }
                let expected = format!("raw_{suffix}");
                for produced in &step.produces {
                    if produced.to_ascii_lowercase() == expected {
                        raw.insert(expected.clone());
                    }
                }
            }
        }
    }
    raw
}

/// Whether `table` is a declared raw load table or a failed-rows quarantine
/// table (`*__failed`) whose internal lineage columns (`__source_file`,
/// `__source_part`, `__source_row`) are part of the table's own contract.
#[must_use]
pub(crate) fn keeps_lineage(table: &str, raw_tables: &BTreeSet<String>) -> bool {
    let bare = table.rsplit('.').next().unwrap_or(table);
    let lower = bare.to_ascii_lowercase();
    lower.ends_with("__failed") || raw_tables.contains(&lower)
}

/// Whether `column` is one of Brightfield's internal staging lineage columns
/// (`__source_file`, `__source_part`, `__source_row`), matched without regard
/// to ASCII case as DuckDB resolves column names.
#[must_use]
pub(crate) fn is_lineage_column(column: &str) -> bool {
    brightfield_ossie::LINEAGE
        .iter()
        .any(|lineage| column.eq_ignore_ascii_case(lineage))
}

/// A `SELECT` query over `qualified` (an already-quoted table reference such as
/// `"__protocol"."main"."orders_filtered_by_status"`) that omits Brightfield's
/// internal lineage columns (`__source_file`, `__source_part`, `__source_row`)
/// when `table` is neither in `raw_tables` nor a `*__failed` quarantine table
/// and at least one other column remains.
///
/// Falls back to `SELECT * FROM <qualified>` if the table cannot be described
/// (such as a broken view), if it carries no lineage columns, or if only
/// lineage columns are present, so DuckDB reports any real error on copy rather
/// than failing with an empty projection or missing `EXCLUDE` target
/// (`derived_step_snapshots_omit_internal_lineage_while_quarantine_and_raw_keep_them`).
pub(crate) fn select_without_lineage(
    conn: &duckdb::Connection,
    qualified: &str,
    table: &str,
    raw_tables: &BTreeSet<String>,
) -> String {
    let all = format!("SELECT * FROM {qualified}");
    if keeps_lineage(table, raw_tables) {
        return all;
    }
    let Ok(mut stmt) = conn.prepare(&format!("DESCRIBE SELECT * FROM {qualified}")) else {
        return all;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return all;
    };
    let Ok(columns) = rows.collect::<Result<Vec<_>, _>>() else {
        return all;
    };
    let exclude: Vec<String> = columns
        .iter()
        .filter(|name| is_lineage_column(name))
        .map(|name| quote(name))
        .collect();
    if exclude.is_empty() || exclude.len() >= columns.len() {
        return all;
    }
    format!("SELECT * EXCLUDE ({}) FROM {qualified}", exclude.join(", "))
}

/// Copy each table of `wanted` the database at `db` holds into Parquet under
/// `out`, holding the database only between the attach and the detach, keeping
/// every column verbatim. With `confined`, DuckDB may touch the database and
/// `out` alone, with external access, autoload and autoinstall off, so a view
/// in the database that reads another file or the network fails instead of
/// running.
///
/// A table that cannot be copied, or cannot be written to Parquet, is left out of `out`, and
/// answered with what stopped it, by its name in lower case, so only the panels reading it fail.
pub(crate) fn snapshot_tables(
    db: &Path,
    wanted: &BTreeSet<String>,
    out: &Path,
    confined: bool,
) -> Result<BTreeMap<String, String>, OpenProblem> {
    snapshot_tables_cancellable(
        db,
        wanted,
        out,
        confined,
        SnapshotColumns::All,
        &ReloadCancel::default(),
    )
}

/// As [`snapshot_tables`], omitting Brightfield's internal staging lineage columns
/// (`__source_file`, `__source_part`, `__source_row`) from tables outside `raw_tables` and
/// `*__failed` quarantine tables when at least one business column remains.
pub(crate) fn snapshot_tables_excluding_lineage(
    db: &Path,
    wanted: &BTreeSet<String>,
    out: &Path,
    confined: bool,
    raw_tables: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>, OpenProblem> {
    snapshot_tables_cancellable(
        db,
        wanted,
        out,
        confined,
        SnapshotColumns::ExcludeLineage(raw_tables),
        &ReloadCancel::default(),
    )
}

fn snapshot_tables_cancellable(
    db: &Path,
    wanted: &BTreeSet<String>,
    out: &Path,
    confined: bool,
    columns: SnapshotColumns<'_>,
    cancel: &ReloadCancel,
) -> Result<BTreeMap<String, String>, OpenProblem> {
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    let failed = |what: &str, e: duckdb::Error| {
        OpenProblem::Arc(format!(
            "Could not read the Protocol's database {}: {what}: {e}",
            db.display()
        ))
    };
    let out = &out.canonicalize().unwrap_or_else(|_| out.to_path_buf());
    let conn =
        duckdb::Connection::open_in_memory().map_err(|e| failed("an in-memory database", e))?;
    let _clear_interrupt = cancel.attach(conn.interrupt_handle());
    if confined {
        let wal = {
            let mut name = db.as_os_str().to_os_string();
            name.push(".wal");
            PathBuf::from(name)
        };
        let mut folder = out.to_string_lossy().into_owned();
        if !folder.ends_with(std::path::MAIN_SEPARATOR) {
            folder.push(std::path::MAIN_SEPARATOR);
        }
        // DuckDB lets a session read its temporary directory whatever external access says, so
        // the copy spills into a folder of its own in the snapshot, not the system's.
        let spill = out.join(".spill");
        conn.execute_batch(&format!(
            "SET temp_directory={}; \
             SET autoinstall_known_extensions=false; \
             SET autoload_known_extensions=false; \
             SET custom_extension_repository='/dev/null/brightfield-no-network'; \
             SET allowed_paths=[{}, {}]; \
             SET allowed_directories=[{}]; \
             SET enable_external_access=false;",
            sql_string(&spill.to_string_lossy()),
            sql_string(&db.to_string_lossy()),
            sql_string(&wal.to_string_lossy()),
            sql_string(&folder),
        ))
        .map_err(|e| failed("confining DuckDB to it", e))?;
    }
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    conn.execute_batch(&format!(
        "ATTACH {} AS {} (READ_ONLY)",
        sql_string(&db.to_string_lossy()),
        quote(ATTACHED)
    ))
    .map_err(|e| {
        if cancel.is_cancelled() {
            cancelled_error()
        } else {
            database_problem(db, &e.to_string())
        }
    })?;

    // Copy while attached, then let go of the file before anything is written.
    let copied =
        copy_attached(&conn, wanted, columns, cancel).map_err(|e| failed("copying its tables", e));
    if cancel.is_cancelled() {
        // Dropping `conn` closes the attached file without issuing another statement
        // against an interrupted connection.
        return Err(cancelled_error());
    }
    let detached = conn
        .execute_batch(&format!("DETACH {}", quote(ATTACHED)))
        .map_err(|e| failed("detaching it", e));
    let (copied, mut skipped) = copied?;
    detached?;

    for table in copied {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let file = out.join(parquet_name(&table));
        if let Err(e) = conn.execute_batch(&format!(
            "COPY {} TO {} (FORMAT parquet)",
            quote(&table),
            sql_string(&file.to_string_lossy())
        )) {
            // A write that failed part way leaves no file a panel could half read.
            let _ = std::fs::remove_file(&file);
            if cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            skipped.insert(
                table,
                format!("writing it to Parquet: {}", first_line(&e.to_string())),
            );
        }
    }
    Ok(skipped)
}

/// Match `name` against `(table_schema, table_name)` pairs from
/// `information_schema.tables` as `arc`'s chart check resolves it, ignoring
/// case: `schema.table` exactly, and a bare name as `main.name`, else the first
/// schema holding it.
fn find_table<'a>(present: &'a [(String, String)], name: &str) -> Option<&'a (String, String)> {
    let lowered = name.to_lowercase();
    match lowered.split_once('.') {
        Some((schema, table)) => present
            .iter()
            .find(|(s, t)| s.to_lowercase() == schema && t.to_lowercase() == table),
        None => present
            .iter()
            .find(|(s, t)| s == "main" && t.to_lowercase() == lowered)
            .or_else(|| present.iter().find(|(_, t)| t.to_lowercase() == lowered)),
    }
}

/// Look up the lower-cased column set of `name` in `tables` (keyed by
/// lower-cased `(schema, table)`), using the same schema precedence as
/// [`find_table`] and `arc`'s chart check.
fn find_table_columns<'a>(
    tables: &'a BTreeMap<(String, String), BTreeSet<String>>,
    name: &str,
) -> Option<&'a BTreeSet<String>> {
    let lowered = name.to_lowercase();
    match lowered.split_once('.') {
        Some((schema, table)) => tables.get(&(schema.to_string(), table.to_string())),
        None => tables
            .get(&("main".to_string(), lowered.clone()))
            .or_else(|| {
                tables
                    .iter()
                    .find(|((_, t), _)| *t == lowered)
                    .map(|(_, cols)| cols)
            }),
    }
}

/// Lower-cased `(table_schema, table_name) -> {column_name}` for tables in the
/// database at `db`, read through an in-memory attach/detach so the file is
/// released immediately.
fn database_table_columns(
    db: &Path,
) -> Result<BTreeMap<(String, String), BTreeSet<String>>, OpenProblem> {
    let failed = |what: &str, e: duckdb::Error| {
        OpenProblem::Arc(format!(
            "Could not read the Protocol's database {}: {what}: {e}",
            db.display()
        ))
    };
    let conn =
        duckdb::Connection::open_in_memory().map_err(|e| failed("an in-memory database", e))?;
    conn.execute_batch(&format!(
        "ATTACH {} AS {} (READ_ONLY)",
        sql_string(&db.to_string_lossy()),
        quote(ATTACHED)
    ))
    .map_err(|e| database_problem(db, &e.to_string()))?;
    let columns = {
        let mut stmt = conn
            .prepare(
                "SELECT table_schema, table_name, column_name \
                 FROM information_schema.columns \
                 WHERE table_catalog = ? \
                 ORDER BY table_schema, table_name",
            )
            .map_err(|e| failed("listing its tables", e))?;
        let rows = stmt
            .query_map([ATTACHED], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| failed("listing its tables", e))?;
        let mut map: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        for row in rows {
            let (schema, table, column) = row.map_err(|e| failed("listing its tables", e))?;
            map.entry((schema.to_lowercase(), table.to_lowercase()))
                .or_default()
                .insert(column.to_lowercase());
        }
        Ok::<_, OpenProblem>(map)
    };
    let detached = conn
        .execute_batch(&format!("DETACH {}", quote(ATTACHED)))
        .map_err(|e| failed("detaching it", e));
    let columns = columns?;
    detached?;
    Ok(columns)
}

/// Copy each wanted table the attached database holds into the in-memory one,
/// once per name in lower case, and answer the lower-cased names copied, and
/// those whose copy failed with what stopped it.
///
/// A name resolves as arc's check resolves it, ignoring case: `schema.table`
/// exactly, and a bare name as `main.name`, else the first schema holding it.
/// `CO2` and `co2` are one table to DuckDB, so a second spelling is not copied
/// again: a second `CREATE TABLE` of it would fail as already existing.
fn copy_attached(
    conn: &duckdb::Connection,
    wanted: &BTreeSet<String>,
    columns: SnapshotColumns<'_>,
    cancel: &ReloadCancel,
) -> Result<(Vec<String>, BTreeMap<String, String>), duckdb::Error> {
    let mut stmt = conn.prepare(
        "SELECT table_schema, table_name FROM information_schema.tables \
         WHERE table_catalog = ? ORDER BY table_schema, table_name",
    )?;
    let present: Vec<(String, String)> = stmt
        .query_map([ATTACHED], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut copied: Vec<String> = Vec::new();
    let mut skipped = BTreeMap::new();
    for name in wanted {
        if cancel.is_cancelled() {
            break;
        }
        let lowered = name.to_lowercase();
        if copied.contains(&lowered) || skipped.contains_key(&lowered) {
            continue;
        }
        let Some((schema, table)) = find_table(&present, &lowered) else {
            continue;
        };
        let qualified = format!("{}.{}.{}", quote(ATTACHED), quote(schema), quote(table));
        let select = match columns {
            SnapshotColumns::All => format!("SELECT * FROM {qualified}"),
            SnapshotColumns::ExcludeLineage(raw_tables) => {
                select_without_lineage(conn, &qualified, table, raw_tables)
            }
        };
        match conn.execute_batch(&format!("CREATE TABLE {} AS {select}", quote(&lowered))) {
            Ok(()) => copied.push(lowered),
            Err(e) => {
                if cancel.is_cancelled() {
                    break;
                }
                skipped.insert(
                    lowered,
                    format!("copying it: {}", first_line(&e.to_string())),
                );
            }
        }
    }
    Ok((copied, skipped))
}

/// The problem arc's panel check of the Protocol in `dir` failing with `error`
/// is: a database problem when the error came from opening `db`, which arc
/// words as a lock refusal or prefixes with `database:`, else arc's own.
fn check_problem(dir: &Path, db: &Path, error: &str) -> OpenProblem {
    let from_database = error.starts_with("database:")
        || error.contains(ARC_LOCK_WORDING)
        || LOCK_WORDING.iter().any(|w| error.contains(w));
    if from_database {
        database_problem(db, error)
    } else {
        OpenProblem::Arc(format!(
            "Could not check the charts of the Protocol at {}: {error}",
            dir.display()
        ))
    }
}

/// The problem an open of `db` that failed with `error` is, whether the error
/// is DuckDB's own or arc's wording of it.
fn database_problem(db: &Path, error: &str) -> OpenProblem {
    if error.contains(ARC_LOCK_WORDING) || LOCK_WORDING.iter().any(|w| error.contains(w)) {
        OpenProblem::Locked {
            db: db.to_path_buf(),
        }
    } else if storage_versions(error).is_some()
        || error.contains("database file with version")
        || error.contains("database file with storage version")
    {
        OpenProblem::EngineMismatch {
            db: db.to_path_buf(),
            detail: error.to_string(),
        }
    } else {
        OpenProblem::Arc(format!(
            "Could not read the Protocol's database {}: {}",
            db.display(),
            first_line(error)
        ))
    }
}

/// The file's storage version and the versions this DuckDB reads, from
/// DuckDB's "Trying to read a database file with version number N, but we can
/// only read version M" (or "versions between A and B"). DuckDB 2.0 says
/// "storage version number" and "storage versions" in the same sentence.
fn storage_versions(error: &str) -> Option<(String, String)> {
    let rest = error.split_once("version number ")?.1;
    let (file, rest) = rest.split_once(',')?;
    let readable = rest.split_once("can only read ")?.1;
    let readable = readable.split(['.', '\n']).next()?.trim();
    let readable = readable.strip_prefix("storage ").unwrap_or(readable);
    let readable = readable
        .strip_prefix("versions between ")
        .map(|span| span.replacen(" and ", " to ", 1))
        .or_else(|| readable.strip_prefix("version ").map(str::to_string))?;
    Some((file.trim().to_string(), readable))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text)
}

#[cfg(test)]
mod query_table_tests {
    use super::{protocol_tables, query_tables};

    #[test]
    fn a_query_reads_the_tables_it_names_after_from_and_join() {
        assert_eq!(
            query_tables(r#"SELECT *, 1 AS b FROM "price bands" JOIN beds ON true"#),
            ["price bands", "beds"]
        );
        assert!(query_tables("SELECT * FROM read_csv('x.csv')").is_empty());
        assert!(query_tables("SELECT * FROM (SELECT 1)").is_empty());
        assert!(query_tables("SELECT fromage, 1 AS joined").is_empty());
    }

    #[test]
    fn a_from_inside_a_call_a_string_or_after_distinct_names_no_table() {
        assert_eq!(
            query_tables("SELECT EXTRACT(year FROM d) AS y FROM t"),
            ["t"]
        );
        assert_eq!(
            query_tables("SELECT SUBSTRING(x FROM 2), TRIM(' ' FROM c) FROM \"prices\""),
            ["prices"]
        );
        assert_eq!(
            query_tables("SELECT * FROM t WHERE a IS DISTINCT FROM b AND s = ' from x'"),
            ["t"]
        );
        assert_eq!(
            query_tables("SELECT 1 FROM t -- from x\n/* join y */"),
            ["t"]
        );
        assert_eq!(
            query_tables(
                r#"SELECT *, strftime(CAST("seen" AS TIMESTAMP), '%Y') AS b FROM "prices""#
            ),
            ["prices"]
        );
    }

    #[test]
    fn a_subquery_after_any_word_reads_its_tables() {
        assert_eq!(
            query_tables("SELECT * FROM a UNION ALL (SELECT * FROM b)"),
            ["a", "b"]
        );
        assert_eq!(
            query_tables("SELECT * FROM a WHERE x = ANY (SELECT id FROM b)"),
            ["a", "b"]
        );
        assert!(query_tables("SELECT EXTRACT(year FROM d)").is_empty());
    }

    #[test]
    fn a_name_the_query_defines_with_with_is_its_own() {
        assert_eq!(
            query_tables(
                "WITH c AS (SELECT * FROM prices), d AS (SELECT * FROM c) SELECT * FROM d"
            ),
            ["prices"]
        );
        assert_eq!(
            query_tables("SELECT * FROM (SELECT * FROM prices) s JOIN bands ON true"),
            ["prices", "bands"]
        );
    }

    #[test]
    fn a_dashboard_whose_marks_read_a_query_reads_the_table_the_query_does() {
        let text = "data:\n  prices_derived: 'SELECT *, 1 AS x FROM \"prices\"'\n\
                    plot:\n  - mark: dot\n    data: { from: prices_derived }\n";
        assert_eq!(protocol_tables(text), ["prices"]);
    }

    #[test]
    fn a_mark_reading_its_table_through_a_param_resolves_declared_and_input_tables() {
        let declared = "\
params:
  data: orders
plot:
  - mark: dot
    data: { from: $data }
    x: a
    y: b
";
        assert_eq!(protocol_tables(declared), ["orders"]);

        let switched = "\
params:
  data: orders
vconcat:
  - input: menu
    as: $data
    options:
      - { value: orders, label: Orders }
      - { value: returns, label: Returns }
      - { value: null, label: None }
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert_eq!(protocol_tables(switched), ["orders", "returns"]);

        // All three `as:` target spellings (`$data`, `{ param: data }`, `{ selection: data }`)
        // discover the same switchable tables when `params.data` declares a starting table.
        for target in ["$data", "{ param: data }", "{ selection: data }"] {
            let panel = format!(
                "\
params:
  data: alpha
vconcat:
  - input: menu
    as: {target}
    options: [alpha, beta]
  - plot:
      - mark: dot
        data: {{ from: $data }}
        x: a
        y: b
"
            );
            assert_eq!(protocol_tables(&panel), ["alpha", "beta"], "{target}");
        }

        // Without `params.data`, an input-only panel has no initial table binding, so
        // table discovery leaves it empty rather than hiding the missing starting param.
        let input_only = "\
vconcat:
  - input: menu
    as: $data
    value: alpha
    options: [alpha, beta]
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert!(protocol_tables(input_only).is_empty());

        // A derived menu backed by an inline table discovers its distinct string options
        // up to MENU_OPTIONS_CAP, while keeping the inline choices table itself inline.
        let derived_inline = "\
data:
  choices:
    - { tbl: orders }
    - { tbl: returns }
params:
  data: orders
vconcat:
  - input: menu
    as: $data
    from: choices
    column: tbl
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert_eq!(protocol_tables(derived_inline), ["orders", "returns"]);

        // Mapping-form inline rows (`{ data: [...] }` and `{ type: json, data: [...] }`)
        // match `walk_data_source`, while non-json or file/query mappings are ignored.
        let derived_json_mapping = "\
data:
  choices:
    type: json
    data:
      - { tbl: orders }
      - { tbl: returns }
params:
  data: orders
vconcat:
  - input: menu
    as: $data
    from: choices
    column: tbl
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert_eq!(protocol_tables(derived_json_mapping), ["orders", "returns"]);

        let derived_plain_mapping = "\
data:
  choices:
    data:
      - { tbl: orders }
      - { tbl: returns }
params:
  data: orders
vconcat:
  - input: menu
    as: $data
    from: choices
    column: tbl
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert_eq!(
            protocol_tables(derived_plain_mapping),
            ["orders", "returns"]
        );

        let derived_non_json = "\
data:
  choices:
    type: csv
    data:
      - { tbl: orders }
      - { tbl: returns }
params:
  data: orders
vconcat:
  - input: menu
    as: $data
    from: choices
    column: tbl
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert_eq!(protocol_tables(derived_non_json), ["orders"]);

        // An inline table named by the param stays inline; only database tables are listed.
        let mixed = "\
data:
  inline_t:
    - { a: 1, b: 2 }
params:
  data: inline_t
vconcat:
  - input: menu
    as: $data
    options: [inline_t, db_t]
  - plot:
      - mark: dot
        data: { from: $data }
        x: a
        y: b
";
        assert_eq!(protocol_tables(mixed), ["db_t"]);

        // An unbound `$data` never injects a literal `$data` table.
        let unbound = "\
plot:
  - mark: dot
    data: { from: $data }
    x: a
    y: b
";
        assert!(protocol_tables(unbound).is_empty());

        // `with_protocol_tables` injects the resolved tables rather than `$data`,
        // and `strip_protocol_tables` takes them back out.
        let tables_dir = std::path::Path::new("/somewhere/tables");
        let injected = super::with_protocol_tables(switched, tables_dir).expect("YAML");
        let parsed: serde_yaml::Value = serde_yaml::from_str(&injected).expect("YAML");
        let data = parsed["data"].as_mapping().expect("data mapping");
        assert!(
            data.get("$data").is_none(),
            "never inject $data: {injected}"
        );
        assert_eq!(
            data["orders"]["file"].as_str(),
            Some(tables_dir.join("orders.parquet").to_str().unwrap())
        );
        assert_eq!(
            data["returns"]["file"].as_str(),
            Some(tables_dir.join("returns.parquet").to_str().unwrap())
        );
        let stripped = super::strip_protocol_tables(&injected, &protocol_tables(switched));
        let stripped_val: serde_yaml::Value = serde_yaml::from_str(&stripped).expect("YAML");
        assert!(stripped_val.get("data").is_none(), "{stripped}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DuckDB 1.5's and 2.0's wordings for a file from a later DuckDB read as
    /// both versions.
    #[test]
    fn a_storage_version_error_names_both_versions() {
        let error = "IO Error: Trying to read a database file with version number 69, but we \
                     can only read versions between 64 and 68.\nThe database file was created \
                     with a newer version of DuckDB.";
        assert_eq!(
            storage_versions(error),
            Some(("69".to_string(), "64 to 68".to_string()))
        );
        let two = "IO Error: Trying to read a database file with storage version number 99, but \
                   we can only read storage versions between 64 and 69.";
        assert_eq!(
            storage_versions(two),
            Some(("99".to_string(), "64 to 69".to_string())),
            "DuckDB 2.0's wording"
        );
        let older = "Trying to read a database file with version number 51, but we can only read version 64.";
        assert_eq!(
            storage_versions(older),
            Some(("51".to_string(), "64".to_string()))
        );
    }

    /// A plain identifier is its own file name, and nothing else can climb out.
    #[test]
    fn a_table_name_becomes_a_file_name_inside_the_folder() {
        assert_eq!(
            parquet_name("co2_per_capita_change"),
            "co2_per_capita_change.parquet"
        );
        assert_eq!(parquet_name("../x"), "%2E%2E%2Fx.parquet");
        assert_eq!(parquet_name("s.t"), "s%2Et.parquet");
    }

    #[test]
    fn validate_report_chart_rel_accepts_three_folders_and_rejects_escapes() {
        for ok in [
            "charts/a.yaml",
            "dashboards/overview.yaml",
            "dashboards/tables/orders.yaml",
            "panels/co2.yaml",
        ] {
            assert!(validate_report_chart_rel(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "other/a.yaml",
            "charts/../secret.yaml",
            "/etc/passwd.yaml",
            "charts/a.yml",
            "charts\\a.yaml",
            "charts/./a.yaml",
        ] {
            assert!(validate_report_chart_rel(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn without_top_level_title_strips_only_top_level_title() {
        let panel =
            "title: Change in CO2\nplot:\n  - mark: barX\n    x: change_pct\nxLabel: change\n";
        let stripped: Value =
            serde_yaml::from_str(&without_top_level_title(panel)).expect("still YAML");
        assert!(stripped.get("title").is_none());
        assert_eq!(stripped["xLabel"], Value::from("change"));
        assert!(stripped.get("plot").is_some());
        assert_eq!(without_top_level_title("plot: []\n"), "plot: []\n");
    }

    #[cfg(unix)]
    #[test]
    fn load_report_charts_refuses_dot_chart_name_symlink_escaping_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        let outside = root.path().join("outside.yaml");
        std::fs::write(
            &outside,
            "data:\n  pts:\n    - { a: 1, b: 2 }\nplot:\n  - mark: dot\n    data: { from: pts }\n    x: a\n    y: b\n",
        )
        .expect("write outside chart");

        let dir = root.path().join("proto");
        std::fs::create_dir_all(dir.join("charts")).expect("charts dir");
        std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards dir");
        std::fs::create_dir_all(dir.join(".results")).expect(".results dir");
        std::fs::write(
            dir.join("dashboards/d.yaml"),
            "hconcat:\n  - chart: \".\"\n",
        )
        .expect("write dashboard");
        std::os::unix::fs::symlink(&outside, dir.join("charts/..yaml"))
            .expect("symlink charts/..yaml");

        let err = load_report_charts(
            &dir,
            &["dashboards/d.yaml".to_string()],
            ReportChartSource::ParquetResults(&dir.join(".results")),
            Rect::zero(),
            Mode::Light,
            false,
        )
        .err()
        .expect("symlinked charts/..yaml pointing outside must be refused");
        let joined = err.join("\n");
        assert!(
            joined.contains("resolves outside the Protocol folder"),
            "expected outside-folder symlink refusal, got: {joined}"
        );
    }

    /// A chart with `count` notes, each a sentence of its own.
    fn with_notes(count: usize) -> Composed {
        let mut composed = Composed::empty();
        for i in 0..count {
            composed
                .diagnostics
                .diagnostics
                .push(brightfield_conformance::Diagnostic {
                    severity: brightfield_conformance::DiagnosticSeverity::Advisory,
                    wire_name: String::new(),
                    surface: "parse",
                    message: format!("Note {i}."),
                    advisory_kind: None,
                });
        }
        composed
    }

    #[test]
    fn note_band_overflow_line_names_the_chart_and_counts_the_hidden_notes() {
        // Room for two lines: one note, and the line that counts the rest.
        let height = MIN_CHART_HEIGHT + 2.0 * NOTE_HEIGHT;
        let band = NoteBand::of(&with_notes(3), height);
        assert!(band.cut);
        assert_eq!(
            band.lines,
            [
                "Note 0.",
                "\u{2026}and 2 more notes about this chart: hover to read all"
            ]
        );
        assert!(
            band.lines.iter().all(|line| !line.contains("panel")),
            "{:?}",
            band.lines
        );
        // Notes that fit are shown whole, with no counting line.
        let whole = NoteBand::of(&with_notes(2), height);
        assert!(!whole.cut);
        assert_eq!(whole.lines, ["Note 0.", "Note 1."]);
    }

    #[test]
    fn open_and_panel_problems_use_plain_sentence_case_without_this_brightfield() {
        let dir = PathBuf::from("Sales");
        let db = PathBuf::from("Sales/sales.duckdb");
        let newer = "IO Error: Trying to read a database file with version number 69, but we \
                     can only read versions between 64 and 68.";
        let open = [
            OpenProblem::NotRun { dir: dir.clone() },
            OpenProblem::NoPanels {
                dir: dir.clone(),
                folders: PANELS_ONLY_DIRS,
            },
            OpenProblem::NoPanels {
                dir,
                folders: SHIPPED_CHART_DIRS,
            },
            OpenProblem::Locked { db: db.clone() },
            OpenProblem::EngineMismatch {
                db: db.clone(),
                detail: newer.to_string(),
            },
            OpenProblem::EngineMismatch {
                db,
                detail: "not a database".to_string(),
            },
            cancelled_error(),
        ];
        let panel = [
            PanelProblem::Unreadable("it is not a mapping".to_string()),
            PanelProblem::MissingTable {
                from: "orders".to_string(),
            },
            PanelProblem::MissingColumn {
                from: "orders".to_string(),
                column: "total".to_string(),
            },
            PanelProblem::Unsupported(vec!["rule".to_string(), "no-such-mark".to_string()]),
            PanelProblem::UnreadableTable {
                from: "orders".to_string(),
                reason: "its type has no Parquet form".to_string(),
            },
            PanelProblem::from_finding(&ChartFinding::MissingChart {
                name: "sales".to_string(),
                unreadable: false,
            }),
            PanelProblem::from_finding(&ChartFinding::MissingChart {
                name: "sales".to_string(),
                unreadable: true,
            }),
            PanelProblem::Failed(no_chart_at(0)),
            PanelProblem::Failed(unread_chart(&"malformed YAML")),
        ];
        let said: Vec<String> = open
            .iter()
            .map(OpenProblem::message)
            .chain(panel.iter().map(PanelProblem::message))
            .collect();
        assert_eq!(said.len(), open.len() + panel.len());
        for message in &said {
            assert!(
                message.chars().next().is_some_and(char::is_uppercase),
                "{message}"
            );
            for avoided in [
                "this Brightfield",
                "pictures of the results",
                "a mark reads",
                "this panel",
                "the panel",
                "no panel",
            ] {
                assert!(!message.contains(avoided), "{avoided:?} in {message}");
            }
        }
        // A folder that is no Protocol leads with the folder, as written.
        let not_one = OpenProblem::NotAProtocol(PathBuf::from("Sales")).message();
        assert!(not_one.starts_with("Sales is not a Protocol"), "{not_one}");
        assert_eq!(
            open[1].message(),
            "The Protocol at Sales has no charts to show: panels/ holds no .yaml file."
        );
        assert_eq!(
            open[2].message(),
            "The Protocol at Sales has no charts to show: dashboards/, charts/ and panels/ hold no .yaml files."
        );
        // A feature with a plain name says it beside the word the file wrote;
        // one with none is the word alone.
        assert_eq!(
            panel[3].message(),
            "Brightfield cannot show the rule line (`rule`), `no-such-mark` yet."
        );
        assert_eq!(
            panel[2].message(),
            "This chart reads the column total from orders, but orders has no column of that name."
        );
    }

    #[test]
    fn no_panels_names_only_the_folders_the_loader_looked_in() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("empty_proto");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILENAME),
            "name: empty_proto\nengine: duckdb\nsteps: []\n",
        )
        .unwrap();

        let viewport = Rect::new(0.0, 0.0, 480.0, 320.0);

        let shipped_err = load_shipped(&dir, viewport)
            .err()
            .expect("empty Protocol returns NoPanels from load_shipped");
        assert_eq!(
            shipped_err,
            OpenProblem::NoPanels {
                dir: dir.clone(),
                folders: SHIPPED_CHART_DIRS,
            }
        );
        assert_eq!(
            shipped_err.message(),
            format!(
                "The Protocol at {} has no charts to show: dashboards/, charts/ and panels/ hold no .yaml files.",
                dir.display()
            )
        );

        let live_err = load(&dir, viewport)
            .err()
            .expect("empty Protocol returns NoPanels from load");
        assert_eq!(
            live_err,
            OpenProblem::NoPanels {
                dir: dir.clone(),
                folders: PANELS_ONLY_DIRS,
            }
        );
        assert_eq!(
            live_err.message(),
            format!(
                "The Protocol at {} has no charts to show: panels/ holds no .yaml file.",
                dir.display()
            )
        );

        // A Protocol with a chart in `charts/` still returns `panels/`-only NoPanels from `load`,
        // because `load` inspects `panels/` alone.
        std::fs::create_dir_all(dir.join(CHARTS_DIR)).unwrap();
        std::fs::write(dir.join(CHARTS_DIR).join("summary.yaml"), "plot: []\n").unwrap();
        let live_with_chart = load(&dir, viewport)
            .err()
            .expect("Protocol with charts/ only still returns NoPanels from load");
        assert_eq!(
            live_with_chart,
            OpenProblem::NoPanels {
                dir: dir.clone(),
                folders: PANELS_ONLY_DIRS,
            }
        );
        assert_eq!(
            live_with_chart.message(),
            format!(
                "The Protocol at {} has no charts to show: panels/ holds no .yaml file.",
                dir.display()
            )
        );
    }
}

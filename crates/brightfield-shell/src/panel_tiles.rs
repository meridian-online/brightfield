//! An arc Protocol's panels in the window: one tile per `panels/*.yaml`, each
//! drawing its chart or saying, in its own tile, why it cannot.
//!
//! [`crate::protocol_panels`] does the loading; this module is what the canvas
//! draws from it. The tiles stand in a grid of equal cells across the canvas,
//! in file-name order, as many to a row as fit at [`MIN_TILE_WIDTH`], each at
//! least [`MIN_TILE_HEIGHT`] tall; a canvas too short for every row scrolls
//! rather than squeezing a tile below the size its axes and legend need. Each
//! chart is composed into its own cell, so its title, axes and legend are laid
//! out by the composer at the size they are drawn at rather than shrunk from
//! another size, and no tile draws outside its cell.
//!
//! A tile that drew opens as the chart document when it is clicked
//! ([`TilesAction::Open`]); the window draws [`back_band`] above it, the way
//! back to the tiles. A Protocol that has not run has no tables to draw, and
//! says so across the canvas with a Run ([`TilesAction::Run`]). While the
//! window's own run of it is under way, it says that instead, naming what
//! the run fetches and from where ([`running_body`]), with no Run.
//!
//! **A new run reloads the tiles off the UI thread.** [`PanelTiles::reload_due`]
//! looks at the Protocol's run records at most once per [`RUN_CHECK_EVERY`]: a
//! listing of one folder, and arc's own read of the newest record when that
//! listing has changed (`a_new_run_reloads_the_tiles`), so a quiet frame reads
//! a directory. The manifest and the `panels/*.yaml` files are watched too:
//! tiles that did not open are opened again when any of the three changes,
//! since any can be what kept them shut
//! (`panels_added_to_a_protocol_without_any_open_as_tiles`), and open tiles are
//! drawn again when a panel file or the manifest changes, so a chart an agent
//! adds or rewrites shows without a run
//! (`a_panel_added_or_rewritten_reloads_the_open_tiles`). Reloading copies the
//! tables each panel reads into Parquet and composes the tiles on a worker
//! thread ([`PanelTiles::begin_reload`], [`PanelTiles::poll_reload`]), leaving
//! the window drawing its existing tiles while the copy runs so a panel over a
//! large raw table does not freeze the window
//! (`a_panel_edit_over_a_large_table_reloads_off_the_ui_thread`,
//! `a_run_over_a_large_table_reloads_tiles_off_the_ui_thread_and_keeps_the_run_log`).

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use brightfield_keys::BindingContext;
use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_render::canvas_host::{Color, PixelSize};
use brightfield_spec::layout::Rect;
use brightfield_workbench::subject::{Affordance, EmptyState, Icon};
use brightfield_workbench::{chrome, ItemId, PaneKey, Subject, Verb};
use meridian_design::{semantic, spacing};

use crate::canvas::EguiCanvasHost;
use crate::design::Mode;
use crate::protocol::ui_font;
use crate::protocol_panels::{
    load_in, load_shipped_in, panel_paths, yaml_paths, OpenProblem, PanelProblem, ProtocolPanels,
    ReloadCancel, NOTE_HEIGHT,
};

/// The narrowest a tile is laid out: room for a bar chart's category labels,
/// its bars and a legend at its right.
pub const MIN_TILE_WIDTH: f32 = 520.0;

/// The shortest a tile is laid out: room for a title, a plot and its axes.
pub const MIN_TILE_HEIGHT: f32 = 360.0;

/// The gap between two tiles.
pub const TILE_GAP: f32 = spacing::SPACE_3;

/// How often the Protocol's run records are looked at for a newer run.
pub const RUN_CHECK_EVERY: Duration = Duration::from_millis(500);

/// How often a Protocol whose database a run held is opened again while its
/// run records stay as they were: the run's record lands as the run ends, and
/// a new record is looked for at each [`RUN_CHECK_EVERY`] regardless.
pub const LOCKED_RETRY_EVERY: Duration = Duration::from_secs(5);

/// How long a changed cell size has to hold before the tiles are composed at
/// it, so a window being dragged wider composes once, when the drag rests.
pub(crate) const RESIZE_SETTLE: Duration = Duration::from_millis(150);

/// The verb a not-run Protocol's Run asks for: the window's own.
const RUN_VERB: &str = crate::window::RUN_PROTOCOL;

/// One tile as the last frame drew it.
#[derive(Clone, Debug, PartialEq)]
pub struct TileDrawn {
    /// The panel file, relative to the Protocol.
    pub file: PathBuf,
    /// The tile's outer rect, header band included.
    pub rect: egui::Rect,
    /// The box below the header band the chart or the message is drawn in.
    pub body: egui::Rect,
    /// Whether the tile holds a chart, rather than its problems.
    pub drew: bool,
    /// Where the chart's page was drawn, below any notes; `None` for a tile
    /// that holds its problems.
    pub chart: Option<egui::Rect>,
}

/// What a frame of the tiles asked the window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilesAction {
    /// Open the tile at this index as the chart document.
    Open(usize),
    /// Run the Protocol, which has not run.
    Run,
}

/// The raster a tile was last presented at.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Raster {
    dev_width: u32,
    dev_height: u32,
    dark: bool,
    generation: u64,
    texture: egui::TextureId,
}

/// What the run records folder held when it was last looked at: how many
/// entries, and the newest modification time among them.
type RunMark = Option<(usize, Option<SystemTime>)>;

/// Modification time and byte length of one watched file, when it can be read.
type FileStat = Option<(Option<SystemTime>, u64)>;

/// What the Protocol's folder held when it was last looked at: its run
/// records, as [`RunMark`] has them, and its manifest and each of its
/// `panels/*.yaml` with their modification times and byte lengths, with those
/// of its `charts/` and `dashboards/` too when it is held restricted, since its
/// tiles draw them then.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FolderMark {
    runs: RunMark,
    sources: Vec<(PathBuf, FileStat)>,
}

impl FolderMark {
    fn of(dir: &Path, confined: bool) -> Self {
        let modified = |path: PathBuf| {
            let stat = std::fs::metadata(&path)
                .ok()
                .map(|m| (m.modified().ok(), m.len()));
            (path, stat)
        };
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        let folders: &[&str] = if confined {
            &[DASHBOARDS_DIR, CHARTS_DIR]
        } else {
            &[]
        };
        Self {
            runs: run_mark(dir),
            sources: std::iter::once(manifest)
                .chain(folders.iter().flat_map(|folder| yaml_paths(dir, folder)))
                .chain(panel_paths(dir))
                .map(modified)
                .collect(),
        }
    }
}

/// Everything a panel-reload worker needs to read the Protocol's database and
/// compose its tiles off the UI thread.
#[derive(Clone)]
struct ReloadJob {
    dir: PathBuf,
    body: egui::Vec2,
    mode: Mode,
    confined: bool,
    mark: FolderMark,
    manifest_moved: bool,
}

/// The completed work handed back from a panel-reload worker to the UI thread.
struct Reloaded {
    loaded: Result<ProtocolPanels, OpenProblem>,
    body: egui::Vec2,
    mode: Mode,
    mark: FolderMark,
    manifest_moved: bool,
}

/// A background reload of [`PanelTiles`] running on a worker thread.
///
/// At most one reload runs at a time, so two workers never copy the same
/// database into memory at once. When another reload is requested while one is
/// running, `cancel` interrupts the in-flight DuckDB query and `again` queues
/// the fresh reload to begin as soon as the worker yields. Dropping this
/// cancels the worker immediately.
struct PendingReload {
    answer: mpsc::Receiver<Reloaded>,
    cancel: ReloadCancel,
    refresh_rails: bool,
    again: Option<(Mode, bool)>,
}

impl Drop for PendingReload {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn run_reload(job: ReloadJob, cancel: &ReloadCancel) -> Reloaded {
    let loaded = if job.confined {
        load_shipped_in(&job.dir, viewport(job.body), job.mode, cancel)
    } else {
        load_in(&job.dir, viewport(job.body), job.mode, cancel)
    };
    Reloaded {
        loaded,
        body: job.body,
        mode: job.mode,
        mark: job.mark,
        manifest_moved: job.manifest_moved,
    }
}

/// The Protocol's panels as the window holds them.
pub struct PanelTiles {
    dir: PathBuf,
    name: String,
    state: Result<ProtocolPanels, OpenProblem>,
    /// The cell body size and mode the tiles were composed at.
    composed_at: Option<(egui::Vec2, Mode)>,
    /// A cell body size the canvas asked for that the tiles are not composed
    /// at yet, and when it was first asked for.
    pending: Option<(egui::Vec2, Instant)>,
    /// Bumped each time the tiles are composed, so a raster of the old
    /// composition is not taken for one of the new.
    generation: u64,
    rasters: Vec<Option<Raster>>,
    selected: Option<usize>,
    drawn: Vec<TileDrawn>,
    mark: FolderMark,
    last_check: Option<Instant>,
    /// When the Protocol was last opened for its panels.
    last_load: Instant,
    /// Whether the last reload of open tiles met a run holding the database,
    /// so they still draw an older run and are opened again once per
    /// [`Self::locked_retry_every`], whatever the folder does meanwhile.
    locked_retry: bool,
    /// How often a reload a run's lock refused is tried again:
    /// [`LOCKED_RETRY_EVERY`] unless a test shortened it.
    locked_retry_every: Duration,
    /// Whether the Protocol is restricted, so each reload opens it from the results it carries,
    /// confined as [`crate::protocol_panels::load_shipped`] confines it.
    confined: bool,
    /// Whether a reload was cancelled before landing or a panel file was saved
    /// in place, so returning to the gallery must reload even if the folder's
    /// timestamps match [`Self::mark`].
    stale: bool,
    /// The reload running on a worker thread, when one is.
    reloading: Option<PendingReload>,
    /// Each reload worker started and not yet seen to finish, so dropping the
    /// tiles can wait for them after cancelling any active reload.
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for PanelTiles {
    fn drop(&mut self) {
        self.reloading = None;
        crate::data_grid::join_preview_workers(self.workers.drain(..));
    }
}

impl PanelTiles {
    /// The window's hold on `panels`, composed into cells of `body`.
    #[must_use]
    pub fn new(panels: ProtocolPanels, body: egui::Vec2) -> Self {
        let dir = panels.dir.clone();
        let name = panels.name.clone();
        let confined = panels.confined;
        let mode = panels.mode;
        let mut tiles = Self::over(dir, name, Ok(panels), Some((body, mode)));
        if confined {
            tiles.confine();
        }
        tiles
    }

    /// Hold the Protocol as restricted: each reload opens it from the results it carries,
    /// confined, as a Protocol nobody has trusted is opened.
    pub fn confine(&mut self) {
        if !self.confined {
            self.confined = true;
            self.mark = FolderMark::of(&self.dir, true);
        }
    }

    /// Whether the Protocol is held restricted ([`Self::confine`]).
    #[must_use]
    pub fn is_confined(&self) -> bool {
        self.confined
    }

    /// The window's hold on a Protocol in `dir` that did not open for its
    /// panels, saying `problem` until a run lets it.
    #[must_use]
    pub fn unopened(dir: PathBuf, problem: OpenProblem) -> Self {
        let name = arc::spec::Manifest::load(&dir)
            .map(|m| m.name)
            .unwrap_or_else(|_| dir.display().to_string());
        Self::over(dir, name, Err(problem), None)
    }

    fn over(
        dir: PathBuf,
        name: String,
        state: Result<ProtocolPanels, OpenProblem>,
        composed_at: Option<(egui::Vec2, Mode)>,
    ) -> Self {
        let mark = FolderMark::of(&dir, false);
        Self {
            dir,
            name,
            state,
            composed_at,
            pending: None,
            generation: 0,
            rasters: Vec::new(),
            selected: None,
            drawn: Vec::new(),
            mark,
            last_check: Some(Instant::now()),
            last_load: Instant::now(),
            locked_retry: false,
            locked_retry_every: LOCKED_RETRY_EVERY,
            confined: false,
            stale: false,
            reloading: None,
            workers: Vec::new(),
        }
    }

    /// The Protocol folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The Protocol's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The loaded panels, when the Protocol opened for them.
    #[must_use]
    pub fn panels(&self) -> Option<&ProtocolPanels> {
        self.state.as_ref().ok()
    }

    /// Why the Protocol did not open for its panels, when it did not.
    #[must_use]
    pub fn problem(&self) -> Option<&OpenProblem> {
        self.state.as_ref().err()
    }

    /// The tile open as the chart document, when one is.
    #[must_use]
    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Mark the tile at `index` as the one open as the chart document, or none.
    ///
    /// Opening a tile cancels any background reload so the snapshot the open
    /// chart reads is not replaced under it, and marks the gallery stale so
    /// returning reloads what was cancelled.
    pub fn select(&mut self, index: Option<usize>) {
        if index.is_some() && self.reloading.take().is_some() {
            self.stale = true;
        }
        self.selected = index;
    }

    /// Whether a reload is currently running on a worker thread.
    #[must_use]
    pub fn reloading(&self) -> bool {
        self.reloading.is_some()
    }

    /// Cancel any in-flight background reload without blocking the caller.
    pub fn cancel_reload(&mut self) {
        if self.reloading.take().is_some() {
            self.stale = true;
        }
    }

    /// Mark the gallery's held tiles stale (for example after saving an open
    /// panel file in place) so returning to the gallery triggers a reload.
    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Whether the gallery's held tiles are out of date relative to the
    /// Protocol folder or `mode` and need a background reload on return.
    #[must_use]
    pub fn needs_reload(&self, mode: Mode) -> bool {
        if self.stale
            || self.locked_retry
            || self.state.is_err()
            || self.composed_at.is_none_or(|(_, m)| m != mode)
        {
            return true;
        }
        FolderMark::of(&self.dir, self.confined) != self.mark
    }

    /// The tiles the last frame drew, in file-name order. Empty while a tile is
    /// open as the chart document, and while the Protocol is not open.
    #[must_use]
    pub fn drawn(&self) -> &[TileDrawn] {
        &self.drawn
    }

    /// The raster slots the tiles hold, for the window's sweep to keep.
    pub fn raster_keys(&self) -> impl Iterator<Item = PaneKey> + '_ {
        let drew = |i: usize| {
            self.panels()
                .and_then(|p| p.tiles.get(i))
                .is_some_and(|t| t.outcome.is_ok())
        };
        self.rasters
            .iter()
            .enumerate()
            .filter(move |(i, r)| r.is_some() && drew(*i))
            .map(|(i, _)| tile_key(i))
    }

    /// `self`, with a reload a run's lock refused tried again after `every`
    /// rather than [`LOCKED_RETRY_EVERY`]: how a test reaches the retry without
    /// waiting out the real interval.
    #[must_use]
    pub fn with_locked_retry_every(mut self, every: Duration) -> Self {
        self.locked_retry_every = every;
        self
    }

    /// Whether the Protocol's newest run is not the one the tiles were drawn
    /// from, looked at no more often than [`RUN_CHECK_EVERY`].
    ///
    /// A Protocol the run held locked is tried again when the folder changes,
    /// and otherwise once per [`LOCKED_RETRY_EVERY`]: the listing may already
    /// have held the run's record when the run still held the database. One
    /// that did not open for another reason is tried again whenever its run
    /// records, its manifest or its panel files change: an agent adding the
    /// first panel, or a run made outside the window, is what opens it. Open
    /// tiles are drawn again when a panel file is added, removed or written,
    /// or the manifest is written, as well as when a newer run lands.
    pub fn reload_due(&mut self) -> bool {
        let locked = self.locked_retry || matches!(self.state, Err(OpenProblem::Locked { .. }));
        if self.stale && !locked {
            return true;
        }
        if self
            .last_check
            .is_some_and(|at| at.elapsed() < RUN_CHECK_EVERY)
        {
            return false;
        }
        self.last_check = Some(Instant::now());
        if locked && self.last_load.elapsed() >= self.locked_retry_every {
            return true;
        }
        let mark = FolderMark::of(&self.dir, self.confined);
        if mark == self.mark {
            return false;
        }
        // Left for `reload` to record, from before its own load: a check that
        // does not reload takes the new mark as seen below.
        if self.state.is_err() || mark.sources != self.mark.sources {
            return true;
        }
        // Only the run listing moved: a run the tiles already show, or a
        // newer one.
        self.mark = mark;
        let newest = arc::spec::run_tables(&self.dir, None)
            .ok()
            .map(|run| run.run_id);
        let drawn = self.panels().and_then(|p| p.run_id.clone());
        newest.is_some() && newest != drawn
    }

    /// Open the Protocol again synchronously, from its newest run, composing
    /// the tiles at the size and mode they were last composed at. Answers
    /// whether the rails should read the Protocol again: the run the tiles are
    /// drawn from, or whether they opened at all, changed; the manifest the
    /// rails read its steps from was written; or they still did not open, for a
    /// reason other than a run holding the database, and [`Self::reload_due`]
    /// opened them again because the folder changed, whose run records or
    /// manifest the rails read. A panel file alone leaves the rails as they
    /// are.
    ///
    /// Open tiles whose reload finds the database held by a run keep what they
    /// draw, answer `false`, and stay due, so the change is read once the run
    /// is done (`a_reload_under_a_runs_lock_keeps_the_tiles_and_tries_again`).
    pub fn reload(&mut self) -> bool {
        self.reloading = None;
        let mode = self.composed_at.map_or(Mode::Light, |(_, mode)| mode);
        let job = self.prepare_reload(mode);
        let reloaded = run_reload(job, &ReloadCancel::default());
        self.apply_reload(reloaded)
    }

    /// Start reloading the Protocol on a worker thread in `mode`, waking the
    /// window via `wake` when the load finishes.
    ///
    /// If a reload is already running, it is interrupted and a fresh reload is
    /// queued to start as soon as it yields, so at most one worker reads the
    /// database at a time.
    pub fn begin_reload(&mut self, mode: Mode, wake: impl Fn() + Send + Sync + 'static) {
        self.begin_reload_for(mode, true, wake);
    }

    /// [`Self::begin_reload`], controlling whether the landed reload asks the
    /// window to refresh its Protocol rails (`false` when the caller already
    /// refreshed the rails and settled the run log).
    pub(crate) fn begin_reload_for(
        &mut self,
        mode: Mode,
        refresh_rails: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) {
        if let Some(pending) = self.reloading.as_mut() {
            pending.again = Some((mode, refresh_rails));
            pending.cancel.cancel();
            return;
        }
        let job = self.prepare_reload(mode);
        let fallback = job.clone();
        let cancel = ReloadCancel::default();
        let worker_cancel = cancel.clone();
        let (send, answer) = mpsc::channel();
        let worker_send = send.clone();
        let wake = Arc::new(wake);
        let worker_wake = Arc::clone(&wake);
        let spawned = std::thread::Builder::new()
            .name("panel-tiles".to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || {
                // Wake the window however the reload ends (including a panic),
                // after dropping `send` so the next frame sees the closed channel.
                struct Wake(Arc<dyn Fn() + Send + Sync>);
                impl Drop for Wake {
                    fn drop(&mut self) {
                        (self.0)();
                    }
                }
                let _wake = Wake(worker_wake);
                let send = worker_send;
                let reloaded = run_reload(job, &worker_cancel);
                let _ = send.send(reloaded);
            });
        match spawned {
            Ok(worker) => {
                self.workers.retain(|w| !w.is_finished());
                self.workers.push(worker);
            }
            Err(e) => {
                eprintln!(
                    "warning: {}: reloading panels on the window's thread: {e}",
                    self.dir.display()
                );
                let reloaded = run_reload(fallback, &ReloadCancel::default());
                let _ = send.send(reloaded);
                wake();
            }
        }
        // Drop the local sender so `answer` disconnects if the worker panics.
        drop(send);
        self.reloading = Some(PendingReload {
            answer,
            cancel,
            refresh_rails,
            again: None,
        });
    }

    /// Take the completed background reload if it has finished.
    ///
    /// Returns `None` while no reload is running, while the reload is still in
    /// flight, or when a superseded reload yielded and its queued follow-up
    /// reload was started. Returns `Some(refresh_rails)` once the reload lands.
    pub fn poll_reload(&mut self, wake: impl Fn() + Send + Sync + 'static) -> Option<bool> {
        let result = {
            let pending = self.reloading.as_ref()?;
            match pending.answer.try_recv() {
                Ok(reloaded) => Ok(reloaded),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err(()),
            }
        };
        let pending = self.reloading.take()?;
        if let Some((next_mode, next_refresh)) = pending.again {
            self.begin_reload_for(next_mode, next_refresh, wake);
            return None;
        }
        match result {
            Ok(reloaded) => {
                let rails_moved = self.apply_reload(reloaded);
                Some(pending.refresh_rails && rails_moved)
            }
            Err(()) => {
                self.last_load = Instant::now();
                self.stale = false;
                if self.state.is_err() {
                    self.state = Err(OpenProblem::Arc(
                        "Loading the Protocol's charts stopped before it finished.".to_string(),
                    ));
                }
                Some(false)
            }
        }
    }

    fn prepare_reload(&self, mode: Mode) -> ReloadJob {
        // Marked before the load rather than after it: a file the agent writes
        // while `load` reads the folder then differs from the mark, and the
        // next check reloads for it rather than taking it as seen.
        let mark = FolderMark::of(&self.dir, self.confined);
        let manifest_moved = mark.sources.first() != self.mark.sources.first();
        let body = self
            .composed_at
            .map_or(egui::vec2(MIN_TILE_WIDTH, MIN_TILE_HEIGHT), |(b, _)| b);
        ReloadJob {
            dir: self.dir.clone(),
            body,
            mode,
            confined: self.confined,
            mark,
            manifest_moved,
        }
    }

    fn apply_reload(&mut self, reloaded: Reloaded) -> bool {
        let Reloaded {
            loaded,
            body,
            mode,
            mark,
            manifest_moved,
        } = reloaded;
        let before = (
            self.state.is_ok(),
            self.panels().and_then(|p| p.run_id.clone()),
        );
        self.last_load = Instant::now();
        // Open tiles that meet a run holding the database keep drawing what
        // they drew, and the mark is left where it was. The listing-only check
        // in `reload_due` records a new run's mark before this runs, so the
        // retry is held as a flag as well: it fires once per
        // `locked_retry_every` until a reload gets past the lock.
        if self.state.is_ok() && matches!(loaded, Err(OpenProblem::Locked { .. })) {
            self.locked_retry = true;
            self.stale = false;
            return false;
        }
        self.locked_retry = false;
        self.stale = false;
        self.state = loaded;
        // The rasters were of the tiles that were; the sweep frees their slots.
        self.rasters.clear();
        if let Ok(panels) = &self.state {
            self.name = panels.name.clone();
            self.composed_at = Some((body, mode));
        }
        self.mark = mark;
        self.generation += 1;
        self.selected = None;
        let still_shut = matches!(&self.state, Err(p) if !matches!(p, OpenProblem::Locked { .. }));
        still_shut
            || manifest_moved
            || before
                != (
                    self.state.is_ok(),
                    self.panels().and_then(|p| p.run_id.clone()),
                )
    }

    /// Draw the tiles across `area`, or the Protocol's problem when it did not
    /// open, and say what the reader asked for.
    ///
    /// `host` rasters each chart into a slot of its own; a window with no
    /// device behind it lays the tiles out and draws their words, and leaves
    /// the charts' boxes empty.
    ///
    /// `running` is `Some` while the window runs this Protocol, holding the
    /// URLs the run fetches: a Protocol with no tables yet then says it is
    /// running, and what it is fetching from where, in place of saying it
    /// has not run and offering a Run
    /// (`a_running_start_says_what_it_fetches_and_offers_no_run`).
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        area: egui::Rect,
        host: Option<&mut EguiCanvasHost>,
        running: Option<&[String]>,
        mode: Mode,
    ) -> Option<TilesAction> {
        self.drawn.clear();
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(area)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.shrink_clip_rect(area);
        if self.state.is_err() {
            return self.problem_ui(&mut child, running, mode);
        }
        let count = self.panels().map_or(0, |p| p.tiles.len());
        let width = area.width() - scrollbar_room();
        let cells = tile_rects(width, area.height(), count);
        let first = cells.first()?;
        self.compose_for(body_of(*first).size(), mode, ui.ctx());
        let content = cells
            .iter()
            .fold(egui::Rect::NOTHING, |all, cell| all.union(*cell));
        let ppp = ui.ctx().pixels_per_point();
        let mut host = host;
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("panel-tiles")
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                let (space, _) = ui
                    .allocate_exact_size(egui::vec2(width, content.height()), egui::Sense::hover());
                let origin = space.min.to_vec2();
                for (index, cell) in cells.iter().enumerate() {
                    let rect = cell.translate(origin);
                    if let Some(picked) =
                        self.tile_ui(ui, index, rect, host.as_deref_mut(), ppp, mode)
                    {
                        action = Some(picked);
                    }
                }
            });
        action
    }

    /// Compose the tiles into cells of `body` in `mode`, when that is not
    /// what they were composed at: at once for a change of mode or the first
    /// frame's size, and once a new size has held for [`RESIZE_SETTLE`].
    fn compose_for(&mut self, body: egui::Vec2, mode: Mode, ctx: &egui::Context) {
        let Some((at, was)) = self.composed_at else {
            self.recompose(body, mode);
            return;
        };
        let same_size = (at - body).abs().max_elem() <= 1.0;
        if same_size && was == mode {
            self.pending = None;
            return;
        }
        let first = self.generation == 0 && self.pending.is_none();
        if was != mode || first {
            self.recompose(body, mode);
            return;
        }
        match self.pending {
            Some((size, since)) if (size - body).abs().max_elem() <= 1.0 => {
                if since.elapsed() >= RESIZE_SETTLE {
                    self.recompose(body, mode);
                } else {
                    ctx.request_repaint_after(RESIZE_SETTLE);
                }
            }
            _ => {
                self.pending = Some((body, Instant::now()));
                ctx.request_repaint_after(RESIZE_SETTLE);
            }
        }
    }

    fn recompose(&mut self, body: egui::Vec2, mode: Mode) {
        if let Ok(panels) = &mut self.state {
            panels.compose_tiles_at(viewport(body), mode);
        }
        self.composed_at = Some((body, mode));
        self.pending = None;
        self.generation += 1;
    }

    fn tile_ui(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        rect: egui::Rect,
        host: Option<&mut EguiCanvasHost>,
        ppp: f32,
        mode: Mode,
    ) -> Option<TilesAction> {
        let generation = self.generation;
        let panels = self.state.as_ref().ok()?;
        let tile = panels.tiles.get(index)?;
        let subject = Subject::new(
            panel_name(&tile.file),
            Icon("chart-bar"),
            BindingContext::Workspace,
        );
        let about = panel_about(&tile.file);
        let mut frame = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        frame.shrink_clip_rect(rect.intersect(ui.clip_rect()));
        let mut body_ui = chrome::pane_frame(&mut frame, &subject, true, mode);
        let body = body_ui.max_rect();
        let sem = semantic(mode.is_dark());
        let drew = tile.outcome.is_ok();
        self.drawn.push(TileDrawn {
            file: tile.file.clone(),
            rect,
            body,
            drew,
            chart: None,
        });
        match &tile.outcome {
            Ok(composed) => {
                let size = egui::vec2(composed.width as f32, composed.height as f32);
                // A chart with notes (its colours repeat, a mark sets an option
                // nothing draws) says them above itself, in the band it was
                // composed to leave: the lines a headless export prints.
                // The band the composition left room for, kept beside it, so the
                // chart lands where it was composed to sit even while a resize
                // waits for the next composition.
                let band = &tile.notes;
                let top = band.height() as f32;
                let page = egui::Rect::from_min_size(body.min + egui::vec2(0.0, top), size);
                self.drawn.last_mut().expect("pushed above").chart = Some(page);
                for (i, note) in band.lines.iter().enumerate() {
                    // At most two lines each, cut with an ellipsis, so a note
                    // stays inside its share of the band however narrow the
                    // tile is.
                    let mut job = egui::text::LayoutJob::single_section(
                        note.clone(),
                        egui::TextFormat::simple(ui_font(), chrome::colour(sem.text.secondary)),
                    );
                    job.wrap.max_width = body.width();
                    job.wrap.max_rows = 2;
                    let galley = body_ui.painter().layout_job(job);
                    body_ui.painter().galley(
                        body.min + egui::vec2(0.0, NOTE_HEIGHT as f32 * i as f32),
                        galley,
                        chrome::colour(sem.text.secondary),
                    );
                }
                if let Some(host) = host {
                    let dev = PixelSize {
                        width: (size.x * ppp).round().max(1.0) as u32,
                        height: (size.y * ppp).round().max(1.0) as u32,
                    };
                    if self.rasters.len() <= index {
                        self.rasters.resize(index + 1, None);
                    }
                    let stale = self.rasters[index].is_none_or(|r| {
                        r.dev_width != dev.width
                            || r.dev_height != dev.height
                            || r.dark != mode.is_dark()
                            || r.generation != generation
                    });
                    if stale {
                        let base = Color::from_token(sem.surfaces.raised);
                        let mut scaled = vello::Scene::new();
                        scaled.append(&composed.scene, Some(kurbo::Affine::scale(f64::from(ppp))));
                        let texture = host.present_keyed(tile_key(index), &scaled, dev, base);
                        self.rasters[index] = Some(Raster {
                            dev_width: dev.width,
                            dev_height: dev.height,
                            dark: mode.is_dark(),
                            generation,
                            texture,
                        });
                    }
                    if let Some(raster) = self.rasters[index] {
                        body_ui.painter().image(
                            raster.texture,
                            page,
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                }
                // The legends, where the layout put them beside or under the
                // plot, drawn as the chart pane draws them: a legend is egui's
                // ink over the page, not part of the raster.
                crate::legend::draw_right(&body_ui, page.min, composed);
                crate::legend::draw_below(&body_ui, page.min, composed, composed.mode);
                crate::legend::draw_page_legends(&body_ui, page.min, composed);
                let response = ui
                    .interact(
                        rect.intersect(ui.clip_rect()),
                        ui.id().with(("panel-tile", index)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if band.cut {
                        format!(
                            "{about}\nClick to open this chart\n\n{}",
                            composed.diagnostics.notes().join("\n")
                        )
                    } else {
                        format!("{about}\nClick to open this chart")
                    });
                response.clicked().then_some(TilesAction::Open(index))
            }
            Err(problems) => {
                problems_ui(&mut body_ui, tile.title.as_deref(), problems, mode);
                let _ = ui
                    .interact(
                        rect.intersect(ui.clip_rect()),
                        ui.id().with(("panel-tile", index)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(about);
                // A tile that drew before and holds problems now gives its
                // raster slot back.
                if let Some(slot) = self.rasters.get_mut(index) {
                    *slot = None;
                }
                None
            }
        }
    }

    /// The canvas-wide state of a Protocol that did not open: what is wrong,
    /// and a Run when what is wrong is that it has not run. While `running`,
    /// the run the window has under way, with no Run: whatever kept the
    /// panels from opening is the run's to answer.
    fn problem_ui(
        &self,
        ui: &mut egui::Ui,
        running: Option<&[String]>,
        mode: Mode,
    ) -> Option<TilesAction> {
        let problem = self.problem()?;
        // What is said in place of the tiles stands on a sheet, as any content does: each tile
        // brings its own, and there is none here.
        chrome::sheet(ui.painter(), ui.max_rect(), mode);
        if let Some(fetching) = running {
            chrome::empty_state(
                ui,
                &EmptyState::new(Icon("chart-bar"), RUNNING_TITLE, running_body(fetching)),
                mode,
            );
            return None;
        }
        if self.reloading() {
            chrome::empty_state(
                ui,
                &EmptyState::new(Icon("chart-bar"), LOADING_TITLE, LOADING_BODY),
                mode,
            );
            return None;
        }
        let not_run = matches!(problem, OpenProblem::NotRun { .. });
        let mut empty = EmptyState::new(
            Icon("chart-bar"),
            if not_run {
                "This Protocol has not run yet"
            } else {
                "This Protocol's charts cannot be shown"
            },
            problem.message(),
        );
        if not_run {
            empty = empty.with_next(Affordance::new("Run", Verb::new(RUN_VERB)));
        }
        let drawn = chrome::empty_state(ui, &empty, mode);
        match drawn.activated {
            Some(brightfield_workbench::subject::Action::Verb(_)) => Some(TilesAction::Run),
            _ => None,
        }
    }
}

/// What the tiles of a Protocol say while the window's run of it is under
/// way and it has no tables yet.
pub const RUNNING_TITLE: &str = "Running this Protocol\u{2026}";

/// What unopened tiles say while a worker reads the Protocol's tables and
/// composes its panels after a run or folder change.
pub const LOADING_TITLE: &str = "Loading charts\u{2026}";

/// The line under [`LOADING_TITLE`].
pub const LOADING_BODY: &str = "Reading the tables this Protocol's charts use\u{2026}";

/// The line under [`RUNNING_TITLE`]: what the run fetches and from where, or,
/// for a Protocol with no `http_fetch` step, what it is making.
#[must_use]
pub fn running_body(fetching: &[String]) -> String {
    if fetching.is_empty() {
        "Creating the tables its charts use\u{2026}".to_string()
    } else {
        format!("Fetching {} over the network\u{2026}", fetching.join(", "))
    }
}

/// A panel's name as the window shows it: its file name without `.yaml`.
#[must_use]
pub fn panel_name(file: &Path) -> String {
    file.file_stem().map_or_else(
        || file.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// What a panel is, for its tooltip: its path in the Protocol and its kind.
#[must_use]
pub fn panel_about(file: &Path) -> String {
    format!("{} \u{b7} Mosaic spec", file.display())
}

/// The header the window draws above a document opened from another view: the
/// way back, as a control at its left reading `back_label` (hovered, it says
/// `back_hover`), and the name of what is `showing` (hovered, `about`, when
/// given). Answers whether the way back was taken. A tile open as the chart
/// draws it with "Gallery" and the panel's name; rows opened in the grid
/// from the model pane draw it with "Model" and what the rows are.
pub fn back_band(
    ui: &mut egui::Ui,
    band: egui::Rect,
    back_label: &str,
    back_hover: &str,
    showing: &str,
    about: Option<&str>,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    // The head of the sheet the document under it stands on, in the sheet's tone.
    chrome::sheet_head(ui.painter(), band, mode);
    ui.painter().line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band.shrink2(egui::vec2(spacing::SPACE_3, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.shrink_clip_rect(band);
    let back = child
        .button(
            egui::RichText::new(back_label)
                .font(ui_font())
                .color(chrome::colour(sem.text.primary)),
        )
        .on_hover_text(back_hover);
    child.add_space(spacing::SPACE_4);
    let name = child.label(
        egui::RichText::new(showing)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    if let Some(about) = about {
        name.on_hover_text(about);
    }
    back.clicked()
}

/// The height [`back_band`] takes above the chart.
#[must_use]
pub fn back_band_height() -> f32 {
    chrome::header_band_height()
}

/// Each problem a tile holds, in its body: the panel's declared title when it
/// has one, then one paragraph per problem, wrapped to the tile.
fn problems_ui(ui: &mut egui::Ui, title: Option<&str>, problems: &[PanelProblem], mode: Mode) {
    let sem = semantic(mode.is_dark());
    if let Some(title) = title {
        ui.label(
            egui::RichText::new(title)
                .font(ui_font())
                .color(chrome::colour(sem.text.primary)),
        );
        ui.add_space(spacing::SPACE_2);
    }
    ui.label(
        egui::RichText::new("This chart cannot be shown:")
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
    for problem in problems {
        ui.add_space(spacing::SPACE_2);
        ui.add(
            egui::Label::new(
                egui::RichText::new(problem.message())
                    .font(ui_font())
                    .color(chrome::colour(sem.text.primary)),
            )
            .wrap(),
        );
    }
}

/// The cells `count` tiles stand in across a canvas `width` wide and `height`
/// tall, relative to its top left, in file-name order: as many to a row as fit
/// at [`MIN_TILE_WIDTH`] (at least one), the rows sharing the height, and each
/// at least [`MIN_TILE_HEIGHT`] tall. Every cell is the same size, and no two
/// overlap. The cells may reach below `height`; the canvas scrolls them.
#[must_use]
pub fn tile_rects(width: f32, height: f32, count: usize) -> Vec<egui::Rect> {
    if count == 0 || width <= 0.0 {
        return Vec::new();
    }
    let fit = ((width + TILE_GAP) / (MIN_TILE_WIDTH + TILE_GAP)).floor();
    let columns = (fit.max(1.0) as usize).min(count);
    let rows = count.div_ceil(columns);
    let cell_w = (width - TILE_GAP * (columns as f32 - 1.0)) / columns as f32;
    let cell_h = ((height - TILE_GAP * (rows as f32 - 1.0)) / rows as f32).max(MIN_TILE_HEIGHT);
    (0..count)
        .map(|i| {
            let (row, column) = (i / columns, i % columns);
            egui::Rect::from_min_size(
                egui::pos2(
                    column as f32 * (cell_w + TILE_GAP),
                    row as f32 * (cell_h + TILE_GAP),
                ),
                egui::vec2(cell_w, cell_h),
            )
        })
        .collect()
}

/// The box a chart is composed into inside a tile `cell`: below the header
/// band and inside the pane's inset, as [`chrome::pane_frame`] lays it.
#[must_use]
pub fn body_of(cell: egui::Rect) -> egui::Rect {
    let mut body = cell;
    body.min.y += chrome::header_band_height();
    body.shrink(chrome::pane_content_inset())
}

/// The cell body every tile of `count` is composed into on a canvas of
/// `canvas`: what a boot composes at before the window has drawn a frame.
#[must_use]
pub fn body_for_canvas(canvas: egui::Vec2, count: usize) -> egui::Vec2 {
    tile_rects(canvas.x - scrollbar_room(), canvas.y, count)
        .first()
        .map_or(egui::vec2(MIN_TILE_WIDTH, MIN_TILE_HEIGHT), |cell| {
            body_of(*cell).size()
        })
}

/// The composer's box for a cell body of `size`.
#[must_use]
pub fn viewport(size: egui::Vec2) -> Rect {
    Rect::new(
        0.0,
        0.0,
        f64::from(size.x.max(1.0)),
        f64::from(size.y.max(1.0)),
    )
}

/// The width kept at the canvas's right for the scroll bar, so a canvas that
/// scrolls does not lay its tiles under it.
fn scrollbar_room() -> f32 {
    spacing::SPACE_3
}

/// The raster slot key of the tile at `index`. The names are made once per
/// index and kept for the process, a few bytes per tile ever drawn.
fn tile_key(index: usize) -> PaneKey {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    while names.len() <= index {
        let name = format!("panel-tile-{}", names.len());
        names.push(Box::leak(name.into_boxed_str()));
    }
    PaneKey::new(ItemId::new(names[index]))
}

/// What the Protocol's run records folder ([`crate::run::runs_dir`]) holds now.
fn run_mark(dir: &Path) -> RunMark {
    let entries = std::fs::read_dir(crate::run::runs_dir(dir)).ok()?;
    let mut count = 0;
    let mut newest: Option<SystemTime> = None;
    for entry in entries.flatten() {
        count += 1;
        let modified = entry.metadata().and_then(|m| m.modified()).ok();
        newest = newest.max(modified);
    }
    Some((count, newest))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Protocol whose panels did not open says so on a sheet over the whole of its area, in
    /// light and in dark, where the tiles would each have brought their own.
    #[test]
    fn a_protocol_that_did_not_open_says_so_on_a_sheet() {
        let area = egui::Rect::from_min_size(egui::pos2(20.0, 40.0), egui::vec2(600.0, 400.0));
        for mode in [Mode::Light, Mode::Dark] {
            let dir = std::env::temp_dir().join("bf-no-such-protocol");
            let mut tiles = PanelTiles::unopened(dir.clone(), OpenProblem::NotRun { dir });
            let ctx = egui::Context::default();
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let _ = tiles.ui(ui, area, None, None, mode);
            });
            let raised = chrome::colour(semantic(mode.is_dark()).surfaces.raised);
            let sheet = out.shapes.iter().any(|clipped| {
                matches!(
                    &clipped.shape,
                    egui::Shape::Rect(rect) if rect.rect == area && rect.fill == raised
                )
            });
            assert!(
                sheet,
                "no sheet of the raised tone covers {area:?} in {mode:?}"
            );
        }
    }

    #[test]
    fn tiles_are_equal_and_never_overlap() {
        for count in 1..=7 {
            for (w, h) in [
                (700.0, 500.0),
                (1200.0, 700.0),
                (400.0, 300.0),
                (2000.0, 1200.0),
            ] {
                let cells = tile_rects(w, h, count);
                assert_eq!(cells.len(), count);
                for (i, a) in cells.iter().enumerate() {
                    assert!(a.width() > 0.0 && a.height() >= MIN_TILE_HEIGHT);
                    assert!(a.right() <= w + 0.01, "{a:?} is past {w}");
                    // Equal to within rounding: each rect's size is taken
                    // back out of its own corners.
                    assert!((a.size() - cells[0].size()).abs().max_elem() < 0.01);
                    for b in &cells[i + 1..] {
                        assert!(!a.intersects(*b), "{a:?} overlaps {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_tile_is_never_narrower_than_the_minimum_unless_the_canvas_is() {
        let cells = tile_rects(1100.0, 600.0, 2);
        assert_eq!(cells.len(), 2);
        assert!(cells[0].width() >= MIN_TILE_WIDTH);
        assert_eq!(cells[0].top(), cells[1].top(), "two fit side by side");
        let narrow = tile_rects(700.0, 600.0, 2);
        assert!(narrow[1].top() > narrow[0].bottom(), "one to a row");
    }
}

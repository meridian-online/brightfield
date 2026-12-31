//! A dashboard's panel tiles: the hold a boot makes on a Protocol's panels, opening a tile over
//! the grid and going back to the tiles, saving the open panel to its file, and reading the
//! Protocol and its panels again after a reload or a run.

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use brightfield_workbench::activity::Activity;
use brightfield_workbench::arrangement;
use brightfield_workbench::channel::BAND_HEIGHT;
use brightfield_workbench::chrome;
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::app::MIN_CHART_EXTENT;
use crate::panel_tiles::PanelTiles;
use crate::pipeline::{Composed, LiveDashboard};
use crate::protocol::ProtocolInputs;
use crate::protocol_panels::{OpenProblem, ProtocolPanels};

use super::{boot_tile_body, MeridianApp};

/// The notice that unsaved edits stopped a move among the panels.
pub(super) const PANEL_UNSAVED: &str = "panel-unsaved";

/// Result handed back by the panel tile loader worker thread.
type LoadedPanelTile = Result<(LiveDashboard, Composed), String>;

/// A panel tile currently loading its live dashboard on a worker thread.
struct PendingPanelTile {
    dir: PathBuf,
    index: usize,
    file: PathBuf,
    tables: Vec<String>,
    answer: mpsc::Receiver<LoadedPanelTile>,
}

/// Manages off-UI-thread panel tile opens so switching into a tile never blocks
/// the window thread on DuckDB queries, and joins any spawned workers on drop.
#[derive(Default)]
pub(super) struct PanelTileOpener {
    pending: Option<PendingPanelTile>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for PanelTileOpener {
    fn drop(&mut self) {
        self.pending = None;
        crate::data_grid::join_preview_workers(self.workers.drain(..));
    }
}

impl PanelTileOpener {
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn cancel(&mut self) -> bool {
        self.pending.take().is_some()
    }

    fn start(&mut self, pending: PendingPanelTile, worker: std::thread::JoinHandle<()>) {
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(worker);
        self.pending = Some(pending);
    }

    fn poll(&mut self) -> Option<(PendingPanelTile, LoadedPanelTile)> {
        let result = match self.pending.as_ref()?.answer.try_recv() {
            Ok(loaded) => loaded,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Loading the chart stopped before it finished.".to_string())
            }
        };
        let pending = self.pending.take()?;
        Some((pending, result))
    }
}

/// Outcome of attempting to open a panel tile beside its grid.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelOpenOutcome {
    /// The tile loaded live and replaced the canvas.
    Opened,
    /// Uncommitted edits could not be preserved in Versions, so the transition
    /// stayed put.
    RefusedUnsaved,
    /// The requested tile did not exist or failed to load live.
    Failed,
}

/// The Protocol in `dir` as its rails read it: its steps and the tables they
/// make, read through arc ([`crate::protocol::load_protocol_through_arc`]),
/// with its newest run record adopted so its steps read as run. When arc
/// refuses the manifest, returns empty steps carrying arc's refusal in
/// [`ProtocolInputs::reading_refused`] so the window raises a warning banner
/// while keeping the panels open.
pub(super) fn agent_protocol_inputs(dir: &std::path::Path) -> ProtocolInputs {
    let duckdb = crate::run::reading_duckdb();
    crate::protocol::load_protocol_through_arc(dir, duckdb.as_deref()).unwrap_or_else(|e| {
        eprintln!(
            "{}: the Protocol's steps could not be laid out: {e}",
            dir.join(arc::spec::MANIFEST_FILENAME).display()
        );
        let mut inputs = ProtocolInputs::empty();
        inputs.reading_refused = Some(e);
        inputs
    })
}

/// The window's hold on the panels a boot opened, when it opened any.
pub(super) fn panel_tiles_of(
    panels: Option<ProtocolPanels>,
    problem: Option<(PathBuf, OpenProblem)>,
) -> Option<PanelTiles> {
    match (panels, problem) {
        (Some(panels), _) => {
            let body = boot_tile_body(panels.tiles.len());
            Some(PanelTiles::new(panels, body))
        }
        (None, Some((dir, problem))) => Some(PanelTiles::unopened(dir, problem)),
        (None, None) => None,
    }
}

impl MeridianApp {
    /// **Save the Protocol panel open from its tile, to its own file**:
    /// `None` when no tile is open, so [`Self::save_protocol`] goes on to the
    /// Protocol Brightfield writes.
    ///
    /// The edits held since the tile opened are placed into the panel file's
    /// text and written through [`crate::app::ChartDoc::save_chart_at`], which takes out
    /// the snapshot's table entries the tile was drawn with; a version is
    /// recorded as for Brightfield's own chart file.
    pub(super) fn save_panel_tile(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<Result<PathBuf, String>> {
        let file = self.open_tile_path()?;
        let saved = self.charts.doc.save_chart_at(&file, self.history.as_ref());
        let said = self.say_chart_saved(saved).map(|()| {
            if let Some(tiles) = self.tiles.as_mut() {
                tiles.mark_stale();
            }
            let name = file.file_name().map_or_else(
                || file.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.toasts
                .push(Toast::new(Severity::Success, format!("Saved {name}")));
            file
        });
        ctx.request_repaint();
        Some(said)
    }

    /// Keep uncommitted edits in Versions history before a panel-tile
    /// transition; refuses with a warning banner and returns `false` only if
    /// Versions cannot record them.
    fn keep_unsaved_for_panel_transition(&mut self, action: &str) -> bool {
        let banner = NotificationId::new(PANEL_UNSAVED);
        if self.has_evictable_chart_or_editor_work() {
            if let Err(why) = self.keep_unsaved_chart_and_editor() {
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Warning,
                        "Could not keep unsaved edits in Versions",
                    )
                    .body(super::closing::unsaved_not_kept_words(&why, action))
                    .actions(super::closing::unsaved_actions()),
                );
                return false;
            }
            self.drop_evictable_editor_buffer();
        }
        self.notifications.dismiss(banner);
        true
    }

    /// Deselect an open panel tile, keeping any uncommitted edits in Versions
    /// history; raises a warning banner and returns `false` only if Versions
    /// cannot record them.
    pub(super) fn deselect_panel_tile_cleanly(&mut self) -> bool {
        self.drop_panel_tile_open();
        if self.tiles.as_ref().and_then(PanelTiles::selected).is_none() {
            return true;
        }
        if !self.keep_unsaved_for_panel_transition("leaving the chart") {
            return false;
        }
        self.open_chart(Composed::empty());
        self.landing_reload = None;
        if let Some(tiles) = self.tiles.as_mut() {
            tiles.select(None);
        }
        self.documents_changed_within();
        true
    }

    /// Deselect an open panel tile before entering a standalone table Grid,
    /// remembering which tile was open so returning to panels restores it.
    pub(super) fn prepare_leave_panel_for_grid(&mut self) -> bool {
        let open_index = self.tiles.as_ref().and_then(PanelTiles::selected);
        if !self.deselect_panel_tile_cleanly() {
            return false;
        }
        if let Some(index) = open_index {
            self.panel_before_grid = Some(index);
        }
        true
    }

    /// Return from a standalone table Grid or workflow Graph over a panel-tile
    /// Protocol back to the panel that was open (or the All Panels gallery).
    pub(super) fn return_to_panel_from_grid(&mut self, ctx: Option<&egui::Context>) -> bool {
        if self.tiles.is_none() {
            return false;
        }
        if matches!(self.canvas_holds, super::CanvasHolds::Chart)
            && self
                .tiles
                .as_ref()
                .is_some_and(|tiles| tiles.selected().is_some())
        {
            return true;
        }
        if self.protocol.doc.model.source().is_some() {
            if !self.keep_unsaved_for_panel_transition("returning to the chart") {
                return false;
            }
            self.run_table_copy = None;
            self.moved = None;
            self.table_sessions.drop_all();
            self.refresh_agent_protocol();
            self.open_chart(Composed::empty());
            self.graph_reached_from = None;
            self.canvas_holds = super::CanvasHolds::Chart;
            if let Some(index) = self.panel_before_grid.take() {
                if self.open_panel_with_grid_with(index, ctx) {
                    if let Some(ctx) = ctx {
                        ctx.request_repaint();
                    }
                    return true;
                }
            }
            self.documents_changed_within();
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
            return true;
        }
        // When no standalone table source is held (`source()` is `None`), a
        // remembered panel opens directly so `open_panel_with_grid_outcome_with`
        // validates the tile and preserves any unsaved work once before
        // mutating `panel_before_grid` or `canvas_holds`. If the remembered
        // tile can no longer open, clear `panel_before_grid` and fall back to
        // the panel gallery; stay put only when Versions refuses.
        if let Some(index) = self.panel_before_grid {
            match self.open_panel_with_grid_outcome_with(index, self.opens_on_a_worker, ctx) {
                PanelOpenOutcome::Opened => {
                    // When the tile open runs on a worker, switch the canvas
                    // off the Grid/Graph/Report immediately and clear
                    // `panel_before_grid` so a worker failure falls back cleanly
                    // to the gallery rather than stranding the user on the old
                    // view with a stale remembered index.
                    if self.panel_tile_opening() {
                        self.notifications
                            .dismiss(NotificationId::new(PANEL_UNSAVED));
                        self.panel_before_grid = None;
                        self.graph_reached_from = None;
                        self.canvas_holds = super::CanvasHolds::Chart;
                    }
                    if let Some(ctx) = ctx {
                        ctx.request_repaint();
                    }
                    return true;
                }
                PanelOpenOutcome::RefusedUnsaved => return false,
                PanelOpenOutcome::Failed => {
                    self.panel_before_grid = None;
                }
            }
        }
        self.notifications
            .dismiss(NotificationId::new(PANEL_UNSAVED));
        self.graph_reached_from = None;
        self.canvas_holds = super::CanvasHolds::Chart;
        self.documents_changed_within();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
        true
    }

    /// **Esc goes back from a panel open from its tile, a Report preview, a
    /// standalone table Grid, or a Graph over panel tiles with no open escape
    /// target** (no focused filter search, no active filter or lineage focus,
    /// and no open Steps sheet: `!self.protocol.doc.model.has_escape_target()`)
    /// and no choice the graph is drawn round, as the next rung of the Esc
    /// ladder: an overlay, a field holding the keyboard, the shelf and a
    /// selection each take the key first. A panel left open under the graph
    /// waits for the graph
    /// (`escape_over_the_graph_of_an_open_tile_lets_go_of_the_choice_first`),
    /// and a selection on it, which the graph hides, does not hold the key.
    pub(super) fn tile_back_key(&mut self, ctx: &egui::Context) {
        let in_grid = self.model_behind_grid();
        let on_report_over_tiles =
            self.tiles.is_some() && matches!(self.canvas_holds, super::CanvasHolds::Report { .. });
        let on_grid_over_tiles =
            self.tiles.is_some() && matches!(self.canvas_holds, super::CanvasHolds::View { .. });
        let on_graph_over_tiles = self.tiles.is_some()
            && matches!(self.canvas_holds, super::CanvasHolds::Graph)
            && !self.protocol.doc.model.has_escape_target()
            && !self.protocol.doc.model.has_choice();
        let on_tile = !matches!(self.canvas_holds, super::CanvasHolds::Graph)
            && self
                .tiles
                .as_ref()
                .is_some_and(|tiles| tiles.selected().is_some());
        let open =
            in_grid || on_report_over_tiles || on_grid_over_tiles || on_graph_over_tiles || on_tile;
        // A widget that held the keyboard at the end of the last frame takes
        // this Esc as its way out: egui lets go of the focused widget on a
        // bare Esc as the frame begins, so the focus asked about below has
        // already gone by the time this runs.
        if !open
            || self.keyboard_held
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.shelf_holds_keys()
            || (self.charts.doc.selection_active() && !on_graph_over_tiles)
            || self.charts.doc.making().is_some()
            || (self.charts.doc.foot_asking().is_some() && !on_graph_over_tiles)
        {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if in_grid {
                self.back_to_model();
            } else if on_report_over_tiles {
                if self.return_to_panel_from_grid(Some(ctx)) {
                    self.report_view.reset(&self.report_worker);
                }
            } else if on_grid_over_tiles {
                self.return_to_panel_from_grid(Some(ctx));
            } else if on_graph_over_tiles {
                self.canvas_holds = self
                    .graph_reached_from
                    .take()
                    .unwrap_or(super::CanvasHolds::Chart);
            } else {
                self.back_to_panel_tiles_with(Some(ctx));
            }
            ctx.request_repaint();
        }
    }

    /// The open tile's panel file, relative to its Protocol, when one is open.
    pub(super) fn open_tile_file(&self) -> Option<PathBuf> {
        let tiles = self.tiles.as_ref()?;
        let panels = tiles.panels()?;
        Some(panels.tiles.get(tiles.selected()?)?.file.clone())
    }

    /// The panel file of the tile open as the chart document, when one is.
    pub(super) fn open_tile_path(&self) -> Option<PathBuf> {
        let tiles = self.tiles.as_ref()?;
        let panels = tiles.panels()?;
        Some(panels.dir.join(&panels.tiles.get(tiles.selected()?)?.file))
    }

    /// The window's hold on an arc Protocol's own panels, when it opened one —
    /// a test hook, and what the canvas draws while no tile is open.
    #[must_use]
    pub fn panel_tiles(&self) -> Option<&PanelTiles> {
        self.tiles.as_ref()
    }

    /// Whether the open Protocol's panel tiles are reloading on a worker thread.
    #[must_use]
    pub fn panel_tiles_reloading(&self) -> bool {
        self.tiles.as_ref().is_some_and(PanelTiles::reloading)
    }

    /// Whether a panel tile is currently loading its live dashboard on a worker
    /// thread.
    #[must_use]
    pub fn panel_tile_opening(&self) -> bool {
        self.panel_tile_opener.is_pending()
    }

    /// Drop any in-flight panel tile worker open and clear its activity token
    /// when no other chart query holds it.
    pub(super) fn drop_panel_tile_open(&mut self) {
        if self.panel_tile_opener.cancel()
            && !self.charts.doc.shelf_page_loading()
            && !self.four_square_pending()
        {
            self.charts.doc.activity.end(Activity::EngineQuery);
        }
    }

    /// The chart pane room an open full-width panel tile will occupy, derived
    /// from the last laid-out canvas region so the worker composes once at the
    /// target size rather than reflowing on the landing frame.
    fn panel_tile_target_viewport(
        &self,
        composed: &Composed,
    ) -> Option<brightfield_spec::layout::Rect> {
        let canvas = self.region_rect(arrangement::CANVAS)?;
        let inset = chrome::pane_content_inset();
        let shelf = if self.charts.shelf.enabled {
            BAND_HEIGHT
        } else {
            0.0
        };
        let toolbar = super::chart_toolbar_band(composed);
        let width = (canvas.width() - 2.0 * inset).floor().max(MIN_CHART_EXTENT);
        let height = (canvas.height()
            - crate::panel_tiles::back_band_height()
            - chrome::header_band_height()
            - 2.0 * inset
            - shelf
            - toolbar)
            .floor()
            .max(MIN_CHART_EXTENT);
        Some(brightfield_spec::layout::Rect::new(
            0.0,
            0.0,
            f64::from(width),
            f64::from(height),
        ))
    }

    /// **Open the tile at `index` full-width as the chart document**:
    /// its panel as a live dashboard over the snapshot the tiles were drawn
    /// from, so it answers a brush, a click and an axis edit as any chart
    /// does, and Save writes the panel's own file. A tile that holds problems
    /// has no chart to open.
    ///
    /// When [`Self::opening_protocols_on_a_worker`] is enabled, DuckDB loading
    /// and composition run on a worker thread and land at the head of a later
    /// frame (`poll_panel_tile_open`) so the window thread stays unblocked on a
    /// tile switch
    /// (`opening_a_panel_tile_on_a_worker_loads_async_and_unchanged_return_skips_reload`).
    ///
    /// The canvas draws the panel full-width by default (`split_open = false`),
    /// and Split (`⌘\`) toggles the live Data pane beside it. That grid lists
    /// the rows of the panel's first mark, the first table the panel's marks
    /// read, so a filter typed in the grid is checked against a table the
    /// charts read and reaches them through the panel's crossfilter selections.
    ///
    /// Callable whether or not a tile is open, and after the tiles reload: it
    /// reads only the tiles the window holds now.
    ///
    /// Answers whether the tile opened (or began opening on a worker). A panel
    /// that will not load live says why in a banner, and the tiles stay.
    pub fn open_panel_with_grid(&mut self, index: usize) -> bool {
        self.open_panel_with_grid_with(index, None)
    }

    /// [`Self::open_panel_with_grid`], waking `ctx` as soon as the worker
    /// finishes when worker mode is active.
    pub(super) fn open_panel_with_grid_with(
        &mut self,
        index: usize,
        ctx: Option<&egui::Context>,
    ) -> bool {
        self.open_panel_with_grid_outcome_with(index, self.opens_on_a_worker, ctx)
            == PanelOpenOutcome::Opened
    }

    /// Synchronous panel tile open for boot, adoption, and shipped-start
    /// landing paths that inspect or configure the opened tile immediately.
    pub(super) fn open_panel_with_grid_sync(&mut self, index: usize) -> bool {
        self.open_panel_with_grid_outcome_with(index, false, None) == PanelOpenOutcome::Opened
    }

    fn open_panel_with_grid_outcome_with(
        &mut self,
        index: usize,
        on_worker: bool,
        ctx: Option<&egui::Context>,
    ) -> PanelOpenOutcome {
        let prepared = {
            let Some(panels) = self.tiles.as_ref().and_then(PanelTiles::panels) else {
                return PanelOpenOutcome::Failed;
            };
            let Some(tile) = panels.tiles.get(index).filter(|t| t.outcome.is_ok()) else {
                return PanelOpenOutcome::Failed;
            };
            let dir = panels.dir.clone();
            let file = panels.dir.join(&tile.file);
            let file = std::path::absolute(&file).unwrap_or(file);
            let tables = crate::protocol_panels::protocol_tables(&tile.source);
            let viewport = tile
                .outcome
                .as_ref()
                .ok()
                .and_then(|composed| self.panel_tile_target_viewport(composed));
            panels
                .prepare_live_tile(index)
                .map(|job| (dir, file, tables, viewport, job))
        };
        let banner = NotificationId::new("open-panel");
        let (dir, file, tables, viewport, job) = match prepared {
            Ok(parts) => parts,
            Err(e) => {
                eprintln!("could not open the panel: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not open this chart")
                        .body(crate::app::banner_error(&e)),
                );
                return PanelOpenOutcome::Failed;
            }
        };
        let mode = self.mode;
        if on_worker {
            if self.has_evictable_chart_or_editor_work()
                && self.history.is_none()
                && !self.keep_unsaved_for_panel_transition("opening a chart")
            {
                return PanelOpenOutcome::RefusedUnsaved;
            }
            if let Some(tiles) = self.tiles.as_mut() {
                tiles.cancel_reload();
            }
            let (send, answer) = mpsc::channel();
            let worker_send = send.clone();
            let wake = ctx.cloned().map(Arc::new);
            let spawned = std::thread::Builder::new()
                .name("panel-tile-open".to_string())
                .stack_size(super::open::WORKER_STACK_BYTES)
                .spawn(move || {
                    struct Wake(Option<Arc<egui::Context>>);
                    impl Drop for Wake {
                        fn drop(&mut self) {
                            if let Some(ctx) = self.0.as_ref() {
                                ctx.request_repaint();
                            }
                        }
                    }
                    let _wake = Wake(wake);
                    let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        job.load(viewport, mode)
                    }))
                    .unwrap_or_else(|_| Err("Could not load chart data".to_string()));
                    let _ = worker_send.send(loaded);
                });
            drop(send);
            match spawned {
                Ok(worker) => {
                    self.charts.doc.activity.begin(Activity::EngineQuery);
                    self.panel_tile_opener.start(
                        PendingPanelTile {
                            dir,
                            index,
                            file,
                            tables,
                            answer,
                        },
                        worker,
                    );
                    if let Some(ctx) = ctx {
                        ctx.request_repaint();
                    }
                    return PanelOpenOutcome::Opened;
                }
                Err(e) => {
                    eprintln!("warning: opening panel tile on the window's thread: {e}");
                    // Fall through to synchronous load via a fresh prepare.
                    let Some(panels) = self.tiles.as_ref().and_then(PanelTiles::panels) else {
                        return PanelOpenOutcome::Failed;
                    };
                    let Ok(fallback_job) = panels.prepare_live_tile(index) else {
                        return PanelOpenOutcome::Failed;
                    };
                    return match fallback_job.load(viewport, mode) {
                        Ok((live, composed)) => {
                            self.finish_open_panel_tile(index, file, tables, live, composed)
                        }
                        Err(err) => {
                            eprintln!("could not open the panel: {err}");
                            self.notifications.raise(
                                Notification::new(
                                    banner,
                                    Severity::Error,
                                    "Could not open this chart",
                                )
                                .body(crate::app::banner_error(&err)),
                            );
                            PanelOpenOutcome::Failed
                        }
                    };
                }
            }
        }
        match job.load(viewport, mode) {
            Ok((live, composed)) => {
                self.finish_open_panel_tile(index, file, tables, live, composed)
            }
            Err(e) => {
                eprintln!("could not open the panel: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not open this chart")
                        .body(crate::app::banner_error(&e)),
                );
                PanelOpenOutcome::Failed
            }
        }
    }

    /// Install a loaded live panel tile onto the canvas, preserving any
    /// uncommitted edits in Versions history first.
    fn finish_open_panel_tile(
        &mut self,
        index: usize,
        file: PathBuf,
        tables: Vec<String>,
        live: LiveDashboard,
        composed: Composed,
    ) -> PanelOpenOutcome {
        let banner = NotificationId::new("open-panel");
        if !self.keep_unsaved_for_panel_transition("opening a chart") {
            return PanelOpenOutcome::RefusedUnsaved;
        }
        self.notifications.dismiss(banner);
        if self.protocol.doc.model.source().is_some() {
            self.run_table_copy = None;
            self.moved = None;
            self.table_sessions.drop_all();
            self.refresh_agent_protocol();
        }
        self.panel_before_grid = None;
        self.graph_reached_from = None;
        self.canvas_holds = super::CanvasHolds::Chart;
        self.open_chart(composed);
        self.charts.doc.attach_live(live);
        self.charts.doc.spec_path = Some(file);
        self.charts.doc.protocol_tables = tables;
        self.charts.doc.wire_watch();
        // The hero-and-grid pane group, as `adopt_boot` sets it for a
        // data file's dashboard. A panel is one picture with no column
        // of tiles beside it, so the column holds none.
        self.charts.doc.set_stacked_tiles(Some(0));
        if let Some(tiles) = self.tiles.as_mut() {
            tiles.select(Some(index));
        }
        // Opening a tile directly cancels any pending shipped-start
        // landing so returning to all panels does not re-open panel 0.
        self.landing_reload = None;
        self.documents_changed_within();
        PanelOpenOutcome::Opened
    }

    /// Poll an in-flight off-UI-thread panel tile open and install the loaded
    /// dashboard as soon as its worker finishes. Drops the pending open if the
    /// canvas has moved off [`super::CanvasHolds::Chart`] (for example to the
    /// workflow Graph) so a late worker result does not pull the canvas back.
    pub(super) fn poll_panel_tile_open(&mut self, ctx: &egui::Context) {
        if self.panel_tile_opener.is_pending()
            && !matches!(self.canvas_holds, super::CanvasHolds::Chart)
        {
            self.drop_panel_tile_open();
            return;
        }
        if let Some((pending, loaded)) = self.panel_tile_opener.poll() {
            if !self.charts.doc.shelf_page_loading() && !self.four_square_pending() {
                self.charts.doc.activity.end(Activity::EngineQuery);
            }
            if self.tiles.as_ref().is_none_or(|t| t.dir() != pending.dir) {
                return;
            }
            match loaded {
                Ok((live, composed)) => {
                    let _ = self.finish_open_panel_tile(
                        pending.index,
                        pending.file,
                        pending.tables,
                        live,
                        composed,
                    );
                }
                Err(e) => {
                    eprintln!("could not open the panel: {e}");
                    self.notifications.raise(
                        Notification::new(
                            NotificationId::new("open-panel"),
                            Severity::Error,
                            "Could not open this chart",
                        )
                        .body(crate::app::banner_error(&e)),
                    );
                }
            }
            ctx.request_repaint();
            return;
        }
        if self.panel_tile_opener.is_pending() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    /// **Go back from a tile open as the chart to every tile**, starting a
    /// background reload from the Protocol's newest run when the folder, a
    /// saved panel file, or the theme mode has moved since the gallery was
    /// composed, and returning immediately when the gallery is already fresh.
    /// Uncommitted edits on the open panel are preserved in Versions history;
    /// going back is refused with a warning banner only if Versions cannot
    /// record them.
    pub fn back_to_panel_tiles(&mut self) -> bool {
        self.back_to_panel_tiles_with(None)
    }

    pub(super) fn back_to_panel_tiles_with(&mut self, ctx: Option<&egui::Context>) -> bool {
        self.drop_panel_tile_open();
        if self.tiles.as_ref().and_then(PanelTiles::selected).is_none() {
            return false;
        }
        if !self.keep_unsaved_for_panel_transition("returning to the gallery") {
            return false;
        }
        self.panel_before_grid = None;
        self.graph_reached_from = None;
        self.canvas_holds = super::CanvasHolds::Chart;
        // The open panel's session reads the snapshot; it goes before any
        // snapshot reload begins.
        self.open_chart(Composed::empty());
        self.landing_reload = None;
        let mode = self.mode;
        if let Some(tiles) = self.tiles.as_mut() {
            tiles.select(None);
            if tiles.needs_reload(mode) {
                let wake = ctx.cloned();
                tiles.begin_reload(mode, move || {
                    if let Some(ctx) = wake.as_ref() {
                        ctx.request_repaint();
                    }
                });
            }
        }
        self.documents_changed_within();
        true
    }

    /// Poll a background panel-tile reload and start one when the Protocol's
    /// newest run or panel files have moved, looked at on
    /// [`crate::panel_tiles::RUN_CHECK_EVERY`]'s cadence. Not while a tile is
    /// open as the chart: its session reads the snapshot a reload would
    /// replace, so the reload waits for the way back. Not while this window's
    /// own run of the Protocol is going either: a reload opens the database
    /// the run is writing, and a lock it holds between two of the run's steps
    /// fails the next one. `poll_run` starts the reload when the run lands.
    pub(super) fn poll_panel_tiles(&mut self, ctx: &egui::Context) {
        if self.run_in_progress()
            || self.panel_tile_opening()
            || !matches!(self.canvas_holds, super::CanvasHolds::Chart)
        {
            return;
        }
        // While a tile is open nothing is checked, so nothing is scheduled.
        let Some(tiles) = self.tiles.as_mut().filter(|t| t.selected().is_none()) else {
            return;
        };
        let mode = self.mode;
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        if let Some(rails_moved) = tiles.poll_reload(wake.clone()) {
            // The rails are read again when `PanelTiles::poll_reload` says what
            // they read may have moved
            // (`panels_added_to_a_protocol_without_any_open_as_tiles`), and
            // not on every reload, since reading them resets the rail's
            // cursor and what it expanded.
            if rails_moved {
                self.refresh_agent_protocol();
            }
            if let Some(landing) = self.landing_reload.take() {
                if self.tiles.as_ref().is_some_and(|t| t.dir() == landing.dir) {
                    self.finish_shipped_landing(ctx, landing);
                }
            }
            ctx.request_repaint();
            return;
        }
        if tiles.reloading() {
            // The worker wakes the window immediately via its `Wake` guard when
            // it finishes or panics; keep only the slow fallback cadence for
            // callers without a context.
            ctx.request_repaint_after(crate::panel_tiles::RUN_CHECK_EVERY);
            return;
        }
        ctx.request_repaint_after(crate::panel_tiles::RUN_CHECK_EVERY);
        if tiles.reload_due() {
            tiles.begin_reload(mode, wake);
            ctx.request_repaint();
        }
    }

    /// Read the panel tiles' Protocol into the rails again, after a reload or
    /// a run: its steps and their newest run, as [`agent_protocol_inputs`]
    /// reads them on the way in. Preserves the settled console log when the
    /// refreshed model still reads the same run id, so a later reload (such as
    /// one retried after opening a tile cancelled a post-run reload) does not
    /// wipe the log (`cancelling_a_post_run_reload_by_opening_a_tile_preserves_the_run_log_on_back`).
    pub(super) fn refresh_agent_protocol(&mut self) {
        let Some(dir) = self.tiles.as_ref().map(|t| t.dir().to_path_buf()) else {
            return;
        };
        let previous_run_id = self.protocol.doc.model.run().map(|r| r.run_id.clone());
        let previous_step_lines = self.protocol.doc.model.step_lines().to_vec();
        let previous_log = self.protocol.doc.model.run_log().map(str::to_owned);
        let previous_unrecorded = self.protocol.doc.model.last_run_unrecorded();
        self.protocol
            .doc
            .open_for_reload(agent_protocol_inputs(&dir), true);
        self.say_reading_refused();
        self.say_possible_copies();
        let same_run =
            self.protocol.doc.model.run().map(|r| r.run_id.as_str()) == previous_run_id.as_deref();
        if same_run {
            if let Some(log) = previous_log {
                for line in previous_step_lines {
                    self.protocol.doc.model.push_step_line(line);
                }
                if previous_unrecorded {
                    self.protocol.doc.model.set_unrecorded_run_log(log);
                } else {
                    self.protocol.doc.model.set_run_log(log);
                }
            }
        }
        self.bump_step_values_revision();
    }
}

//! **The window moves to the node in focus.** The window holds one table's
//! rows and one chart document. Grid over another table or view of the
//! Protocol's graph makes that node the held one: its rows are copied out of
//! the Protocol's last run and opened in the chart document's session, and
//! the held table is changed in place. The Protocol's graph, its spine, the
//! selection, the open places and the split stay as they were, so only what
//! the window shows of the node changes.
//!
//! **One door.** Every route that puts a node on the canvas (a spine row, a
//! place, quick open, the graph's chip, an activity key) only sets the latch.
//! At the head of the next frame [`MeridianApp::follow_the_canvas`] sees a
//! node the window does not hold and moves to it, so each route moves the
//! same way and a refusal is made once.
//!
//! Moving back to the table the file opened as opens that file again, as it
//! was opened: its saved chart when it has one, its generated dashboard
//! otherwise.

use crate::node_activity::NodeActivity;
use crate::one_step::ColumnFacts;
use crate::protocol::NodeView;

use super::{
    AssetId, Boot, CanvasHolds, Leaving, MeridianApp, Notification, NotificationId, Overlay,
    Severity, Toast,
};

/// Outcome of attempting to move the window onto another table's rows.
enum MoveAwayOutcome {
    /// The window now holds the target node's rows.
    Moved,
    /// No run has reached the target node yet; the existing document stays
    /// held while a preview runs.
    Unreached,
    /// Uncommitted edits could not be preserved in Versions history, so the
    /// canvas was put back onto the held node.
    RefusedUnsaved,
    /// Reading or loading the target node's rows failed.
    Failed(String),
}

/// What the window keeps while it holds a node other than the table the file
/// opened as.
pub(super) struct Moved {
    /// The table the file opened as.
    opened_as: AssetId,
    /// Its columns and tiles, held again when the window moves back to it.
    opened_columns: Vec<ColumnFacts>,
    opened_tiles: Vec<ColumnFacts>,
    /// The node held now, with its columns and tiles: held again when the
    /// Protocol is laid out afresh from its folder, which holds the table the
    /// file opened as.
    pub(super) node: AssetId,
    columns: Vec<ColumnFacts>,
    tiles: Vec<ColumnFacts>,
    /// The URLs whose first rows a sample read, when the node's rows came
    /// from a sampled run rather than the whole one.
    sample: Option<Vec<String>>,
    /// The file the node's rows were copied to, and their profiles: what a
    /// draft chart over the node reads.
    rows: std::path::PathBuf,
    profiles: Vec<brightfield_engine::ColumnProfile>,
    /// The casts the chart document's session reads [`Self::rows`] through,
    /// each a column and the SQL that casts it: those FineType's cast plan
    /// made as a sampled copy opened. A ran table's copy is opened as it was
    /// written, and this is empty.
    casts: Vec<(String, String)>,
    /// Cache key in [`crate::table_session::TableSessions`] when the node opened via the step-table
    /// session cache rather than a sampled preview.
    session_key: Option<crate::column_profiles::ProfileKey>,
    /// Whether a run of this Protocol landed since these rows were read without reading them
    /// again, because of what [`MeridianApp::kept_over_old_rows`] names.
    pub(super) before_run: bool,
}

/// **The profiles of the held node's columns**: the moved-to node's, while the
/// window holds one, and the data file's otherwise. What the shelf checks a
/// column against, since a move changes the held node and leaves the
/// Protocol's source as it was.
pub(super) fn held_profiles<'a>(
    moved: Option<&'a Moved>,
    model: &'a crate::protocol::ProtocolModel,
) -> &'a [brightfield_engine::ColumnProfile] {
    match moved {
        Some(moved) => &moved.profiles,
        None => model.source().map_or(&[], |s| s.profiles.as_slice()),
    }
}

/// The folder the rows of a table of a Protocol Brightfield did not make are
/// copied to while the window holds that table, removed with its copy when
/// the window lets go of it.
pub struct RunTableCopy(std::path::PathBuf);

impl RunTableCopy {
    /// A new, empty folder under the system's temporary folder.
    pub(super) fn new() -> Result<Self, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "{}{}-{}",
            crate::node_rows::RUN_TABLE_FOLDER,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    /// The temporary directory holding the copied Parquet tables.
    pub(super) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for RunTableCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The banner that names the columns whose filters were cleared as a run landed.
const FILTERS_LET_GO: &str = "filters-let-go-by-run";
/// The banner that says a saved chart could not be drawn over the rows a run made.
const CHART_NOT_DRAWN: &str = "chart-not-drawn-after-run";
/// The banner that says a move or post-run re-read could not read a node's
/// rows.
pub(super) const MOVE_BANNER: &str = "move-to-node";
/// The banner that says the opened table's saved chart could not be read on
/// the way back to it.
const MOVE_CHART_BANNER: &str = "move-chart-unread";

/// What the canvas was put on that the window does not hold yet.
pub(super) enum CanvasTarget {
    /// A table or view's grid: move the window to this node and show its grid.
    Grid(AssetId),
    /// A chart or dashboard of the graph over `table`: move to `table` when
    /// needed, then open `chart`'s file or the opened table's own page.
    Chart { chart: AssetId, table: AssetId },
}

impl CanvasTarget {
    /// The table node this target needs held, which a preview run or refusal
    /// is keyed on.
    pub(super) const fn table(&self) -> &AssetId {
        match self {
            Self::Grid(node) => node,
            Self::Chart { table, .. } => table,
        }
    }
}

/// What a table read before a run keeps its rows for, once the run has landed: what reading its
/// page again would let go, and nothing could put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeptOverOldRows {
    /// Edits not saved, or a chart, an operation or a condition being made.
    Edits,
    /// Rows selected on a chart.
    Selection,
    /// The marked rows shown alone.
    Marks,
    /// One of the page's controls changed by the reader, until they have been told.
    Control,
}

/// What the reader has on a page that goes over its new rows once it is read again.
pub(super) struct CarriedView {
    /// The file of the saved chart shown.
    chart: Option<std::path::PathBuf>,
    /// The column explorer's filter.
    filter: crate::explorer_filter::ExplorerFilterState,
    /// The type of each column the filter was written over.
    types: ColumnTypes,
}

/// The figures `opened` was profiled with.
fn figures_of(opened: &crate::one_step::OneStepProtocol) -> crate::protocol::HeldFigures {
    crate::protocol::HeldFigures {
        columns: opened.columns.clone(),
        tiles: opened.tiles.clone(),
        profiles: opened.profiles.clone(),
        casts: opened.casts.clone(),
    }
}

/// The DuckDB type of each column, and of each field of a `STRUCT` one, by its path.
type ColumnTypes = std::collections::BTreeMap<Vec<String>, String>;

fn column_types(columns: &[crate::one_step::ColumnFacts]) -> ColumnTypes {
    columns
        .iter()
        .map(|c| {
            let path = if c.is_struct_field() {
                c.struct_path.clone()
            } else {
                vec![c.column.clone()]
            };
            (path, c.storage.clone())
        })
        .collect()
}

/// Let go of the part of `filter` on each column or field of `before` that `after` does not have,
/// or has as another type: the condition was written for the earlier one. Returns their names.
fn let_go_of_changed_columns(
    filter: &mut crate::explorer_filter::ExplorerFilterState,
    before: &ColumnTypes,
    after: &ColumnTypes,
) -> Vec<String> {
    let changed: Vec<String> = filter
        .columns()
        .into_iter()
        .filter(|name| {
            let path = match filter.sql_path_of(name) {
                [] => vec![(*name).to_string()],
                path => path.to_vec(),
            };
            before.contains_key(&path) && before.get(&path) != after.get(&path)
        })
        .map(str::to_string)
        .collect();
    for name in &changed {
        filter.clear_column(name);
    }
    changed
}

/// Prepared boot state for reopening the opening file's page on return.
struct ReopenedPage {
    boot: Boot,
    unread: Option<(std::path::PathBuf, String)>,
    chart: std::path::PathBuf,
    figures: crate::protocol::HeldFigures,
    rows: OpenedRows,
}

/// What reading the opened table's page again found of its rows
/// ([`MeridianApp::copy_the_opened_rows_again`]).
enum OpenedRows {
    /// They are the last run's.
    Read,
    /// They may be from before it, as a join's are.
    Unknown,
    /// They are from before it, and a run is writing the database of this table.
    Running(String),
    /// They are from before it, and this table's could not be read, for this reason.
    Unread(String, String),
}

impl MeridianApp {
    /// The table the file opened as: the held table, until the window moves
    /// to another node.
    #[must_use]
    pub fn opened_as(&self) -> Option<&AssetId> {
        match &self.moved {
            Some(moved) => Some(&moved.opened_as),
            None => self.protocol.doc.model.table(),
        }
    }

    /// Whether the canvas's split is open. A test hook.
    #[must_use]
    pub const fn split_is_open(&self) -> bool {
        self.split_open
    }

    /// Whether the window can move between the nodes of its Protocol: it holds
    /// a data file's or run-table's Protocol (including a table opened from the
    /// model pane, so a ran step derived from it moves onto the ran table's
    /// session), and neither the model pane itself nor a model join preview.
    pub(super) fn can_move(&self) -> bool {
        !self.front_door_is_live()
            && self.model.as_ref().is_none_or(|m| m.grid_table.is_some())
            && self.protocol.doc.model.source().is_some()
    }

    /// Whether the window holds a trusted Protocol Brightfield did not make
    /// and no table of it yet: one opened through arc's reading
    /// ([`crate::protocol::load_protocol_through_arc`]), without the model pane
    /// over it. The grid of a table its last run made is then taken as the
    /// table the window holds ([`Self::take_run_table`]), and a step is added
    /// from there.
    ///
    /// A restricted Protocol takes none: nothing of it is opened or recorded
    /// until it is trusted.
    pub(super) fn takes_run_tables(&self) -> bool {
        let model = &self.protocol.doc.model;
        !self.front_door_is_live()
            && self.model.is_none()
            && self.restricted.is_none()
            && model.source().is_none()
            && model.reading().is_some()
            && model
                .manifest_dir()
                .is_some_and(|dir| !crate::trust::revoked_and_untrusted(dir))
    }

    /// **Hold the table `node` of a Protocol Brightfield did not make**, from
    /// the copy of its rows the last run left, answering `Ok(false)` when no
    /// run has made it.
    ///
    /// The rows are copied out of the Protocol's database into a folder of
    /// this window's, outside the Protocol's, and opened as a data file is,
    /// so the grid, its dashboard and the operations are the ones any table
    /// has. The Protocol stays its author's: it is laid out from arc's
    /// reading as before, with this table held
    /// ([`crate::one_step::OneStepProtocol::through_arc`]), a Save leaves
    /// its manifest as it stands, and a step made from the grid is recorded
    /// into it by arc. The copy is made outside the Protocol's folder.
    ///
    /// # Errors
    ///
    /// Why the rows could not be copied or opened.
    fn take_run_table(&mut self, node: &AssetId) -> Result<bool, String> {
        match self.take_run_table_with(None, node, false) {
            MoveAwayOutcome::Moved => Ok(true),
            MoveAwayOutcome::Unreached | MoveAwayOutcome::RefusedUnsaved => Ok(false),
            MoveAwayOutcome::Failed(e) => Err(e),
        }
    }

    fn take_run_table_with(
        &mut self,
        ctx: Option<&egui::Context>,
        node: &AssetId,
        keep_first: bool,
    ) -> MoveAwayOutcome {
        let model = &self.protocol.doc.model;
        let Some(dir) = model.manifest_dir().map(std::path::Path::to_path_buf) else {
            return MoveAwayOutcome::Unreached;
        };
        let label = model
            .tabular_label_of(node)
            .or_else(|| model.label_of(node))
            .unwrap_or(node)
            .to_string();
        let copy = match RunTableCopy::new() {
            Ok(copy) => copy,
            Err(e) => return MoveAwayOutcome::Failed(e),
        };
        let rows = match crate::node_rows::rows_from_run(
            &dir,
            std::slice::from_ref(&label),
            &copy.0,
            false,
        ) {
            Ok(rows) => rows,
            Err(e) => return MoveAwayOutcome::Failed(e),
        };
        let file = match rows {
            crate::node_rows::NodeRows::Ready { tables, .. } => match tables.into_iter().next() {
                Some((_, file)) => file,
                None => return MoveAwayOutcome::Unreached,
            },
            // A table the database holds but that could not be copied says
            // why; one it lacks is a table no run has made.
            crate::node_rows::NodeRows::NotReached { reasons, .. } => {
                return match reasons.into_values().next() {
                    Some(reason) => MoveAwayOutcome::Failed(reason),
                    None => MoveAwayOutcome::Unreached,
                };
            }
        };
        let mut opened = match crate::data_file::open_in_mode(&file.to_string_lossy(), self.mode) {
            Ok(opened) => opened,
            Err(e) => return MoveAwayOutcome::Failed(e),
        };
        // The step arc records is made on the table under its own name, which
        // the copy's file has to open as.
        if !opened.protocol.name.eq_ignore_ascii_case(&label) {
            return MoveAwayOutcome::Failed(format!(
                "Its rows open as the table {}, which is not the name the Protocol gives it.",
                opened.protocol.name
            ));
        }
        opened.protocol.dir.clone_from(&dir);
        opened.protocol.through_arc = true;
        // Laid out before the window takes it, so a Protocol arc now refuses,
        // or one that no longer makes this table, leaves the window as it is.
        // Saved dashboards in a `through_arc` Protocol bind tables by name
        // through `open_chart_file`, so `read_saved_chart_tried` is skipped here.
        let boot = Boot::of_opened_file(opened);
        if boot.protocol.table.as_ref() != Some(node) {
            return MoveAwayOutcome::Failed(
                "the Protocol could not be laid out with this table held".to_string(),
            );
        }
        if keep_first {
            if !self.keep_unsaved_for_internal_focus(ctx, node, true) {
                return MoveAwayOutcome::RefusedUnsaved;
            }
            self.drop_the_draft();
        }
        if self.tiles.is_some() {
            let entering_from_panel = self.protocol.doc.model.source().is_none();
            let preserved_tiles = self.tiles.take();
            let preserved_panel_before_grid = self.panel_before_grid.take();
            let preserved_canvas = self.canvas_holds.clone();
            let preserved_spine = self.spine_width;
            let preserved_opening = self.opening_surface;
            self.adopt_boot_reloading(boot);
            self.tiles = preserved_tiles;
            self.panel_before_grid = preserved_panel_before_grid;
            self.canvas_holds = preserved_canvas;
            self.opening_surface = preserved_opening;
            self.reconcile_canvas_holds();
            if entering_from_panel {
                self.collapsed
                    .remove(&brightfield_workbench::arrangement::INSPECTOR_RAIL);
            }
            self.set_spine_width(preserved_spine);
        } else {
            let entering_from_unheld = self.protocol.doc.model.source().is_none();
            let preserved_opening = self.opening_surface;
            let preserved_spine = self.spine_width;
            let landing_on_grid = matches!(
                self.canvas_holds,
                CanvasHolds::View {
                    view: NodeView::Grid,
                    ..
                }
            );
            self.adopt_boot_reloading(boot);
            self.opening_surface = preserved_opening;
            if entering_from_unheld && landing_on_grid {
                self.collapsed
                    .remove(&brightfield_workbench::arrangement::INSPECTOR_RAIL);
            }
            self.set_spine_width(preserved_spine);
        }
        self.run_table_copy = Some(copy);
        MoveAwayOutcome::Moved
    }

    /// **Read the held table of a Protocol Brightfield did not make again**
    /// after a run of it landed, so the grid shows what that run made. Left as
    /// it is, with a banner, while [`Self::kept_over_old_rows`] says so, and
    /// while the window holds another node.
    ///
    /// When the rows cannot be read again, or the run no longer makes the
    /// table, the grid keeps the previous run's rows and the move banner says
    /// why they are out of date.
    pub(super) fn read_run_table_again(&mut self) {
        let model = &self.protocol.doc.model;
        if self.moved.is_some() || !model.source().is_some_and(|source| source.through_arc) {
            return;
        }
        let Some(node) = model.table().cloned() else {
            return;
        };
        let in_protocol = model.tabular_label_of(&node).is_some();
        let label = model
            .tabular_label_of(&node)
            .or_else(|| model.source().map(|source| source.name.as_str()))
            .unwrap_or(&node)
            .to_string();
        if let Some(kept) = self.kept_over_old_rows() {
            self.say_rows_before_run(&label, kept);
            return;
        }
        let view = self.view_to_carry(model.columns());
        let canvas = self.canvas_holds.clone();
        let banner = NotificationId::new(MOVE_BANNER);
        let outcome = if in_protocol {
            self.take_run_table(&node)
        } else {
            Ok(false)
        };
        match outcome {
            Ok(true) => {
                self.notifications.dismiss(banner);
                self.canvas_holds = canvas;
                self.settled_canvas = self.canvas_holds.clone();
                self.dismiss_last_run_banners();
                self.opened_before_run = false;
                self.put_view_back(view);
            }
            Ok(false) => {
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Warning,
                        format!("The last run did not make {label}"),
                    )
                    .body("The grid still shows the rows from the previous run."),
                );
            }
            Err(e) => {
                eprintln!("the rows of {node} could not be read again: {e}");
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Error,
                        format!("Could not read the rows of {label}"),
                    )
                    .body(format!(
                        "The grid still shows the rows from the previous run. {}",
                        crate::app::banner_error(&e.to_string())
                    )),
                );
            }
        }
    }

    /// **Read the held table of a Protocol made from the analyst's own files again** after a run
    /// of the one in `dir` landed: its grid copy is written from what the run made and its page
    /// opened again, the canvas and the rails left as they are. Another table the grid moved to
    /// is read again by [`Self::hold_moved_node`], and one behind a step when the step is left
    /// ([`Self::settle_canvas_behind_step`]).
    ///
    /// What the reader has on the page goes over the new rows ([`Self::put_view_back`]), or keeps
    /// the earlier ones with a banner that says so ([`Self::kept_over_old_rows`]).
    ///
    /// Returns whether the rows from before the run stand, kept or not read.
    pub(super) fn read_own_rows_again(&mut self, dir: &std::path::Path) -> bool {
        use brightfield_render::model_scene::Selection;
        let held = self.protocol.doc.model.source();
        if self.tiles.is_some() || !held.is_some_and(|s| !s.through_arc && s.dir == dir) {
            return false;
        }
        let behind_a_step = matches!(self.canvas_holds, CanvasHolds::Step { .. });
        let kept = (self.moved.is_none())
            .then(|| self.kept_over_old_rows())
            .flatten();
        let (table, copied) = if let Some(model) = self.model.as_ref() {
            let Some(table) = self.model_grid_table().map(str::to_string) else {
                return false;
            };
            if behind_a_step {
                return false;
            }
            if let Some(kept) = kept {
                self.say_rows_before_run(&table, kept);
                return true;
            }
            let copied = model.doc.grid_snapshot(&Selection::Dataset(table.clone()));
            (table, copied)
        } else {
            let Some(source) = held else {
                return false;
            };
            let (table, file) = (source.name.clone(), source.data.clone());
            if let Some(kept) = kept {
                self.say_rows_before_run(&table, kept);
                return true;
            }
            let own = self.own_protocol.as_ref();
            let copied =
                match own.filter(|own| file == crate::own_files::grid_copy_path(own, &table)) {
                    Some(own) => crate::own_files::grid_copy(own, &table),
                    // A file opened flat is what its page reads, so there is no copy to write.
                    None => Ok(file),
                };
            (table, copied)
        };
        let read = copied.and_then(|_| {
            // The rows are copied, so opening the page does not copy them a second time.
            self.opened_before_run = false;
            if let Some(model) = self.model.as_mut() {
                model.grid_before_run = false;
            }
            if self.moved.is_some() {
                return Ok(());
            }
            let view = self.view_to_carry(self.protocol.doc.model.columns());
            self.restore_opened_table_page()?;
            self.put_view_back(view);
            Ok(())
        });
        let banner = NotificationId::new(super::model_pane::GRID_BEFORE_RUN);
        match read {
            Ok(()) => {
                self.notifications.dismiss(banner);
                false
            }
            Err(e) => {
                self.say_rows_not_read(&table, &e);
                true
            }
        }
    }

    /// What keeps the page on the canvas over the rows from before a run, as the run lands. Each
    /// route that reads a page again asks this first.
    pub(super) fn kept_over_old_rows(&self) -> Option<KeptOverOldRows> {
        let doc = &self.charts.doc;
        if self.has_evictable_chart_or_editor_work()
            || self.charts.draft.is_some()
            || self.grid_holds_work()
            || doc.foot_asking().is_some()
        {
            return Some(KeptOverOldRows::Edits);
        }
        if let Some(live) = doc.live_dashboard() {
            if live.gesture_narrows_a_plot() {
                return Some(KeptOverOldRows::Selection);
            }
            if live.controls_used() {
                return Some(KeptOverOldRows::Control);
            }
        }
        (doc.row_marks().showing().is_some()).then_some(KeptOverOldRows::Marks)
    }

    /// What goes over the new rows of the page on the canvas, whose table had `columns`.
    pub(super) fn view_to_carry(&self, columns: &[crate::one_step::ColumnFacts]) -> CarriedView {
        let doc = &self.charts.doc;
        CarriedView {
            chart: doc.drawn_over.as_ref().and_then(|_| doc.spec_path.clone()),
            filter: doc.explorer_filter().clone(),
            types: column_types(columns),
        }
    }

    /// Put `view` over the held table's page, read again after a run: the saved chart where it
    /// still reads the table, then the filter, less the part on a column the run changed or
    /// removed. A chart that reads another table now leaves the table's own page, and so does one
    /// that cannot be drawn, with a banner.
    pub(super) fn put_view_back(&mut self, view: CarriedView) {
        let banner = NotificationId::new(CHART_NOT_DRAWN);
        self.notifications.dismiss(banner);
        let chart = (view.chart.as_deref()).and_then(|f| self.saved_chart_over_held_table(f));
        if let (Some(chart), Some(table)) = (chart, self.protocol.doc.model.table().cloned()) {
            match self.open_chart_file(&chart, &table) {
                Ok(()) => self.protocol.doc.model.set_held_chart(Some(chart)),
                Err(e) => {
                    let model = &self.protocol.doc.model;
                    let label = model.label_of(&chart).unwrap_or(&chart).to_string();
                    eprintln!("{label} could not be drawn over the new rows: {e}");
                    self.notifications.raise(
                        Notification::new(
                            banner,
                            Severity::Error,
                            format!("Could not draw {label} again"),
                        )
                        .body(format!(
                            "The table is shown with the rows of the last run. {}",
                            crate::app::banner_error(&e)
                        )),
                    );
                }
            }
        }
        // The canvas lets go of a chart that is not drawn over the table any more, or the next
        // frame would open it again.
        let model = &self.protocol.doc.model;
        if let (true, CanvasHolds::Dashboard { node, table }) =
            (view.chart.is_some(), &self.canvas_holds)
        {
            if model.table() == Some(table) && model.held_chart() != Some(node) {
                self.canvas_holds = self.default_table_canvas(table.clone());
                self.settled_canvas = self.canvas_holds.clone();
            }
        }
        let mut filter = view.filter;
        let types = column_types(self.protocol.doc.model.columns());
        let gone = let_go_of_changed_columns(&mut filter, &view.types, &types);
        self.charts.doc.carry_explorer_filter(filter);
        self.say_filters_let_go(&gone);
    }

    /// Whether the grid is currently owned by an active operation form
    /// (`making`), an operation/check/by-example grid preview
    /// (`making_grid_step`), a table preview request, or the Statement overlay,
    /// so `CanvasHolds::View { Grid }` does not trigger a node move or leave an
    /// open draft.
    pub(super) fn grid_draws_own_rows(&self) -> bool {
        self.preview_request().is_some() || self.grid_holds_work()
    }

    /// [`Self::grid_draws_own_rows`] less a step's preview, which the canvas asks for each frame
    /// and so comes back by itself when the page under it is read again.
    fn grid_holds_work(&self) -> bool {
        self.making_grid_step().is_some()
            || self.charts.doc.making().is_some()
            || matches!(self.overlay, Some(Overlay::Statement(_)))
    }

    /// Whether showing `node`'s Grid requires restoring `node`'s own table
    /// session because the chart document currently holds a saved chart whose
    /// presenting rows mark reads a different Protocol table (such as a
    /// choropleth reading `<table>_countries` or `countries`).
    pub(super) fn grid_needs_table_session(&self, node: &AssetId) -> bool {
        if self.charts.draft.is_some() || self.charts.doc.drawn_over.is_none() {
            return false;
        }
        let Some(source) = self.charts.doc.presenting_source_name() else {
            return false;
        };
        self.protocol
            .doc
            .model
            .tables()
            .into_iter()
            .any(|(id, label, _)| id != *node && label.eq_ignore_ascii_case(&source))
    }

    /// What the canvas was put on that the window does not hold yet: a table's
    /// or view's grid, or a chart or dashboard of the graph that the chart
    /// document does not hold (or whose table the window does not hold).
    ///
    /// A generated step's grid whose operation preview is drawn is not one,
    /// and keeps its preview, nor is a grid while an operation is made or the
    /// statement form stands: each draws rows of its own there.
    pub(super) fn node_the_canvas_wants(&self) -> Option<CanvasTarget> {
        let model = &self.protocol.doc.model;
        let is_unsaved_operator = |node: &AssetId| {
            model.node_step(node).is_some_and(|step| {
                model.is_typed(step)
                    && self
                        .charts
                        .doc
                        .typed_steps()
                        .iter()
                        .any(|t| t.name == step && t.holds_no_sql())
            })
        };
        if !self.can_move() {
            // A Protocol Brightfield did not make holds no table until a grid
            // or chart of one is asked for.
            return match &self.canvas_holds {
                CanvasHolds::View {
                    node,
                    view: NodeView::Grid,
                } if self.takes_run_tables()
                    && model.is_viewable(node)
                    && !is_unsaved_operator(node) =>
                {
                    Some(CanvasTarget::Grid(node.clone()))
                }
                CanvasHolds::Dashboard { node, table }
                    if self.tiles.is_none()
                        && self.takes_run_tables()
                        && model.is_chart_node(node)
                        && model.is_viewable(table)
                        && !is_unsaved_operator(table) =>
                {
                    Some(CanvasTarget::Chart {
                        chart: node.clone(),
                        table: table.clone(),
                    })
                }
                _ => None,
            };
        }
        match &self.canvas_holds {
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } if (model.table() != Some(node) || self.grid_needs_table_session(node))
                && model.is_viewable(node)
                && !is_unsaved_operator(node) =>
            {
                (!self.grid_draws_own_rows()).then(|| CanvasTarget::Grid(node.clone()))
            }
            CanvasHolds::Dashboard { node, table }
                if self.tiles.is_none()
                    && (model.held_chart() != Some(node) || model.table() != Some(table))
                    && model.is_chart_node(node)
                    && model.is_viewable(table) =>
            {
                Some(CanvasTarget::Chart {
                    chart: node.clone(),
                    table: table.clone(),
                })
            }
            _ => None,
        }
    }

    /// **Move the window to the node or chart the canvas was put on**, when it
    /// does not hold it. Run at the head of each frame, before the latch is
    /// reconciled against the documents.
    pub(super) fn follow_the_canvas(&mut self, ctx: &egui::Context) {
        // A window whose close has been decided moves to no new node and starts
        // no follow-up preview on its final frame.
        if self.closing {
            return;
        }
        // The tables of a Protocol Brightfield did not make have a grid to
        // open before the window holds one of them: its rows once trusted
        // and run, and otherwise why there are none.
        let model = &self.protocol.doc.model;
        let offers = self.model.is_none()
            && model.source().is_none()
            && model.reading().is_some()
            && model.manifest_dir().is_some();
        let takes_charts = self.takes_run_tables() && self.tiles.is_none();
        self.protocol.doc.model.set_offers_views(offers);
        self.protocol.doc.model.set_offers_charts(takes_charts);
        self.protocol
            .doc
            .model
            .set_panel_tiles(self.tiles.is_some());
        // A move reads the node's rows from the database an add of sources is
        // writing, so it waits for the add to land.
        if self
            .protocol
            .doc
            .model
            .source()
            .is_some_and(|source| self.adding_to(&source.dir))
        {
            return;
        }
        match self.node_the_canvas_wants() {
            Some(CanvasTarget::Grid(node)) => {
                self.node_preview.left_for(Some(&node));
                // A node no run reached is previewed once, and a refused node
                // is not asked for again, until the canvas leaves it or the
                // Protocol is laid out afresh.
                if self.unreached.as_ref() != Some(&node)
                    && self.move_refused.as_ref() != Some(&node)
                {
                    if self.node_preview.has_ran_for(&node)
                        && !self.editor_unsaved()
                        && !self.close_after_runs
                    {
                        self.focus_now_internal(ctx, &node, NodeActivity::Grid);
                    } else {
                        self.move_to_node(ctx, &node, NodeActivity::Grid);
                    }
                }
            }
            Some(CanvasTarget::Chart { chart, table }) => {
                self.node_preview.left_for(Some(&table));
                if self.unreached.as_ref() != Some(&table)
                    && self.move_refused.as_ref() != Some(&chart)
                    && self.move_refused.as_ref() != Some(&table)
                {
                    let opened = if self.node_preview.has_ran_for(&table)
                        && !self.editor_unsaved()
                        && !self.close_after_runs
                    {
                        self.open_chart_now(ctx, &chart, &table)
                    } else {
                        self.open_chart_node(ctx, &chart, &table)
                    };
                    if !opened && self.node_preview.pane_of(&table).is_none() {
                        // The chart did not open (unsaved work asked the close
                        // question, a run is awaited, or its file failed): put the
                        // canvas back on what the window holds rather than letting
                        // reconciliation jump to another view or retrying every frame.
                        self.restore_settled_canvas();
                    }
                }
            }
            None => {
                self.unreached = None;
                self.move_refused = None;
                self.node_preview.left_for(None);
                // Only a canvas the window holds is somewhere to come back to:
                // a node excluded from moving for now (by its preview, say)
                // would be asked for again once it is not.
                if self.canvas_is_held(&self.canvas_holds) {
                    self.save_parked_node = None;
                    self.settled_canvas = self.canvas_holds.clone();
                }
            }
        }
    }

    /// **Make `node` the held node and show it in `then`**, answering whether
    /// the window now holds it.
    ///
    /// Its rows are copied from the Protocol's last run into the Protocol's
    /// `.grid/` folder and opened as the chart document's session; the held
    /// table changes in place and no dashboard is added for it. Moving to the
    /// table the file opened as opens that file again, with its saved chart or
    /// its generated dashboard. The spine, the selection, the open places and
    /// the split are kept.
    ///
    /// It goes through [`Self::leave`] as [`Leaving::Focus`]: internal switches
    /// preserve unsaved edits in Versions history and move at once without a
    /// blocking Save modal (refusing with a warning banner if Versions cannot
    /// record them). A node no run reached is previewed
    /// (`MeridianApp::preview_unreached`), and the move completes when the
    /// preview lands.
    pub fn move_to_node(
        &mut self,
        ctx: &egui::Context,
        node: &AssetId,
        then: NodeActivity,
    ) -> bool {
        if self.protocol.doc.model.table() == Some(node)
            && !(then == NodeActivity::Grid && self.grid_needs_table_session(node))
        {
            self.show_after_move(node, then);
            return true;
        }
        if !self.can_move() && !self.takes_run_tables() {
            return false;
        }
        self.leave(
            ctx,
            Leaving::Focus {
                node: node.clone(),
                then,
            },
        );
        self.protocol.doc.model.table() == Some(node)
            && !(then == NodeActivity::Grid && self.grid_needs_table_session(node))
    }

    /// After a move that did not go ahead, put the canvas back on what the
    /// window holds, and do not ask for `node` again until the canvas leaves
    /// it.
    pub(super) fn put_the_canvas_back(&mut self, node: &AssetId) {
        self.move_refused = Some(node.clone());
        self.restore_settled_canvas();
    }

    /// Put the canvas back on what the window holds: `settled_canvas` when the
    /// window still holds it, and otherwise the held table's opening canvas or
    /// the graph.
    pub(super) fn restore_settled_canvas(&mut self) {
        if self.canvas_is_held(&self.settled_canvas) {
            self.canvas_holds = self.settled_canvas.clone();
            if matches!(self.canvas_holds, CanvasHolds::Chart)
                && self
                    .tiles
                    .as_ref()
                    .is_some_and(|tiles| tiles.selected().is_none())
            {
                if let Some(index) = self.panel_before_grid.take() {
                    self.open_panel_with_grid(index);
                }
            }
            return;
        }
        let table = self.protocol.doc.model.table().cloned();
        match table {
            Some(table) => self.canvas_holds = self.default_table_canvas(table),
            None if self.tiles.is_some() => {
                self.canvas_holds = CanvasHolds::Chart;
                if let Some(index) = self.panel_before_grid.take() {
                    self.open_panel_with_grid(index);
                }
            }
            None => self.canvas_holds = CanvasHolds::Graph,
        }
    }

    /// Whether the window holds what `holds` names, so no move is asked for:
    /// the held table's grid, the chart it holds, or what names no node.
    pub(super) fn canvas_is_held(&self, holds: &CanvasHolds) -> bool {
        let model = &self.protocol.doc.model;
        match holds {
            CanvasHolds::View { node, .. } => {
                model.table() == Some(node) && !self.grid_needs_table_session(node)
            }
            CanvasHolds::Dashboard { node, table } => {
                self.charts.draft.is_none()
                    && model.held_chart() == Some(node)
                    && model.table() == Some(table)
            }
            CanvasHolds::Draft { table } => {
                model.table() == Some(table)
                    && self
                        .charts
                        .draft
                        .as_ref()
                        .is_some_and(|d| &d.table == table)
            }
            CanvasHolds::Graph => self.graph_reached_from.is_some() || model.table().is_none(),
            CanvasHolds::Step { step } => model.knows_step(step),
            CanvasHolds::Chart | CanvasHolds::Report { .. } => true,
        }
    }

    /// Keep uncommitted edits in Versions history right before an internal
    /// `Leaving::Focus` replaces the chart document (or dismisses a picked
    /// draft). Refuses with a warning banner and puts the canvas back only if
    /// Versions cannot record them.
    fn keep_unsaved_for_internal_focus(
        &mut self,
        ctx: Option<&egui::Context>,
        node: &AssetId,
        drop_editor: bool,
    ) -> bool {
        if self.has_evictable_chart_or_editor_work() {
            if let Err(why) = self.keep_unsaved_chart_and_editor() {
                self.put_the_canvas_back(node);
                self.say_unsaved_not_kept(&why);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                return false;
            }
            if drop_editor {
                self.drop_evictable_editor_buffer();
            }
        }
        self.unsaved_kept();
        true
    }

    /// Carry out a move nothing stands in the way of.
    pub(super) fn focus_now(&mut self, ctx: &egui::Context, node: &AssetId, then: NodeActivity) {
        self.focus_now_inner(ctx, node, then, false);
    }

    /// Carry out an internal `Leaving::Focus`, preserving unsaved edits in
    /// Versions and dropping the editor buffer when the target node replaces
    /// the chart document.
    pub(super) fn focus_now_internal(
        &mut self,
        ctx: &egui::Context,
        node: &AssetId,
        then: NodeActivity,
    ) {
        self.focus_now_inner(ctx, node, then, true);
    }

    fn focus_now_inner(
        &mut self,
        ctx: &egui::Context,
        node: &AssetId,
        then: NodeActivity,
        keep_first: bool,
    ) {
        let banner = NotificationId::new(MOVE_BANNER);
        let moved = if self.moved.is_some() && self.opened_as() == Some(node) {
            if keep_first {
                if !self.keep_unsaved_for_internal_focus(Some(ctx), node, true) {
                    return;
                }
                self.drop_the_draft();
            }
            match self.move_back() {
                Ok(()) => MoveAwayOutcome::Moved,
                Err(e) => MoveAwayOutcome::Failed(e),
            }
        } else if self.protocol.doc.model.table() == Some(node)
            && !self.grid_needs_table_session(node)
        {
            if keep_first {
                if self.draft_holds_work()
                    && !self.keep_unsaved_for_internal_focus(Some(ctx), node, false)
                {
                    return;
                }
                self.drop_the_draft();
            }
            MoveAwayOutcome::Moved
        } else if self.moved.is_none() && self.protocol.doc.model.table() == Some(node) {
            if keep_first {
                if !self.keep_unsaved_for_internal_focus(Some(ctx), node, true) {
                    return;
                }
                self.drop_the_draft();
            }
            match self.restore_opened_table_page() {
                Ok(()) => MoveAwayOutcome::Moved,
                Err(e) => MoveAwayOutcome::Failed(e),
            }
        } else {
            self.move_away_with(Some(ctx), node, keep_first)
        };
        match moved {
            MoveAwayOutcome::Moved => {
                self.notifications.dismiss(banner);
                self.rows_unread = None;
                self.unreached = None;
                self.save_parked_node = None;
                self.node_preview.settled(node);
                self.show_after_move(node, then);
            }
            // No run reached the node: it is run as a preview, and its grid
            // says so until the run lands.
            MoveAwayOutcome::Unreached => {
                self.rows_unread = None;
                self.unreached = Some(node.clone());
                if let Some(dir) = self.protocol.doc.model.source().map(|s| s.dir.clone()) {
                    self.preview_unreached(ctx, &dir, node);
                }
            }
            MoveAwayOutcome::RefusedUnsaved => {
                return;
            }
            MoveAwayOutcome::Failed(e) => {
                self.unreached = Some(node.clone());
                // The node's pane says so too, and not that no run made it.
                self.rows_unread = Some((node.clone(), e.clone()));
                // The banner says why, so the pane no longer says a preview runs.
                self.node_preview.settled(node);
                let label = self
                    .protocol
                    .doc
                    .model
                    .label_of(node)
                    .unwrap_or(node)
                    .to_string();
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Error,
                        format!("Could not read the rows of {label}"),
                    )
                    .body(crate::app::banner_error(&e)),
                );
            }
        }
        ctx.request_repaint();
    }

    /// Put `node`, now held, on the canvas in `then`: its chart, when the
    /// chart document holds one that reads it, and otherwise its grid.
    fn show_after_move(&mut self, node: &AssetId, then: NodeActivity) {
        let model = &self.protocol.doc.model;
        let chart = model
            .held_chart()
            .filter(|chart| model.tables_read_by(chart).contains(&node))
            .cloned();
        self.graph_reached_from = None;
        self.canvas_holds = match (then, chart) {
            (NodeActivity::Chart, Some(chart)) => CanvasHolds::Dashboard {
                node: chart,
                table: node.clone(),
            },
            _ => CanvasHolds::View {
                node: node.clone(),
                view: NodeView::Grid,
            },
        };
        self.settled_canvas = self.canvas_holds.clone();
    }

    /// Whether the canvas has moved off the table the file opened as onto
    /// another node, whose rows the grid reads from a copy of its own.
    pub(super) const fn has_moved(&self) -> bool {
        self.moved.is_some()
    }

    /// **The rows the grid of the moved-to node reads, as a preview reads
    /// them**: the copy of its rows, under the casts the chart document's
    /// session reads it through, with no step after it. `None` while the
    /// window holds the table the file opened as, or the copy has no reader.
    pub(super) fn moved_source(&self) -> Option<crate::typed_sql::TypedSource> {
        let moved = self.moved.as_ref()?;
        Some(crate::typed_sql::TypedSource {
            data: moved.rows.clone(),
            reader: brightfield_engine::FileReader::for_path(&moved.rows)?,
            root_table: crate::one_step::table_name(&moved.rows),
            steps: Vec::new(),
            order: self.charts.doc.grid_view().order.clone(),
            runner: self.runner.clone(),
            shown: self.charts.doc.column_facts().shown().clone(),
            casts: moved.casts.clone(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: self.preview_extension_config(
                self.protocol
                    .doc
                    .model
                    .generated()
                    .map(|g| &g.extension_pins),
            ),
        })
    }

    fn step_profile_key(
        &self,
        node: &AssetId,
        label: &str,
        file: &std::path::Path,
    ) -> crate::column_profiles::ProfileKey {
        let hash = self.protocol.doc.model.content_hash_of(node);
        if let Some(source) = self.typed_source(None) {
            return self.profile_key_for(label, hash, &source);
        }
        let stamp = std::fs::metadata(file)
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()));
        crate::column_profiles::ProfileKey {
            table: label.to_string(),
            content_hash: hash.map(str::to_owned),
            chain: (label.to_string(), Vec::new()),
            data: file.to_path_buf(),
            files: vec![stamp],
            extensions: Vec::new(),
            protocol_trusted: self.restricted.is_none() && self.held_untrusted().is_none(),
            edition: crate::edition::current(),
        }
    }

    pub(super) fn park_moved_session(&mut self) -> Option<crate::column_profiles::ProfileKey> {
        if self.charts.doc.drawn_over.is_some()
            || self.charts.draft.is_some()
            || self.charts.doc.draft_text.is_some()
            || self.charts.doc.spec_path.is_some()
            || self.charts.doc.has_unsaved_edit()
        {
            return None;
        }
        let key = self
            .moved
            .as_ref()
            .and_then(|moved| moved.session_key.as_ref())?
            .clone();
        let live = self.charts.doc.take_live()?;
        let composed = std::mem::replace(
            &mut self.charts.doc.composed,
            crate::pipeline::Composed::empty(),
        );
        let active_selections = self.charts.doc.take_active_selections();
        self.table_sessions
            .park_live(&key, live, Some(composed), active_selections);
        Some(key)
    }

    fn restore_parked_session(&mut self, key: Option<crate::column_profiles::ProfileKey>) {
        let Some(key) = key else {
            return;
        };
        if let Some(parked) = self.table_sessions.restore_parked(&key) {
            if let Some(composed) = parked.composed {
                self.charts.doc.composed = composed;
            }
            self.charts.doc.attach_live(parked.live);
            self.charts
                .doc
                .restore_active_selections(parked.active_selections);
        }
    }

    /// Hold `node`'s rows from the last run, answering `Ok(false)` when no run
    /// reached it. A sample that landed for it is that run: its rows are read
    /// from the sample's copy, and called a sample.
    fn move_away(&mut self, node: &AssetId) -> Result<bool, String> {
        match self.move_away_with(None, node, false) {
            MoveAwayOutcome::Moved => Ok(true),
            MoveAwayOutcome::Unreached | MoveAwayOutcome::RefusedUnsaved => Ok(false),
            MoveAwayOutcome::Failed(e) => Err(e),
        }
    }

    fn move_away_with(
        &mut self,
        ctx: Option<&egui::Context>,
        node: &AssetId,
        keep_first: bool,
    ) -> MoveAwayOutcome {
        let model = &self.protocol.doc.model;
        let Some(dir) = model.source().map(|source| source.dir.clone()) else {
            return if self.takes_run_tables() {
                self.take_run_table_with(ctx, node, keep_first)
            } else {
                MoveAwayOutcome::Unreached
            };
        };
        if !dir.join(arc::spec::MANIFEST_FILENAME).is_file() {
            return MoveAwayOutcome::Unreached;
        }
        let label = model
            .tabular_label_of(node)
            .or_else(|| model.label_of(node))
            .unwrap_or(node)
            .to_string();
        let confined = self.restricted.is_some() || self.held_untrusted().is_some();
        let landed = self.node_preview.take_landed(node);
        let mut rows = if let Some((ref landed_run, _)) = landed {
            // A sampled preview writes its copy where sample-band tests expect it.
            let into = dir.join(crate::model_inspector::GRID_DIR);
            if let Err(e) = std::fs::create_dir_all(&into) {
                return MoveAwayOutcome::Failed(format!(
                    "Could not create {}: {e}",
                    into.display()
                ));
            }
            let _ = std::fs::remove_file(
                into.join(crate::protocol_panels::parquet_name(&label.to_lowercase())),
            );
            match crate::node_rows::rows_from_run(
                landed_run.folder(),
                std::slice::from_ref(&label),
                &into,
                confined,
            ) {
                Ok(rows) => rows,
                Err(e) => return MoveAwayOutcome::Failed(e),
            }
        } else {
            // Ran step tables snapshot outside the Protocol folder cleanly.
            let keep = self.moved.as_ref().map(|m| m.rows.clone());
            match self
                .table_sessions
                .snapshot_for(&dir, &label, confined, keep.as_deref())
            {
                Ok(rows) => rows,
                Err(e) => return MoveAwayOutcome::Failed(e),
            }
        };
        // A copy that sampled no source holds whole rows, and is no sample.
        let sample = landed.map(|(_, urls)| urls).filter(|urls| !urls.is_empty());
        if let crate::node_rows::NodeRows::Ready {
            sample: sampled, ..
        } = &mut rows
        {
            *sampled = sample.is_some();
        }
        let tables = match rows {
            crate::node_rows::NodeRows::Ready { tables, .. } => tables,
            // A table the database holds but that could not be copied says why;
            // one it simply lacks is a node no run reached.
            crate::node_rows::NodeRows::NotReached { reasons, .. } => {
                return match reasons.into_values().next() {
                    Some(reason) => MoveAwayOutcome::Failed(reason),
                    None => MoveAwayOutcome::Unreached,
                };
            }
        };
        let Some((_, file)) = tables.first() else {
            return MoveAwayOutcome::Unreached;
        };
        if keep_first {
            if !self.keep_unsaved_for_internal_focus(ctx, node, true) {
                return MoveAwayOutcome::RefusedUnsaved;
            }
            self.drop_the_draft();
        }
        let rows = std::path::absolute(file).unwrap_or_else(|_| file.clone());
        let (columns, tiles, profiles, casts, session_key, boot, active_selections, moved_spec) =
            if sample.is_some() {
                let (type_source, extension_directory) = self.table_sessions.load_options();
                let options = crate::data_file::OpenOptions {
                    type_source,
                    extension_directory,
                    mode: self.mode,
                    ..crate::data_file::OpenOptions::default()
                };
                let mut opened =
                    match crate::data_file::open_traced(&file.to_string_lossy(), &options) {
                        Ok((opened, _)) => opened,
                        Err(e) => return MoveAwayOutcome::Failed(e),
                    };
                opened.protocol.dir.clone_from(&dir);
                opened.protocol.model_grid = None;
                let columns = opened.protocol.columns.clone();
                let tiles = opened.protocol.tiles.clone();
                let profiles = opened.protocol.profiles.clone();
                let casts = opened.protocol.casts.clone();
                self.park_moved_session();
                (
                    columns,
                    tiles,
                    profiles,
                    casts,
                    None,
                    Boot::of_opened_file(opened),
                    Vec::new(),
                    None,
                )
            } else {
                let key = self.step_profile_key(node, &label, file);
                let parked = self.park_moved_session();
                let checked = match self.table_sessions.checkout_for(&key, file) {
                    Ok(checked) => checked,
                    Err(e) => {
                        self.restore_parked_session(parked);
                        return MoveAwayOutcome::Failed(e);
                    }
                };
                let boot = Boot {
                    live: Some(checked.live),
                    authored: checked.authored,
                    stacked_tiles: checked.stacked_tiles,
                    ..Boot::charts(checked.composed)
                };
                (
                    checked.columns,
                    checked.tiles,
                    checked.profiles,
                    // A ran table's session reads its copy uncast.
                    Vec::new(),
                    Some(key),
                    boot,
                    checked.active_selections,
                    Some(checked.spec),
                )
            };
        self.adopt_chart_of(boot, active_selections);
        if let Some(spec) = moved_spec {
            self.charts.doc.moved_spec_text = Some(spec);
        }
        let model = &mut self.protocol.doc.model;
        let (opened_as, opened_columns, opened_tiles) = match self.moved.take() {
            Some(moved) => (moved.opened_as, moved.opened_columns, moved.opened_tiles),
            None => (
                model.table().cloned().unwrap_or_default(),
                model.columns().to_vec(),
                model.tiles().to_vec(),
            ),
        };
        model.hold_node(node.clone(), columns.clone(), tiles.clone(), None);
        self.moved = Some(Moved {
            opened_as,
            opened_columns,
            opened_tiles,
            node: node.clone(),
            columns,
            tiles,
            sample,
            rows,
            profiles,
            casts,
            session_key,
            before_run: false,
        });
        self.dismiss_last_run_banners();
        self.wire_chart_columns();
        MoveAwayOutcome::Moved
    }

    /// Hold the table the file opened as again, opened as it was: its saved
    /// chart when its folder holds one that reads, and its generated
    /// dashboard otherwise.
    fn move_back(&mut self) -> Result<(), String> {
        let Some(moved) = self.moved.take() else {
            return Ok(());
        };
        if self.protocol.doc.model.source().is_none() {
            self.moved = Some(moved);
            return Ok(());
        }
        // Temporarily put `moved` back so parking can inspect `moved.session_key`,
        // then restore `self.moved` on error if reopening fails.
        self.moved = Some(moved);
        let reopened = self.prepare_the_page_again();
        match reopened {
            Ok(page) => {
                let dir = self.protocol.doc.model.source().map(|s| s.dir.clone());
                self.park_moved_session();
                let moved = self.moved.take().expect("moved set above");
                self.adopt_chart_of(page.boot, Vec::new());
                if let Some(dir) = dir {
                    self.attach_recorded_step_parquets(&dir);
                }
                self.finish_page_again_banners(page.unread, page.chart);
                let rows = page.rows;
                let model = &mut self.protocol.doc.model;
                model.hold_node(
                    moved.opened_as,
                    moved.opened_columns,
                    moved.opened_tiles,
                    None,
                );
                // Read with the page, so they are of the rows it draws.
                model.take_figures(page.figures);
                let page = model.default_held_chart();
                model.set_held_chart(page);
                self.dismiss_last_run_banners();
                self.settle_rows_read(rows);
                self.wire_chart_columns();
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Take down what the last run's landing said of the rows on the canvas, as other rows take
    /// their place.
    pub(super) fn dismiss_last_run_banners(&mut self) {
        for banner in [
            super::model_pane::GRID_BEFORE_RUN,
            FILTERS_LET_GO,
            CHART_NOT_DRAWN,
        ] {
            self.notifications.dismiss(NotificationId::new(banner));
        }
    }

    /// Say that the filters on `columns` were let go as a run landed, or take the last such
    /// banner down where none was.
    fn say_filters_let_go(&mut self, columns: &[String]) {
        let banner = NotificationId::new(FILTERS_LET_GO);
        if columns.is_empty() {
            self.notifications.dismiss(banner);
            return;
        }
        let names = columns.join(", ");
        let (title, body) = if columns.len() == 1 {
            (
                "A filter was cleared",
                format!(
                    "The last run changed or removed what the filter on {names} reads. Choose it \
                     again in the Columns tab."
                ),
            )
        } else {
            (
                "Filters were cleared",
                format!(
                    "The last run changed or removed what the filters on {names} read. Choose \
                     them again in the Columns tab."
                ),
            )
        };
        self.notifications
            .raise(Notification::new(banner, Severity::Warning, title).body(body));
    }

    /// The file of the table the window opened as, read and profiled again.
    fn open_the_held_file(&self) -> Result<crate::data_file::OpenedFile, String> {
        let Some(source) = self.protocol.doc.model.source().cloned() else {
            return Err("This Protocol has no data file to open.".to_string());
        };
        let options = crate::data_file::OpenOptions {
            type_source: source.type_source.clone(),
            extension_directory: source.extension_directory.clone(),
            mode: self.mode,
            ..crate::data_file::OpenOptions::default()
        };
        let mut opened = crate::data_file::open_traced(&source.data.to_string_lossy(), &options)?.0;
        opened.protocol.dir.clone_from(&source.dir);
        opened.protocol.model_grid = source.model_grid;
        opened.protocol.through_arc = source.through_arc;
        Ok(opened)
    }

    /// Read the page of the table the file opened as, its rows copied again first where a run
    /// landed over them and they were kept ([`Self::copy_the_opened_rows_again`]).
    fn prepare_the_page_again(&self) -> Result<ReopenedPage, String> {
        let rows = self.copy_the_opened_rows_again();
        let mut opened = self.open_the_held_file()?;
        let figures = figures_of(&opened.protocol);
        let chart = opened.protocol.chart_file();
        let step_parquets = self.step_parquets_for(&opened.protocol.dir);
        let unread = if opened.protocol.through_arc {
            None
        } else {
            Boot::read_saved_chart_tried_with_step_parquets(&mut opened, self.mode, &step_parquets)
                .err()
        };
        Ok(ReopenedPage {
            boot: Boot::of_opened_file(opened),
            unread,
            chart,
            figures,
            rows,
        })
    }

    /// Whether the opened table's page may hold rows from before the last run or preview that
    /// landed on its folder.
    fn opened_rows_before_run(&self) -> bool {
        self.opened_before_run || (self.model.as_ref()).is_some_and(|model| model.grid_before_run)
    }

    /// Copy the opened table's rows again for its page, where a run landed since they were read
    /// ([`Self::opened_rows_before_run`]), by the kind of table it is. The database is left alone
    /// at other times, and while a run or preview of this window is writing it, since a read then
    /// can hold the lock the next step needs.
    fn copy_the_opened_rows_again(&self) -> OpenedRows {
        use crate::node_rows::NodeRows;
        use crate::own_files::{grid_copy, grid_copy_path};
        use brightfield_render::model_scene::Selection;
        let Some(source) = self.protocol.doc.model.source() else {
            return OpenedRows::Read;
        };
        if !self.opened_rows_before_run() {
            return OpenedRows::Read;
        }
        let copy: Box<dyn Fn() -> Result<(), String> + '_> =
            if let Some(model) = self.model.as_ref() {
                // A join's rows have no table of their own to read again here.
                let Some(table) = (model.grid_table.as_deref())
                    .filter(|table| source.data == grid_copy_path(&model.doc.protocol, table))
                else {
                    return OpenedRows::Unknown;
                };
                let table = Selection::Dataset(table.to_string());
                Box::new(move || model.doc.grid_snapshot(&table).map(drop))
            } else if source.through_arc {
                Box::new(|| {
                    let into = source.data.parent().ok_or("its copy has no folder")?;
                    let table = std::slice::from_ref(&source.name);
                    match crate::node_rows::rows_from_run(&source.dir, table, into, false)? {
                        NodeRows::Ready { .. } => Ok(()),
                        NodeRows::NotReached { reasons, .. } => Err((reasons.into_values().next())
                            .unwrap_or_else(|| "The last run did not make it.".to_string())),
                    }
                })
            } else {
                let own = self.own_protocol.as_ref();
                let Some(own) = own.filter(|own| source.data == grid_copy_path(own, &source.name))
                else {
                    // The page reads the file itself.
                    return OpenedRows::Read;
                };
                Box::new(|| grid_copy(own, &source.name).map(drop))
            };
        let table = source.name.clone();
        if self.runs_folder(&source.dir) || self.node_preview.runs_in(&source.dir) {
            return OpenedRows::Running(table);
        }
        match copy() {
            Ok(()) => OpenedRows::Read,
            Err(e) => OpenedRows::Unread(table, e),
        }
    }

    /// Settle what the last run's landing said of the opened table's rows, its page now read
    /// again over `rows`.
    fn settle_rows_read(&mut self, rows: OpenedRows) {
        let banner = NotificationId::new(super::model_pane::GRID_BEFORE_RUN);
        match rows {
            OpenedRows::Read => {
                self.notifications.dismiss(banner);
                self.opened_before_run = false;
                if let Some(model) = self.model.as_mut() {
                    model.grid_before_run = false;
                }
            }
            OpenedRows::Unknown => {}
            OpenedRows::Running(table) => {
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Warning,
                        format!("{table} shows rows from before the last run"),
                    )
                    .body(
                        "Its rows cannot be read while the Protocol runs. Open the table again \
                         once the run has finished to see the new rows.",
                    ),
                );
            }
            OpenedRows::Unread(table, e) => self.say_rows_not_read(&table, &e),
        }
    }

    /// Say that the rows of `table` could not be read again, so the earlier ones are shown.
    fn say_rows_not_read(&mut self, table: &str, e: &str) {
        eprintln!("the rows of {table} could not be read again: {e}");
        self.notifications.raise(
            Notification::new(
                NotificationId::new(super::model_pane::GRID_BEFORE_RUN),
                Severity::Error,
                format!("Could not read the rows of {table}"),
            )
            .body(format!(
                "The grid still shows the rows from the previous run. {}",
                crate::app::banner_error(e)
            )),
        );
    }

    fn finish_page_again_banners(
        &mut self,
        unread: Option<(std::path::PathBuf, String)>,
        chart: std::path::PathBuf,
    ) {
        let banner = NotificationId::new(MOVE_CHART_BANNER);
        match unread {
            Some((tried, e)) => {
                self.charts.doc.set_unread_chart(chart);
                eprintln!("the saved chart {} could not be read: {e}", tried.display());
                self.notifications.raise(
                    Notification::new(
                        banner,
                        Severity::Warning,
                        "Could not read the saved chart for this table",
                    )
                    .body(format!(
                        "The table shows its generated dashboard in place of {}. Saving \
                         replaces that file, and the old chart is kept in Versions. {}",
                        tried.display(),
                        crate::app::banner_error(&e)
                    )),
                );
            }
            None => {
                self.notifications.dismiss(banner);
            }
        }
    }

    /// Restore the table the file opened as from a saved chart (such as a
    /// choropleth) whose session does not hold that table's own rows.
    pub(super) fn restore_opened_table_page(&mut self) -> Result<(), String> {
        self.open_the_page_again()?;
        let page = self.protocol.doc.model.default_held_chart();
        self.protocol.doc.model.set_held_chart(page);
        self.wire_chart_columns();
        Ok(())
    }

    /// **Open the page of the table the file opened as again** in the chart
    /// document: its saved chart when its folder holds one that reads, and its
    /// generated dashboard otherwise. A saved chart that will not read is said
    /// in a banner, and the generated dashboard is drawn.
    pub(super) fn open_the_page_again(&mut self) -> Result<(), String> {
        let dir = self.protocol.doc.model.source().map(|s| s.dir.clone());
        let page = self.prepare_the_page_again()?;
        self.park_moved_session();
        self.adopt_chart_of(page.boot, Vec::new());
        self.protocol.doc.model.take_figures(page.figures);
        if let Some(dir) = dir {
            self.attach_recorded_step_parquets(&dir);
        }
        self.finish_page_again_banners(page.unread, page.chart);
        self.settle_rows_read(page.rows);
        Ok(())
    }

    /// Keep retained preview Parquet handles and column profiles on the open
    /// chart document for freshly recorded waiting steps in `dir`.
    pub(super) fn attach_recorded_step_parquets(&mut self, dir: &std::path::Path) {
        for entry in &self.recorded_step_parquets {
            if same_protocol_dir(&entry.dir, dir) {
                self.charts
                    .doc
                    .layer_profiles
                    .insert(entry.step_name.to_lowercase(), Some(entry.profiles.clone()));
                self.charts
                    .doc
                    .kept_step_rows
                    .retain(|(name, _)| !name.eq_ignore_ascii_case(&entry.step_name));
                self.charts
                    .doc
                    .kept_step_rows
                    .push((entry.step_name.clone(), entry.parquet.clone()));
                if let Some(temp_dir) = entry._temp_dir.clone() {
                    self.charts.doc.kept_step_dirs.push(temp_dir);
                }
            }
        }
    }

    /// Repoint cached recorded step snapshots from `from_dirs` to `to` when a
    /// Protocol folder is renamed, relocated, or promoted from staging.
    pub(super) fn repoint_recorded_step_parquets(
        &mut self,
        from_dirs: &[&std::path::Path],
        to: &std::path::Path,
    ) {
        for entry in &mut self.recorded_step_parquets {
            if from_dirs
                .iter()
                .any(|from| same_protocol_dir(&entry.dir, from))
            {
                entry.dir = to.to_path_buf();
            }
        }
    }

    /// Cached recorded step Parquets belonging to the Protocol folder at
    /// `path` (accepting either the folder itself or a manifest path inside it).
    pub(super) fn step_parquets_for(
        &self,
        path: &std::path::Path,
    ) -> Vec<(String, std::path::PathBuf)> {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        self.recorded_step_parquets
            .iter()
            .filter(|e| same_protocol_dir(&e.dir, dir) && e.parquet.is_file())
            .map(|e| (e.step_name.clone(), e.parquet.clone()))
            .collect()
    }

    /// Take the chart half of `boot` into the chart document, and nothing
    /// else: the places, the split, the rails and the Protocol document stay
    /// as they are, which is what keeps a move from reading as a new document.
    fn adopt_chart_of(
        &mut self,
        boot: Boot,
        active_selections: Vec<(String, brightfield_spec::analysis::ComponentPath)>,
    ) {
        self.open_chart(boot.composed);
        if let Some(live) = boot.live {
            self.charts.doc.attach_live(live);
        }
        self.charts.doc.restore_active_selections(active_selections);
        self.charts.doc.spec_path = boot.spec_path;
        self.charts.doc.wire_watch();
        if let Some(authored) = boot.authored {
            self.charts.doc.set_authored(authored);
        }
        self.charts.doc.set_stacked_tiles(boot.stacked_tiles);
    }

    /// **Hold the moved-to node again** after the Protocol was laid out afresh
    /// from its folder, which builds it holding the table the file opened as.
    /// With `reread`, after a run landed, its rows are copied again from that
    /// run, so the grid shows what the run made, and a saved chart over the
    /// node is drawn again over them; what [`Self::kept_over_old_rows`]
    /// names keeps the earlier rows. A node the new layout no
    /// longer has, or whose rows can no longer be read, sends the window back
    /// to that table.
    pub(super) fn hold_moved_node(&mut self, reread: bool) {
        self.hold_moved_node_again(reread);
        self.hold_the_saved_chart_shown();
    }

    /// [`Self::hold_moved_node`]'s move: the node held again, or the window
    /// back on the table the file opened as.
    fn hold_moved_node_again(&mut self, reread: bool) {
        self.unreached = None;
        self.move_refused = None;
        let Some(moved) = self.moved.as_mut() else {
            return;
        };
        if reread {
            moved.before_run = true;
        }
        let model = &mut self.protocol.doc.model;
        // A fresh layout holds the opened table, read afresh.
        if model.table() == Some(&moved.opened_as) {
            moved.opened_columns = model.columns().to_vec();
            moved.opened_tiles = model.tiles().to_vec();
        }
        let node = moved.node.clone();
        let old_rows = moved.rows.clone();
        let columns = moved.columns.clone();
        let view = self.view_to_carry(&columns);
        let model = &self.protocol.doc.model;
        let reread = reread && model.is_viewable(&node);
        let kept = reread.then(|| self.kept_over_old_rows()).flatten();
        // Rows read again replace the chart document, so one that is kept has
        // the node held again under it, over the earlier rows.
        if let Some(kept) = kept {
            let label = model.label_of(&node).unwrap_or(&node).to_string();
            self.say_rows_before_run(&label, kept);
        } else if reread {
            self.table_sessions.drop_except(Some(old_rows.as_path()));
            match self.move_away(&node) {
                Ok(true) => {
                    if self.moved.as_ref().is_some_and(|m| m.rows != old_rows) {
                        self.table_sessions.remove_snapshot_if_managed(&old_rows);
                    }
                    self.put_view_back(view);
                    return;
                }
                Ok(false) => {}
                Err(e) => eprintln!("the rows of {node} could not be read again: {e}"),
            }
            if let Err(e) = self.move_back() {
                eprintln!("the window could not hold the table it opened as again: {e}");
            }
            self.table_sessions.remove_snapshot_if_managed(&old_rows);
            return;
        }
        let Some(moved) = self.moved.as_ref() else {
            return;
        };
        let model = &mut self.protocol.doc.model;
        if model.is_viewable(&moved.node) {
            model.hold_node(
                moved.node.clone(),
                moved.columns.clone(),
                moved.tiles.clone(),
                None,
            );
            return;
        }
        // The node is gone from the Protocol, so the window goes back to the
        // table it opened as. A draft over the node is not dropped unsaid: it
        // is kept as a version first, and a toast says so.
        if self.charts.draft.as_ref().is_some_and(|d| d.picked) {
            self.keep_the_draft_left_behind();
        }
        if let Err(e) = self.move_back() {
            eprintln!("the window could not hold the table it opened as again: {e}");
        }
    }

    /// Keep the edited draft over a node the Protocol no longer has as a
    /// version of the file its Save would write, and say so, before the window
    /// leaves the node.
    fn keep_the_draft_left_behind(&mut self) {
        let Some(name) = self.charts.draft.as_ref().map(|d| d.name.clone()) else {
            return;
        };
        let said = match self.keep_unsaved_chart_and_editor() {
            Ok(()) => format!(
                "{name} was drawn from a table that is no longer in the Protocol, so the new \
                 chart was kept in Versions."
            ),
            Err(why) => format!(
                "{name} was drawn from a table that is no longer in the Protocol, and the new \
                 chart could not be kept: {why}"
            ),
        };
        self.drop_the_draft();
        self.toasts.push(Toast::new(Severity::Warning, said));
    }

    /// **Read the moved-to node's rows again from the Protocol's last run**, as
    /// a landed run does. A test hook as well, for a run whose landing a test
    /// cannot drive.
    pub fn read_moved_rows_again(&mut self) {
        self.hold_moved_node(true);
    }

    /// [`crate::node_preview::SAMPLE_NOTE`] for the node the window moved to,
    /// when its rows are a sample: what the band over its grid says.
    pub(super) fn sample_note(&self) -> Option<String> {
        let urls = self.moved.as_ref()?.sample.as_ref()?;
        Some(crate::node_preview::sample_note(urls))
    }

    /// The file the moved-to node's rows were copied to, and their profiles,
    /// while the window holds a node it moved to.
    pub(super) fn moved_rows(
        &self,
    ) -> Option<(&std::path::Path, &[brightfield_engine::ColumnProfile])> {
        let moved = self.moved.as_ref()?;
        Some((moved.rows.as_path(), moved.profiles.as_slice()))
    }

    /// Whether the window holds a node it moved to. Save writes no chart for
    /// one: its chart has no file of its own yet.
    pub(super) const fn holds_a_moved_node(&self) -> bool {
        self.moved.is_some()
    }

    /// Whether the moved-to node's rows predate the last landed run of this Protocol. `None`
    /// while the window holds the table the file opened as.
    pub(super) fn moved_rows_before_run(&self) -> Option<bool> {
        self.moved.as_ref().map(|moved| moved.before_run)
    }

    /// Whether the window holds `node` as a full table from the Protocol's
    /// last run (not a sampled preview).
    pub(super) fn holds_ran_node(&self, node: &AssetId) -> bool {
        self.moved
            .as_ref()
            .is_some_and(|moved| &moved.node == node && moved.sample.is_none())
    }

    /// The sentence that refuses to save or keep the chart document's edits
    /// while the window holds a node it moved to, whose chart has no file of
    /// its own yet. `None` while it holds the table the file opened as.
    pub(super) fn moved_save_refusal(&self) -> Option<String> {
        let moved = self.moved.as_ref()?;
        let label = self
            .protocol
            .doc
            .model
            .label_of(&moved.node)
            .unwrap_or(&moved.node);
        Some(format!(
            "Edits over {label} are not saved yet. Move back to the table the Protocol \
             opened as to save its chart, or discard these edits."
        ))
    }
}

/// Whether `a` and `b` refer to the same Protocol directory, allowing macOS
/// symlink aliases such as `/var` vs `/private/var`.
pub(super) fn same_protocol_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        (Ok(ca), Err(_)) => ca == b,
        (Err(_), Ok(cb)) => a == cb,
        (Err(_), Err(_)) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{let_go_of_changed_columns, ColumnTypes};
    use crate::explorer_filter::ExplorerFilterState;

    /// A filter on one field of a `STRUCT` column stands while another of its fields changes.
    #[test]
    fn a_filter_goes_only_with_its_own_column_or_field() {
        let path = |of: &[&str]| of.iter().map(ToString::to_string).collect::<Vec<_>>();
        let types = |margin: &str| {
            ColumnTypes::from([
                (
                    path(&["category"]),
                    format!("STRUCT(name VARCHAR, margin {margin})"),
                ),
                (path(&["category", "name"]), "VARCHAR".to_string()),
                (path(&["category", "margin"]), margin.to_string()),
            ])
        };
        let mut filter = ExplorerFilterState::default();
        for field in ["name", "margin"] {
            let of = path(&["category", field]);
            filter.toggle_value_with_path(&of.join("."), &of, Some("1".to_string()));
        }
        let gone = let_go_of_changed_columns(&mut filter, &types("DOUBLE"), &types("VARCHAR"));
        assert_eq!(gone, ["category.margin"]);
        assert_eq!(filter.columns(), ["category.name"]);
    }
}

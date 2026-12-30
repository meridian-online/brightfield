//! The suggestion four-square: what a new chart opens on.
//!
//! Three charts and one dashboard, each drawn from the node's own columns, so
//! nothing needs typing before a suggestion shows. [`suggestions`] chooses
//! the cells, a pure function over a column list, and [`draw`] draws them as
//! a 2×2 across the chart pane under the shelf, each picture composed from
//! its spec at the cell's size.
//!
//! Every spec a cell holds reads the node by its table name. The chart kinds
//! and the dashboard write the fixed source name `SOURCE`, which is the name
//! of a file opened on its own, so [`crate::chart_kinds::rebind_source`] points
//! each spec at the table instead.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::Instant;

use brightfield_engine::ColumnProfile;
use brightfield_keys::BindingContext;
use brightfield_render::canvas_host::{Color, PixelSize};
use brightfield_workbench::registry::ChartKindId;
use brightfield_workbench::subject::Icon;
use brightfield_workbench::{chrome, ItemId, PaneKey, Subject};
use meridian_design::{semantic, spacing};

use crate::canvas::EguiCanvasHost;
use crate::chart_kinds::{self, rebind_source, rebind_source_for_columns};
use crate::dashboard::{coordinate_pair, Dashboard};
use crate::design::Mode;
use crate::panel_tiles::{viewport, RESIZE_SETTLE, TILE_GAP};
use crate::protocol::ui_font;

/// One cell of the four-square.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// A chart of one kind over the node's columns.
    Chart {
        kind: ChartKindId,
        /// The kind's description.
        title: String,
        spec: String,
    },
    /// The dashboard generated over the node.
    Dashboard {
        /// The full generated dashboard spec loaded when the cell is picked.
        spec: String,
        /// A compact preview spec (hero beside at most [`PREVIEW_COLUMN_TILES`]
        /// column tiles) drawn inside the four-square cell.
        preview: String,
    },
    /// A world map of the node's column of countries. It draws no picture
    /// until it is picked: the map reads the countries and a join of the
    /// column to them, which picking writes into the Protocol
    /// ([`crate::chart_kinds::choose_choropleth`]).
    Choropleth { offer: chart_kinds::ChoroplethOffer },
    /// A chart cell no kind could fill, which the four-square leaves out: what
    /// the next kind would have drawn and what it lacked.
    Reason { line: String },
}

/// How many chart cells there are, before the dashboard.
const CHART_CELLS: usize = 3;

/// Maximum stacked column tiles shown beside the hero in the dashboard preview
/// cell, keeping wide tables legible without squashing every column into slivers.
pub const PREVIEW_COLUMN_TILES: usize = 3;

/// Minimum logical size at which a multi-tile dashboard preview is composed
/// before being fit-scaled into the four-square cell's body.
const MIN_DASHBOARD_PREVIEW_WIDTH: f32 = 480.0;
const MIN_DASHBOARD_PREVIEW_HEIGHT: f32 = 380.0;

/// The four cells for a node: the first three chart kinds that fit its
/// columns, in registry order, then the generated dashboard.
///
/// The choropleth fits a node with a column of countries, and takes its place
/// in that order. `protocol` is the folder of the Protocol the node is in,
/// when it is one a form may add a step to: with none, the choropleth's cell
/// is offered greyed, saying why.
///
/// A chart cell left over when fewer than three kinds fit is a
/// [`Cell::Reason`], which [`draw`] leaves out, giving its room to the rest.
#[must_use]
pub fn suggestions(
    columns: &[ColumnProfile],
    table: &str,
    path: &Path,
    protocol: Option<&Path>,
) -> [Cell; 4] {
    let expanded = ColumnProfile::expand_struct_fields(columns);
    let columns = expanded.as_slice();
    let fields = chart_kinds::fields_of(columns);
    let allow_backdrop = crate::boundaries::backdrop_allowed(protocol, table);
    let mut cells: Vec<Cell> = Vec::new();
    let mut misses: Vec<String> = Vec::new();

    for kind in chart_kinds::registry().kinds() {
        if kind.id == chart_kinds::CHOROPLETH {
            if let Some(offer) = chart_kinds::choropleth_offer(columns, protocol) {
                if cells.len() < CHART_CELLS {
                    cells.push(Cell::Choropleth { offer });
                }
                continue;
            }
        }
        if kind.id == chart_kinds::POINT_MAP {
            match coordinate_pair(columns) {
                Some((lon_i, lat_i, _)) if cells.len() < CHART_CELLS => {
                    let lon_col = &columns[lon_i];
                    let lat_col = &columns[lat_i];
                    let lon = &lon_col.name;
                    let lat = &lat_col.name;
                    let lon_expr = lon_col.is_struct_field().then(|| lon_col.sql_expr());
                    let lat_expr = lat_col.is_struct_field().then(|| lat_col.sql_expr());
                    let backdrop =
                        allow_backdrop.then(|| crate::dashboard::reaches_below_60s(lat_col));
                    let tooltip = crate::dashboard::point_map_tooltip_columns(columns, lon, lat);
                    let built = rebind_source_for_columns(
                        &chart_kinds::point_map_block_with_exprs(
                            lon,
                            lon_expr.as_deref(),
                            lat,
                            lat_expr.as_deref(),
                            backdrop,
                            &tooltip,
                        ),
                        table,
                        columns,
                    );
                    match built {
                        Ok(spec) => cells.push(Cell::Chart {
                            kind: kind.id,
                            title: kind.description.to_string(),
                            spec,
                        }),
                        Err(why) => misses.push(format!("{}: {why}", kind.description)),
                    }
                }
                Some(_) => {}
                None => {
                    let why = match kind.bind(&fields) {
                        Err(why) => why,
                        Ok(_) => format!(
                            "{}: no longitude and latitude pair among the columns",
                            kind.id
                        ),
                    };
                    misses.push(format!("{}: {why}", kind.description));
                }
            }
            continue;
        }
        match kind.bind(&fields) {
            Ok(binding) if cells.len() < CHART_CELLS => {
                let built = kind
                    .spec(&binding, &kind.options())
                    .and_then(|spec| rebind_source_for_columns(&spec, table, columns));
                match built {
                    Ok(spec) => cells.push(Cell::Chart {
                        kind: kind.id,
                        title: kind.description.to_string(),
                        spec,
                    }),
                    Err(why) => misses.push(format!("{}: {why}", kind.description)),
                }
            }
            Ok(_) => {}
            Err(why) => misses.push(format!("{}: {why}", kind.description)),
        }
    }

    let mut misses = misses.into_iter();
    while cells.len() < CHART_CELLS {
        let line = misses
            .next()
            .unwrap_or_else(|| "No other chart kind to suggest".to_string());
        cells.push(Cell::Reason { line });
    }

    let mut dashboard = Dashboard::of(path, columns);
    if allow_backdrop {
        dashboard = dashboard.with_countries_backdrop();
    }
    if dashboard.tiles().is_empty() {
        cells.push(Cell::Reason {
            line: "Summary dashboard: no column can be charted".to_string(),
        });
        return cells
            .try_into()
            .expect("three chart cells and a dashboard's reason make four");
    }
    let full = dashboard.to_spec();
    let preview = dashboard.to_preview_spec(PREVIEW_COLUMN_TILES);
    cells.push(
        match (rebind_source(&full, table), rebind_source(&preview, table)) {
            (Ok(spec), Ok(preview)) => Cell::Dashboard { spec, preview },
            (Ok(spec), Err(_)) => Cell::Dashboard {
                preview: spec.clone(),
                spec,
            },
            (Err(why), _) => Cell::Reason {
                line: format!("Summary dashboard: {why}"),
            },
        },
    );

    cells
        .try_into()
        .expect("three chart cells and a dashboard make four")
}

/// What the dashboard cell is headed with.
pub const DASHBOARD_TITLE: &str = "Summary dashboard for every column";

/// What the four-square says over a table with nothing to draw.
pub const NOTHING_TO_SUGGEST: &str =
    "No chart to suggest for this table. Put a column on the shelf above to start one.";

impl Cell {
    /// What the cell says it is: a chart's description, the dashboard's
    /// title, or the line a cell no kind could fill says.
    #[must_use]
    pub fn says(&self) -> &str {
        match self {
            Self::Chart { title, .. } => title,
            Self::Choropleth { offer } => &offer.description,
            Self::Dashboard { .. } => DASHBOARD_TITLE,
            Self::Reason { line } => line,
        }
    }

    /// The spec the cell loads when picked, when it carries one.
    #[must_use]
    pub fn spec(&self) -> Option<&str> {
        match self {
            Self::Chart { spec, .. } | Self::Dashboard { spec, .. } => Some(spec),
            Self::Reason { .. } | Self::Choropleth { .. } => None,
        }
    }

    /// The spec the cell draws as its preview inside the four-square.
    #[must_use]
    pub fn preview_spec(&self) -> Option<&str> {
        match self {
            Self::Chart { spec, .. } => Some(spec),
            Self::Dashboard { preview, .. } => Some(preview),
            Self::Reason { .. } | Self::Choropleth { .. } => None,
        }
    }

    /// Whether this cell's preview is a multi-tile dashboard laid out as a hero
    /// beside a column stack (`hconcat:`), which needs a minimum composition box
    /// before scaling into a small cell.
    fn is_multi_tile_dashboard_preview(&self) -> bool {
        matches!(self, Self::Dashboard { preview, .. } if preview.contains("\nhconcat:\n"))
    }

    /// What a cell that draws no picture says in its place: for the
    /// choropleth, what picking it writes, or why it cannot be picked.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Choropleth { offer } => Some(offer.greyed.clone().unwrap_or_else(|| {
                format!(
                    "Picking it adds the world's countries to the Protocol and joins {} to them.",
                    offer.column
                )
            })),
            _ => None,
        }
    }

    /// Whether the cell holds something to pick. One that no kind could fill
    /// is not drawn, and the cells beside it take its room.
    #[must_use]
    pub const fn is_offered(&self) -> bool {
        !matches!(self, Self::Reason { .. })
    }

    /// The short name in the cell's header: the kind's id in words, or
    /// `Dashboard`.
    fn header(&self) -> String {
        match self {
            Self::Chart { kind, .. } => in_words(&kind.to_string()),
            Self::Choropleth { .. } => in_words(&chart_kinds::CHOROPLETH.to_string()),
            Self::Dashboard { .. } => "Dashboard".to_string(),
            Self::Reason { .. } => String::new(),
        }
    }
}

/// A kind's id as a heading: `line-over-time` reads `Line over time`.
fn in_words(id: &str) -> String {
    let mut words = id.replace('-', " ");
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}

/// A cell's picture, composed into its body, or why it could not be.
pub(crate) type Picture = Result<crate::pipeline::Composed, String>;

/// A cell's picture as the canvas host last rastered it.
#[derive(Clone, Copy)]
struct Raster {
    dev: PixelSize,
    dark: bool,
    generation: u64,
    texture: egui::TextureId,
}

/// One cell picture returned by [`FourSquareWorker`].
pub(crate) struct CellPicture {
    generation: u64,
    pub(crate) index: usize,
    pub(crate) picture: Picture,
}

/// Waiting-step preview inputs attached to a thumbnail composition so
/// [`FourSquareWorker`] builds the step's preview table into a throwaway temp
/// folder off the UI thread without touching the Protocol folder.
pub(crate) struct StepThumbnail {
    pub(crate) step: crate::outcomes::PendingOperation,
    pub(crate) edits: Vec<brightfield_spec::edit::ChartEdit>,
    pub(crate) source_alias: Option<(String, String)>,
}

/// The chart a picture is of.
pub(crate) enum PictureOf {
    /// A spec's text, its tables given as whole paths.
    Text(String),
    /// A spec already read.
    Spec {
        spec: Box<brightfield_spec::ast::Spec>,
        /// The folder its relative files are under.
        dir: Option<std::path::PathBuf>,
        /// The plots to draw, as the window places them; every plot without it.
        placements: Option<Vec<crate::pipeline::PlotPlacement>>,
        /// Read-only snapshot of the live chart's landed pictures, so thumbnails
        /// reuse them without starting new reads.
        pictures: Option<crate::pictures::PictureStore>,
        /// Optional waiting Protocol step to materialise in a throwaway temp
        /// folder before applying its chart edits and composing the thumbnail.
        waiting_step: Option<Box<StepThumbnail>>,
    },
}

/// One cell specification handed to [`FourSquareWorker`].
pub(crate) struct CellJob {
    pub(crate) index: usize,
    pub(crate) source: PictureOf,
    pub(crate) viewport: brightfield_spec::layout::Rect,
}

/// A batch of cell compositions requested for one four-square generation.
struct ComposeJob {
    generation: u64,
    cells: Vec<CellJob>,
    mode: Mode,
    cancel: Arc<AtomicBool>,
    send: mpsc::Sender<CellPicture>,
    wake: egui::Context,
}

/// Active background composition awaiting cell pictures on the UI thread.
pub(crate) struct InFlight {
    generation: u64,
    cancel: Arc<AtomicBool>,
    pub(crate) rx: mpsc::Receiver<CellPicture>,
    pub(crate) remaining: usize,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Single-slot latest-request-wins background worker for four-square previews.
///
/// Mirrors `ShelfWorker` and `ReportPreviewWorker`: at most one composition
/// batch runs at a time, a newer request cancels the running batch between
/// cells and replaces any queued request, and dropping joins the thread.
/// Owned by the window rather than each [`FourSquare`] so picking a cell or
/// leaving a draft cancels immediately without blocking the UI thread on an
/// in-progress cell; the thread is joined only on window teardown.
#[derive(Default)]
pub struct FourSquareWorker {
    next: Arc<Mutex<Option<ComposeJob>>>,
    busy: Arc<AtomicBool>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Drop for FourSquareWorker {
    fn drop(&mut self) {
        self.withdraw();
        let workers =
            std::mem::take(&mut *self.workers.lock().unwrap_or_else(PoisonError::into_inner));
        crate::data_grid::join_preview_workers(workers);
    }
}

impl FourSquareWorker {
    /// Cancel and drop any queued composition batch not yet taken by the
    /// worker thread, without waiting for a cell already running.
    pub(crate) fn withdraw(&self) {
        if let Some(job) = self
            .next
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            job.cancel.store(true, Ordering::Release);
        }
    }

    /// Ask for `cells`' pictures in `mode`, in order, in place of any batch
    /// asked for before. Dropping what this returns stops the batch between
    /// two pictures.
    ///
    /// # Errors
    ///
    /// When no thread could be started to draw on.
    pub(crate) fn compose(
        &self,
        generation: u64,
        cells: Vec<CellJob>,
        mode: Mode,
        wake: &egui::Context,
    ) -> std::io::Result<InFlight> {
        let remaining = cells.len();
        let (send, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.ask(ComposeJob {
            generation,
            cells,
            mode,
            cancel: Arc::clone(&cancel),
            send,
            wake: wake.clone(),
        })?;
        Ok(InFlight {
            generation,
            cancel,
            rx,
            remaining,
        })
    }

    fn ask(&self, job: ComposeJob) -> std::io::Result<()> {
        if let Some(old) = self
            .next
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(job)
        {
            old.cancel.store(true, Ordering::Release);
        }
        if self.busy.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let next = Arc::clone(&self.next);
        let busy = Arc::clone(&self.busy);
        let spawned = std::thread::Builder::new()
            .name("four-square-preview".to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || Self::serve(&next, &busy));
        match spawned {
            Ok(worker) => {
                let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
                workers.retain(|w| !w.is_finished());
                workers.push(worker);
                Ok(())
            }
            Err(e) => {
                self.next
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                self.busy.store(false, Ordering::Release);
                Err(e)
            }
        }
    }

    fn serve(next: &Mutex<Option<ComposeJob>>, busy: &AtomicBool) {
        loop {
            let taken = next.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(job) = taken {
                let ComposeJob {
                    generation,
                    cells,
                    mode,
                    cancel,
                    send,
                    wake,
                } = job;
                for cell in cells {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let picture = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        compose_preview_cell(&cell.source, cell.viewport, mode)
                    }))
                    .unwrap_or_else(|_| Err("composing the suggestion preview failed".to_string()));
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let sent = send
                        .send(CellPicture {
                            generation,
                            index: cell.index,
                            picture,
                        })
                        .is_ok();
                    wake.request_repaint();
                    if !sent {
                        break;
                    }
                }
                continue;
            }
            busy.store(false, Ordering::Release);
            let waiting = next
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some();
            if !waiting || busy.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    }
}

/// Compose one four-square cell spec into `viewport` in `mode`, materialising
/// small local files once per cell so multi-mark previews do not re-parse disk
/// files on every mark query.
fn compose_preview_cell(
    source: &PictureOf,
    viewport: brightfield_spec::layout::Rect,
    mode: Mode,
) -> Picture {
    use crate::pipeline::LiveDashboard;
    let _temp_step_dir;
    let mut loaded = match source {
        PictureOf::Text(text) => {
            _temp_step_dir = None;
            LiveDashboard::load_str_unsampled(text, None)?
        }
        PictureOf::Spec {
            spec,
            dir,
            waiting_step,
            ..
        } => {
            let mut spec = (**spec).clone();
            if let Some(step_thumb) = waiting_step {
                let tmp = tempfile::Builder::new()
                    .prefix("brightfield-thumb-step-")
                    .tempdir()
                    .map_err(|e| format!("Could not create temp folder for preview: {e}"))?;
                let parquet = tmp.path().join("step.parquet");
                let built = step_thumb.step.operation_model()?;
                let alias = step_thumb
                    .source_alias
                    .as_ref()
                    .map(|(from, to)| (from.as_str(), to.as_str()));
                brightfield_engine::preview_chart_step_to_parquet(
                    &spec,
                    dir.as_deref(),
                    alias,
                    &step_thumb.step.step_name,
                    &built.model,
                    &parquet,
                )?;
                spec.data.insert(
                    step_thumb.step.step_name.clone(),
                    brightfield_spec::ast::DataSource {
                        kind: brightfield_spec::ast::DataSourceKind::File(
                            parquet.to_string_lossy().into_owned(),
                        ),
                        extras: Default::default(),
                    },
                );
                spec = crate::outcomes::apply_edits(&spec, &step_thumb.edits)
                    .map_err(|e| format!("Could not apply step edits: {e}"))?
                    .ok_or_else(|| "Step outcome edits produced no change".to_string())?;
                _temp_step_dir = Some(tmp);
            } else {
                _temp_step_dir = None;
            }
            LiveDashboard::load_parsed_unsampled(
                brightfield_spec::parse::ParseOutput {
                    spec,
                    warnings: Vec::new(),
                    base_dir: dir.clone(),
                },
                None,
                dir.as_deref(),
            )?
        }
    };
    loaded.materialise_small_files();
    let mut live = loaded.sampled();
    if let PictureOf::Spec {
        pictures: Some(pictures),
        ..
    } = source
    {
        live.set_pictures(pictures.clone());
    }
    live.set_viewport(viewport);
    live.set_mode(mode);
    let PictureOf::Spec {
        placements: placements @ Some(_),
        ..
    } = source
    else {
        return live.present();
    };
    live.set_plot_placements(placements.clone());
    let drawn = live.present()?;
    // The plots left out had a share of the width, which the ones drawn take:
    // the page is laid out wider by as much, with its rows already read.
    let share = f64::from(drawn.width) / viewport.width;
    if share <= 0.0 || share >= 0.99 {
        return Ok(drawn);
    }
    live.set_viewport(brightfield_spec::layout::Rect {
        width: viewport.width / share,
        ..viewport
    });
    live.present()
}

/// Composition viewport for cell `index` inside a cell body of `body` points.
///
/// A multi-tile dashboard preview composes at least
/// [`MIN_DASHBOARD_PREVIEW_WIDTH`] × [`MIN_DASHBOARD_PREVIEW_HEIGHT`] while
/// preserving `body`'s aspect ratio, then fit-scales into the cell on raster.
fn cell_viewport(cell: &Cell, body: egui::Vec2) -> brightfield_spec::layout::Rect {
    if !cell.is_multi_tile_dashboard_preview() || body.x < 1.0 || body.y < 1.0 {
        return viewport(body);
    }
    let scale = (MIN_DASHBOARD_PREVIEW_WIDTH / body.x)
        .max(MIN_DASHBOARD_PREVIEW_HEIGHT / body.y)
        .max(1.0);
    viewport(body * scale)
}

/// **The four-square as the window holds it**: the four cells over one node,
/// the cell the arrow keys are on, and each cell's picture, composed off the
/// UI thread at the size the cells were last drawn at and in that mode.
pub struct FourSquare {
    node: String,
    cells: [Cell; 4],
    /// Each cell's full spec with the node's rows given it: what a pick loads.
    sources: [Option<String>; 4],
    /// Each cell's preview spec with the node's rows given it: what the worker
    /// composes for display.
    preview_sources: [Option<String>; 4],
    cursor: usize,
    entered: bool,
    focused: bool,
    pictures: [Option<Picture>; 4],
    picture_generations: [u64; 4],
    composed_at: Option<([egui::Vec2; 4], Mode)>,
    pending: Option<([egui::Vec2; 4], Instant)>,
    generation: u64,
    in_flight: Option<InFlight>,
    rasters: [Option<Raster>; 4],
    drawn: [egui::Rect; 4],
}

/// Bind `spec`'s `table` rows to `file`, and bind `countries` to the bundled
/// backdrop Parquet when `spec` carries a countries backdrop layer.
fn bind_cell_rows(spec: &str, table: &str, file: &Path) -> Option<String> {
    let mut bound = crate::draft::with_node_rows(spec, table, file).ok()?;
    let needs_countries = !table.eq_ignore_ascii_case(crate::boundaries::COUNTRIES)
        && crate::protocol_panels::protocol_tables(&bound)
            .iter()
            .any(|name| name == crate::boundaries::COUNTRIES);
    if needs_countries {
        if let Some(countries) = crate::boundaries::bundled_backdrop_copy() {
            bound = crate::draft::with_node_rows(&bound, crate::boundaries::COUNTRIES, &countries)
                .ok()?;
        }
    }
    Some(bound)
}

impl FourSquare {
    /// The four-square over `node`, whose table the cells read as `table`
    /// from the rows in `file`.
    #[must_use]
    pub fn new(node: &str, cells: [Cell; 4], table: &str, file: &Path) -> Self {
        let sources = std::array::from_fn(|i| {
            cells[i]
                .spec()
                .and_then(|spec| bind_cell_rows(spec, table, file))
        });
        let preview_sources = std::array::from_fn(|i| {
            cells[i]
                .preview_spec()
                .and_then(|spec| bind_cell_rows(spec, table, file))
        });
        let cursor = cells.iter().position(Cell::is_offered).unwrap_or(0);
        Self {
            node: node.to_string(),
            cells,
            sources,
            preview_sources,
            cursor,
            entered: false,
            focused: false,
            pictures: Default::default(),
            picture_generations: [0; 4],
            composed_at: None,
            pending: None,
            generation: 0,
            in_flight: None,
            rasters: [None; 4],
            drawn: [egui::Rect::NOTHING; 4],
        }
    }

    /// The node the cells were chosen for.
    #[must_use]
    pub fn node(&self) -> &str {
        &self.node
    }

    /// The cells.
    #[must_use]
    pub const fn cells(&self) -> &[Cell; 4] {
        &self.cells
    }

    /// Each cell's spec with the node's rows given it: what a pick loads.
    #[must_use]
    pub fn source(&self, cell: usize) -> Option<&str> {
        self.sources.get(cell)?.as_deref()
    }

    /// The cell the arrow keys are on.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Where each cell was drawn on the last frame.
    #[must_use]
    pub const fn drawn(&self) -> &[egui::Rect; 4] {
        &self.drawn
    }

    /// Say whether the chart pane has the keys, so the cursor is ringed.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// **Take a key the chart pane was given**: an arrow moves the cursor to
    /// the cell beside it as they are laid out, and Enter picks the cell it is
    /// on, which the next [`draw`] answers. Answers whether the key was one of
    /// these.
    pub fn key(&mut self, key: egui::Key) -> bool {
        let offered: Vec<usize> = (0..self.cells.len())
            .filter(|&i| self.cells[i].is_offered())
            .collect();
        let Some(at) = offered.iter().position(|&i| i == self.cursor) else {
            return false;
        };
        let to = match key {
            egui::Key::ArrowLeft => at - at % 2,
            egui::Key::ArrowRight => at - at % 2 + 1,
            egui::Key::ArrowUp => at % 2,
            egui::Key::ArrowDown => at % 2 + 2,
            egui::Key::Enter => {
                self.entered = true;
                return true;
            }
            _ => return false,
        };
        // Of three cells the last has the whole second row, so moving down
        // from either above it lands there; a lone row has nothing below.
        let to = match key {
            egui::Key::ArrowDown if offered.len() > 2 => to.min(offered.len() - 1),
            _ => to,
        };
        if let Some(&cell) = offered.get(to) {
            self.cursor = cell;
        }
        true
    }

    /// The canvas slots the cells' pictures are rastered into, for the sweep
    /// that frees the slots of panes that have gone.
    pub fn raster_keys(&self) -> impl Iterator<Item = PaneKey> + '_ {
        self.rasters
            .iter()
            .enumerate()
            .filter(|(_, r)| r.is_some())
            .map(|(i, _)| cell_key(i))
    }

    /// Whether the worker is currently composing one or more cell previews.
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.in_flight.is_some()
    }

    /// How many cells have a composed picture ready (a test hook).
    #[must_use]
    pub fn ready_pictures(&self) -> usize {
        self.pictures
            .iter()
            .filter(|picture| matches!(picture, Some(Ok(_))))
            .count()
    }

    /// The composed picture for `cell`, if one has landed (a test hook).
    #[must_use]
    pub fn picture(&self, cell: usize) -> Option<&crate::pipeline::Composed> {
        self.pictures.get(cell)?.as_ref()?.as_ref().ok()
    }

    /// Drain any cell pictures the background worker has finished since the
    /// last frame. Returns whether any picture landed.
    pub fn poll(&mut self) -> bool {
        let Some(in_flight) = self.in_flight.as_mut() else {
            return false;
        };
        let mut landed = false;
        let mut disconnected = false;
        loop {
            match in_flight.rx.try_recv() {
                Ok(msg) => {
                    if msg.generation == in_flight.generation && msg.index < 4 {
                        self.pictures[msg.index] = Some(msg.picture);
                        self.picture_generations[msg.index] += 1;
                        in_flight.remaining = in_flight.remaining.saturating_sub(1);
                        landed = true;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected || in_flight.remaining == 0 {
            self.in_flight = None;
        }
        landed
    }

    /// Compose each cell's picture into `body` in `mode` on the background
    /// worker when that is not what they were last requested at: at once for
    /// a change of mode or the first frame's size, and once a new size has
    /// held for a moment, as the panel tiles are.
    fn compose_for(
        &mut self,
        bodies: [egui::Vec2; 4],
        mode: Mode,
        ctx: &egui::Context,
        worker: &FourSquareWorker,
    ) {
        if !bodies.iter().any(|b| b.x >= 1.0 && b.y >= 1.0) {
            return;
        }
        let Some((at, was)) = self.composed_at else {
            self.recompose(bodies, mode, ctx, worker);
            return;
        };
        if same_sizes(&at, &bodies) && was == mode {
            self.pending = None;
            return;
        }
        if was != mode {
            self.recompose(bodies, mode, ctx, worker);
            return;
        }
        match self.pending {
            Some((size, since)) if same_sizes(&size, &bodies) => {
                if since.elapsed() >= RESIZE_SETTLE {
                    self.recompose(bodies, mode, ctx, worker);
                } else {
                    ctx.request_repaint_after(RESIZE_SETTLE);
                }
            }
            _ => {
                self.pending = Some((bodies, Instant::now()));
                ctx.request_repaint_after(RESIZE_SETTLE);
            }
        }
    }

    fn recompose(
        &mut self,
        bodies: [egui::Vec2; 4],
        mode: Mode,
        ctx: &egui::Context,
        worker: &FourSquareWorker,
    ) {
        self.in_flight = None;
        self.generation += 1;
        let generation = self.generation;
        self.composed_at = Some((bodies, mode));
        self.pending = None;

        let jobs: Vec<CellJob> = self
            .preview_sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                let source = source.as_ref()?.clone();
                let vp = cell_viewport(&self.cells[index], bodies[index]);
                Some(CellJob {
                    index,
                    source: PictureOf::Text(source),
                    viewport: vp,
                })
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        match worker.compose(generation, jobs, mode, ctx) {
            Ok(in_flight) => self.in_flight = Some(in_flight),
            Err(err) => {
                for (index, source) in self.preview_sources.iter().enumerate() {
                    if source.is_some() {
                        self.pictures[index] =
                            Some(Err(format!("could not start preview worker: {err}")));
                        self.picture_generations[index] += 1;
                    }
                }
            }
        }
    }
}

/// Whether two sets of cell sizes are the same to within a point.
fn same_sizes(a: &[egui::Vec2; 4], b: &[egui::Vec2; 4]) -> bool {
    a.iter()
        .zip(b)
        .all(|(a, b)| (*a - *b).abs().max_elem() <= 1.0)
}

/// The raster slot key of the cell at `index`.
fn cell_key(index: usize) -> PaneKey {
    const KEYS: [&str; 4] = [
        "four-square-0",
        "four-square-1",
        "four-square-2",
        "four-square-3",
    ];
    PaneKey::new(ItemId::new(KEYS[index]))
}

/// The rects of `count` cells across `area`: two to a row, the panel tiles'
/// gap between them, with no floor on their size. A last cell with no
/// neighbour takes its whole row.
#[must_use]
pub fn cell_rects(area: egui::Rect, count: usize) -> Vec<egui::Rect> {
    let rows = count.div_ceil(2).max(1);
    let h = ((area.height() - (rows - 1) as f32 * TILE_GAP) / rows as f32).max(0.0);
    let half = ((area.width() - TILE_GAP) / 2.0).max(0.0);
    (0..count)
        .map(|i| {
            let (row, column) = (i / 2, i % 2);
            let alone = column == 0 && i + 1 == count;
            egui::Rect::from_min_size(
                area.min
                    + egui::vec2(
                        column as f32 * (half + TILE_GAP),
                        row as f32 * (h + TILE_GAP),
                    ),
                egui::vec2(if alone { area.width() } else { half }, h),
            )
        })
        .collect()
}

/// **Draw the four-square across `area`**, and answer the cell picked: by a
/// click on it, or by Enter on the cell the arrow keys moved to
/// ([`FourSquare::key`]).
///
/// Each cell is a pane frame headed with its kind, its description at the
/// head of its body and its picture under that, composed at the body's size
/// and rastered through `host` into a slot of its own. A window with no
/// device behind it draws the frames and the words, and leaves the pictures
/// out. A cell no kind could fill is not drawn, and a table no kind fits says
/// so in one sentence ([`NOTHING_TO_SUGGEST`]).
pub fn draw(
    ui: &mut egui::Ui,
    area: egui::Rect,
    cells: &mut FourSquare,
    worker: &FourSquareWorker,
    host: Option<&mut EguiCanvasHost>,
    mode: Mode,
) -> Option<usize> {
    cells.poll();
    let offered: Vec<usize> = (0..cells.cells.len())
        .filter(|&i| cells.cells[i].is_offered())
        .collect();
    let rects = cell_rects(area, offered.len());
    cells.drawn = [egui::Rect::NOTHING; 4];
    for (&index, &rect) in offered.iter().zip(&rects) {
        cells.drawn[index] = rect;
    }
    if offered.is_empty() {
        let ink = chrome::colour(semantic(mode.is_dark()).text.secondary);
        let mut job = egui::text::LayoutJob::single_section(
            NOTHING_TO_SUGGEST.to_string(),
            egui::TextFormat::simple(ui_font(), ink),
        );
        job.wrap.max_width = area.width();
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(area.min, galley, ink);
        cells.entered = false;
        return None;
    }
    let caption = caption_height(ui);
    let picture_body = |rect: egui::Rect| {
        let mut body = crate::panel_tiles::body_of(rect);
        body.min.y += caption;
        body
    };
    let bodies = cells.drawn.map(|rect| {
        if rect.is_positive() {
            picture_body(rect).size().max(egui::Vec2::ZERO)
        } else {
            egui::Vec2::ZERO
        }
    });
    cells.compose_for(bodies, mode, ui.ctx(), worker);
    if cells.is_composing() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    let ppp = ui.ctx().pixels_per_point();
    let sem = semantic(mode.is_dark());
    let mut host = host;
    let mut picked = std::mem::take(&mut cells.entered).then_some(cells.cursor);
    for (index, rect) in offered.into_iter().zip(rects.iter().copied()) {
        let cell = &cells.cells[index];
        let subject = Subject::new(cell.header(), Icon("chart-bar"), BindingContext::Workspace);
        let mut frame = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        frame.shrink_clip_rect(rect.intersect(ui.clip_rect()));
        let body_ui = chrome::pane_frame(&mut frame, &subject, true, mode);
        let body = body_ui.max_rect();
        let ink = sem.text.primary;
        let mut job = egui::text::LayoutJob::single_section(
            cell.says().to_string(),
            egui::TextFormat::simple(ui_font(), chrome::colour(ink)),
        );
        job.wrap.max_width = body.width();
        job.wrap.max_rows = CAPTION_ROWS;
        let galley = body_ui.painter().layout_job(job);
        body_ui
            .painter()
            .galley(body.min, galley, chrome::colour(ink));
        let page_box = picture_body(rect);
        if let Some(Some(Ok(composed))) = cells.pictures.get(index) {
            let composed_size = egui::vec2(composed.width as f32, composed.height as f32);
            let fit = if composed_size.x > page_box.width() || composed_size.y > page_box.height() {
                (page_box.width().max(1.0) / composed_size.x.max(1.0))
                    .min(page_box.height().max(1.0) / composed_size.y.max(1.0))
                    .clamp(0.01, 1.0)
            } else {
                1.0
            };
            let size = composed_size * fit;
            let page = egui::Rect::from_min_size(page_box.min, size);
            if let Some(host) = host.as_deref_mut() {
                let dev = PixelSize {
                    width: (size.x * ppp).round().max(1.0) as u32,
                    height: (size.y * ppp).round().max(1.0) as u32,
                };
                let generation = cells.picture_generations[index];
                let stale = cells.rasters[index].is_none_or(|r| {
                    r.dev != dev || r.dark != mode.is_dark() || r.generation != generation
                });
                if stale {
                    let base = Color::from_token(sem.surfaces.raised);
                    let mut scaled = vello::Scene::new();
                    scaled.append(
                        &composed.scene,
                        Some(kurbo::Affine::scale(f64::from(fit * ppp))),
                    );
                    let texture = host.present_keyed(cell_key(index), &scaled, dev, base);
                    cells.rasters[index] = Some(Raster {
                        dev,
                        dark: mode.is_dark(),
                        generation,
                        texture,
                    });
                }
                if let Some(raster) = cells.rasters[index] {
                    body_ui.painter().image(
                        raster.texture,
                        page,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }
            }
            if (fit - 1.0).abs() <= f32::EPSILON {
                crate::legend::draw_right(&body_ui, page.min, composed);
                crate::legend::draw_below(&body_ui, page.min, composed, composed.mode);
                crate::legend::draw_page_legends(&body_ui, page.min, composed);
            }
        } else if let Some(why) = cell.note().or_else(|| match cells.pictures.get(index) {
            Some(Some(Err(why))) => Some(why.clone()),
            _ if cells.preview_sources[index].is_some() && cells.is_composing() => {
                Some("Drawing…".to_string())
            }
            _ => None,
        }) {
            let mut job = egui::text::LayoutJob::single_section(
                why,
                egui::TextFormat::simple(ui_font(), chrome::colour(sem.text.secondary)),
            );
            job.wrap.max_width = page_box.width();
            let galley = body_ui.painter().layout_job(job);
            body_ui
                .painter()
                .galley(page_box.min, galley, chrome::colour(sem.text.secondary));
        }
        if cells.focused && index == cells.cursor {
            meridian_egui::widgets::focus_ring(&body_ui, rect, meridian_design::radius::CONTROL);
        }
        let response = ui
            .interact(
                rect.intersect(ui.clip_rect()),
                ui.id().with(("four-square", index)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            cells.cursor = index;
            picked = Some(index);
        }
    }
    picked
}

/// How many lines of its description a chart cell shows above its picture.
const CAPTION_ROWS: usize = 2;

/// The room the description takes at the head of a cell's body.
fn caption_height(ui: &egui::Ui) -> f32 {
    let row = ui
        .painter()
        .layout_no_wrap("X".to_string(), ui_font(), egui::Color32::PLACEHOLDER)
        .size()
        .y;
    row * CAPTION_ROWS as f32 + spacing::SPACE_2
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::SemanticType;

    fn column(name: &str, type_name: &str, distinct: u64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: type_name.to_string(),
            non_null: 100,
            nulls: 0,
            distinct,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn ranged(name: &str, min: &str, max: &str) -> ColumnProfile {
        ColumnProfile {
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            ..column(name, "DOUBLE", 50)
        }
    }

    fn mixed() -> Vec<ColumnProfile> {
        vec![
            column("price", "DOUBLE", 90),
            column("quantity", "DOUBLE", 40),
            column("sold", "DATE", 30),
            column("region", "VARCHAR", 4),
        ]
    }

    fn path() -> &'static Path {
        Path::new("sales.parquet")
    }

    fn kinds_of(cells: &[Cell; 4]) -> Vec<ChartKindId> {
        cells
            .iter()
            .filter_map(|c| match c {
                Cell::Chart { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect()
    }

    fn spec_of(cell: &Cell) -> Option<&str> {
        match cell {
            Cell::Chart { spec, .. } | Cell::Dashboard { spec, .. } => Some(spec),
            Cell::Reason { .. } | Cell::Choropleth { .. } => None,
        }
    }

    #[test]
    fn the_first_three_applicable_kinds_fill_the_chart_cells_in_registry_order() {
        let cells = suggestions(&mixed(), "Sales", path(), None);
        assert_eq!(
            kinds_of(&cells),
            vec![
                chart_kinds::BINNED_HISTOGRAM,
                chart_kinds::SCATTER,
                chart_kinds::COUNTS_OVER_TIME
            ]
        );
        if let Cell::Chart { title, .. } = &cells[0] {
            assert_eq!(
                title,
                chart_kinds::find(chart_kinds::BINNED_HISTOGRAM)
                    .unwrap()
                    .description
            );
        }
    }

    #[test]
    fn one_category_fills_one_cell_and_says_why_for_the_other_two() {
        let columns = vec![column("region", "VARCHAR", 4)];
        let cells = suggestions(&columns, "Sales", path(), None);
        let reg = chart_kinds::registry();
        let fields = chart_kinds::fields_of(&columns);
        assert_eq!(kinds_of(&cells), vec![crate::ranked_bars::KIND_ID]);
        // The inapplicable kinds in registry order, each with its bind error.
        let expected: Vec<String> = reg
            .kinds()
            .iter()
            .filter(|k| !k.accepts(&fields))
            .take(2)
            .map(|k| format!("{}: {}", k.description, k.bind(&fields).unwrap_err()))
            .collect();
        let lines: Vec<&str> = cells
            .iter()
            .filter_map(|c| match c {
                Cell::Reason { line } => Some(line.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(lines, expected);
    }

    #[test]
    fn the_fourth_cell_is_the_generated_dashboard_over_the_node_by_name() {
        let cells = suggestions(&mixed(), "Sales", path(), None);
        let Cell::Dashboard { spec, .. } = &cells[3] else {
            panic!("cell 3 is the dashboard");
        };
        assert!(spec.contains("from: Sales"), "{spec}");
        assert!(!spec.contains("from: opened"), "{spec}");
    }

    #[test]
    fn no_suggested_spec_reads_opened() {
        let mut stamped = mixed();
        stamped.push(column("seen", "TIMESTAMP", 90));
        for columns in [mixed(), stamped] {
            let cells = suggestions(&columns, "Sales", path(), None);
            for cell in &cells {
                let Some(spec) = spec_of(cell) else { continue };
                let doc: serde_yaml::Value = serde_yaml::from_str(spec).expect("parses");
                let text = serde_yaml::to_string(&doc).unwrap();
                assert!(!text.contains("from: opened"), "{text}");
            }
        }
    }

    #[test]
    fn a_column_named_with_a_quote_and_a_space_binds_and_parses() {
        let columns = vec![
            column("price ($)", "DOUBLE", 90),
            column("it's here", "DOUBLE", 40),
            column("sold", "DATE", 30),
        ];
        let cells = suggestions(&columns, "Sales", path(), None);
        assert!(!kinds_of(&cells).is_empty());
        for cell in &cells {
            if let Some(spec) = spec_of(cell) {
                serde_yaml::from_str::<serde_yaml::Value>(spec).expect("parses");
            }
        }
    }

    #[test]
    fn a_table_with_a_coordinate_pair_offers_the_point_map_bound_to_it() {
        let columns = vec![
            ranged("longitude", "-120.5", "150.2"),
            ranged("latitude", "-40.0", "60.0"),
            column("region", "VARCHAR", 4),
        ];
        let cells = suggestions(&columns, "Sites", path(), None);
        let map = cells.iter().find_map(|c| match c {
            Cell::Chart { kind, spec, .. } if *kind == chart_kinds::POINT_MAP => Some(spec),
            _ => None,
        });
        let spec = map.expect("the map is among the suggestions");
        assert!(spec.contains("longitude"), "{spec}");
        assert!(spec.contains("latitude"), "{spec}");
        assert!(spec.contains("Sites"), "{spec}");
    }

    /// A timestamp column is drawn through a derived bucket, so the dashboard
    /// declares a query over the node's table rather than a file, and every
    /// column a tile draws is the table's or derived in the spec.
    #[test]
    fn a_timestamp_node_gives_a_dashboard_that_derives_over_the_table() {
        let columns = vec![
            column("price", "DOUBLE", 90),
            column("seen", "TIMESTAMP", 90),
        ];
        let cells = suggestions(&columns, "Events", path(), None);
        let Cell::Dashboard { spec, .. } = &cells[3] else {
            panic!("cell 3 is the dashboard");
        };
        assert!(!spec.contains("file:"), "{spec}");
        let doc: serde_yaml::Value = serde_yaml::from_str(spec).unwrap();
        let sql = doc["data"]["Events_derived"]
            .as_str()
            .expect("the derived view is a query");
        assert!(sql.contains("FROM \"Events\""), "{sql}");
        assert!(doc["data"].get(crate::data_file::ROWS).is_none(), "{spec}");
        assert!(spec.contains("from: Events_derived"), "{spec}");
        assert!(!spec.contains("from: opened"), "{spec}");
        // The bucket column a tile draws is the one the query derives.
        let bucket = crate::resample::derived_name(
            "seen",
            crate::resample::step_for(&columns[1]),
            &["price".to_string(), "seen".to_string()],
        );
        assert!(spec.contains(&bucket), "{spec}");
        assert!(sql.contains(&bucket), "{sql}");
    }

    /// The derived dashboard a timestamp node suggests loads over the node's
    /// rows: the query reads the table by name, and the table's rows are given
    /// it under that name, as a pick loads them.
    #[test]
    fn a_timestamp_nodes_dashboard_loads_over_its_rows() {
        let dir = tempfile::tempdir().expect("a folder");
        let csv = dir.path().join("events.csv");
        let mut text = String::from("seen,price\n");
        for day in 1..=28 {
            text.push_str(&format!("2024-02-{day:02} 10:00:00,{}\n", day * 3));
        }
        std::fs::write(&csv, text).expect("the rows");
        let columns = vec![
            column("seen", "TIMESTAMP", 28),
            column("price", "BIGINT", 28),
        ];
        let square = FourSquare::new(
            "asset.events.events",
            suggestions(&columns, "events", &csv, None),
            "events",
            &csv,
        );
        let source = square.source(3).expect("the dashboard cell has a source");
        let mut live = crate::pipeline::LiveDashboard::load_str(source, None)
            .unwrap_or_else(|e| panic!("the dashboard does not load: {e}\n{source}"));
        live.present()
            .unwrap_or_else(|e| panic!("the dashboard does not draw: {e}\n{source}"));
    }

    #[test]
    fn two_plain_measures_offer_no_map() {
        let columns = vec![
            column("price", "DOUBLE", 90),
            column("quantity", "DOUBLE", 40),
        ];
        let cells = suggestions(&columns, "Sales", path(), None);
        assert!(!kinds_of(&cells).contains(&chart_kinds::POINT_MAP));
    }

    /// A table with a column of countries is offered the choropleth in the
    /// registry's order of preference, after the histogram of its measure: a
    /// cell that draws no picture, and says what picking it writes.
    #[test]
    fn a_column_of_countries_is_offered_a_choropleth_in_its_place() {
        let columns = vec![
            column("country", "VARCHAR", 30),
            column("amount", "DOUBLE", 90),
        ];
        let cells = suggestions(&columns, "Orders", path(), Some(Path::new("shop")));
        assert_eq!(kinds_of(&cells)[0], chart_kinds::BINNED_HISTOGRAM);
        let Cell::Choropleth { offer } = &cells[1] else {
            panic!("the second cell is not the choropleth: {cells:?}");
        };
        assert_eq!(offer.column, "country");
        assert_eq!(offer.greyed, None);
        assert_eq!(cells[1].header(), "Choropleth");
        assert!(
            cells[1].spec().is_none(),
            "the map draws before it is picked"
        );
        let note = cells[1]
            .note()
            .expect("the cell says what picking it writes");
        assert!(note.contains("joins country"), "{note}");
    }

    /// With no Protocol a form may add a step to, the choropleth is still
    /// offered, and its cell says why it cannot be picked.
    #[test]
    fn without_a_protocol_the_choropleth_says_why_it_cannot_be_picked() {
        let columns = vec![column("country", "VARCHAR", 30)];
        let cells = suggestions(&columns, "Orders", path(), None);
        let offered = cells
            .iter()
            .find(|c| matches!(c, Cell::Choropleth { .. }))
            .expect("the choropleth is offered");
        let Cell::Choropleth { offer } = offered else {
            unreachable!()
        };
        let greyed = offer.greyed.clone().expect("the offer is greyed");
        assert_eq!(offered.note(), Some(greyed));
    }

    /// A table with no column of countries is offered no choropleth.
    #[test]
    fn no_column_of_countries_offers_no_choropleth() {
        let cells = suggestions(&mixed(), "Sales", path(), Some(Path::new("shop")));
        assert!(
            !cells.iter().any(|c| matches!(c, Cell::Choropleth { .. })),
            "{cells:?}"
        );
    }

    /// A wide table's dashboard cell keeps every column in the picked spec,
    /// while its preview spec caps the stacked column tiles and suppresses
    /// rotated y-axis titles so narrow tiles never collide vertically.
    #[test]
    fn dashboard_preview_caps_wide_tables_and_suppresses_rotated_tile_y_labels() {
        let columns = vec![
            ranged("longitude", "-179.9", "179.9"),
            ranged("latitude", "-60.0", "70.0"),
            column("time", "TIMESTAMP", 120),
            column("depth", "DOUBLE", 90),
            column("mag", "DOUBLE", 50),
            column("magType", "VARCHAR", 5),
            column("nst", "BIGINT", 40),
            column("gap", "DOUBLE", 60),
            column("dmin", "DOUBLE", 70),
            column("rms", "DOUBLE", 80),
            column("net", "VARCHAR", 6),
        ];
        let cells = suggestions(&columns, "earthquakes", path(), None);
        let Cell::Dashboard { spec, preview } = &cells[3] else {
            panic!("cell 3 is the dashboard");
        };

        let full_parsed = brightfield_spec::parse_spec(spec, brightfield_spec::Format::Yaml)
            .expect("full dashboard spec parses")
            .spec;
        let preview_parsed = brightfield_spec::parse_spec(preview, brightfield_spec::Format::Yaml)
            .expect("preview dashboard spec parses")
            .spec;

        let full_plots = brightfield_spec::layout::collect_plot_nodes(&full_parsed);
        let preview_plots = brightfield_spec::layout::collect_plot_nodes(&preview_parsed);

        assert!(
            full_plots.len() > PREVIEW_COLUMN_TILES + 1,
            "fixture must have more plots than the preview cap: {}",
            full_plots.len()
        );
        assert_eq!(
            preview_plots.len(),
            PREVIEW_COLUMN_TILES + 1,
            "preview must hold the hero plus {PREVIEW_COLUMN_TILES} column tiles"
        );
        for (_, plot) in &preview_plots[1..] {
            assert_eq!(
                plot.attributes.get("yLabel"),
                Some(&brightfield_spec::ast::SpecValue::Null),
                "stacked preview tile should suppress rotated yLabel"
            );
        }
        assert!(preview.contains("from: earthquakes"), "{preview}");
        assert!(!preview.contains("from: opened"), "{preview}");

        // A categorical column's ranked-bar preview suppresses yLabel without
        // mislabelling the count x-axis with the category column's name.
        let categorical = vec![
            column("price", "DOUBLE", 90),
            column("region", "VARCHAR", 4),
        ];
        let cat_cells = suggestions(&categorical, "Sales", path(), None);
        let Cell::Dashboard {
            preview: cat_preview,
            ..
        } = &cat_cells[3]
        else {
            panic!("cell 3 is the dashboard");
        };
        let cat_parsed = brightfield_spec::parse_spec(cat_preview, brightfield_spec::Format::Yaml)
            .expect("categorical preview parses")
            .spec;
        let cat_plots = brightfield_spec::layout::collect_plot_nodes(&cat_parsed);
        assert_eq!(cat_plots.len(), 2);
        assert_eq!(
            cat_plots[1].1.attributes.get("yLabel"),
            Some(&brightfield_spec::ast::SpecValue::Null)
        );
        assert!(
            cat_plots[1].1.attributes.get("xLabel").is_none(),
            "ranked-bar preview must not label the count x-axis with the category name: {cat_preview}"
        );
    }

    /// Multi-tile dashboard previews compose at least the minimum legible box
    /// before scaling into a small cell, while single-plot chart cells compose
    /// directly at the cell's body size.
    #[test]
    fn dashboard_preview_viewport_scales_up_small_cells_for_multi_tile_dashboards() {
        let cells = suggestions(&mixed(), "Sales", path(), None);
        let small = egui::vec2(235.0, 215.0);

        let chart_vp = cell_viewport(&cells[0], small);
        assert_eq!(chart_vp.width, 235.0);
        assert_eq!(chart_vp.height, 215.0);

        let dash_vp = cell_viewport(&cells[3], small);
        assert!(
            dash_vp.width >= f64::from(MIN_DASHBOARD_PREVIEW_WIDTH) - 1.0,
            "dashboard preview width {} below floor {MIN_DASHBOARD_PREVIEW_WIDTH}",
            dash_vp.width
        );
        assert!(
            dash_vp.height >= f64::from(MIN_DASHBOARD_PREVIEW_HEIGHT) - 1.0,
            "dashboard preview height {} below floor {MIN_DASHBOARD_PREVIEW_HEIGHT}",
            dash_vp.height
        );
    }

    /// Over a table with no column to chart, the dashboard's cell gives its
    /// reason and offers no spec to edit; one chartable column brings it back.
    #[test]
    fn a_table_with_no_column_to_chart_is_offered_no_dashboard() {
        let mut columns = vec![column("status", "VARCHAR", 1), column("code", "BIGINT", 1)];
        assert!(
            Dashboard::of(path(), &columns).tiles().is_empty(),
            "the table has a tile"
        );
        let cells = suggestions(&columns, "flags", path(), None);
        assert!(
            matches!(&cells[3], Cell::Reason { line } if line.contains("no column can be charted")),
            "the dashboard's cell gives no reason"
        );
        assert!(cells[3].spec().is_none());

        columns.push(ranged("amount", "1", "90"));
        let cells = suggestions(&columns, "flags", path(), None);
        assert!(
            cells[3].spec().is_some(),
            "one chartable column is offered no dashboard"
        );
    }

    /// Draw the four-square over `columns` once in a 600 by 400 area, and say
    /// what it drew.
    fn drawn_over(columns: &[ColumnProfile]) -> (FourSquare, Vec<String>) {
        let mut square = FourSquare::new(
            "n",
            suggestions(columns, "Sales", path(), None),
            "Sales",
            path(),
        );
        let worker = FourSquareWorker::default();
        let ctx = egui::Context::default();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
            let _ = draw(ui, area, &mut square, &worker, None, Mode::Light);
        });
        let mut said = Vec::new();
        for clipped in &out.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                said.push(text.galley.text().to_owned());
            }
        }
        (square, said)
    }

    #[test]
    fn a_kind_the_table_cannot_fill_is_not_drawn_and_leaves_no_gap() {
        // One category: a bar chart, two kinds that do not fit, a dashboard.
        let (square, said) = drawn_over(&[column("region", "VARCHAR", 4)]);
        let drawn = square.drawn();
        assert!(
            !drawn[1].is_positive() && !drawn[2].is_positive(),
            "{drawn:?}"
        );
        assert_eq!(drawn[0].size(), drawn[3].size());
        assert!((drawn[3].right() - 600.0).abs() < 0.5, "{drawn:?}");
        assert!((drawn[0].height() - 400.0).abs() < 0.5, "{drawn:?}");
        for cell in [1, 2] {
            let hidden = square.cells()[cell].says();
            assert!(!said.iter().any(|s| s == hidden), "{hidden} was drawn");
        }
    }

    #[test]
    fn each_cell_is_headed_in_words_and_not_by_an_id() {
        let cells = suggestions(&mixed(), "Sales", path(), None);
        let heads: Vec<String> = cells.iter().map(Cell::header).collect();
        assert_eq!(
            heads,
            [
                "Binned histogram",
                "Scatter",
                "Counts over time",
                "Dashboard"
            ]
        );
    }

    #[test]
    fn a_table_with_nothing_to_draw_says_so_once() {
        let (square, said) = drawn_over(&[column("status", "VARCHAR", 1)]);
        assert!(square.drawn().iter().all(|r| !r.is_positive()));
        assert_eq!(said, [NOTHING_TO_SUGGEST]);
    }

    #[test]
    fn the_arrow_keys_step_over_cells_that_are_not_drawn() {
        let cells = suggestions(&[column("region", "VARCHAR", 4)], "Sales", path(), None);
        let mut square = FourSquare::new("n", cells, "Sales", path());
        assert_eq!(square.cursor, 0);
        assert!(square.key(egui::Key::ArrowDown));
        assert_eq!(square.cursor, 0, "moved to a row that is not there");
        assert!(square.key(egui::Key::ArrowRight));
        assert_eq!(square.cursor, 3, "the dashboard is beside the bars");
        assert!(square.key(egui::Key::ArrowLeft));
        assert_eq!(square.cursor, 0);
    }

    #[test]
    fn suggestions_and_dashboard_never_plot_internal_lineage_columns() {
        // Simulate a filtered table whose profiles still carry leading internal
        // staging columns, including a gapped `__source_row` that would escape
        // `numbers_the_rows` and take the first quantitative slot if not filtered.
        let mut source_row = ranged("__source_row", "2", "97");
        source_row.type_name = "BIGINT".to_string();
        source_row.distinct = 18;
        source_row.non_null = 18;

        let mut source_part = column("__source_part", "VARCHAR", 0);
        source_part.non_null = 0;
        source_part.nulls = 18;

        let columns = vec![
            column("__source_file", "VARCHAR", 2),
            source_part,
            source_row,
            column("amount", "DOUBLE", 18),
            column("quantity", "BIGINT", 6),
            column("status", "VARCHAR", 3),
        ];

        let fields = chart_kinds::fields_of(&columns);
        assert!(
            fields
                .iter()
                .all(|f| !crate::protocol_panels::is_lineage_column(&f.name)),
            "fields_of leaked internal lineage columns: {fields:?}"
        );

        let cells = suggestions(&columns, "orders_filtered_by_status", path(), None);
        for (i, cell) in cells.iter().enumerate() {
            if let Some(spec) = cell.spec() {
                for lineage in brightfield_ossie::LINEAGE {
                    assert!(
                        !spec.contains(lineage),
                        "four-square cell {i} spec referenced {lineage}:\n{spec}"
                    );
                }
            }
            if let Some(preview) = cell.preview_spec() {
                for lineage in brightfield_ossie::LINEAGE {
                    assert!(
                        !preview.contains(lineage),
                        "four-square cell {i} preview referenced {lineage}:\n{preview}"
                    );
                }
            }
        }
        assert!(
            cells[0].spec().is_some_and(|s| s.contains("amount")),
            "binned-histogram should bind the first business measure, got {:?}",
            cells[0].spec()
        );
    }

    #[test]
    fn point_map_four_square_backdrop_respects_protocol_countries_step() {
        let columns = vec![
            ranged("longitude", "-122.4", "151.2"),
            ranged("latitude", "-33.9", "51.5"),
            column("name", "VARCHAR", 50),
        ];

        // Protocol with no `countries` step omits `from: countries` so saving
        // never produces a chart referencing an unknown table.
        let without = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            without.path().join("arcform.yaml"),
            "name: demo\nsteps:\n  - name: airports\n    sql: models/airports.sql\n",
        )
        .expect("manifest");
        let cells = suggestions(&columns, "airports", path(), Some(without.path()));
        for cell in &cells {
            if let Some(spec) = cell.spec() {
                assert!(
                    !spec.contains("from: countries"),
                    "protocol without countries must not emit countries backdrop:\n{spec}"
                );
            }
        }

        // Protocol with an analyst's own `countries` step omits it too.
        let custom = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(custom.path().join("models")).expect("models");
        std::fs::write(
            custom.path().join("arcform.yaml"),
            "name: demo\nsteps:\n  - name: countries\n    sql: models/countries.sql\n  - name: airports\n    sql: models/airports.sql\n",
        )
        .expect("manifest");
        std::fs::write(
            custom.path().join("models/countries.sql"),
            "CREATE OR REPLACE TABLE \"countries\" AS\nSELECT 'AU' AS code\n",
        )
        .expect("custom countries");
        let cells = suggestions(&columns, "airports", path(), Some(custom.path()));
        for cell in &cells {
            if let Some(spec) = cell.spec() {
                assert!(
                    !spec.contains("from: countries"),
                    "protocol with analyst's own countries table must not emit backdrop:\n{spec}"
                );
            }
        }

        // Standalone / unsaved file (no arcform.yaml) keeps the backdrop.
        let unsaved = tempfile::tempdir().expect("tempdir");
        let cells = suggestions(&columns, "airports", path(), Some(unsaved.path()));
        let map_spec = cells
            .iter()
            .find_map(|c| match c {
                Cell::Chart { kind, spec, .. } if *kind == chart_kinds::POINT_MAP => Some(spec),
                _ => None,
            })
            .expect("point-map cell offered");
        assert!(
            map_spec.contains("from: countries"),
            "standalone point-map cell keeps countries backdrop:\n{map_spec}"
        );
    }
}

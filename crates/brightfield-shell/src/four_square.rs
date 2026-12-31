//! The suggestion four-square: what a new chart opens on.
//!
//! Three charts and one dashboard, each drawn from the node's own columns, so
//! nothing needs typing before a suggestion shows. [`suggestions`] chooses
//! the cells, a pure function over a column list, and [`draw`] draws them as
//! a 2×2 across the chart pane under the shelf, each picture composed from
//! its spec at the cell's size.
//!
//! They are the first four of one list. [`crate::start_charts`] makes the
//! rest, which a box of plain words searches and `More charts` scrolls.
//!
//! Every spec a cell holds reads the node by its table name. The chart kinds
//! and the dashboard write the fixed source name `SOURCE`, which is the name
//! of a file opened on its own, so [`crate::chart_kinds::rebind_source`] points
//! each spec at the table instead.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::Instant;

use brightfield_engine::ColumnProfile;
use brightfield_keys::BindingContext;
use brightfield_render::canvas_host::{Color, PixelSize};
use brightfield_spec::edit::ChartEdit;
use brightfield_spec::vocab::MarkKind;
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

/// One entry of the list a new chart starts from.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// A chart of one kind over the node's columns.
    Chart {
        kind: ChartKindId,
        /// The kind's description, or what this one shows in plain words.
        title: String,
        /// The columns it draws, in the order its kind takes them.
        columns: Vec<String>,
        spec: String,
    },
    /// A chart that reads a step picking it adds.
    Step {
        /// The kind of chart it is, which names the draft.
        kind: ChartKindId,
        /// What it shows, in plain words.
        title: String,
        /// Other words it is searched by.
        words: String,
        /// The columns it is about: those the step gathers, or the category it
        /// folds.
        columns: Vec<String>,
        /// The chart the step starts from.
        spec: String,
        /// The outcome of that chart ([`crate::outcomes`]) that adds the step.
        outcome: String,
        /// The step, as the outcome adds it.
        step: Box<crate::outcomes::PendingOperation>,
        /// The edits that make the chart read the step.
        edits: Vec<ChartEdit>,
        /// Why no step can be added here, when none can.
        greyed: Option<String>,
    },
    /// One of Mosaic's marks.
    Mark {
        mark: MarkKind,
        /// Its plain name.
        name: String,
        /// Other words it is searched by.
        words: String,
        /// The chart it starts from and the columns that draws, or why it
        /// cannot be drawn.
        on: Result<(String, Vec<String>), String>,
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
    /// A chart cell no kind could fill: what the next kind would have drawn and
    /// what it lacked. It is listed only where words find nothing that draws
    /// ([`FourSquare::shown`]).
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
/// [`Cell::Reason`], which the four-square leaves out, giving its room to the
/// rest.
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
                            columns: vec![lon.clone(), lat.clone()],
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
                        columns: kind
                            .slots
                            .iter()
                            .filter_map(|slot| binding.name(slot.role))
                            .map(str::to_string)
                            .collect(),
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

/// The header of a cell no kind could fill, where words find one.
pub const REASON_HEADER: &str = "Not offered";

impl Cell {
    /// What the cell says it is: a chart's description, the dashboard's
    /// title, or the line a cell no kind could fill says.
    #[must_use]
    pub fn says(&self) -> &str {
        match self {
            Self::Chart { title, .. } | Self::Step { title, .. } => title,
            Self::Mark { name, .. } => name,
            Self::Choropleth { offer } => &offer.description,
            Self::Dashboard { .. } => DASHBOARD_TITLE,
            Self::Reason { line } => line,
        }
    }

    /// The spec the cell loads when picked, when it carries one: for one that
    /// adds a step, and for a mark, the chart it starts from.
    #[must_use]
    pub fn spec(&self) -> Option<&str> {
        match self {
            Self::Chart { spec, .. } | Self::Dashboard { spec, .. } | Self::Step { spec, .. } => {
                Some(spec)
            }
            Self::Mark { on, .. } => on.as_ref().ok().map(|(spec, _)| spec.as_str()),
            Self::Reason { .. } | Self::Choropleth { .. } => None,
        }
    }

    /// The spec the cell draws as its preview inside the four-square.
    #[must_use]
    pub fn preview_spec(&self) -> Option<&str> {
        match self {
            Self::Chart { spec, .. } => Some(spec),
            Self::Dashboard { preview, .. } => Some(preview),
            Self::Step { spec, greyed, .. } => greyed.is_none().then_some(spec),
            Self::Reason { .. } | Self::Choropleth { .. } | Self::Mark { .. } => None,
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
            Self::Step { greyed, .. } => greyed.clone(),
            _ => None,
        }
    }

    /// Why the cell cannot be picked, when it cannot.
    #[must_use]
    pub fn refused(&self) -> Option<&str> {
        match self {
            Self::Choropleth { offer } => offer.greyed.as_deref(),
            Self::Step { greyed, .. } => greyed.as_deref(),
            Self::Mark { on, .. } => on.as_ref().err().map(String::as_str),
            Self::Reason { line } => Some(line),
            Self::Chart { .. } | Self::Dashboard { .. } => None,
        }
    }

    /// The step picking the cell adds, as the Change section says it.
    #[must_use]
    pub fn step_note(&self) -> Option<&str> {
        match self {
            Self::Step { step, .. } => Some(&step.note),
            _ => None,
        }
    }

    /// The short name in the cell's header: the kind's id in words, a mark's
    /// own name, `Dashboard`, or [`REASON_HEADER`].
    fn header(&self) -> String {
        match self {
            Self::Chart { kind, .. } | Self::Step { kind, .. } => in_words(&kind.to_string()),
            Self::Mark { mark, .. } => mark.wire_name().to_string(),
            Self::Choropleth { .. } => in_words(&chart_kinds::CHOROPLETH.to_string()),
            Self::Dashboard { .. } => "Dashboard".to_string(),
            Self::Reason { .. } => REASON_HEADER.to_string(),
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
    /// The entry the picture is of.
    entry: usize,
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

/// One entry of the list a new chart starts from.
struct Entry {
    cell: Cell,
    /// What the words box finds it by.
    sought: crate::start_charts::Sought,
    picture: Option<Picture>,
    /// Counts the pictures landed, so a raster of an older one is drawn again.
    picture_generation: u64,
    /// The size and mode ([`FourSquare::epoch`]) its picture was last tried at.
    tried_at: u64,
    /// The body it was last asked to fill, which is wider than the others' for
    /// a last cell with no neighbour.
    asked_for: egui::Vec2,
    /// Where the last frame drew it, clipped to what was in view.
    drawn: egui::Rect,
}

impl Entry {
    fn new(cell: Cell) -> Self {
        Self {
            sought: crate::start_charts::Sought::of(&cell),
            cell,
            picture: None,
            picture_generation: 0,
            tried_at: 0,
            asked_for: egui::Vec2::ZERO,
            drawn: egui::Rect::NOTHING,
        }
    }
}

/// What the rest of the list is made from, kept until it is first asked for.
pub struct MoreFrom {
    /// The node's profiled columns.
    pub columns: Vec<ColumnProfile>,
    /// The Protocol's folder, when it has one.
    pub protocol: Option<PathBuf>,
    /// Step and table names already taken.
    pub taken: BTreeSet<String>,
    /// The tables a step can read.
    pub tables: BTreeSet<String>,
    /// Why no step can be added here, when none can.
    pub step_refusal: Option<String>,
}

/// **The list a new chart starts from, as the window holds it**: the
/// four-square, the charts and marks after it, the words typed over them, the
/// entry the arrow keys are on, and each entry's picture, composed off the UI
/// thread as it comes into view, at the size the cells were last drawn at and
/// in that mode.
pub struct FourSquare {
    node: String,
    table: String,
    file: PathBuf,
    entries: Vec<Entry>,
    /// What the rest of the list is made from, until it is made: a table of
    /// many columns has a couple of hundred charts, and most new charts start
    /// from the first four.
    more_from: Option<MoreFrom>,
    /// Whether the whole list shows, in place of its first four.
    open: bool,
    query: String,
    cursor: usize,
    /// Whether the list is to scroll to the cursor.
    bring_cursor: bool,
    /// Whether the words box is to take the keys.
    take_words: bool,
    entered: bool,
    focused: bool,
    composed_at: Option<(egui::Vec2, Mode)>,
    pending: Option<(egui::Vec2, Instant)>,
    /// Counts the sizes and modes pictures were wanted at.
    epoch: u64,
    generation: u64,
    in_flight: Option<InFlight>,
    /// The entries the pictures in flight are of.
    asked: Vec<usize>,
    rasters: [Option<Raster>; SLOTS],
    words_drawn: Option<egui::Rect>,
    more_drawn: Option<egui::Rect>,
}

/// How many of the list show before more are asked for.
const AT_REST: usize = 4;

/// How many pictures are held as textures at a time: more than are in view.
const SLOTS: usize = 12;

/// The least height of a cell once the list scrolls.
const LEAST_CELL: f32 = 140.0;

/// How far inside an entry its focus ring stands, so the list's edge does not
/// cut it.
const RING: f32 = 2.0;

/// The height of a mark's row.
const MARK_ROW: f32 = 24.0;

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

/// The words box's id, which holds the keys while it has them.
#[must_use]
pub fn words_id() -> egui::Id {
    egui::Id::new("start-chart-words")
}

impl FourSquare {
    /// The list over `node`, whose table the cells read as `table` from the
    /// rows in `file`: `first`, and what `more` makes when it is asked for.
    #[must_use]
    pub fn new(node: &str, first: [Cell; 4], table: &str, file: &Path, more: MoreFrom) -> Self {
        let mut list = Self {
            node: node.to_string(),
            table: table.to_string(),
            file: file.to_path_buf(),
            entries: first.into_iter().map(Entry::new).collect(),
            more_from: Some(more),
            open: false,
            query: String::new(),
            cursor: 0,
            bring_cursor: false,
            take_words: false,
            entered: false,
            focused: false,
            composed_at: None,
            pending: None,
            epoch: 0,
            generation: 0,
            in_flight: None,
            asked: Vec::new(),
            rasters: [None; SLOTS],
            words_drawn: None,
            more_drawn: None,
        };
        list.keep_cursor_shown();
        list
    }

    /// The node the cells were chosen for.
    #[must_use]
    pub fn node(&self) -> &str {
        &self.node
    }

    /// The cell at `index` of the list.
    #[must_use]
    pub fn cell(&self, index: usize) -> Option<&Cell> {
        self.entries.get(index).map(|entry| &entry.cell)
    }

    /// The cells the list holds so far: the first four, and the rest once they
    /// were asked for.
    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.entries.iter().map(|entry| &entry.cell)
    }

    /// The spec of the cell at `index` with the node's rows given it: what a
    /// pick loads.
    #[must_use]
    pub fn source(&self, index: usize) -> Option<String> {
        bind_cell_rows(self.cell(index)?.spec()?, &self.table, &self.file)
    }

    /// The entry the arrow keys are on.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Where the entry at `index` was drawn on the last frame, as much of it as
    /// was in view.
    #[must_use]
    pub fn drawn(&self, index: usize) -> Option<egui::Rect> {
        self.entries.get(index).map(|entry| entry.drawn)
    }

    /// Where the words box was drawn.
    #[must_use]
    pub const fn words_drawn(&self) -> Option<egui::Rect> {
        self.words_drawn
    }

    /// Where the button that shows the whole list was drawn.
    #[must_use]
    pub const fn more_drawn(&self) -> Option<egui::Rect> {
        self.more_drawn
    }

    /// Say whether the chart pane has the keys, so the cursor is ringed.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Whether the cursor is ringed: while Enter picks what it is on, from the
    /// list or from the words box.
    fn rings(&self, ctx: &egui::Context) -> bool {
        self.focused || ctx.memory(|m| m.has_focus(words_id()))
    }

    /// Whether the whole list shows, or what the words find in it.
    #[must_use]
    pub fn scrolls(&self) -> bool {
        self.open || !crate::start_charts::wanted(&self.query).is_empty()
    }

    /// Make the rest of the list, where it is not made.
    fn make_more(&mut self) {
        let Some(from) = self.more_from.take() else {
            return;
        };
        let first: Vec<Cell> = self.cells().cloned().collect();
        let more = crate::start_charts::more_charts(
            &crate::start_charts::Table {
                columns: &from.columns,
                name: &self.table,
                protocol: from.protocol.as_deref(),
                taken: &from.taken,
                tables: &from.tables,
                step_refusal: from.step_refusal.as_deref(),
            },
            &first,
        );
        self.entries.extend(more.into_iter().map(Entry::new));
    }

    /// Say why no step can be added here, when none can, so the entries that
    /// add one are greyed or live as the Protocol stands now.
    pub fn set_step_refusal(&mut self, refusal: Option<String>) {
        if let Some(from) = self.more_from.as_mut() {
            from.step_refusal = refusal;
            return;
        }
        for entry in &mut self.entries {
            if let Cell::Step { greyed, .. } = &mut entry.cell {
                if *greyed != refusal {
                    greyed.clone_from(&refusal);
                    // It has a picture to draw now, or none any more.
                    entry.picture = None;
                    entry.tried_at = 0;
                }
            }
        }
    }

    /// Show the whole list, or its first four again. Either way the words are
    /// cleared: they would hold back some of what was asked for.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        self.query.clear();
        if open {
            self.make_more();
        }
        self.keep_cursor_shown();
    }

    /// **The entries that show, in the order they are listed**: those of the
    /// first four, or of the whole list, that a chart could fill; or what the words find, the best answer first. A mark is
    /// found by all of the words, since a mark's name is what is typed for one,
    /// and stands after the charts. A place in the four-square that no chart
    /// could fill is found only where nothing that draws is.
    #[must_use]
    pub fn shown(&self) -> Vec<usize> {
        let wanted = crate::start_charts::wanted(&self.query);
        if wanted.is_empty() {
            let count = if self.open {
                self.entries.len()
            } else {
                AT_REST
            };
            let offered = |i: &usize| !matches!(self.cell(*i), Some(Cell::Reason { .. }));
            return (0..count).filter(offered).collect();
        }
        let mut hits: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                let least = if self.is_mark(i) { wanted.len() } else { 1 };
                Some((i, entry.sought.answers(&wanted, least)?))
            })
            .collect();
        let draws = |i: usize| {
            !matches!(
                self.cell(i),
                None | Some(Cell::Reason { .. } | Cell::Mark { on: Err(_), .. })
            )
        };
        if hits.iter().any(|(i, _)| draws(*i)) {
            hits.retain(|(i, _)| !matches!(self.cell(*i), Some(Cell::Reason { .. })));
        }
        hits.sort_by_key(|(i, answer)| (self.is_mark(*i), std::cmp::Reverse(*answer)));
        hits.into_iter().map(|(i, _)| i).collect()
    }

    fn is_mark(&self, index: usize) -> bool {
        matches!(self.cell(index), Some(Cell::Mark { .. }))
    }

    /// Put the cursor on the first entry that shows, where its own does not.
    fn keep_cursor_shown(&mut self) {
        let shown = self.shown();
        if !shown.contains(&self.cursor) {
            self.cursor = shown.first().copied().unwrap_or(0);
        }
    }

    /// Give the words box the keys.
    pub fn take_words(&mut self) {
        self.take_words = true;
    }

    /// **Take a key the chart pane was given**: an arrow moves the cursor to
    /// the cell beside it, up from the top row goes to the words box and down
    /// from the four-square's last row shows the rest of the list. Enter picks
    /// the entry the cursor is on, which the next [`draw`] answers, and Esc
    /// goes back to the four-square. Answers whether the key was one of these.
    pub fn key(&mut self, key: egui::Key) -> bool {
        match key {
            egui::Key::Enter => {
                self.entered = !self.shown().is_empty();
                return true;
            }
            egui::Key::Escape => {
                let scrolls = self.scrolls();
                if scrolls {
                    self.set_open(false);
                }
                return scrolls;
            }
            egui::Key::ArrowLeft
            | egui::Key::ArrowRight
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown => {}
            _ => return false,
        }
        let shown = self.shown();
        let at = shown.iter().position(|i| *i == self.cursor).unwrap_or(0);
        let last_row = |len: usize| len.saturating_sub(1) / 2;
        if key == egui::Key::ArrowDown && !self.scrolls() && at / 2 == last_row(shown.len()) {
            self.set_open(true);
        }
        let shown = self.shown();
        let cells = shown.iter().filter(|i| !self.is_mark(**i)).count();
        // Cells stand two to a row and marks one, under them.
        let next = match key {
            egui::Key::ArrowLeft if at < cells => at - at % 2,
            egui::Key::ArrowRight if at < cells && at % 2 == 0 && at + 1 < cells => at + 1,
            egui::Key::ArrowUp if at > cells => at - 1,
            egui::Key::ArrowUp if at == cells && cells > 0 => cells - 1,
            egui::Key::ArrowUp if at >= 2 && at < cells => at - 2,
            egui::Key::ArrowUp => {
                self.take_words = true;
                return true;
            }
            egui::Key::ArrowDown if at < cells => {
                if at + 2 < cells {
                    at + 2
                } else if at / 2 < last_row(cells) {
                    cells - 1
                } else {
                    cells
                }
            }
            egui::Key::ArrowDown => at + 1,
            _ => at,
        };
        if let Some(index) = shown.get(next) {
            self.cursor = *index;
            self.bring_cursor = true;
        }
        true
    }

    /// **Take the keys the words box holds**, ahead of the box and the window:
    /// Enter picks the entry the cursor is on, down and Tab go to the list, and
    /// Esc clears the words, or leaves the box when there are none. Letters and
    /// the keys that move through them are the box's.
    pub fn words_keys(&mut self, ctx: &egui::Context) {
        if !ctx.memory(|m| m.has_focus(words_id())) {
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let (down, tab) = (pressed(egui::Key::ArrowDown), pressed(egui::Key::Tab));
        let (enter, escape) = (pressed(egui::Key::Enter), pressed(egui::Key::Escape));
        // Up has nowhere to go.
        pressed(egui::Key::ArrowUp);
        // egui moves the focus on these before any widget runs.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if enter {
            self.entered = !self.shown().is_empty();
        }
        if escape && !self.query.is_empty() {
            self.query.clear();
            self.keep_cursor_shown();
        } else if enter || escape || down || tab {
            ctx.memory_mut(|m| m.surrender_focus(words_id()));
            // Enter picks what is in view, so it does not say it moved there.
            self.bring_cursor = !enter;
        }
        if enter || escape || down || tab {
            ctx.request_repaint();
        }
    }

    /// The canvas slots the cells' pictures are rastered into, for the sweep
    /// that frees the slots of panes that have gone.
    pub fn raster_keys(&self) -> impl Iterator<Item = PaneKey> + '_ {
        self.rasters
            .iter()
            .enumerate()
            .filter(|(_, r)| r.is_some())
            .map(|(i, _)| slot_key(i))
    }

    /// Whether the worker is currently composing one or more cell previews.
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.in_flight.is_some()
    }

    /// How many cells have a composed picture ready (a test hook).
    #[must_use]
    pub fn ready_pictures(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.picture, Some(Ok(_))))
            .count()
    }

    /// The composed picture for the entry at `index`, if one has landed (a test
    /// hook).
    #[must_use]
    pub fn picture(&self, index: usize) -> Option<&crate::pipeline::Composed> {
        self.entries.get(index)?.picture.as_ref()?.as_ref().ok()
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
                    if msg.generation != in_flight.generation {
                        continue;
                    }
                    if let Some(entry) = self.entries.get_mut(msg.index) {
                        entry.picture = Some(msg.picture);
                        entry.picture_generation += 1;
                        entry.tried_at = self.epoch;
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
            // One the worker gave up on is not asked for again at this size.
            for index in std::mem::take(&mut self.asked) {
                self.entries[index].tried_at = self.epoch;
            }
        }
        landed
    }

    /// Compose the picture of each cell in `view` into the body beside it in
    /// `mode` on the background worker, where it has none at that size and mode: at once for
    /// a cell come into view, a change of mode or the first frame's size, and
    /// once a new size has held for a moment, as the panel tiles are.
    fn compose_for(
        &mut self,
        view: &[(usize, egui::Vec2)],
        mode: Mode,
        ctx: &egui::Context,
        worker: &FourSquareWorker,
    ) {
        // The first cell's body stands for the size of them all: a last cell
        // with no neighbour is wider by an amount the others fix.
        let Some(&(_, body)) = view.first() else {
            return;
        };
        if body.x < 1.0 || body.y < 1.0 {
            return;
        }
        let same = self
            .composed_at
            .is_some_and(|(at, was)| (at - body).abs().max_elem() <= 1.0 && was == mode);
        if same {
            self.pending = None;
        } else {
            let resized = self.composed_at.is_some_and(|(_, was)| was == mode);
            let settled = self.pending.is_some_and(|(size, since)| {
                (size - body).abs().max_elem() <= 1.0 && since.elapsed() >= RESIZE_SETTLE
            });
            if resized && !settled {
                let held = self
                    .pending
                    .filter(|(size, _)| (*size - body).abs().max_elem() <= 1.0);
                self.pending = held.or(Some((body, Instant::now())));
                ctx.request_repaint_after(RESIZE_SETTLE);
                return;
            }
            self.epoch += 1;
            self.composed_at = Some((body, mode));
            self.pending = None;
            self.in_flight = None;
            self.asked.clear();
        }
        self.ask_for(view, mode, ctx, worker);
    }

    /// Ask for the pictures of `view` that were not tried at this size and mode,
    /// in place of those asked for before, unless they are all on their way.
    fn ask_for(
        &mut self,
        view: &[(usize, egui::Vec2)],
        mode: Mode,
        ctx: &egui::Context,
        worker: &FourSquareWorker,
    ) {
        let missing: Vec<(usize, egui::Vec2)> = view
            .iter()
            .copied()
            .filter(|(i, body)| {
                let entry = &self.entries[*i];
                entry.tried_at != self.epoch || (entry.asked_for - *body).abs().max_elem() > 1.0
            })
            .collect();
        if missing.iter().all(|(i, _)| self.asked.contains(i)) {
            return;
        }
        self.in_flight = None;
        self.asked.clear();
        self.generation += 1;
        let mut jobs = Vec::new();
        for (index, body) in missing {
            let source = self.picture_of(index);
            let entry = &mut self.entries[index];
            entry.asked_for = body;
            match source {
                Some(source) => {
                    self.asked.push(index);
                    jobs.push(CellJob {
                        index,
                        source,
                        viewport: cell_viewport(&entry.cell, body),
                    });
                }
                // It has no picture to draw.
                None => entry.tried_at = self.epoch,
            }
        }
        if jobs.is_empty() {
            return;
        }
        match worker.compose(self.generation, jobs, mode, ctx) {
            Ok(in_flight) => self.in_flight = Some(in_flight),
            Err(err) => {
                for index in std::mem::take(&mut self.asked) {
                    let entry = &mut self.entries[index];
                    entry.picture = Some(Err(format!("could not start preview worker: {err}")));
                    entry.picture_generation += 1;
                    entry.tried_at = self.epoch;
                }
            }
        }
    }

    /// What the worker composes for the entry at `index`: its preview's text,
    /// or, for one that needs a step, the chart it starts from and the step,
    /// whose rows the worker works out in a folder of its own.
    fn picture_of(&self, index: usize) -> Option<PictureOf> {
        let cell = self.cell(index)?;
        let text = bind_cell_rows(cell.preview_spec()?, &self.table, &self.file)?;
        let Cell::Step { step, edits, .. } = cell else {
            return Some(PictureOf::Text(text));
        };
        Some(PictureOf::Spec {
            spec: Box::new(crate::start_charts::parsed(&text)?),
            dir: None,
            placements: None,
            pictures: None,
            waiting_step: Some(Box::new(StepThumbnail {
                step: (**step).clone(),
                edits: edits.clone(),
                source_alias: None,
            })),
        })
    }

    /// The slot to raster the entry at `index` into: its own, or one that holds
    /// nothing in `view`. `None` when there is no such slot.
    fn slot_for(&self, index: usize, view: &[usize]) -> Option<usize> {
        let held = |of: &Option<Raster>| of.as_ref().map(|r| r.entry);
        self.rasters
            .iter()
            .position(|r| held(r) == Some(index))
            .or_else(|| self.rasters.iter().position(Option::is_none))
            .or_else(|| {
                self.rasters
                    .iter()
                    .position(|r| held(r).is_some_and(|entry| !view.contains(&entry)))
            })
    }
}

/// The canvas slot of the raster at `index`.
fn slot_key(index: usize) -> PaneKey {
    const KEYS: [&str; SLOTS] = [
        "four-square-0",
        "four-square-1",
        "four-square-2",
        "four-square-3",
        "four-square-4",
        "four-square-5",
        "four-square-6",
        "four-square-7",
        "four-square-8",
        "four-square-9",
        "four-square-10",
        "four-square-11",
    ];
    PaneKey::new(ItemId::new(KEYS[index]))
}

/// The rects of `count` cells across `area`: two to a row, the panel tiles'
/// gap between them, with no floor on their size. A last cell with no
/// neighbour takes its whole row.
#[must_use]
pub fn cell_rects(area: egui::Rect, count: usize) -> Vec<egui::Rect> {
    let rows = count.div_ceil(2).max(1);
    let w = ((area.width() - TILE_GAP) / 2.0).max(0.0);
    let h = ((area.height() - (rows - 1) as f32 * TILE_GAP) / rows as f32).max(0.0);
    (0..count)
        .map(|i| {
            let mut rect = cell_at(area.min, egui::vec2(w, h), i);
            if i % 2 == 0 && i + 1 == count {
                rect.max.x = rect.min.x + area.width();
            }
            rect
        })
        .collect()
}

/// The rect of the cell `position` cells into a list two wide from `origin`.
fn cell_at(origin: egui::Pos2, size: egui::Vec2, position: usize) -> egui::Rect {
    let (row, column) = (position / 2, position % 2);
    let step = size + egui::Vec2::splat(TILE_GAP);
    egui::Rect::from_min_size(
        origin + egui::vec2(column as f32 * step.x, row as f32 * step.y),
        size,
    )
}

/// What the words box says while it is empty.
pub const WORDS_HINT: &str = "What do you want to see?";
/// The button that shows the whole list.
pub const MORE_CHARTS: &str = "More charts";
/// The button that goes back to the four-square.
pub const FEWER_CHARTS: &str = "Fewer charts";
/// What stands over the marks at the end of the list.
pub const MARKS_HEADING: &str = "Every mark";

/// **Draw the list a new chart starts from across `area`**, and answer the
/// entry picked: by a click on it, or by Enter on the one the arrow keys moved
/// to ([`FourSquare::key`]).
///
/// The words box and the button that shows the whole list stand over the
/// four-square, or over the list, which scrolls in cells of the same size with
/// the marks under them, a row each. A table no kind fits says so in one
/// sentence ([`NOTHING_TO_SUGGEST`]) in place of the four-square. A window with no device behind it draws
/// the frames and the words, and leaves the pictures out.
pub fn draw(
    ui: &mut egui::Ui,
    area: egui::Rect,
    cells: &mut FourSquare,
    worker: &FourSquareWorker,
    mut host: Option<&mut EguiCanvasHost>,
    mode: Mode,
) -> Option<usize> {
    cells.poll();
    let below = draw_words(ui, area, cells);
    let shown = cells.shown();
    for entry in &mut cells.entries {
        entry.drawn = egui::Rect::NOTHING;
    }
    let entered = std::mem::take(&mut cells.entered);
    let mut picked = entered.then_some(cells.cursor);
    let bring = std::mem::take(&mut cells.bring_cursor);
    if !cells.scrolls() {
        if shown.is_empty() {
            let ink = chrome::colour(semantic(mode.is_dark()).text.secondary);
            let mut job = egui::text::LayoutJob::single_section(
                NOTHING_TO_SUGGEST.to_string(),
                egui::TextFormat::simple(ui_font(), ink),
            );
            job.wrap.max_width = below.width();
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(below.min, galley, ink);
            return None;
        }
        let rects = cell_rects(below, shown.len());
        let placed: Vec<(usize, egui::Rect)> = shown.iter().copied().zip(rects).collect();
        let clicked = draw_cells(ui, &placed, cells, worker, host, mode);
        return clicked.or(picked);
    }
    let size = cell_rects(below, AT_REST)[0].size();
    let size = egui::vec2(size.x, size.y.max(LEAST_CELL));
    let (marks, charts): (Vec<usize>, Vec<usize>) =
        shown.iter().copied().partition(|i| cells.is_mark(*i));
    let charts_height = charts.len().div_ceil(2) as f32 * (size.y + TILE_GAP);
    let marks_height = if marks.is_empty() {
        0.0
    } else {
        (marks.len() + 1) as f32 * MARK_ROW
    };
    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(below));
    egui::ScrollArea::vertical()
        .id_salt(("start-charts", cells.query.as_str()))
        .auto_shrink(false)
        .max_height(below.height())
        .min_scrolled_height(0.0)
        .show(&mut list, |ui| {
            let (content, _) = ui.allocate_exact_size(
                egui::vec2(below.width(), charts_height + marks_height),
                egui::Sense::hover(),
            );
            let clip = ui.clip_rect();
            let marks_top = content.min + egui::vec2(0.0, charts_height);
            let place = |position: usize| {
                if position < charts.len() {
                    return cell_at(content.min, size, position);
                }
                let row = position - charts.len() + 1;
                egui::Rect::from_min_size(
                    marks_top + egui::vec2(0.0, row as f32 * MARK_ROW),
                    egui::vec2(content.width(), MARK_ROW),
                )
            };
            let in_order: Vec<usize> = charts.iter().chain(&marks).copied().collect();
            if bring {
                if let Some(at) = in_order.iter().position(|i| *i == cells.cursor) {
                    ui.scroll_to_rect_animation(
                        place(at),
                        None,
                        egui::style::ScrollAnimation::none(),
                    );
                }
            }
            let in_view: Vec<(usize, egui::Rect)> = in_order
                .iter()
                .enumerate()
                .map(|(position, index)| (*index, place(position)))
                .filter(|(_, rect)| rect.intersects(clip))
                .collect();
            // Enter picks what its ring is seen on. Where the wheel has moved
            // the list away from it, Enter goes back to it.
            if entered && !bring && !in_view.iter().any(|(i, _)| *i == cells.cursor) {
                picked = None;
                cells.bring_cursor = true;
                ui.ctx().request_repaint();
            }
            let (rows, pictured): (Vec<_>, Vec<_>) =
                in_view.into_iter().partition(|(i, _)| cells.is_mark(*i));
            let clicked = draw_cells(ui, &pictured, cells, worker, host.take(), mode);
            picked = clicked.or(picked);
            if !marks.is_empty() {
                let sem = semantic(mode.is_dark());
                let heading =
                    egui::Rect::from_min_size(marks_top, egui::vec2(content.width(), MARK_ROW));
                ui.painter().text(
                    heading.left_center(),
                    egui::Align2::LEFT_CENTER,
                    MARKS_HEADING,
                    ui_font(),
                    chrome::colour(sem.text.secondary),
                );
            }
            for (index, rect) in rows {
                if draw_mark(ui, rect, index, cells, mode) {
                    picked = Some(index);
                }
            }
            if shown.is_empty() {
                let sem = semantic(mode.is_dark());
                ui.painter().text(
                    content.min,
                    egui::Align2::LEFT_TOP,
                    "Nothing matches. Try another word, or put a column on the shelf above.",
                    ui_font(),
                    chrome::colour(sem.text.muted),
                );
            }
        });
    picked
}

/// Draw the words box and the button beside it along the top of `area`, and
/// answer what is left under them.
fn draw_words(ui: &mut egui::Ui, area: egui::Rect, cells: &mut FourSquare) -> egui::Rect {
    let height = ui.spacing().interact_size.y + spacing::SPACE_2;
    let strip = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), height));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    row.shrink_clip_rect(strip.intersect(ui.clip_rect()));
    let says = if cells.open {
        FEWER_CHARTS
    } else {
        MORE_CHARTS
    };
    let more = row.button(egui::RichText::new(says).font(ui_font()));
    cells.more_drawn = Some(more.rect);
    if more.clicked() {
        cells.set_open(!cells.open);
    }
    let words = row.add(
        egui::TextEdit::singleline(&mut cells.query)
            .id(words_id())
            .desired_width(f32::INFINITY)
            .font(ui_font())
            .hint_text(WORDS_HINT),
    );
    crate::change_pane::hold_keys(&words);
    cells.words_drawn = Some(words.rect);
    if std::mem::take(&mut cells.take_words) {
        words.request_focus();
    }
    if words.changed() {
        cells.make_more();
        // What is typed is answered by the first it finds.
        cells.cursor = cells.shown().first().copied().unwrap_or(0);
    }
    egui::Rect::from_min_max(
        egui::pos2(area.min.x, (strip.max.y + TILE_GAP).min(area.max.y)),
        area.max,
    )
}

/// Draw the cells `placed` names, and answer the one clicked.
///
/// Each is a pane frame headed with its kind, its description at the head of
/// its body and its picture under that, composed at the body's size and
/// rastered through `host` into a slot of its own. A cell no kind could fill
/// says why in place of a picture.
fn draw_cells(
    ui: &mut egui::Ui,
    placed: &[(usize, egui::Rect)],
    cells: &mut FourSquare,
    worker: &FourSquareWorker,
    mut host: Option<&mut EguiCanvasHost>,
    mode: Mode,
) -> Option<usize> {
    let caption = caption_height(ui);
    let picture_body = |rect: egui::Rect| {
        let mut body = crate::panel_tiles::body_of(rect);
        body.min.y += caption;
        body
    };
    let view: Vec<usize> = placed.iter().map(|(index, _)| *index).collect();
    let bodies: Vec<(usize, egui::Vec2)> = placed
        .iter()
        .map(|(index, rect)| (*index, picture_body(*rect).size().max(egui::Vec2::ZERO)))
        .collect();
    cells.compose_for(&bodies, mode, ui.ctx(), worker);
    if cells.is_composing() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    let ppp = ui.ctx().pixels_per_point();
    let sem = semantic(mode.is_dark());
    let ringed = cells.rings(ui.ctx());
    let mut picked = None;
    for (index, rect) in placed.iter().copied() {
        let slot = cells.slot_for(index, &view);
        let entry = &mut cells.entries[index];
        let cell = &entry.cell;
        entry.drawn = rect.intersect(ui.clip_rect());
        let subject = Subject::new(cell.header(), Icon("chart-bar"), BindingContext::Workspace);
        let mut frame = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        frame.shrink_clip_rect(rect.intersect(ui.clip_rect()));
        let body_ui = chrome::pane_frame(&mut frame, &subject, true, mode);
        let body = body_ui.max_rect();
        let refused = cell.refused().is_some();
        let ink = if refused {
            sem.text.secondary
        } else {
            sem.text.primary
        };
        let step = cell.step_note();
        let mut job = egui::text::LayoutJob::single_section(
            cell.says().to_string(),
            egui::TextFormat::simple(ui_font(), chrome::colour(ink)),
        );
        job.wrap.max_width = body.width();
        job.wrap.max_rows = match cell {
            Cell::Reason { .. } => usize::MAX,
            // The step it adds has the second line.
            _ if step.is_some() => 1,
            _ => CAPTION_ROWS,
        };
        let galley = body_ui.painter().layout_job(job);
        let under = body.min + egui::vec2(0.0, galley.size().y);
        body_ui
            .painter()
            .galley(body.min, galley, chrome::colour(ink));
        if let Some(note) = step {
            body_ui.painter().text(
                under,
                egui::Align2::LEFT_TOP,
                note,
                ui_font(),
                chrome::colour(sem.text.muted),
            );
        }
        let page_box = picture_body(rect);
        let note = cell.note();
        if let (None, Some(Ok(composed))) = (&note, &entry.picture) {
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
            if let (Some(host), Some(slot)) = (host.as_deref_mut(), slot) {
                let dev = PixelSize {
                    width: (size.x * ppp).round().max(1.0) as u32,
                    height: (size.y * ppp).round().max(1.0) as u32,
                };
                let generation = entry.picture_generation;
                let fresh = cells.rasters[slot].filter(|r| {
                    r.entry == index
                        && r.dev == dev
                        && r.dark == mode.is_dark()
                        && r.generation == generation
                });
                let raster = fresh.unwrap_or_else(|| {
                    let base = Color::from_token(sem.surfaces.raised);
                    let mut scaled = vello::Scene::new();
                    scaled.append(
                        &composed.scene,
                        Some(kurbo::Affine::scale(f64::from(fit * ppp))),
                    );
                    Raster {
                        entry: index,
                        dev,
                        dark: mode.is_dark(),
                        generation,
                        texture: host.present_keyed(slot_key(slot), &scaled, dev, base),
                    }
                });
                cells.rasters[slot] = Some(raster);
                body_ui.painter().image(
                    raster.texture,
                    page,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
            if (fit - 1.0).abs() <= f32::EPSILON {
                crate::legend::draw_right(&body_ui, page.min, composed);
                crate::legend::draw_below(&body_ui, page.min, composed, composed.mode);
                crate::legend::draw_page_legends(&body_ui, page.min, composed);
            }
        } else if let Some(why) = note.or_else(|| match &entry.picture {
            Some(Err(why)) => Some(why.clone()),
            _ if cell.preview_spec().is_some() && cells.in_flight.is_some() => {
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
        if ringed && index == cells.cursor {
            // On the list's own painter: the body's stops short of the edges.
            meridian_egui::widgets::focus_ring(
                ui,
                rect.shrink(RING),
                meridian_design::radius::CONTROL,
            );
        }
        if pressed(ui, rect, index, cell.says(), !refused) {
            cells.cursor = index;
            picked = Some(index);
        }
    }
    picked
}

/// Draw the row of the mark at `index`: its name, Mosaic's own, and why it
/// cannot be drawn or the columns it starts with. Answers whether it was
/// clicked.
fn draw_mark(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    index: usize,
    cells: &mut FourSquare,
    mode: Mode,
) -> bool {
    let ringed = index == cells.cursor && cells.rings(ui.ctx());
    let entry = &mut cells.entries[index];
    entry.drawn = rect.intersect(ui.clip_rect());
    let Cell::Mark { mark, name, on, .. } = &entry.cell else {
        return false;
    };
    let sem = semantic(mode.is_dark());
    let ink = if on.is_ok() {
        sem.text.primary
    } else {
        sem.text.muted
    };
    let mut says = name.clone();
    if says != mark.wire_name() {
        says = format!("{says} ({})", mark.wire_name());
    }
    let why = match on {
        Ok((_, columns)) => format!("with {}", columns.join(" and ")),
        Err(why) => why.clone(),
    };
    let mut job = egui::text::LayoutJob {
        wrap: egui::text::TextWrapping::truncate_at_width(rect.width() - spacing::SPACE_4),
        ..Default::default()
    };
    job.append(
        &says,
        0.0,
        egui::TextFormat::simple(ui_font(), chrome::colour(ink)),
    );
    job.append(
        &why,
        spacing::SPACE_4,
        egui::TextFormat::simple(ui_font(), chrome::colour(sem.text.muted)),
    );
    let galley = ui.painter().layout_job(job);
    let at = rect.left_center() + egui::vec2(spacing::SPACE_2, -galley.size().y / 2.0);
    ui.painter().galley(at, galley, chrome::colour(ink));
    if ringed {
        meridian_egui::widgets::focus_ring(ui, rect.shrink(RING), meridian_design::radius::CONTROL);
    }
    let clicked = pressed(ui, rect, index, &says, on.is_ok());
    if clicked {
        cells.cursor = index;
    }
    clicked
}

/// Whether the entry at `index`, drawn at `rect` and saying `says`, was
/// clicked. One that is `live` shows the hand over it.
fn pressed(ui: &egui::Ui, rect: egui::Rect, index: usize, says: &str, live: bool) -> bool {
    let response = ui.interact(
        rect.intersect(ui.clip_rect()),
        egui::Id::new(("four-square", index)),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, live, says));
    let response = if live {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    response.clicked()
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
            _ => None,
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
            MoreFrom {
                columns,
                protocol: None,
                taken: BTreeSet::new(),
                tables: BTreeSet::new(),
                step_refusal: None,
            },
        );
        let source = square.source(3).expect("the dashboard cell has a source");
        let mut live = crate::pipeline::LiveDashboard::load_str(&source, None)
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

    /// The list over `columns`, its rest not yet made.
    fn square_over(columns: &[ColumnProfile]) -> FourSquare {
        FourSquare::new(
            "n",
            suggestions(columns, "Sales", path(), None),
            "Sales",
            path(),
            MoreFrom {
                columns: columns.to_vec(),
                protocol: None,
                taken: BTreeSet::new(),
                tables: BTreeSet::new(),
                step_refusal: None,
            },
        )
    }

    /// Where the last frame drew each of the first four cells.
    fn first_four(square: &FourSquare) -> [egui::Rect; 4] {
        std::array::from_fn(|i| square.drawn(i).expect("a cell"))
    }

    /// Draw the four-square over `columns` once in a 600 by 400 area, and say
    /// what it drew.
    fn drawn_over(columns: &[ColumnProfile]) -> (FourSquare, Vec<String>) {
        let mut square = square_over(columns);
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
        let drawn = first_four(&square);
        assert!(
            !drawn[1].is_positive() && !drawn[2].is_positive(),
            "{drawn:?}"
        );
        assert_eq!(drawn[0].size(), drawn[3].size());
        assert!((drawn[3].right() - 600.0).abs() < 0.5, "{drawn:?}");
        assert!((drawn[0].bottom() - 400.0).abs() < 0.5, "{drawn:?}");
        for cell in [1, 2] {
            let hidden = square.cell(cell).expect("a cell").says();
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
        assert!(first_four(&square).iter().all(|r| !r.is_positive()));
        let told = said.iter().filter(|s| *s == NOTHING_TO_SUGGEST).count();
        assert_eq!(told, 1, "{said:?}");
    }

    #[test]
    fn the_arrow_keys_step_over_cells_that_are_not_drawn() {
        let mut square = square_over(&[column("region", "VARCHAR", 4)]);
        assert_eq!(square.cursor, 0);
        assert!(square.key(egui::Key::ArrowRight));
        assert_eq!(square.cursor, 3, "the dashboard is beside the bars");
        assert!(square.key(egui::Key::ArrowLeft));
        assert_eq!(square.cursor, 0);
    }

    #[test]
    fn a_last_cell_with_no_neighbour_takes_its_whole_row() {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let rects = cell_rects(area, 3);
        assert_eq!(rects[2].width(), 600.0);
        assert_eq!(rects[2].bottom(), 400.0);
        assert_eq!(rects[0].size(), rects[1].size());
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

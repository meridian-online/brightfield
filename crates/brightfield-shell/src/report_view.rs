//! Read-only Report preview canvas: single-slot background rendering worker
//! with chart PNG caching, file-watch fingerprinting, inline failed-guard
//! banner, status panel for unrun or failed Protocols, and scrollable A4 pages.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use brightfield_report::GuardNotice;
use brightfield_workbench::chrome;
use meridian_design::{control, radius, semantic, spacing, Elevation};
use meridian_egui::{button, Button, CalloutTone, MeridianUi as _, Popover, Weight};
use sha2::{Digest, Sha256};

use crate::design::Mode;
use crate::export::{
    guard_status_text, prepare_report_classified, ReportChartCache, ReportLoadProblem,
};
use crate::protocol::{mono_font, ui_font};

/// How often the report preview stats watched Protocol files on disk when no
/// internal event bumped the app's report-view revision counter.
const WATCH_POLL: Duration = Duration::from_millis(250);

/// Default minimum preview PPI (110 DPI matches `tests/export_pdf.rs`).
const BASE_PREVIEW_PPI: f32 = 110.0;
const MIN_PREVIEW_PPI: f32 = 110.0;
const MAX_PREVIEW_PPI: f32 = 260.0;

/// Baseline logical width of an A4 page in points (`210mm` at 72 pt/in).
const A4_WIDTH_PT: f32 = 595.28;
const MIN_PAGE_WIDTH_PT: f32 = 240.0;
const MIN_ZOOM: f32 = 0.35;
const MAX_ZOOM: f32 = 2.5;
const ZOOM_STEP: f32 = 0.15;
const MAX_GUARD_BANNER_HEIGHT: f32 = 132.0;
const STATUS_CARD_MAX_WIDTH: f32 = 520.0;
const NARROW_HEADER_WRAP_WIDTH: f32 = 660.0;

/// One rendered A4 page decoded into RGBA pixels off the UI thread.
#[derive(Clone, Debug)]
pub struct RenderedPageRgba {
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Tightly packed RGBA8 pixel bytes (`width * height * 4`).
    pub rgba: Vec<u8>,
}

/// Worker result for a report preview render request.
#[derive(Clone, Debug)]
pub enum ReportPreviewOutcome {
    /// Resolved and rasterised report pages ready for texture upload.
    Ready {
        /// Rendered A4 page bitmaps in reading order.
        pages: Vec<RenderedPageRgba>,
        /// Failed or unrun narrative guard checks surfaced in the report.
        failed_guards: Vec<GuardNotice>,
        /// Resolved report Markdown file on disk.
        report_file: PathBuf,
        /// Display title resolved from frontmatter or `README.md` / manifest.
        title: String,
        /// Deterministic hash over the rendered page RGBA bytes.
        pixel_hash: u64,
    },
    /// The Protocol must run (unrun, failed/partial run, or stale step/manifest).
    NeedsRun {
        /// Short panel heading explaining why preview pages cannot show.
        heading: String,
        /// Supporting diagnostic detail naming the cause or changed file.
        detail: String,
        /// Optional resolved report file path so *Reveal file* can still act.
        report_file: Option<PathBuf>,
    },
    /// Report parse, binding resolution, chart, GPU, or IO error.
    Error {
        /// Exact error lines formatted for display.
        detail: String,
        /// Optional resolved report file path so *Reveal file* can still act.
        report_file: Option<PathBuf>,
    },
}

/// Modification timestamp and byte length of a readable file on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStat {
    /// Last modification time reported by the filesystem.
    pub modified: Option<SystemTime>,
    /// Byte length of the file.
    pub len: u64,
}

/// File path paired with its optional metadata stamp when readable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedFileStamp {
    /// Watched file path on disk.
    pub path: PathBuf,
    /// Metadata stamp when present and readable.
    pub stamp: Option<FileStat>,
}

/// Complete fingerprint over every input that affects report preview output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportRequestKey {
    /// Canonical or workspace Protocol folder.
    pub dir: PathBuf,
    /// Confined mode (`!trusted`): reads only `.results/` snapshots.
    pub confined: bool,
    /// Output raster PPI bit representation (`preview_ppi.to_bits()`).
    pub ppi_bits: u32,
    /// Window revision bumped on run landings, trust changes, and doc swaps.
    pub revision: u64,
    /// Report path on disk paired with SHA-256 content digest.
    pub report_digest: Option<(PathBuf, [u8; 32])>,
    /// Manifest SHA-256 content digest (`arcform.yaml`).
    pub manifest_digest: Option<[u8; 32]>,
    /// Modification time and byte length of SQL steps, charts, dashboards, panels, and DB.
    pub watched_files: Vec<WatchedFileStamp>,
    /// Entry count and newest mtime in `crate::run::runs_dir(dir)`.
    pub runs_mark: Option<(usize, Option<SystemTime>)>,
}

struct ReportJob {
    key: ReportRequestKey,
    dir: PathBuf,
    confined: bool,
    preview_ppi: f32,
    report_file_hint: Option<PathBuf>,
    send: mpsc::Sender<ReportWorkerMessage>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

struct ReportWorkerMessage {
    key: ReportRequestKey,
    outcome: ReportPreviewOutcome,
}

/// Single-slot latest-request-wins background worker for report preview renders.
///
/// Mirrors `ShelfWorker`'s latest-request-wins semantics: at most one
/// render runs at a time, superseded requests waiting in `next` are replaced
/// cleanly before running, and rendered chart PNGs are reused across renders via
/// [`ReportChartCache`] keyed by `(dir, path, chart_hash, run_id, confined)`.
#[derive(Default)]
pub struct ReportPreviewWorker {
    next: Arc<Mutex<Option<ReportJob>>>,
    busy: Arc<AtomicBool>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    chart_cache: Arc<Mutex<ReportChartCache>>,
}

impl Drop for ReportPreviewWorker {
    fn drop(&mut self) {
        self.withdraw();
        let workers =
            std::mem::take(&mut *self.workers.lock().unwrap_or_else(PoisonError::into_inner));
        crate::data_grid::join_preview_workers(workers);
    }
}

impl ReportPreviewWorker {
    /// Withdraw any pending queued request whose result is no longer wanted.
    pub fn withdraw(&self) {
        self.next
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// Snapshot cumulative `(cache_hits, gpu_captures)` across renders.
    #[must_use]
    pub fn cache_stats(&self) -> (usize, usize) {
        let cache = self
            .chart_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (cache.hits, cache.captures)
    }

    /// Reset chart cache (for example when switching away or clearing state).
    pub fn clear_cache(&self) {
        self.chart_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Shared chart PNG cache handle reused across preview renders and background PDF exports.
    #[must_use]
    pub fn shared_chart_cache(&self) -> Arc<Mutex<ReportChartCache>> {
        Arc::clone(&self.chart_cache)
    }

    fn ask(&self, job: ReportJob) -> std::io::Result<()> {
        *self.next.lock().unwrap_or_else(PoisonError::into_inner) = Some(job);
        if self.busy.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let next = Arc::clone(&self.next);
        let busy = Arc::clone(&self.busy);
        let cache = Arc::clone(&self.chart_cache);
        let spawned = std::thread::Builder::new()
            .name("report-preview".to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || Self::serve(&next, &busy, &cache));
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

    fn serve(
        next: &Mutex<Option<ReportJob>>,
        busy: &AtomicBool,
        chart_cache: &Mutex<ReportChartCache>,
    ) {
        struct WakeOnDrop(Arc<dyn Fn() + Send + Sync>);
        impl Drop for WakeOnDrop {
            fn drop(&mut self) {
                (self.0)();
            }
        }

        loop {
            let taken = next.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(job) = taken {
                let _wake = WakeOnDrop(Arc::clone(&job.wake));
                let ReportJob {
                    key,
                    dir,
                    confined,
                    preview_ppi,
                    report_file_hint,
                    send,
                    wake: _,
                } = job;
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    render_preview_outcome(
                        &dir,
                        confined,
                        preview_ppi,
                        report_file_hint.as_deref(),
                        chart_cache,
                    )
                }))
                .unwrap_or_else(|_| ReportPreviewOutcome::Error {
                    detail: "Rendering the report preview failed unexpectedly.".to_string(),
                    report_file: report_file_hint,
                });
                let _ = send.send(ReportWorkerMessage { key, outcome });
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

fn render_preview_outcome(
    dir: &Path,
    confined: bool,
    preview_ppi: f32,
    report_file_hint: Option<&Path>,
    chart_cache: &Mutex<ReportChartCache>,
) -> ReportPreviewOutcome {
    let prepared = match prepare_report_classified(dir, confined, Some(chart_cache)) {
        Ok(report) => report,
        Err(ReportLoadProblem::NeedsRun { heading, detail }) => {
            return ReportPreviewOutcome::NeedsRun {
                heading,
                detail,
                report_file: report_file_hint.map(Path::to_path_buf),
            };
        }
        Err(ReportLoadProblem::Error(lines)) => {
            return ReportPreviewOutcome::Error {
                detail: lines.join("\n"),
                report_file: report_file_hint.map(Path::to_path_buf),
            };
        }
    };

    let pages_png = match brightfield_report::preview_pages(&prepared.input(), preview_ppi) {
        Ok(pages) => pages,
        Err(detail) => {
            return ReportPreviewOutcome::Error {
                detail,
                report_file: Some(prepared.report_file),
            };
        }
    };

    let mut pages = Vec::with_capacity(pages_png.len());
    let mut hasher = DefaultHasher::new();
    for (idx, png) in pages_png.iter().enumerate() {
        let decoded = match image::load_from_memory(png) {
            Ok(img) => img.into_rgba8(),
            Err(e) => {
                return ReportPreviewOutcome::Error {
                    detail: format!(
                        "Could not decode preview page {}: {e}",
                        idx.saturating_add(1)
                    ),
                    report_file: Some(prepared.report_file),
                };
            }
        };
        let (width, height) = decoded.dimensions();
        let rgba = decoded.into_raw();
        width.hash(&mut hasher);
        height.hash(&mut hasher);
        rgba.hash(&mut hasher);
        pages.push(RenderedPageRgba {
            width,
            height,
            rgba,
        });
    }

    let title = prepared
        .input_owned
        .title
        .clone()
        .unwrap_or_else(|| "Report".to_string());

    ReportPreviewOutcome::Ready {
        pages,
        failed_guards: prepared.failed_guards,
        report_file: prepared.report_file,
        title,
        pixel_hash: hasher.finish(),
    }
}

/// Zoom mode for the rendered A4 preview pages.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ReportZoom {
    /// Fit each page horizontally into the available canvas width.
    #[default]
    FitWidth,
    /// Fixed zoom multiplier relative to A4 baseline width (`595.28` pt).
    Scale(f32),
}

/// Landed preview state held after worker completion, minus GPU texture handles.
#[derive(Clone, Debug)]
pub enum LandedReportState {
    /// Rendered report ready to show with uploaded GPU page textures.
    Ready {
        failed_guards: Vec<GuardNotice>,
        report_file: PathBuf,
        title: String,
        pixel_hash: u64,
    },
    /// Protocol needs a run before report bindings can resolve.
    NeedsRun {
        heading: String,
        detail: String,
        report_file: Option<PathBuf>,
    },
    /// Parse, binding, chart, or render error.
    Error {
        detail: String,
        report_file: Option<PathBuf>,
    },
}

/// Window state for the read-only Report preview canvas.
#[derive(Default)]
pub struct ReportViewState {
    requested_key: Option<ReportRequestKey>,
    completed_key: Option<ReportRequestKey>,
    pending: Option<mpsc::Receiver<ReportWorkerMessage>>,
    in_flight: bool,
    generation: u64,
    textures: Vec<egui::TextureHandle>,
    landed: Option<LandedReportState>,
    zoom: ReportZoom,
    last_fit_scale: f32,
    current_page: usize,
    last_watch_check: Option<Instant>,
    known_report_file: Option<PathBuf>,
    controls: Vec<chrome::NamedControl>,
}

impl ReportViewState {
    /// Drop active requests, cached page textures, and landed preview state.
    pub fn reset(&mut self, worker: &ReportPreviewWorker) {
        worker.withdraw();
        self.requested_key = None;
        self.completed_key = None;
        self.pending = None;
        self.in_flight = false;
        self.textures.clear();
        self.landed = None;
        self.zoom = ReportZoom::FitWidth;
        self.last_fit_scale = 1.0;
        self.current_page = 1;
        self.last_watch_check = None;
        self.known_report_file = None;
        self.controls.clear();
    }

    /// Resolved report Markdown path on disk from landed preview or latest poll.
    #[must_use]
    pub fn report_file(&self) -> Option<&Path> {
        match &self.landed {
            Some(LandedReportState::Ready { report_file, .. }) => Some(report_file.as_path()),
            Some(LandedReportState::NeedsRun { report_file, .. })
            | Some(LandedReportState::Error { report_file, .. }) => {
                report_file.as_deref().or(self.known_report_file.as_deref())
            }
            None => self.known_report_file.as_deref(),
        }
    }

    /// Clear transient control rects for the current frame.
    pub fn begin_frame(&mut self) {
        self.controls.clear();
    }

    /// Controls drawn by the Report canvas on the last frame.
    #[must_use]
    pub fn controls(&self) -> &[chrome::NamedControl] {
        &self.controls
    }

    /// Whether a background worker render is currently in flight or queued.
    #[must_use]
    pub const fn loading(&self) -> bool {
        self.in_flight
    }

    /// Number of rendered page textures currently held.
    #[must_use]
    pub fn page_count(&self) -> usize {
        self.textures.len()
    }

    /// Pixel dimensions `[width, height]` of each currently held page texture.
    #[must_use]
    pub fn page_sizes(&self) -> Vec<[usize; 2]> {
        self.textures
            .iter()
            .map(egui::TextureHandle::size)
            .collect()
    }

    /// Monotonically incremented whenever a new worker outcome lands.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Pixel hash of the currently landed `Ready` preview pages, or `0` otherwise.
    #[must_use]
    pub fn pixel_hash(&self) -> u64 {
        match &self.landed {
            Some(LandedReportState::Ready { pixel_hash, .. }) => *pixel_hash,
            _ => 0,
        }
    }

    /// Title resolved by the last landed `Ready` report preview, if any.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        match &self.landed {
            Some(LandedReportState::Ready { title, .. }) => Some(title.as_str()),
            _ => None,
        }
    }

    /// Poll finished background results onto `ctx` without blocking UI frames.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = self.pending.as_ref() else {
            return false;
        };
        let mut latest = None;
        loop {
            match rx.try_recv() {
                Ok(msg) => latest = Some(msg),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.in_flight = false;
                    if latest.is_none() {
                        return false;
                    }
                    break;
                }
            }
        }
        let Some(msg) = latest else {
            return false;
        };
        if self.requested_key.as_ref() == Some(&msg.key) {
            self.in_flight = false;
            self.pending = None;
        }
        self.apply_outcome(ctx, msg.key, msg.outcome);
        ctx.request_repaint();
        true
    }

    fn apply_outcome(
        &mut self,
        ctx: &egui::Context,
        key: ReportRequestKey,
        outcome: ReportPreviewOutcome,
    ) {
        self.completed_key = Some(key);
        self.generation = self.generation.wrapping_add(1);
        match outcome {
            ReportPreviewOutcome::Ready {
                pages,
                failed_guards,
                report_file,
                title,
                pixel_hash,
            } => {
                let mut handles = Vec::with_capacity(pages.len());
                for (idx, page) in pages.into_iter().enumerate() {
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [page.width as usize, page.height as usize],
                        &page.rgba,
                    );
                    let tex = ctx.load_texture(
                        format!("bf-report-page-{}-{idx}", self.generation),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    handles.push(tex);
                }
                self.textures = handles;
                self.current_page = if self.textures.is_empty() {
                    0
                } else {
                    self.current_page.clamp(1, self.textures.len())
                };
                self.landed = Some(LandedReportState::Ready {
                    failed_guards,
                    report_file,
                    title,
                    pixel_hash,
                });
            }
            ReportPreviewOutcome::NeedsRun {
                heading,
                detail,
                report_file,
            } => {
                // Clear stale textures immediately when Protocol needs a run.
                self.textures.clear();
                self.current_page = 0;
                self.landed = Some(LandedReportState::NeedsRun {
                    heading,
                    detail,
                    report_file,
                });
            }
            ReportPreviewOutcome::Error {
                detail,
                report_file,
            } => {
                self.textures.clear();
                self.current_page = 0;
                self.landed = Some(LandedReportState::Error {
                    detail,
                    report_file,
                });
            }
        }
    }

    /// Ensure an up-to-date preview render is either completed or in flight for `dir`.
    ///
    /// Disk stat checks are throttled to `WATCH_POLL` once a request has been
    /// scheduled, unless `revision` or `confined` changed directly in the window.
    pub fn ensure_up_to_date(
        &mut self,
        ctx: &egui::Context,
        worker: &ReportPreviewWorker,
        dir: &Path,
        confined: bool,
        revision: u64,
        run_in_progress: bool,
    ) {
        let watch_due = self
            .last_watch_check
            .is_none_or(|t| t.elapsed() >= WATCH_POLL);
        if run_in_progress {
            if self.known_report_file.is_none()
                || self.requested_key.as_ref().is_some_and(|k| k.dir != dir)
                || watch_due
            {
                self.last_watch_check = Some(Instant::now());
                self.known_report_file = arc::spec::report_path(dir)
                    .ok()
                    .flatten()
                    .map(|rel| dir.join(rel));
            }
            ctx.request_repaint_after(WATCH_POLL);
            return;
        }
        let preview_ppi = preview_ppi_for(ctx.pixels_per_point());
        let ppi_bits = preview_ppi.to_bits();
        let structural_changed = self.requested_key.as_ref().is_none_or(|k| {
            k.dir != dir
                || k.confined != confined
                || k.ppi_bits != ppi_bits
                || k.revision != revision
        });
        ctx.request_repaint_after(WATCH_POLL);
        if !structural_changed && !watch_due {
            return;
        }
        self.last_watch_check = Some(Instant::now());
        let (key, report_file_hint) = compute_request_key(dir, confined, preview_ppi, revision);
        self.known_report_file.clone_from(&report_file_hint);
        if self.requested_key.as_ref() == Some(&key) {
            return;
        }
        let (send, rx) = mpsc::channel();
        let wake_ctx = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let job = ReportJob {
            key: key.clone(),
            dir: dir.to_path_buf(),
            confined,
            preview_ppi,
            report_file_hint,
            send,
            wake,
        };
        if worker.ask(job).is_ok() {
            self.requested_key = Some(key);
            self.pending = Some(rx);
            self.in_flight = true;
            ctx.request_repaint();
        }
    }
}

/// Compute `preview_ppi` clamped for crisp rasterisation matching host DPI.
#[must_use]
pub fn preview_ppi_for(pixels_per_point: f32) -> f32 {
    (BASE_PREVIEW_PPI * pixels_per_point.max(1.0)).clamp(MIN_PREVIEW_PPI, MAX_PREVIEW_PPI)
}

fn sha256_file(path: &Path) -> Option<[u8; 32]> {
    let bytes = std::fs::read(path).ok()?;
    Some(Sha256::digest(&bytes).into())
}

fn file_stat(path: &Path) -> Option<FileStat> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStat {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

fn collect_watched_dir(dir: &Path, sub: &str, out: &mut Vec<PathBuf>) {
    let folder = dir.join(sub);
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            out.push(p);
        }
    }
}

fn runs_mark(dir: &Path) -> Option<(usize, Option<SystemTime>)> {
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

fn compute_request_key(
    dir: &Path,
    confined: bool,
    preview_ppi: f32,
    revision: u64,
) -> (ReportRequestKey, Option<PathBuf>) {
    let report_rel = arc::spec::report_path(dir).ok().flatten();
    let report_file = report_rel.as_ref().map(|rel| dir.join(rel));
    let report_digest = report_file
        .as_ref()
        .and_then(|p| sha256_file(p).map(|h| (p.clone(), h)));
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let manifest_digest = sha256_file(&manifest_path);

    let mut watch_paths = Vec::new();
    for sub in [
        "charts",
        "dashboards",
        "panels",
        "models",
        "measures",
        "checks",
    ] {
        collect_watched_dir(dir, sub, &mut watch_paths);
    }
    watch_paths.push(
        dir.join(crate::share_protocol::RESULTS_DIR)
            .join("run-summary.json"),
    );
    if let Ok(db) = arc::spec::protocol_db_path(dir) {
        watch_paths.push(db);
    }
    watch_paths.sort();
    watch_paths.dedup();
    let watched_files = watch_paths
        .into_iter()
        .map(|path| {
            let stamp = file_stat(&path);
            WatchedFileStamp { path, stamp }
        })
        .collect();

    let key = ReportRequestKey {
        dir: dir.to_path_buf(),
        confined,
        ppi_bits: preview_ppi.to_bits(),
        revision,
        report_digest,
        manifest_digest,
        watched_files,
        runs_mark: runs_mark(dir),
    };
    (key, report_file)
}

/// Actions emitted by [`draw_report_canvas`] back to [`MeridianApp`](crate::window::MeridianApp).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportViewAction {
    /// No user action triggered this frame.
    None,
    /// User clicked *Export report as PDF*.
    ExportPdf,
    /// User clicked *Reveal file* to reveal the report Markdown file on disk.
    RevealFile(PathBuf),
    /// User clicked *Run Protocol* in the status panel.
    RunProtocol,
    /// User clicked *Gallery* when this Protocol also carries panel tiles.
    BackToPanels,
}

/// Inputs passed to [`draw_report_canvas`] in a single parameter struct.
pub struct ReportCanvasContext<'a> {
    /// Mutable preview state holding textures, landed status, and zoom.
    pub state: &'a mut ReportViewState,
    /// Fallback title for the report before the worker lands.
    pub fallback_title: &'a str,
    /// Reason *Export report as PDF* cannot currently act, from the shared availability predicate.
    pub export_unavailable_reason: Option<String>,
    /// Whether this Protocol is trusted and permitted to execute runs.
    pub can_run: bool,
    /// Reason *Run Protocol* cannot currently run, when unavailable.
    pub run_unavailable_reason: Option<String>,
    /// Whether the window already has a filled move on this frame (`Filled::Run`, `Filled::Save`,
    /// or `Filled::KeepAsStep`). The panel's *Run Protocol* is then drawn at the default weight
    /// without a resting keycap, so the screen shows at most one filled button and respects the
    /// filled-button priority order.
    pub screen_has_filled: bool,
    /// Whether this Protocol also carries panel tiles to return to.
    pub has_panels: bool,
    /// Window light/dark appearance mode.
    pub mode: Mode,
}

/// Draw the read-only Report preview canvas: header toolbar, inline failed-guard
/// banner when any premise check failed, unrun/failed-run status panel with
/// *Run Protocol*, or scrollable vertical stack of rendered A4 pages.
pub fn draw_report_canvas(ui: &mut egui::Ui, cx: ReportCanvasContext<'_>) -> ReportViewAction {
    let ReportCanvasContext {
        state,
        fallback_title,
        export_unavailable_reason,
        can_run,
        run_unavailable_reason,
        screen_has_filled,
        has_panels,
        mode,
    } = cx;
    let sem = semantic(mode.is_dark());
    let report_file = state.report_file().map(Path::to_path_buf);
    let mut action = draw_report_header(
        ui,
        state,
        report_file,
        export_unavailable_reason.as_deref(),
        has_panels,
        mode,
    );

    // 2. Top inline failed-guard banner when any premise check failed or did not run.
    if let Some(LandedReportState::Ready { failed_guards, .. }) = &state.landed {
        if !failed_guards.is_empty() {
            draw_failed_guards_banner(ui, failed_guards, mode);
        }
    }

    // 3. Canvas body: status panel, error card, loading note, or scrollable A4 pages.
    match &state.landed {
        Some(LandedReportState::NeedsRun {
            heading, detail, ..
        }) => {
            if draw_needs_run_panel(
                ui,
                heading,
                detail,
                RunOffer {
                    can_run,
                    unavailable_reason: run_unavailable_reason.as_deref(),
                    screen_has_filled,
                },
                &mut state.controls,
                mode,
            ) == Some(true)
            {
                action = ReportViewAction::RunProtocol;
            }
        }
        Some(LandedReportState::Error { detail, .. }) => {
            draw_error_panel(ui, fallback_title, detail, mode);
        }
        Some(LandedReportState::Ready { .. }) => {
            let avail_w = ui.available_width();
            let fit_scale = ((avail_w - 2.0 * spacing::SPACE_6).max(MIN_PAGE_WIDTH_PT)
                / A4_WIDTH_PT)
                .clamp(MIN_ZOOM, MAX_ZOOM);
            state.last_fit_scale = fit_scale;
            let active_scale = match state.zoom {
                ReportZoom::FitWidth => fit_scale,
                ReportZoom::Scale(s) => s.clamp(MIN_ZOOM, MAX_ZOOM),
            };
            let prev_page = state.current_page;
            let visible = draw_page_stack(ui, &state.textures, active_scale, mode);
            if let Some(page) = visible {
                state.current_page = page;
                if page != prev_page {
                    ui.ctx().request_repaint();
                }
            }
        }
        None => {
            ui.vertical_centered(|ui| {
                ui.add_space(spacing::SECTION_GAP);
                let text = if state.in_flight {
                    format!("Rendering {fallback_title} preview\u{2026}")
                } else {
                    format!("Preparing {fallback_title} preview\u{2026}")
                };
                ui.label(
                    egui::RichText::new(text)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            });
        }
    }

    action
}

fn zoom_percent(scale: f32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        (scale.clamp(MIN_ZOOM, MAX_ZOOM) * 100.0).round() as u32
    }
}

fn draw_report_header(
    ui: &mut egui::Ui,
    state: &mut ReportViewState,
    report_file: Option<PathBuf>,
    export_unavailable_reason: Option<&str>,
    has_panels: bool,
    mode: Mode,
) -> ReportViewAction {
    let mut action = ReportViewAction::None;
    let sem = semantic(mode.is_dark());
    let total_width = ui.available_width();
    let row_h = control::HEIGHT_MD + spacing::SPACE_2;
    let stacked = total_width < NARROW_HEADER_WRAP_WIDTH;
    let bar_h = if stacked {
        row_h * 2.0 + spacing::SPACE_1
    } else {
        control::HEIGHT_MD + spacing::SPACE_3
    };
    let (bar_rect, _) =
        ui.allocate_exact_size(egui::vec2(total_width, bar_h), egui::Sense::hover());
    // The bar is the head of the sheet the report stands on: the sheet's tone, rounded where
    // the sheet is, with the rule at its foot to set it off from the pages.
    ui.painter().rect_filled(
        bar_rect,
        chrome::sheet_head_corners(),
        chrome::colour(sem.surfaces.raised),
    );
    ui.painter().line_segment(
        [bar_rect.left_bottom(), bar_rect.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, chrome::colour(sem.borders.subtle)),
    );

    let bar_inner = bar_rect.shrink2(egui::vec2(spacing::SPACE_4, spacing::SPACE_1));
    let (left_rect, mut right_rect) = if stacked {
        let mid_y = bar_inner.min.y + row_h;
        (
            egui::Rect::from_min_max(bar_inner.min, egui::pos2(bar_inner.max.x, mid_y)),
            egui::Rect::from_min_max(
                egui::pos2(bar_inner.min.x, mid_y + spacing::SPACE_1),
                bar_inner.max,
            ),
        )
    } else {
        (bar_inner, bar_inner)
    };

    let mut left_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(left_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    left_ui.spacing_mut().item_spacing.x = spacing::SPACE_2;

    if has_panels {
        let back_btn = button(
            &mut left_ui,
            Button::new("Gallery").dense().weight(Weight::Quiet),
        );
        record_control(
            &left_ui,
            &mut state.controls,
            back_btn.response.rect,
            "Gallery",
        );
        if back_btn.clicked {
            action = ReportViewAction::BackToPanels;
        }
    }

    let export_btn_spec = match export_unavailable_reason {
        None => Button::new("Export report as PDF").dense(),
        Some(reason) => Button::new("Export report as PDF")
            .dense()
            .unavailable(reason),
    };
    let export_btn = button(&mut left_ui, export_btn_spec);
    if let (Some(anchor), Some(reason)) =
        (export_btn.pointed_unavailable, export_unavailable_reason)
    {
        let _ = Popover::show_reason(
            left_ui.ctx(),
            "report-export-unavailable-reason",
            anchor,
            reason,
            None,
        );
    }
    record_control(
        &left_ui,
        &mut state.controls,
        export_btn.response.rect,
        "Export report as PDF",
    );
    if export_btn.clicked {
        action = ReportViewAction::ExportPdf;
    }

    const REVEAL_UNAVAILABLE_REASON: &str = "No report Markdown file found on disk.";
    let reveal_target = report_file.filter(|p| p.exists());
    let reveal_btn_spec = match &reveal_target {
        Some(_) => Button::new("Reveal file").dense(),
        None => Button::new("Reveal file")
            .dense()
            .unavailable(REVEAL_UNAVAILABLE_REASON),
    };
    let reveal_btn = button(&mut left_ui, reveal_btn_spec);
    if let Some(anchor) = reveal_btn.pointed_unavailable {
        let _ = Popover::show_reason(
            left_ui.ctx(),
            "report-reveal-unavailable-reason",
            anchor,
            REVEAL_UNAVAILABLE_REASON,
            None,
        );
    }
    record_control(
        &left_ui,
        &mut state.controls,
        reveal_btn.response.rect,
        "Reveal file",
    );
    if reveal_btn.clicked {
        if let Some(path) = reveal_target {
            action = ReportViewAction::RevealFile(path);
        }
    }

    if !stacked {
        let left_end = left_ui.min_rect().right();
        right_rect.min.x = (left_end + spacing::SPACE_3).min(bar_inner.max.x);
    }

    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(right_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    right_ui.spacing_mut().item_spacing.x = spacing::SPACE_2;

    let plus_btn = button(&mut right_ui, Button::new("+").dense());
    record_control(&right_ui, &mut state.controls, plus_btn.response.rect, "+");
    if plus_btn.clicked {
        let base = match state.zoom {
            ReportZoom::FitWidth => state.last_fit_scale,
            ReportZoom::Scale(s) => s,
        };
        state.zoom = ReportZoom::Scale((base + ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM));
    }

    let fit_weight = if matches!(state.zoom, ReportZoom::FitWidth) {
        Weight::Default
    } else {
        Weight::Quiet
    };
    let fit_btn = button(&mut right_ui, Button::new("Fit").dense().weight(fit_weight));
    record_control(&right_ui, &mut state.controls, fit_btn.response.rect, "Fit");
    if fit_btn.clicked {
        state.zoom = ReportZoom::FitWidth;
    }

    let minus_btn = button(&mut right_ui, Button::new("-").dense());
    record_control(&right_ui, &mut state.controls, minus_btn.response.rect, "-");
    if minus_btn.clicked {
        let base = match state.zoom {
            ReportZoom::FitWidth => state.last_fit_scale,
            ReportZoom::Scale(s) => s,
        };
        state.zoom = ReportZoom::Scale((base - ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM));
    }

    let zoom_label = match state.zoom {
        ReportZoom::FitWidth => format!("{}%", zoom_percent(state.last_fit_scale)),
        ReportZoom::Scale(s) => format!("{}%", zoom_percent(s)),
    };
    right_ui.label(
        egui::RichText::new(zoom_label)
            .font(mono_font())
            .color(chrome::colour(sem.text.muted)),
    );

    let page_count = state.textures.len();
    if page_count > 0 {
        let current = state.current_page.clamp(1, page_count);
        right_ui.add_space(spacing::SPACE_3);
        right_ui.label(
            egui::RichText::new(format!("Page {current} of {page_count}"))
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
    }

    action
}

fn format_guard_row(guard: &GuardNotice) -> String {
    let status = guard_status_text(guard);
    let risk = guard.risk.trim();
    if risk.is_empty() {
        format!("{} ({status})", guard.name)
    } else {
        format!("{} ({status}) - risk: {risk}", guard.name)
    }
}

fn draw_failed_guards_banner(ui: &mut egui::Ui, guards: &[GuardNotice], mode: Mode) {
    let sem = semantic(mode.is_dark());
    let heading = if guards.len() == 1 {
        "1 failed premise check in this report".to_string()
    } else {
        format!("{} failed premise checks in this report", guards.len())
    };
    crate::window::canvas_condition_frame(ui, CalloutTone::Warning).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            egui::RichText::new(heading)
                .font(ui_font())
                .strong()
                .color(chrome::colour(sem.text.primary)),
        );
        ui.add_space(spacing::SPACE_1);
        egui::ScrollArea::vertical()
            .id_salt("report-failed-guards-banner")
            .max_height(MAX_GUARD_BANNER_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for guard in guards {
                    ui.label(
                        egui::RichText::new(format_guard_row(guard))
                            .font(ui_font())
                            .color(chrome::colour(sem.text.secondary)),
                    );
                }
            });
    });
}

/// How the needs-run panel offers *Run Protocol*.
struct RunOffer<'a> {
    /// Whether the Protocol may run now.
    can_run: bool,
    /// Why it cannot, when it cannot.
    unavailable_reason: Option<&'a str>,
    /// Whether the screen already has a filled move, which leaves this button at the default
    /// weight without a resting keycap.
    screen_has_filled: bool,
}

fn draw_needs_run_panel(
    ui: &mut egui::Ui,
    heading: &str,
    detail: &str,
    offer: RunOffer<'_>,
    controls: &mut Vec<chrome::NamedControl>,
    mode: Mode,
) -> Option<bool> {
    let sem = semantic(mode.is_dark());
    let t = ui.tokens();
    let mut clicked = None;
    ui.vertical_centered(|ui| {
        ui.add_space(spacing::SECTION_GAP);
        ui.set_max_width(
            STATUS_CARD_MAX_WIDTH
                .min((ui.available_width() - spacing::SPACE_6).max(MIN_PAGE_WIDTH_PT)),
        );
        egui::Frame::new()
            .fill(chrome::colour(sem.surfaces.raised))
            .stroke(egui::Stroke::new(
                control::HAIRLINE,
                chrome::colour(sem.borders.subtle),
            ))
            .corner_radius(t.radius_panel)
            .inner_margin(egui::Margin::same(t.space[6] as i8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(heading)
                        .font(ui_font())
                        .strong()
                        .color(chrome::colour(sem.text.primary)),
                );
                ui.add_space(spacing::SPACE_2);
                ui.label(
                    egui::RichText::new(detail)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
                ui.add_space(t.control_gap);
                let unavailable_reason = (!offer.can_run).then(|| {
                    offer
                        .unavailable_reason
                        .unwrap_or("This Protocol cannot currently run.")
                });
                let primary = !offer.screen_has_filled && unavailable_reason.is_none();
                let weight = if primary {
                    Weight::Primary
                } else {
                    Weight::Default
                };
                let key = run_key_label();
                let mut run_btn_spec = Button::new("Run Protocol").weight(weight);
                if let (true, Some(k)) = (primary, key.as_deref()) {
                    run_btn_spec = run_btn_spec.keystroke(k);
                }
                if let Some(reason) = unavailable_reason {
                    run_btn_spec = run_btn_spec.unavailable(reason);
                }
                let btn = button(ui, run_btn_spec);
                match (btn.pointed_unavailable, unavailable_reason) {
                    (Some(anchor), Some(reason)) => {
                        let _ = Popover::show_reason(
                            ui.ctx(),
                            "report-run-unavailable-reason",
                            anchor,
                            reason,
                            None,
                        );
                    }
                    (_, Some(_)) => {}
                    (_, None) => {
                        let _ = meridian_egui::tooltip_for_action(
                            btn.response.clone(),
                            "Run Protocol",
                            key.as_deref(),
                        );
                    }
                }
                record_control(ui, controls, btn.response.rect, "Run Protocol");
                clicked = Some(btn.clicked);
            });
    });
    clicked
}

fn run_key_label() -> Option<String> {
    let registry = brightfield_keys::registry();
    let binding = registry
        .iter()
        .find(|v| v.longname == crate::window::RUN_PROTOCOL)
        .and_then(|v| v.binding_specs.first())?;
    Some(brightfield_keys::keys_label(
        binding.keystrokes,
        brightfield_keys::KeyPlatform::host(),
    ))
}

fn draw_error_panel(ui: &mut egui::Ui, title: &str, detail: &str, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let t = ui.tokens();
    ui.add_space(spacing::SPACE_4);
    crate::window::canvas_condition_frame(ui, CalloutTone::Warning).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            egui::RichText::new(format!("Could not render report preview for {title}"))
                .font(ui_font())
                .strong()
                .color(chrome::colour(sem.text.primary)),
        );
        ui.add_space(t.space[2]);
        egui::ScrollArea::vertical()
            .id_salt("report-preview-error-detail")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(detail)
                        .font(mono_font())
                        .color(chrome::colour(sem.text.secondary)),
                );
            });
    });
}

fn record_control(
    ui: &egui::Ui,
    controls: &mut Vec<chrome::NamedControl>,
    rect: egui::Rect,
    label: &str,
) {
    let clipped = rect.intersect(ui.clip_rect());
    if clipped.width() > 0.0 && clipped.height() > 0.0 {
        controls.push(chrome::NamedControl::labelled(clipped, label));
    }
}

fn page_shadow(dark: bool) -> egui::epaint::Shadow {
    match Elevation::Overlay.shadow(dark) {
        None => egui::epaint::Shadow::NONE,
        Some(s) =>
        {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            egui::epaint::Shadow {
                offset: [s.x as i8, s.y as i8],
                blur: s.blur as u8,
                spread: 0,
                color: chrome::colour(s.colour),
            }
        }
    }
}

fn draw_page_stack(
    ui: &mut egui::Ui,
    textures: &[egui::TextureHandle],
    scale: f32,
    mode: Mode,
) -> Option<usize> {
    let sem = semantic(mode.is_dark());
    let dark = mode.is_dark();
    let t = ui.tokens();
    let shadow = page_shadow(dark);
    let mut visible_page: Option<(f32, usize)> = None;

    egui::ScrollArea::both()
        .id_salt("report-preview-pages")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let clip = ui.clip_rect();
            ui.add_space(t.space[5]);
            let avail_w = ui.available_width();
            for (idx, tex) in textures.iter().enumerate() {
                let [px_w, px_h] = tex.size();
                if px_w == 0 || px_h == 0 {
                    continue;
                }
                let page_w = (A4_WIDTH_PT * scale).max(MIN_PAGE_WIDTH_PT);
                #[allow(clippy::cast_precision_loss)]
                let page_h = page_w * (px_h as f32 / px_w as f32);
                let size = egui::vec2(page_w, page_h);
                let row_w = avail_w.max(page_w + 2.0 * t.space[5]);
                let (row_rect, _) =
                    ui.allocate_exact_size(egui::vec2(row_w, page_h), egui::Sense::hover());
                let page_rect = egui::Rect::from_center_size(row_rect.center(), size);
                let overlap_h = (page_rect.bottom().min(clip.bottom())
                    - page_rect.top().max(clip.top()))
                .max(0.0);
                if overlap_h > 0.0 && visible_page.is_none_or(|(best_h, _)| overlap_h > best_h) {
                    visible_page = Some((overlap_h, idx + 1));
                }
                if ui.is_rect_visible(page_rect) {
                    if shadow != egui::epaint::Shadow::NONE {
                        ui.painter().add(shadow.as_shape(page_rect, radius::NONE));
                    }
                    egui::Image::new((tex.id(), size)).paint_at(ui, page_rect);
                    ui.painter().rect_stroke(
                        page_rect,
                        radius::NONE,
                        egui::Stroke::new(control::HAIRLINE, chrome::colour(sem.borders.subtle)),
                        egui::StrokeKind::Outside,
                    );
                }
                ui.add_space(t.space[5]);
            }
        });
    visible_page
        .map(|(_, page)| page)
        .or_else(|| (!textures.is_empty()).then_some(textures.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_state(ctx: &egui::Context, page_count: usize) -> ReportViewState {
        let mut state = ReportViewState::default();
        let fill = chrome::colour(semantic(false).surfaces.app);
        let textures = (0..page_count)
            .map(|idx| {
                ctx.load_texture(
                    format!("test-report-page-{idx}"),
                    egui::ColorImage::filled([2, 3], fill),
                    egui::TextureOptions::LINEAR,
                )
            })
            .collect();
        state.textures = textures;
        state.current_page = 1;
        state.landed = Some(LandedReportState::Ready {
            failed_guards: Vec::new(),
            report_file: PathBuf::from("report.md"),
            title: "Test Report".to_string(),
            pixel_hash: 1,
        });
        state
    }

    #[test]
    fn narrow_and_mid_width_header_controls_do_not_overlap() {
        for width in [420.0_f32, 590.0, 600.0, 610.0, 635.0, 660.0, 720.0, 960.0] {
            let ctx = egui::Context::default();
            let mut state = ready_state(&ctx, 12);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0));
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run_ui(raw, |ui| {
                    state.begin_frame();
                    let _ = draw_report_canvas(
                        ui,
                        ReportCanvasContext {
                            state: &mut state,
                            fallback_title: "Test Report",
                            export_unavailable_reason: None,
                            can_run: true,
                            run_unavailable_reason: None,
                            screen_has_filled: false,
                            has_panels: true,
                            mode: Mode::Light,
                        },
                    );
                });
            }

            let controls = state.controls();
            assert_eq!(controls.len(), 6, "width={width}: {controls:?}");
            for i in 0..controls.len() {
                for j in (i + 1)..controls.len() {
                    let a = controls[i].rect;
                    let b = controls[j].rect;
                    assert!(
                        !a.intersects(b),
                        "width={width}: controls {:?} ({a:?}) and {:?} ({b:?}) overlap",
                        controls[i].name,
                        controls[j].name
                    );
                }
            }
        }
    }

    #[test]
    fn fit_width_clamps_zoom_scale_consistently() {
        let ctx = egui::Context::default();
        let mut state = ready_state(&ctx, 2);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(2400.0, 900.0));
        let mut texts = Vec::new();
        for _ in 0..2 {
            texts.clear();
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let out = ctx.run_ui(raw, |ui| {
                state.begin_frame();
                let _ = draw_report_canvas(
                    ui,
                    ReportCanvasContext {
                        state: &mut state,
                        fallback_title: "Test Report",
                        export_unavailable_reason: None,
                        can_run: true,
                        run_unavailable_reason: None,
                        screen_has_filled: false,
                        has_panels: false,
                        mode: Mode::Light,
                    },
                );
            });
            for clipped in &out.shapes {
                if let egui::Shape::Text(text) = &clipped.shape {
                    texts.push(text.galley.text().to_owned());
                }
            }
        }
        assert!((state.last_fit_scale - MAX_ZOOM).abs() < f32::EPSILON);
        assert!(
            texts.iter().any(|t| t == "250%"),
            "zoom label should match clamped MAX_ZOOM (250%): {texts:?}"
        );
    }

    /// The needs-run panel's *Run Protocol* is the solid button with its key at rest only while
    /// the screen has no filled move and the button can act. When the screen already has a filled
    /// move (whether Run in the band or an earlier move such as Save) or the button cannot act, it
    /// drops to default weight without a resting keycap, and when available its hover still names
    /// the key.
    #[test]
    fn the_needs_run_panels_run_steps_down_while_the_bands_run_is_filled() {
        let key = run_key_label().expect("run-protocol has a primary key");
        let inspect =
            |screen_has_filled: bool, can_run: bool, reason: Option<&str>, hover_run: bool| {
                let ctx = egui::Context::default();
                if hover_run {
                    for theme in [egui::Theme::Light, egui::Theme::Dark] {
                        ctx.style_mut_of(theme, |style| style.interaction.tooltip_delay = 0.0);
                    }
                }
                let mut state = ReportViewState {
                    landed: Some(LandedReportState::NeedsRun {
                        heading: "Protocol has not run yet".to_string(),
                        detail: "Run the Protocol to preview its report.".to_string(),
                        report_file: None,
                    }),
                    ..Default::default()
                };
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
                let mut shapes = Vec::new();
                let mut run = egui::Rect::NOTHING;
                for pass in 0..if hover_run { 6 } else { 2 } {
                    let events = if hover_run && pass > 0 {
                        vec![egui::Event::PointerMoved(run.center())]
                    } else {
                        Vec::new()
                    };
                    let out = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            state.begin_frame();
                            let _ = draw_report_canvas(
                                ui,
                                ReportCanvasContext {
                                    state: &mut state,
                                    fallback_title: "Test Report",
                                    export_unavailable_reason: None,
                                    can_run,
                                    run_unavailable_reason: reason.map(str::to_owned),
                                    screen_has_filled,
                                    has_panels: false,
                                    mode: Mode::Light,
                                },
                            );
                        },
                    );
                    run = state
                        .controls()
                        .iter()
                        .find(|c| c.name == "Run Protocol")
                        .expect("Run Protocol control")
                        .rect;
                    shapes = out.shapes;
                }
                // The button takes its tones from the context's own theme, which this bare
                // context leaves unset, so the accent's solid is looked for in either mode.
                let solid = [false, true].map(|dark| {
                    chrome::colour(
                        semantic(dark)
                            .role(meridian_design::Role::Accent)
                            .background
                            .base,
                    )
                });
                let is_solid = shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Rect(rect)
                    if solid.contains(&rect.fill) && rect.rect.contains(run.center()))
                });
                let mut in_button = Vec::new();
                let mut all_texts = Vec::new();
                for clipped in &shapes {
                    if let egui::Shape::Text(text) = &clipped.shape {
                        let s = text.galley.text().to_owned();
                        let bounds = text.galley.rect.translate(text.pos.to_vec2());
                        if run.expand(1.0).contains_rect(bounds) {
                            in_button.push(s.clone());
                        }
                        all_texts.push(s);
                    }
                }
                (is_solid, in_button, all_texts)
            };

        // No filled move on screen and available -> solid Primary with resting keycap.
        let (solid, in_btn, _) = inspect(false, true, None, false);
        assert!(
            solid,
            "with no filled move on screen, the panel's Run Protocol is not the solid button"
        );
        assert!(
            in_btn.contains(&key),
            "Primary available Run Protocol must show resting keycap {key:?}: {in_btn:?}"
        );

        // Screen already has a filled move -> quiet Default, no resting keycap, key on hover.
        let (solid, in_btn, _) = inspect(true, true, None, false);
        assert!(
            !solid,
            "the panel's Run Protocol is solid while the screen already has a filled move"
        );
        assert!(
            !in_btn.contains(&key),
            "Default Run Protocol must not draw keycap {key:?} at rest: {in_btn:?}"
        );
        let (_, _, hover_texts) = inspect(true, true, None, true);
        assert!(
            hover_texts.contains(&key),
            "hovering Default Run Protocol must name key {key:?}: {hover_texts:?}"
        );

        // Unavailable -> quiet Default and no resting keycap even with no filled move on screen.
        let (solid, in_btn, _) = inspect(false, false, Some("Restricted."), false);
        assert!(
            !solid,
            "unavailable Run Protocol must not draw solid Primary"
        );
        assert!(
            !in_btn.contains(&key),
            "unavailable Run Protocol must not draw keycap {key:?} at rest: {in_btn:?}"
        );
    }

    #[test]
    fn unavailable_reveal_and_run_buttons_show_reason_popovers_on_hover() {
        let ctx = egui::Context::default();
        let mut state = ReportViewState {
            landed: Some(LandedReportState::NeedsRun {
                heading: "Protocol has not run yet".to_string(),
                detail: "Run the Protocol to preview its report.".to_string(),
                report_file: None,
            }),
            ..Default::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
        let run_reason = "Restricted Protocols cannot run.";

        // First pass lays out controls so we can read exact button rects.
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                state.begin_frame();
                let _ = draw_report_canvas(
                    ui,
                    ReportCanvasContext {
                        state: &mut state,
                        fallback_title: "Test Report",
                        export_unavailable_reason: Some("Run first.".to_string()),
                        can_run: false,
                        run_unavailable_reason: Some(run_reason.to_string()),
                        screen_has_filled: false,
                        has_panels: false,
                        mode: Mode::Light,
                    },
                );
            },
        );

        let reveal_rect = state
            .controls()
            .iter()
            .find(|c| c.name == "Reveal file")
            .expect("Reveal file control")
            .rect;
        let run_rect = state
            .controls()
            .iter()
            .find(|c| c.name == "Run Protocol")
            .expect("Run Protocol control")
            .rect;

        for (target_rect, expected_reason) in [
            (reveal_rect, "No report Markdown file found on disk."),
            (run_rect, run_reason),
        ] {
            let mut texts = Vec::new();
            for _ in 0..2 {
                texts.clear();
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(target_rect.center())],
                    ..Default::default()
                };
                let out = ctx.run_ui(raw, |ui| {
                    state.begin_frame();
                    let _ = draw_report_canvas(
                        ui,
                        ReportCanvasContext {
                            state: &mut state,
                            fallback_title: "Test Report",
                            export_unavailable_reason: Some("Run first.".to_string()),
                            can_run: false,
                            run_unavailable_reason: Some(run_reason.to_string()),
                            screen_has_filled: false,
                            has_panels: false,
                            mode: Mode::Light,
                        },
                    );
                });
                for clipped in &out.shapes {
                    if let egui::Shape::Text(text) = &clipped.shape {
                        texts.push(text.galley.text().to_owned());
                    }
                }
            }
            assert!(
                texts.iter().any(|t| t.contains(expected_reason)),
                "expected popover with {expected_reason:?}, got {texts:?}"
            );
        }
    }
}

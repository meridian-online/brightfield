//! Opening files and Protocols in the window: a data file, a folder, a
//! workbook or a database handed over by the picker, a drop or the open
//! queue, the Protocol made of them or the one they already have, a saved
//! Protocol's open on the window's thread or on a worker, and the banners a
//! failed or partial open leaves.

use std::path::PathBuf;

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::protocol::NodeView;

use super::{
    consume_token, display_name, door_row_dir, now_secs, remembered_id, Boot, CanvasHolds,
    GrantThen, Leaving, MeridianApp, Overlay, ProtocolsFolderThen, WhichProtocolSheet,
    FINDER_MOVE_NOT_FOLLOWED_TITLE, NOT_FOLLOWED_BANNER, RELOAD_DATA, REST_NOT_OPENED_BANNER,
};

/// Why [`MeridianApp::adopt_one_source_boot`] is loading a single-table own-files Protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OneSourceOpenKind {
    /// First-time open of a data file: records both `file_opened` and `chart_made`.
    New,
    /// Reopening an existing own-files Protocol or updating sources: records `file_opened` without `chart_made`.
    Reopen,
    /// Reloading the already-open file in place: records neither `file_opened` nor `chart_made`.
    Reload,
}

/// Whether an open of a saved Protocol was asked for by the explorer (and how)
/// or triggered internally (launch restore, rename/relocate, move-all, refusal grant).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProtocolOpenTelemetry {
    User(crate::telemetry::events::OpenHow),
    Internal,
}

/// What the caller of a saved Protocol's open does once the open has finished, carried with an
/// open that runs on a worker so it is done when the open lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AfterOpen {
    /// Nothing more.
    Nothing,
    /// Say which files handed over with the Protocol were not opened
    /// ([`MeridianApp::say_rest_of_open`]).
    SayRest,
    /// The launch's restore: an open that leaves the window on the door is forgotten, so the
    /// next launch does not try it again.
    Launch,
}

/// The banner that says a saved Protocol is opening, and, with the same id, that it could not be
/// opened.
const OPEN_PROTOCOL_BANNER: &str = "open-protocol";

/// Stack size for worker threads that open or preview Protocols, reload panels, parse SQL,
/// execute DuckDB queries, compose dashboards, check secrets, or render reports (8 MiB, matching
/// the macOS main thread's default instead of Rust's 2 MiB worker default).
pub(crate) use brightfield_engine::WORKER_STACK_BYTES;

/// Spawn a named background worker with [`WORKER_STACK_BYTES`] (8 MiB), matching
/// `std::thread::spawn`'s contract for callers that do not fall back to the UI thread.
pub(crate) fn spawn_worker<F, T>(name: &str, f: F) -> std::thread::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(WORKER_STACK_BYTES)
        .spawn(f)
        .expect("failed to spawn worker thread")
}

/// A saved Protocol's open under way on a worker: reading its data file, typing its columns and
/// running its chart's marks, or running a Protocol of the analyst's own files through arc, none
/// of which the window waits for.
pub(super) struct OpeningProtocol {
    /// The path the open was asked for.
    path: String,
    telemetry: ProtocolOpenTelemetry,
    then: AfterOpen,
    /// Where what the worker read, or the reason it could not, arrives.
    answer: std::sync::mpsc::Receiver<OpenRead>,
    /// What arrived while a test held the landing ([`MeridianApp::hold_worker_opens`]).
    arrived: Option<OpenRead>,
    /// What is being added, when this is sources added to the open Protocol.
    adding: Option<String>,
    /// The folder of the Protocol they are added to, as it was named when they were asked for.
    adds_to: Option<PathBuf>,
    /// The folder of that Protocol once the sources are written, which the first of them may have
    /// renamed: set by the add's worker, which goes on to read the canvas.
    now_in: std::sync::Arc<std::sync::OnceLock<PathBuf>>,
}

impl OpeningProtocol {
    /// Take what the worker sent, if it has sent it or ended without sending.
    fn take_answer(&mut self) {
        if self.arrived.is_none() {
            self.arrived = match self.answer.try_recv() {
                Ok(opened) => Some(opened),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(OpenRead::Saved(Err(
                    "the open stopped before it finished".to_string(),
                ))),
            };
        }
    }
}

/// A worker's open that finished over unsaved work made while it read, waiting on the close
/// question's answer ([`Leaving::Landed`]). It carries what the worker read, so agreeing takes
/// it as the open would have been taken: an internal open stays internal, a Protocol just made
/// lands as a first open, and nothing is read again.
pub(super) struct LandedOpen {
    /// The path the open was asked for.
    pub(super) path: String,
    pub(super) telemetry: ProtocolOpenTelemetry,
    pub(super) then: AfterOpen,
    pub(super) opened: OpenRead,
}

/// The document of an own-files Protocol of one source, read and ready for the window to take
/// ([`Boot::of_one_source`]).
pub(super) struct OneSourceRead {
    pub(super) boot: Boot,
    pub(super) protocol: crate::own_files::OwnProtocol,
    /// The source file the Protocol reads, reported as the file opened.
    pub(super) source_path: PathBuf,
    /// A step file the system refused while the Protocol ran, which the open passes over and
    /// names ([`crate::own_files::Reopened`]).
    pub(super) refused: Option<PathBuf>,
}

/// A new Protocol made of what one gesture handed over, read and ready for the window to take
/// ([`Boot::make_protocol_of`]).
pub(super) enum MadeRead {
    /// One table, and the line naming what the open passed over, if it passed over anything.
    OneTable(Box<OneSourceRead>, Option<String>),
    /// Several tables, for the model pane.
    Model(crate::own_files::OwnProtocol),
}

/// What a worker's open of a Protocol read, by the kind of Protocol it is: the part of the open
/// that needs no window, done before the window takes it.
pub(super) enum OpenRead {
    /// A saved Protocol read back as its document ([`Boot::open`]).
    Saved(Result<Box<Boot>, String>),
    /// A Protocol of the analyst's own files of one source in the folder named, run through arc, its table's grid
    /// copy opened and its saved chart drawn over it.
    OneSource(PathBuf, Result<Box<OneSourceRead>, String>),
    /// A Protocol of the analyst's own files of several tables in the folder named, run through arc for the model its
    /// folder holds, and the runner it ran with, which the model pane keeps.
    Model(
        PathBuf,
        Result<crate::own_files::Reopened, String>,
        crate::run::Runner,
    ),
    /// A new Protocol made in the Protocols folder of the paths named, and the runner it ran
    /// with.
    Made(Vec<PathBuf>, Result<MadeRead, String>, crate::run::Runner),
    /// Sources added to the open Protocol.
    Added(Box<super::sources::AddedRead>),
}

impl OpenRead {
    /// Whether the read produced something to open.
    fn is_ok(&self) -> bool {
        match self {
            Self::Made(_, read, _) => read.is_ok(),
            Self::Saved(read) => read.is_ok(),
            Self::OneSource(_, read) => read.is_ok(),
            Self::Model(_, read, _) => read.is_ok(),
            // An add changes the Protocol the window holds, so it lands whatever came of it
            // ([`MeridianApp::land_added`]).
            Self::Added(_) => false,
        }
    }
}

/// The Protocol archive an open request hands over, when the Protocol it opens is one: the path
/// itself, or, of several paths, the first that is a Protocol or an archive of one, when that one
/// is an archive. With it, how many other paths were handed over, which are not opened.
fn archive_handed_over(
    request: &crate::open_queue::OpenRequest,
) -> Option<(std::path::PathBuf, usize)> {
    use crate::open_queue::{route, OpenRequest, Route};
    match request {
        OpenRequest::Path(path) => match route(path) {
            Route::Archive(archive) => Some((archive, 0)),
            _ => None,
        },
        OpenRequest::Paths(paths) => match paths
            .iter()
            .map(|p| route(p))
            .find(|r| !matches!(r, Route::New(_)))
        {
            Some(Route::Archive(archive)) => Some((archive, paths.len() - 1)),
            _ => None,
        },
        _ => None,
    }
}

/// An open held one frame while the "Fetching an extension" banner draws.
pub(super) enum PendingOpen {
    Paths {
        paths: Vec<PathBuf>,
        how: crate::telemetry::events::OpenHow,
    },
    Selected {
        paths: Vec<PathBuf>,
        joins: Vec<crate::own_files::AcceptedJoin>,
        name_as: Option<PathBuf>,
        how: crate::telemetry::events::OpenHow,
    },
}

impl PendingOpen {
    pub(super) fn first_path(&self) -> Option<&PathBuf> {
        match self {
            Self::Paths { paths, .. } | Self::Selected { paths, .. } => paths.first(),
        }
    }
}

/// The files and folders `request` names, none for a link.
pub(super) fn request_paths(request: &crate::open_queue::OpenRequest) -> Vec<PathBuf> {
    use crate::open_queue::OpenRequest;
    match request {
        OpenRequest::Path(path) | OpenRequest::AddSource(path) => vec![path.clone()],
        OpenRequest::Paths(paths)
        | OpenRequest::AddSources(paths)
        | OpenRequest::AddJoined(paths, _)
        | OpenRequest::AddFromFolder { paths, .. }
        | OpenRequest::MakeFromSources { paths, .. } => paths.clone(),
        // A pasted table's file is not written yet, and goes in the Protocol's own folder.
        OpenRequest::Link(_) | OpenRequest::AddPasted(..) => Vec::new(),
    }
}

impl MeridianApp {
    /// Run a saved Protocol's open on a worker when a frame asks for it: from the door, the open
    /// queue or the launch's restore. The window goes on drawing what it held under a banner that
    /// names the Protocol, and takes the document on the frame after it lands
    /// (`poll_opening`). [`Self::open_protocol_path`] still opens before it returns.
    ///
    /// `main` turns it on. It is off by default so a suite that asks for an open in one frame
    /// reads the document in the next without waiting on a thread.
    #[must_use]
    pub fn opening_protocols_on_a_worker(mut self) -> Self {
        self.opens_on_a_worker = true;
        self
    }

    /// [`Self::opening_protocols_on_a_worker`] for a window already built, or `false` to open on
    /// the window's thread again.
    pub fn set_opening_protocols_on_a_worker(&mut self, on: bool) {
        self.opens_on_a_worker = on;
    }

    /// The path of the saved Protocol opening on a worker, while one is.
    #[must_use]
    pub fn opening_protocol(&self) -> Option<&str> {
        self.opening.as_ref().map(|opening| opening.path.as_str())
    }

    /// Whether an asynchronous open queued at startup is still in flight (`open_queue` non-empty,
    /// `pending_open` waiting for a frame, a protocol worker `opening` still running, or an open
    /// held behind a grant / Protocols-folder / Which Protocol sheet).
    #[must_use]
    pub fn has_pending_startup_open(&self) -> bool {
        !self.open_queue.is_empty()
            || self.pending_open.is_some()
            || self.opening.is_some()
            || self.grant_ask.is_some()
            || self.protocols_folder_ask.is_some()
            || !self.held_for_question.is_empty()
            || matches!(self.overlay, Some(Overlay::WhichProtocol(_)))
    }

    /// Open the data file at `chosen` into the chart document: the file as a
    /// live DuckDB view, the dashboard generated over it, and the Data pane
    /// beside the chart reading the file's own rows back.
    ///
    /// **Public, and taking a string rather than a dialog result.** The dialog
    /// is one line in [`crate::data_file`] and a headless test may not open
    /// one; every decision worth gating — what is refused, what is drawn, what
    /// a failure says — is on this side of that line, so this is the entry
    /// point a test drives.
    ///
    /// **Not a way in for new data.** It opens the file as it is, with no
    /// Protocol made of it: the door's Open… goes through the open queue
    /// ([`Self::open_queue`]) instead, which makes one. What still comes
    /// here is a file the window already holds, reread
    /// ([`Self::reload_data_file`]).
    ///
    /// A failure raises a banner and changes nothing else. That is the whole of
    /// the contract: the window stays up with whatever was on it, and the
    /// banner carries the path and the engine's own words — a file that will
    /// not read must never present as an empty window. The banner id is fixed
    /// rather than composite over the path, so a second attempt replaces the
    /// first attempt's message instead of stacking a history of what did not
    /// open.
    ///
    /// The layout records no part of it, deliberately: `SavedLayout::opened`
    /// holds a **start id**, and an id cannot name a file that has since been
    /// deleted or moved. Reopening files across launches is a recent-files
    /// list, which is its own piece of work.
    pub fn open_data_file(&mut self, ctx: &egui::Context, chosen: &str) {
        self.open_data_file_inner(ctx, chosen, false);
    }

    fn open_data_file_inner(&mut self, ctx: &egui::Context, chosen: &str, preserve_chrome: bool) {
        match crate::data_file::open_in_mode(chosen, self.mode) {
            Ok(opened) => self.adopt_opened_file_inner(ctx, opened, preserve_chrome),
            Err(e) => self.say_open_failed(ctx, chosen, e),
        }
    }

    /// Raise the one banner a failed open leaves.
    pub(super) fn say_open_failed(&mut self, ctx: &egui::Context, chosen: &str, reason: String) {
        let kind = crate::telemetry::events::FileOpenFailureKind::classify_message(&reason);
        self.say_open_failed_titled(ctx, chosen, reason, "Could not open that data file", kind);
    }

    /// [`Self::say_open_failed`] for a Protocol of the analyst's own files, headed as a Protocol
    /// rather than a data file. A refusal in the reason is said in one sentence naming the path,
    /// in place of the engine's output. The failure is classed from the engine's own words, which
    /// that sentence does not carry.
    pub(super) fn say_protocol_open_failed(
        &mut self,
        ctx: &egui::Context,
        chosen: &str,
        reason: String,
    ) {
        let kind = crate::telemetry::events::FileOpenFailureKind::classify_message(&reason);
        let reason = match crate::refusal::refusal_in_engine_text(&reason) {
            Some(path) => crate::refusal::Refusal {
                path,
                during: crate::refusal::RefusedDuring::Open,
            }
            .sentence(),
            None => reason,
        };
        self.say_open_failed_titled(ctx, chosen, reason, "Could not open that Protocol", kind);
    }

    fn say_open_failed_titled(
        &mut self,
        ctx: &egui::Context,
        chosen: &str,
        reason: String,
        title: &str,
        failure_kind: crate::telemetry::events::FileOpenFailureKind,
    ) {
        self.telemetry_open_how = crate::telemetry::events::OpenHow::Finder;
        self.telemetry
            .record(crate::telemetry::events::UsageEvent::FileOpenFailed {
                format: crate::telemetry::events::FileFormat::from_path(std::path::Path::new(
                    chosen,
                )),
                failure_kind,
            });
        eprintln!("could not open {chosen}: {reason}");
        self.notifications.raise(
            Notification::new(
                NotificationId::new("open-data-file"),
                Severity::Error,
                title,
            )
            .body(reason),
        );
        ctx.request_repaint();
    }

    /// Take a flat file that opened into the window and say so.
    fn adopt_opened_file_inner(
        &mut self,
        ctx: &egui::Context,
        opened: crate::data_file::OpenedFile,
        preserve_chrome: bool,
    ) {
        let prev_staged = self.staged_protocol_dir();
        self.adopt_opened_boot_inner(
            ctx,
            Boot::of_opened_file(opened),
            preserve_chrome,
            None,
            None,
        );
        self.discard_replaced_staged(prev_staged);
        self.note_first_file_opened();
    }

    /// Take the one table of the own-files Protocol `protocol` into the window again, `opened`
    /// being its grid copy opened: a reload in place, keeping the reader's canvas view, spine
    /// width, and rail collapse state.
    pub(super) fn adopt_one_source_reloading(
        &mut self,
        ctx: &egui::Context,
        opened: crate::data_file::OpenedFile,
        protocol: crate::own_files::OwnProtocol,
    ) {
        let dir = protocol.dir.to_string_lossy().into_owned();
        match Boot::of_one_source(opened, protocol, None, self.mode) {
            Ok(read) => {
                self.adopt_one_source_boot_inner(ctx, *read, OneSourceOpenKind::Reload, true);
            }
            Err(e) => self.say_protocol_open_failed(ctx, &dir, e),
        }
    }

    /// Take the one table of an own-files Protocol into the window: the chart its `panels/` holds
    /// when Save wrote one, else the dashboard generated over it, with the Protocol held behind
    /// the grid.
    pub(super) fn adopt_one_source_boot(
        &mut self,
        ctx: &egui::Context,
        read: OneSourceRead,
        kind: OneSourceOpenKind,
    ) {
        self.adopt_one_source_boot_inner(ctx, read, kind, false);
    }

    fn adopt_one_source_boot_inner(
        &mut self,
        ctx: &egui::Context,
        read: OneSourceRead,
        kind: OneSourceOpenKind,
        preserve_chrome: bool,
    ) {
        let prev_staged = self.staged_protocol_dir();
        let OneSourceRead {
            boot,
            protocol,
            source_path,
            refused,
        } = read;
        let dir = protocol.dir.clone();
        // A fresh raw-file open confirms the source filename the explorer opened (e.g.
        // `airports.csv`), never the internal `.grid/<table>.parquet` copy behind `boot`.
        // Reopens and reloads confirm the Protocol folder once `own_protocol` is attached.
        let opened_name = match kind {
            OneSourceOpenKind::New => Some(display_name(&source_path)),
            OneSourceOpenKind::Reopen | OneSourceOpenKind::Reload => None,
        };
        self.adopt_opened_boot_inner(ctx, boot, preserve_chrome, Some(protocol), opened_name);
        self.remember_own_protocol(&dir, true);
        self.discard_replaced_staged(prev_staged);
        match kind {
            OneSourceOpenKind::New => {
                self.casual_file_drop =
                    self.opening_surface == super::OpeningSurface::RawSingleFile;
                self.record_telemetry_file_opened(&source_path);
                self.record_telemetry_chart_made_current();
                self.note_first_file_opened();
            }
            OneSourceOpenKind::Reopen => {
                self.casual_file_drop = false;
                self.record_telemetry_file_opened(&source_path);
                self.front_the_last_recorded_step();
                self.note_first_file_opened();
            }
            OneSourceOpenKind::Reload => {}
        }
        if let Some(path) = refused {
            self.note_refused_step_file(path);
        }
    }

    /// Adopt an already-built own-files Protocol into the window without running `arc` again: one
    /// table opens on its dashboard and grid (reusing `.grid/<table>.parquet` and any
    /// `countries.backdrop.parquet` already written beside it), and several tables open on the
    /// model pane with its written model (and no background discovery pass).
    ///
    /// # Errors
    ///
    /// The reason when a single-table Protocol's grid copy or chart fails to open, or when a
    /// multi-table Protocol has no runner configured.
    pub fn adopt_own_protocol(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
    ) -> Result<(), String> {
        match protocol.sources.tables.as_slice() {
            [] => Err(format!("{}: holds no tables", protocol.dir.display())),
            [table] => {
                let rows = crate::own_files::grid_copy_path(&protocol, &table.name);
                let opened = if rows.is_file() {
                    let backdrop = protocol
                        .dir
                        .join(crate::model_inspector::GRID_DIR)
                        .join("countries.backdrop.parquet");
                    let options = crate::data_file::OpenOptions {
                        countries: if backdrop.is_file() {
                            crate::data_file::CountriesBackdrop::File(backdrop)
                        } else {
                            crate::data_file::CountriesBackdrop::Bundled
                        },
                        mode: self.mode,
                        ..crate::data_file::OpenOptions::default()
                    };
                    let (mut opened, _) =
                        crate::data_file::open_traced(&rows.to_string_lossy(), &options)?;
                    opened.protocol.dir.clone_from(&protocol.dir);
                    opened
                } else {
                    crate::data_file::open_one_table_in_mode(&protocol, self.mode)?
                };
                let read = Boot::of_one_source(opened, protocol, None, self.mode)?;
                self.adopt_one_source_boot(ctx, *read, OneSourceOpenKind::New);
                Ok(())
            }
            _ => {
                let runner = self.runner.clone().ok_or_else(|| {
                    "Brightfield cannot run Protocols in this window.".to_string()
                })?;
                self.open_model_pane_with(ctx, protocol, runner, false, true);
                Ok(())
            }
        }
    }

    /// **Put the table of the last step recorded over the Protocol's table in the grid**,
    /// selected on the spine. A Protocol opened again shows the dashboard over its loaded table
    /// otherwise, which reads none of the steps recorded since, so a column renamed or a row
    /// filtered in the last session looks lost. With no such step the canvas stays as the open
    /// left it.
    ///
    /// A step counts when it reads the loaded table or a step that counts. One that reads no
    /// table of the Protocol's, as the step that brings the bundled countries for a map does
    /// not, is not work on the table and is not put in front.
    fn front_the_last_recorded_step(&mut self) {
        let model = &mut self.protocol.doc.model;
        let Some(generated) = model.generated() else {
            return;
        };
        let mut from_the_table = vec![generated.root_table.to_lowercase()];
        let mut last: Option<(String, String)> = None;
        for step in &generated.steps {
            if matches!(
                step.effect,
                crate::generated::StepEffect::Check { .. }
                    | crate::generated::StepEffect::Operator { .. }
                    | crate::generated::StepEffect::Command
            ) {
                continue;
            }
            if step
                .reads
                .iter()
                .any(|read| from_the_table.contains(&read.to_lowercase()))
            {
                if let Some(produced) = crate::generated::step_produced_table(step) {
                    from_the_table.push(produced.to_lowercase());
                    last = Some((step.name.clone(), produced));
                }
            }
        }
        let Some((step_name, produced)) = last else {
            return;
        };
        let target = if model.node_of_step_table(&produced).is_some() {
            &produced
        } else {
            &step_name
        };
        model.select_step_table(target);
        if let Some(node) = model.node_of_step_table(target).cloned() {
            self.canvas_holds = CanvasHolds::View {
                node,
                view: NodeView::Grid,
            };
        }
    }

    /// Open the own-files Protocol of one source in `dir` again, where it is: its Protocol run,
    /// which rereads the source file where it changed, and its table's grid copy written afresh
    /// and opened.
    fn reopen_one_source(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        runner: &crate::run::Runner,
        telemetry: ProtocolOpenTelemetry,
        step_parquets: &[(String, std::path::PathBuf)],
    ) {
        let read =
            Boot::reopen_one_source_with_step_parquets(dir, runner, self.mode, step_parquets);
        self.land_one_source(ctx, dir, read, telemetry);
    }

    /// Take the own-files Protocol of one source in `dir` that [`Boot::reopen_one_source`] read,
    /// on whichever thread, or say why it did not open.
    fn land_one_source(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        read: Result<Box<OneSourceRead>, String>,
        telemetry: ProtocolOpenTelemetry,
    ) {
        match read {
            Ok(read) => {
                let kind = match telemetry {
                    ProtocolOpenTelemetry::User(how) => {
                        self.telemetry_open_how = how;
                        OneSourceOpenKind::Reopen
                    }
                    ProtocolOpenTelemetry::Internal => OneSourceOpenKind::Reload,
                };
                self.adopt_one_source_boot(ctx, *read, kind);
            }
            Err(e) => self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e),
        }
    }

    /// Take `boot`, an opened data file's, into the window and say so.
    ///
    /// Attaches `own_protocol` after `adopt_boot` clears outgoing document state and before
    /// reading [`Self::title`] for the toast and OS window title, so a single-source Protocol
    /// does not report its internal `.grid/<table>.parquet` grid copy
    /// (`the_window_title_names_the_open_protocol`,
    /// `opening_a_csv_from_the_welcome_screen_toasts_the_csv_filename`). When `opened_name` is
    /// provided, the confirmation toast names it in place of [`Self::title`].
    fn adopt_opened_boot_inner(
        &mut self,
        ctx: &egui::Context,
        boot: Boot,
        preserve_chrome: bool,
        own_protocol: Option<crate::own_files::OwnProtocol>,
        opened_name: Option<String>,
    ) {
        if preserve_chrome {
            self.adopt_boot_reloading(boot);
        } else {
            self.adopt_boot(boot);
        }
        self.own_protocol = own_protocol;
        self.notifications
            .dismiss(NotificationId::new("open-data-file"));
        if !self.suppress_open_toast {
            let label = opened_name.unwrap_or_else(|| self.title());
            self.toasts
                .push(Toast::new(Severity::Success, format!("Opened {label}")));
        }
        self.retitle(ctx);
        ctx.request_repaint();
    }

    /// Open what the front door's picker chose: a file, a folder, a workbook or a database.
    ///
    /// When the open will need a DuckDB extension that is not installed, the canvas says which one
    /// is being fetched and the open itself waits for the next frame, so the notice is on screen
    /// while the thread is held.
    pub fn open_path(&mut self, ctx: &egui::Context, chosen: &str) {
        let installed = self
            .installed_extensions
            .clone()
            .unwrap_or_else(crate::data_file::installed_extensions);
        self.open_path_knowing(ctx, chosen, &installed);
    }

    /// [`Self::open_path`] told which extensions are installed, so a test can name a set.
    pub fn open_path_knowing(&mut self, ctx: &egui::Context, chosen: &str, installed: &[String]) {
        self.open_paths_knowing(ctx, vec![chosen.into()], installed);
    }

    /// [`Self::open_path_knowing`] for what one gesture handed over, one path or several.
    fn open_paths_knowing(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<std::path::PathBuf>,
        installed: &[String],
    ) {
        self.open_paths_knowing_how(
            ctx,
            paths,
            installed,
            crate::telemetry::events::OpenHow::Finder,
        );
    }

    pub(super) fn open_paths_knowing_how(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<std::path::PathBuf>,
        installed: &[String],
        how: crate::telemetry::events::OpenHow,
    ) {
        if self.hold_open_for_grants(
            ctx,
            &paths,
            crate::ask_grant::why_open,
            GrantThen::Paths(paths.clone(), how),
        ) {
            return;
        }
        // Data with no Protocol of its own has one made of it in the Protocols folder once one is
        // granted, or staged inside the app container on the managed edition until first Save or
        // New Protocol. When a previously chosen Protocols folder is out of reach, ask to re-grant
        // it first. An archive among it asks as it begins to unpack.
        if paths.iter().all(|p| {
            matches!(
                crate::open_queue::route(p),
                crate::open_queue::Route::New(_)
            )
        }) && crate::protocols_dir::out_of_reach().is_some()
            && self.hold_for_protocols_folder(ctx, ProtocolsFolderThen::Paths(paths.clone(), how))
        {
            return;
        }
        let mut needed: Vec<&'static str> = Vec::new();
        for path in &paths {
            for ext in crate::data_file::extensions_likely_needed(path) {
                if !needed.contains(&ext) {
                    needed.push(ext);
                }
            }
        }
        if let Some(message) = crate::data_file::fetch_message(&needed, installed) {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("open-fetching-extension"),
                    Severity::Warning,
                    "Fetching an extension",
                )
                .body(message),
            );
            self.pending_open = Some(PendingOpen::Paths { paths, how });
            ctx.request_repaint();
            return;
        }
        self.telemetry_open_how = how;
        self.open_paths_now(ctx, &paths);
    }

    /// Open files explicitly selected in the sources browser as a new Protocol,
    /// fetching any DuckDB extension they need first.
    pub(super) fn open_selected_knowing_how(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<std::path::PathBuf>,
        joins: Vec<crate::own_files::AcceptedJoin>,
        name_as: Option<std::path::PathBuf>,
        installed: &[String],
        how: crate::telemetry::events::OpenHow,
    ) {
        let mut needed: Vec<&'static str> = Vec::new();
        for path in &paths {
            for ext in crate::data_file::extensions_likely_needed(path) {
                if !needed.contains(&ext) {
                    needed.push(ext);
                }
            }
        }
        if let Some(message) = crate::data_file::fetch_message(&needed, installed) {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("open-fetching-extension"),
                    Severity::Warning,
                    "Fetching an extension",
                )
                .body(message),
            );
            self.pending_open = Some(PendingOpen::Selected {
                paths,
                joins,
                name_as,
                how,
            });
            ctx.request_repaint();
            return;
        }
        self.telemetry_open_how = how;
        self.open_selected_now(ctx, paths, joins, name_as);
    }

    pub(super) fn open_selected_now(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<std::path::PathBuf>,
        joins: Vec<crate::own_files::AcceptedJoin>,
        name_as: Option<std::path::PathBuf>,
    ) {
        let Some(first) = paths.first() else {
            return;
        };
        self.notifications
            .dismiss(NotificationId::new(REST_NOT_OPENED_BANNER));
        self.notifications
            .dismiss(NotificationId::new("open-skipped"));
        self.notifications
            .dismiss(NotificationId::new("open-fetching-extension"));
        let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary) else {
            self.say_open_failed(
                ctx,
                &first.to_string_lossy(),
                "Brightfield cannot run Protocols in this window.".to_string(),
            );
            return;
        };
        let mode = self.mode;
        if self.opens_on_a_worker && !self.carries_unsaved_mark() {
            let banner_path = name_as
                .as_deref()
                .unwrap_or(first.as_path())
                .to_string_lossy()
                .into_owned();
            let how = self.telemetry_open_how;
            let read = Box::new(move |cancel: &crate::own_files::OpenCancel| {
                let read = Boot::make_protocol_of_selected_cancellable(
                    &paths,
                    &joins,
                    name_as.as_deref(),
                    &runner,
                    mode,
                    cancel,
                );
                OpenRead::Made(paths, read, runner)
            });
            self.begin_opening(
                ctx,
                &banner_path,
                read,
                true,
                ProtocolOpenTelemetry::User(how),
                AfterOpen::Nothing,
            );
            return;
        }
        self.drop_opening();
        let read =
            Boot::make_protocol_of_selected(&paths, &joins, name_as.as_deref(), &runner, mode);
        self.land_made(ctx, &paths, read, runner);
    }

    /// What one gesture handed over, opened without the wait for a frame. One path opens as
    /// [`Self::open_path_now`] says. Several make one Protocol of them all, named after the first,
    /// unless one is a Protocol already, or an archive of one: then the first such opens, and a
    /// banner says the rest were not opened, since a Protocol is not a source of another.
    pub(super) fn open_paths_now(&mut self, ctx: &egui::Context, paths: &[std::path::PathBuf]) {
        use crate::open_queue::Route;
        let [first, rest @ ..] = paths else {
            return;
        };
        if rest.is_empty() {
            // A file inside a Protocol's folder opens that Protocol, not the file, so the window
            // would show a different dataset from the one handed over; once the open lands, a
            // banner says which Protocol opened and why.
            if let (Route::Existing(dir), None) = (
                crate::open_queue::route(first),
                crate::open_queue::protocol_named(first),
            ) {
                self.notifications
                    .dismiss(NotificationId::new(REST_NOT_OPENED_BANNER));
                self.rest_not_opened.retain(|(d, ..)| *d != dir);
                self.rest_not_opened.push((
                    dir.clone(),
                    format!(
                        "{} sits in the folder of the Protocol {}, so that Protocol opened in its \
                         place",
                        display_name(first),
                        display_name(&dir)
                    ),
                    0,
                ));
            }
            self.open_path_now(ctx, &first.to_string_lossy());
            return;
        }
        self.notifications
            .dismiss(NotificationId::new(REST_NOT_OPENED_BANNER));
        self.notifications
            .dismiss(NotificationId::new("open-skipped"));
        if let Some((handed, route)) = paths
            .iter()
            .map(|p| (p, crate::open_queue::route(p)))
            .find(|(_, route)| !matches!(route, Route::New(_)))
        {
            let others = paths.len() - 1;
            // An archive unpacks on a worker, and says the rest were not opened once it lands; one
            // that is refused opens nothing, so its own banner stands and none says the Protocol
            // opened.
            if matches!(route, Route::Archive(_)) {
                self.begin_archive(ctx, handed, others);
                return;
            }
            // What opens, named as the route found it: a file inside a Protocol is that
            // Protocol's, not a Protocol itself.
            let (dir, what) = match &route {
                Route::Existing(dir)
                    if dir == handed
                        || (handed.is_dir()
                            && handed.join(arc::spec::MANIFEST_FILENAME).is_file()) =>
                {
                    (
                        dir,
                        format!(
                            "{} is a Protocol, so it opened on its own",
                            display_name(dir)
                        ),
                    )
                }
                Route::Existing(dir) => (
                    dir,
                    format!(
                        "{} belongs to the Protocol {}, which opened on its own",
                        display_name(handed),
                        display_name(dir)
                    ),
                ),
                // Taken above, and not found by the search.
                Route::Archive(_) | Route::New(_) => return,
            };
            // Said by the open once it has finished, which on a worker is a later frame
            // ([`Self::say_rest_of_open`]), so the banner does not say a Protocol opened while
            // it is still opening, or after the open was dropped for another document.
            self.rest_not_opened.retain(|(d, ..)| d != dir);
            self.rest_not_opened.push((dir.clone(), what, others));
            self.open_path_now(ctx, &handed.to_string_lossy());
            return;
        }
        self.notifications
            .dismiss(NotificationId::new("open-fetching-extension"));
        let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary) else {
            self.say_open_failed(
                ctx,
                &first.to_string_lossy(),
                "Brightfield cannot run Protocols in this window.".to_string(),
            );
            return;
        };
        self.make_protocol_of(ctx, paths.to_vec(), runner);
    }

    /// Make a new Protocol of `paths`, what one gesture handed over, and open it: on a worker when
    /// this window opens there and holds no unsaved work, since making it runs the Protocol
    /// through arc and profiles each table, which holds the window for seconds on a larger file.
    fn make_protocol_of(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        runner: crate::run::Runner,
    ) {
        let mode = self.mode;
        if self.opens_on_a_worker && !self.carries_unsaved_mark() {
            let Some(first) = paths.first() else {
                return;
            };
            let first = first.to_string_lossy().into_owned();
            let how = self.telemetry_open_how;
            let read = Box::new(move |cancel: &crate::own_files::OpenCancel| {
                let read = Boot::make_protocol_of_cancellable(&paths, &runner, mode, cancel);
                OpenRead::Made(paths, read, runner)
            });
            self.begin_opening(
                ctx,
                &first,
                read,
                true,
                ProtocolOpenTelemetry::User(how),
                AfterOpen::Nothing,
            );
            return;
        }
        // Made on this thread, as the last asked for: a worker's open still reading is dropped.
        self.drop_opening();
        let read = Boot::make_protocol_of(&paths, &runner, mode);
        self.land_made(ctx, &paths, read, runner);
    }

    /// Take the Protocol [`Boot::make_protocol_of`] made of `paths`, on whichever thread, into
    /// the window: one table on its grid and dashboard, several into the model pane. Or say why
    /// it was not made.
    fn land_made(
        &mut self,
        ctx: &egui::Context,
        paths: &[PathBuf],
        read: Result<MadeRead, String>,
        runner: crate::run::Runner,
    ) {
        let [first, rest @ ..] = paths else {
            return;
        };
        match read {
            Ok(MadeRead::OneTable(read, skipped)) => {
                self.adopt_one_source_boot(ctx, *read, OneSourceOpenKind::New);
                // The model pane names what an open passed over; one table has no pane, so a
                // banner says it instead, or a file handed over with the table would go
                // unmentioned.
                if let Some(line) = skipped.filter(|_| !rest.is_empty()) {
                    self.notifications.raise(
                        Notification::new(
                            NotificationId::new("open-skipped"),
                            Severity::Warning,
                            "Some files were not opened",
                        )
                        .body(line),
                    );
                }
            }
            Ok(MadeRead::Model(protocol)) => {
                self.open_model_pane(ctx, protocol, runner, true);
            }
            // A database that needs a file beside it, such as its write-ahead log, asks for its
            // folder in the managed edition, and opens once that is granted.
            Err(e) => match crate::ask_grant::database_needs_folder(first, &e)
                .filter(|_| rest.is_empty())
            {
                Some(folder) => {
                    let how = self.telemetry_open_how;
                    self.hold_for_grants(
                        ctx,
                        vec![folder],
                        crate::ask_grant::why_open,
                        GrantThen::Paths(vec![first.clone()], how),
                    );
                }
                None => self.say_open_failed(ctx, &first.to_string_lossy(), e),
            },
        }
    }

    /// Open the known Protocol in `dir`, asking first over a draft as any open does, unless it is
    /// the Protocol this window holds: that one is already in front, and reopening it would ask
    /// about its own draft for nothing.
    pub(super) fn open_known(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        how: crate::telemetry::events::OpenHow,
    ) {
        let same = |a: &std::path::Path, b: &std::path::Path| match (
            std::fs::canonicalize(a),
            std::fs::canonicalize(b),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => a == b,
        };
        if self
            .open_protocol_dir()
            .is_some_and(|open| !self.front_door_is_live() && same(&open, &dir))
        {
            ctx.request_repaint();
            return;
        }
        self.leave_open(ctx, crate::open_queue::OpenRequest::Path(dir), how);
    }

    /// Whether `path` is a lone data file a new Protocol would be made of: a file, not a folder,
    /// in no Protocol directory and not an archive of one.
    fn lone_data_file(&self, path: &std::path::Path) -> bool {
        path.is_file()
            && matches!(
                crate::open_queue::route(path),
                crate::open_queue::Route::New(_)
            )
    }

    /// The Protocol folders the window's Recents name, for the look for the Protocols a file
    /// already has.
    fn recent_protocol_dirs(&self) -> Vec<PathBuf> {
        self.layout
            .live()
            .recents
            .iter()
            .filter_map(|r| door_row_dir(&r.id))
            .collect()
    }

    /// Carry out `request`, asking the close question first when it would replace what the
    /// window shows over a draft ([`Self::leave`]): another Protocol, or the canvas a source is
    /// added under. A link is carried out at once.
    pub(super) fn take_or_ask(
        &mut self,
        ctx: &egui::Context,
        request: crate::open_queue::OpenRequest,
    ) {
        self.take_or_ask_how(ctx, request, crate::telemetry::events::OpenHow::Finder);
    }

    pub(super) fn take_or_ask_how(
        &mut self,
        ctx: &egui::Context,
        request: crate::open_queue::OpenRequest,
        how: crate::telemetry::events::OpenHow,
    ) {
        use crate::open_queue::OpenRequest;
        // A close question that is up is not replaced: the way out it was asked for stands, and
        // the open is held and taken once the question is answered
        // (`an_open_during_the_move_question_waits_for_the_move`). A link starts its download at
        // once; the Protocol it brings opens as any open does, asking first over a draft.
        if matches!(self.overlay, Some(Overlay::CloseQuestion(_)))
            && !matches!(request, OpenRequest::Link(_))
        {
            self.held_for_question.push((request, Some(how)));
            return;
        }
        // In the managed edition, an open whose folders are not all granted asks for them before
        // anything is left or read, and goes ahead once they are; adding a source asks for the
        // source's folder.
        // A source added is data wherever it sits, even beside another Protocol's manifest, so
        // its files are checked as they are; an open is checked as `admit` routes it.
        let paths = request_paths(&request);
        let held = match request {
            OpenRequest::AddSource(_)
            | OpenRequest::AddSources(_)
            | OpenRequest::AddJoined(..)
            | OpenRequest::AddFromFolder { .. } => {
                let needed = crate::grants::store().needs(&paths);
                self.hold_for_grants(
                    ctx,
                    needed,
                    crate::ask_grant::why_source,
                    GrantThen::Request(request.clone(), how),
                )
            }
            OpenRequest::MakeFromSources { .. } => {
                let needed = crate::grants::store().needs(&paths);
                self.hold_for_grants(
                    ctx,
                    needed,
                    crate::ask_grant::why_open,
                    GrantThen::Request(request.clone(), how),
                )
            }
            _ => self.hold_open_for_grants(
                ctx,
                &paths,
                crate::ask_grant::why_open,
                GrantThen::Request(request.clone(), how),
            ),
        };
        if held {
            return;
        }
        // A Protocol archive chosen on this Mac, held as any open is while the question is up,
        // otherwise starts unpacking at once, as a link's download does, and nothing is left
        // until it lands: the Protocol it brings then opens as any open does, asking first over
        // the draft the window holds by then, so an edit made while it unpacks is asked about
        // too. While a quit waits for runs, an archive goes to `leave`, which refuses the open,
        // so the archive is not unpacked.
        if !self.close_after_runs {
            if let Some((archive, others)) = archive_handed_over(&request) {
                self.begin_archive(ctx, &archive, others);
                return;
            }
        }
        match request {
            // A dropped or opened folder with two or more top-level data files
            // (not counting .json files) opens the Add sources sheet first so
            // only the ticked files load. A folder with one such file skips the
            // list. Both editions list the folder itself rather than its parent.
            OpenRequest::Path(path)
                if !self.close_after_runs
                    && path.is_dir()
                    && matches!(
                        crate::open_queue::route(&path),
                        crate::open_queue::Route::New(_)
                    )
                    && crate::sources_browser::folder_opens_sources_list(
                        &path,
                        &crate::sources_browser::Disk,
                    ) =>
            {
                let folder = path.clone();
                self.show_folder_sources_browser(
                    ctx,
                    &path,
                    super::BrowserTarget::NewProtocol { folder, how },
                );
            }
            OpenRequest::AddSource(path)
                if !self.close_after_runs
                    && path.is_dir()
                    && crate::sources_browser::folder_opens_sources_list(
                        &path,
                        &crate::sources_browser::Disk,
                    ) =>
            {
                let folder = path.clone();
                if self.front_door_is_live() {
                    self.show_folder_sources_browser(
                        ctx,
                        &path,
                        super::BrowserTarget::NewProtocol { folder, how },
                    );
                } else if self.protocol_taking_sources().is_some() {
                    self.show_folder_sources_browser(
                        ctx,
                        &path,
                        super::BrowserTarget::AddToProtocol {
                            folder: Some(folder),
                            how,
                        },
                    );
                } else {
                    self.say_sources_refused(ctx);
                }
            }
            // A lone data file reopens the Protocol it already has, or asks which of several,
            // before anything is left: a Protocol is made of it only when none reads it.
            OpenRequest::Path(path) if self.lone_data_file(&path) => {
                // While a quit waits for runs, an open is refused as `leave` refuses it, sheet or
                // no sheet.
                if self.close_after_runs {
                    self.leave_open(ctx, OpenRequest::Path(path), how);
                    return;
                }
                let recents = self.recent_protocol_dirs();
                match crate::file_protocols::decide(&path, &recents) {
                    crate::file_protocols::FileOpen::New => {
                        self.leave_to_make_a_protocol(ctx, OpenRequest::Path(path), how);
                    }
                    crate::file_protocols::FileOpen::Reopen(dir) => self.open_known(ctx, dir, how),
                    crate::file_protocols::FileOpen::Ask(choices) => {
                        self.overlay = Some(Overlay::WhichProtocol(WhichProtocolSheet {
                            file: path,
                            choices,
                            selected: 0,
                            rows: Vec::new(),
                            how,
                        }));
                        ctx.request_repaint();
                    }
                }
            }
            // Files confirmed from the folder picker make a new Protocol in the Protocols folder.
            OpenRequest::MakeFromSources { .. } => {
                self.leave_to_make_a_protocol(ctx, request, how);
            }
            // Adding a source keeps the Protocol open, but replaces what the canvas shows, so a
            // draft is asked about first, as before a rename.
            // Data with no Protocol of its own has one made of it in the Protocols folder.
            OpenRequest::Path(_) | OpenRequest::Paths(_)
                if paths.iter().all(|p| {
                    matches!(
                        crate::open_queue::route(p),
                        crate::open_queue::Route::New(_)
                    )
                }) =>
            {
                self.leave_to_make_a_protocol(ctx, request, how);
            }
            OpenRequest::Path(_)
            | OpenRequest::Paths(_)
            | OpenRequest::AddSource(_)
            | OpenRequest::AddSources(_)
            | OpenRequest::AddJoined(..)
            | OpenRequest::AddFromFolder { .. }
            | OpenRequest::AddPasted(..) => {
                self.leave_open(ctx, request, how);
            }
            OpenRequest::Link(_) => {
                self.take_open_request_how(ctx, request, how);
            }
        }
    }

    /// **Leave for `request`, an open that makes a Protocol of raw data**: when a previously
    /// chosen Protocols folder is out of reach in the managed edition, re-granting it is asked for
    /// first before the close question over a draft, so a cancel leaves the draft as it was. When
    /// no Protocols folder has been chosen yet, raw data stages inside the app container until
    /// first Save or New Protocol.
    pub(super) fn leave_to_make_a_protocol(
        &mut self,
        ctx: &egui::Context,
        request: crate::open_queue::OpenRequest,
        how: crate::telemetry::events::OpenHow,
    ) {
        if !self.close_after_runs
            && crate::protocols_dir::out_of_reach().is_some()
            && self.hold_for_protocols_folder(ctx, ProtocolsFolderThen::Open(request.clone(), how))
        {
            return;
        }
        self.leave_open(ctx, request, how);
    }

    /// [`Self::open_path`] without the wait for a frame. Making a new Protocol of data runs on a
    /// worker when the window opens there and holds no unsaved work ([`Self::make_protocol_of`]),
    /// and on the calling thread otherwise.
    ///
    /// A Protocol directory, or a file in one, opens where it is ([`Self::open_protocol_path`]).
    /// Anything else is data, and a new Protocol is made of it in the Protocols folder: one table
    /// opens on its grid and dashboard, with the Protocol held behind it, and several open the
    /// model pane. Nothing is written beside the data, and a Protocols folder the system refuses
    /// is said in a banner with nothing opened.
    fn open_path_now(&mut self, ctx: &egui::Context, chosen: &str) {
        use crate::open_queue::Route;
        self.notifications
            .dismiss(NotificationId::new("open-fetching-extension"));
        match crate::open_queue::route(std::path::Path::new(chosen)) {
            Route::Existing(dir) => {
                let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
                let how = std::mem::replace(
                    &mut self.telemetry_open_how,
                    crate::telemetry::events::OpenHow::Finder,
                );
                let under_way = self.open_protocol_path_then(
                    ctx,
                    &manifest.to_string_lossy(),
                    ProtocolOpenTelemetry::User(how),
                    Some(AfterOpen::SayRest),
                );
                if !under_way {
                    self.say_rest_of_open(&dir);
                }
            }
            Route::Archive(archive) => {
                self.begin_archive(ctx, &archive, 0);
            }
            Route::New(path) => {
                // The runner this window was given, else this binary, which is the runner when
                // the window is the app's own.
                let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary)
                else {
                    self.say_open_failed(
                        ctx,
                        chosen,
                        "Brightfield cannot run Protocols in this window.".to_string(),
                    );
                    return;
                };
                self.make_protocol_of(ctx, vec![path], runner);
            }
        }
    }

    /// Carry out one request taken off the open queue, carrying its arrival method.
    pub(super) fn take_open_request_how(
        &mut self,
        ctx: &egui::Context,
        request: crate::open_queue::OpenRequest,
        how: crate::telemetry::events::OpenHow,
    ) {
        use crate::open_queue::OpenRequest;
        match request {
            OpenRequest::Path(path) => {
                let installed = self
                    .installed_extensions
                    .clone()
                    .unwrap_or_else(crate::data_file::installed_extensions);
                self.open_paths_knowing_how(ctx, vec![path], &installed, how);
            }
            OpenRequest::Paths(paths) => {
                let installed = self
                    .installed_extensions
                    .clone()
                    .unwrap_or_else(crate::data_file::installed_extensions);
                self.open_paths_knowing_how(ctx, paths, &installed, how);
            }
            OpenRequest::Link(link) => self.begin_link(ctx, &link),
            OpenRequest::AddSource(path) => {
                self.add_sources(ctx, &[path], None, how);
            }
            OpenRequest::AddSources(paths) => {
                self.add_sources(ctx, &paths, None, how);
            }
            OpenRequest::AddJoined(paths, joins) => {
                self.add_sources(ctx, &paths, Some(&joins), how);
            }
            OpenRequest::AddFromFolder {
                paths,
                joins,
                name_as,
            } => {
                self.add_sources_named(ctx, &paths, Some(&joins), name_as, how);
            }
            OpenRequest::MakeFromSources {
                paths,
                joins,
                name_as,
            } => {
                let installed = self
                    .installed_extensions
                    .clone()
                    .unwrap_or_else(crate::data_file::installed_extensions);
                self.open_selected_knowing_how(ctx, paths, joins, name_as, &installed, how);
            }
            OpenRequest::AddPasted(table, name) => self.add_pasted(ctx, &table, &name, how),
        }
    }

    /// Queue the path a boot asked to open once the window exists, when it asked.
    pub(super) fn queue_open_later(&mut self, path: Option<String>) {
        if let Some(path) = path {
            self.open_queue.push_with_how(
                crate::open_queue::OpenRequest::Path(path.into()),
                crate::telemetry::events::OpenHow::Cli,
            );
        }
    }

    /// This window with the DuckDB extensions its opens take as installed named, so a test can
    /// drive the wait for a fetch through the open queue.
    #[must_use]
    pub fn knowing_extensions(mut self, installed: Vec<String>) -> Self {
        self.installed_extensions = Some(installed);
        self
    }

    /// The window's open queue, shared: a request pushed on it opens at the start of the next
    /// frame, after any pushed before it.
    #[must_use]
    pub fn open_queue(&self) -> crate::open_queue::OpenQueue {
        self.open_queue.clone()
    }

    /// **This window, at launch, reopening the Protocol the last launch ended on**
    /// ([`brightfield_workbench::SavedLayout::reopen_protocol`]) once the app has finished launching, unless a file
    /// arrives with the launch first: see `Self::reopen_at_launch`.
    ///
    /// With `spec`, the chart spec the command line named, nothing is reopened, and what the
    /// layout remembered is forgotten in the layout this window writes back: a spec is not
    /// something a launch reopens, so the next plain launch starts on the door rather than on a
    /// Protocol from before it (`a_launch_naming_a_spec_forgets_the_protocol_to_reopen`).
    #[must_use]
    pub fn restoring_at_launch(mut self, spec: Option<&str>) -> Self {
        if spec.is_some() {
            self.layout.live_mut().reopen_nothing();
        } else {
            self.restore = self.layout.live().reopen_protocol.clone();
        }
        self
    }

    /// **Reopen `dir`, the Protocol the last launch ended on**, unless something else is asked to
    /// open: a file the system launched the app with is what the analyst asked for, so the restore
    /// is dropped and that file records itself. Called once the app has finished launching.
    ///
    /// A folder that is gone or no longer holds its manifest opens nothing and raises nothing, and
    /// is forgotten in the layout this window writes back, so the next launch does not look for it
    /// again; nothing is made in its place. An open that fails raises its banner this once and is
    /// forgotten the same way. The open runs where an open from the door does.
    pub(super) fn reopen_at_launch(&mut self, ctx: &egui::Context, dir: &std::path::Path) {
        if !self.open_queue.is_empty() {
            return;
        }
        if !dir.join(arc::spec::MANIFEST_FILENAME).is_file() {
            eprintln!(
                "{} is no longer a Protocol folder; the window opens on the door",
                dir.display()
            );
            self.layout.live_mut().reopen_nothing();
            return;
        }
        // A folder the grants no longer reach is reported rather than asked for: a panel at
        // launch, before the analyst has asked for anything, is not what they came for.
        // Pass the manifest path (as `open_path_now` -> `Route::Existing` did) so both own-files
        // Protocols and hand-authored arc Protocols open once without emitting `file_opened`.
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        self.grant_report_only = true;
        let under_way = self.open_protocol_path_then(
            ctx,
            &manifest.to_string_lossy(),
            ProtocolOpenTelemetry::Internal,
            Some(AfterOpen::Launch),
        );
        self.grant_report_only = false;
        if !under_way {
            self.after_open(ctx, &manifest.to_string_lossy(), AfterOpen::Launch);
        }
    }

    /// This window taking its opens from `queue`, which something made before the window was:
    /// the Mac's open events are listened for before the event loop starts, so a file a launch by
    /// double-click delivers has a queue to land in. What the boot already asked to open moves
    /// onto `queue`, behind anything waiting there.
    #[must_use]
    pub fn opening_from(mut self, queue: crate::open_queue::OpenQueue) -> Self {
        while let Some((request, how)) = self.open_queue.pop_with_how() {
            queue.push_with_how(request, how);
        }
        self.open_queue = queue;
        self
    }

    /// The one-source Protocol the grid and dashboard on the canvas were opened from, when an open
    /// made one.
    #[must_use]
    pub fn own_protocol(&self) -> Option<&crate::own_files::OwnProtocol> {
        self.own_protocol.as_ref()
    }

    /// The folder of the own-files Protocol the window holds: the one-source Protocol under the
    /// grid and dashboard, or the Protocol under the model pane. `None` for any other document.
    #[must_use]
    pub fn open_protocol_dir(&self) -> Option<PathBuf> {
        self.own_protocol
            .as_ref()
            .map(|p| p.dir.clone())
            .or_else(|| self.model.as_ref().map(|m| m.doc.protocol.dir.clone()))
            .or_else(|| self.empty_protocol.as_ref().map(|p| p.dir.clone()))
    }

    /// The folder of the open Protocol when it is staged inside the app container awaiting its
    /// first Save into a persistent Protocols folder, or `None` otherwise.
    #[must_use]
    pub fn staged_protocol_dir(&self) -> Option<PathBuf> {
        self.open_protocol_dir()
            .filter(|dir| crate::protocols_dir::is_staged(dir))
    }

    /// Remove an abandoned container-staged Protocol folder `dir` once nothing in this window
    /// holds or writes into it. If a background run or an add of sources is still writing into
    /// `dir`, queue it for removal as soon as that lands ([`Self::cleanup_abandoned_staged_dirs`]).
    pub(super) fn discard_staged_dir(&mut self, dir: &std::path::Path) {
        if !crate::protocols_dir::is_staged(dir) || !dir.is_dir() {
            return;
        }
        if self.open_protocol_dir().as_deref() == Some(dir) {
            return;
        }
        if self.running.iter().any(|r| r.run.dir() == dir) || self.adding_to(dir) {
            if !self
                .abandoned_staged_dirs
                .iter()
                .any(|queued| queued == dir)
            {
                self.abandoned_staged_dirs.push(dir.to_path_buf());
            }
            return;
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Retry removing abandoned staged Protocol folders whose background runs have finished.
    pub(super) fn cleanup_abandoned_staged_dirs(&mut self) {
        if self.abandoned_staged_dirs.is_empty() {
            return;
        }
        let open = self.open_protocol_dir();
        let running: Vec<PathBuf> = self
            .running
            .iter()
            .map(|r| r.run.dir().to_path_buf())
            .collect();
        let adding: Vec<PathBuf> = self
            .adds_left
            .iter()
            .chain(&self.opening)
            .filter_map(|o| o.adds_to.clone())
            .collect();
        self.abandoned_staged_dirs.retain(|dir| {
            if !crate::protocols_dir::is_staged(dir) || !dir.is_dir() {
                return false;
            }
            if open.as_deref() == Some(dir.as_path())
                || running.contains(dir)
                || adding.contains(dir)
            {
                return true;
            }
            let _ = std::fs::remove_dir_all(dir);
            false
        });
    }

    /// Remove a previously open staged Protocol folder once a different document has replaced it.
    pub(super) fn discard_replaced_staged(&mut self, previous: Option<PathBuf>) {
        if let Some(dir) = previous {
            if self.held_protocol_dir().as_deref() != Some(dir.as_path()) {
                self.discard_staged_dir(&dir);
            }
        }
    }

    /// Open the Protocol saved at `path` — the route a front door row for a
    /// saved Protocol takes.
    ///
    /// It goes through [`Boot::open`], which classifies a one-step Protocol
    /// back to the data file it reads, so this and the picker land on the same
    /// document for the same file. A path that no longer resolves raises a
    /// banner and changes nothing, exactly as a data file that will not read
    /// does.
    pub fn open_protocol_path(&mut self, ctx: &egui::Context, path: &str) {
        let how = std::mem::replace(
            &mut self.telemetry_open_how,
            crate::telemetry::events::OpenHow::Finder,
        );
        self.open_protocol_path_with(ctx, path, ProtocolOpenTelemetry::User(how));
    }

    fn open_protocol_path_with(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        telemetry: ProtocolOpenTelemetry,
    ) {
        self.open_protocol_path_then(ctx, path, telemetry, None);
    }

    /// **Open the Protocol in `dir` again after it was stepped back to an
    /// earlier version**, synchronously, and report whether it actually opened.
    ///
    /// Returns `Err` without mutating the window's open document or pushing any
    /// success toast when reopening (including the preview run of an own-files
    /// Protocol) fails, so [`Self::step_protocol_back`] can roll the folder
    /// back and report the failure plainly.
    pub(super) fn reopen_stepped_back(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
    ) -> Result<(), String> {
        let prev_suppress = std::mem::replace(&mut self.suppress_open_toast, true);
        let result = self.reopen_stepped_back_inner(ctx, dir);
        self.suppress_open_toast = prev_suppress;
        result
    }

    fn reopen_stepped_back_inner(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
    ) -> Result<(), String> {
        self.drop_opening();
        self.join_workbench.worker.drain_dir(dir);
        self.reference_joins.drain_dir(dir);
        if let Some(beyond) = crate::beyond_edition::of_folder(dir, crate::edition::current()) {
            self.try_open_restricted(ctx, dir, Some(beyond))?;
            self.join_workbench.invalidate_dir(dir);
            return Ok(());
        }
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        let path = manifest.to_string_lossy().into_owned();
        if crate::own_files::empty_protocol_dir(dir).is_some() {
            let protocol = crate::own_files::OwnProtocol {
                dir: dir.to_path_buf(),
                sources: Default::default(),
                profiles: Vec::new(),
            };
            let said = format!("Opened {}", display_name(&protocol.dir));
            self.adopt_empty_protocol(ctx, protocol, said);
            return Ok(());
        }
        if crate::own_files::one_source_protocol_dir(dir).is_some() {
            let runner = self
                .runner
                .clone()
                .or_else(crate::run::Runner::this_binary)
                .ok_or_else(|| "Brightfield cannot run Protocols in this window.".to_string())?;
            let read = Boot::reopen_one_source(dir, &runner, self.mode)?;
            self.adopt_one_source_boot(ctx, *read, OneSourceOpenKind::Reload);
            self.join_workbench.invalidate_dir(dir);
            return Ok(());
        }
        if crate::own_files::own_protocol_dir(dir).is_some() {
            let runner = self
                .runner
                .clone()
                .or_else(crate::run::Runner::this_binary)
                .ok_or_else(|| "Brightfield cannot run Protocols in this window.".to_string())?;
            let prev_grid = self
                .model
                .as_ref()
                .filter(|m| !m.shown())
                .map(|m| m.grid_table.clone());
            let crate::own_files::Reopened { protocol, refused } =
                crate::own_files::reopen_preserving_tables(dir, &runner)?;
            let doc = crate::model_pane::ModelPane::open(protocol, runner)?;
            let fallback_table = doc
                .model
                .datasets
                .iter()
                .find(|d| crate::model_inspector::materialised(&doc.model, &d.name))
                .map(|d| d.name.clone());
            self.adopt_model_pane(ctx, doc, false, false);
            if let Some(refused_path) = refused {
                self.note_refused_step_file(refused_path);
            }
            if let Some(prev_table) = prev_grid {
                let declared_in_manifest = |name: &str| {
                    arc::spec::Manifest::load(dir).is_ok_and(|manifest| {
                        manifest.in_run_order().into_iter().any(|s| {
                            s.name.eq_ignore_ascii_case(name)
                                || s.produces.iter().any(|p| p.eq_ignore_ascii_case(name))
                        })
                    })
                };
                let target = prev_table
                    .filter(|name| {
                        self.model.as_ref().is_some_and(|m| {
                            crate::model_inspector::materialised(&m.doc.model, name)
                                || (declared_in_manifest(name)
                                    && crate::model_inspector::table_exists(dir, name)
                                        .unwrap_or(false))
                        })
                    })
                    .or(fallback_table);
                if let Some(table) = target {
                    let _ = self.open_model_in_grid(
                        ctx,
                        &brightfield_render::model_scene::Selection::Dataset(table),
                    );
                }
            }
            self.join_workbench.invalidate_dir(dir);
            return Ok(());
        }
        let flow = self.protocol.doc.model.flow();
        let boot = Boot::open_in_mode(&path, flow, None, self.mode)?;
        self.land_protocol_open(ctx, &path, ProtocolOpenTelemetry::Internal, Ok(boot));
        self.join_workbench.invalidate_dir(dir);
        Ok(())
    }

    /// [`Self::open_protocol_path`], with the read of a Protocol's data file and chart on a
    /// worker when `then` is given and [`Self::opening_protocols_on_a_worker`] is on. Answers
    /// whether the open is under way there: the caller then leaves what it does after an open to
    /// `then`, which [`Self::poll_opening`] carries out once the open lands. Everything decided
    /// before that read is decided here, on the calling thread: grants, trust, a move in the
    /// Finder. A Protocol of the analyst's own files runs through arc on the worker too, and opens
    /// before this returns only when no worker is used: no `then`, the worker off, or unsaved
    /// work held.
    pub(super) fn open_protocol_path_then(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        telemetry: ProtocolOpenTelemetry,
        then: Option<AfterOpen>,
    ) -> bool {
        let named = std::path::Path::new(path);
        // A Protocol sources are being added to is not opened again until they are in: its files
        // are half written, and what the window did with them would be done under the add
        // (`a_protocol_being_added_to_is_not_opened_again_until_the_add_ends`).
        if self.being_added_to(named) {
            self.say_protocol_open_failed(
                ctx,
                path,
                "Sources are still being added to this Protocol. Open it again once they are in."
                    .to_string(),
            );
            return false;
        }
        // In the managed edition a Protocol whose folder, or a source folder it reads, is not
        // granted is asked for, from Recents or the door, and reported at a launch's restore: it
        // is never opened half-read (`recents_without_a_grant_ask_rather_than_open_half_read`).
        if self.hold_open_for_grants(
            ctx,
            &[named.to_path_buf()],
            crate::ask_grant::why_open,
            GrantThen::Protocol(path.to_string(), telemetry),
        ) {
            return false;
        }
        // A Protocol nobody trusted opens restricted, whatever shape it has and wherever it sits:
        // trust is a record in the store ([`crate::trust`]), not read from the folder
        // (`an_archive_carrying_a_made_by_brightfield_marker_or_the_one_step_layout_stays_restricted`).
        if let crate::open_queue::Route::Existing(dir) = crate::open_queue::route(named) {
            let store = crate::trust::Store::current();
            // A Protocol with a step this edition cannot run opens restricted however it is
            // trusted, since trust does not let that step run.
            let beyond = crate::beyond_edition::of_folder(&dir, crate::edition::current());
            if beyond.is_some() || !store.is_trusted(&dir) {
                self.open_restricted(ctx, &dir, beyond);
                return false;
            }
            if let Err(e) = store.follow(&dir) {
                eprintln!(
                    "warning: {}: its trust record was not moved: {e}",
                    dir.display()
                );
            }
        }
        // A Protocol moved in the Finder since it was last open: its sources are repaired from
        // where it was, and arc's database moved to its new path, before anything reads them.
        if let Some(dir) = crate::own_files::own_protocol_dir(named)
            .or_else(|| crate::own_files::one_source_protocol_dir(named))
            .or_else(|| crate::own_files::empty_protocol_dir(named))
        {
            let warnings = crate::rename::follow_a_move(&dir);
            if !warnings.is_empty() {
                eprintln!(
                    "warning: {}: its move was not followed: {}",
                    dir.display(),
                    warnings.join(". ")
                );
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(NOT_FOLLOWED_BANNER),
                        Severity::Warning,
                        FINDER_MOVE_NOT_FOLLOWED_TITLE,
                    )
                    .body(warnings.join(". ")),
                );
            }
        }
        // A Protocol with no sources yet opens on its empty canvas.
        if let Some(dir) = crate::own_files::empty_protocol_dir(named) {
            let protocol = crate::own_files::OwnProtocol {
                dir,
                sources: Default::default(),
                profiles: Vec::new(),
            };
            let said = format!("Opened {}", display_name(&protocol.dir));
            self.adopt_empty_protocol(ctx, protocol, said);
            return false;
        }
        // An open over unsaved work is one the analyst has just agreed to, by the close question,
        // and it replaces that work in this frame: on a worker, an edit made while it read would
        // be replaced with it, unasked and unkept. So a worker's open begins over saved work, and
        // unsaved work it lands over was made since ([`Self::poll_opening`]).
        let then = then.filter(|_| self.opens_on_a_worker && !self.carries_unsaved_mark());
        // An open on this thread is the last asked for, so a worker's open still reading is
        // dropped for it here, before it lands or fails: one that fails leaves its own banner
        // standing, not the earlier open landing over it.
        if then.is_none() {
            self.drop_opening();
        }
        let step_parquets = self.step_parquets_for(named);
        // An own-files Protocol opens into the model pane over the model its folder holds, or, of
        // one source, on its table's grid and dashboard. Either runs its Protocol through arc
        // first, which reads every source file again.
        let own = crate::own_files::own_protocol_dir(named)
            .map(|dir| (dir, false))
            .or_else(|| crate::own_files::one_source_protocol_dir(named).map(|dir| (dir, true)));
        if let Some((dir, one_source)) = own {
            let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary) else {
                self.say_protocol_open_failed(
                    ctx,
                    path,
                    "Brightfield cannot run Protocols in this window.".to_string(),
                );
                return false;
            };
            let Some(then) = then else {
                // An open of it dropped earlier still runs on its worker: the window's thread does
                // not wait for that run, and says so.
                if crate::own_files::reopen_running(&dir) {
                    self.say_protocol_open_failed(
                        ctx,
                        path,
                        "This Protocol is still opening from an earlier ask. Open it again once \
                         that finishes."
                            .to_string(),
                    );
                    return false;
                }
                if one_source {
                    self.reopen_one_source(ctx, &dir, &runner, telemetry, &step_parquets);
                } else {
                    self.reopen_model_pane(ctx, &dir, runner, telemetry);
                }
                return false;
            };
            let mode = self.mode;
            let read: Box<dyn FnOnce(&crate::own_files::OpenCancel) -> OpenRead + Send> =
                if one_source {
                    Box::new(move |cancel| {
                        let read = Boot::reopen_one_source_cancellable_with_step_parquets(
                            &dir,
                            &runner,
                            mode,
                            cancel,
                            &step_parquets,
                        );
                        OpenRead::OneSource(dir, read)
                    })
                } else {
                    Box::new(move |cancel| {
                        let read = crate::own_files::reopen_cancellable(&dir, &runner, cancel);
                        OpenRead::Model(dir, read, runner)
                    })
                };
            return self.begin_opening(ctx, path, read, true, telemetry, then);
        }
        let flow = self.protocol.doc.model.flow();
        let mode = self.mode;
        if let Some(then) = then {
            let asked = path.to_string();
            let read = Box::new(move |cancel: &crate::own_files::OpenCancel| {
                OpenRead::Saved(
                    Boot::open_in_mode_cancellable_with_step_parquets(
                        &asked,
                        flow,
                        None,
                        mode,
                        cancel,
                        &step_parquets,
                    )
                    .map(Box::new),
                )
            });
            return self.begin_opening(ctx, path, read, false, telemetry, then);
        }
        let opened = Boot::open_in_mode_with_step_parquets(path, flow, None, mode, &step_parquets);
        self.land_protocol_open(ctx, path, telemetry, opened);
        false
    }

    /// Start `path`'s open on a worker, `read` being the part of it that needs no window, and say
    /// so in a banner. An open already under way is dropped for this one, the last asked for.
    /// Answers whether the open is under way there: with no thread to run it on, it opens here
    /// before this returns.
    pub(super) fn begin_opening(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        read: Box<dyn FnOnce(&crate::own_files::OpenCancel) -> OpenRead + Send>,
        writes: bool,
        telemetry: ProtocolOpenTelemetry,
        then: AfterOpen,
    ) -> bool {
        // An open this one replaces says nothing of the files handed over with it.
        if let Some(replaced) = self.opening.take() {
            if replaced.adding.is_some() {
                self.leave_add(replaced);
            } else if replaced.path != path {
                self.forget_rest_of_open(&replaced.path);
            }
        }
        let (send, answer) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        let cancel = crate::own_files::OpenCancel::default();
        let worker_cancel = cancel.clone();
        // Taken back from the worker when no thread could be made for it, to run here.
        let read = std::sync::Arc::new(std::sync::Mutex::new(Some(read)));
        let on_the_worker = std::sync::Arc::clone(&read);
        let spawned = std::thread::Builder::new()
            .name("open-protocol".to_string())
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || {
                // The window is woken however the open ends, so a panic in it is reported on
                // the next frame and does not leave the banner standing over a held queue.
                struct Wake(egui::Context);
                impl Drop for Wake {
                    fn drop(&mut self) {
                        self.0.request_repaint();
                    }
                }
                let _wake = Wake(wake);
                // Declared after the guard so it drops first: the frame the guard wakes finds
                // the channel closed, and reports a panic then rather than at the next input.
                let send = send;
                if worker_cancel.is_cancelled() {
                    return;
                }
                let read = on_the_worker.lock().ok().and_then(|mut read| read.take());
                // A window that moved on has dropped the receiver, and the document with it.
                if let Some(read) = read {
                    let _ = send.send(read(&worker_cancel));
                }
            });
        let worker = match spawned {
            Ok(worker) => super::OpenWorker {
                handle: worker,
                cancel,
            },
            Err(e) => {
                // No thread to open on: it opens here, as it did before there was one.
                eprintln!("warning: {path}: opening on the window's thread: {e}");
                let read = read.lock().ok().and_then(|mut read| read.take());
                if let Some(read) = read {
                    self.land_opened(ctx, path, telemetry, read(&cancel), then);
                }
                return false;
            }
        };
        self.open_writers.retain(|w| !w.handle.is_finished());
        self.open_readers.retain(|w| !w.handle.is_finished());
        if writes {
            self.open_writers.push(worker);
        } else {
            self.open_readers.push(worker);
        }
        let name = crate::open_queue::route(std::path::Path::new(path));
        let name = match &name {
            crate::open_queue::Route::Existing(dir) => display_name(dir),
            _ => display_name(std::path::Path::new(path)),
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(OPEN_PROTOCOL_BANNER),
                Severity::Info,
                format!("Opening {name}"),
            )
            .body(format!(
                "{name} opens once its data is read and its charts are drawn."
            )),
        );
        self.opening = Some(OpeningProtocol {
            path: path.to_string(),
            telemetry,
            then,
            answer,
            arrived: None,
            adding: None,
            adds_to: None,
            now_in: std::sync::Arc::default(),
        });
        ctx.request_repaint();
        true
    }

    /// The open just begun on a worker adds `what` to the open Protocol, in `dir`: a sheet says so
    /// until it lands, in place of the banner an open stands under.
    pub(super) fn opening_adds(
        &mut self,
        what: String,
        dir: PathBuf,
        now_in: std::sync::Arc<std::sync::OnceLock<PathBuf>>,
    ) {
        self.notifications
            .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
        if let Some(opening) = self.opening.as_mut() {
            opening.adding = Some(what.clone());
            opening.adds_to = Some(dir);
            opening.now_in = now_in;
            self.overlay = Some(Overlay::Adding(what));
        }
    }

    /// Whether sources are being added on a worker, from the ask until the window has taken what
    /// came of it. The Protocol on disk is then ahead of the one the window holds: its folder may
    /// have its new name already, and a save would write over the add's files.
    pub(super) fn adding_sources(&self) -> bool {
        !self.adds_left.is_empty() || self.opening.as_ref().is_some_and(|o| o.adding.is_some())
    }

    /// Whether sources are being added to the Protocol in `dir`, named as it was when they were
    /// asked for: the name a window holding it still has once the first sources rename it.
    pub(super) fn adding_to(&self, dir: &std::path::Path) -> bool {
        self.adds_left
            .iter()
            .chain(&self.opening)
            .any(|o| o.adds_to.as_deref() == Some(dir))
    }

    /// Whether `named`, a Protocol's folder or a file in it, is in a folder sources are being
    /// added to, by the name it had before the add or has since, however either path is spelt.
    pub(super) fn being_added_to(&self, named: &std::path::Path) -> bool {
        let real = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        self.adds_left
            .iter()
            .chain(&self.opening)
            .filter_map(|o| o.adds_to.as_deref().map(|dir| (dir, o.now_in.get())))
            .any(|(was, now)| {
                let named = real(named);
                named.starts_with(real(was)) || now.is_some_and(|now| named.starts_with(real(now)))
            })
    }

    /// Keep `add`, which another open has taken the place of, to be landed by
    /// [`Self::land_adds_left`].
    fn leave_add(&mut self, add: OpeningProtocol) {
        self.adds_left.push(add);
        self.stand_the_adding_sheet();
    }

    /// Keep the add's sheet over the window for as long as it holds the Protocol being added to,
    /// whatever took the sheet's place meanwhile, and take it down once it does not. An open that
    /// takes the add's place leaves the window on that Protocol until it lands, or for good when
    /// it fails.
    fn stand_the_adding_sheet(&mut self) {
        let held = self.open_protocol_dir();
        let adding = self
            .opening
            .iter()
            .chain(&self.adds_left)
            .filter(|o| o.adds_to.is_some() && o.adds_to == held)
            .find_map(|o| o.adding.clone());
        match (&self.overlay, adding) {
            (None, Some(what)) => self.overlay = Some(Overlay::Adding(what)),
            (Some(Overlay::Adding(_)), None) => self.overlay = None,
            _ => {}
        }
    }

    /// Take the adds that have finished since the window left their Protocol. What remembers the
    /// Protocol follows it and a failure is said; the window stays on what it holds
    /// ([`Self::land_added`]). When that is still their Protocol, they show their sources, once a
    /// close question is answered. An add to a staged Protocol the analyst discarded is dropped,
    /// and its folder removed.
    fn land_adds_left(&mut self, ctx: &egui::Context) {
        if self.holding_opens || matches!(self.overlay, Some(Overlay::CloseQuestion(_))) {
            return;
        }
        for mut left in std::mem::take(&mut self.adds_left) {
            left.take_answer();
            // Its canvas would take the place of the newer open: that one lands first, or fails
            // (`an_open_that_takes_an_adds_place_lands_though_the_add_ends_first`).
            if self.opening.is_some() && left.adds_to == self.open_protocol_dir() {
                self.adds_left.push(left);
                continue;
            }
            let Some(read) = left.arrived.take() else {
                self.adds_left.push(left);
                continue;
            };
            let discarded = left
                .adds_to
                .as_ref()
                .and_then(|dir| self.abandoned_staged_dirs.iter().position(|d| d == dir));
            if let OpenRead::Added(added) = &read {
                // The first sources renamed the folder that is to go.
                if let (Some(at), Some(dir)) = (discarded, added.dir()) {
                    self.abandoned_staged_dirs[at] = dir.to_path_buf();
                }
            }
            if discarded.is_none() {
                self.land_add(ctx, &left.path, read);
            }
            self.cleanup_abandoned_staged_dirs();
        }
    }

    /// Take what came of an add of `path`, or say that its worker ended without an answer.
    fn land_add(&mut self, ctx: &egui::Context, path: &str, read: OpenRead) {
        if matches!(self.overlay, Some(Overlay::Adding(_))) {
            self.overlay = None;
        }
        // A node whose preview waited for the add is asked for again.
        self.unreached = None;
        if let OpenRead::Added(read) = read {
            self.land_added(ctx, *read);
        } else {
            self.say_open_failed(
                ctx,
                path,
                "Brightfield stopped before it finished adding it. Add it again.".to_string(),
            );
        }
    }

    /// Take the Protocol a worker has finished opening, if it has: called at the head of
    /// [`MeridianApp::draw`] on each frame.
    ///
    /// Work made in the window while the open ran is not replaced unasked: a worker's open begins
    /// over no unsaved work, and one that lands over some asks the close question, carrying what
    /// it read to land once agreed ([`Leaving::Landed`]). A window closing once its runs land
    /// refuses it.
    pub(super) fn poll_opening(&mut self, ctx: &egui::Context) {
        self.land_adds_left(ctx);
        self.stand_the_adding_sheet();
        let Some(opening) = self.opening.as_mut() else {
            return;
        };
        opening.take_answer();
        // An add lands once a close question over it is answered: the canvas it brings replaces
        // what the question is about, and a canvas left on the Protocol from before the add could
        // write the old sources over the new.
        let asked_first =
            opening.adding.is_some() && matches!(self.overlay, Some(Overlay::CloseQuestion(_)));
        if opening.arrived.is_none() || self.holding_opens || asked_first {
            return;
        }
        let Some(OpeningProtocol {
            path,
            telemetry,
            then,
            arrived: Some(opened),
            adding,
            ..
        }) = self.opening.take()
        else {
            return;
        };
        if adding.is_some() {
            self.land_add(ctx, &path, opened);
            return;
        }
        if opened.is_ok()
            && (self.close_after_runs
                || self.carries_unsaved_mark()
                || self.staged_protocol_dir().is_some())
        {
            self.notifications
                .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
            // A close question already up for another way out is not replaced: the open is held
            // behind it as a request, by its folder, as any open asked for then is, and read
            // again once taken. An internal open is held as one.
            if matches!(self.overlay, Some(Overlay::CloseQuestion(_))) {
                let asked = match (
                    &opened,
                    crate::open_queue::route(std::path::Path::new(&path)),
                ) {
                    // A Protocol made while it read is in the Protocols folder now, and is asked
                    // for by its folder, so taking it opens it rather than making another.
                    (OpenRead::Made(_, Ok(MadeRead::OneTable(read, _)), _), _) => {
                        read.protocol.dir.join(arc::spec::MANIFEST_FILENAME)
                    }
                    (OpenRead::Made(_, Ok(MadeRead::Model(protocol)), _), _) => {
                        protocol.dir.join(arc::spec::MANIFEST_FILENAME)
                    }
                    (_, crate::open_queue::Route::Existing(dir)) => {
                        dir.join(arc::spec::MANIFEST_FILENAME)
                    }
                    _ => PathBuf::from(&path),
                };
                let how = match telemetry {
                    ProtocolOpenTelemetry::User(how) => Some(how),
                    ProtocolOpenTelemetry::Internal => None,
                };
                self.held_for_question
                    .push((crate::open_queue::OpenRequest::Path(asked), how));
                return;
            }
            // Otherwise the close question asks about the unsaved work, and agreeing takes what
            // the worker read: refused while the window waits to close.
            self.landed = Some(LandedOpen {
                path,
                telemetry,
                then,
                opened,
            });
            self.leave(ctx, Leaving::Landed);
            return;
        }
        self.land_opened(ctx, &path, telemetry, opened, then);
        // The window may have let go of a Protocol being added to.
        self.stand_the_adding_sheet();
    }

    /// [`Self::open_protocol_path`] on a worker, over an add under way there: how an open held for
    /// a folder's grant takes an add's place. A test hook.
    #[doc(hidden)]
    pub fn open_protocol_in_an_adds_place(&mut self, ctx: &egui::Context, path: &str) {
        self.open_protocol_path_then(
            ctx,
            path,
            ProtocolOpenTelemetry::Internal,
            Some(AfterOpen::Nothing),
        );
    }

    /// Drop the open running on a worker, if one is. An add is kept to be landed by
    /// [`Self::land_adds_left`], on its canvas when the window still holds its Protocol. An
    /// open's channel goes with it, and the document the worker builds is dropped on that thread.
    pub(super) fn drop_opening(&mut self) {
        if let Some(dropped) = self.opening.take() {
            self.notifications
                .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
            if dropped.adding.is_some() {
                self.leave_add(dropped);
            } else {
                self.forget_rest_of_open(&dropped.path);
            }
        }
    }

    /// Drop the worker's open waiting on the close question, if one is.
    pub(super) fn drop_landed(&mut self) {
        if let Some(dropped) = self.landed.take() {
            self.forget_rest_of_open(&dropped.path);
        }
    }

    /// Hold each worker's open, once it has read, from landing until this is called again with
    /// `false`: a test's way to put a frame, or work made in one, between an open's read and its
    /// landing.
    #[doc(hidden)]
    pub fn hold_worker_opens(&mut self, hold: bool) {
        self.holding_opens = hold;
    }

    /// How many times the window has copied a step's table out of a Protocol's database. A test
    /// hook.
    #[doc(hidden)]
    #[must_use]
    pub fn step_tables_read(&self) -> usize {
        self.table_sessions.exports()
    }

    /// Whether the open on a worker has finished reading and waits to land, held by
    /// [`Self::hold_worker_opens`]. Read at the head of each frame.
    #[doc(hidden)]
    #[must_use]
    pub fn worker_open_read(&self) -> bool {
        self.opening.as_ref().is_some_and(|o| o.arrived.is_some())
    }

    /// The path of a worker's open that landed over unsaved work and waits on the close
    /// question, while one does.
    #[must_use]
    pub fn landed_open(&self) -> Option<&str> {
        self.landed.as_ref().map(|landed| landed.path.as_str())
    }

    /// Land an open a worker was asked for, then do what its caller does after one.
    ///
    /// The launch's restore reports a folder the window may not read and does not ask for it
    /// ([`Self::reopen_at_launch`]). The ask is decided as the document is adopted, which for a
    /// worker's open is here and not inside the restore's call, so the restore's rule is put
    /// back around the landing.
    pub(super) fn land_opened(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        telemetry: ProtocolOpenTelemetry,
        opened: OpenRead,
        then: AfterOpen,
    ) {
        let report_only = self.grant_report_only;
        self.grant_report_only = report_only || then == AfterOpen::Launch;
        match opened {
            OpenRead::Saved(opened) => {
                self.land_protocol_open(ctx, path, telemetry, opened.map(|b| *b));
            }
            // These say a failure under a banner of their own, so the one saying the Protocol is
            // opening goes first.
            OpenRead::OneSource(dir, read) => {
                self.notifications
                    .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
                self.land_one_source(ctx, &dir, read, telemetry);
            }
            OpenRead::Model(dir, read, runner) => {
                self.notifications
                    .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
                self.land_model_pane(ctx, &dir, read, runner, telemetry);
            }
            OpenRead::Made(paths, read, runner) => {
                self.notifications
                    .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
                if let ProtocolOpenTelemetry::User(how) = telemetry {
                    self.telemetry_open_how = how;
                }
                self.land_made(ctx, &paths, read, runner);
            }
            OpenRead::Added(read) => {
                self.notifications
                    .dismiss(NotificationId::new(OPEN_PROTOCOL_BANNER));
                self.land_added(ctx, *read);
            }
        }
        self.grant_report_only = report_only;
        self.after_open(ctx, path, then);
    }

    /// What the caller of `path`'s open does once it has finished, opened or not.
    fn after_open(&mut self, _ctx: &egui::Context, path: &str, then: AfterOpen) {
        match then {
            AfterOpen::Nothing => {}
            AfterOpen::SayRest => {
                if let crate::open_queue::Route::Existing(dir) =
                    crate::open_queue::route(std::path::Path::new(path))
                {
                    self.say_rest_of_open(&dir);
                }
            }
            AfterOpen::Launch => {
                if self.front_door_is_live() {
                    self.layout.live_mut().reopen_nothing();
                }
            }
        }
    }

    /// Forget what the open of the Protocol at `path` would have said of files handed over with
    /// it: the open was dropped, so they are not said unopened beside a later open of it.
    pub(super) fn forget_rest_of_open(&mut self, path: &str) {
        if let crate::open_queue::Route::Existing(dir) =
            crate::open_queue::route(std::path::Path::new(path))
        {
            self.rest_not_opened.retain(|(d, ..)| *d != dir);
        }
    }

    /// A Protocol opened in place of what was handed over says so, and names the files handed
    /// over with it that were not opened, now that its open has finished. Only when the window
    /// holds it: an open that failed, waits on a folder grant or was turned down did not open
    /// it, and its own banner stands alone.
    fn say_rest_of_open(&mut self, dir: &std::path::Path) {
        if let Some(at) = self.rest_not_opened.iter().position(|(d, ..)| d == dir) {
            let (_, what, others) = self.rest_not_opened.remove(at);
            let same = |a: &std::path::Path| match (
                std::fs::canonicalize(a),
                std::fs::canonicalize(dir),
            ) {
                (Ok(a), Ok(b)) => a == b,
                _ => a == dir,
            };
            if self.held_protocol_dir().is_some_and(|held| same(&held)) {
                self.say_rest_not_opened(&what, others);
            }
        }
    }

    /// Take the document `path`'s open produced into the window and remember it, or raise the
    /// banner that says why it failed: the half of [`Self::open_protocol_path`] after the
    /// read, on the window's thread whichever thread read.
    fn land_protocol_open(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        telemetry: ProtocolOpenTelemetry,
        opened: Result<Boot, String>,
    ) {
        let banner = NotificationId::new(OPEN_PROTOCOL_BANNER);
        let boot = match opened {
            Ok(boot) => boot,
            Err(e) => {
                self.telemetry_open_how = crate::telemetry::events::OpenHow::Finder;
                self.telemetry
                    .record(crate::telemetry::events::UsageEvent::FileOpenFailed {
                        format: crate::telemetry::events::FileFormat::from_path(
                            std::path::Path::new(path),
                        ),
                        failure_kind:
                            crate::telemetry::events::FileOpenFailureKind::classify_message(&e),
                    });
                eprintln!("could not open {path}: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not open that Protocol")
                        .body(e),
                );
                ctx.request_repaint();
                return;
            }
        };
        let prev_staged = self.staged_protocol_dir();
        self.adopt_boot(boot);
        self.discard_replaced_staged(prev_staged);
        if let ProtocolOpenTelemetry::User(how) = telemetry {
            self.telemetry_open_how = how;
            self.record_telemetry_file_opened(std::path::Path::new(path));
            self.note_first_file_opened();
            if self.telemetry.is_recording() {
                if let Ok(text) = std::fs::read_to_string(path) {
                    let urls = crate::starts::fetch_urls(&text);
                    self.record_telemetry_lake_urls(&urls);
                }
            }
        }
        self.notifications.dismiss(banner);
        // A Protocol's folder is what the next launch reopens. A chart spec or data file opened
        // by this route has no folder to reopen, and what was open before it is not open now, so
        // the next launch starts on the door.
        if let crate::open_queue::Route::Existing(dir) =
            crate::open_queue::route(std::path::Path::new(path))
        {
            self.layout.live_mut().reopen_protocol_at(&dir);
        } else {
            self.layout.live_mut().reopen_nothing();
        }
        // Saved already, by construction: it was opened off its own file.
        let name = self.protocol.doc.model.protocol.clone();
        let run = self.recorded_run_state();
        // **Which way the grid was reading this document, restored before the
        // first frame draws it.** Read here rather than in `adopt_boot`
        // because this is the path that knows the document's *id* — the
        // string the row was remembered under — and the record is keyed by
        // it. A document this file has no row for opens with its columns in
        // the table's own order.
        let id = remembered_id(path);
        self.restore_grid_view(&id);
        // Standalone charts, bundled gallery starts, authored dashboards, and
        // saved charts open full-width; other Protocols start with split ready.
        self.split_open = self.default_split_open();
        self.layout
            .live_mut()
            .remember(brightfield_workbench::Recent {
                id,
                name,
                run,
                grid_sort: self.grid_sort,
                opened_at: now_secs(),
            });
        if !self.suppress_open_toast {
            self.toasts.push(Toast::new(
                Severity::Success,
                format!("Opened {}", self.title()),
            ));
        }
        self.retitle(ctx);
        ctx.request_repaint();
    }

    /// Read the open Protocol's data file again if the registry's
    /// `reload-data` keystroke is down this frame, on the same gate.
    pub(super) fn reload_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self.reload_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, RELOAD_DATA)
        {
            self.answered(RELOAD_DATA);
            self.reload_data_file(ctx);
        }
    }

    /// The path whose open is waiting for a frame to draw the fetch notice first.
    #[must_use]
    pub fn pending_open(&self) -> Option<&str> {
        self.pending_open
            .as_ref()
            .and_then(PendingOpen::first_path)
            .and_then(|path| path.to_str())
    }

    /// Reload the data behind the open Protocol or data-file document.
    ///
    /// For a flat data file, this re-runs [`Self::open_data_file`] on the same
    /// path rather than patching the live session in place: a materialised
    /// source cannot be safely re-copied on top of itself, and taking the fresh
    /// open path means the copy-threshold fallback needs no second
    /// implementation. For a single-source own-files Protocol, it re-runs the
    /// load steps, refreshes packages and silver steps, and reopens the grid
    /// copy. For a multi-table own-files Protocol, it re-runs all source loads,
    /// refreshes packages, model fields, silver steps, and downstream steps,
    /// and returns to the active Model pane, table grid, or join grid without
    /// discarding the Protocol.
    ///
    /// Refuses rather than racing when a remote start is still fetching
    /// its own sources into this window (the private `fetching` field) —
    /// that fetch ends by adopting its own boot, and running this at the same time
    /// would leave whichever finished last as the only one that happened.
    /// It is also a no-op when `has_data_to_reload` returns `false`.
    ///
    /// A reload opens the Protocol afresh, which replaces the chart, the grid
    /// view, the statements and the removals the window holds, so it goes
    /// through [`Self::leave`] as `Leaving::Reload`: over a draft the close
    /// question asks first, and the reload waits for its answer.
    pub fn reload_data_file(&mut self, ctx: &egui::Context) {
        if self.fetching.is_some() || !self.has_data_to_reload() {
            return;
        }
        self.leave(ctx, Leaving::Reload);
    }

    /// Whether the window holds a data source that `reload-data` can reload:
    /// an own-files Protocol (single-table or multi-table) or a standalone
    /// data-file dashboard, never a temporary run-table copy or panel snapshot.
    pub(super) fn has_data_to_reload(&self) -> bool {
        if self.model.is_some() || self.own_protocol.is_some() {
            return true;
        }
        if self.run_table_copy.is_some() || self.tiles.is_some() {
            return false;
        }
        self.data_file_to_reload().is_some()
    }

    /// The data file the open chart document reads, the one a reload reads again.
    pub(super) fn data_file_to_reload(&self) -> Option<PathBuf> {
        self.charts
            .doc
            .live_dashboard()
            .and_then(|live| live.data_files(live.base_dir()).into_iter().next())
    }

    /// Reload the data once the close question is answered or not needed, as
    /// [`Self::reload_data_file`] describes.
    pub(super) fn reload_now(&mut self, ctx: &egui::Context) {
        if self.fetching.is_some() {
            return;
        }
        if self.model.is_some() {
            self.reload_model_protocol(ctx);
            return;
        }
        // The grid of a Protocol's one table reads the Protocol's copy of it, which was written
        // once, so the Protocol is read again from the analyst's file, its columns as they are
        // now, and the copy is written afresh from it.
        if let Some(dir) = self.own_protocol.as_ref().map(|p| p.dir.clone()) {
            match self.runner.clone().or_else(crate::run::Runner::this_binary) {
                Some(runner) => {
                    match crate::data_file::reload_one_table_in_mode(&dir, &runner, self.mode) {
                        Ok((opened, protocol)) => {
                            // What the last run changed was said of the rows this replaces.
                            self.run_changes = None;
                            self.adopt_one_source_reloading(ctx, opened, protocol)
                        }
                        Err(e) => self.say_protocol_open_failed(ctx, &dir.to_string_lossy(), e),
                    }
                }
                None => self.say_protocol_open_failed(
                    ctx,
                    &dir.to_string_lossy(),
                    "Brightfield cannot run Protocols in this window.".to_string(),
                ),
            }
            return;
        }
        if self.run_table_copy.is_some() || self.tiles.is_some() {
            return;
        }
        let Some(path) = self.data_file_to_reload() else {
            return;
        };
        self.run_changes = None;
        self.open_keeping_grid(ctx, &path);
    }

    /// Open the flat `file` in place of the one open, keeping the Columns tab's order, the open
    /// document's id, and the reader's canvas and rail choices, as a reload does.
    pub(super) fn open_keeping_grid(&mut self, ctx: &egui::Context, file: &std::path::Path) {
        self.keeping_grid(|app| app.open_data_file_inner(ctx, &file.to_string_lossy(), true));
    }

    /// Run `open`, which opens a document in place of this one, and put the Columns tab's order
    /// and the open document's id back as they were before it.
    pub(super) fn keeping_grid(&mut self, open: impl FnOnce(&mut Self)) {
        let preserved = (self.grid_sort, self.open_doc_id.clone());
        open(self);
        self.grid_sort = preserved.0;
        self.open_doc_id = preserved.1;
    }

    /// Whether a worker is still making a Protocol or running one through arc for an open,
    /// whether or not the window still wants what it opens. Either writes into the Protocols
    /// folder, so a rename, a move or a source added waits for it as it waits for a run.
    #[must_use]
    pub fn open_writing(&self) -> bool {
        self.adding_sources() || self.open_writers.iter().any(|w| !w.handle.is_finished())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `open-protocol` worker thread carries an 8 MiB stack (matching macOS's
    /// main thread rather than Rust's 2 MiB worker default) so parsing a Protocol
    /// step with CTEs and deeply nested subqueries succeeds off the UI thread.
    #[test]
    fn open_protocol_worker_parses_deeply_nested_cte_sql_without_stack_overflow() {
        let mut app = MeridianApp::headless(Boot::empty(), crate::design::Mode::Light);
        let ctx = egui::Context::default();
        // Build a CREATE TABLE ... AS WITH ... statement with nested subqueries
        // that uses deep sqlparser frames without hitting sqlparser's recursion limit.
        let mut inner = "SELECT id, value FROM raw_orders".to_string();
        for _ in 0..8 {
            inner = format!("SELECT * FROM ({inner})");
        }
        let sql = format!(
            "CREATE OR REPLACE TABLE orders AS WITH host AS ({inner}) SELECT host.* FROM host"
        );
        let parsed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let parsed_worker = std::sync::Arc::clone(&parsed);
        let started = app.begin_opening(
            &ctx,
            "nested-sql-probe",
            Box::new(move |_cancel: &crate::own_files::OpenCancel| {
                let assets = brightfield_protocol::sql_assets::extract_statement_assets(&sql);
                let ok = assets.iter().any(|stmt| {
                    matches!(
                        stmt,
                        brightfield_protocol::sql_assets::StatementAssets::Parsed {
                            produced: Some(rel),
                            ..
                        } if rel == "orders"
                    )
                });
                parsed_worker.store(ok, std::sync::atomic::Ordering::Release);
                OpenRead::Saved(Err("probe done".to_string()))
            }),
            false,
            ProtocolOpenTelemetry::Internal,
            AfterOpen::Nothing,
        );
        assert!(started, "open-protocol worker thread must spawn");
        for worker in app.open_readers.drain(..) {
            worker
                .handle
                .join()
                .expect("open-protocol worker must complete without overflowing its stack");
        }
        assert!(
            parsed.load(std::sync::atomic::Ordering::Acquire),
            "extract_statement_assets must parse the nested CTE statement on the worker"
        );
    }
}

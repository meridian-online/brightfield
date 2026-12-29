//! The window's starts: the way back to the front door, the shipped starting
//! points and the Protocols among them, a start whose sources are fetched on
//! a worker before it lands, and a Protocol archive downloaded from a link
//! or unpacked from this Mac, with the banners each raises.

use std::path::PathBuf;

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::pipeline::Composed;
use crate::protocol::ProtocolInputs;

use super::{
    agent_protocol_inputs, display_name, now_secs, Boot, MeridianApp, ProtocolsFolderThen,
};

/// A remote start whose sources are being moved to local files while the
/// window keeps drawing.
///
/// `spec` is the whole of what this fetch is about: the sources come from it
/// and the composition is of it, so a fetch of one spec cannot land as a
/// composition of another. It used to be an id and a source list, and the two
/// could disagree — a caller supplying a list from one spec and an id naming
/// another got a fetch of the first and, one frame later, an eager bind of
/// whatever the second declared. `id` is what is left over: which card wears
/// the readout, which banner an failure replaces, and what goes in the layout.
/// `fetch` is the worker, and it is **`None` until the frame after the
/// click**.
///
/// That last part is the same latch this window's private `pick_requested` and
/// `door_open_protocol` fields use, for a related reason and one of its own. The related one: a click is resolved while the door's `Ui` borrow is
/// live, and the less that happens there the better. The one of its own is what
/// makes this checkable — a click that spawned a worker inside the click could
/// only be observed by letting the worker run, which for the shipped start
/// means fetching ten megabytes off someone else's server. Latched, the click
/// leaves a value a test can read: `taking_the_remote_card_records_the_url_its_
/// spec_names` in `tests/remote_start.rs` clicks the real card, reads this back
/// and stops, and no socket is ever opened.
pub struct PendingStart {
    /// The start this fetch is for.
    pub(super) id: &'static str,
    /// What is done with the files when they land.
    then: Landing,
    /// The sources being fetched, in declaration order — derived from the
    /// spec by `crate::remote::remote_sources` for a chart, and the one URL
    /// a data start names for a data file.
    sources: Vec<String>,
    /// The worker moving them — `None` on the frame the click landed on, and
    /// `Some` from the next frame until the bytes land.
    pub(super) fetch: Option<crate::remote::Fetch>,
}

/// What a [`PendingStart`]'s fetched files become.
enum Landing {
    /// A chart spec, composed against the local files: the sources are the
    /// ones it declares.
    Compose(String),
    /// A data start's file, written from the one source it fetches by
    /// `crate::starts::write_fetched` and opened as a data file.
    Write(&'static crate::starts::FetchedData),
}

/// A shipped Protocol start whose run is under way, to open on its first
/// panel when the run lands.
///
/// Set by [`MeridianApp::land_start`] once the start's tiles are installed and
/// its run has begun, and taken by `poll_run` when a run of the same folder
/// finishes: a success opens the first panel beside its grid and records the
/// start, and a failure raises the start's banner and goes back to the door.
/// A window that opens anything else in the meantime drops it.
pub(super) struct PendingLanding {
    /// The start the click took.
    pub(super) id: &'static str,
    /// The Protocol folder the run is of.
    pub(super) dir: PathBuf,
}

/// The title of the banner a `brightfield://` link raises when it is refused, or its archive does
/// not download or unpack.
pub const LINK_NOTICE_TITLE: &str = "Could not open that link";

/// The title of the banner a Protocol archive opened from this Mac raises when it is refused.
pub const ARCHIVE_NOTICE_TITLE: &str = "Could not open that archive";

/// The banner that says a Protocol archive is downloading or unpacking, and how far a download
/// has got.
const DOWNLOAD_BANNER: &str = "open-link-download";

/// The banner that says only the Protocol of several files handed over was opened.
pub(super) const REST_NOT_OPENED_BANNER: &str = "open-rest-not-opened";

/// A Protocol archive downloading or unpacking on a worker, and how many other files were handed
/// over with it, which are not opened.
pub(super) struct ArchiveJob {
    job: crate::protocol_archive::Download,
    others: usize,
}

impl MeridianApp {
    /// Return to the front door, **keeping the session** so the door's
    /// Recents still offer the way back in.
    ///
    /// [`open_start`](Self::open_start)'s mirror: this clears both documents
    /// and what the layout remembers to reopen ([`brightfield_workbench::SavedLayout::reopen_nothing`]),
    /// so the next launch starts on the door the window is on. The recents list
    /// is kept, so the door this lands on has a row for what was left, and the
    /// row reopens it.
    ///
    /// Both documents are emptied **in place** rather than rebuilt, which keeps
    /// the wgpu host this window rasters through. A fresh `ChartDoc::empty()` /
    /// `ProtocolDoc::empty()` would drop the device the next dashboard needs.
    /// A window already on the front door is left exactly as it is — the guard
    /// is what makes cmd-shift-h on the door a no-op rather than a needless
    /// re-clear that would flash the same empty pixels.
    ///
    /// The chart side goes through [`open_chart`](Self::open_chart), not
    /// through `ChartDoc::open`: going Home is a document swap like any other,
    /// and the empty document raises no banner of its own — so the outgoing spec's
    /// banners come down with it. Calling `ChartDoc::open` here instead left
    /// a `Cannot render …` banner raised on the front door, about a document
    /// that was no longer open.
    ///
    /// Nothing else has to be reset, and that is the point of deriving what
    /// the canvas holds rather than recording it: emptying the two documents
    /// *is* the state change. A recorded active view used to survive this call
    /// and leave `title_band` drawing the protocol's flow toggle for the
    /// `ProtocolModel` that had just been emptied, so a click on it dispatched
    /// `toggle_flow` to a document with no assets left. Held by
    /// `going_home_from_a_protocol_leaves_no_protocol_control_behind`.
    pub(super) fn open_home(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            // Even if `PromoteReopen::None` just emptied the window before going Home, leaving
            // for the door still clears launch-restore so the next launch starts on the door.
            self.layout.live_mut().reopen_nothing();
            return;
        }
        let staged = self.staged_protocol_dir();
        self.empty_documents();
        if let Some(dir) = staged {
            self.discard_staged_dir(&dir);
        }
        // On the door, the next launch starts on the door too.
        self.layout.live_mut().reopen_nothing();
        self.retitle(ctx);
        ctx.request_repaint();
    }

    /// Empty both documents and what belongs to the one the window held, leaving the
    /// door: what [`Self::open_home`] does before it records the door as where the next launch
    /// starts, and what a rename or move does before its reopen runs on a worker.
    pub(super) fn empty_documents(&mut self) {
        self.restricted = None;
        self.tiles = None;
        self.panel_before_grid = None;
        self.opening_surface = super::OpeningSurface::Default;
        self.casual_file_drop = false;
        self.landing_reload = None;
        self.model = None;
        self.empty_protocol = None;
        // The door holds no Protocol, so a rename of a door row or a move of the Protocols
        // folder's Protocols does not open the last one again from the door.
        self.own_protocol = None;
        self.recorded_step_parquets.clear();
        self.browser_requested = false;
        self.reset_grid_view();
        self.open_chart(Composed::empty());
        self.protocol.doc.open(ProtocolInputs::empty());
        // Going Home is a document swap, so the fetched files go with the
        // document that was reading them. The outstanding fetch, if any, is
        // dropped by `documents_changed`, which is where a document swap drops
        // one, rather than here and at each of the other openers.
        self.remote_files = None;
        self.documents_changed();
    }

    /// Open the shipped starting point `id` into the document it fills.
    ///
    /// **The second click.** It has to land on a rendered result, not on an
    /// instrument: the document is replaced with a *composed* dashboard or a
    /// *built* graph and its canvas is invalidated so the next frame rasters
    /// the new one. What the window then shows follows from the documents —
    /// see [`super::graph_takes_the_canvas`]. There is no editor in between, no path
    /// to type and no buffer to fill.
    ///
    /// It also records the id in the live layout, which is what lets a later
    /// launch restore this rather than show the front door again — the whole
    /// reason [`brightfield_workbench::SavedLayout::opened`] exists. Recording it also makes the
    /// layout dirty, so the debounce writes it.
    ///
    /// An id this build does not ship, or a fixture that will not load, is a
    /// build-time defect rather than a user's circumstance, and not worth
    /// taking a window down for — it logs for the headless tiers and raises
    /// a banner where a user is looking. The banner's id is composite over
    /// the start, so the same start failing again **replaces** its banner in
    /// place rather than stacking a second; a later success dismisses it.
    ///
    /// What it records beside the id — the name and the run state — is read
    /// off the document this call just opened, through
    /// [`Self::subject_name`] and [`Self::recorded_run_state`], and
    /// `what_open_start_records_is_what_the_opened_document_says` reads both
    /// back against the opened document itself.
    pub(super) fn open_start(&mut self, ctx: &egui::Context, id: &'static str) {
        self.telemetry
            .record(crate::telemetry::events::UsageEvent::StartTaken { start_id: id });
        self.record_telemetry_lake_for_start(id);
        // **The sources this start reads over the network go first, and they
        // go off the frame.** DuckDB binds a view over an `https://` Parquet
        // eagerly, so the composition below used to carry the whole download
        // inside one frame: the click that opens the only start reading real
        // published data was the one click that stopped the window answering.
        // `crate::remote` moves the bytes on a worker; the door keeps drawing,
        // the card the click landed on, where the door draws one, wears the
        // readout, and `draw` composes when they land — over a local file,
        // which is the engine doing exactly what it did before at local-file
        // speed.
        //
        // The start's own `spec:` is the whole of what is handed over:
        // `open_remote_start` derives the sources from it and `poll_fetch`
        // composes the same bytes, so there is no second value to disagree
        // with it.
        if let Some(spec) = crate::starts::find(id).and_then(|start| start.spec) {
            if self.open_remote_start(ctx, id, spec) {
                return;
            }
        }
        // A data start fetches the same way, the first time on this machine.
        if let Some(data) = crate::starts::find(id).and_then(|start| start.data.as_ref()) {
            if self.open_fetched_start(ctx, id, data) {
                return;
            }
        }
        // A Protocol start writes its folder and lands on it, running it on a
        // worker when it has not run.
        if let Some(protocol) = crate::starts::find(id).and_then(|start| start.protocol.as_ref()) {
            self.open_shipped_protocol(ctx, id, protocol);
            return;
        }
        let opened = match crate::starts::load_in_mode(id, self.mode) {
            Ok(opened) => opened,
            Err(e) => {
                self.refuse_start(ctx, id, &e);
                return;
            }
        };
        self.land_start(ctx, id, opened);
    }

    /// Open a shipped Protocol as the start `id`: write its folder to
    /// [`crate::starts::protocol_path`], and land on it. A folder that has run
    /// opens on its first panel beside its grid at once; one that has not is
    /// shown as its tiles while the embedded runner runs it on a worker, and
    /// opens on that panel when the run lands. A run that fails raises the
    /// start's banner, naming the network and the URL when a fetch failed,
    /// over the door, and leaves no database for the next open to trust.
    ///
    /// **Public, and taking the Protocol rather than reading it off `id`**,
    /// for the reason [`Self::open_fetched_start`] takes its data: a test
    /// hands in a Protocol of its own, such as one whose fetch points at a
    /// port on localhost with nothing listening.
    pub fn open_shipped_protocol(
        &mut self,
        ctx: &egui::Context,
        id: &'static str,
        protocol: &crate::starts::ShippedProtocol,
    ) {
        match crate::starts::write_protocol(protocol) {
            Ok(dir) => self.land_start(ctx, id, crate::starts::Opened::Panels(dir)),
            Err(e) => self.refuse_start(ctx, id, &e),
        }
    }

    /// Open a start whose `spec` reads a source over the network **without
    /// blocking the frame**: the bytes move on a worker and the window goes on
    /// drawing until they land. Answers whether it took the start.
    ///
    /// **Public, and taking the spec rather than reading it off `id`.** The
    /// spec is the whole input: [`crate::remote::remote_sources`] derives what
    /// to fetch from it and `poll_fetch` composes it, so what is fetched and
    /// what is drawn cannot be two different documents. It used to take a
    /// source list beside the id and read the spec back out of the id at
    /// composition time, and the two could disagree — which is exactly what
    /// `crates/brightfield-shell/tests/remote_start.rs` did: it handed a stub's
    /// URL with the shipped start's id, so the fetch went to localhost, the
    /// repoint matched nothing, and the composition bound the published lake on
    /// every run of a suite that must not leave the machine.
    ///
    /// So a caller substituting a spec is aiming the whole path at it, which is
    /// what those tests do now — a hermetic suite cannot fetch the real thing,
    /// because it would be green or red for reasons that have nothing to do
    /// with this repository.
    ///
    /// `false`, and nothing latched, for a spec that names no fetchable source
    /// — and for one that will not parse, because the caller's next move
    /// composes it and raises the parse error as the banner, which is the same
    /// message this would have raised from one fewer place.
    ///
    /// What `true` leaves behind is a window still on the front door, with
    /// [`Self::fetching_start`] naming this start and its gallery card reading
    /// [`crate::remote::Fetch::readout`] at its foot. The private `poll_fetch`,
    /// run at the head of [`MeridianApp::draw`] on each frame, is what finishes
    /// it.
    pub fn open_remote_start(&mut self, ctx: &egui::Context, id: &'static str, spec: &str) -> bool {
        let Ok(sources) = crate::remote::remote_sources(spec) else {
            return false;
        };
        if sources.is_empty() {
            return false;
        }
        self.latch_fetch(ctx, id, Landing::Compose(spec.to_string()), sources);
        true
    }

    /// Open a data start whose file is not on this machine yet **without
    /// blocking the frame**: the worker fetches [`FetchedData::url`], and the
    /// file is written from it and opened when it lands. Answers whether it
    /// took the start.
    ///
    /// `false`, with no fetch latched, when the file is already at
    /// [`crate::starts::dataset_path`]: the caller's next move is
    /// `starts::load`, which opens that file with no fetch, as a restored
    /// launch does.
    ///
    /// **Public, and taking the data rather than reading it off `id`**, for
    /// the reason [`Self::open_remote_start`] takes the spec: a test aims the
    /// whole path at a server on localhost by handing in data that names it,
    /// and what is fetched and what is written both come off that one value.
    ///
    /// [`FetchedData::url`]: crate::starts::FetchedData::url
    pub fn open_fetched_start(
        &mut self,
        ctx: &egui::Context,
        id: &'static str,
        data: &'static crate::starts::FetchedData,
    ) -> bool {
        if crate::starts::dataset_path(data).is_file() {
            return false;
        }
        self.latch_fetch(ctx, id, Landing::Write(data), vec![data.url.to_string()]);
        true
    }

    /// Latch a fetch of `sources` for the start `id`, to land as `then` —
    /// the one site that builds a [`PendingStart`]. The worker starts on the
    /// next frame, in `poll_fetch`.
    fn latch_fetch(
        &mut self,
        ctx: &egui::Context,
        id: &'static str,
        then: Landing,
        sources: Vec<String>,
    ) {
        // A second click on a card already fetching is not a second fetch. It
        // is the same click, and the readout is already saying so.
        if self.fetching.as_ref().is_some_and(|p| p.id == id) {
            return;
        }
        self.fetching = Some(PendingStart {
            id,
            then,
            sources,
            fetch: None,
        });
        ctx.request_repaint();
    }

    /// The sources this window is fetching, or is about to.
    ///
    /// What the click derived from the spec it resolved, which is what the
    /// worker will be given — read before the worker exists, so a test can hold
    /// the shipped start's click to the URL its shipped spec names without a
    /// connection.
    #[must_use]
    pub fn fetching_sources(&self) -> &[String] {
        self.fetching
            .as_ref()
            .map_or(&[], |pending| pending.sources.as_slice())
    }

    /// The start whose sources this window is fetching, if it is fetching.
    ///
    /// `None` both before a remote start is taken and after its bytes have
    /// landed — the state is the fetch, not the start, so a window holding an
    /// opened remote document answers `None` here.
    #[must_use]
    pub fn fetching_start(&self) -> Option<&'static str> {
        self.fetching.as_ref().map(|pending| pending.id)
    }

    /// Take the document a start loaded into this window, and record the pick.
    ///
    /// Split out of [`Self::open_start`] because a remote start lands here a
    /// frame or a hundred later, from [`Self::poll_fetch`], and the two must
    /// leave the window in the same state — a start that opened over a fetch
    /// is not a different kind of document, and
    /// `either_route_to_the_same_subject_leaves_the_same_window` is the claim
    /// that would quietly stop being true if there were two tails.
    fn land_start(&mut self, ctx: &egui::Context, id: &'static str, opened: crate::starts::Opened) {
        // A start is a new document, and a Protocol's panel tiles are the
        // outgoing one's, as is any start still waiting on its run, and the
        // model pane.
        self.tiles = None;
        self.panel_before_grid = None;
        self.model = None;
        self.landing = None;
        self.landing_reload = None;
        match opened {
            // A new chart document is a new set of things to say, and a
            // reason to stop saying the last one's.
            // `open_chart` drops whatever session was behind the outgoing
            // document; this one's goes on straight after, as the file-open
            // path does at [`MeridianApp::open_data_file`].
            crate::starts::Opened::Charts(chart) => {
                self.opening_surface = super::OpeningSurface::Default;
                self.casual_file_drop = false;
                self.open_chart(chart.composed);
                self.charts.doc.attach_live(chart.live);
                // After the swap, not before: `open_chart` drops the outgoing
                // session, and the outgoing session is the thing that was
                // reading the outgoing fetch's files. Assigning here is also
                // what deletes them — `Fetched` removes its directory on drop
                // — and assigning `None` for a local start is the same
                // sentence, which is why it is one line rather than an arm.
                self.remote_files = chart.fetched;
                self.documents_changed();
            }
            crate::starts::Opened::Protocol(inputs) => {
                self.opening_surface = super::OpeningSurface::Default;
                self.casual_file_drop = false;
                self.protocol.doc.open(*inputs);
                self.remote_files = None;
                self.documents_changed();
            }
            // A data file the start just wrote, opened through the picker's
            // own route — `Boot::data_file` over `crate::data_file::open`, and
            // then `adopt_boot`, which is the call `open_data_file` makes.
            // Both of this window's documents arrive together for a data file,
            // which is why this arm hands over a whole boot where the two
            // above replace one document; `adopt_boot` ends in
            // `documents_changed` itself, and in the `wire_columns` that has
            // to follow it, so this arm does not repeat the call its siblings
            // make.
            //
            // A refusal here is the same refusal `open_data_file` raises for a
            // file that will not read, reported as this start's banner: the
            // window stays up on whatever it was showing.
            crate::starts::Opened::File(path) => {
                let boot = match Boot::data_file_in_mode(&path.to_string_lossy(), self.mode) {
                    Ok(boot) => boot,
                    Err(e) => {
                        self.refuse_start(ctx, id, &e);
                        return;
                    }
                };
                self.adopt_boot(boot);
            }
            crate::starts::Opened::Panels(dir) => {
                if !self.land_panels(ctx, id, &dir) {
                    return;
                }
            }
        }
        self.record_landed(ctx, id);
    }

    /// Install the tiles of the shipped Protocol folder `dir` and open its
    /// first panel beside its grid, running it first when it has not run.
    /// Answers whether the start has landed now; `false` when it was
    /// refused, with its banner up, when its run is under way, which
    /// `poll_run` lands through [`Self::landing`], and when its panel did not
    /// open, which leaves the tiles saying why.
    fn land_panels(
        &mut self,
        ctx: &egui::Context,
        id: &'static str,
        dir: &std::path::Path,
    ) -> bool {
        // A click on a start whose folder this window is still running, by
        // an earlier click or by the tiles' own Run: the database is that
        // run's, so it is neither checked nor opened. The tiles say the folder
        // has not run, and the landing waits on the run already going, which
        // is now a shipped start's run.
        if let Some(pending) = self
            .running
            .iter_mut()
            .find(|pending| pending.run.dir() == dir)
        {
            pending.shipped = true;
            self.adopt_unrun_panels(id, dir);
            self.landing = Some(PendingLanding {
                id,
                dir: dir.to_path_buf(),
            });
            return false;
        }
        if crate::starts::needs_run(dir) {
            // No run of the folder has finished, so its database is not opened, whether or not
            // one is under way: another Brightfield process can begin one at any moment, and a
            // read here would contend with it. This window's run waits for that one if so, and
            // lands on what it made.
            self.adopt_unrun_panels(id, dir);
            return self.begin_first_landing(ctx, id, dir.to_path_buf());
        }
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        let boot = match Boot::open_in_mode(
            &manifest.to_string_lossy(),
            self.protocol.doc.model.flow(),
            None,
            self.mode,
        ) {
            Ok(boot) => boot,
            Err(e) => {
                self.refuse_start(ctx, id, &e);
                return false;
            }
        };
        self.adopt_boot(boot);
        self.restore_grid_view(id);
        let Some(tiles) = self.tiles.as_ref() else {
            self.back_to_the_door();
            self.refuse_start(
                ctx,
                id,
                &format!("{} did not open for its panels", dir.display()),
            );
            return false;
        };
        if tiles.panels().is_some() {
            self.dismiss_start_banner(id);
            // Landed only when the panel opened: a panel that cannot draw
            // leaves the tiles saying why, and a start recorded as opened
            // would be restored on a panel that never opened.
            if self.open_panel_with_grid_sync(0) {
                self.apply_rail_defaults();
                return true;
            }
            return false;
        }
        let not_run = matches!(
            tiles.problem(),
            Some(crate::protocol_panels::OpenProblem::NotRun { .. })
        );
        if !not_run {
            // A problem a run would not answer, such as a database another
            // process holds: the tiles say it, and retry when it can clear.
            return true;
        }
        let tiles_dir = tiles.dir().to_path_buf();
        self.begin_first_landing(ctx, id, tiles_dir)
    }

    /// Hold the tiles of the shipped Protocol folder `dir`, saying it has not run, without
    /// opening its database: for a folder a run is writing.
    fn adopt_unrun_panels(&mut self, id: &'static str, dir: &std::path::Path) {
        let flow = self.protocol.doc.model.flow();
        self.adopt_boot(Boot {
            panels_problem: Some((
                dir.to_path_buf(),
                crate::protocol_panels::OpenProblem::NotRun {
                    dir: dir.to_path_buf(),
                },
            )),
            protocol: agent_protocol_inputs(dir),
            flow,
            ..Boot::empty()
        });
        self.restore_grid_view(id);
    }

    /// Start the first run of the shipped Protocol whose tiles this window holds, in `tiles_dir`,
    /// for `poll_run` to land. Answers `false`, as [`Self::land_panels`] does for a start that
    /// has not landed yet.
    fn begin_first_landing(
        &mut self,
        ctx: &egui::Context,
        id: &'static str,
        tiles_dir: PathBuf,
    ) -> bool {
        if !self.run_panels_as(ctx, super::asset_gate::RunKind::FirstPanel) {
            // `run_panel_protocol` raised its own banner saying why, and it
            // stays up over the door.
            self.back_to_the_door();
            return false;
        }
        if let Some(pending) = self
            .running
            .iter_mut()
            .find(|pending| pending.run.dir() == tiles_dir)
        {
            pending.shipped = true;
        }
        self.landing = Some(PendingLanding { id, dir: tiles_dir });
        false
    }

    /// Empty both documents and the tiles, which is the front door: where a
    /// shipped Protocol start that could not run leaves the window.
    pub(super) fn back_to_the_door(&mut self) {
        self.tiles = None;
        self.panel_before_grid = None;
        self.model = None;
        self.landing = None;
        self.landing_reload = None;
        self.reset_grid_view();
        self.open_chart(Composed::empty());
        self.protocol.doc.open(ProtocolInputs::empty());
        self.remote_files = None;
        self.documents_changed_within();
    }

    /// Take down the banner an earlier failed attempt at the start `id`
    /// raised. Called once the start's folder has opened or its run has
    /// settled, whether or not its panel then opens, since what the banner
    /// said went wrong did not happen this time.
    pub(super) fn dismiss_start_banner(&mut self, id: &'static str) {
        self.notifications
            .dismiss(NotificationId::composite("open-start", id));
    }

    /// Record a start that has landed: its banner dismissed, the layout's
    /// `opened` and the door's row for it, the toast and the window's title.
    /// The tail of [`Self::land_start`], and of `poll_run` for a Protocol start
    /// whose run landed later.
    pub(super) fn record_landed(&mut self, ctx: &egui::Context, id: &'static str) {
        self.dismiss_start_banner(id);
        self.layout.live_mut().reopen_start(id);
        // …and remembered as a Protocol, which is the other half: `opened` is
        // what the next launch restores, and this is what the door lists. The
        // name and the run state are read off **this window** rather than off
        // the start — a start's label is a verb for a button, its run state is
        // not a property of a start at all, and the row the door draws is a
        // row for the Protocol the window is.
        let name = self.subject_name();
        let run = self.recorded_run_state();
        self.restore_grid_view(id);
        self.layout
            .live_mut()
            .remember(brightfield_workbench::Recent {
                id: id.to_string(),
                name,
                run,
                grid_sort: self.grid_sort,
                opened_at: now_secs(),
            });
        self.toasts.push(Toast::new(
            Severity::Success,
            format!("Opened {}", self.title()),
        ));
        self.retitle(ctx);
        ctx.request_repaint();
    }

    /// Raise the banner a start that will not open gets, over a window that
    /// stays up.
    ///
    /// One site for both refusals — a build-time defect in a bundled fixture,
    /// and a fetch that could not reach what it was told to read — because the
    /// second is the first's replacement for the remote start: what the eager
    /// bind used to say, naming the network and the URL, is what
    /// [`crate::remote`] says now, and it has to arrive as the same banner or
    /// the offline answer would have changed shape when the work moved off the
    /// frame.
    ///
    /// The banner's id is composite over the start, so the same start failing
    /// again replaces its banner rather than stacking a second.
    pub(super) fn refuse_start(&mut self, ctx: &egui::Context, id: &'static str, why: &str) {
        eprintln!("could not open {id}: {why}");
        self.notifications.raise(
            Notification::new(
                NotificationId::composite("open-start", id),
                Severity::Error,
                "Could not open the starting point",
            )
            .body(format!("{id}: {why}")),
        );
        ctx.request_repaint();
    }

    /// Ask this frame's outstanding fetch whether it has finished, and open
    /// the start when it has.
    ///
    /// Called at the head of [`MeridianApp::draw`], on each frame, which is
    /// what makes the fetch a thing the window checks rather than a thing it
    /// waits for.
    /// The composition happens **here**, on the UI thread, over the local files
    /// the worker wrote: `crate::pipeline`'s session holds a `duckdb::Connection`
    /// beside statements borrowed from it, so it is not a value a worker could
    /// have built and sent over.
    pub(super) fn poll_fetch(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.fetching.as_mut() else {
            return;
        };
        // The worker starts here rather than in the click — see
        // [`PendingStart`] — so the first frame after the click is also the
        // first frame with a readout to draw.
        let fetch = pending.fetch.get_or_insert_with(|| {
            let repaint = ctx.clone();
            crate::remote::Fetch::begin(pending.sources.clone(), move || repaint.request_repaint())
        });
        let Some(result) = fetch.take() else {
            return;
        };
        let id = pending.id;
        // **What the fetch was for**, taken off the latch rather than read
        // back out of the id. Reading the spec back is what let the tests
        // fetch a stub and compose the published lake: the fetched map is
        // keyed on the URLs the fetch was given, so composing a spec that
        // names a different one repoints nothing and the engine binds the
        // network.
        let Some(PendingStart { then, .. }) = self.fetching.take() else {
            return;
        };
        let opened = result.and_then(|files| match then {
            Landing::Compose(spec) => crate::starts::compose_in_mode(&spec, Some(files), self.mode),
            // The archive is unpacked here, on the UI thread, over the file
            // the worker wrote; the fetched copy is dropped, directory and
            // all, once the data file is written.
            Landing::Write(data) => {
                crate::starts::write_fetched(data, &files).map(crate::starts::Opened::File)
            }
        });
        match opened {
            Ok(opened) => self.land_start(ctx, id, opened),
            Err(e) => self.refuse_start(ctx, id, &e),
        }
    }

    /// **Take a `brightfield://open?url=<address>` link**: check it, and start downloading the
    /// archive it names on a worker, which unpacks it into the Protocols folder. A link that is
    /// refused says why in a banner titled for a link, and nothing is fetched. While one download
    /// runs, another link is refused rather than started beside it.
    pub(super) fn begin_link(&mut self, ctx: &egui::Context, link: &str) {
        let banner = NotificationId::new("open-data-file");
        if self.refuse_while_archive_job_runs(ctx, link, "link", LINK_NOTICE_TITLE) {
            return;
        }
        let address = match crate::protocol_archive::check_link_with(link, self.archive_hosts) {
            Ok(address) => address,
            Err(why) => {
                self.telemetry
                    .record(crate::telemetry::events::UsageEvent::FileOpenFailed {
                        format: crate::telemetry::events::FileFormat::Zip,
                        failure_kind:
                            crate::telemetry::events::FileOpenFailureKind::classify_message(&why),
                    });
                eprintln!("could not open {link}: {why}");
                self.notifications
                    .raise(Notification::new(banner, Severity::Error, LINK_NOTICE_TITLE).body(why));
                ctx.request_repaint();
                return;
            }
        };
        if self.hold_for_protocols_folder(ctx, ProtocolsFolderThen::Link(link.to_string())) {
            return;
        }
        self.notifications.dismiss(banner);
        let wake = ctx.clone();
        self.downloading = Some(ArchiveJob {
            job: crate::protocol_archive::Download::begin(
                address,
                self.archive_hosts,
                crate::protocols_dir::root(),
                move || wake.request_repaint(),
            ),
            others: 0,
        });
        self.say_downloading();
        ctx.request_repaint();
    }

    /// **Start unpacking the Protocol archive at `archive`**, chosen on this Mac by `⌘O`, a drop
    /// or the picker, on a worker, as a link's archive is, so an archive near the size limit does
    /// not hold the window. A banner names it while it unpacks, and it opens once it lands
    /// ([`Self::poll_download`]). `others` counts the files handed over with it, which are not
    /// opened. While another archive is downloading or unpacking, it is refused with a banner.
    pub(super) fn begin_archive(
        &mut self,
        ctx: &egui::Context,
        archive: &std::path::Path,
        others: usize,
    ) {
        let named = archive.to_string_lossy();
        if self.refuse_while_archive_job_runs(ctx, &named, "archive", ARCHIVE_NOTICE_TITLE) {
            return;
        }
        if self.hold_for_protocols_folder(
            ctx,
            ProtocolsFolderThen::Archive(archive.to_path_buf(), others),
        ) {
            return;
        }
        self.notifications
            .dismiss(NotificationId::new("open-data-file"));
        self.notifications
            .dismiss(NotificationId::new(REST_NOT_OPENED_BANNER));
        let wake = ctx.clone();
        self.downloading = Some(ArchiveJob {
            job: crate::protocol_archive::Download::unpack_local_after(
                archive.to_path_buf(),
                crate::protocols_dir::root(),
                self.archive_gate.clone(),
                move || wake.request_repaint(),
            ),
            others,
        });
        self.say_downloading();
        ctx.request_repaint();
    }

    /// Refuse to open `what`, a `kind` ("link" or "archive"), while another Protocol archive is
    /// downloading or unpacking, raising a banner titled `title` that says which. Answers whether
    /// it was refused.
    fn refuse_while_archive_job_runs(
        &mut self,
        ctx: &egui::Context,
        what: &str,
        kind: &str,
        title: &'static str,
    ) -> bool {
        let Some(running) = &self.downloading else {
            return false;
        };
        let doing = match running.job.source() {
            crate::protocol_archive::Source::Link(address) => format!("downloading {address}"),
            crate::protocol_archive::Source::Local(archive) => {
                format!("unpacking {}", display_name(archive))
            }
        };
        let why = format!(
            "Brightfield is still {doing}. Open the {kind} again once that Protocol has opened."
        );
        eprintln!("could not open {what}: {why}");
        self.notifications.raise(
            Notification::new(
                NotificationId::new("open-data-file"),
                Severity::Warning,
                title,
            )
            .body(why),
        );
        ctx.request_repaint();
        true
    }

    /// Raise, or bring up to date, the banner a link's download shows while it runs.
    fn say_downloading(&mut self) {
        let Some(running) = &self.downloading else {
            return;
        };
        let download = &running.job;
        let address = match download.source() {
            crate::protocol_archive::Source::Link(address) => address,
            crate::protocol_archive::Source::Local(archive) => {
                let name = display_name(archive);
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(DOWNLOAD_BANNER),
                        Severity::Info,
                        format!("Unpacking {name}"),
                    )
                    .body(format!(
                        "{name} opens once it is unpacked into the Protocols folder."
                    )),
                );
                return;
            }
        };
        let name = address
            .path_segments()
            .and_then(|mut s| s.next_back().map(str::to_string))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| address.to_string());
        let host = address.host_str().unwrap_or_default().to_string();
        let readout = download.readout();
        self.notifications.raise(
            Notification::new(
                NotificationId::new(DOWNLOAD_BANNER),
                Severity::Info,
                format!("Downloading {name}"),
            )
            .body(format!("From {host}, {readout}")),
        );
    }

    /// **Take an archive job once it answers**: the Protocol it unpacked opens, restricted
    /// unless a folder above it is trusted, with the close question first over a draft, and where
    /// it came from noted for the band: a link's host, or the archive's name. An archive handed
    /// over with other files then says the rest were not opened. A job that failed says why,
    /// under the link's title or the archive's. Called once a frame; while a download runs it
    /// brings the banner's readout up to date.
    pub(super) fn poll_download(&mut self, ctx: &egui::Context) {
        let Some(running) = self.downloading.as_mut() else {
            return;
        };
        let Some(result) = running.job.take() else {
            self.say_downloading();
            return;
        };
        let source = running.job.source().clone();
        let others = running.others;
        self.downloading = None;
        self.notifications
            .dismiss(NotificationId::new(DOWNLOAD_BANNER));
        let (origin, named, title) = match &source {
            crate::protocol_archive::Source::Link(address) => (
                address.host_str().unwrap_or_default().to_string(),
                address.to_string(),
                LINK_NOTICE_TITLE,
            ),
            crate::protocol_archive::Source::Local(archive) => (
                format!("the archive {}", display_name(archive)),
                archive.display().to_string(),
                ARCHIVE_NOTICE_TITLE,
            ),
        };
        match result {
            Ok(dir) => {
                if let Err(e) = crate::trust::Store::current().note_origin(&dir, &origin) {
                    eprintln!(
                        "warning: {}: where it came from was not noted: {e}",
                        dir.display()
                    );
                }
                if let (crate::protocol_archive::Source::Local(archive), 1..) = (&source, others) {
                    self.rest_not_opened.push((
                        dir.clone(),
                        format!(
                            "{} is a Protocol archive, so it opened on its own",
                            display_name(archive)
                        ),
                        others,
                    ));
                }
                self.take_or_ask(ctx, crate::open_queue::OpenRequest::Path(dir));
            }
            Err(why) => {
                eprintln!("could not open {named}: {why}");
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new("open-data-file"),
                        Severity::Error,
                        title,
                    )
                    .body(why),
                );
            }
        }
        ctx.request_repaint();
    }

    /// Raise the banner that says only the Protocol was opened: `what` says which opened and why,
    /// and `others` counts the files handed over with it. With none, the one file handed over
    /// sat in the Protocol's folder, and the banner says how to open that file by itself.
    pub(super) fn say_rest_not_opened(&mut self, what: &str, others: usize) {
        if others == 0 {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(REST_NOT_OPENED_BANNER),
                    Severity::Info,
                    "The file's Protocol was opened",
                )
                .body(format!(
                    "{what}. To open the file by itself, move it out of that folder first."
                )),
            );
            return;
        }
        let were = if others == 1 { "was" } else { "were" };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(REST_NOT_OPENED_BANNER),
                Severity::Warning,
                "Only the Protocol was opened",
            )
            .body(format!(
                "{what}; the other {others} {were} not opened. Open them by themselves to make a \
                 Protocol of them."
            )),
        );
    }

    /// Whether a link's archive is downloading: a test hook.
    #[must_use]
    pub fn is_downloading(&self) -> bool {
        self.downloading
            .as_ref()
            .is_some_and(|r| r.job.address().is_some())
    }

    /// This window starting each local archive's unpack only once `gate` can be locked, so a test
    /// can hold one while it draws frames.
    #[must_use]
    pub fn unpacking_archives_after(mut self, gate: std::sync::Arc<std::sync::Mutex<()>>) -> Self {
        self.archive_gate = Some(gate);
        self
    }

    /// Whether a Protocol archive chosen on this Mac is unpacking: a test hook.
    #[must_use]
    pub fn is_unpacking_archive(&self) -> bool {
        self.downloading
            .as_ref()
            .is_some_and(|r| r.job.address().is_none())
    }

    /// This window checking a link's address, and each address it redirects to, with `allowed`,
    /// so a test can serve an archive from this Mac.
    #[must_use]
    pub fn fetching_archives_with(mut self, allowed: crate::protocol_archive::Allowed) -> Self {
        self.archive_hosts = allowed;
        self
    }
}

//! The open Protocol's sources: the sources browser, New Protocol and the
//! empty Protocol it makes, adding dropped or chosen files and folders as
//! sources, and selecting a source on the spine.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use super::protocol_folder::{Move, NOT_FOLLOWED_BANNER, OPEN_WRITING};
use super::{
    consume_token, display_name, AfterOpen, Boot, BrowserOverlay, MeridianApp, NewProtocolPlace,
    NewProtocolSheet, OneSourceOpenKind, OneSourceRead, OpenRead, Overlay, ProtocolOpenTelemetry,
    ProtocolsFolderThen, NEW_PROTOCOL, NEW_PROTOCOL_ROOT,
};

/// The banner that says sources were not added to the Protocol open, because Brightfield did not
/// make it.
pub const ADD_SOURCE_REFUSED_BANNER: &str = "add-source-refused";

/// What that banner says.
pub const ADD_SOURCE_REFUSED: &str = "You can only add sources to a Protocol made in Brightfield. \
     Open a file on its own to start a new Protocol.";

/// The banner that says a Protocol New Protocol made kept its Untitled name, as its first
/// sources could not rename it after themselves.
pub const NOT_NAMED_BANNER: &str = "add-source-not-named";

/// The banner that says New Protocol could not make the Protocol, and why.
pub const NEW_PROTOCOL_BANNER: &str = "new-protocol";

/// The banner that says the files dropped onto an open Protocol beside a Protocol were not added.
/// It is raised with the drop, before any close question is answered, so it says nothing of the
/// dropped Protocol having opened.
pub const DROP_REST_NOT_ADDED_BANNER: &str = "drop-rest-not-added";

/// What it says.
pub const DROP_REST_NOT_ADDED_TITLE: &str = "Only the Protocol was opened";

/// The banner that says sources were added to the open Protocol without its canvas showing them.
const ADDED_NOT_SHOWN_BANNER: &str = "added-not-shown";

/// An add of sources as it was asked for, carried to where it lands.
pub(super) struct AddAsked {
    /// What was given to add.
    paths: Vec<PathBuf>,
    /// Whether the sources browser asked, whose canvas has offered a folder's joins already.
    from_browser: bool,
    /// What is added, as the window names it: `runways.csv`, or `runways.csv and 2 more`.
    what: String,
    /// The Protocol's folder before the add, which the first sources may rename.
    was: PathBuf,
    /// The same folder with its links resolved.
    canonical: Option<PathBuf>,
    /// Whether the window held unsaved work as the add began, which the analyst has by then
    /// agreed to drop.
    drops_draft: bool,
    /// How the sources arrived.
    how: crate::telemetry::events::OpenHow,
}

/// An add that has run, ready for the window to take ([`MeridianApp::land_added`]).
pub(super) struct AddedRead {
    asked: AddAsked,
    added: Result<AddedProtocol, String>,
}

impl AddedRead {
    /// The Protocol's folder now, when the sources were added.
    pub(super) fn dir(&self) -> Option<&Path> {
        self.added.as_ref().ok().map(|a| a.protocol.dir.as_path())
    }
}

/// The Protocol with its sources added.
struct AddedProtocol {
    protocol: crate::own_files::OwnProtocol,
    added: crate::own_files::Added,
    /// What its canvas shows now, or why that could not be read.
    canvas: Result<AddedCanvas, String>,
}

/// What a Protocol's canvas shows once sources are added.
enum AddedCanvas {
    /// One source: its grid and dashboard.
    OneTable(Box<OneSourceRead>),
    /// Several: the model.
    Model(Box<crate::model_pane::ModelPane>),
}

/// Add what `paths` hold to `protocol` and read what its canvas then shows: the part of an add
/// that needs no window. Paths the window has `written` for the add go again when it fails, from
/// the folder as it is then named.
fn add_and_open(
    mut protocol: crate::own_files::OwnProtocol,
    paths: &[PathBuf],
    joins: &[crate::own_files::AcceptedJoin],
    runner: crate::run::Runner,
    mode: crate::design::Mode,
    now_in: &std::sync::OnceLock<PathBuf>,
    written: bool,
) -> Result<AddedProtocol, String> {
    let discoverer = crate::discovery::Dovetail::new(&runner);
    let added =
        crate::own_files::add_sources_with(&mut protocol, paths, joins, &runner, &discoverer);
    if written && added.is_err() {
        for name in paths.iter().filter_map(|path| path.file_name()) {
            let _ = std::fs::remove_file(protocol.dir.join(name));
        }
    }
    let added = added?;
    let _ = now_in.set(protocol.dir.clone());
    let canvas = if protocol.sources.tables.len() > 1 {
        crate::model_pane::ModelPane::open(protocol.clone(), runner)
            .map(|pane| AddedCanvas::Model(Box::new(pane)))
    } else {
        crate::data_file::open_one_table_in_mode(&protocol, mode)
            .and_then(|opened| Boot::of_one_source(opened, protocol.clone(), None, mode))
            .map(|read| AddedCanvas::OneTable(Box::new(read)))
    };
    Ok(AddedProtocol {
        protocol,
        added,
        canvas,
    })
}

impl MeridianApp {
    /// The Protocol New Protocol made, while it has no source.
    #[must_use]
    pub fn empty_protocol(&self) -> Option<&crate::own_files::OwnProtocol> {
        self.empty_protocol.as_ref()
    }

    /// Whether the open Protocol asks for the sources browser, as one New Protocol has just made
    /// does: the browser opens over its empty canvas, which says how to add a source once the
    /// browser is closed ([`Self::empty_canvas_said`]).
    #[must_use]
    pub fn browser_requested(&self) -> bool {
        self.browser_requested
    }

    /// The sources browser, while it is open: a test hook.
    #[must_use]
    pub fn sources_browser(&self) -> Option<&crate::sources_browser_view::Sheet> {
        match &self.overlay {
            Some(Overlay::SourcesBrowser(open)) => Some(&open.sheet),
            _ => None,
        }
    }

    /// This window reading the sources browser's previews with `read` and `propose`, so a test
    /// can hold a read or name the joins a folder is proposed.
    #[must_use]
    pub fn previewing_sources_with(
        mut self,
        read: crate::sources_browser_view::ReadPage,
        propose: crate::sources_browser_view::ProposeJoins,
    ) -> Self {
        self.browser_previews = Some((read, propose));
        self
    }

    /// The reads the sources browser's previews take: the test's when one named them, else a
    /// file's first page read with DuckDB and a folder's joins proposed by dovetail, run by this
    /// window's runner.
    fn browser_previews(&self) -> crate::sources_browser_view::Previews {
        use crate::sources_browser_view::{propose_joins, read_first_page, Previews};
        let sink = std::sync::Arc::clone(&self.sources_preview_workers);
        if let Some((read, propose)) = &self.browser_previews {
            return Previews::new(std::sync::Arc::clone(read), std::sync::Arc::clone(propose))
                .tracking_workers_in(sink);
        }
        let runner = self.runner.clone().or_else(crate::run::Runner::this_binary);
        Previews::new(
            std::sync::Arc::new(read_first_page),
            std::sync::Arc::new(move |folder: &std::path::Path| match &runner {
                Some(runner) => propose_joins(folder, runner),
                None => Err("Brightfield's engine is not available in this window.".to_string()),
            }),
        )
        .tracking_workers_in(sink)
    }

    /// The Protocol the window holds that sources can be added to: one Brightfield made, with no
    /// sources yet, one source, or a model of several.
    pub(super) fn protocol_taking_sources(&self) -> Option<&crate::own_files::OwnProtocol> {
        self.empty_protocol
            .as_ref()
            .or(self.own_protocol.as_ref())
            .or_else(|| self.model.as_ref().map(|m| &m.doc.protocol))
    }

    /// **Open the sources browser over the Protocol the window holds**, on its first source in
    /// that source's folder, or on the home folder for a Protocol with no sources yet, as `A`, the
    /// palette and the empty canvas's Add source… do. Over a Protocol Brightfield did not make, a
    /// banner says sources are added only to its own, and the browser stays closed.
    pub fn open_sources_browser(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            return;
        }
        let Some(protocol) = self.protocol_taking_sources() else {
            self.say_sources_refused(ctx);
            return;
        };
        let first = protocol.sources.tables.first().map(|t| t.file.clone());
        self.show_sources_browser(ctx, first.as_deref(), None);
    }

    /// Put the sources browser over the window, on `at` in its folder with it under the cursor,
    /// or on the home folder. With `joins_of`, `at` is a folder the open Protocol was just made of
    /// or given, and its canvas shows those joins from the Protocol's model, each as proposed,
    /// and holds the keys. When the browser cannot show that folder, since the one it sits in
    /// cannot be listed, it stays closed: it would cover the model with an empty list and none of
    /// the joins (`a_folder_whose_parent_cannot_be_listed_lands_on_the_model`).
    fn show_sources_browser(
        &mut self,
        ctx: &egui::Context,
        at: Option<&std::path::Path>,
        joins_of: Option<Vec<crate::sources_browser::ProposedJoin>>,
    ) {
        use crate::sources_browser::{Browser, Disk, Pane};
        let browser = Browser::open_at(at, &Disk);
        let mut sheet = crate::sources_browser_view::Sheet::new(browser, self.browser_previews());
        let mut made_of = None;
        if let (Some(folder), Some(joins)) = (at, joins_of) {
            let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
            sheet.previews_mut().know_joins(&folder, joins.clone());
            let b = &mut sheet.browser;
            b.set_joins(&folder, joins);
            if b.canvas_joins().is_empty() {
                return;
            }
            b.focus = Pane::Canvas;
            made_of = Some(folder);
        }
        self.overlay = Some(Overlay::SourcesBrowser(Box::new(BrowserOverlay {
            sheet,
            made_of,
        })));
        ctx.request_repaint();
    }

    /// **Open the browser on `folder`'s canvas when dovetail proposes joins between its tables**,
    /// once `folder` is among the open Protocol's sources: by every way in, a folder with a
    /// proposed join is shown so its joins are accepted before the analyst works on the model
    /// (`a_folder_with_a_proposed_join_opens_the_browser_on_it_before_adding`). The joins shown
    /// are the model's between two tables read from the folder that are still dovetail's, not yet
    /// decided by the analyst. A folder of one table, or whose tables dovetail proposes no join
    /// between, leaves the browser closed: a join from one of its tables to a table the Protocol
    /// had before stays a proposal on the model, as a file's join does
    /// (`a_folder_of_one_table_dropped_on_an_open_protocol_is_added_at_once`). So does a folder
    /// the browser cannot show, as a dropped folder is under App Sandbox when the one it sits in
    /// has not been granted: its joins wait on the model.
    pub(super) fn offer_folder_joins(&mut self, ctx: &egui::Context, folder: &std::path::Path) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
        let tables: BTreeSet<&str> = model
            .doc
            .protocol
            .sources
            .tables
            .iter()
            .filter(|t| t.file.starts_with(&folder))
            .map(|t| t.name.as_str())
            .collect();
        let joins: Vec<crate::sources_browser::ProposedJoin> = model
            .doc
            .model
            .relationships
            .iter()
            .filter(|r| r.meta.decided_by != brightfield_ossie::DecidedBy::Analyst)
            .filter(|r| tables.contains(r.from.as_str()) && tables.contains(r.to.as_str()))
            .filter_map(
                |r| match (r.from_columns.as_slice(), r.to_columns.as_slice()) {
                    ([from], [to]) => Some(crate::sources_browser::ProposedJoin::new(
                        (&r.from, from),
                        (&r.to, to),
                    )),
                    _ => None,
                },
            )
            .collect();
        if joins.is_empty() {
            return;
        }
        self.show_sources_browser(ctx, Some(&folder), Some(joins));
    }

    /// **What the browser's add asks of the window.** A folder the Protocol was just made of or
    /// given is among its sources already, so its joins ticked on the canvas are kept in the
    /// model, as the model pane's Keep keeps one, and those left unticked stay dovetail's
    /// proposals, as the canvas showed them. Everything else is added to the Protocol with the
    /// joins accepted, through the open queue, so a draft is asked about first as before any add.
    pub(super) fn browser_adds(
        &mut self,
        ctx: &egui::Context,
        mut paths: Vec<PathBuf>,
        mut joins: Vec<crate::own_files::AcceptedJoin>,
        made_of: Option<PathBuf>,
    ) {
        if let Some(folder) = made_of.filter(|f| paths.contains(f)) {
            paths.retain(|p| *p != folder);
            for join in std::mem::take(&mut joins) {
                let name = self.model.as_ref().and_then(|m| {
                    m.doc
                        .model
                        .relationships
                        .iter()
                        .find(|r| {
                            let one = |c: &String| vec![c.clone()];
                            (r.from == join.left.0
                                && r.to == join.right.0
                                && r.from_columns == one(&join.left.1)
                                && r.to_columns == one(&join.right.1))
                                || (r.from == join.right.0
                                    && r.to == join.left.0
                                    && r.from_columns == one(&join.right.1)
                                    && r.to_columns == one(&join.left.1))
                        })
                        .filter(|r| r.meta.decided_by != brightfield_ossie::DecidedBy::Analyst)
                        .map(|r| r.name.clone())
                });
                if let Some(name) = name {
                    self.perform_model_action(ctx, crate::model_inspector::ModelAction::Keep(name));
                }
            }
        }
        if !paths.is_empty() {
            self.open_queue
                .push(crate::open_queue::OpenRequest::AddJoined(paths, joins));
        }
        ctx.request_repaint();
    }

    /// Whether `A` opens the sources browser where the keys are, away from the spine and the
    /// graph, which answer it themselves: over a Protocol that takes sources, with the keys on its
    /// canvas, or in its grid while the Protocol has no other table. A grid's `A` is Append
    /// rows', which needs that second table and would say to add one. The model's `A` is Add
    /// join's.
    ///
    /// The key and the ribbon's keycaps both read this.
    #[must_use]
    pub fn add_sources_takes_the_key(&self) -> bool {
        use brightfield_keys::{Condition, DispatchContext, Need};
        if self.front_door_is_live()
            || self.protocol_taking_sources().is_none()
            || self.model.as_ref().is_some_and(super::ModelDoc::shown)
        {
            return false;
        }
        match self.dispatch_context() {
            DispatchContext::CanvasFocused => true,
            DispatchContext::GridFocused => !self
                .situation()
                .meets(Need::Condition(Condition::AnotherTable)),
            _ => false,
        }
    }

    /// `groups` as [`crate::ribbon::ribbon_views`] reads them for what the window holds, with `A`
    /// shown on Add sources, and not on Append rows, where it opens the sources browser
    /// ([`Self::add_sources_takes_the_key`]).
    #[must_use]
    pub fn ribbon_views_here(
        &self,
        groups: &[Vec<brightfield_keys::ribbon::RibbonEntry>],
    ) -> Vec<Vec<crate::ribbon::CommandView>> {
        let platform = brightfield_keys::KeyPlatform::host();
        let mut views = crate::ribbon::ribbon_views(
            groups,
            &self.situation(),
            self.dispatch_context(),
            platform,
        );
        if let Some(token) = self
            .browser_binding
            .filter(|_| self.add_sources_takes_the_key())
        {
            let keycap = brightfield_keys::keys_label(token, platform);
            for view in views.iter_mut().flatten() {
                if view.longname == crate::protocol::OPEN_SOURCES_BROWSER {
                    view.keycap = Some(keycap.clone());
                } else if view.keycap.as_ref() == Some(&keycap) {
                    view.keycap = None;
                }
            }
        }
        views
    }

    /// `A` where [`Self::add_sources_takes_the_key`] says it opens the sources browser, and over a
    /// Protocol with no sources, whose canvas has no spine to answer it, while no overlay or text
    /// field holds the keys. Read ahead of the grid's own keys.
    pub(super) fn browser_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || !(self.empty_protocol.is_some() || self.add_sources_takes_the_key())
        {
            return;
        }
        if self.browser_binding.is_some_and(|t| consume_token(ctx, t)) {
            self.answered(crate::protocol::OPEN_SOURCES_BROWSER);
            self.open_sources_browser(ctx);
        }
    }

    /// The places the New Protocol sheet offers, in order, while it is open.
    #[must_use]
    pub fn new_protocol_places(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(Overlay::NewProtocol(sheet)) => {
                Some(sheet.places.iter().map(|p| p.label().to_string()).collect())
            }
            _ => None,
        }
    }

    /// Which of the New Protocol sheet's places is chosen, while it is open.
    #[must_use]
    pub fn new_protocol_selected(&self) -> Option<usize> {
        match &self.overlay {
            Some(Overlay::NewProtocol(sheet)) => Some(sheet.selected),
            _ => None,
        }
    }

    /// Where the New Protocol sheet drew its place `at` on the last frame.
    #[must_use]
    pub fn new_protocol_place_rect(&self, at: usize) -> Option<egui::Rect> {
        match &self.overlay {
            Some(Overlay::NewProtocol(sheet)) => sheet.rows.get(at).copied(),
            _ => None,
        }
    }

    /// **New Protocol**: ask where to make it, in a sheet listing the Protocols folder, chosen to
    /// begin with, the groups in it, and Other… for any folder.
    ///
    /// In the managed edition before a Protocols folder is granted, the panel asks for it first,
    /// after the frame, and the sheet opens once it is granted.
    pub fn ask_new_protocol(&mut self) {
        let Some(root) = crate::protocols_dir::granted_root() else {
            if self.can_ask_protocols_folder() {
                // An ask that stands already asks for the folder, and New Protocol is tried again
                // once it is answered.
                if self.protocols_folder_ask.is_some() {
                    self.raise_protocols_folder_waiting();
                } else {
                    self.yield_default_app_for_folder_panel();
                    self.protocols_folder_ask = Some(ProtocolsFolderThen::NewProtocol);
                }
            }
            return;
        };
        let mut places = vec![NewProtocolPlace::Folder {
            name: NEW_PROTOCOL_ROOT.to_string(),
            dir: root.clone(),
        }];
        for node in crate::door_tree::read(&root) {
            if let crate::door_tree::Node::Group { name, .. } = node {
                let dir = root.join(&name);
                places.push(NewProtocolPlace::Folder { name, dir });
            }
        }
        places.push(NewProtocolPlace::Other);
        self.overlay = Some(Overlay::NewProtocol(NewProtocolSheet {
            places,
            selected: 0,
            rows: Vec::new(),
        }));
    }

    /// Make an empty Protocol in `parent` and open it, as New Protocol does once it is told where:
    /// it is named `Untitled`, or `Untitled-2` and so on, and is kept at once. A folder the system
    /// refuses, or one that cannot be written, is said in a banner and nothing opens.
    pub fn make_new_protocol_in(&mut self, ctx: &egui::Context, parent: &std::path::Path) {
        match crate::own_files::create_empty(parent) {
            Ok(protocol) => {
                let said = format!(
                    "Made {} in {}",
                    display_name(&protocol.dir),
                    parent.display()
                );
                self.adopt_empty_protocol(ctx, protocol, said);
            }
            Err(e) => {
                eprintln!("could not make a Protocol in {}: {e}", parent.display());
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(NEW_PROTOCOL_BANNER),
                        Severity::Error,
                        "Could not make the Protocol",
                    )
                    .body(e),
                );
                ctx.request_repaint();
            }
        }
    }

    /// Take the Protocol `protocol`, which has no sources, into the window in place of what it
    /// held, and say `said` in a toast. Its canvas says how to add a source, and the window asks
    /// for the sources browser.
    pub(super) fn adopt_empty_protocol(
        &mut self,
        ctx: &egui::Context,
        protocol: crate::own_files::OwnProtocol,
        said: String,
    ) {
        self.notifications
            .dismiss(NotificationId::new("open-data-file"));
        self.notifications
            .dismiss(NotificationId::new(NEW_PROTOCOL_BANNER));
        let prev_staged = self.staged_protocol_dir();
        self.adopt_boot(Boot::empty());
        let dir = protocol.dir.clone();
        self.empty_protocol = Some(protocol);
        self.discard_replaced_staged(prev_staged);
        self.browser_requested = true;
        self.remember_own_protocol(&dir, false);
        // The door lists the Protocol from the moment it is made.
        self.forget_door_listing();
        if !self.suppress_open_toast {
            self.toasts.push(Toast::new(Severity::Success, said));
        }
        self.retitle(ctx);
        // An empty Protocol shows the sources browser over its empty canvas.
        self.show_sources_browser(ctx, None, None);
        ctx.request_repaint();
    }

    /// Say that sources are added only to Protocols Brightfield made, as an add to any other is
    /// answered.
    pub(super) fn say_sources_refused(&mut self, ctx: &egui::Context) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(ADD_SOURCE_REFUSED_BANNER),
                Severity::Warning,
                "Sources were not added",
            )
            .body(ADD_SOURCE_REFUSED.to_string()),
        );
        ctx.request_repaint();
    }

    /// **What a drop onto an open Protocol's window asks for.** Data files and folders are added
    /// to the Protocol as sources, the files of one drop together, through the open queue and
    /// [`Self::add_sources`], so a lone folder whose tables dovetail proposes joins between opens
    /// the browser on it. Over a Protocol Brightfield did not make, which takes no sources, the
    /// drop is refused at once, so a draft is not asked about for an add that cannot happen
    /// (`a_file_dropped_on_a_protocol_brightfield_did_not_make_is_refused_without_asking`).
    ///
    /// A Protocol among them, by its folder, its manifest or an archive of it
    /// ([`crate::open_queue::protocol_named`]), opens instead, as an open from the picker does,
    /// with the close question first over a draft. A Protocol is not a source of another, so the
    /// rest of that drop is not added, and a banner says so.
    pub(super) fn take_drop_on_protocol(&mut self, ctx: &egui::Context, dropped: Vec<PathBuf>) {
        use crate::open_queue::OpenRequest;
        let Some(protocol) = dropped
            .iter()
            .find_map(|p| crate::open_queue::protocol_named(p))
        else {
            if self.protocol_taking_sources().is_none() {
                self.say_sources_refused(ctx);
            } else if let Some(request) = OpenRequest::of_sources(dropped) {
                self.open_queue
                    .push_with_how(request, crate::telemetry::events::OpenHow::Drop);
            }
            return;
        };
        let banner = NotificationId::new(DROP_REST_NOT_ADDED_BANNER);
        self.notifications.dismiss(banner);
        let others = dropped.len() - 1;
        if others > 0 {
            let (were, them, themselves) = if others == 1 {
                ("was", "it", "itself")
            } else {
                ("were", "them", "themselves")
            };
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, DROP_REST_NOT_ADDED_TITLE).body(
                    format!(
                        "{} is a Protocol, which opens on its own rather than as a source. The \
                         other {others} {were} not added; drop {them} by {themselves} to add \
                         {them}.",
                        display_name(&protocol)
                    ),
                ),
            );
        }
        self.open_queue.push_with_how(
            OpenRequest::Path(protocol),
            crate::telemetry::events::OpenHow::Drop,
        );
    }

    /// **Add what `paths` hold to the open Protocol as sources**, together, kept at once. Asked
    /// for through [`Self::take_or_ask`], which asks the close question first over a draft, since
    /// the canvas is replaced. The first sources name a Protocol New Protocol made, unless the
    /// analyst has named it, and its folder is renamed; one source shows its grid and dashboard,
    /// and a second shows the model.
    ///
    /// With the door showing, `paths` open as a new Protocol, as an open of them would. Sources
    /// are added only to Protocols Brightfield made; over any other, a banner says so and nothing
    /// is added. A Protocol whose folder has gone says so, as every write into it does.
    ///
    /// `joins` are those the analyst accepted in the sources browser, written into the model as
    /// the analyst's. An add that did not come from the browser (`None`), of one folder whose
    /// tables dovetail proposes joins between, opens the browser on that folder's canvas once the
    /// folder is added, so the analyst can accept them before working on the model
    /// ([`Self::offer_folder_joins`]).
    ///
    /// The add runs the Protocol through arc and profiles what it reads, so a window that opens on
    /// a worker ([`Self::opening_protocols_on_a_worker`]) runs it there, and takes what it made
    /// once it lands ([`Self::land_added`]).
    pub(super) fn add_sources(
        &mut self,
        ctx: &egui::Context,
        paths: &[PathBuf],
        joins: Option<&[crate::own_files::AcceptedJoin]>,
        how: crate::telemetry::events::OpenHow,
    ) {
        self.add_sources_writing(ctx, paths, joins, how, false);
    }

    /// [`Self::add_sources`], of files the window wrote into the Protocol's folder for the add
    /// when `written`: they are deleted when the add fails, on whichever thread it ran. Answers
    /// whether the add was begun; one refused before that leaves them to the caller.
    pub(super) fn add_sources_writing(
        &mut self,
        ctx: &egui::Context,
        paths: &[PathBuf],
        joins: Option<&[crate::own_files::AcceptedJoin]>,
        how: crate::telemetry::events::OpenHow,
        written: bool,
    ) -> bool {
        let Some(first) = paths.first() else {
            return false;
        };
        // On the door nothing is open to add to: going Home lets go of the Protocol that was open.
        if self.front_door_is_live() {
            let installed = self
                .installed_extensions
                .clone()
                .unwrap_or_else(crate::data_file::installed_extensions);
            self.open_paths_knowing_how(ctx, paths.to_vec(), &installed, how);
            return true;
        }
        let held = self
            .empty_protocol
            .clone()
            .or_else(|| self.own_protocol.clone())
            .or_else(|| self.model.as_ref().map(|m| m.doc.protocol.clone()));
        let chosen = first.to_string_lossy().into_owned();
        let Some(protocol) = held else {
            self.say_sources_refused(ctx);
            return false;
        };
        if self.refuse_if_the_folder_is_gone(ctx) {
            return false;
        }
        if self.run_outstanding() {
            self.say_open_failed(
                ctx,
                &chosen,
                "A run is writing into the Protocol's folder. Add the source once it finishes."
                    .to_string(),
            );
            return false;
        }
        // A preview of a step no run has reached runs it in the folder, over the database the add
        // runs the Protocol in.
        if self.node_preview.runs_in(&protocol.dir) {
            self.say_open_failed(
                ctx,
                &chosen,
                "A step's preview is still running in this Protocol. Add the source once it \
                 finishes."
                    .to_string(),
            );
            return false;
        }
        if self.open_writing() {
            self.say_open_failed(ctx, &chosen, OPEN_WRITING.to_string());
            return false;
        }
        let Some(runner) = self.runner.clone().or_else(crate::run::Runner::this_binary) else {
            self.say_open_failed(
                ctx,
                &chosen,
                "Brightfield cannot run Protocols in this window.".to_string(),
            );
            return false;
        };
        let what = if paths.len() > 1 {
            format!("{} and {} more", display_name(first), paths.len() - 1)
        } else {
            display_name(first)
        };
        let asked = AddAsked {
            paths: paths.to_vec(),
            from_browser: joins.is_some(),
            what: what.clone(),
            was: protocol.dir.clone(),
            canonical: protocol.dir.canonicalize().ok(),
            drops_draft: self.carries_unsaved_mark(),
            how,
        };
        let joins = joins.unwrap_or_default().to_vec();
        let mode = self.mode;
        let dir = asked.was.clone();
        let now_in = std::sync::Arc::new(std::sync::OnceLock::new());
        let renamed_to = std::sync::Arc::clone(&now_in);
        let read = move || {
            let added = add_and_open(
                protocol,
                &asked.paths,
                &joins,
                runner,
                mode,
                &renamed_to,
                written,
            );
            AddedRead { asked, added }
        };
        if !self.opens_on_a_worker {
            let read = read();
            self.land_added(ctx, read);
            return true;
        }
        // The window goes on drawing while the add runs, under a sheet that takes the keys and the
        // pointer: the add rewrites the manifest and the model file, so an edit made meanwhile
        // could be lost to it.
        if self.begin_opening(
            ctx,
            &chosen,
            Box::new(move || OpenRead::Added(Box::new(read()))),
            true,
            ProtocolOpenTelemetry::Internal,
            AfterOpen::Nothing,
        ) {
            self.opening_adds(what, dir, now_in);
        }
        // With no worker to be had it has run here already.
        true
    }

    /// Take the sources an add has written into the Protocol, on whichever thread it ran: what the
    /// window remembers of the Protocol follows it, and its canvas opens on the sources it now
    /// has. Or say why they were not added.
    ///
    /// Work the add was not told to drop is kept in Versions first, as a move inside the window
    /// keeps it. Where it cannot be, the canvas is left as it is and a banner says how to see the
    /// sources. A window that has gone to another document since keeps that document.
    pub(super) fn land_added(&mut self, ctx: &egui::Context, read: AddedRead) {
        let AddedRead { asked, added } = read;
        let AddAsked {
            paths,
            from_browser,
            what,
            was,
            canonical,
            drops_draft,
            how,
        } = asked;
        let chosen = paths
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let AddedProtocol {
            protocol,
            added,
            canvas,
        } = match added {
            Ok(added) => added,
            Err(e) => {
                self.say_open_failed(ctx, &chosen, e);
                return;
            }
        };
        self.notifications
            .dismiss(NotificationId::new(ADD_SOURCE_REFUSED_BANNER));
        let held = self.open_protocol_dir().as_deref() == Some(was.as_path());
        // The first sources renamed the folder: what remembers the Protocol follows it.
        if protocol.dir != was {
            let layout = self.layout.live_mut();
            layout.repoint(&was, &protocol.dir);
            if let Some(canonical) = canonical.filter(|c| *c != was) {
                layout.repoint(&canonical, &protocol.dir);
            }
            self.forget_door_listing();
        }
        // The window holds the Protocol as it now is before opening its canvas, so an open that
        // fails leaves it holding the Protocol on disk, not the one from before the add.
        if held && self.empty_protocol.is_some() {
            self.empty_protocol = Some(protocol.clone());
        } else if held && self.own_protocol.is_some() {
            self.own_protocol = Some(protocol.clone());
        }
        self.notifications
            .dismiss(NotificationId::new(NOT_FOLLOWED_BANNER));
        self.say_not_followed(&Move::Rename(display_name(&protocol.dir)), &added.warnings);
        let name = display_name(&protocol.dir);
        if let Some(why) = &added.not_named {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(NOT_NAMED_BANNER),
                    Severity::Warning,
                    format!("{name} kept its name"),
                )
                .body(format!(
                    "The sources were added, but {name} could not be renamed after them: {why}. \
                     Rename it when you like."
                )),
            );
        }
        let canvas_free = held
            && !matches!(self.overlay, Some(Overlay::CloseQuestion(_)))
            && (drops_draft || !self.carries_unsaved_mark() || self.kept_before_landing());
        if canvas_free {
            match canvas {
                Ok(AddedCanvas::OneTable(read)) => {
                    self.adopt_one_source_boot(ctx, *read, OneSourceOpenKind::Reload);
                }
                Ok(AddedCanvas::Model(pane)) => self.adopt_model_pane(ctx, *pane, true, false),
                Err(e) => {
                    self.say_open_failed(ctx, &chosen, e);
                    return;
                }
            }
        } else if held {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(ADDED_NOT_SHOWN_BANNER),
                    Severity::Info,
                    format!("Added {what}"),
                )
                .body(format!("Close {name} and open it again to see it.")),
            );
        }
        for path in &paths {
            self.telemetry_open_how = how;
            self.record_telemetry_file_opened(path);
        }
        self.note_first_file_opened();
        self.toasts.push(Toast::new(
            Severity::Success,
            format!("Added {what} to {name}"),
        ));
        self.retitle(ctx);
        if let ([folder], true, false) = (paths.as_slice(), canvas_free, from_browser) {
            if folder.is_dir() {
                self.offer_folder_joins(ctx, folder);
            }
        }
        ctx.request_repaint();
    }

    /// Keep the window's unsaved work in Versions, so an add can land over it. Answers whether it
    /// was kept.
    fn kept_before_landing(&mut self) -> bool {
        let kept = self.keep_unsaved().is_ok();
        if kept {
            self.unsaved_kept();
        }
        kept
    }

    /// **Select the source `table` on the spine**: the canvas shows that table's grid and
    /// dashboard. Over the model, its rows open in the grid with the model kept behind them; a
    /// Protocol of one source shows its table's already. Answers whether the table is shown.
    pub fn select_source(&mut self, ctx: &egui::Context, table: &str) -> bool {
        if self.model.is_some() {
            return self.open_model_in_grid(
                ctx,
                &brightfield_render::model_scene::Selection::Dataset(table.to_string()),
            );
        }
        self.own_protocol
            .as_ref()
            .is_some_and(|p| p.sources.tables.iter().any(|t| t.name == table))
    }

    /// Cmd+N: New Protocol's question, where to make it, from anywhere in the window. No overlay
    /// may own the keyboard.
    pub(super) fn new_protocol_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self
            .new_protocol_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            self.answered(NEW_PROTOCOL);
            self.ask_new_protocol();
            ctx.request_repaint();
        }
    }
}

//! Leaving the Protocol the window holds: where the window is going, the
//! close question and its answers, keeping unsaved work on the way out, and
//! the close that waits for the window's runs to land.

use std::path::PathBuf;

use brightfield_protocol::graph::AssetId;
use brightfield_workbench::PaneKey;
use meridian_egui::{
    Notification, NotificationAction, NotificationActionClick, NotificationId, Severity, Toast,
    ToastLayer,
};

use crate::editor::EDITOR;
use crate::overlays::{CloseAnswer, CloseQuestion};

use super::save::PromoteReopen;
use super::{
    display_name, draft_chart, CanvasHolds, LandedOpen, MeridianApp, Move, OpenRead, Overlay,
    ProtocolsFolderThen, NO_PROTOCOL_TO_KEEP_BESIDE,
};

/// **Where the window is going when it leaves the Protocol it holds**: what the
/// close question's answer leads to, once it is answered.
///
/// Each way out of a Protocol with a draft pending comes through
/// [`MeridianApp::leave`], which asks first: the window's close, going Home,
/// opening another Protocol and quitting. A way out with nothing pending goes
/// at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leaving {
    /// The window's close button, or a close request the system raised: the
    /// front door, as Home is. Only a quit ends the app, and a close on the
    /// door, which has nowhere else to go.
    Close,
    /// Home, by its button, its key or the palette: the front door.
    Home,
    /// Something asked to open in this window's place.
    Open(crate::open_queue::OpenRequest),
    /// Quitting the app: Cmd+Q, its menu item, or the Dock's Quit.
    Quit,
    /// Renaming the Protocol or moving its folder, after which the window opens it again at its
    /// new path: the folder cannot move under edits the window holds and no file does.
    Move(Move),
    /// Making an empty Protocol in this folder, as New Protocol does, and opening it.
    Make(PathBuf),
    /// Moving the Protocols in the old Protocols folder `from` into the new one, `to`, the open
    /// Protocol among them, as Preferences offers once the folder changes. Keeping editing
    /// leaves the open one where it is and moves the rest.
    MoveAll { from: PathBuf, to: PathBuf },
    /// Reading the open Protocol's data again from its file, which opens it afresh and so
    /// replaces the chart, the grid view and the statements the window holds.
    Reload,
    /// Moving the window to another node of the Protocol's graph, which
    /// replaces the chart document with that node's, and showing it in
    /// `then`: see [`MeridianApp::move_to_node`]. Over work no file holds the
    /// close question asks first, and Keep editing puts the canvas back.
    Focus {
        /// The node moved to.
        node: AssetId,
        /// The activity it is shown in.
        then: crate::node_activity::NodeActivity,
    },
    /// Opening another chart of the Protocol's graph over `table`, which
    /// replaces the chart document, a draft's included.
    OpenChart {
        /// The chart opened.
        chart: AssetId,
        /// The table it is opened over.
        table: AssetId,
    },
    /// Opening a bound Markdown report preview over an edited draft, dropping
    /// the draft once the close question is answered.
    OpenReport {
        /// The report node in the Protocol's graph.
        node: AssetId,
    },
    /// Closing the place of a draft that holds edits, which drops the draft.
    CloseDraft,
    /// Closing a non-draft place over unsaved work when the successor place
    /// would replace the held chart or table.
    ClosePlace(crate::spine::Place),
    /// Taking a Protocol a worker finished opening over unsaved work made while it read: the
    /// document it read lands as it would have had no work been made, the open's own telemetry
    /// and extras with it.
    Landed,
}

impl Leaving {
    /// Whether carrying out this way out switches views, tables, charts, or
    /// nodes inside the currently open document rather than closing, quitting,
    /// replacing, moving, or reloading the Protocol.
    pub(super) fn is_internal_navigation(&self) -> bool {
        matches!(
            self,
            Self::Focus { .. }
                | Self::OpenChart { .. }
                | Self::OpenReport { .. }
                | Self::CloseDraft
                | Self::ClosePlace(_)
        )
    }

    /// Whether carrying out this way out replaces or leaves the currently open Protocol rather
    /// than staying on and acting within it.
    pub(super) fn replaces_document(&self) -> bool {
        match self {
            Self::Close
            | Self::Home
            | Self::Quit
            | Self::Make(_)
            | Self::MoveAll { .. }
            | Self::Landed => true,
            Self::Open(request) => !matches!(
                request,
                crate::open_queue::OpenRequest::AddSource(_)
                    | crate::open_queue::OpenRequest::AddSources(_)
                    | crate::open_queue::OpenRequest::AddJoined(..)
                    | crate::open_queue::OpenRequest::AddFromFolder { .. }
                    | crate::open_queue::OpenRequest::AddPasted(..)
            ),
            Self::Move(_)
            | Self::Reload
            | Self::Focus { .. }
            | Self::OpenChart { .. }
            | Self::OpenReport { .. }
            | Self::CloseDraft
            | Self::ClosePlace(_) => false,
        }
    }
}

/// The banner that says a move inside the window was refused because Versions
/// could not keep the unsaved work it would drop.
const UNSAVED_NOT_KEPT_BANNER: &str = "internal-move-unsaved";

/// Each notice raised with [`unsaved_actions`].
const UNSAVED_NOTICES: [&str; 4] = [
    UNSAVED_NOT_KEPT_BANNER,
    super::panel_tiles::PANEL_UNSAVED,
    super::model_pane::GRID_UNSAVED,
    super::situation::RETYPED_UNSAVED,
];

/// The key of a notice's Save button.
const SAVE_UNSAVED: &str = "save-unsaved";

/// The key of a notice's Discard button.
const DISCARD_UNSAVED: &str = "discard-unsaved";

/// The two buttons a notice about unsaved edits carries, so it can be answered
/// where it is read. Neither is filled: a screen fills one button, and the
/// title band's Save has it.
pub(super) fn unsaved_actions() -> [NotificationAction; 2] {
    [
        NotificationAction::new(SAVE_UNSAVED, "Save")
            .hover_text("Save the Protocol and its charts"),
        NotificationAction::new(DISCARD_UNSAVED, "Discard")
            .hover_text("Undo every unsaved edit. This cannot be taken back."),
    ]
}

/// What a notice says when Versions could not keep unsaved edits: the store's
/// reason, then what to do `before` what was asked.
pub(super) fn unsaved_not_kept_words(why: &str, before: &str) -> String {
    format!(
        "{} Save or discard them before {before}.",
        crate::app::ended_as_a_sentence(why)
    )
}

/// The banner that says the window closes once the runs it started land.
const CLOSING_AFTER_RUN_BANNER: &str = "closing-after-run";

/// What that banner says: what the window waits for, and how to close it now.
pub const WAITING_FOR_RUN_TITLE: &str = "Waiting for the run to finish before closing";

/// The banner's body.
pub const WAITING_FOR_RUN_BODY: &str =
    "Quit or close again to close now; the run's record may be lost.";

/// The banner that says the app menu's Quit could not be routed to the window.
pub const MENU_QUIT_UNROUTED_BANNER: &str = "menu-quit-unrouted";

/// What it says.
pub const MENU_QUIT_UNROUTED_TITLE: &str = "Quitting will not ask about unsaved work";

/// The banner that says an open asked for while the window waits to close was not done.
const NOT_OPENED_WHILE_CLOSING_BANNER: &str = "not-opened-while-closing";

/// The banner that says what a close made while the window waited for a run did with the edits
/// made during the wait.
pub const KEPT_WHILE_CLOSING_BANNER: &str = "kept-while-closing";

/// What it says when the unsaved work was kept as a version.
pub const KEPT_WHILE_CLOSING_TITLE: &str = "The unsaved work was kept as a version";

impl MeridianApp {
    /// **Read a close request and answer it with the front door**, asking the
    /// close question first over a window that carries the unsaved mark.
    ///
    /// The request is `ViewportInfo::close_requested` in this frame's input:
    /// the window's close button, and `ViewportCommand::Close` sent by anyone,
    /// this window included. eframe closes the root viewport, which ends the
    /// app, unless the frame sends `ViewportCommand::CancelClose`. So a close
    /// over a Protocol is cancelled and goes through [`Self::leave`] as
    /// [`Leaving::Close`]: over a draft the question opens in the window's one
    /// modal slot, and its answer goes to the door; with nothing pending the
    /// door shows at once. A request while the question is up is cancelled
    /// and leaves the question as it is, with what it says and where it goes.
    /// The window stays, as a Mac app's does when its last document closes,
    /// and only a quit ends the app.
    ///
    /// A close on the door has nowhere else to go, and one whose close was
    /// already decided ([`Self::allow_close`]: a quit, the screenshot
    /// countdown) is the app ending: both go through uncancelled, which is how
    /// eframe closes the window. A close on the door while a run the window
    /// started is outstanding is a quit instead, and waits for the run as one
    /// does (`a_close_on_the_door_waits_for_a_run_as_a_quit_does`).
    pub(super) fn observe_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        // A quit already answered, waiting for a run to land: a close is the analyst ending the
        // app now, whatever the run, so it goes through uncancelled once the unsaved work is kept
        // as a version. Work that cannot be kept cancels the close and asks again, saying why.
        if self.close_after_runs {
            if self.keep_what_changed_while_waiting(true) {
                self.allow_close();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.request_repaint();
            }
            return;
        }
        if self.closing {
            return;
        }
        // On the door the close is the app ending, which waits for a run the window started, as a
        // quit does, so the run keeps its record.
        if self.front_door_is_live() {
            if self.work_outstanding() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.leave(ctx, Leaving::Quit);
                ctx.request_repaint();
            }
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // A close while the question is up leaves it as it is, asking for what it was asked
        // for: the system raises a close of its own around a quit, and the quit is the one
        // the analyst chose.
        if self.close_question().is_none() {
            self.leave(ctx, Leaving::Close);
        }
        ctx.request_repaint();
    }

    /// Whether the window holds a casually explored, unsaved dropped file
    /// rather than an already-saved Protocol or saved chart/dashboard file.
    pub(super) fn is_casual_unsaved_drop(&self) -> bool {
        if !self.casual_file_drop {
            return false;
        }
        if self.saved_chart_file().is_some()
            || self.open_tile_path().is_some()
            || self
                .protocol
                .doc
                .model
                .source()
                .is_some_and(|source| source.chart_file().is_file())
        {
            return false;
        }
        true
    }

    /// **Open the close question, as a close request over the unsaved mark
    /// does**, and answer whether the window is asking: `false` for a window
    /// without the mark, for casual exploration of an unsaved dropped file, and
    /// for one whose close was already decided ([`Self::allow_close`]), which a
    /// close request lets through.
    ///
    /// The question replaces whatever overlay was open; one already up is left
    /// as it is, with what it says. Public because a close request is raised
    /// in the viewport's input and not as an event, so a capture that
    /// photographs the question opens it here, the entry the request reaches
    /// ([`crate::capture::capture_png_staged`]).
    pub fn ask_before_closing(&mut self) -> bool {
        if self.closing
            || self.is_casual_unsaved_drop()
            || (!self.carries_unsaved_mark() && self.staged_protocol_dir().is_none())
        {
            return false;
        }
        self.ask(Leaving::Close);
        true
    }

    /// **Leave the Protocol this window holds for `to`, asking first when a
    /// draft is pending**: the one door every way out goes through.
    ///
    /// Internal navigation (`to.is_internal_navigation()`) keeps unsaved edits
    /// in Versions history and moves at once without opening the close question;
    /// if keeping in Versions fails, the move is refused with a warning banner
    /// so edits are not dropped silently. Casual exploration of an unsaved
    /// dropped file closes without prompting (keeping unsaved edits in Versions
    /// when a store is available). For saved Protocols and standalone saved
    /// charts carrying the unsaved mark, the close question opens and `to`
    /// waits for its answer ([`Self::answer_close_question`]): *Save* saves and
    /// then goes, *Close without saving* keeps the drafts as a version and then
    /// goes, and *Keep editing* stays and drops `to`. A way out asked for while
    /// the question is up takes the place of the one it was asked for, so the
    /// latest choice is the one that goes; an open from the queue is held behind
    /// the question instead, and taken after it. Without the mark, `to` goes at
    /// once.
    ///
    /// Going is `Self::open_home` for Home and for the window's close, the
    /// open itself for an open, and the app's end for a quit, which waits for
    /// any run the window started so no run's record is lost
    /// (`Self::close_when_runs_land`).
    pub fn leave(&mut self, ctx: &egui::Context, to: Leaving) {
        // A quit already answered and waiting for a run (by Cmd+Q, or a close on the door while a
        // run is out): a close or quit closes now, so a run that never finishes cannot keep the
        // app open, and any other way out is refused with the banner that says what the window is
        // waiting for.
        if self.close_after_runs {
            match to {
                Leaving::Close | Leaving::Quit => {
                    if self.keep_what_changed_while_waiting(true) {
                        self.close_window(ctx);
                    } else {
                        ctx.request_repaint();
                    }
                }
                Leaving::Home
                | Leaving::Move(_)
                | Leaving::Make(_)
                | Leaving::MoveAll { .. }
                | Leaving::Reload => {
                    self.say_waiting_for_runs(ctx);
                }
                // The canvas goes back to what the window holds, so the move is
                // not asked for again on every frame while the window waits.
                Leaving::Focus { node, .. } | Leaving::OpenReport { node } => {
                    self.put_the_canvas_back(&node);
                    self.say_waiting_for_runs(ctx);
                }
                Leaving::OpenChart { chart, .. } => {
                    self.put_the_canvas_back(&chart);
                    self.say_waiting_for_runs(ctx);
                }
                Leaving::CloseDraft | Leaving::ClosePlace(_) => {
                    self.say_waiting_for_runs(ctx);
                }
                Leaving::Open(request) => {
                    self.say_not_opened(
                        &request,
                        "The window is closing once the run finishes. Open it again after.",
                    );
                    self.say_waiting_for_runs(ctx);
                }
                Leaving::Landed => {
                    if let Some(landed) = self.landed.take() {
                        self.forget_rest_of_open(&landed.path);
                        // Named as the open was asked for: a Protocol by its folder, the files
                        // a new one was being made of by the first and how many more.
                        let asked = match (
                            landed.opened,
                            crate::open_queue::route(std::path::Path::new(&landed.path)),
                        ) {
                            (OpenRead::Made(paths, ..), _) if paths.len() > 1 => {
                                crate::open_queue::OpenRequest::Paths(paths)
                            }
                            (_, crate::open_queue::Route::Existing(dir)) => {
                                crate::open_queue::OpenRequest::Path(dir)
                            }
                            _ => crate::open_queue::OpenRequest::Path(PathBuf::from(landed.path)),
                        };
                        self.say_not_opened(
                            &asked,
                            "The window is closing once the run finishes. Open it again after.",
                        );
                    }
                    self.say_waiting_for_runs(ctx);
                }
            }
            return;
        }
        if matches!(to, Leaving::Home) && self.front_door_is_live() {
            return;
        }
        // Internal navigation (switching tables, views, charts, dashboards,
        // reports, or closing an open place) preserves uncommitted edits in
        // Versions history and moves without raising a blocking Save modal. If
        // Versions cannot keep the edits (for example, no history store or a
        // moved Protocol folder), refuse the switch with a warning so edits are
        // not silently dropped.
        if to.is_internal_navigation() {
            match to {
                // `Focus` keeps unsaved work and drops the editor buffer inside
                // `focus_now_internal` when the target node replaces the chart
                // document, leaving unrun-node previews untouched and avoiding
                // duplicate Versions entries.
                Leaving::Focus { node, then } => {
                    self.focus_now_internal(ctx, &node, then);
                }
                // `OpenReport` leaves `charts.doc` and any YAML editor buffer
                // in place when no draft is open, and dismisses an open draft
                // after keeping the draft's own work and an edited YAML buffer
                // in Versions; the table's own work stays live on the chart
                // put back.
                Leaving::OpenReport { node } => {
                    if self.draft_holds_work() {
                        if let Err(why) = self.keep_unsaved_chart_and_editor() {
                            self.put_the_canvas_back(&node);
                            self.say_unsaved_not_kept(&why);
                            ctx.request_repaint();
                            return;
                        }
                    }
                    self.unsaved_kept();
                    self.go(ctx, Leaving::OpenReport { node });
                }
                other => {
                    if self.has_evictable_chart_or_editor_work() {
                        if let Err(why) = self.keep_unsaved_chart_and_editor() {
                            self.put_back_for_refused_navigation(&other);
                            self.say_unsaved_not_kept(&why);
                            ctx.request_repaint();
                            return;
                        }
                        self.drop_evictable_editor_buffer();
                    }
                    self.unsaved_kept();
                    self.go(ctx, other);
                }
            }
            return;
        }
        // Casual exploration on an unsaved dropped file closes without
        // prompting on window close, quit, or going Home, while still recording
        // uncommitted edits in Versions history when a store is available.
        if matches!(to, Leaving::Close | Leaving::Quit | Leaving::Home)
            && self.is_casual_unsaved_drop()
        {
            if self.has_unsaved_work() {
                if let Err(why) = self.keep_unsaved() {
                    eprintln!("could not keep casual exploratory edits in Versions: {why}");
                }
                self.drop_editor_buffer();
            }
            let staged = matches!(to, Leaving::Close | Leaving::Home)
                .then(|| self.staged_protocol_dir())
                .flatten();
            self.go(ctx, to);
            if let Some(staged) = staged {
                self.discard_staged_dir(&staged);
            }
            return;
        }
        if self.carries_unsaved_mark()
            || (self.staged_protocol_dir().is_some() && to.replaces_document())
        {
            self.ask(to);
            ctx.request_repaint();
        } else {
            self.go(ctx, to);
        }
    }

    /// Put the canvas back onto what the window holds after an internal switch
    /// was refused because unsaved edits could not be preserved in Versions.
    fn put_back_for_refused_navigation(&mut self, to: &Leaving) {
        match to {
            Leaving::Focus { node, .. } | Leaving::OpenReport { node } => {
                self.put_the_canvas_back(node);
            }
            Leaving::OpenChart { chart, .. } => {
                self.put_the_canvas_back(chart);
            }
            _ => {}
        }
    }

    /// Open the close question for `to`, in place of whatever overlay was
    /// open; one already up is left as it is, with what it says, and asks for
    /// `to` from now on.
    fn ask(&mut self, to: Leaving) {
        if !matches!(self.overlay, Some(Overlay::CloseQuestion(_))) {
            self.overlay = Some(Overlay::CloseQuestion(self.close_question_for_now()));
            self.unkept_accepted = false;
        }
        // An open this way out replaces says nothing of the files handed over with it.
        self.forget_rest_not_opened_for_leaving();
        // Worded for what it is asked before now, the latest way out.
        if let Some(Overlay::CloseQuestion(question)) = self.overlay.as_mut() {
            question.before = match &to {
                Leaving::Move(Move::Rename(_)) => crate::overlays::AskedBefore::Renaming,
                Leaving::Move(Move::Relocate(_)) => crate::overlays::AskedBefore::Moving,
                Leaving::Open(
                    crate::open_queue::OpenRequest::AddSource(_)
                    | crate::open_queue::OpenRequest::AddSources(_)
                    | crate::open_queue::OpenRequest::AddJoined(..)
                    | crate::open_queue::OpenRequest::AddFromFolder { .. }
                    | crate::open_queue::OpenRequest::AddPasted(..),
                ) => crate::overlays::AskedBefore::AddingSource,
                Leaving::Make(_) => crate::overlays::AskedBefore::Making,
                Leaving::MoveAll { .. } => crate::overlays::AskedBefore::MovingToNewFolder,
                Leaving::Reload => crate::overlays::AskedBefore::Reloading,
                Leaving::Focus { .. }
                | Leaving::OpenChart { .. }
                | Leaving::OpenReport { .. }
                | Leaving::CloseDraft
                | Leaving::ClosePlace(_) => crate::overlays::AskedBefore::MovingNode,
                _ => crate::overlays::AskedBefore::Leaving,
            };
        }
        if !matches!(to, Leaving::Open(_)) {
            self.leaving_open_how = None;
        }
        self.leaving = Some(to);
    }

    /// Leave for an open request carrying its telemetry arrival method so the tag
    /// survives a close-question pause without colliding with sibling opens.
    pub(super) fn leave_open(
        &mut self,
        ctx: &egui::Context,
        request: crate::open_queue::OpenRequest,
        how: crate::telemetry::events::OpenHow,
    ) {
        self.leaving_open_how = Some(how);
        self.leave(ctx, Leaving::Open(request));
    }

    /// Drop what an archive's open would say of the files handed over with it, when the way out
    /// the close question was asked for is that open.
    fn forget_rest_not_opened_for_leaving(&mut self) {
        if let Some(to) = self.leaving.take() {
            self.forget_rest_not_opened_for(&to);
            self.leaving = Some(to);
        }
    }

    /// Drop what an archive's open would say of the files handed over with it, when `to` is that
    /// open and it is not going ahead.
    pub(super) fn forget_rest_not_opened_for(&mut self, to: &Leaving) {
        match to {
            Leaving::Open(crate::open_queue::OpenRequest::Path(asked)) => {
                self.rest_not_opened.retain(|(dir, ..)| dir != asked);
            }
            // The document a worker read goes with the open, and what it would have said too.
            Leaving::Landed => self.drop_landed(),
            _ => {}
        }
    }

    /// Go where `to` says, with nothing left to ask.
    pub(super) fn go(&mut self, ctx: &egui::Context, to: Leaving) {
        // A loss chosen for a quit is not carried into any other way out.
        if !matches!(to, Leaving::Quit) {
            self.unkept_accepted = false;
        }
        // A map drafted over countries it added, and not saved, goes with what
        // it added before a way out that moves, reopens or leaves the Protocol
        // reads its folder. The draft goes too, so a way out that is then
        // refused leaves no map over steps that are gone. While a run writes
        // into the folder, what it added waits for the run to land; a quit
        // takes it back in `close_window`.
        if self
            .charts
            .draft
            .as_ref()
            .is_some_and(|d| d.wrote.is_some())
            && matches!(
                to,
                Leaving::Close
                    | Leaving::Home
                    | Leaving::Open(_)
                    | Leaving::Move(_)
                    | Leaving::MoveAll { .. }
                    | Leaving::Make(_)
                    | Leaving::Reload
                    | Leaving::Landed
            )
        {
            self.drop_the_draft();
        }
        let replaces = to.replaces_document();
        match to {
            // The window's close shows the door and leaves the app running, so a run the window
            // started goes on and lands as it does after Home.
            Leaving::Close | Leaving::Home => self.open_home(ctx),
            Leaving::Quit => self.close_once_runs_land(ctx),
            Leaving::Open(request) => {
                if replaces {
                    if let Some(staged) = self.staged_protocol_dir() {
                        self.empty_documents();
                        self.discard_staged_dir(&staged);
                        self.retitle(ctx);
                    }
                }
                let how = self
                    .leaving_open_how
                    .take()
                    .unwrap_or(crate::telemetry::events::OpenHow::Finder);
                self.take_open_request_how(ctx, request, how);
            }
            Leaving::Move(to) => self.move_open_protocol(ctx, &to),
            Leaving::Make(parent) => {
                if let Some(staged) = self.staged_protocol_dir() {
                    self.empty_documents();
                    self.discard_staged_dir(&staged);
                    self.retitle(ctx);
                }
                self.make_new_protocol_in(ctx, &parent);
            }
            Leaving::MoveAll { from, to } => self.move_all_protocols(ctx, &from, &to, false),
            Leaving::Reload => self.reload_now(ctx),
            // A draft not saved is dropped as the window leaves it; the close
            // question kept it as a version first.
            Leaving::Focus { node, then } => {
                self.drop_the_draft();
                self.focus_now(ctx, &node, then);
            }
            Leaving::OpenChart { chart, table } => {
                self.drop_the_draft();
                self.open_chart_now(ctx, &chart, &table);
            }
            Leaving::OpenReport { node } => {
                self.drop_the_draft();
                self.graph_reached_from = None;
                self.canvas_holds = CanvasHolds::Report { node };
            }
            Leaving::CloseDraft => {
                self.drop_the_draft();
                self.close_the_draft_place(ctx);
            }
            Leaving::ClosePlace(place) => {
                self.drop_the_draft();
                self.close_place_after_leaving(ctx, &place);
            }
            Leaving::Landed => {
                if let Some(LandedOpen {
                    path,
                    telemetry,
                    then,
                    opened,
                }) = self.landed.take()
                {
                    self.land_opened(ctx, &path, telemetry, opened, then);
                }
            }
        }
    }

    /// **Close this window, once every run it started has landed.**
    ///
    /// A run is `arc` in a child process writing its record into the
    /// Protocol's folder, and its output comes back on a pipe to this one: a
    /// window that closed under it would end the process the run reports to,
    /// and could cost the run its record. So a close with a run outstanding
    /// waits, with a banner saying so, and closes when the run lands
    /// ([`Self::close_when_runs_land`]), keeping the unsaved work it then
    /// holds as a version, so work made while it waits is not closed over
    /// unkept (`a_quit_whose_run_lands_keeps_yaml_typed_while_waiting`). A
    /// second close or quit while it waits closes at once ([`Self::leave`]),
    /// so a run that does not finish cannot hold the app open
    /// (`a_second_quit_while_waiting_for_a_run_closes_now`), and keeps the
    /// work made during the wait as a version first.
    fn close_once_runs_land(&mut self, ctx: &egui::Context) {
        if !self.work_outstanding() {
            self.close_window(ctx);
            return;
        }
        self.close_after_runs = true;
        self.say_waiting_for_runs(ctx);
    }

    /// Raise the banner that says the window waits for a run before it closes, and how to
    /// close now.
    fn say_waiting_for_runs(&mut self, ctx: &egui::Context) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(CLOSING_AFTER_RUN_BANNER),
                Severity::Info,
                WAITING_FOR_RUN_TITLE,
            )
            .body(WAITING_FOR_RUN_BODY),
        );
        ctx.request_repaint();
    }

    /// Say that `request` was not opened, because the window is closing, and `why` in the
    /// banner's body: an open refused while it closes is not kept, and is not dropped unsaid.
    pub(super) fn say_not_opened(&mut self, request: &crate::open_queue::OpenRequest, why: &str) {
        use crate::open_queue::OpenRequest;
        let what = match request {
            OpenRequest::Path(path) => display_name(path),
            OpenRequest::Paths(paths) => paths.first().map_or_else(String::new, |p| {
                if paths.len() > 1 {
                    format!("{} and {} more", display_name(p), paths.len() - 1)
                } else {
                    display_name(p)
                }
            }),
            OpenRequest::Link(link) => link.clone(),
            OpenRequest::AddSource(path) => display_name(path),
            OpenRequest::AddPasted(_, name) => name.clone(),
            OpenRequest::AddSources(paths)
            | OpenRequest::AddJoined(paths, _)
            | OpenRequest::AddFromFolder { paths, .. }
            | OpenRequest::MakeFromSources { paths, .. } => {
                paths.first().map_or_else(String::new, |p| {
                    if paths.len() > 1 {
                        format!("{} and {} more", display_name(p), paths.len() - 1)
                    } else {
                        display_name(p)
                    }
                })
            }
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(NOT_OPENED_WHILE_CLOSING_BANNER),
                Severity::Warning,
                format!("{what} was not opened"),
            )
            .body(why),
        );
    }

    /// **Stop waiting for runs, for a close or quit made during the wait**, keeping as a version
    /// whatever unsaved work the window holds: the analyst asked to leave now, so the work is
    /// kept rather than asked about, and a banner says so
    /// (`a_second_quit_keeps_the_edits_made_while_waiting`). It is kept whether or not it changed
    /// since the quit was answered, since the question's lines for the YAML editor and the model
    /// file name the edit and not its text, so typing more in either would read as no change
    /// (`a_second_quit_keeps_yaml_typed_while_waiting`). Work the answer already kept is kept
    /// again, as a second version.
    ///
    /// Answers whether the window may close. Work that cannot be kept is not closed over: the
    /// close question opens again for the quit, saying why, as Close without saving says it, and
    /// the window stays (`a_second_quit_that_cannot_keep_the_work_asks_again`). Once the analyst
    /// has answered that question Close without saving, a later close or quit the analyst makes
    /// (`asked`) that cannot keep the work either closes, since the loss was chosen; a run
    /// landing asks again (`a_run_landing_over_work_that_cannot_be_kept_asks_again`).
    fn keep_what_changed_while_waiting(&mut self, asked: bool) -> bool {
        self.stop_waiting_for_runs();
        if !self.has_unsaved_work() {
            return true;
        }
        match self.keep_unsaved() {
            Ok(()) => {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(KEPT_WHILE_CLOSING_BANNER),
                        Severity::Info,
                        KEPT_WHILE_CLOSING_TITLE,
                    )
                    .body("You can recover it later from Versions, where it is listed as closed unsaved."),
                );
                true
            }
            Err(why) => {
                eprintln!("the unsaved work could not be kept before closing: {why}");
                if asked && self.unkept_accepted {
                    return true;
                }
                self.ask(Leaving::Quit);
                if let Some(Overlay::CloseQuestion(question)) = self.overlay.as_mut() {
                    question.not_kept = Some(why);
                }
                false
            }
        }
    }

    /// Stop waiting for runs to land before closing, and take the banner that said so down.
    fn stop_waiting_for_runs(&mut self) {
        self.close_after_runs = false;
        self.notifications
            .dismiss(NotificationId::new(CLOSING_AFTER_RUN_BANNER));
    }

    /// The close that waited for this window's runs, once they have landed:
    /// the unsaved work the window holds is kept as a version and the window
    /// closes, or, when it cannot be kept, the close question asks again,
    /// saying why ([`Self::keep_what_changed_while_waiting`],
    /// `a_quit_whose_run_lands_keeps_yaml_typed_while_waiting`).
    pub(super) fn close_when_runs_land(&mut self, ctx: &egui::Context) {
        if !self.close_after_runs {
            return;
        }
        if self.work_outstanding() {
            // An open's worker wakes the window before its thread reads as finished, so the frame
            // it wakes can still find it running: the window looks again until it has finished.
            if self.open_writing() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            return;
        }
        // The run landing is not the analyst asking to close over work that cannot be kept, so
        // a loss chosen before the wait does not cover it.
        if self.keep_what_changed_while_waiting(false) {
            self.close_window(ctx);
        } else {
            ctx.request_repaint();
        }
    }

    /// **What the close question says about this window now**: the chart
    /// file, named relative to the Protocol's folder, and each unsaved edit in
    /// the shelf's words, as the Versions panel words the change not yet saved
    /// ([`crate::versions::change_lines`]). A window with no Protocol names the
    /// file its chart was read from.
    fn close_question_for_now(&self) -> CloseQuestion {
        let protocol = self.protocol.doc.model.source();
        // A picked draft's edits are about the file its Save would write, and a
        // saved chart's about its own file.
        let picked = self.charts.draft.as_ref().filter(|d| d.picked);
        let target = match protocol {
            Some(p) => Some(
                self.draft_target()
                    .or_else(|| self.saved_chart_file())
                    .unwrap_or_else(|| p.chart_file()),
            ),
            None => self.charts.doc.spec_path.clone(),
        };
        let file = match (&target, protocol) {
            (Some(file), Some(p)) => file
                .strip_prefix(&p.dir)
                .unwrap_or(file)
                .display()
                .to_string(),
            (Some(file), None) => file.file_name().map_or_else(
                || file.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            (None, None) if self.editable_protocol_dir().is_some() => {
                brightfield_protocol::MANIFEST_FILENAME.to_string()
            }
            (None, _) => "This chart".to_string(),
        };
        let tiles = self.charts.doc.tile_names();
        let tile_of = |plot: &str| {
            tiles
                .iter()
                .find(|(path, _)| path == plot)
                .map_or_else(|| plot.to_string(), |(_, name)| name.clone())
        };
        let changes = target
            .as_deref()
            .map_or_else(Vec::new, |file| self.charts.doc.unsaved_changes(file));
        // The chart's edits first, the shelf's and the YAML editor's on the chart's spec, then
        // the Protocol's, so the question can count each kind and call each by its name.
        // A new chart is one edit, whatever was put on it: no file holds any
        // of it.
        let mut edits = match picked {
            Some(draft) => vec![format!("{} \u{b7} new, not saved yet", draft.name)],
            None => crate::versions::change_lines(&changes, &tile_of),
        };
        let editor_name = self.editor_unsaved_name();
        let editor_is_tests = self.editor_unsaved_is_tests();
        edits.extend(
            editor_name
                .clone()
                .filter(|_| !editor_is_tests)
                .or_else(|| {
                    // Saved from the editor, but only into the generated file. A step back since
                    // is what a Save writes in place of that text, so it is not listed
                    // (`the_close_question_leaves_out_editor_text_a_step_back_replaced`).
                    let name = target.as_deref()?.file_name()?.to_string_lossy();
                    let doc = &self.charts.doc;
                    (doc.generated_text_saved() && doc.stepped_back_to().is_none())
                        .then(|| name.into_owned())
                })
                .or_else(|| {
                    // Saved into the generated file of the chart behind a draft.
                    self.charts
                        .doc
                        .text_saved_behind_draft()
                        .then(|| self.opened_chart_keep_file())
                        .flatten()
                        .and_then(|file| Some(file.file_name()?.to_string_lossy().into_owned()))
                })
                .map(|name| format!("YAML editor \u{b7} {name} edited")),
        );
        let chart_edits = edits.len();
        if editor_is_tests {
            if let Some(name) = editor_name {
                edits.push(format!("YAML editor \u{b7} {name} edited"));
            }
        }
        edits.extend(self.charts.doc.grid_view_line());
        edits.extend(self.charts.doc.typed_lines());
        edits.extend(self.charts.doc.removal_lines());
        for step in self.dirty_step_sql_names() {
            edits.push(format!("Step SQL \u{b7} {step} edited"));
        }
        let mut file = file;
        if let Some(model) = self.model.as_ref() {
            if model.doc.file_edit_unsaved() {
                edits.push(format!(
                    "Model \u{b7} {} edited in the file view",
                    crate::discovery::MODEL_FILE
                ));
            } else if model.doc.run_waiting() {
                edits.push("Model \u{b7} not yet run since its last edit".to_string());
            }
            if target.is_none() && self.model_draft_unsaved() {
                file = crate::discovery::MODEL_FILE.to_string();
            }
        }
        if self.staged_protocol_dir().is_some() {
            edits.push("Not saved to a Protocols folder yet".to_string());
        }
        let protocol = self.open_protocol_dir().map_or_else(
            || match self.protocol.doc.model.protocol.as_str() {
                "" => "The Protocol".to_string(),
                name => name.to_string(),
            },
            |dir| display_name(&dir),
        );
        CloseQuestion {
            file,
            edits,
            chart_edits,
            protocol,
            not_kept: None,
            focused: None,
            before: crate::overlays::AskedBefore::Leaving,
        }
    }

    /// The close question while it is up, with what it says: a test hook, read
    /// beside the text the card paints.
    #[must_use]
    pub fn close_question(&self) -> Option<&CloseQuestion> {
        match &self.overlay {
            Some(Overlay::CloseQuestion(question)) => Some(question),
            _ => None,
        }
    }

    /// Let the next close request through without a question — for a close the
    /// window's host makes on its own account, as the screenshot countdown's
    /// is, and for the two answers of the question that close the window.
    pub fn allow_close(&mut self) {
        self.closing = true;
    }

    /// Whether the window has decided to close and lets the next close request through, as
    /// [`Self::allow_close`] decides it — a test hook.
    #[must_use]
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// **What each answer of the close question does** — the entry point the
    /// question's buttons and keys reach through, and one a test may drive.
    /// Each answer that goes, goes where the question was asked for
    /// ([`Self::leave`]): the window's close, Home, an open or a quit.
    ///
    /// - [`CloseAnswer::SaveAndClose`] saves the YAML editor's buffer when it
    ///   is edited, then writes as the Save verb does ([`Self::save_protocol`]:
    ///   `arcform.yaml`, its model and the chart beside them), and goes once
    ///   the unsaved mark is gone (`enter_saves_and_leaves`). A write that failed stays, with the banner
    ///   the write raised saying why; the question is closed so the banner can
    ///   be read, and the way out is dropped, so the next one asks again.
    /// - [`CloseAnswer::CloseWithoutSaving`] keeps the chart as a Save would
    ///   write it as a version of the chart file, which the Versions panel
    ///   lists as `closed unsaved` ([`crate::app::ChartDoc::keep_unsaved_at`]), with the
    ///   grid view and typed statements no file holds carried on it, and the
    ///   YAML editor's buffer as a version of its own file; then it goes.
    ///   Neither the chart file nor `arcform.yaml` is written. When the chart
    ///   cannot be kept the window stays and the question says why, and the
    ///   same answer given again goes with nothing kept.
    /// - [`CloseAnswer::KeepEditing`] leaves the window as it was, and drops
    ///   the way out: the edit stays drawn, the mark stays in the title. Before
    ///   the move into a new Protocols folder it is that question's own button,
    ///   which leaves the open Protocol where it is and moves the rest; Esc and
    ///   a click outside cancel that move instead ([`Self::dismiss_close_question`]).
    ///   A Save that fails there moves nothing, and a banner says so.
    pub fn answer_close_question(&mut self, ctx: &egui::Context, answer: CloseAnswer) {
        match answer {
            CloseAnswer::KeepEditing => {
                // An archive's Protocol whose open this cancels says nothing of the files handed
                // over with it.
                self.forget_rest_not_opened_for_leaving();
                self.put_the_question_down();
                // Keeping editing before the move into a new Protocols folder leaves the open
                // Protocol where it is, and the rest still move. Before a move to another node or
                // another chart, the canvas goes back to what the window holds.
                match self.leaving.take() {
                    Some(Leaving::MoveAll { from, to }) => {
                        self.move_all_protocols(ctx, &from, &to, true);
                    }
                    Some(Leaving::Focus { node, .. }) | Some(Leaving::OpenReport { node }) => {
                        self.put_the_canvas_back(&node)
                    }
                    Some(Leaving::OpenChart { chart, .. }) => self.put_the_canvas_back(&chart),
                    _ => {}
                }
            }
            CloseAnswer::CloseWithoutSaving => {
                let told = self.close_question().is_some_and(|q| q.not_kept.is_some());
                // The loss is chosen for the quit it answers, and for nothing else.
                self.unkept_accepted = told && matches!(self.leaving, Some(Leaving::Quit));
                let discarding_staged = self.staged_protocol_dir().is_some()
                    && self.leaving.as_ref().is_none_or(Leaving::replaces_document);
                let kept = if told || discarding_staged {
                    Ok(())
                } else {
                    self.keep_unsaved()
                };
                match kept {
                    Ok(()) => {
                        self.put_the_question_down();
                        let to = self.leaving.take().unwrap_or(Leaving::Close);
                        // Going somewhere else in this window: the buffer kept as a version is
                        // not carried into what opens next.
                        if !matches!(to, Leaving::Quit) {
                            self.drop_editor_buffer();
                            self.discard_dirty_step_sql_buffers();
                        }
                        self.go(ctx, to);
                    }
                    Err(why) => {
                        eprintln!("the unsaved chart could not be kept: {why}");
                        let mut question = match self.overlay.take() {
                            Some(Overlay::CloseQuestion(question)) => question,
                            _ => self.close_question_for_now(),
                        };
                        question.not_kept = Some(why);
                        self.overlay = Some(Overlay::CloseQuestion(question));
                    }
                }
            }
            CloseAnswer::SaveAndClose => {
                if self.staged_protocol_dir().is_some() && self.protocols_folder_ask.is_some() {
                    self.raise_protocols_folder_waiting();
                    ctx.request_repaint();
                    return;
                }
                self.put_the_question_down();
                let to = self.leaving.take().unwrap_or(Leaving::Close);
                if self.staged_protocol_dir().is_some()
                    && self.hold_for_protocols_folder(
                        ctx,
                        ProtocolsFolderThen::SaveAndLeave(to.clone()),
                    )
                {
                    return;
                }
                self.finish_save_and_leave(ctx, to);
            }
        }
        ctx.request_repaint();
    }

    /// Esc, or a click outside the card, on the close question: Keep editing, except before the
    /// move into a new Protocols folder, where it cancels the whole move. Nothing moves there; the
    /// Protocols folder stays the new one, and a banner says the old one's Protocols stayed. Only
    /// that question's own Keep editing button moves the rest and leaves the open one.
    pub fn dismiss_close_question(&mut self, ctx: &egui::Context) {
        if let Some(Leaving::MoveAll { from, .. }) = &self.leaving {
            let from = from.clone();
            self.put_the_question_down();
            self.leaving = None;
            self.say_protocols_stayed(&from, "The move was cancelled.");
            ctx.request_repaint();
        } else {
            self.answer_close_question(ctx, CloseAnswer::KeepEditing);
        }
    }

    /// Take the close question down, leaving any other overlay as it is.
    fn put_the_question_down(&mut self) {
        if matches!(self.overlay, Some(Overlay::CloseQuestion(_))) {
            self.overlay = None;
        }
    }

    /// Whether the YAML editor's dirty buffer holds the open Protocol's
    /// `tests.yaml` rather than a chart or panel spec. `tests.yaml` belongs to
    /// the Protocol as a whole, so moves within the same Protocol leave it open
    /// rather than evicting it into Versions (which only lists chart, panel,
    /// and manifest files).
    pub(super) fn editor_unsaved_is_tests(&self) -> bool {
        self.editor_unsaved()
            && self.charts.doc.editor_buffer().is_some_and(|(path, _)| {
                path.file_name()
                    .is_some_and(|n| n == crate::protocol_tests::TESTS_FILENAME)
            })
    }

    /// Whether the YAML editor holds unsaved chart/panel edits that an internal
    /// transition within the same Protocol would evict.
    pub(super) fn has_evictable_editor_work(&self) -> bool {
        self.editor_unsaved() && !self.editor_unsaved_is_tests()
    }

    /// Whether the chart document or YAML editor holds uncommitted work that an
    /// internal view/table/panel/model transition would evict (excluding the
    /// model pane's own draft and unsaved `tests.yaml` edits, which both belong
    /// to the Protocol rather than the chart or table being replaced).
    pub(super) fn has_evictable_chart_or_editor_work(&self) -> bool {
        self.charts.doc.has_unsaved_work() || self.has_evictable_editor_work()
    }

    /// The Save command as a notice names it: `Save (⌘S)`, with the registry's `save-protocol`
    /// keystroke as a keycap draws it on this host, or `Save` alone when the registry binds no
    /// key to it.
    pub(super) fn save_words(&self) -> String {
        crate::inspector::save_words()
    }

    /// **Say that a move inside the window was refused** because Versions
    /// could not keep the unsaved work it would drop, `why` being the store's
    /// reason: the one banner switching views, leaving a draft and New chart
    /// raise.
    pub(super) fn say_unsaved_not_kept(&mut self, why: &str) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(UNSAVED_NOT_KEPT_BANNER),
                Severity::Warning,
                "Could not keep unsaved edits in Versions",
            )
            .body(unsaved_not_kept_words(why, "switching"))
            .actions(unsaved_actions()),
        );
    }

    /// **Answer a click on a notice's Save or Discard** ([`unsaved_actions`]).
    /// The notice goes once nothing it is about is left unsaved.
    pub(super) fn answer_unsaved_notice(
        &mut self,
        ctx: &egui::Context,
        click: &NotificationActionClick,
    ) {
        let settled = match click.action.as_str() {
            SAVE_UNSAVED => {
                self.save_everything(ctx);
                !self.has_evictable_chart_or_editor_work()
            }
            DISCARD_UNSAVED => self.discard_unsaved(ctx),
            _ => return,
        };
        if settled {
            self.notifications.dismiss(click.notification);
            self.show_retyped_once_settled(ctx, click.notification);
        }
        ctx.request_repaint();
    }

    /// Take back each unsaved edit in view, newest first, as Step back does,
    /// put back each step being removed
    /// (`discard_on_a_notice_puts_back_a_step_being_removed` in
    /// `tests/new_chart_button.rs`), and let go of the YAML editor's text,
    /// saying so once. Whether nothing in view is left unsaved.
    ///
    /// Over a new chart that holds work, the new chart goes as a whole and the
    /// chart it took the place of comes back as it was left, its own unsaved
    /// edits with it
    /// (`discard_over_a_new_chart_leaves_the_edits_of_the_chart_it_replaced`
    /// in `tests/new_chart_button.rs`).
    fn discard_unsaved(&mut self, ctx: &egui::Context) -> bool {
        if self.charts.draft.is_some() && self.charts.doc.has_unsaved_chart_edit() {
            self.drop_evictable_editor_buffer();
            self.drop_the_draft();
            self.restore_settled_canvas();
            self.toasts
                .push(Toast::new(Severity::Info, "Discarded the new chart"));
            return true;
        }
        // Step back says each move it takes back; this says the whole of it.
        let toasts = std::mem::replace(&mut self.toasts, ToastLayer::new());
        while self.step_back(ctx) {}
        self.toasts = toasts;
        for step in self.charts.doc.removing_steps() {
            self.charts.doc.toggle_removal(&step);
        }
        self.drop_evictable_editor_buffer();
        // Text the YAML editor saved into the generated file is no move Step
        // back takes back: making the page again writes that file afresh
        // (`discard_takes_back_text_saved_into_the_generated_file` in
        // `tests/new_chart_button.rs`). Over a moved-to node the page is not
        // the one in view, so the text is left to Save.
        if self.charts.doc.generated_text_saved() && !self.holds_a_moved_node() {
            if let Err(e) = self.restore_opened_table_page() {
                eprintln!("the generated page could not be made again: {e}");
            }
        }
        let settled = !self.has_evictable_chart_or_editor_work();
        let (severity, said) = if settled {
            (Severity::Info, "Discarded the unsaved edits")
        } else {
            (
                Severity::Warning,
                "Some edits could not be discarded. Save them to go on.",
            )
        };
        self.toasts.push(Toast::new(severity, said));
        settled
    }

    /// Take down the notices that carry [`unsaved_actions`], as another
    /// document arrives.
    pub(super) fn dismiss_unsaved_notices(&mut self) {
        for id in UNSAVED_NOTICES {
            self.notifications.dismiss(NotificationId::new(id));
        }
        self.retyped_unsaved = None;
    }

    /// Take down the notices that carry [`unsaved_actions`] once the edits they
    /// are about are settled some other way, by the Save key or an undo, so
    /// their Discard is not left to act on a later edit
    /// (`a_notice_goes_with_its_edits_and_leaves_later_ones_alone` in
    /// `tests/new_chart_button.rs`). The notice about a retyped column still
    /// has to say how to see its new values, so it stays with no buttons.
    pub(super) fn settle_unsaved_notices(&mut self) {
        let showing = self.notifications.iter().any(|n| {
            !n.actions.is_empty() && UNSAVED_NOTICES.map(NotificationId::new).contains(&n.id)
        });
        if showing && !self.has_evictable_chart_or_editor_work() {
            self.take_down_unsaved_notices();
        }
    }

    /// Take down the notices that carry [`unsaved_actions`], leaving the one
    /// about a retyped column up with no buttons.
    pub(super) fn take_down_unsaved_notices(&mut self) {
        let retyped = self.retyped_unsaved.take();
        self.dismiss_unsaved_notices();
        if let Some((dataset, field)) = retyped {
            self.notifications
                .raise(super::situation::retyped_notice(&dataset, &field, false));
        }
    }

    /// Take down [`Self::say_unsaved_not_kept`]'s banner, once a move it
    /// refused has gone through.
    pub(super) fn unsaved_kept(&mut self) {
        self.notifications
            .dismiss(NotificationId::new(UNSAVED_NOT_KEPT_BANNER));
    }

    /// Keep the chart as a Save would write it as a version of its chart file,
    /// writing no file: the first half of a close without saving.
    ///
    /// # Errors
    ///
    /// Why it could not be kept: a window with no Protocol to keep the
    /// chart's versions beside, and [`crate::app::ChartDoc::keep_unsaved_at`]'s.
    pub(super) fn keep_unsaved(&mut self) -> Result<(), String> {
        // Versions lists chart, panel, and manifest files rather than tests.yaml.
        // Keep any chart/model edits first, then report explicitly that unsaved
        // tests.yaml edits cannot be kept in Versions so Close without saving and
        // a quit waiting on a run never discard them without a second confirmation.
        let tests_unsaved = self.editor_unsaved_is_tests();
        let kept = self.keep_unsaved_inner(true, !tests_unsaved);
        if tests_unsaved {
            kept?;
            return Err(crate::overlays::TESTS_YAML_NOT_KEPT.to_string());
        }
        kept
    }

    /// Keep uncommitted chart and YAML-editor edits in Versions without
    /// touching the model pane's own draft or a dirty `tests.yaml` buffer, for
    /// internal transitions that stay inside the same Protocol.
    pub(super) fn keep_unsaved_chart_and_editor(&mut self) -> Result<(), String> {
        let include_editor = !self.editor_unsaved_is_tests();
        self.keep_unsaved_inner(false, include_editor)
    }

    fn keep_unsaved_inner(
        &mut self,
        include_model: bool,
        include_editor: bool,
    ) -> Result<(), String> {
        let in_view = self.keep_unsaved_in_view(include_model, include_editor);
        // Kept last, so it is the newest version of its file: a draft no cell
        // was picked on is kept against the same one.
        let behind = self.keep_text_behind_the_draft();
        in_view.and(behind.map(|_| ()))
    }

    /// Keep text the YAML editor saved into the generated file of the chart a
    /// draft took the place of, as a version of the file a Save of that chart
    /// would write, answering that file. `None` while there is no such text.
    ///
    /// # Errors
    ///
    /// A window with no Protocol to keep it beside, and
    /// [`crate::app::ChartDoc::keep_text_at`]'s.
    pub(super) fn keep_text_behind_the_draft(&mut self) -> Result<Option<PathBuf>, String> {
        if !self.charts.doc.text_saved_behind_draft() {
            return Ok(None);
        }
        let file = self
            .opened_chart_keep_file()
            .ok_or_else(|| NO_PROTOCOL_TO_KEEP_BESIDE.to_string())?;
        let Some(stash) = self.charts.draft_stash.as_mut() else {
            return Ok(None);
        };
        let history = self.history.as_ref();
        let kept = self
            .charts
            .doc
            .with_stashed(stash, |doc| doc.keep_text_at(&file, history));
        self.charts.doc.versions_mut().invalidate();
        kept.map(|()| Some(file))
    }

    /// The file unsaved work on the held table's own chart is kept as a
    /// version of, a draft or a saved chart over it aside. `None` for a window
    /// with no Protocol to keep versions beside.
    fn opened_chart_keep_file(&self) -> Option<PathBuf> {
        let model = &self.protocol.doc.model;
        let Some(source) = model.source() else {
            // Never key unsaved pending steps against `arcform.yaml`: a
            // comment-only version recorded under the manifest path would count
            // against the manifest's retention bound and overwrite
            // `arcform.yaml` if restored. Key them under a dedicated
            // non-manifest companion path in the Protocol folder instead.
            return self
                .editable_protocol_dir()
                .map(|dir| dir.join(".brightfield-unsaved-steps.yaml"));
        };
        // Edits over a moved table are kept under that table's own dashboard
        // companion path, so they never collide with the opened table's chart
        // history or trap navigation.
        Some(match self.moved.as_ref() {
            Some(moved) => {
                let label = model
                    .tabular_label_of(&moved.node)
                    .or_else(|| model.label_of(&moved.node))
                    .unwrap_or(&moved.node);
                brightfield_model::panel_capture::table_dashboard_file(&source.dir, label)
            }
            None => source.chart_file(),
        })
    }

    /// [`Self::keep_unsaved_inner`] for the work in view: the YAML editor's
    /// buffer, the model pane's draft and the chart document's own.
    fn keep_unsaved_in_view(
        &mut self,
        include_model: bool,
        include_editor: bool,
    ) -> Result<(), String> {
        // Attempt each unsaved surface so a failure on one (for example, an
        // editor buffer) does not skip keeping the others in Versions.
        let mut first_err: Option<String> = None;
        if include_editor {
            if let Err(err) = self.keep_editor_buffer() {
                first_err.get_or_insert(err);
            }
        }
        if include_model {
            if let Err(err) = self.keep_model_draft() {
                first_err.get_or_insert(err);
            }
        }
        // A column kept while its page loaded is one of the edits kept.
        self.charts.doc.settle_shelf_keep();
        if !self.charts.doc.has_unsaved_work_in_view() {
            return first_err.map_or(Ok(()), Err);
        }
        // A Protocol's panel open from its tile is kept as a version of its
        // own file, the file its Save records versions against.
        if let Some(file) = self.open_tile_path() {
            let kept = self
                .charts
                .doc
                .keep_unsaved_at(&file, self.history.as_ref());
            self.charts.doc.versions_mut().invalidate();
            if let Err(err) = kept {
                first_err.get_or_insert(err);
            }
            return first_err.map_or(Ok(()), Err);
        }
        // A draft is kept as a version of the file its Save would write, and a
        // saved chart as one of its own file.
        let file = self.opened_chart_keep_file().map(|own| {
            self.draft_target()
                .or_else(|| self.saved_chart_file())
                .unwrap_or(own)
        });
        let Some(file) = file else {
            first_err.get_or_insert_with(|| NO_PROTOCOL_TO_KEEP_BESIDE.to_string());
            return first_err.map_or(Ok(()), Err);
        };
        let kept = self
            .charts
            .doc
            .keep_unsaved_at(&file, self.history.as_ref());
        // A version may have been recorded; the panel reads the store again.
        self.charts.doc.versions_mut().invalidate();
        if let Err(err) = kept {
            first_err.get_or_insert(err);
        }
        first_err.map_or(Ok(()), Err)
    }

    /// Keep the YAML editor's unsaved buffer as a version of the file it
    /// edits, in arcform's unsaved kind, writing no file: the editor's half of
    /// a close without saving. Nothing to keep when the buffer is its file's.
    ///
    /// # Errors
    ///
    /// A window given no store, and a store that does not take the version.
    pub(super) fn keep_editor_buffer(&mut self) -> Result<(), String> {
        if !self.editor_unsaved() {
            return Ok(());
        }
        let Some((file, text)) = self.charts.doc.editor_buffer().cloned() else {
            return Ok(());
        };
        let store = self
            .history
            .as_ref()
            .ok_or_else(|| crate::app::NO_STORE.to_string())?;
        brightfield_protocol::record_unsaved(store, &file, &text, &[])
            .map_err(|e| e.reason().to_string())?;
        self.charts.doc.versions_mut().invalidate();
        Ok(())
    }

    /// Close this window: let the request through and raise it.
    fn close_window(&mut self, ctx: &egui::Context) {
        // A map drafted over countries it added goes unsaved with the window,
        // as it goes with any other way out of its draft. The window is gone
        // before a toast would draw, so a failure is logged.
        if let Err(e) = self.take_back_an_unsaved_choropleth() {
            eprintln!("{}", draft_chart::choropleth_kept_sentence(&e));
        }
        if !self.choropleth_take_backs.is_empty() {
            eprintln!(
                "{}",
                draft_chart::choropleth_kept_sentence(
                    "a run or an open was still writing into the folder"
                )
            );
        }
        self.node_preview.clear_landed();
        let staged = self.staged_protocol_dir();
        if staged.is_some() {
            self.empty_documents();
        }
        if let Some(dir) = staged {
            self.discard_staged_dir(&dir);
        }
        self.cleanup_abandoned_staged_dirs();
        self.allow_close();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Complete `CloseAnswer::SaveAndClose` after any deferred Protocols-folder grant finishes:
    /// skip reopening a promoted staged Protocol when the destination replaces or leaves the
    /// document, and reopen it synchronously when the destination acts on the same Protocol so
    /// worker opens cannot empty the window under `AddSource`, `Focus`, `OpenChart`, `OpenReport`,
    /// `Move`, `Reload`, `CloseDraft`, or `ClosePlace`.
    pub(super) fn finish_save_and_leave(&mut self, ctx: &egui::Context, to: Leaving) {
        let reopen_promoted = if to.replaces_document() {
            PromoteReopen::None
        } else {
            PromoteReopen::Sync
        };
        // A Save that could only keep YAML text in Versions says so in a banner, which nobody
        // would read once a quit closed the window: that quit waits, and the next one goes
        // through (`quitting_with_a_save_that_only_kept_the_text_stays_to_say_so`). Any other way
        // out goes ahead with the banner up. An earlier Save's banner is taken down first, so it
        // holds nothing up.
        let text_kept = NotificationId::new(super::draft_save::TEXT_KEPT_BANNER);
        self.notifications.dismiss(text_kept);
        if self.save_for_close_with_reopen(ctx, reopen_promoted) {
            if matches!(to, Leaving::Quit) && self.notifications.iter().any(|n| n.id == text_kept) {
                return;
            }
            self.go(ctx, to);
        } else {
            // The save failed, so the way out is dropped, as Keep editing drops it.
            self.forget_rest_not_opened_for(&to);
            if let Leaving::MoveAll { from, .. } = &to {
                self.say_protocols_stayed(
                    from,
                    "The Protocol open could not be saved, so no Protocol was moved.",
                );
            }
        }
    }

    /// Save for the close question, answering whether the chart is written.
    ///
    /// [`Self::save_protocol`] raises its own banner for a Protocol or a chart
    /// it could not write, so those two say why already. It answers `None` for
    /// a window with no Protocol behind it (a chart spec, a shipped start) and
    /// for a Protocol it may not write to, where the Save verb writes no file
    /// and this cannot write one either; that window says so in a banner, with
    /// the greyed Save's own sentence, rather than closing over an edit it did
    /// not keep.
    fn save_for_close_with_reopen(
        &mut self,
        ctx: &egui::Context,
        reopen_promoted: PromoteReopen,
    ) -> bool {
        // An add's worker is rewriting the files each of these writes.
        if self.refuse_save_while_adding(ctx).is_some() {
            return false;
        }
        // The YAML editor's buffer first, as Cmd+S saves it; a window whose
        // only unsaved work was the buffer has nothing left to write. The model pane's draft and
        // dirty step SQL buffers are settled with it.
        if !self.save_editor_buffer()
            || !self.save_model_draft(ctx)
            || !self.save_dirty_step_sql_buffers(ctx)
        {
            return false;
        }
        if !self.has_unsaved_work() && self.staged_protocol_dir().is_none() {
            return true;
        }
        match self.save_protocol_with_reopen(ctx, reopen_promoted) {
            Some(Ok(_)) => !self.has_unsaved_work(),
            Some(Err(_)) => false,
            None => {
                // A held Protocol's failure goes up under the banner its next
                // good Save takes down.
                let (banner, title) = if self.held_protocol_dir().is_some() {
                    ("save-protocol", "Could not save changes")
                } else {
                    ("save-chart", "Could not save this chart")
                };
                let why = match self.availability_of(super::SAVE_PROTOCOL) {
                    Some(brightfield_keys::Availability::Missing(why)) => why,
                    _ => super::situation::NO_PROTOCOL_TO_SAVE_INTO.to_string(),
                };
                self.notifications.raise(
                    Notification::new(NotificationId::new(banner), Severity::Error, title)
                        .body(why),
                );
                false
            }
        }
    }

    /// Say, while `unrouted`, that the app menu's Quit could not be routed to this window, so
    /// Quit from the menu, and the key the menu takes for it (the registry's `quit` keystroke,
    /// ⌘Q on a Mac), end the app without the close question; take the banner down once it is
    /// routed. The banner names that key as this host draws it. The host calls it, since the
    /// menu is the host's (`the_menu_quit_banner_says_quit_will_not_ask`).
    pub fn say_menu_quit_unrouted(&mut self, unrouted: bool) {
        let id = NotificationId::new(MENU_QUIT_UNROUTED_BANNER);
        if unrouted {
            let quit = match crate::inspector::command_key(super::QUIT) {
                Some(key) => format!("Quit from the menu or with {key}"),
                None => "Quit from the menu".to_string(),
            };
            self.notifications.raise(
                Notification::new(id, Severity::Warning, MENU_QUIT_UNROUTED_TITLE).body(format!(
                    "{quit} may close Brightfield without asking about unsaved work. {} before \
                     you quit.",
                    self.save_words()
                )),
            );
        } else {
            self.notifications.dismiss(id);
        }
    }

    /// Where the window goes once the close question is answered, while the question is up — a
    /// test hook.
    #[must_use]
    pub fn leaving(&self) -> Option<&Leaving> {
        self.leaving.as_ref()
    }

    /// Put a fresh YAML editor in the old one's place, which drops its
    /// buffer: what a close without saving does to the buffer once it is kept,
    /// when the window then holds something else.
    pub(super) fn drop_editor_buffer(&mut self) {
        if let Some(editor) = self.charts.items.get_mut(&PaneKey::new(EDITOR)) {
            *editor = Box::new(crate::editor::EditorPane::new());
        }
        self.charts.doc.set_editor_buffer(None);
        self.charts.doc.set_editor_open_path(None);
    }

    /// Drop the YAML editor buffer during an internal transition within the
    /// same Protocol unless it holds unsaved `tests.yaml` edits.
    pub(super) fn drop_evictable_editor_buffer(&mut self) {
        if !self.editor_unsaved_is_tests() {
            self.drop_editor_buffer();
        }
    }

    /// Run `swap` (a same-Protocol `adopt_boot` transition such as moving
    /// between the Model view and a table's grid) while preserving cached test
    /// results and any unsaved `tests.yaml` file override so neither disappears
    /// across same-Protocol view switches. What the last run changed, and
    /// whether the console is the reader's own, are the Protocol's too.
    pub(super) fn keeping_same_protocol_tests_state<T>(
        &mut self,
        swap: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved_tests = std::mem::take(&mut self.protocol.doc.tests);
        let dirty_tests_override = self
            .editor_unsaved_is_tests()
            .then(|| self.charts.doc.editor_file_override().map(PathBuf::from))
            .flatten();
        let run_changes = self.run_changes.take();
        let ledger_opened_by_user = self.ledger_opened_by_user;
        let out = swap(self);
        self.run_changes = run_changes;
        self.ledger_opened_by_user = ledger_opened_by_user;
        self.protocol.doc.tests = saved_tests;
        if let Some(path) = dirty_tests_override {
            if self.editor_unsaved_is_tests() {
                self.charts.doc.set_editor_file_override(Some(path));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    /// A notice names Save with the key this host draws for the registry's `save-protocol`
    /// command, in place of a Mac's key spelt out for every platform.
    #[test]
    fn a_notice_names_save_with_the_hosts_key() {
        let said = crate::inspector::save_words();
        let key = crate::inspector::command_key(super::super::SAVE_PROTOCOL)
            .expect("the registry binds a key to save-protocol");
        assert_eq!(said, format!("Save ({key})"));
        assert!(!said.contains("Cmd+S"), "{said}");
        #[cfg(target_os = "macos")]
        assert_eq!(said, "Save (\u{2318}S)");
    }
}

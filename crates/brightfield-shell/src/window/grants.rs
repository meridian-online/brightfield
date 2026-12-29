//! The folders the window asks for: the question that asks where the
//! Protocols folder is, with what waits on its answer, and the folder grants
//! an open, a move or the sources browser needs before it goes ahead.

use std::path::PathBuf;

use meridian_egui::{Notification, NotificationId, Severity};

use super::{
    display_name, request_paths, AfterOpen, Leaving, MeridianApp, Move, Overlay,
    ProtocolOpenTelemetry, PREFERENCES_BANNER,
};

/// The banner saying an open waits on a folder the analyst has not granted.
pub const NEEDS_GRANT_BANNER: &str = "needs-grant";

/// That banner's title.
pub const NEEDS_GRANT_TITLE: &str = "Brightfield needs access to a folder";

/// The banner that says the managed edition has no Protocols folder yet, after the analyst
/// cancelled the panel that asks for it.
pub const NO_PROTOCOLS_FOLDER_BANNER: &str = "no-protocols-folder";

/// The banner that says the Protocols folder chosen before is out of reach this launch.
pub const PROTOCOLS_FOLDER_OUT_OF_REACH_BANNER: &str = "protocols-folder-out-of-reach";

/// What waits on the panel that asks where the Protocols folder is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ProtocolsFolderThen {
    /// New Protocol, whose sheet lists the Protocols folder: it opens once the folder is granted.
    NewProtocol,
    /// Saving a container-staged Protocol: once the folder is granted, edits are written and the
    /// staged Protocol moves into the Protocols folder.
    Save,
    /// Saving a container-staged Protocol from the close question before carrying out the way out
    /// it was asked for.
    SaveAndLeave(Leaving),
    /// An open of data that makes a Protocol of it in the Protocols folder, opened again once the
    /// folder is granted ([`MeridianApp::open_paths_knowing`]).
    Paths(Vec<PathBuf>, crate::telemetry::events::OpenHow),
    /// The same, held before the window leaves what it shows, so the close question over a draft
    /// is asked only once the open will go ahead
    /// (`a_draft_is_not_asked_about_for_an_open_the_folder_ask_drops`): once the folder is
    /// granted it leaves as the open would have ([`MeridianApp::leave`]).
    Open(
        crate::open_queue::OpenRequest,
        crate::telemetry::events::OpenHow,
    ),
    /// A Protocol archive chosen on this Mac, unpacked into the Protocols folder once it is
    /// granted, with the count of the files handed over beside it ([`MeridianApp::begin_archive`]).
    Archive(PathBuf, usize),
    /// A `brightfield://open` link, whose archive is downloaded into the Protocols folder once it
    /// is granted ([`MeridianApp::begin_link`]).
    Link(String),
}

impl ProtocolsFolderThen {
    /// What an open waiting on the ask is called in the banner a cancel raises, or `None` when no
    /// open waits.
    fn opening(&self) -> Option<String> {
        match self {
            Self::NewProtocol | Self::Save | Self::SaveAndLeave(_) => None,
            Self::Paths(paths, _) => paths.first().map(|p| display_name(p)),
            Self::Open(request, _) => request_paths(request).first().map(|p| display_name(p)),
            Self::Archive(archive, _) => Some(display_name(archive)),
            Self::Link(_) => Some("The link".to_string()),
        }
    }

    /// Whether this ask was triggered by saving a staged Protocol rather than opening or New
    /// Protocol.
    fn is_save(&self) -> bool {
        matches!(self, Self::Save | Self::SaveAndLeave(_))
    }
}

/// **The panel up for the Protocols-folder ask**, whose answer arrives on a later frame.
#[derive(Debug)]
pub(super) enum ProtocolsPanel {
    /// The grant panel asking again for the Protocols folder chosen before, out of reach.
    Again(PathBuf, crate::ask_grant::PanelAnswer),
    /// The first launch's panel, which proposes a name.
    First(crate::ask_grant::PanelAnswer),
}

/// The banner saying a move or the sources browser's grant waited on another grant ask and was not
/// carried out.
pub const GRANT_WAITING_BANNER: &str = "grant-waiting";

/// That banner's title.
const GRANT_WAITING_TITLE: &str = "Finish the open folder prompt first";

/// That banner's body.
const GRANT_WAITING_BODY: &str =
    "Brightfield is waiting for you to choose a folder. Try again once that prompt closes.";

/// **Folders an open needs granted before it goes ahead**, and what to do once they are: the
/// managed edition's ask, taken after the frame because the panel blocks.
pub(super) struct GrantAsk {
    /// The folders, asked for one at a time, in order.
    pub(super) folders: Vec<PathBuf>,
    /// The sentence the panel shows for a folder.
    pub(super) why: fn(&std::path::Path) -> String,
    /// What goes ahead once every folder is granted.
    pub(super) then: GrantThen,
    /// The folders granted so far, one for each of `folders` in turn.
    pub(super) granted: Vec<PathBuf>,
    /// The panel up for the next folder, while it is: its answer arrives on a later frame.
    pub(super) waiting: Option<crate::ask_grant::PanelAnswer>,
}

/// What a [`GrantAsk`] carries out once its folders are granted.
pub(super) enum GrantThen {
    /// A request off the open queue, taken again as it was first taken.
    Request(
        crate::open_queue::OpenRequest,
        crate::telemetry::events::OpenHow,
    ),
    /// What one gesture handed over, opened again ([`MeridianApp::open_path`]).
    Paths(Vec<PathBuf>, crate::telemetry::events::OpenHow),
    /// A saved Protocol, opened again ([`MeridianApp::open_protocol_path`]).
    Protocol(String, ProtocolOpenTelemetry),
    /// A move of the open Protocol's folder, made again.
    Move(Move),
    /// The sources browser's "Allow access to a folder…": the folder chosen joins its places.
    Browse,
    /// The folder a step's destination is in, picked in the Destination modal: the modal
    /// already holds the path, so nothing more is done.
    Destination,
    /// A Run held for the folders its steps write to: the run of the Protocol named, in
    /// this folder, started as it was asked for ([`MeridianApp::hold_run_for_destinations`]).
    Run {
        /// The Protocol's folder.
        dir: PathBuf,
        /// Its name.
        protocol: String,
        /// How it was asked for.
        kind: super::asset_gate::RunKind,
    },
    /// The Add / Edit database form waiting for access to a local SQLite or DuckDB folder
    /// before testing or saving.
    DatabaseForm(crate::database_form::DatabaseFormAction),
    /// Adding a saved local SQLite or DuckDB database to the open Protocol after folder consent.
    UseDatabaseInProtocol { id: String, protocol_dir: PathBuf },
}

impl MeridianApp {
    /// **Answer this window's grant asks with `asker` in place of the panel**: a test's stand-in,
    /// which is told the folder the panel would open on and the sentence it would show, and
    /// answers the folder chosen or `None` for a cancel. What it answers is granted as a panel's
    /// choice is.
    #[must_use]
    pub fn asking_grants_with(mut self, asker: Box<crate::ask_grant::Asker>) -> Self {
        self.grant_asker = Some(asker);
        self
    }

    /// **Raise this window's grant asks with `raise` in place of the Mac's panel**: a test's
    /// stand-in, told the folder the panel would open on and the sentence it would show, which
    /// answers where the panel's answer will land. The window reads that answer on a later frame,
    /// as it reads the Mac's panel's, and grants what it holds.
    #[must_use]
    pub fn asking_grants_by_panel_with(mut self, raise: Box<crate::ask_grant::PanelAsker>) -> Self {
        self.grant_panel = Some(raise);
        self
    }

    /// **Answer the panel that asks where the Protocols folder is with `asker`**: a test's
    /// stand-in, told the folder the panel would open on and the name it would propose, which
    /// answers the folder named or `None` for a cancel. What it answers is made, granted and kept
    /// as the Protocols folder, as the panel's answer is.
    #[must_use]
    pub fn asking_protocols_folder_with(
        mut self,
        asker: Box<crate::ask_grant::ProtocolsAsker>,
    ) -> Self {
        self.protocols_asker = Some(asker);
        self
    }

    /// **Raise the first launch's Protocols-folder panel with `raise` in place of the Mac's
    /// panel**: a test's stand-in, told the folder the panel would open on and the name it would
    /// propose, which returns where the panel's answer will land. The window reads that answer on
    /// a later frame, keeping the initial folder-grant sheet active across frames just as macOS
    /// does.
    #[must_use]
    pub fn asking_protocols_folder_by_panel_with(
        mut self,
        raise: Box<crate::ask_grant::ProtocolsPanelAsker>,
    ) -> Self {
        self.protocols_panel_asker = Some(raise);
        self
    }

    /// Whether a Protocols-folder sheet is currently queued or open.
    #[must_use]
    pub fn protocols_folder_panel_active(&self) -> bool {
        self.protocols_folder_ask.is_some() || self.protocols_panel.is_some()
    }

    /// Whether any native folder-grant or Protocols-folder panel is queued or active.
    pub(super) fn folder_panel_active(&self) -> bool {
        self.protocols_folder_panel_active()
            || self.grant_ask.is_some()
            || self.destination.panel_up()
    }

    /// Register a full-viewport modal layer at `Order::Foreground` while a native folder-grant or
    /// Protocols-folder sheet is active so egui hit-testing treats every underlying control as
    /// strictly blocked without dismissing the sheet on outside clicks.
    pub(super) fn draw_native_panel_modal_blocker(&self, ctx: &egui::Context) {
        if !self.folder_panel_active() {
            return;
        }
        crate::ask_grant::draw_native_panel_modal_blocker(ctx);
    }

    /// Whether this window has someone to answer the panel the Protocols folder would be asked
    /// for with: a person, where dialogs are allowed, or a test's stand-in for that panel. A
    /// folder chosen before but out of reach is asked for with the grant panel, and a first
    /// launch's with the panel that proposes a name.
    pub(super) fn can_ask_protocols_folder(&self) -> bool {
        let stand_in = if crate::protocols_dir::out_of_reach().is_some() {
            self.grant_asker.is_some() || self.grant_panel.is_some()
        } else {
            self.protocols_asker.is_some() || self.protocols_panel_asker.is_some()
        };
        stand_in || self.dialogs_allowed
    }

    /// **Take the Protocols-folder ask this frame left**: raise the panel (or its stand-in) on
    /// the analyst's Documents folder with [`crate::protocols_dir::PROPOSED_NAME`] proposed, and
    /// keep the folder named as the Protocols folder. A cancel leaves the door as it is, with a
    /// banner saying New Protocol asks again; a folder that cannot be made or granted is said in
    /// the Preferences banner, as Choose… says one.
    ///
    /// On the Mac the panel returns at once and its answer is read on a later frame, so the ask
    /// stands, holding the opens behind it, until the panel is answered.
    pub(super) fn answer_protocols_folder_ask(&mut self, ctx: &egui::Context) {
        let Some(then) = self.protocols_folder_ask.take() else {
            return;
        };
        self.yield_default_app_for_folder_panel();
        match self.protocols_panel.take() {
            Some(ProtocolsPanel::Again(dir, panel)) => {
                self.ask_protocols_folder_again(ctx, &dir, then, Some(panel));
            }
            Some(ProtocolsPanel::First(panel)) => {
                self.first_protocols_folder(ctx, then, Some(panel));
            }
            None => {
                if let Some(dir) = crate::protocols_dir::out_of_reach() {
                    self.ask_protocols_folder_again(ctx, &dir, then, None);
                } else if crate::protocols_dir::granted_root().is_some() {
                    // The folder may have come within reach since the ask was queued, a drive
                    // plugged back in.
                    self.go_ahead_with_protocols_folder(ctx, then);
                    ctx.request_repaint();
                } else {
                    self.first_protocols_folder(ctx, then, None);
                }
            }
        }
        // Answered: what was said to wait on it may be tried again now.
        if self.protocols_folder_ask.is_none() && self.grant_ask.is_none() {
            self.notifications
                .dismiss(NotificationId::new(GRANT_WAITING_BANNER));
        }
    }

    /// The first launch's Protocols-folder ask: the panel that proposes a name, or the answer to
    /// the one `waiting` names, and the folder named kept as the Protocols folder.
    fn first_protocols_folder(
        &mut self,
        ctx: &egui::Context,
        then: ProtocolsFolderThen,
        waiting: Option<crate::ask_grant::PanelAnswer>,
    ) {
        use crate::ask_grant::Asked;
        let on = crate::protocols_dir::documents();
        let proposed = crate::protocols_dir::PROPOSED_NAME;
        let asked = match waiting {
            Some(panel) => Asked::Later(panel),
            None => match self.protocols_asker.as_mut() {
                Some(asker) => Asked::Now(asker(&on, proposed)),
                None => match self.protocols_panel_asker.as_mut() {
                    Some(raise) => Asked::Later(raise(&on, proposed)),
                    None if self.dialogs_allowed => {
                        let wake = ctx.clone();
                        crate::ask_grant::begin_ask_for_protocols_folder(&on, proposed, move || {
                            wake.request_repaint();
                        })
                    }
                    None => Asked::Now(None),
                },
            },
        };
        let named = match asked {
            Asked::Now(named) => named,
            Asked::Later(panel) => match panel.take() {
                Some(named) => named,
                None => {
                    self.protocols_panel = Some(ProtocolsPanel::First(panel));
                    self.protocols_folder_ask = Some(then);
                    return;
                }
            },
            Asked::Busy => {
                self.protocols_folder_ask = Some(then);
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
        };
        let Some(dir) = named else {
            let body = match then.opening() {
                Some(what) => format!(
                    "{what} was not opened because Brightfield needs a folder to keep its \
                     Protocol in. Open it again to choose the folder, or pick one in Preferences."
                ),
                None if then.is_save() => "Brightfield needs a folder to save this Protocol in. \
                         Save again to choose the folder, or pick one in Preferences."
                    .to_string(),
                None => "Brightfield needs a folder to keep new Protocols in. Click New Protocol \
                         again to choose the folder, or pick one in Preferences."
                    .to_string(),
            };
            if let ProtocolsFolderThen::SaveAndLeave(to) = then {
                self.forget_rest_not_opened_for(&to);
            }
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER),
                    Severity::Info,
                    "No Protocols folder yet",
                )
                .body(body),
            );
            ctx.request_repaint();
            return;
        };
        match crate::protocols_dir::adopt(&dir) {
            Ok(said) => {
                self.notifications
                    .dismiss(NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER));
                self.notifications
                    .dismiss(NotificationId::new(PREFERENCES_BANNER));
                if let Some(said) = said {
                    self.notifications.raise(
                        Notification::new(
                            NotificationId::new(PREFERENCES_BANNER),
                            Severity::Info,
                            "The Protocols folder is set",
                        )
                        .body(said),
                    );
                }
                self.forget_door_listing();
                self.go_ahead_with_protocols_folder(ctx, then);
            }
            Err(why) => self.notifications.raise(
                Notification::new(
                    NotificationId::new(PREFERENCES_BANNER),
                    Severity::Error,
                    "The Protocols folder was not set",
                )
                .body(why),
            ),
        }
        ctx.request_repaint();
    }

    /// **Ask again for the Protocols folder chosen before, `dir`**, which is out of reach this
    /// launch: the grant panel opened on it, as an open's ask is. Granted, `then` goes ahead; a
    /// different folder chosen in the panel becomes the Protocols folder. A cancel keeps `dir` as
    /// the setting and says so.
    fn ask_protocols_folder_again(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        then: ProtocolsFolderThen,
        waiting: Option<crate::ask_grant::PanelAnswer>,
    ) {
        let mut waiting = waiting;
        let why = crate::ask_grant::why_protocols_again(dir);
        let Some(granted) = self.grant_answer(ctx, &mut waiting, dir, &why) else {
            // The panel is still up, or another is.
            if let Some(panel) = waiting {
                self.protocols_panel = Some(ProtocolsPanel::Again(dir.to_path_buf(), panel));
            }
            self.protocols_folder_ask = Some(then);
            return;
        };
        let Some(granted) = granted else {
            self.raise_protocols_out_of_reach(dir, then.opening().as_deref());
            if let ProtocolsFolderThen::SaveAndLeave(to) = then {
                self.forget_rest_not_opened_for(&to);
            }
            ctx.request_repaint();
            return;
        };
        if crate::protocols_dir::granted_root().is_none() {
            if let Err(why) = crate::protocols_dir::adopt(&granted) {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(PREFERENCES_BANNER),
                        Severity::Error,
                        "The Protocols folder was not set",
                    )
                    .body(why),
                );
                ctx.request_repaint();
                return;
            }
        }
        self.notifications
            .dismiss(NotificationId::new(PROTOCOLS_FOLDER_OUT_OF_REACH_BANNER));
        self.forget_door_listing();
        self.go_ahead_with_protocols_folder(ctx, then);
        ctx.request_repaint();
    }

    /// **Carry out what waited on the Protocols-folder ask**, now that the folder is granted.
    fn go_ahead_with_protocols_folder(&mut self, ctx: &egui::Context, then: ProtocolsFolderThen) {
        match then {
            ProtocolsFolderThen::NewProtocol => self.ask_new_protocol(),
            ProtocolsFolderThen::Save => self.save_everything_after_making(ctx),
            ProtocolsFolderThen::SaveAndLeave(to) => self.finish_save_and_leave(ctx, to),
            ProtocolsFolderThen::Paths(paths, how) => {
                let installed = self
                    .installed_extensions
                    .clone()
                    .unwrap_or_else(crate::data_file::installed_extensions);
                self.open_paths_knowing_how(ctx, paths, &installed, how);
            }
            ProtocolsFolderThen::Open(request, how) => self.leave_open(ctx, request, how),
            ProtocolsFolderThen::Archive(archive, others) => {
                self.begin_archive(ctx, &archive, others);
            }
            ProtocolsFolderThen::Link(link) => self.begin_link(ctx, &link),
        }
    }

    /// **Whether `then`, which writes a persistent Protocol in the Protocols folder, waits on the
    /// ask for that folder**: in the managed edition before one is granted, when this window can
    /// ask, the ask is queued for after the frame and `then` is carried out once the folder is
    /// granted.
    pub(super) fn hold_for_protocols_folder(
        &mut self,
        ctx: &egui::Context,
        then: ProtocolsFolderThen,
    ) -> bool {
        if crate::protocols_dir::granted_root().is_some() || !self.can_ask_protocols_folder() {
            return false;
        }
        // One ask at a time: an open made while the panel is up waits behind it, with the opens
        // held for the close question, and is taken again once it is answered. What cannot be
        // held as it was asked for is said not done, as a move waiting on a grant ask is.
        if self.protocols_folder_ask.is_some() {
            let request = match then {
                ProtocolsFolderThen::Paths(paths, how) => {
                    crate::open_queue::OpenRequest::of_paths(paths).map(|req| (req, Some(how)))
                }
                ProtocolsFolderThen::Open(request, how) => Some((request, Some(how))),
                ProtocolsFolderThen::Link(link) => Some((
                    crate::open_queue::OpenRequest::Link(link),
                    Some(crate::telemetry::events::OpenHow::Finder),
                )),
                ProtocolsFolderThen::SaveAndLeave(to) => {
                    self.forget_rest_not_opened_for(&to);
                    None
                }
                ProtocolsFolderThen::NewProtocol
                | ProtocolsFolderThen::Save
                | ProtocolsFolderThen::Archive(..) => None,
            };
            match request {
                Some(entry) => self.held_for_question.push(entry),
                None => self.raise_protocols_folder_waiting(),
            }
            return true;
        }
        self.yield_default_app_for_folder_panel();
        self.protocols_folder_ask = Some(then);
        ctx.request_repaint();
        true
    }

    /// Say that what was just asked for waits on the Protocols-folder panel that is up, and was
    /// not done.
    pub(super) fn raise_protocols_folder_waiting(&mut self) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(GRANT_WAITING_BANNER),
                Severity::Warning,
                GRANT_WAITING_TITLE,
            )
            .body(GRANT_WAITING_BODY),
        );
    }

    /// Say that the Protocols folder chosen before, `dir`, is out of reach, and why, naming the
    /// open that waited on it, `opening`, when one did.
    pub(super) fn raise_protocols_out_of_reach(
        &mut self,
        dir: &std::path::Path,
        opening: Option<&str>,
    ) {
        let why = match crate::grants::store().unreachable(dir) {
            Some(crate::grants::GrantError::Unmounted(_)) => {
                "it is on a drive that is not connected".to_string()
            }
            Some(crate::grants::GrantError::Unresolvable(_)) => {
                "it can no longer be found".to_string()
            }
            Some(crate::grants::GrantError::Io(e)) => e,
            None => "Brightfield does not have permission to open it".to_string(),
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(PROTOCOLS_FOLDER_OUT_OF_REACH_BANNER),
                Severity::Warning,
                "Brightfield cannot access the Protocols folder",
            )
            .body(match opening {
                Some(what) => format!(
                    "{what} was not opened: {} is the Protocols folder, and {why}. Open it again \
                     to allow access to the folder, or pick another folder in Preferences.",
                    dir.display()
                ),
                None => format!(
                    "{} is still the Protocols folder, but {why}. Click New Protocol to allow \
                     access to it again, or pick another folder in Preferences.",
                    dir.display()
                ),
            }),
        );
    }

    /// **Hold an open back until the folders it needs are granted**: `true` when `folders` is not
    /// empty, after which the banner names them and, unless the open is one that only reports,
    /// the panel asks for each after the frame, then `then` goes ahead. `false`, changing nothing,
    /// when nothing is needed.
    pub(super) fn hold_for_grants(
        &mut self,
        ctx: &egui::Context,
        folders: Vec<PathBuf>,
        why: fn(&std::path::Path) -> String,
        then: GrantThen,
    ) -> bool {
        if folders.is_empty() {
            return false;
        }
        // One ask at a time, and the banner names the folders the panel asks for. A request held
        // while another ask stands waits behind it with the opens held for the close question, and
        // is checked again once the ask is answered.
        if self.grant_ask.is_some() && !self.grant_report_only {
            let request = match then {
                GrantThen::Request(request, how) => Some((request, Some(how))),
                GrantThen::Paths(paths, how) => {
                    crate::open_queue::OpenRequest::of_paths(paths).map(|req| (req, Some(how)))
                }
                GrantThen::Protocol(path, telemetry) => Some((
                    crate::open_queue::OpenRequest::Path(PathBuf::from(path)),
                    match telemetry {
                        ProtocolOpenTelemetry::User(how) => Some(how),
                        ProtocolOpenTelemetry::Internal => None,
                    },
                )),
                GrantThen::Move(_)
                | GrantThen::Browse
                | GrantThen::Destination
                | GrantThen::Run { .. }
                | GrantThen::DatabaseForm(_)
                | GrantThen::UseDatabaseInProtocol { .. } => None,
            };
            match request {
                Some(entry) => self.held_for_question.push(entry),
                None => self.notifications.raise(
                    Notification::new(
                        NotificationId::new(GRANT_WAITING_BANNER),
                        Severity::Warning,
                        GRANT_WAITING_TITLE,
                    )
                    .body(GRANT_WAITING_BODY),
                ),
            }
            return true;
        }
        let named: Vec<String> = folders.iter().map(|f| f.display().to_string()).collect();
        self.notifications.raise(
            Notification::new(
                NotificationId::new(NEEDS_GRANT_BANNER),
                Severity::Warning,
                NEEDS_GRANT_TITLE,
            )
            .body(format!(
                "Nothing was opened yet. Allow access to {} to open your files.",
                named.join(" and ")
            )),
        );
        let to_ask: Vec<PathBuf> = match &self.grant_round {
            Some(asked) => folders.into_iter().filter(|f| !asked.contains(f)).collect(),
            None => folders,
        };
        if !self.grant_report_only && !to_ask.is_empty() {
            self.grant_ask = Some(GrantAsk {
                folders: to_ask,
                why,
                then,
                granted: Vec::new(),
                waiting: None,
            });
        }
        ctx.request_repaint();
        true
    }

    /// [`Self::hold_for_grants`] for opening `paths`, with the folders
    /// [`crate::open_queue::admit`] finds them needing.
    pub(super) fn hold_open_for_grants(
        &mut self,
        ctx: &egui::Context,
        paths: &[PathBuf],
        why: fn(&std::path::Path) -> String,
        then: GrantThen,
    ) -> bool {
        match crate::open_queue::admit(paths, crate::grants::store()) {
            crate::open_queue::OpenOutcome::Opened => false,
            crate::open_queue::OpenOutcome::NeedsGrant(folders) => {
                self.hold_for_grants(ctx, folders, why, then)
            }
        }
    }

    /// Ask for one folder: the stand-in's answer, else the panel's where dialogs are allowed,
    /// else a cancel. What is chosen is not yet granted.
    fn ask_one_grant(
        &mut self,
        ctx: &egui::Context,
        folder: &std::path::Path,
        why: &str,
    ) -> crate::ask_grant::Asked {
        use crate::ask_grant::Asked;
        if let Some(asker) = self.grant_asker.as_mut() {
            return Asked::Now(asker(folder, why));
        }
        if let Some(raise) = self.grant_panel.as_mut() {
            return Asked::Later(raise(folder, why));
        }
        if !self.dialogs_allowed {
            return Asked::Now(None);
        }
        let wake = ctx.clone();
        crate::ask_grant::begin_ask_for(folder, why, move || wake.request_repaint())
    }

    /// **The answer to the grant ask for `folder`**: to the panel `waiting` names when one is up,
    /// else to a new ask. `Some` once it is answered, holding the folder granted or `None` for a
    /// cancel or a grant that could not be made. `None` while a panel is up, with `waiting` set
    /// to it, and while another panel is, to ask again on a later frame.
    fn grant_answer(
        &mut self,
        ctx: &egui::Context,
        waiting: &mut Option<crate::ask_grant::PanelAnswer>,
        folder: &std::path::Path,
        why: &str,
    ) -> Option<Option<PathBuf>> {
        use crate::ask_grant::Asked;
        let asked = match waiting.take() {
            Some(panel) => Asked::Later(panel),
            None => self.ask_one_grant(ctx, folder, why),
        };
        let chosen = match asked {
            Asked::Now(chosen) => chosen,
            Asked::Later(panel) => match panel.take() {
                Some(chosen) => chosen,
                None => {
                    *waiting = Some(panel);
                    return None;
                }
            },
            Asked::Busy => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return None;
            }
        };
        Some(chosen.and_then(|c| crate::ask_grant::grant_chosen(&c)))
    }

    /// **Take the grant ask this frame left**: ask for each folder in turn and, once every one is
    /// granted, carry out what waited on them. A folder cancelled leaves the banner standing and
    /// opens nothing. What goes ahead is checked again, and a folder it still needs (the analyst
    /// chose another) is reported rather than asked for again.
    ///
    /// On the Mac the panel returns at once and its answer is read on a later frame, so the ask
    /// stands, holding the opens behind it, until the panel is answered. No modal loop runs
    /// inside the frame: one run while a drop's drag is still tracked aborts the app.
    pub(super) fn answer_grant_ask(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.grant_ask.take() else {
            return;
        };
        self.yield_default_app_for_folder_panel();
        while ask.granted.len() < ask.folders.len() {
            let folder = ask.folders[ask.granted.len()].clone();
            let why = (ask.why)(&folder);
            match self.grant_answer(ctx, &mut ask.waiting, &folder, &why) {
                // The panel is still up.
                None => {
                    self.grant_ask = Some(ask);
                    return;
                }
                Some(Some(chosen)) => ask.granted.push(chosen),
                Some(None) => {
                    // What waited on this ask may be tried again now.
                    self.notifications
                        .dismiss(NotificationId::new(GRANT_WAITING_BANNER));
                    // A run held for the folder did not start, and its banner says why.
                    if matches!(ask.then, GrantThen::Run { .. }) {
                        self.note_run_not_started();
                    }
                    return;
                }
            }
        }
        // What waited on this ask may be tried again now.
        self.notifications
            .dismiss(NotificationId::new(GRANT_WAITING_BANNER));
        let granted = std::mem::take(&mut ask.granted);
        self.notifications
            .dismiss(NotificationId::new(NEEDS_GRANT_BANNER));
        let mut round = ask.folders.clone();
        round.extend(granted.iter().cloned());
        self.grant_round = Some(round);
        match ask.then {
            GrantThen::Request(request, how) => self.take_or_ask_how(ctx, request, how),
            GrantThen::Paths(paths, how) => {
                let installed = self
                    .installed_extensions
                    .clone()
                    .unwrap_or_else(crate::data_file::installed_extensions);
                self.open_paths_knowing_how(ctx, paths, &installed, how);
            }
            GrantThen::Protocol(path, telemetry) => {
                self.open_protocol_path_then(ctx, &path, telemetry, Some(AfterOpen::Nothing));
            }
            GrantThen::Move(to) => self.move_when_granted(ctx, to),
            GrantThen::Destination => {}
            GrantThen::Run {
                dir,
                protocol,
                kind,
            } => {
                // The panel takes any folder, so what the run writes to is read again:
                // one still out of reach leaves the run unstarted under its banner, and
                // the next Run asks again.
                let still = crate::grants::store()
                    .needs(&crate::destination_picker::local_writes_outside(&dir));
                if still.is_empty() {
                    self.notifications
                        .dismiss(NotificationId::new("run-protocol"));
                    self.gate_run_with_access(ctx, dir, protocol, kind);
                } else {
                    self.note_run_not_started();
                }
            }
            GrantThen::Browse => {
                if let (Some(Overlay::SourcesBrowser(open)), Some(folder)) =
                    (self.overlay.as_mut(), granted.first())
                {
                    open.sheet.browser.show_granted(
                        crate::sources_browser::places(),
                        folder,
                        &crate::sources_browser::Disk,
                    );
                }
            }
            GrantThen::DatabaseForm(action) => {
                self.resume_database_form_after_grant(ctx, action);
            }
            GrantThen::UseDatabaseInProtocol { id, protocol_dir } => {
                self.resume_use_database_after_grant(ctx, id, protocol_dir);
            }
        }
        self.grant_round = None;
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_banner_titles_fit_one_line_and_use_no_sandbox_words() {
        for said in [NEEDS_GRANT_TITLE, GRANT_WAITING_TITLE, GRANT_WAITING_BODY] {
            assert!(
                !said.to_lowercase().contains("grant"),
                "sandbox wording in {said:?}"
            );
        }
        for title in [NEEDS_GRANT_TITLE, GRANT_WAITING_TITLE] {
            assert!(title.chars().count() < 52, "{title:?} is too long a title");
        }
    }
}

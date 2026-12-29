//! The window's side of the Destination modal ([`crate::destination_picker`]):
//! what it was opened for, the system's panel and folder access it asks for, and the
//! Credentials sheet it steps aside for.
//!
//! Esc and a click outside the modal drop it with nothing started or changed.
//! Dropping it stops a listing under way.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use meridian_egui::{ModalChrome, ModalLayer};

use super::grants::{GrantAsk, GrantThen};
use super::operation_host::Taken;
use super::{MeridianApp, Overlay};
use crate::ask_grant::{Asked, DestinationAsker, PanelAnswer};
use crate::destination_picker::{
    self, ChosenDestination, DestinationAsk, DestinationEffect, DestinationModal,
    DestinationOptions,
};
use crate::operation_ui::{OperationUi, Start};
use crate::secrets::CredentialsVault;
use crate::storage_browser::{
    ArcStorageLister, StorageCancel, StorageFailure, StorageLister, StorageListing, StorageRequest,
};

/// The headline of the banner over a Run held for a folder one of its steps writes to.
pub const RUN_NEEDS_FOLDER: &str = "Run needs access to a folder";

/// An operation waiting on where it writes, with what it was started from.
pub(super) type Starting = (
    &'static OperationUi,
    Start,
    Option<String>,
    Option<Vec<Taken>>,
);

/// What the destination chosen is given to.
enum DestinationFor {
    /// An operation that has not begun its draft.
    Start(Starting),
    /// A remote-writing operator waiting on its initial remote destination.
    StartOperator(&'static crate::operator_ui::OperatorUi),
    /// The value named of the operation being made.
    Draft(&'static str),
    /// The field named of the operator form.
    Operator(String),
}

/// The modal, and what it was opened for.
pub(super) struct DestinationSheet {
    modal: DestinationModal,
    then: DestinationFor,
    /// The path outside the Protocol's folder last picked in the system's panel, whose
    /// folder has been asked for: Continue does not ask for it again.
    asked_for: Option<PathBuf>,
    /// The Protocol it was opened over: another one's modal answers nothing.
    protocol_dir: Option<PathBuf>,
}

/// What the window keeps for the modal beside the modal itself.
#[derive(Default)]
pub(super) struct DestinationHost {
    /// The modal while the Credentials sheet it opened is up.
    aside: Option<Box<DestinationSheet>>,
    /// Whether the system's panel is asked for and not yet answered.
    asked: bool,
    /// The panel's answer, once it is raised.
    panel: Option<PanelAnswer>,
    /// A test's stand-in for the panel.
    asker: Option<Box<DestinationAsker>>,
    /// A test's stand-in for arc's listing.
    lister: Option<Arc<dyn StorageLister>>,
}

impl DestinationHost {
    /// Whether the system's panel is up, or about to be.
    pub(super) const fn panel_up(&self) -> bool {
        self.asked
    }
}

/// The lister of a window with no engine to list with.
struct NoEngine;

impl StorageLister for NoEngine {
    fn list(
        &self,
        _: &StorageRequest,
        _: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure> {
        Err(StorageFailure {
            code: "storage_error".to_string(),
            message: "Brightfield's engine is not available in this window.".to_string(),
        })
    }
}

/// Draw the modal out of line, so that `overlay_ui`'s stack frame stays small in a
/// debug build. What it asks for, and whether it closes.
#[inline(never)]
pub(super) fn draw_destination_overlay(
    ctx: &egui::Context,
    sheet: &mut DestinationSheet,
    vault: &CredentialsVault,
) -> (DestinationEffect, bool) {
    let chrome = ModalChrome::new()
        .title(sheet.modal.title())
        .enter_hint(sheet.modal.enter_hint(ctx))
        .esc_hint("cancel");
    let shown = ModalLayer::show(ctx, "bf-overlay-destination", &chrome, |ui| {
        sheet.modal.show(ui, vault, sheet.protocol_dir.as_deref())
    });
    (shown.inner, shown.dismissed)
}

impl MeridianApp {
    /// List remote folders with `lister` in place of arc: a test's stand-in.
    #[doc(hidden)]
    #[must_use]
    pub fn listing_storage_with(mut self, lister: Arc<dyn StorageLister>) -> Self {
        self.destination.lister = Some(lister);
        self
    }

    /// Answer the panel a destination is picked in with `asker`: a test's stand-in.
    #[doc(hidden)]
    #[must_use]
    pub fn asking_destinations_with(mut self, asker: Box<DestinationAsker>) -> Self {
        self.destination.asker = Some(asker);
        self
    }

    /// The Destination modal, while it is open.
    #[doc(hidden)]
    pub fn destination_modal_mut(&mut self) -> Option<&mut DestinationModal> {
        match self.overlay.as_mut() {
            Some(Overlay::Destination(sheet)) => Some(&mut sheet.modal),
            _ => None,
        }
    }

    /// Open the Destination modal over a step that writes `table_slug`, without
    /// starting an operation behind it: a test hook, for a harness that draws the
    /// sheet.
    #[doc(hidden)]
    pub fn show_destination_sheet(
        &mut self,
        options: DestinationOptions,
        table_slug: &str,
        directory: bool,
    ) {
        let modal = DestinationModal::new(options, table_slug, directory, self.storage_lister());
        self.overlay = Some(Overlay::Destination(Box::new(DestinationSheet {
            modal,
            then: DestinationFor::Draft("to"),
            asked_for: None,
            protocol_dir: self.held_protocol_dir(),
        })));
    }

    fn storage_lister(&self) -> Arc<dyn StorageLister> {
        if let Some(lister) = &self.destination.lister {
            return lister.clone();
        }
        match &self.runner {
            Some(runner) => Arc::new(ArcStorageLister::new(runner.clone())),
            None => Arc::new(NoEngine),
        }
    }

    fn open_destination(
        &mut self,
        ctx: &egui::Context,
        modal: DestinationModal,
        then: DestinationFor,
    ) {
        self.overlay = Some(Overlay::Destination(Box::new(DestinationSheet {
            modal,
            then,
            asked_for: None,
            protocol_dir: self.held_protocol_dir(),
        })));
        ctx.request_repaint();
    }

    /// Ask where an operation over `table` writes, before it begins its draft.
    pub(super) fn ask_destination_to_start(
        &mut self,
        ctx: &egui::Context,
        options: DestinationOptions,
        table: &str,
        starting: Starting,
    ) {
        let slug = crate::generated::slug(table);
        // A step that writes only folders names no extension.
        let directory = options.allow_directory && options.default_ext.is_empty();
        let modal = DestinationModal::new(options, &slug, directory, self.storage_lister());
        self.open_destination(ctx, modal, DestinationFor::Start(starting));
    }

    /// Ask again where the operation being made writes, for its value `key`.
    pub(super) fn ask_destination_of_draft(
        &mut self,
        ctx: &egui::Context,
        key: &'static str,
        ask: DestinationAsk,
    ) {
        let Some(making) = self.charts.doc.making() else {
            return;
        };
        let slug = crate::generated::slug(making.draft.on.as_deref().unwrap_or_default());
        let held = making.draft.value(key).unwrap_or_default().to_string();
        let credential = making.credential_for(&held).map(str::to_string);
        let modal = DestinationModal::new(ask.options, &slug, ask.directory, self.storage_lister())
            .holding(&held, credential, ask.layer);
        self.open_destination(ctx, modal, DestinationFor::Draft(key));
    }

    /// Ask where a remote-writing operator writes, before its form opens.
    pub(super) fn ask_destination_to_start_operator(
        &mut self,
        ctx: &egui::Context,
        slot: &'static crate::operator_ui::OperatorUi,
        allow_directory: bool,
    ) {
        let options = DestinationOptions {
            default_ext: "",
            allow_directory,
            allow_remote: true,
            inside_only: false,
        };
        let modal = DestinationModal::new(options, "file", allow_directory, self.storage_lister())
            .remote_only(true, false, None);
        self.open_destination(ctx, modal, DestinationFor::StartOperator(slot));
    }

    /// Ask where the operator in the form writes or reads, for its field `key`.
    pub(super) fn ask_destination_of_operator(
        &mut self,
        ctx: &egui::Context,
        key: String,
        ask: DestinationAsk,
    ) {
        let Some(making) = self.charts.doc.making_operator() else {
            return;
        };
        let slug = crate::generated::slug(&making.draft.step_name);
        let held = making
            .draft
            .with
            .get(&key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let credential = if ask.remote_only {
            crate::operator_ui::web_creds::active_store_credential_id(
                &making.draft,
                &making.secret_picks,
                &making.protocol_bindings,
            )
        } else {
            None
        };
        let mut modal =
            DestinationModal::new(ask.options, &slug, ask.directory, self.storage_lister());
        if ask.remote_only {
            modal = modal.remote_only(ask.allow_file_servers, ask.pick_existing_folder, ask.title);
        }
        let modal = modal.holding(&held, credential, ask.layer);
        self.open_destination(ctx, modal, DestinationFor::Operator(key));
    }

    /// Carry out what the modal asked for on this frame.
    pub(super) fn perform_destination_effect(
        &mut self,
        ctx: &egui::Context,
        effect: DestinationEffect,
    ) {
        match effect {
            DestinationEffect::None => {}
            DestinationEffect::BrowseLocal => {
                self.destination.asked = true;
                ctx.request_repaint();
            }
            DestinationEffect::AddCredentials => {
                if let Some(Overlay::Destination(sheet)) = self.overlay.take() {
                    self.destination.aside = Some(sheet);
                }
                self.open_credentials(ctx);
            }
            DestinationEffect::Continue(chosen) => {
                if let Some(Overlay::Destination(sheet)) = self.overlay.take() {
                    let outside = sheet.modal.outside(sheet.protocol_dir.as_deref());
                    self.take_destination(ctx, sheet.then, chosen);
                    if let Some(outside) =
                        outside.filter(|path| sheet.asked_for.as_ref() != Some(path))
                    {
                        self.allow_destination(ctx, &outside, false);
                    }
                }
            }
        }
    }

    fn take_destination(
        &mut self,
        ctx: &egui::Context,
        then: DestinationFor,
        chosen: ChosenDestination,
    ) {
        match then {
            DestinationFor::Start((spec, start, column, taken)) => {
                self.start_operation_taking(ctx, spec, start, column, taken, Some(chosen));
            }
            DestinationFor::StartOperator(slot) => {
                self.start_operator_taking(slot, ctx, None, Some(chosen));
            }
            DestinationFor::Draft(key) => {
                if let Some(making) = self.charts.doc.making_mut() {
                    making.draft.set(key, chosen.path.clone());
                    making.destination = Some(chosen);
                }
            }
            DestinationFor::Operator(key) => {
                let vault = &self.credentials_vault;
                if let Some(making) = self.charts.doc.making_operator_mut() {
                    if chosen.credential.is_some()
                        || destination_picker::RemoteService::of_address(&chosen.path).is_some()
                        || destination_picker::is_file_server_address(&chosen.path)
                        || destination_picker::is_http_address(&chosen.path)
                    {
                        making.take_remote_destination(&key, &chosen, vault);
                    } else {
                        making.take_destination(&key, &chosen.path);
                    }
                }
            }
        }
        ctx.request_repaint();
    }

    /// Close the modal, or drop it while the Credentials sheet stands over it, when
    /// another document arrives: what it was opened for was the last one's
    /// (`another_document_closes_the_modal_and_the_one_set_aside`).
    pub(super) fn drop_destination(&mut self) {
        self.destination.aside = None;
        if matches!(self.overlay, Some(Overlay::Destination(_))) {
            self.overlay = None;
        }
    }

    /// **The modal's part of a frame**: drop it once the Protocol it was opened over
    /// has gone, bring it back when the Credentials sheet closes, and raise or read the
    /// system's panel.
    pub(super) fn destination_frame(&mut self, ctx: &egui::Context) {
        let held = self.held_protocol_dir();
        if matches!(&self.overlay, Some(Overlay::Destination(sheet)) if sheet.protocol_dir != held)
        {
            self.overlay = None;
        }
        if self.overlay.is_none() {
            if let Some(sheet) = self.destination.aside.take() {
                if sheet.protocol_dir == held {
                    self.overlay = Some(Overlay::Destination(sheet));
                    ctx.request_repaint();
                }
            }
        }
        if self.destination.asked {
            self.answer_destination_panel(ctx, held.as_deref());
        }
    }

    fn answer_destination_panel(&mut self, ctx: &egui::Context, protocol_dir: Option<&Path>) {
        let asked = match self.destination.panel.take() {
            Some(panel) => Asked::Later(panel),
            None => self.raise_destination_panel(ctx, protocol_dir),
        };
        let picked = match asked {
            Asked::Now(picked) => picked,
            Asked::Later(panel) => match panel.take() {
                Some(picked) => picked,
                None => {
                    self.destination.panel = Some(panel);
                    return;
                }
            },
            Asked::Busy => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
        };
        self.destination.asked = false;
        ctx.request_repaint();
        let (Some(picked), Some(modal)) = (picked, self.destination_modal_mut()) else {
            return;
        };
        modal.take_local_pick(&picked, protocol_dir);
        let directory = modal.directory();
        let outside = modal.outside(protocol_dir);
        if let Some(Overlay::Destination(sheet)) = self.overlay.as_mut() {
            sheet.asked_for.clone_from(&outside);
        }
        if let Some(outside) = outside {
            // Only a folder panel's answer is the folder itself.
            self.allow_destination(ctx, &outside, directory);
        }
    }

    fn raise_destination_panel(
        &mut self,
        ctx: &egui::Context,
        protocol_dir: Option<&Path>,
    ) -> Asked {
        let on = destination_picker::browse_from(protocol_dir);
        let Some(modal) = self.destination_modal_mut() else {
            return Asked::Now(None);
        };
        let (proposed, directory) = (modal.proposed_name(), modal.directory());
        if let Some(asker) = self.destination.asker.as_mut() {
            return Asked::Now(asker(&on, &proposed, directory));
        }
        if !self.dialogs_allowed {
            return Asked::Now(None);
        }
        let wake = ctx.clone();
        crate::ask_grant::begin_ask_for_destination(&on, &proposed, directory, move || {
            wake.request_repaint();
        })
    }

    /// **Hold a Run for the folders its steps write to**, in an edition that needs access
    /// to them: a Protocol opened again, or written elsewhere, may hold a step whose
    /// destination outside its folder no ask has covered, and DuckDB's refusal part way
    /// through a run says less than the ask does. `None` when no such folder is
    /// still to be allowed, which is so in an edition that reads any path
    /// (`store_pre_run_check_asks_grant_for_ungranted_outside_local_sink`). `Some(true)` when
    /// the run waits on the ask, to start once each folder is allowed
    /// ([`GrantThen::Run`]); a folder not allowed leaves the run unstarted with the
    /// banner raised here. `Some(false)` when another folder is already being asked for.
    pub(super) fn hold_run_for_destinations(
        &mut self,
        ctx: &egui::Context,
        dir: &Path,
        protocol: &str,
        kind: super::asset_gate::RunKind,
    ) -> Option<bool> {
        use meridian_egui::{Notification, NotificationId, Severity};
        let folders = crate::grants::store().needs(&destination_picker::local_writes_outside(dir));
        if folders.is_empty() {
            return None;
        }
        if let Some(ask) = &self.grant_ask {
            // A second press while this run's own ask stands is the same press.
            let this_run = matches!(&ask.then, GrantThen::Run { dir: held, .. } if held == dir);
            if !this_run {
                self.note_run_not_started();
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new("run-protocol"),
                        Severity::Warning,
                        RUN_NEEDS_FOLDER,
                    )
                    .body(
                        "Brightfield is waiting for you to choose another folder. Run again \
                         once that prompt closes.",
                    ),
                );
                ctx.request_repaint();
            }
            return Some(this_run);
        }
        let named: Vec<String> = folders.iter().map(|f| f.display().to_string()).collect();
        self.notifications.raise(
            Notification::new(
                NotificationId::new("run-protocol"),
                Severity::Warning,
                RUN_NEEDS_FOLDER,
            )
            .body(format!(
                "A step of this Protocol writes to {}. Allow access to run it.",
                named.join(" and ")
            )),
        );
        self.grant_ask = Some(GrantAsk {
            folders,
            why: crate::ask_grant::why_destination,
            then: GrantThen::Run {
                dir: dir.to_path_buf(),
                protocol: protocol.to_string(),
                kind,
            },
            granted: Vec::new(),
            waiting: None,
        });
        ctx.request_repaint();
        Some(true)
    }

    /// **Keep access to where a step outside the Protocol's folder writes**, in an edition
    /// that needs it. A folder `picked` in the system's panel is kept as it is. A typed
    /// path brings no access with it, and a save panel gives access to one file, once,
    /// which a later run writes again, so for those the folder is asked for. A cancel
    /// keeps the path: the run is what needs the access.
    fn allow_destination(&mut self, ctx: &egui::Context, outside: &Path, picked: bool) {
        let folders = crate::grants::store().needs(&[outside.to_path_buf()]);
        if folders.is_empty() {
            return;
        }
        if picked && crate::ask_grant::grant_chosen(outside).is_some() {
            return;
        }
        if self.grant_ask.is_none() {
            self.grant_ask = Some(GrantAsk {
                folders,
                why: crate::ask_grant::why_destination,
                then: GrantThen::Destination,
                granted: Vec::new(),
                waiting: None,
            });
            ctx.request_repaint();
        }
    }
}

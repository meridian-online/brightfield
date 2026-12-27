//! Preferences and what the sheet reaches: choosing the Protocols folder and
//! moving the old folder's Protocols into the new one, the default-app
//! question and asking macOS, and the window's usage telemetry.

use std::path::PathBuf;

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use super::{
    classify_protocol_run_outcome, consume_token, DefaultAppQuestion, Leaving, MeridianApp,
    Overlay, OPEN_PREFERENCES,
};

/// The banner that says a folder chosen in Preferences was not taken as the Protocols folder,
/// and why.
pub const PREFERENCES_BANNER: &str = "preferences";

/// The banner that says what moving the old Protocols folder's Protocols did, when not all of
/// them moved or something did not follow one.
pub const MOVE_ALL_BANNER: &str = "move-all-protocols";

/// The banner that says Brightfield could not be made the default app, or which kinds of file
/// macOS left with the apps they had.
pub const DEFAULT_APP_BANNER: &str = "default-app";

/// Whether `dir` is inside `folder`, as written or once both are resolved. A folder is not inside
/// itself: a move takes the Protocols in the old folder, never the old folder.
fn is_within(dir: &std::path::Path, folder: &std::path::Path) -> bool {
    let inside = |d: &std::path::Path, f: &std::path::Path| d != f && d.starts_with(f);
    match (dir.canonicalize(), folder.canonicalize()) {
        (Ok(d), Ok(f)) => inside(&d, &f),
        _ => inside(dir, folder),
    }
}

/// The variable that sets the Protocols folder for this launch, when it is set: Preferences then
/// shows the folder and does not change the setting.
pub(super) fn protocols_dir_override() -> Option<&'static str> {
    std::env::var_os(crate::protocols_dir::PROTOCOLS_DIR_VAR)
        .filter(|v| !v.is_empty())
        .map(|_| crate::protocols_dir::PROTOCOLS_DIR_VAR)
}

impl MeridianApp {
    /// Raise the banner that says the Protocols in the old Protocols folder `from` stayed where
    /// they are, after `why`.
    pub(super) fn say_protocols_stayed(&mut self, from: &std::path::Path, why: &str) {
        self.notifications.raise(
            Notification::new(
                NotificationId::new(MOVE_ALL_BANNER),
                Severity::Warning,
                "The Protocols were not moved",
            )
            .body(format!(
                "{why} New Protocols now go to {}, and the Protocols in {} are where they were.",
                crate::protocols_dir::root().display(),
                from.display()
            )),
        );
    }

    /// Cmd+,: Preferences, from anywhere in the window. No overlay may own the keyboard.
    pub(super) fn preferences_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self
            .preferences_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            self.answered(OPEN_PREFERENCES);
            self.open_preferences();
            ctx.request_repaint();
        }
    }

    /// **Preferences**: open the sheet that shows the Protocols folder and chooses another.
    pub fn open_preferences(&mut self) {
        self.telemetry.refresh_cache();
        if !matches!(self.overlay, Some(Overlay::Preferences(_))) {
            self.overlay = Some(Overlay::Preferences(
                crate::preferences::PreferencesSheet::default(),
            ));
        }
    }

    /// Perform one [`crate::preferences::PreferencesAction`] chosen in Preferences.
    pub fn perform_preferences_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::preferences::PreferencesAction,
    ) {
        let trusted_folders = crate::trust::Store::current().folders();
        self.apply_preferences_action(ctx, action, &trusted_folders);
    }

    pub(super) fn apply_preferences_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::preferences::PreferencesAction,
        trusted_folders: &[PathBuf],
    ) {
        match action {
            crate::preferences::PreferencesAction::SetAppearance(choice) => {
                self.switch_appearance(ctx, choice);
                if self.persist_appearance {
                    if let Err(why) = crate::appearance::save(choice) {
                        self.toasts.push(Toast::new(
                            Severity::Warning,
                            format!("Could not save appearance setting: {why}"),
                        ));
                    }
                }
                ctx.request_repaint();
            }
            crate::preferences::PreferencesAction::SetAmbientField(enabled) => {
                self.set_ambient_field(enabled);
                if self.persist_appearance {
                    if let Err(why) = crate::preferences::save_ambient_field(enabled) {
                        self.toasts.push(Toast::new(
                            Severity::Warning,
                            format!("Could not save ambient background setting: {why}"),
                        ));
                    }
                }
                ctx.request_repaint();
            }
            crate::preferences::PreferencesAction::Choose => {
                self.preferences_pick_requested = true;
            }
            crate::preferences::PreferencesAction::Move => self.answer_move_offer(ctx, true),
            crate::preferences::PreferencesAction::Leave => {
                self.answer_move_offer(ctx, false);
            }
            crate::preferences::PreferencesAction::Untrust(index) => {
                if let Some(folder) = trusted_folders.get(index) {
                    self.untrust_folder(ctx, folder);
                }
            }
            crate::preferences::PreferencesAction::MakeDefault => self.make_default_app(ctx),
            crate::preferences::PreferencesAction::EnableTelemetry => {
                if let Err(why) = self.telemetry.opt_in() {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Could not save usage setting: {why}"),
                    ));
                }
                ctx.request_repaint();
            }
            crate::preferences::PreferencesAction::DisableTelemetry => {
                let res = if self.telemetry.cached_consent_state()
                    == crate::telemetry::ConsentState::Undecided
                {
                    self.telemetry.decline()
                } else {
                    self.telemetry.opt_out()
                };
                if let Err(why) = res {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Could not save usage setting: {why}"),
                    ));
                }
                ctx.request_repaint();
            }
            crate::preferences::PreferencesAction::OpenTelemetryDocs => {
                ctx.open_url(egui::OpenUrl::new_tab(crate::telemetry::TELEMETRY_DOCS_URL));
            }
            crate::preferences::PreferencesAction::OpenTelemetryLog => {
                self.open_telemetry_log();
            }
            crate::preferences::PreferencesAction::OpenDownloadedAssets => {
                self.open_downloaded_assets(ctx);
            }
            crate::preferences::PreferencesAction::OpenCredentials => {
                self.open_credentials(ctx);
            }
            crate::preferences::PreferencesAction::SetReferenceIndexOnline(online) => {
                self.set_reference_index_online(ctx, online);
            }
            crate::preferences::PreferencesAction::RefreshReferenceIndex => {
                self.start_reference_index_refresh(ctx);
                ctx.request_repaint();
            }
        }
    }

    /// Attach an opt-in usage telemetry controller to this window.
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: crate::telemetry::Telemetry) -> Self {
        self.telemetry = telemetry;
        self
    }

    /// Borrow this window's usage telemetry controller.
    pub fn telemetry(&self) -> &crate::telemetry::Telemetry {
        &self.telemetry
    }

    /// Cleanly stop the telemetry worker and remove this session's crash sentinel.
    pub fn shutdown_telemetry(&mut self) {
        self.telemetry.shutdown();
    }

    fn open_telemetry_log(&self) {
        if !self.dialogs_allowed {
            return;
        }
        let Some(path) = self.telemetry.log_path() else {
            return;
        };
        if !path.is_file() {
            return;
        }
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(path).spawn();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }

    pub(super) fn record_telemetry_command_refused(&self, longname: &'static str) {
        let stage = crate::ribbon::stage_listing(longname)
            .map(crate::telemetry::events::StageName::from_ribbon_stage);
        let context = if self.front_door_is_live() {
            "front-door"
        } else {
            match self.dispatch_context() {
                brightfield_keys::DispatchContext::OverlayOpen => "overlay",
                brightfield_keys::DispatchContext::SpinePickFocused => "spine-pick",
                brightfield_keys::DispatchContext::BrowserFocused => "sources-browser",
                brightfield_keys::DispatchContext::ShelfFocused => "shelf",
                brightfield_keys::DispatchContext::EditorFocused => "editor",
                brightfield_keys::DispatchContext::GridFocused => "grid",
                brightfield_keys::DispatchContext::VersionsFocused => "versions",
                brightfield_keys::DispatchContext::ProtocolFocused => "protocol",
                brightfield_keys::DispatchContext::CanvasFocused => "canvas",
            }
        };
        self.telemetry
            .record_command_refused(longname, stage, context);
    }

    pub(super) fn record_telemetry_chart_made_current(&self) {
        if !self.telemetry.is_recording() {
            return;
        }
        if let Some(mark_type) = self
            .charts
            .doc
            .composed
            .plots
            .iter()
            .flat_map(|p| p.marks.iter())
            .next()
            .map(|m| m.wire_name())
        {
            self.telemetry
                .record(crate::telemetry::events::UsageEvent::ChartMade { mark_type });
        }
    }

    pub(super) fn record_telemetry_file_opened(&mut self, path: &std::path::Path) {
        let how = std::mem::replace(
            &mut self.telemetry_open_how,
            crate::telemetry::events::OpenHow::Finder,
        );
        if !self.telemetry.is_recording() {
            return;
        }
        self.telemetry
            .record(crate::telemetry::events::UsageEvent::FileOpened {
                format: crate::telemetry::events::FileFormat::from_path(path),
                how,
                size_band: crate::telemetry::events::SizeBand::from_path(path),
            });
    }

    pub(super) fn record_telemetry_lake_urls(&self, urls: &[String]) {
        if !self.telemetry.is_recording() {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        for url in urls {
            if let Some(slug) = crate::telemetry::events::open_lake_dataset_slug(url) {
                if seen.insert(slug.clone()) {
                    self.telemetry.record(
                        crate::telemetry::events::UsageEvent::LakeDatasetOpened { dataset: slug },
                    );
                }
            }
        }
    }

    pub(super) fn record_telemetry_lake_for_start(&self, id: &'static str) {
        if !self.telemetry.is_recording() {
            return;
        }
        let Some(start) = crate::starts::find(id) else {
            return;
        };
        let mut urls = Vec::new();
        if let Some(spec) = start.spec {
            urls.extend(crate::starts::fetch_urls(spec));
        }
        self.record_telemetry_lake_urls(&urls);
    }

    pub(super) fn record_telemetry_protocol_run(
        &self,
        dir: &std::path::Path,
        finished: &crate::run::Finished,
    ) {
        if !self.telemetry.is_recording() {
            return;
        }
        use crate::telemetry::events::{open_lake_dataset_slug, UsageEvent};
        use brightfield_protocol::contract::ContractAssetKind;

        let contract = finished
            .record
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<brightfield_protocol::Contract>(&text).ok());

        let (outcome, failing_operator, failure_kind) =
            classify_protocol_run_outcome(dir, finished, contract.as_ref());

        let mut urls = Vec::new();
        if let Some(c) = &contract {
            for asset in &c.assets {
                if asset.kind == ContractAssetKind::Source {
                    urls.push(asset.name.clone());
                }
            }
        }
        if let Ok(manifest_text) = std::fs::read_to_string(dir.join("arcform.yaml")) {
            urls.extend(crate::starts::fetch_urls(&manifest_text));
        }
        let reads_remote = urls.iter().any(|u| {
            u.starts_with("http://") || u.starts_with("https://") || u.starts_with("ducklake:")
        });
        let reads_open_lake = urls
            .iter()
            .any(|u| open_lake_dataset_slug(u).is_some() || u.contains("openlake.meridian.online"));
        let rerun = crate::run::has_run_on_earlier_day(dir, finished.record.as_deref());

        self.telemetry.record(UsageEvent::ProtocolRun {
            outcome,
            failing_operator,
            failure_kind,
            reads_remote,
            reads_open_lake,
            rerun,
        });
    }

    /// **Offer once to make Brightfield the default app**, after the explorer opens their first
    /// file, where `from_the_app` says this launch can ask macOS and the Preferences file keeps
    /// no answer ([`crate::default_app::due`]). `main` passes whether macOS can be asked
    /// ([`crate::default_app::available`]), so a build run from the repo leaves the question for
    /// the app's first launch, and cold launch itself stays modal-free.
    #[must_use]
    pub fn offering_default_app(mut self, from_the_app: bool) -> Self {
        if from_the_app && crate::default_app::due() {
            self.default_app_question = DefaultAppQuestion::AfterFirstFile;
        }
        self
    }

    /// Record that the explorer has opened a file in this launch so a deferred default-app offer
    /// can be presented once the modal slot is free and no folder-grant sheet is active.
    pub(super) fn note_first_file_opened(&mut self) {
        if self.default_app_question == DefaultAppQuestion::AfterFirstFile {
            self.default_app_question = DefaultAppQuestion::Due;
        }
    }

    /// Yield the default-app modal back to `Due` while a native folder-grant or Protocols-folder
    /// sheet takes precedence, so the native sheet does not stack over the modal
    /// (`default_app_modal_yields_when_a_folder_grant_sheet_opens_and_returns_after`).
    pub(super) fn yield_default_app_for_folder_panel(&mut self) {
        if matches!(self.overlay, Some(Overlay::DefaultApp)) {
            self.overlay = None;
        }
        if self.default_app_question == DefaultAppQuestion::Shown {
            self.default_app_question = DefaultAppQuestion::Due;
        }
    }

    /// Whether an active or imminent onboarding prompt (folder-grant sheet, default-app modal, or
    /// macOS's default-app confirmation prompts) should hold off the front-door usage telemetry
    /// card so onboarding prompts never stack. A default-app offer waiting on the first file open
    /// does not block cold launch's non-blocking front-door card.
    pub(super) fn onboarding_prompt_blocks_telemetry_card(&self) -> bool {
        self.folder_panel_active()
            || matches!(
                self.default_app_question,
                DefaultAppQuestion::Due | DefaultAppQuestion::Shown
            )
            || self.default_app_asking.is_some()
    }

    /// Put the default-app question up once the first file has opened, the modal slot is free, no
    /// folder-grant or Protocols-folder sheet is pending or active, and no open is waiting, and
    /// back up once another sheet that took its place before it was answered has closed.
    pub(super) fn raise_default_app_question(&mut self) {
        if self.default_app_question == DefaultAppQuestion::Shown
            && !matches!(self.overlay, Some(Overlay::DefaultApp))
        {
            self.default_app_question = DefaultAppQuestion::Due;
        }
        if self.folder_panel_active() {
            self.yield_default_app_for_folder_panel();
            return;
        }
        if self.default_app_question == DefaultAppQuestion::Due
            && self.overlay.is_none()
            && self.pending_open.is_none()
            && self.opening.is_none()
            && self.held_for_question.is_empty()
            && self.open_queue.has_launched()
        {
            self.overlay = Some(Overlay::DefaultApp);
            self.default_app_question = DefaultAppQuestion::Shown;
        }
    }

    /// **Answer the default-app question**, as its buttons, Enter and Esc do: the answer is kept
    /// in the Preferences file, so the question is not asked again, and accepting asks macOS as
    /// Preferences' button does ([`Self::make_default_app`]).
    pub fn answer_default_app(&mut self, ctx: &egui::Context, answer: crate::default_app::Answer) {
        self.settle_default_app_question(answer);
        if answer == crate::default_app::Answer::Accepted {
            self.ask_macos_for_default(ctx);
        }
        ctx.request_repaint();
    }

    /// **Make Brightfield the default app for CSV, Parquet and DuckDB files**, as Preferences'
    /// button does at any time: macOS is asked for each kind, and confirms each with the analyst
    /// itself. Pressed while the first launch's question waits, it answers that too.
    pub fn make_default_app(&mut self, ctx: &egui::Context) {
        if self.default_app_question != DefaultAppQuestion::Settled {
            self.settle_default_app_question(crate::default_app::Answer::Accepted);
        }
        self.ask_macos_for_default(ctx);
        ctx.request_repaint();
    }

    /// How many times this window has asked macOS to make Brightfield the default app, counting
    /// the asks a window that may not raise the system's dialogs makes without raising them.
    #[must_use]
    pub fn default_app_asks(&self) -> usize {
        self.default_app_asks
    }

    /// Take the default-app question down for this launch and keep `answer` in the Preferences
    /// file. A file that will not take it leaves the question for the next launch, and says so.
    fn settle_default_app_question(&mut self, answer: crate::default_app::Answer) {
        self.default_app_question = DefaultAppQuestion::Settled;
        if matches!(self.overlay, Some(Overlay::DefaultApp)) {
            self.overlay = None;
        }
        if let Err(e) = crate::default_app::record(answer) {
            eprintln!("warning: the default-app answer was not kept: {e}");
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(DEFAULT_APP_BANNER),
                    Severity::Warning,
                    "Could not save your default-app choice",
                )
                .body(format!(
                    "{e}. Brightfield will ask again the next time it opens."
                )),
            );
        }
    }

    /// Ask macOS to make Brightfield the default for each kind, unless an ask is still under way,
    /// which a toast then says. A window that may not raise the system's dialogs counts the ask
    /// and asks nothing, so a test cannot change the Mac's default apps.
    fn ask_macos_for_default(&mut self, ctx: &egui::Context) {
        if self.default_app_asking.is_some() {
            self.toasts.push(Toast::new(
                Severity::Info,
                "macOS is still asking about your last request to make Brightfield the default. \
                 Answer that first.",
            ));
            ctx.request_repaint();
            return;
        }
        self.default_app_asks += 1;
        if !self.dialogs_allowed {
            return;
        }
        let wake = ctx.clone();
        match crate::default_app::ask(move || wake.request_repaint()) {
            Ok(asking) => self.default_app_asking = Some(asking),
            Err(why) => self.notifications.raise(
                Notification::new(
                    NotificationId::new(DEFAULT_APP_BANNER),
                    Severity::Warning,
                    "Brightfield could not be made the default app",
                )
                .body(why),
            ),
        }
    }

    /// Say what asking macOS came to, once it has answered for each kind: a toast when
    /// Brightfield is the default for each, and a banner naming each kind macOS left with the app
    /// it had.
    pub(super) fn poll_default_app(&mut self) {
        let Some(outcome) = self
            .default_app_asking
            .as_ref()
            .and_then(crate::default_app::Asking::finished)
        else {
            return;
        };
        self.default_app_asking = None;
        if outcome.complete() {
            self.toasts
                .push(Toast::new(Severity::Success, outcome.said()));
        } else {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(DEFAULT_APP_BANNER),
                    Severity::Info,
                    "Some file types still open in other apps",
                )
                .body(outcome.said()),
            );
        }
    }

    /// The Protocols folder the Preferences sheet shows, while it is open.
    #[must_use]
    pub fn preferences_folder(&self) -> Option<PathBuf> {
        matches!(self.overlay, Some(Overlay::Preferences(_))).then(crate::protocols_dir::root_now)
    }

    /// Whether the Preferences sheet offers Choose…, while it is open: not while
    /// `BRIGHTFIELD_PROTOCOLS_DIR` sets the folder for this launch.
    #[must_use]
    pub fn preferences_can_choose(&self) -> Option<bool> {
        matches!(self.overlay, Some(Overlay::Preferences(_)))
            .then(|| protocols_dir_override().is_none())
    }

    /// Make `dir` the Protocols folder, as the Preferences sheet's Choose… does once the folder
    /// picker answers ([`crate::protocols_dir::set_root`]). The door's tree reads the new folder
    /// on its next frame. When the old folder holds Protocols the new one does not list already, the
    /// sheet offers once to move them across ([`crate::protocols_dir::count_to_move`],
    /// [`Self::answer_move_offer`]). A folder refused, by the system or for being inside the old
    /// one, is said in a banner, and the old setting stays.
    pub fn choose_protocols_folder(&mut self, ctx: &egui::Context, dir: &std::path::Path) {
        let old = crate::protocols_dir::root();
        let set = match protocols_dir_override() {
            Some(var) => Err(format!(
                "{var} sets the Protocols folder for this launch, so it is not changed here."
            )),
            None => crate::protocols_dir::set_root_saying(dir),
        };
        let said = match set {
            Ok(said) => said,
            Err(why) => {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(PREFERENCES_BANNER),
                        Severity::Error,
                        "The Protocols folder was not changed",
                    )
                    .body(why),
                );
                ctx.request_repaint();
                return;
            }
        };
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
        let new = crate::protocols_dir::root();
        let count = crate::protocols_dir::count_to_move(&old, &new);
        self.open_preferences();
        if let Some(Overlay::Preferences(sheet)) = self.overlay.as_mut() {
            sheet.offer = (count > 0).then_some(crate::preferences::MoveOffer {
                from: old,
                to: new,
                count,
            });
        }
        ctx.request_repaint();
    }

    /// The offer to move the old Protocols folder's Protocols, as the folder it moves them from
    /// and the folder it moves them to, while the Preferences sheet makes it.
    #[must_use]
    pub fn move_offer(&self) -> Option<(&std::path::Path, &std::path::Path)> {
        match &self.overlay {
            Some(Overlay::Preferences(sheet)) => sheet
                .offer
                .as_ref()
                .map(|o| (o.from.as_path(), o.to.as_path())),
            _ => None,
        }
    }

    /// Answer the offer to move the old Protocols folder's Protocols. Declining moves nothing:
    /// they stay where they are, and in Recents. Accepting moves each one
    /// ([`crate::protocols_dir::move_all_with`]); when the Protocol open in the window is among
    /// them it is moved through [`Self::leave`], so a draft is asked about first.
    pub fn answer_move_offer(&mut self, ctx: &egui::Context, accept: bool) {
        let offer = match self.overlay.as_mut() {
            Some(Overlay::Preferences(sheet)) => sheet.offer.take(),
            _ => None,
        };
        let Some(offer) = offer else {
            return;
        };
        ctx.request_repaint();
        if !accept {
            return;
        }
        self.overlay = None;
        let holds_one_there = self
            .held_protocol_dir()
            .is_some_and(|dir| is_within(&dir, &offer.from));
        if holds_one_there {
            let to = Leaving::MoveAll {
                from: offer.from,
                to: offer.to,
            };
            self.leave(ctx, to);
        } else {
            // Not a way out of the open Protocol, which keeps its work: `go` would drop a map not
            // saved and take back the steps it added.
            self.move_all_protocols(ctx, &offer.from, &offer.to, false);
        }
    }

    /// What the last move of the old Protocols folder's Protocols did — a test hook.
    #[must_use]
    pub fn move_report(&self) -> Option<&crate::protocols_dir::MoveReport> {
        self.move_report.as_ref()
    }

    /// Move each Protocol in `from` into `to`, the open one among them unless `leave_open`, then
    /// repoint Recents, open the window's Protocol again at its new place when it moved, and say
    /// what moved. A run writing into the open Protocol's folder leaves it where it is too.
    pub(super) fn move_all_protocols(
        &mut self,
        ctx: &egui::Context,
        from: &std::path::Path,
        to: &std::path::Path,
        leave_open: bool,
    ) {
        // A worker making a Protocol or running one through arc for an open writes into the
        // Protocols folder, at a folder the window does not know until it lands, so nothing moves
        // under it.
        if self.open_writing() {
            self.say_protocols_stayed(
                from,
                "A Protocol is being opened into it. Choose the folder again once it opens.",
            );
            ctx.request_repaint();
            return;
        }
        let open = self.held_protocol_dir().filter(|dir| is_within(dir, from));
        // A run writing its record into a folder, the open Protocol's or one left running after
        // Home, keeps that folder where it is; the open one is left too for its own draft when
        // the analyst chose to keep editing.
        let running: Vec<PathBuf> = self
            .running
            .iter()
            .map(|pending| pending.run.dir().to_path_buf())
            .collect();
        let leave =
            crate::protocols_dir::left_behind(&running, open.as_deref().filter(|_| leave_open));
        let canonical_from = from.canonicalize().ok();
        let report = crate::protocols_dir::move_all_with(
            from,
            to,
            &leave,
            &crate::rename::FolderOps::system(),
        );
        let layout = self.layout.live_mut();
        for (was, now) in &report.moved {
            layout.repoint(was, now);
            if let Some(rest) = canonical_from
                .as_ref()
                .and_then(|c| was.strip_prefix(from).ok().map(|rest| c.join(rest)))
                .filter(|c| c != was)
            {
                layout.repoint(&rest, now);
            }
        }
        for (was, now) in &report.moved {
            let rebased = canonical_from
                .as_ref()
                .and_then(|c| was.strip_prefix(from).ok().map(|rest| c.join(rest)))
                .filter(|c| c != was);
            let mut from_dirs: Vec<&std::path::Path> = vec![was.as_path()];
            if let Some(rest) = rebased.as_deref() {
                from_dirs.push(rest);
            }
            self.repoint_protocol_secret_bindings(&from_dirs, now);
        }
        if let Some(open) = &open {
            let moved_to = report
                .moved
                .iter()
                .find(|(was, _)| was == open || open.canonicalize().ok().as_ref() == Some(was))
                .map(|(_, now)| now.clone());
            if let Some(now) = moved_to {
                self.reopen_moved(ctx, &now);
            }
        }
        self.forget_door_listing();
        self.notifications
            .dismiss(NotificationId::new(MOVE_ALL_BANNER));
        let said = report.said();
        if report.failed.is_some() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(MOVE_ALL_BANNER),
                    Severity::Error,
                    "Not every Protocol moved to the new Protocols folder",
                )
                .body(said),
            );
        } else if !report.left.is_empty() || !report.warnings.is_empty() {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(MOVE_ALL_BANNER),
                    Severity::Warning,
                    "Moved the Protocols, with some issues",
                )
                .body(said),
            );
        } else {
            self.toasts.push(Toast::new(Severity::Success, said));
        }
        self.move_report = Some(report);
        ctx.request_repaint();
    }
}

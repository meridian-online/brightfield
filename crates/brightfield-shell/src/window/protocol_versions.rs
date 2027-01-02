//! **Stepping the Protocol back** to one of the versions the Versions panel
//! lists: the switch that lists them, and the step back itself, which checks
//! for concurrent writers and unsaved work, stages the version's recorded
//! manifest, step SQL, and `model.ossie.yaml`, opens the Protocol again, and
//! commits history on success or rolls the folder back on failure.

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use super::protocol_folder::OPEN_WRITING;
use super::MeridianApp;
use crate::versions::VERSIONS;

/// The banner raised when a Protocol step back fails to reopen or commit.
const STEP_BACK_BANNER: &str = "step-protocol-back";

/// Keep a failed preview run's reason to at most two lines for a banner body
/// (per `docs/copy-standard.md`, a long log never goes in a banner).
pub(super) fn concise_open_failure(reason: &str) -> String {
    if let Some(path) = crate::refusal::refusal_in_engine_text(reason) {
        return crate::refusal::Refusal {
            path,
            during: crate::refusal::RefusedDuring::Open,
        }
        .sentence();
    }
    let lines: Vec<&str> = reason
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() <= 2 {
        return lines.join(" ");
    }
    let last_error = lines
        .iter()
        .rposition(|line| line.to_ascii_lowercase().contains("error:"));
    let picked = match last_error {
        Some(i) if i > 0 => vec![lines[i - 1], lines[i]],
        Some(i) => vec![lines[i]],
        None => lines[lines.len().saturating_sub(2)..].to_vec(),
    };
    picked.join(" ")
}

impl MeridianApp {
    /// **List the Protocol's versions in the console**, or the chart's again
    /// when the Protocol's are the ones listed. Answers whether it did.
    pub(super) fn open_protocol_versions(&mut self, ctx: &egui::Context) -> bool {
        if let Some(brightfield_keys::Availability::Missing(sentence)) =
            self.availability_of(crate::versions::OPEN_PROTOCOL_VERSIONS)
        {
            self.toasts.push(Toast::new(Severity::Info, sentence));
            ctx.request_repaint();
            return false;
        }
        // A chart drawn as a version goes back to how it is: its cursor goes.
        if self.charts.doc.return_to_now() {
            self.rebind_shelf();
        }
        let versions = self.charts.doc.versions();
        let back = self.versions_are_shown() && versions.lists_protocol() && versions.has_both();
        self.charts.doc.versions_mut().list_protocol(!back);
        if self.console_can_draw() {
            self.open_ledger_on(VERSIONS);
            // Sync before the next frame's `versions_keys` so `lists_protocol()`
            // is already true over the Graph and does not drop `versions_hold`.
            self.sync_versions(self.versions_are_shown());
            // The panel takes the keys, so the cursor's work at once.
            self.versions_hold = true;
        }
        ctx.request_repaint();
        true
    }

    /// Whether the current surface renders the console rail (the front door,
    /// Model view, and empty Protocols draw no console).
    fn console_can_draw(&self) -> bool {
        !self.front_door_is_live()
            && !self.model.as_deref().is_some_and(super::ModelDoc::shown)
            && self.empty_protocol.is_none()
    }

    /// **Step the Protocol back to the version under the cursor**: stage its
    /// recorded manifest, step SQL, and `model.ossie.yaml`, reopen the
    /// Protocol, and commit history only when it opens cleanly. When reopening
    /// fails, put the folder back and say so plainly with no success toast.
    ///
    /// Refused while a run, step preview, add-sources worker, or open is
    /// writing in the folder, over unsaved work, to a version without recorded
    /// step SQL, or to a version from before a source was added.
    pub(super) fn step_protocol_back(&mut self, ctx: &egui::Context) {
        ctx.request_repaint();
        match self.try_step_protocol_back(ctx) {
            Ok(Some(said)) => {
                self.notifications
                    .dismiss(NotificationId::new(STEP_BACK_BANNER));
                self.toasts.push(Toast::new(Severity::Success, said));
            }
            Ok(None) => {}
            Err(StepBackError::Refused(why)) => {
                self.toasts.push(Toast::new(Severity::Info, why));
            }
            Err(StepBackError::Failed(why)) => {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(STEP_BACK_BANNER),
                        Severity::Error,
                        "Could not step the Protocol back",
                    )
                    .body(why),
                );
            }
            Err(StepBackError::OpenedWithoutHistory { said, why }) => {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(STEP_BACK_BANNER),
                        Severity::Warning,
                        "Stepped back, but history was not recorded",
                    )
                    .body(format!("{said}. {why}")),
                );
            }
        }
    }

    fn try_step_protocol_back(
        &mut self,
        ctx: &egui::Context,
    ) -> Result<Option<String>, StepBackError> {
        let versions = self.charts.doc.versions();
        let Some((_, row)) = versions.cursor_row() else {
            return Ok(None);
        };
        let (id, time) = (row.id.clone(), versions.time_words(row.at));
        if !row.on_this_machine {
            return Err(StepBackError::Refused(
                "This version's text is not kept on this machine.".to_owned(),
            ));
        }
        let source = versions
            .source()
            .cloned()
            .ok_or_else(|| StepBackError::Refused("No version is listed.".to_owned()))?;
        if self.refuse_if_the_folder_is_gone(ctx) {
            return Ok(None);
        }
        let dir = self
            .editable_protocol_dir()
            .or_else(|| {
                if self.front_door_is_live()
                    || self.restricted.is_some()
                    || self.held_untrusted().is_some()
                {
                    None
                } else {
                    self.open_protocol_dir()
                }
            })
            .filter(|dir| *dir == source.dir)
            .ok_or_else(|| {
                StepBackError::Refused("Trust this Protocol before stepping it back.".to_owned())
            })?;
        if self.run_outstanding() {
            return Err(StepBackError::Refused(
                "A run is writing into the Protocol's folder. Step the Protocol back once it \
                 finishes."
                    .to_owned(),
            ));
        }
        if self.node_preview.runs_in(&dir) || self.reference_joins.preview_runs_in(&dir) {
            return Err(StepBackError::Refused(
                "A step's preview is still running in this Protocol. Step the Protocol back once \
                 it finishes."
                    .to_owned(),
            ));
        }
        if self.being_added_to(&dir) {
            return Err(StepBackError::Refused(
                "Sources are still being added to this Protocol. Step it back once they are in."
                    .to_owned(),
            ));
        }
        if self.open_writing() {
            return Err(StepBackError::Refused(OPEN_WRITING.to_owned()));
        }
        if crate::own_files::reopen_running(&dir) {
            return Err(StepBackError::Refused(
                "This Protocol is still opening from an earlier ask. Step it back once that \
                 finishes."
                    .to_owned(),
            ));
        }
        if self.has_unsaved_work() {
            return Err(StepBackError::Refused(
                "Save or undo your unsaved changes, then step the Protocol back.".to_owned(),
            ));
        }
        let needs_runner = crate::own_files::one_source_protocol_dir(&dir).is_some()
            || crate::own_files::own_protocol_dir(&dir).is_some();
        if needs_runner
            && self
                .runner
                .clone()
                .or_else(crate::run::Runner::this_binary)
                .is_none()
        {
            return Err(StepBackError::Refused(
                "Brightfield cannot run Protocols in this window.".to_owned(),
            ));
        }
        let text = source
            .store
            .read_version(&source.file, &id)
            .map_err(|e| StepBackError::Refused(e.reason().to_owned()))?;
        let then = brightfield_protocol::protocol_history::step_names(&text).unwrap_or_default();
        // A source added since has a load the version lacks.
        if crate::own_files::load_step_names(&dir)
            .iter()
            .any(|load| !then.contains(load))
        {
            return Err(StepBackError::Refused(
                "This version is from before a source was added, so the Protocol cannot step back \
                 to it."
                    .to_owned(),
            ));
        }

        let staged = source
            .store
            .stage_step_protocol_back(&dir, &id)
            .map_err(StepBackError::Refused)?;

        match self.reopen_stepped_back(ctx, &dir) {
            Ok(()) => {
                let commit = staged.commit();
                self.charts.doc.versions_mut().list_protocol(true);
                self.charts.doc.versions_mut().invalidate();
                if self.console_can_draw() {
                    self.open_ledger_on(VERSIONS);
                    self.sync_versions(self.versions_are_shown());
                    self.versions_hold = true;
                } else {
                    self.versions_hold = false;
                }
                let said = format!("Stepped back to the version of {time}");
                match commit {
                    Ok(()) => Ok(Some(said)),
                    Err(why) => Err(StepBackError::OpenedWithoutHistory { said, why }),
                }
            }
            Err(why) => {
                let summary = concise_open_failure(&why);
                match staged.rollback() {
                    Ok(()) => Err(StepBackError::Failed(format!(
                        "The version of {time} could not be opened, so the Protocol was put back \
                         as it was. {summary}"
                    ))),
                    Err(rollback_err) => Err(StepBackError::Failed(format!(
                        "The version of {time} could not be opened ({summary}), and part of the \
                         folder could not be put back: {rollback_err}"
                    ))),
                }
            }
        }
    }
}

enum StepBackError {
    /// Refused before changing any file on disk.
    Refused(String),
    /// Reopening failed after staging; the folder was put back (or rollback
    /// errors are named plainly).
    Failed(String),
    /// The folder stepped back and reopened cleanly, but committing the history
    /// record failed afterwards.
    OpenedWithoutHistory { said: String, why: String },
}

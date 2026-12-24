//! **Stepping the Protocol back** to one of the versions the Versions panel
//! lists: the switch that lists them, and the step back itself, which writes the
//! Protocol's folder and opens it again.

use meridian_egui::Severity;

use super::{MeridianApp, Toast};
use crate::versions::VERSIONS;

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
        self.open_ledger_on(VERSIONS);
        // The panel takes the keys, so the cursor's work at once.
        self.versions_hold = true;
        ctx.request_repaint();
        true
    }

    /// **Step the Protocol back to the version under the cursor**: write its
    /// steps and their SQL as they were, open it again, and say so. The version
    /// replaced is listed, so the same gesture undoes it.
    ///
    /// Work no file holds would be lost by the open, so it is saved or undone
    /// first; and a version from before a source was added is refused, since the
    /// folder's record of its sources is not part of a version.
    pub(super) fn step_protocol_back(&mut self, ctx: &egui::Context) {
        ctx.request_repaint();
        match self.try_step_protocol_back(ctx) {
            Ok(Some(said)) => self.toasts.push(Toast::new(Severity::Success, said)),
            Ok(None) => {}
            Err(why) => self.toasts.push(Toast::new(Severity::Info, why)),
        }
    }

    fn try_step_protocol_back(&mut self, ctx: &egui::Context) -> Result<Option<String>, String> {
        let versions = self.charts.doc.versions();
        let Some((_, row)) = versions.cursor_row() else {
            return Ok(None);
        };
        let (id, time) = (row.id.clone(), versions.time_words(row.at));
        if !row.on_this_machine {
            return Err("This version's text is not kept on this machine.".to_owned());
        }
        let source = versions.source().cloned().ok_or("No version is listed.")?;
        if self.refuse_if_the_folder_is_gone(ctx) {
            return Ok(None);
        }
        let dir = self
            .editable_protocol_dir()
            .filter(|dir| *dir == source.dir)
            .ok_or("Trust this Protocol before stepping it back.")?;
        if self.run_in_progress() {
            return Err("Wait for the run to finish, then step the Protocol back.".to_owned());
        }
        if self.has_unsaved_work() {
            return Err(
                "Save or undo your unsaved changes, then step the Protocol back.".to_owned(),
            );
        }
        let text = source
            .store
            .read_version(&source.file, &id)
            .map_err(|e| e.reason().to_owned())?;
        let then = brightfield_protocol::protocol_history::step_names(&text).unwrap_or_default();
        // A source added since has a load the version lacks.
        if crate::own_files::load_step_names(&dir)
            .iter()
            .any(|load| !then.contains(load))
        {
            return Err(
                "This version is from before a source was added, so the Protocol cannot step back to it."
                    .to_owned(),
            );
        }
        source.store.step_protocol_back(&dir, &id)?;
        self.reopen_stepped_back(ctx, &dir);
        self.charts.doc.versions_mut().list_protocol(true);
        self.open_ledger_on(VERSIONS);
        self.versions_hold = true;
        Ok(Some(format!("Stepped back to the version of {time}")))
    }
}

//! Saving: what Cmd+S saves (the YAML editor's buffer, the model pane's draft, the Protocol and
//! the chart beside it), the work no file holds yet recorded through arc as steps, and taking on
//! the Protocol the folder holds once it is written.

use std::path::PathBuf;

use brightfield_workbench::{PaneKey, Verb};
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::editor::EDITOR;
use crate::protocol::NodeView;

use super::protocol_folder::{LEFT_BEHIND_BANNER, NOT_FOLLOWED_BANNER, OPEN_WRITING};
use super::{
    display_name, not_put_back_sentence, now_secs, readers_sentence, remembered_id, Ask,
    CanvasHolds, MeridianApp, Move, ProtocolOpenTelemetry, ProtocolsFolderThen, FOLDER_GONE_TITLE,
    REMOVAL_NOT_PUT_BACK, SQL_FILE_LEFT_BEHIND,
};

/// How [`MeridianApp::promote_staged_protocol`] reopens the newly persisted Protocol after moving
/// it out of the container staging folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromoteReopen {
    /// Do not reopen: the caller is leaving or replacing this document (`Close`, `Home`, `Quit`,
    /// `Make`, `Landed`, or opening a different document).
    None,
    /// Reopen through [`MeridianApp::reopen_moved`] (on a worker when the window opens there),
    /// used by ordinary `Cmd+S` / Save without a follow-up in-document action.
    Async,
    /// Reopen synchronously on the window's thread so an in-document follow-up (`AddSource`,
    /// `Focus`, `OpenChart`, `OpenReport`, `Move`, `Reload`, `CloseDraft`, `ClosePlace`) acts on
    /// the promoted folder instead of an emptied window or the removed staged path.
    Sync,
}

/// The banner that says the YAML editor's buffer was not saved, and why.
const EDITOR_NOT_SAVED_BANNER: &str = "editor-not-saved";

/// The headline of the banner that says a step this edition cannot run was not run, or was added.
pub const BEYOND_EDITION_TITLE: &str = crate::beyond_edition::EDITION_TITLE;

/// The banner that says a step just added is one this edition cannot run.
const BEYOND_EDITION_BANNER: &str = "beyond-edition";

/// One `arc operation record` of `operation` on `on` as the step `name`, with
/// the operation's one argument.
fn record_one(
    runner: &crate::run::Runner,
    dir: &std::path::Path,
    operation: crate::generated::KnownOperation,
    on: &str,
    name: &str,
    argument: &str,
) -> Result<(), String> {
    crate::operation::record(
        runner,
        dir,
        operation.long_name(),
        on,
        name,
        &[(operation.argument_key(), argument)],
    )
    .map(|_| ())
}

/// Why a Save did not complete: the Protocol could not be written, or arc
/// refused to record an applied view.
enum Refused {
    Writing(String),
    Recording(String),
}

impl MeridianApp {
    /// Whether the YAML editor's buffer holds edits its file does not, as the
    /// editor itself says it in its pane's subject.
    pub(super) fn editor_unsaved(&self) -> bool {
        self.charts
            .items
            .get(&PaneKey::new(EDITOR))
            .is_some_and(|editor| {
                editor.describe(&self.charts.doc).dirty == brightfield_workbench::Dirty::Edited
            })
    }

    /// The YAML editor's file name, as its pane names it, while its buffer is
    /// unsaved.
    pub(super) fn editor_unsaved_name(&self) -> Option<String> {
        self.editor_unsaved().then(|| {
            self.charts
                .items
                .get(&PaneKey::new(EDITOR))
                .map(|editor| editor.describe(&self.charts.doc).title)
                .unwrap_or_default()
        })
    }

    /// Perform `verb` on the YAML editor wherever it is, drawn or not, and
    /// drop what it asks of the window: the window is the caller, and does
    /// what follows itself.
    fn perform_on_editor(&mut self, verb: &'static str) {
        let key = PaneKey::new(EDITOR);
        let Some(editor) = self.charts.items.get_mut(&key) else {
            return;
        };
        let mut requests = Vec::new();
        // Not a tile's draw, so the widget ids hang off a fixed tile, as the model pane's do.
        let mut cx = brightfield_workbench::ItemCtx::new(
            self.mode,
            key,
            egui_tiles::TileId::from_u64(0),
            false,
            &mut requests,
        );
        let _ = editor.perform(&mut self.charts.doc, Verb::new(verb), &mut cx);
    }

    /// **Save the YAML editor's buffer when it holds edits its file does not,
    /// whether or not the editor has the keyboard**: the first half of Cmd+S,
    /// answering whether the save may go on to the Protocol, and the whole of
    /// `save-spec` chosen from a palette or the Inspector.
    ///
    /// The save is the window's, made away from the editor, so it never
    /// confirms an overwrite of a change made to the file on disk: only the
    /// editor's own Cmd+S, with its warning in view, does that. A buffer that
    /// was not written, over such a change, a file the editor never read, or a
    /// write that failed, is said in a banner, and the save stops there.
    pub(super) fn save_editor_buffer(&mut self) -> bool {
        use crate::editor::SaveReport;
        let banner = NotificationId::new(EDITOR_NOT_SAVED_BANNER);
        if !self.editor_unsaved() {
            return true;
        }
        let name = self.editor_unsaved_name().unwrap_or_default();
        self.charts.doc.ask_editor_save();
        self.perform_on_editor(super::SAVE_SPEC);
        let why = match self.charts.doc.take_editor_save_report() {
            None
            | Some(
                SaveReport::Written
                | SaveReport::ForcedWrite
                | SaveReport::Unchanged
                | SaveReport::NoFile,
            ) => {
                self.notifications.dismiss(banner);
                self.protocol.doc.tests.reload_file();
                return true;
            }
            Some(SaveReport::ConflictArmed) => format!(
                "{name} changed on disk since the editor read it. Save it from the editor to \
                 overwrite that change."
            ),
            Some(SaveReport::RefusedUnseeded) => format!(
                "{name} could not be read when the editor opened it, so the editor will not \
                 write over it."
            ),
            Some(SaveReport::Failed(e)) => format!("{name} could not be written: {e}."),
        };
        self.notifications.raise(
            Notification::new(banner, Severity::Error, "Could not save editor changes").body(why),
        );
        false
    }

    /// Refuse a Save while sources are being added, whose worker is rewriting the files a Save
    /// writes, and say so. Answers why, when it refused.
    pub(super) fn refuse_save_while_adding(&mut self, ctx: &egui::Context) -> Option<String> {
        let adding = self
            .open_protocol_dir()
            .is_some_and(|dir| self.adding_to(&dir));
        let ref_preview = self
            .active_reference_protocol_dir()
            .is_some_and(|dir| self.reference_joins.preview_runs_in(&dir));
        if !adding && !ref_preview {
            return None;
        }
        let why = if adding {
            "Sources are still being added to this Protocol. Save again once they are in."
        } else {
            "A reference-join preview is running in this Protocol. Save again once it finishes."
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new("save-protocol"),
                Severity::Error,
                "Could not save yet",
            )
            .body(why),
        );
        ctx.request_repaint();
        Some(why.to_string())
    }

    /// **Save what the window holds that no file does**: the YAML editor's buffer when it is
    /// edited, whether or not the editor has the keyboard, then the Protocol while work is left
    /// to write ([`Self::anything_to_save`]). With no work pending it writes no file
    /// (`cmd_s_with_nothing_pending_writes_nothing`).
    pub(super) fn save_everything(&mut self, ctx: &egui::Context) {
        if self.refuse_save_while_adding(ctx).is_some() {
            return;
        }
        // An operation or check form being made is kept first, when Enter / Cmd+Enter would
        // keep it, and recorded with the rest. One that cannot be kept stays open, saying why,
        // and the rest is saved.
        if self.charts.doc.making().is_some() {
            if self.charts.doc.making().is_some_and(|m| m.edits.is_some()) {
                // A saved step open in its form is written in place by arc. One that
                // cannot be saved stays open, saying why, and nothing else is written.
                if !self.save_sink_edit(ctx) {
                    return;
                }
            } else if self.charts.doc.making().is_some_and(|m| m.patch.is_some()) {
                self.commit_pending_patch_and_keep(ctx);
                if self.operation.pending_patch_keep.is_some() {
                    self.operation.pending_patch_save = true;
                    return;
                }
            } else {
                self.keep_making(ctx);
                // A draft whose read is still out is kept once it is read, and the save
                // follows it, so the step is saved with the rest.
                if self.operation.pending_keep.is_some() {
                    self.operation.pending_keep_save = true;
                    return;
                }
            }
        }
        self.save_everything_after_making(ctx);
    }

    /// Finish [`Self::save_everything`] after any open operation making has
    /// either been kept or stayed open with its refusal.
    pub(super) fn save_everything_after_making(&mut self, ctx: &egui::Context) {
        if self.charts.doc.making_check().is_some() {
            self.keep_check_form(ctx);
        }
        if self.charts.doc.making_command().is_some() {
            self.keep_command_form(ctx);
        }
        if self.charts.doc.making_by_example().is_some() {
            self.keep_by_example_form(ctx);
        }
        if self
            .charts
            .doc
            .making_operator()
            .is_some_and(|m| m.mode == crate::operator_form::OperatorFormMode::Create)
        {
            self.keep_operator_draft(ctx);
        }
        // A saved step open for editing, or its settings, is written in place by arc,
        // apart from the work recorded below. One that cannot be saved stays
        // open, saying why, and nothing else is written by this press.
        if !self.save_operator_edit(ctx) || !self.save_step_settings(ctx) {
            return;
        }
        if !self.save_dirty_step_sql_buffers(ctx) {
            return;
        }
        if !self.anything_to_save() {
            return;
        }
        if self.staged_protocol_dir().is_some()
            && self.hold_for_protocols_folder(ctx, ProtocolsFolderThen::Save)
        {
            return;
        }
        if !self.save_editor_buffer() || !self.save_model_draft(ctx) {
            return;
        }
        if self.anything_to_save() {
            self.save_protocol(ctx);
        }
    }

    /// Whether `save-protocol` has anything to write: work the chart document holds and no file
    /// does, a container-staged Protocol awaiting its first Save into the Protocols folder, or a
    /// Protocol whose manifest is not on disk yet. With none of those, Cmd+S writes nothing, so a
    /// habitual press touches no file and wakes no watcher.
    pub(super) fn anything_to_save(&self) -> bool {
        self.has_unsaved_work()
            || self.staged_protocol_dir().is_some()
            || self.protocol.doc.model.source().is_some_and(|source| {
                !crate::one_step::OneStepProtocol::manifest_path_in(&source.dir).is_file()
            })
    }

    /// Write `source`'s declaration where Save and Run write it, and answer its manifest's path.
    ///
    /// A one-step Protocol is written to its directory ([`crate::one_step::OneStepProtocol::save_to`]).
    /// The grid of an own-files Protocol's table, its one table or one of a folder's, is written
    /// nothing: that Protocol's manifest was written when it was made and is the file a recorded
    /// view extends, so Save and Run record into it as it stands.
    pub(super) fn write_source(
        &self,
        source: &crate::one_step::OneStepProtocol,
    ) -> Result<PathBuf, String> {
        let own_folder = crate::own_files::own_protocol_dir(&source.dir).is_some();
        match &self.own_protocol {
            Some(own) if own.dir == source.dir => {
                Ok(crate::one_step::OneStepProtocol::manifest_path_in(&own.dir))
            }
            _ if own_folder => Ok(crate::one_step::OneStepProtocol::manifest_path_in(
                &source.dir,
            )),
            _ => source.save_to(&source.dir),
        }
    }

    /// Write this window's Protocol to disk: `arcform.yaml` and its one model,
    /// in the data file's own directory, and the chart beside them.
    ///
    /// **Then the applied grid view and the kept statements are recorded
    /// through arc** in the order they were made ([`Self::record_pending`]),
    /// as steps appended to that manifest, which a later Save leaves as it is.
    /// A recording arc refused raises a banner in arc's words, leaves what it
    /// refused and what follows applied or kept and the mark on, and is this
    /// Save's failure, so a close that saved first stays open; the Protocol
    /// file was written all the same, so the chart is still written and the
    /// path still remembered. Once a view is wholly recorded or a statement
    /// recorded, the window takes on the Protocol the folder now holds, with
    /// the statements still kept laid out after it.
    ///
    /// **The chart is written after the Protocol and is its own success.** The
    /// edits made to it since the last Save go into its chart file under the
    /// same directory ([`OneStepProtocol::chart_file`](crate::one_step::OneStepProtocol::chart_file)),
    /// through [`crate::app::ChartDoc::save_chart_at`], and the
    /// unsaved mark clears when they are in. A chart that could not be written
    /// leaves the mark and raises a banner of its own saying why, over a
    /// Protocol that was written: the two files are not one transaction, and
    /// the return value is the Protocol's.
    ///
    /// **The entry point a test drives and the entry point the Save verb
    /// reaches through**, the same arrangement [`Self::open_data_file`] has and
    /// for the same reason: everything worth gating — what is written, where,
    /// what is remembered afterwards — is on this side of the dispatch.
    ///
    /// A window with no Protocol behind it (a chart spec, a shipped start, the
    /// front door) has no spec to write and says so by returning `None`, which
    /// raises no banner and writes no toast. That is what leaves the Save verb
    /// doing on those windows what it did before this existed.
    ///
    /// What is remembered is a **path**, not a start id: `SavedLayout::opened`
    /// holds an id this build ships and cannot name a file, but
    /// `SavedLayout::recents` is keyed by a string and the front door reopens a
    /// row by whichever of the two its id turns out to be. So a saved Protocol
    /// is listed on the next launch and the Protocols section leads with it —
    /// which is the whole of what saving buys a reader who closes the window.
    pub fn save_protocol(&mut self, ctx: &egui::Context) -> Option<Result<PathBuf, String>> {
        self.save_protocol_with_reopen(ctx, PromoteReopen::Async)
    }

    /// [`Self::save_protocol`], controlling how a container-staged Protocol that promotes into
    /// the granted Protocols folder is reopened ([`PromoteReopen`]).
    pub(super) fn save_protocol_with_reopen(
        &mut self,
        ctx: &egui::Context,
        reopen_promoted: PromoteReopen,
    ) -> Option<Result<PathBuf, String>> {
        if let Some(why) = self.refuse_save_while_adding(ctx) {
            return Some(Err(why));
        }
        // A folder deleted or moved in the Finder is not made again by a Save.
        if self.refuse_if_the_folder_is_gone(ctx) {
            return Some(Err(FOLDER_GONE_TITLE.to_string()));
        }
        if self.staged_protocol_dir().is_some()
            && self.hold_for_protocols_folder(ctx, ProtocolsFolderThen::Save)
        {
            return None;
        }
        // A column kept while its page loaded is one of the edits Save writes.
        self.charts.doc.settle_shelf_keep();
        // A Protocol's panel open from its tile is saved to its own file: the
        // Protocol around it is the agent's, and this window writes nothing
        // else of it.
        if let Some(saved) = self.save_panel_tile(ctx) {
            return Some(saved);
        }
        let banner = NotificationId::new("save-protocol");
        // Chart edits over a node the window moved to have no chart file of
        // their own yet unless they belong to a draft or saved chart. Protocol
        // work over a ran step (a grid filter or sort, a kept step, or a
        // removal) records into the Protocol manifest against the table in
        // view, while `save_chart_beside_protocol` leaves the opened table's
        // chart untouched.
        let unsaved_chart_without_file = (self.charts.doc.has_unsaved_chart_edit()
            || self.charts.doc.text_saved_behind_draft())
            && !self.chart_has_its_own_file();
        if unsaved_chart_without_file {
            if let Some(why) = self.moved_save_refusal() {
                self.notifications.raise(
                    Notification::new(banner, Severity::Warning, "Could not save changes")
                        .body(why.clone()),
                );
                ctx.request_repaint();
                return Some(Err(why));
            }
        }
        let staged_dir = self.staged_protocol_dir();
        let source = self.protocol.doc.model.source().cloned();
        let Some(dir) = source
            .as_ref()
            .map(|s| s.dir.clone())
            .or_else(|| self.editable_protocol_dir())
        else {
            let staged = staged_dir?;
            let target_root = crate::protocols_dir::granted_root()?;
            let result = self
                .promote_staged_protocol(ctx, &staged, &target_root, reopen_promoted)
                .map(|(dir, clean)| {
                    self.notifications.dismiss(banner);
                    if clean {
                        self.toasts.push(Toast::new(
                            Severity::Success,
                            format!("Saved {}", display_name(&dir)),
                        ));
                    }
                    dir.join(arc::spec::MANIFEST_FILENAME)
                });
            ctx.request_repaint();
            return Some(result);
        };
        let will_promote = staged_dir.is_some() && crate::protocols_dir::granted_root().is_some();
        let written = match &source {
            Some(source) => self.write_source(source).map_err(Refused::Writing),
            None => Ok(crate::one_step::OneStepProtocol::manifest_path_in(&dir)),
        }
        .and_then(|path| {
            let had_waiting_steps = !self.charts.doc.active_waiting_steps().is_empty();
            let recorded = self.record_pending();
            // The Protocol was written whether or not a view was recorded:
            // remember it (once persistent), and write the chart (when holding
            // a data-file source), which is its own success.
            let name = self.protocol.doc.model.protocol.clone();
            let run = self.recorded_run_state();
            // `path` is spelled against this process's working
            // directory — relative when the data file was opened by a
            // relative path — and the next launch starts in another.
            let id = remembered_id(&path.to_string_lossy());
            self.open_doc_id = Some(id.clone());
            if staged_dir.is_none() {
                self.layout
                    .live_mut()
                    .remember(brightfield_workbench::Recent {
                        id,
                        name,
                        run,
                        grid_sort: self.grid_sort,
                        opened_at: now_secs(),
                    });
            }
            // Do not write a chart file pointing at a waiting step that failed
            // to record into the Protocol manifest.
            if recorded.is_ok() || !had_waiting_steps {
                if let Some(source) = &source {
                    self.save_chart_beside_protocol(source);
                } else {
                    let _ = self.save_the_saved_chart();
                }
            }
            recorded.map(|_| path).map_err(Refused::Recording)
        });
        // What a refusal left unrecorded leads the pending work, since what
        // was made before it was recorded and left it.
        let refused_first = self.charts.doc.pending_in_order().first().cloned();
        // Whether that work is a step an operation made, an operator step, a check step, or a
        // command step.
        let refused_operation = matches!(
            &refused_first,
            Some(crate::app::PendingWork::Typed(name))
                if self.charts.doc.typed_steps().iter().any(|s| s.name == *name && s.operation.is_some())
        );
        let refused_operator = matches!(
            &refused_first,
            Some(crate::app::PendingWork::Typed(name))
                if self.charts.doc.typed_steps().iter().any(|s| s.name == *name && s.operator.is_some())
        );
        let refused_check = matches!(
            &refused_first,
            Some(crate::app::PendingWork::Typed(name))
                if self.charts.doc.typed_steps().iter().any(|s| s.name == *name && s.check.is_some())
        );
        let refused_command = matches!(
            &refused_first,
            Some(crate::app::PendingWork::Typed(name))
                if self.charts.doc.typed_steps().iter().any(|s| s.name == *name && s.command.is_some())
        );
        let refused_waiting_step =
            refused_first.is_none() && !self.charts.doc.active_waiting_steps().is_empty();
        // A part recorded before a refusal is in the folder all the same.
        if self.charts.doc.take_pending_settled() {
            self.casual_file_drop = false;
            self.adopt_saved_protocol();
        }
        let written = match written {
            Ok(path) => {
                self.casual_file_drop = false;
                self.report_view_revision = self.report_view_revision.wrapping_add(1);
                // A picked draft goes to its own file once the Protocol it is a
                // chart of is on disk.
                let saved = match self.save_draft(ctx) {
                    Some(Err(why)) => Err(why),
                    _ => Ok(path),
                };
                match saved {
                    Ok(_) if will_promote => {
                        let staged = staged_dir.expect("checked by will_promote");
                        let target_root =
                            crate::protocols_dir::granted_root().expect("checked by will_promote");
                        self.promote_staged_protocol(ctx, &staged, &target_root, reopen_promoted)
                            .map(|(dir, clean)| {
                                self.notifications.dismiss(banner);
                                if clean {
                                    self.toasts.push(Toast::new(
                                        Severity::Success,
                                        format!("Saved {}", display_name(&dir)),
                                    ));
                                }
                                dir.join(arc::spec::MANIFEST_FILENAME)
                            })
                    }
                    Ok(path) => {
                        self.notifications.dismiss(banner);
                        let name = self.protocol.doc.model.protocol.clone();
                        self.toasts
                            .push(Toast::new(Severity::Success, format!("Saved {name}")));
                        Ok(path)
                    }
                    Err(why) => Err(why),
                }
            }
            Err(refused) => {
                let (title, why) = match refused {
                    Refused::Writing(why) => ("Could not save this Protocol", why),
                    Refused::Recording(why) if self.refusal_title.is_some() => {
                        (self.refusal_title.take().unwrap_or_default(), why)
                    }
                    Refused::Recording(why) => match refused_first {
                        Some(crate::app::PendingWork::View) => {
                            ("Could not record the grid view", why)
                        }
                        Some(crate::app::PendingWork::Remove(_)) => {
                            ("Could not remove the step", why)
                        }
                        Some(crate::app::PendingWork::Typed(_)) if refused_check => {
                            ("Could not record the check step", why)
                        }
                        Some(crate::app::PendingWork::Typed(_)) if refused_command => {
                            ("Could not record the command step", why)
                        }
                        Some(crate::app::PendingWork::Typed(_)) if refused_operator => {
                            ("Could not record the operator step", why)
                        }
                        Some(crate::app::PendingWork::Typed(_)) if refused_operation => {
                            ("Could not record the step", why)
                        }
                        None if refused_waiting_step => ("Could not record the step", why),
                        _ => ("Could not record the SQL step", why),
                    },
                };
                eprintln!("could not save the Protocol: {why}");
                self.notifications
                    .raise(Notification::new(banner, Severity::Error, title).body(why.clone()));
                Err(why)
            }
        };
        ctx.request_repaint();
        Some(written)
    }

    /// Move a container-staged Protocol at `staged` into the granted Protocols folder `target_root`,
    /// surfacing any cross-volume `left_behind` or `warnings` banners just as
    /// [`Self::move_open_protocol`] does, repointing Recents and launch-restore, and reopening at
    /// the new path as `reopen` asks. Answers the new folder and whether the move had no warnings.
    fn promote_staged_protocol(
        &mut self,
        ctx: &egui::Context,
        staged: &std::path::Path,
        target_root: &std::path::Path,
        reopen: PromoteReopen,
    ) -> Result<(PathBuf, bool), String> {
        let banner = NotificationId::new("save-protocol");
        if self.run_outstanding() {
            let why = "A run is writing into this Protocol's folder. Save again once it finishes."
                .to_string();
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, "Could not save this Protocol")
                    .body(why.clone()),
            );
            return Err(why);
        }
        if self.open_writing() {
            let why = OPEN_WRITING.to_string();
            self.notifications.raise(
                Notification::new(banner, Severity::Warning, "Could not save this Protocol")
                    .body(why.clone()),
            );
            return Err(why);
        }
        let canonical = staged.canonicalize().ok();
        let moved =
            crate::rename::relocate_with(staged, target_root, &crate::rename::FolderOps::system());
        match moved {
            Ok(crate::rename::Moved {
                to: new,
                left_behind,
                warnings,
            }) => {
                let clean = left_behind.is_none() && warnings.is_empty();
                if let Some(left) = left_behind {
                    self.notifications.raise(
                        Notification::new(
                            NotificationId::new(LEFT_BEHIND_BANNER),
                            Severity::Warning,
                            "Part of the Protocol's old folder was left behind",
                        )
                        .body(left),
                    );
                }
                self.notifications
                    .dismiss(NotificationId::new(NOT_FOLLOWED_BANNER));
                self.say_not_followed(&Move::Relocate(target_root.to_path_buf()), &warnings);
                let layout = self.layout.live_mut();
                layout.repoint(staged, &new);
                if let Some(canonical) = canonical.as_ref().filter(|c| c.as_path() != staged) {
                    layout.repoint(canonical, &new);
                }
                let mut from_dirs: Vec<&std::path::Path> = vec![staged];
                if let Some(canonical) = canonical.as_deref().filter(|c| *c != staged) {
                    from_dirs.push(canonical);
                }
                self.repoint_protocol_secret_bindings(&from_dirs, &new);
                self.repoint_recorded_step_parquets(&from_dirs, &new);
                self.remember_own_protocol(&new, false);
                self.casual_file_drop = false;
                self.forget_door_listing();
                match reopen {
                    PromoteReopen::None => {
                        // The staged folder has moved to `new`; clear the window's stale staged
                        // path so a following worker open or refused open never treats it as still
                        // staged or hits a folder-gone error.
                        self.empty_documents();
                        self.retitle(ctx);
                    }
                    PromoteReopen::Async => self.reopen_moved(ctx, &new),
                    PromoteReopen::Sync => {
                        self.open_protocol_path_then(
                            ctx,
                            &new.to_string_lossy(),
                            ProtocolOpenTelemetry::Internal,
                            None,
                        );
                    }
                }
                Ok((new, clean))
            }
            Err(why) => {
                eprintln!("could not save the staged Protocol: {why}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not save this Protocol")
                        .body(why.clone()),
                );
                Err(why)
            }
        }
    }

    /// Append the kept command step `command` to the steps of the Protocol in
    /// `dir`, as one write that keeps the state it replaces in the history. A
    /// Protocol whose `steps:` is an empty list has the list replaced, since
    /// there is no item to append after.
    ///
    /// # Errors
    ///
    /// Why the Protocol file could not be read, or arc's refusal of the write.
    fn record_command(
        &self,
        dir: &std::path::Path,
        command: &crate::command_form::CommandDraft,
    ) -> Result<(), String> {
        use arc::spec::{PathPart, SpecEdit};
        let manifest_path = dir.join("arcform.yaml");
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        let manifest = brightfield_protocol::parse_manifest_str(&text)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        let item = command.step_item(&crate::operation::steps_sequence_indent(&text))?;
        let path = vec![PathPart::from("steps")];
        // top level: a new command step appends to the top-level step list (replacing an empty list).
        let edit = if manifest.top_level_steps().is_empty() {
            SpecEdit::Replace {
                path,
                value: format!("\n{}", item.trim_end_matches('\n')),
            }
        } else {
            SpecEdit::Append { path, item }
        };
        crate::manifest_edit::write(dir, &[edit], self.history.as_ref())
    }

    /// **Record the work no file holds yet through arc, in the order it was
    /// made** ([`crate::app::ChartDoc::pending_in_order`]): the applied grid view as
    /// `Self::record_view` records it, and each kept statement as the SQL
    /// step `arc sql record` writes ([`crate::operation::record_sql`]) under
    /// the name it was kept with. Answers the names recorded, in order.
    ///
    /// Each piece is marked recorded as arc takes it, so a refusal leaves what
    /// came before it recorded, as it is in the folder, and what it refused
    /// and what follows pending for the next Save. A recorded statement leaves
    /// the kept statements (`ChartDoc::mark_typed_recorded`).
    ///
    /// Each recording runs arc on the calling thread, so a Save or Run waits
    /// on arc for each piece it records, as it already waits on the files it
    /// writes.
    ///
    /// # Errors
    ///
    /// arc's words for the first recording it refused, or why there was no
    /// runner to ask. The pieces after it are not tried.
    pub fn record_pending(&mut self) -> Result<Vec<String>, String> {
        use crate::app::PendingWork;
        // A step whose chart is still loading is one of those pending.
        self.charts.doc.settle_shelf_keep();
        let pending = self.charts.doc.pending_in_order();
        let waiting_steps: Vec<crate::app::WaitingChartStep> = self
            .charts
            .doc
            .active_waiting_steps()
            .into_iter()
            .cloned()
            .collect();
        if pending.is_empty() && waiting_steps.is_empty() {
            return Ok(Vec::new());
        }
        let source = self.protocol.doc.model.source().cloned();
        let Some(dir) = source
            .as_ref()
            .map(|s| s.dir.clone())
            .or_else(|| self.editable_protocol_dir())
        else {
            return Err(
                "This Protocol cannot be edited: it is restricted, untrusted or read-only."
                    .to_string(),
            );
        };
        let runner = self
            .runner
            .clone()
            .ok_or("Brightfield cannot save steps in this window.")?;
        let mut recorded = Vec::new();
        for work in pending {
            match work {
                PendingWork::View => {
                    let Some(source) = source.as_ref() else {
                        return Err(
                            "recording a grid view requires a table opened in the grid".to_string()
                        );
                    };
                    recorded.extend(self.record_view(&runner, source)?);
                }
                PendingWork::Typed(name) => {
                    let Some(step) = self
                        .charts
                        .doc
                        .typed_steps()
                        .iter()
                        .find(|s| s.name == name)
                        .cloned()
                    else {
                        continue;
                    };
                    // A command step is appended to the Protocol file's steps in one write.
                    // An operator step records through `arc operator record`; a check step
                    // writes its SQL file and appends a `check:` entry through arc; an operation
                    // step records through `arc operation record`; a SQL statement records
                    // through `arc sql record`.
                    if let Some(op) = &step.operator {
                        let manifest_before_pins = ensure_operator_pack_pins(
                            &runner,
                            &dir,
                            &op.op_ref,
                            self.history.as_ref(),
                        )?;
                        if let Err(why) = crate::operation::record_operator(
                            &runner,
                            &dir,
                            &op.op_ref,
                            &step.name,
                            &op.with,
                            op.description.as_deref(),
                        ) {
                            if let Some(before) = manifest_before_pins {
                                let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
                                if let Err(restore_err) = std::fs::write(&manifest_path, before) {
                                    return Err(format!(
                                        "{why} (also could not restore {} after pinning packs: {restore_err})",
                                        manifest_path.display()
                                    ));
                                }
                            }
                            return Err(why);
                        }
                        self.apply_operator_secret_picks(&dir, &op.secret_picks);
                    } else if let Some(command) = &step.command {
                        self.record_command(&dir, command)?;
                    } else if let Some(check) = &step.check {
                        crate::operation::record_check(
                            &runner,
                            &dir,
                            &step.name,
                            &step.statement,
                            &check.risk,
                            check.severity,
                        )?;
                    } else if let (Some(patch), Some(request)) = (&step.patch, &step.operation) {
                        let patch_path = dir.join(&patch.patch_rel_path);
                        brightfield_engine::write_patch_parquet(
                            &patch.setup_sql,
                            &patch.patch_table,
                            &patch_path,
                        )?;
                        let read_request = crate::operation::StepRequest {
                            long_name: "read-file".to_string(),
                            on: None,
                            reads: Vec::new(),
                            args: vec![("path".to_string(), patch.patch_rel_path.clone())],
                        };
                        if let Err(err) = crate::operation::record_step(
                            &runner,
                            &dir,
                            &patch.patch_table,
                            &read_request,
                        ) {
                            let _ = std::fs::remove_file(&patch_path);
                            return Err(err);
                        }
                        if let Err(err) =
                            crate::operation::record_step(&runner, &dir, &step.name, request)
                        {
                            let _ =
                                crate::operation::remove_step(&runner, &dir, &patch.patch_table);
                            let _ = std::fs::remove_file(&patch_path);
                            return Err(err);
                        }
                    } else if let Some(join_step) = &step.join_config {
                        let res = crate::join_sync::record_grid_join_with_cleaning(
                            &runner,
                            &dir,
                            &step.name,
                            &join_step.config,
                        )?;
                        if res.model_synced {
                            self.reload_open_model_from_disk(&dir);
                        } else if let Some(why) = res.sync_warning {
                            self.notifications.raise(
                                Notification::new(
                                    NotificationId::new("sync-grid-join-model"),
                                    Severity::Warning,
                                    "Could not update model.ossie.yaml",
                                )
                                .body(format!(
                                    "Saved {}, but model.ossie.yaml could not be updated: {why}",
                                    step.name
                                )),
                            );
                        }
                    } else if let Some(request) = &step.operation {
                        let (declared, undeclared) = self.sink_secrets(&dir, &step);
                        let secrets: Vec<String> =
                            declared.iter().map(|entry| entry.name.clone()).collect();
                        if let Err(why) = crate::operation::record_step_with_secrets(
                            &runner, &dir, &step.name, request, &secrets,
                        ) {
                            // An entry written for a step arc then refused is taken back,
                            // so a refused Save leaves the Protocol file as it was.
                            if let Some(entry) = &declared {
                                self.withdraw_sink_secret(&dir, entry);
                            }
                            return Err(why);
                        }
                        if let Some(entry) = &declared {
                            self.say_unbound(entry);
                        }
                        // Said once the step is saved, since it says that it is; and a
                        // step saved with its credentials takes its own warning down.
                        let banner = NotificationId::new(crate::sink_secret::not_declared_banner(
                            &step.name,
                        ));
                        match undeclared {
                            Some(why) => {
                                self.notifications.raise(
                                    Notification::new(
                                        banner,
                                        Severity::Warning,
                                        crate::sink_secret::NOT_DECLARED_TITLE,
                                    )
                                    .body(format!(
                                    "{} is saved, but a run cannot sign in to where it writes: \
                                     {why}",
                                    step.name
                                )),
                                );
                            }
                            None => {
                                self.notifications.dismiss(banner);
                            }
                        }
                    } else {
                        crate::operation::record_sql(&runner, &dir, &step.statement, &step.name)?;
                    }
                    self.charts.doc.mark_typed_recorded(&name);
                    self.operation
                        .prune_kept_schemas(self.charts.doc.typed_steps());
                    let is_join_step = step.join_config.is_none()
                        && (step
                            .operation
                            .as_ref()
                            .is_some_and(|r| r.long_name == "join-tables")
                            || crate::join_sql::parse_brightfield_join_header(&step.statement)
                                .is_some());
                    if is_join_step {
                        let header =
                            crate::join_sql::parse_brightfield_join_header(&step.statement)
                                .or_else(|| {
                                    crate::join_sync::header_from_recorded_step(&dir, &step.name)
                                });
                        if let Some(header) = header {
                            match crate::join_sync::sync_grid_join_to_model(
                                &dir, &step.name, &header,
                            ) {
                                Ok(true) => self.reload_open_model_from_disk(&dir),
                                Ok(false) => {}
                                Err(why) => {
                                    self.notifications.raise(
                                        Notification::new(
                                            NotificationId::new("sync-grid-join-model"),
                                            Severity::Warning,
                                            "Could not update model.ossie.yaml",
                                        )
                                        .body(format!(
                                            "Saved {}, but model.ossie.yaml could not be updated: {why}",
                                            step.name
                                        )),
                                    );
                                }
                            }
                        }
                    }
                    // A step this edition cannot run is recorded as authored, and said so as it is
                    // added: the Protocol keeps it, and what runs it, where something does, is named.
                    let beyond = if let Some(op) = &step.operator {
                        crate::beyond_edition::operator_step_in(
                            &dir,
                            &step.name,
                            &op.op_ref,
                            &op.with,
                            crate::edition::current(),
                        )
                    } else {
                        crate::beyond_edition::statement(
                            &step.name,
                            &step.statement,
                            crate::edition::current(),
                        )
                    };
                    if let Some(beyond) = beyond {
                        let body = if beyond.full_edition_runs_it() {
                            format!(
                                "{} The step is kept, and Brightfield Studio runs it.",
                                crate::beyond_edition::sentence(&beyond),
                            )
                        } else {
                            format!(
                                "{} The step is kept. {}",
                                crate::beyond_edition::sentence(&beyond),
                                beyond.runs_it()
                            )
                        };
                        self.notifications.raise(
                            Notification::new(
                                NotificationId::new(BEYOND_EDITION_BANNER),
                                Severity::Warning,
                                beyond.title(),
                            )
                            .body(body),
                        );
                    }
                    recorded.push(name);
                }
                // Applied to `arcform.yaml` as it stands at this Save, which an agent may have
                // written meanwhile: a step already gone from it is a draft with nothing left to
                // do, and goes quietly.
                //
                // Whether later steps read it is asked again here, over the Protocol as it stands
                // with the statements still kept: a reader an agent added, or a statement kept,
                // since the removal was drafted refuses it, naming them, and the draft stays. A
                // reader also being removed does not count. A removal is not one of the steps
                // this answers, which are the steps a Save added.
                PendingWork::Remove(name) => {
                    let inputs = match &source {
                        Some(source) => source.inputs_with_typed(self.charts.doc.typed_steps())?,
                        None => crate::protocol::load_protocol_through_arc_with_typed(
                            &dir,
                            crate::run::reading_duckdb().as_deref(),
                            self.charts.doc.typed_steps(),
                        )?,
                    };
                    let manifest_fallback = inputs
                        .reading
                        .is_none()
                        .then(|| arc::spec::Manifest::load(&dir).ok())
                        .flatten();
                    let scope_for = |step: &str,
                                     already: &std::collections::BTreeSet<String>|
                     -> std::collections::BTreeSet<String> {
                        if let Some(reading) = inputs.reading.as_ref() {
                            crate::protocol::removal_scope_from_reading(reading, step, already)
                        } else if let Some(manifest) = manifest_fallback.as_ref() {
                            crate::protocol::removal_scope_from_manifest(manifest, step, already).1
                        } else {
                            std::collections::BTreeSet::from([step.to_string()])
                        }
                    };
                    let mut removing_all = std::collections::BTreeSet::new();
                    for pending in self.charts.doc.removing_steps() {
                        let expanded = scope_for(&pending, &removing_all);
                        removing_all.extend(expanded);
                    }
                    let scope = scope_for(&name, &std::collections::BTreeSet::new());
                    let readers: Vec<String> =
                        crate::protocol::readers_of_set_in(&inputs.graph_full, &scope)
                            .into_iter()
                            .filter(|r| !removing_all.contains(r))
                            .collect();
                    if !readers.is_empty() {
                        return Err(readers_sentence(&name, &readers));
                    }
                    use crate::operation::StepRemoval;
                    match crate::operation::remove_step(&runner, &dir, &name)? {
                        // The manifest changed meanwhile and could not be put back, so the draft
                        // stays and nothing is marked recorded; the banner says only what is known.
                        StepRemoval::NotPutBack { missing } => {
                            self.refusal_title = Some(REMOVAL_NOT_PUT_BACK);
                            return Err(not_put_back_sentence(&name, missing.as_deref()));
                        }
                        StepRemoval::Removed {
                            left_behind: Some(why),
                        } => {
                            eprintln!("the removed step's SQL file was left behind: {why}");
                            self.notifications.raise(
                                Notification::new(
                                    NotificationId::new("remove-step-file"),
                                    Severity::Warning,
                                    SQL_FILE_LEFT_BEHIND,
                                )
                                .body(format!(
                                    "{name} was removed from the Protocol, but its SQL file could not be deleted \
                                     ({why}). You can delete it manually from the Protocol folder."
                                )),
                            );
                        }
                        StepRemoval::Removed { left_behind: None } | StepRemoval::Gone => {}
                    }
                    self.charts.doc.mark_removal_recorded(&name);
                }
            }
        }
        let mut recorded_waiting = Vec::new();
        for step in waiting_steps {
            if let Err(why) =
                crate::operation::record_step(&runner, &dir, &step.name, &step.request)
            {
                if !recorded_waiting.is_empty() {
                    let recorded_steps = self
                        .charts
                        .doc
                        .mark_waiting_steps_recorded(&recorded_waiting);
                    self.remember_recorded_step_parquets(&dir, recorded_steps);
                }
                return Err(why);
            }
            recorded_waiting.push(step.name.clone());
            recorded.push(step.name);
        }
        if !recorded_waiting.is_empty() {
            let recorded_steps = self
                .charts
                .doc
                .mark_waiting_steps_recorded(&recorded_waiting);
            self.remember_recorded_step_parquets(&dir, recorded_steps);
        }
        Ok(recorded)
    }

    /// Keep the temporary preview Parquet snapshots of freshly saved waiting
    /// steps alive in memory so opening the saved chart immediately after Save
    /// displays its rows before the next Run creates those tables in DuckDB.
    fn remember_recorded_step_parquets(
        &mut self,
        dir: &std::path::Path,
        recorded: crate::app::RecordedWaitingSteps,
    ) {
        for crate::app::RecordedWaitingParquet {
            step_name,
            parquet,
            profiles,
        } in recorded.parquets
        {
            self.recorded_step_parquets.retain(|entry| {
                !(super::node_move::same_protocol_dir(&entry.dir, dir)
                    && entry.step_name.eq_ignore_ascii_case(&step_name))
            });
            self.recorded_step_parquets
                .push(super::RecordedStepParquet {
                    dir: dir.to_path_buf(),
                    step_name,
                    parquet,
                    profiles,
                    _temp_dir: recorded.temp_dir.clone(),
                });
        }
    }

    /// **The entry of the Protocol file's `secrets:` the kept step `step` names** when
    /// it is recorded: the one its saved credential set is declared under, written
    /// now when the file lacks one that stands for it
    /// ([`crate::sink_secret::ensure_remote_sink_secret_binding`]), and no entry for
    /// a step with no set picked. A set that cannot be declared leaves the step to be saved
    /// without it, with why as the second answer for a banner to say once it is saved:
    /// the step and its destination are still the reader's work, and a run asks for
    /// what it lacks.
    fn sink_secrets(
        &mut self,
        dir: &std::path::Path,
        step: &crate::typed_sql::TypedStep,
    ) -> (Option<crate::sink_secret::SinkSecret>, Option<String>) {
        let Some((entry, service)) = step.destination.as_ref().and_then(|chosen| {
            Some((
                chosen.credential.as_deref()?,
                crate::destination_picker::RemoteService::of_address(&chosen.path)?,
            ))
        }) else {
            return (None, None);
        };
        match self.declare_sink_secret(dir, entry, service) {
            Ok(declared) => (Some(declared), None),
            Err(why) => (None, Some(why)),
        }
    }

    /// Declare the saved credential set `entry` in the Protocol in `dir` for a step that
    /// writes to `service`, and answer the entry. A variable that could not be bound on this
    /// computer is named in the answer, with the entry kept, for [`Self::say_unbound`] to
    /// say once the step is saved.
    ///
    /// # Errors
    ///
    /// Why the set could not be declared, with the file as it was.
    pub(super) fn declare_sink_secret(
        &mut self,
        dir: &std::path::Path,
        entry: &str,
        service: crate::destination_picker::RemoteService,
    ) -> Result<crate::sink_secret::SinkSecret, String> {
        if let Some(why) = self.credentials_load_error.clone() {
            return Err(format!(
                "your saved credentials could not be read on this computer ({why})."
            ));
        }
        if self.saved_databases_load_error.is_some() || self.saved_databases.is_degraded() {
            return Err(
                "saved databases could not be read on this computer, so database-owned \
                 credentials cannot be distinguished safely."
                    .to_string(),
            );
        }
        if self.saved_databases.owns_credential(entry) {
            return Err("database passwords cannot be bound to a remote destination.".to_string());
        }
        let declared = crate::sink_secret::ensure_remote_sink_secret_binding(
            dir,
            &mut self.credentials_vault,
            entry,
            service,
        )?;
        self.refresh_credentials_protocol_context();
        self.check_secrets_on_open();
        Ok(declared)
    }

    /// Say, once a step is saved with the entry `declared`, which of its variables
    /// could not be bound on this computer; with each one bound, an earlier such
    /// banner is taken down.
    pub(super) fn say_unbound(&mut self, declared: &crate::sink_secret::SinkSecret) {
        if declared.unbound.is_empty() {
            self.notifications
                .dismiss(NotificationId::new(crate::sink_secret::NOT_BOUND_BANNER));
        } else {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(crate::sink_secret::NOT_BOUND_BANNER),
                    Severity::Warning,
                    crate::sink_secret::NOT_BOUND_TITLE,
                )
                .body(format!(
                    "The Protocol file names the credentials, but they could not be kept for \
                     it on this computer, so a run will ask for them: {}",
                    declared.unbound.join("; ")
                )),
            );
        }
    }

    /// Take back an entry [`Self::declare_sink_secret`] wrote for a step that was then
    /// not saved with it ([`crate::sink_secret::withdraw`]).
    pub(super) fn withdraw_sink_secret(
        &mut self,
        dir: &std::path::Path,
        declared: &crate::sink_secret::SinkSecret,
    ) {
        crate::sink_secret::withdraw(dir, &mut self.credentials_vault, declared);
        self.refresh_credentials_protocol_context();
        self.check_secrets_on_open();
    }

    /// **Record the applied grid view through arc as generated steps**: the
    /// condition as `filter-rows`, then the order as `sort-rows` on the
    /// condition's table, each named by its effect
    /// ([`crate::generated::step_name_for`]) with a name no step of the folder
    /// and no kept statement holds. Answers the names recorded, in order.
    ///
    /// `--on` is the table the node in view makes, which for a data file is
    /// the load's table, never the step's own name. A part already recorded is
    /// not recorded again: after a Save that recorded the condition and not
    /// the order, this records only the order, on the condition's step.
    ///
    /// Each part is marked recorded as arc takes it, so a refusal of the second
    /// leaves the first recorded, as it is in the folder. A view recorded whole
    /// leaves the grid's row ([`crate::app::ChartDoc::mark_grid_order_recorded`]).
    ///
    /// # Errors
    ///
    /// arc's words for the first part it refused. The part after it is not
    /// tried.
    fn record_view(
        &mut self,
        runner: &crate::run::Runner,
        source: &crate::one_step::OneStepProtocol,
    ) -> Result<Vec<String>, String> {
        use crate::generated::{generated_protocol_in, step_name_for, KnownOperation};
        let manifest_path = crate::one_step::OneStepProtocol::manifest_path_in(&source.dir);
        let manifest_text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        let manifest = brightfield_protocol::parse_manifest_str(&manifest_text)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        // A kept statement's name was fixed when it was kept, and it may be
        // recorded after this view, so the view's steps do not take it.
        let mut taken: std::collections::BTreeSet<String> = manifest
            .in_run_order()
            .into_iter()
            .map(|s| s.name.clone())
            .chain(self.charts.doc.typed_steps().iter().map(|s| s.name.clone()))
            .collect();
        let root = generated_protocol_in(&manifest_text, &source.dir)
            .ok()
            .flatten()
            .map_or_else(|| source.name.clone(), |g| g.root_table);
        let in_view = self
            .charts
            .doc
            .operation_table()
            .map_or_else(|| root.clone(), str::to_owned);
        let mut recorded = Vec::new();

        if let Some(condition) = self
            .charts
            .doc
            .grid_condition_unrecorded()
            .map(str::to_owned)
        {
            let columns = self.view_columns(KnownOperation::FilterRows, &condition);
            let name = step_name_for(KnownOperation::FilterRows, &root, &columns, &taken);
            record_one(
                runner,
                &source.dir,
                KnownOperation::FilterRows,
                &in_view,
                &name,
                &condition,
            )?;
            taken.insert(name.clone());
            self.charts.doc.mark_grid_condition_recorded(name.clone());
            recorded.push(name);
        }
        if let Some(order) = self.charts.doc.grid_view().order.clone() {
            let on = self
                .charts
                .doc
                .grid_condition_held()
                .map_or_else(|| in_view.clone(), str::to_owned);
            let columns = self.view_columns(KnownOperation::SortRows, &order);
            let name = step_name_for(KnownOperation::SortRows, &root, &columns, &taken);
            record_one(
                runner,
                &source.dir,
                KnownOperation::SortRows,
                &on,
                &name,
                &order,
            )?;
            self.charts.doc.mark_grid_order_recorded();
            recorded.push(name);
        }
        // The view is recorded whole, so the grid goes on to the last step it was recorded as.
        if self.charts.doc.grid_condition_held().is_none() {
            self.view_recorded_as = recorded.last().cloned();
        }
        Ok(recorded)
    }

    /// The columns a view's condition or order names, as DuckDB parses it;
    /// none when there is no session to ask or it will not parse, which
    /// names the step by its effect alone.
    fn view_columns(
        &mut self,
        operation: crate::generated::KnownOperation,
        text: &str,
    ) -> Vec<String> {
        use crate::generated::KnownOperation;
        let Some(coordinator) = self.charts.doc.live_coordinator() else {
            return Vec::new();
        };
        let session = coordinator.session();
        match operation {
            KnownOperation::FilterRows => session.condition_columns(text),
            KnownOperation::SortRows => session.order_columns(text),
        }
        .unwrap_or_default()
    }

    /// **Take on the Protocol the folder holds now**, after a Save or a Run
    /// recorded the applied view whole or a kept statement.
    ///
    /// The manifest is read back as written, so the Steps sheet lists the
    /// steps arc appended, and the statements still kept (a refusal stopped
    /// the Save before them) are laid out after them, not recorded. The
    /// document keeps the data file it came from as its source, so Save and
    /// Run go on writing the load and running the folder, and the charts stay
    /// on the load's table. The ledger rail takes the default a Protocol of
    /// several steps opens with, and the newest step arc recorded is selected.
    ///
    /// A grid view recorded whole leaves its last step's table in the grid, as
    /// opening the Protocol again puts it there
    /// ([`Self::front_the_last_recorded_step`]): the rows the view showed stay
    /// on screen, now the step's, rather than the grid going back to the whole
    /// table.
    pub(super) fn adopt_saved_protocol(&mut self) {
        self.step_sql_read = None;
        let view_recorded_as = self.view_recorded_as.take();
        let source = self.protocol.doc.model.source().cloned();
        let dir = match &source {
            Some(source) => source.dir.clone(),
            None => match self.editable_protocol_dir() {
                Some(dir) => dir,
                None => return,
            },
        };
        // Through the call opening the folder makes, so what the window shows
        // after a Save is what reopening the folder would show, with what is
        // still kept after it
        // (`a_refusal_leaves_what_was_recorded_and_lays_out_the_rest_unrecorded`
        // in `tests/typed_sql_save.rs`).
        let held_view = match self.canvas_holds() {
            CanvasHolds::View { node, view } => self
                .protocol
                .doc
                .model
                .label_of(node)
                .map(|l| (l.to_lowercase(), *view)),
            _ => None,
        };
        let was_one_step = self.ledger_opens_collapsed();
        let typed = self.charts.doc.typed_steps();
        let reloaded = match &source {
            Some(source) => source.inputs_with_typed(typed),
            None => crate::protocol::load_protocol_through_arc_with_typed(
                &dir,
                crate::run::reading_duckdb().as_deref(),
                typed,
            ),
        };
        match reloaded {
            Ok(inputs) => {
                let newest = inputs
                    .generated
                    .as_ref()
                    .and_then(|g| {
                        g.steps
                            .iter()
                            .rev()
                            .find(|step| !typed.iter().any(|t| t.name == step.name))
                    })
                    .map(|step| {
                        (
                            step.name.clone(),
                            crate::generated::step_produced_table(step),
                        )
                    });
                self.protocol.doc.open_for_reload(inputs, false);
                self.charts.doc.versions_mut().invalidate();
                self.restore_step_pick_after_open();
                self.refresh_clean_step_buffers();
                if let Some(model) = self.model.as_mut().filter(|m| m.doc.protocol.dir == dir) {
                    model.invalidate_spine();
                }
                self.bump_step_values_revision();
                self.sink_output_dir_cache = None;
                self.model_summary_cache.clear();
                self.report_view_revision = self.report_view_revision.wrapping_add(1);
                self.hold_moved_node(false);
                if let Some((step_name, produced)) = &newest {
                    let target = produced
                        .as_deref()
                        .filter(|p| self.protocol.doc.model.node_of_step_table(p).is_some())
                        .unwrap_or(step_name.as_str());
                    self.protocol.doc.model.select_step_table(target);
                }
                // Rebind a pre-save `CanvasHolds::View` whose node was named
                // after `step.name` when Save promotes it to a custom-target
                // `manage-ddl` relation name (`step_produced_table`).
                if let Some((old_label, view)) = held_view {
                    let vanished = match self.canvas_holds() {
                        CanvasHolds::View { node, .. } => {
                            !self.protocol.doc.model.is_viewable(node)
                        }
                        _ => false,
                    };
                    if vanished {
                        let rebound = self
                            .protocol
                            .doc
                            .model
                            .generated()
                            .and_then(|g| {
                                crate::generated::find_step_for_label(&g.steps, &old_label, |s| {
                                    self.protocol.doc.model.is_typed(&s.name)
                                })
                            })
                            .and_then(crate::generated::step_produced_table)
                            .and_then(|produced| {
                                self.protocol
                                    .doc
                                    .model
                                    .node_of_step_table(&produced)
                                    .cloned()
                            });
                        if let Some(node) = rebound {
                            self.save_parked_node = Some(node.clone());
                            self.canvas_holds = CanvasHolds::View { node, view };
                        }
                    }
                }
                // Only when the view's step is the newest: a statement kept after the view
                // is the last thing made, and the spine selects its step.
                if let Some(node) = view_recorded_as
                    .filter(|step| newest.as_ref().map(|(n, _)| n) == Some(step))
                    .and_then(|step| self.protocol.doc.model.node_of_step_table(&step).cloned())
                {
                    self.save_parked_node = Some(node.clone());
                    self.canvas_holds = CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    };
                }
                if was_one_step && !self.ledger_opens_collapsed() {
                    self.apply_rail_defaults_for_growth();
                }
                self.say_folder_refused();
                self.say_reading_refused();
                self.say_refused(Ask::Not);
                self.say_possible_copies();
                self.wire_chart_columns();
            }
            Err(e) => eprintln!("the saved Protocol could not be taken on: {e}"),
        }
    }

    /// The chart half of [`Self::save_protocol`]: write the edits held since
    /// the last Save into the chart file beside `source`'s Protocol, and say
    /// why when they cannot be written.
    ///
    /// The banner is keyed, so a second failed Save replaces the first
    /// failure's words rather than stacking beside them, and a Save that
    /// writes the chart takes it down.
    fn save_chart_beside_protocol(&mut self, source: &crate::one_step::OneStepProtocol) {
        // A saved chart read from its own file is saved into that file.
        if self.save_the_saved_chart().is_some() {
            return;
        }
        // The chart document holds a node the window moved to or a draft,
        // whose chart would be written as the chart of the table the Protocol
        // opened as: a draft is written to its own file after the Protocol.
        if self.holds_a_moved_node() {
            return;
        }
        let chart_file = source.chart_file();
        let tables_before = super::draft_save::chart_file_read_tables(&chart_file);
        let saved = if self.charts.draft.is_some() {
            // Behind the draft is the opened table's own chart. It is written
            // only when the YAML editor has saved text for it since, with the
            // edits it was set aside with, as any Save of it writes them; those
            // edits alone are already in Versions.
            if !self.charts.doc.text_saved_behind_draft() {
                return;
            }
            let Some(stash) = self.charts.draft_stash.as_mut() else {
                return;
            };
            let stashed_waiting: Vec<crate::app::WaitingChartStep> =
                self.charts.doc.with_stashed(stash, |doc| {
                    doc.active_waiting_steps().into_iter().cloned().collect()
                });
            if !stashed_waiting.is_empty() {
                let Some(runner) = self.runner.clone() else {
                    let _ = self.say_chart_saved(Err(crate::app::ChartSaveError::Write {
                        path: chart_file.clone(),
                        error: std::io::Error::other(
                            "Brightfield cannot save steps in this window.",
                        ),
                    }));
                    return;
                };
                let mut recorded_waiting = Vec::new();
                for step in stashed_waiting {
                    if let Err(why) = crate::operation::record_step(
                        &runner,
                        &source.dir,
                        &step.name,
                        &step.request,
                    ) {
                        if !recorded_waiting.is_empty() {
                            if let Some(stash) = self.charts.draft_stash.as_mut() {
                                let recorded_steps = self.charts.doc.with_stashed(stash, |doc| {
                                    doc.mark_waiting_steps_recorded(&recorded_waiting)
                                });
                                self.remember_recorded_step_parquets(&source.dir, recorded_steps);
                            }
                        }
                        let _ = self.say_chart_saved(Err(crate::app::ChartSaveError::Write {
                            path: chart_file.clone(),
                            error: std::io::Error::other(why),
                        }));
                        return;
                    }
                    recorded_waiting.push(step.name);
                }
                if let Some(stash) = self.charts.draft_stash.as_mut() {
                    let recorded_steps = self.charts.doc.with_stashed(stash, |doc| {
                        doc.mark_waiting_steps_recorded(&recorded_waiting)
                    });
                    self.remember_recorded_step_parquets(&source.dir, recorded_steps);
                }
            }
            let Some(stash) = self.charts.draft_stash.as_mut() else {
                return;
            };
            let history = self.history.as_ref();
            self.charts
                .doc
                .with_stashed(stash, |doc| doc.save_chart_at(&chart_file, history))
        } else {
            self.charts
                .doc
                .save_chart_at(&chart_file, self.history.as_ref())
        };
        if self.say_chart_saved(saved).is_ok()
            && super::draft_save::chart_file_read_tables(&chart_file) != tables_before
        {
            self.adopt_saved_protocol();
        }
    }

    /// What a chart Save came to, said: the chart banner for a chart that was
    /// not written, and the history banner for a version that was not
    /// recorded. Each banner is keyed, so a second failed Save replaces the
    /// first failure's words rather than stacking beside them, and a Save that
    /// writes the chart takes it down. Answers whether the chart was written,
    /// with the reason when it was not.
    pub(super) fn say_chart_saved(
        &mut self,
        saved: Result<Option<brightfield_protocol::NotRecorded>, crate::app::ChartSaveError>,
    ) -> Result<(), String> {
        let banner = NotificationId::new("save-chart");
        let history_banner = NotificationId::new("save-history");
        // A Save may have recorded a version; the panel reads the store again.
        self.charts.doc.versions_mut().invalidate();
        match saved {
            Ok(not_recorded) => {
                self.notifications.dismiss(banner);
                // The chart was written either way; the history is the part
                // that can fail, and it says so rather than staying quiet. A
                // Save that recorded takes a failed one's banner down.
                match not_recorded {
                    None => {
                        self.notifications.dismiss(history_banner);
                    }
                    Some(why) => {
                        eprintln!("no version of the chart was recorded: {why}");
                        self.notifications.raise(
                            Notification::new(
                                history_banner,
                                Severity::Warning,
                                "No version of this chart was recorded",
                            )
                            .body(format!("The chart was saved. {why}")),
                        );
                    }
                }
                Ok(())
            }
            Err(e) => {
                eprintln!("could not save the chart: {e}");
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, "Could not save this chart")
                        .body(e.to_string()),
                );
                Err(e.to_string())
            }
        }
    }
}

/// Pin any `PackPolicy::Pinned` packs required by `op_ref` under top-level
/// `packs:` in `dir/arcform.yaml` when not already pinned, reading the latest
/// revision and digest from the pinned `arc` binary (`arc assets inspect`).
///
/// Checkpoints the pre-pin manifest in `history` (when provided) before
/// writing the pin without adding a separate Save entry, so a successful
/// `record_operator` keeps the pre-pin manifest reachable via Step back while
/// a refused `record_operator` that restores `arcform.yaml` leaves no phantom
/// pinned version in history.
///
/// Returns the original `arcform.yaml` bytes when it wrote one or more pins so
/// the caller can restore the manifest verbatim if `record_operator` refuses
/// the step; returns `Ok(None)` when no new pins were needed.
fn ensure_operator_pack_pins(
    runner: &crate::run::Runner,
    dir: &std::path::Path,
    op_ref: &str,
    history: Option<&brightfield_protocol::HistoryStore>,
) -> Result<Option<String>, String> {
    let required = crate::operator_ui::pinned_packs(op_ref);
    if required.is_empty() {
        return Ok(None);
    }
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let manifest = arc::spec::Manifest::load(dir).map_err(|e| e.to_string())?;
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|pack_id| !manifest.packs.contains_key(*pack_id))
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    let before = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("could not read {}: {e}", manifest_path.display()))?;
    let mut edits = Vec::with_capacity(missing.len());
    for pack_id in missing {
        let report = crate::assets::inspect_pack(runner, pack_id)?;
        let rev = report
            .latest_rev
            .as_deref()
            .and_then(|latest| report.available_revisions.iter().find(|r| r.rev == latest))
            .or_else(|| report.available_revisions.first())
            .ok_or_else(|| format!("pack `{pack_id}` has no revision in arc's catalogue"))?;
        edits.push(arc::spec::SpecEdit::SetPackPin {
            pack_id: pack_id.to_string(),
            rev: rev.rev.clone(),
            sha256: rev.pack_sha256.clone(),
        });
    }
    let _hold = crate::run::hold_for(dir);
    if let Some(store) = history {
        let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(store, dir);
        let local = store.open().map_err(|e| e.to_string())?;
        local
            .record_checkpoint(dir, &before)
            .map_err(|e| e.to_string())?;
        snap.finish();
    }
    arc::spec::edit_spec(dir, &edits).map_err(|e| e.to_string())?;
    Ok(Some(before))
}

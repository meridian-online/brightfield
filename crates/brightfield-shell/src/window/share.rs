//! Share: its menu, the Save a copy to share dialog, the run state that dialog reads, and the
//! Protocol archive it saves.

use std::path::{Path, PathBuf};

use brightfield_workbench::{chrome, RunState};
use meridian_design::{semantic, spacing};
use meridian_egui::{Severity, Toast};

use super::{declared_sentence, display_name, MeridianApp, Overlay, SHARE_PROTOCOL};

/// A Protocol archive the Share dialog asked to save, held for the save dialog
/// that runs after the frame: the Protocol folder, the default `exports/`
/// folder the dialog opens in, and the `<name>.zip` file name it offers.
pub(super) struct ArchiveToSave {
    pub(super) dir: PathBuf,
    pub(super) exports_dir: PathBuf,
    pub(super) file_name: String,
}

/// The default archive file name offered when sharing a Protocol named `name`:
/// `<name>.zip`, with any path separator replaced so the name stays inside the
/// chosen folder.
pub(super) fn archive_file_name(name: &str) -> String {
    let cleaned = name.trim().replace(['/', '\\'], "-");
    let stem = cleaned.trim_start_matches('.');
    let stem = if stem.is_empty() { "protocol" } else { stem };
    format!("{stem}.zip")
}

/// The Protocol folder's run state on disk, checking the manifest hash
/// (via [`crate::door_tree::run_state`]) and each SQL step's file on disk
/// against the newest finished whole run's recorded `sql_text`.
fn protocol_run_state_on_disk(dir: &Path) -> RunState {
    let state = crate::door_tree::run_state(dir);
    if !state.is_current() {
        return state;
    }
    let Ok(manifest) = arc::spec::Manifest::load(dir) else {
        return RunState::NeverRun;
    };
    let Some(view) = crate::run::whole_run_paths_newest_first(dir)
        .into_iter()
        .find_map(|path| {
            let bytes = std::fs::read(&path).ok()?;
            let view = brightfield_protocol::view_from_contract_bytes(&bytes).ok()?;
            (view.run.protocol == manifest.name && view.run.complete).then_some(view)
        })
    else {
        return RunState::NeverRun;
    };
    for step in manifest.leaves() {
        let Some(sql_path) = step
            .sql
            .as_deref()
            .or(step.check.as_deref())
            .or(step.measure.as_deref())
        else {
            continue;
        };
        let Ok(disk_text) = std::fs::read_to_string(dir.join(sql_path)) else {
            return RunState::StaleOwnEdit;
        };
        let Some(ran_step) = view.steps.get(&step.name) else {
            return RunState::StaleOwnEdit;
        };
        if let Some(ran_text) = ran_step.sql_text.as_deref() {
            let disk_norm = disk_text.replace("\r\n", "\n");
            let ran_norm = ran_text.replace("\r\n", "\n");
            if disk_norm.trim_end() != ran_norm.trim_end() {
                return RunState::StaleOwnEdit;
            }
        }
    }
    RunState::Fresh
}

impl MeridianApp {
    /// Where the Save a copy to share dialog drew its controls on the last
    /// frame it was open, or `None` when closed — a test hook, like
    /// [`Self::open_overlay`].
    #[must_use]
    pub fn share_dialog_drawn(&self) -> Option<&crate::share_dialog::ShareDialogDrawn> {
        self.share_dialog_drawn.as_ref()
    }

    /// The Share menu's rows as it drew them on the last frame, each verb with its rect; empty
    /// while it is closed. A test hook, like [`Self::open_overlay`].
    #[must_use]
    pub fn share_menu_rows(&self) -> &[(&'static str, egui::Rect)] {
        &self.share_menu_drawn
    }

    /// Open the Share menu below the title band's Share button. On the front
    /// door there is no Protocol to share, and it says so. Another overlay up
    /// keeps the modal slot; the menu opens once it is gone. Answers whether
    /// the menu is open.
    pub(super) fn open_share_menu(&mut self, ctx: &egui::Context) -> bool {
        if self.front_door_is_live() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    crate::share_menu::SHARE,
                    brightfield_keys::Need::Selected(brightfield_keys::Selected::Protocol),
                ),
            ));
            ctx.request_repaint();
            return false;
        }
        if self.overlay.is_none() {
            self.overlay = Some(Overlay::ShareMenu(crate::share_menu::ShareMenu::default()));
        }
        ctx.request_repaint();
        matches!(self.overlay, Some(Overlay::ShareMenu(_)))
    }

    /// Draw the open Share menu below the Share button and read its keys: the
    /// arrows walk its rows, Enter takes the row under the cursor, and Escape
    /// or a press outside it closes it. Each row is read through
    /// [`crate::ribbon::ribbon_views`], as the ribbon reads its commands, so a
    /// row that cannot act is greyed with its sentence. Answers the verb taken.
    pub(super) fn share_menu_ui(
        &mut self,
        ctx: &egui::Context,
        menu: &mut crate::share_menu::ShareMenu,
    ) -> meridian_egui::PopoverResponse<Option<&'static str>> {
        use crate::share_menu::{groups, menu_label, sections, ShareSection};
        let mut situation = self.situation();
        // On the panel grid no tile is open and there is no chart to draw, but
        // the picture is what the grid is there to hand over: its rows stay,
        // greyed with the sentence that says how to reach one.
        if matches!(self.canvas_holds, super::CanvasHolds::Chart)
            && self.tiles.as_ref().is_some_and(|t| t.selected().is_none())
        {
            situation.instead.push((
                brightfield_keys::Need::Selected(brightfield_keys::Selected::Chart),
                crate::share_menu::OPEN_A_TILE.to_owned(),
            ));
        }
        let shown_sections = sections(&situation);
        let views = crate::ribbon::ribbon_views(
            &groups(&shown_sections),
            &situation,
            self.dispatch_context(),
            brightfield_keys::KeyPlatform::host(),
        );
        // Each section's quiet heading names what it shares.
        let headings: Vec<String> = shown_sections
            .iter()
            .map(|section| match section {
                ShareSection::Picture => self
                    .charts
                    .doc
                    .composed
                    .title
                    .clone()
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Chart".to_owned()),
                ShareSection::Rows => self
                    .node_in_focus()
                    .and_then(|focus| {
                        focus
                            .table()
                            .map(|node| self.protocol.doc.model.node_label(node).to_owned())
                    })
                    .unwrap_or_else(|| "Table".to_owned()),
                ShareSection::Protocol => self
                    .held_protocol_dir()
                    .map_or_else(|| self.title(), |dir| display_name(&dir)),
            })
            .collect();
        let count: usize = views.iter().map(Vec::len).sum();
        let (down, up, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        if down {
            menu.step(false, count);
        }
        if up {
            menu.step(true, count);
        }
        let cursor = menu.cursor;
        let anchor = self.share_rect.or(self.run_rect).unwrap_or_else(|| {
            let screen = ctx.content_rect();
            egui::Rect::from_min_size(
                egui::pos2(screen.right() - 1.0, screen.top()),
                egui::vec2(1.0, 1.0),
            )
        });
        let sem = semantic(self.mode.is_dark());
        let mut drawn = Vec::with_capacity(count);
        let shown = meridian_egui::Popover::show_menu(
            ctx,
            "bf-share-menu",
            anchor,
            meridian_egui::Anchor::Below,
            |ui| {
                let mut picked = None;
                let mut at = 0;
                for (index, (heading, rows)) in headings.iter().zip(&views).enumerate() {
                    if index > 0 {
                        meridian_egui::menu_separator(ui);
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(spacing::SPACE_4);
                        ui.label(
                            egui::RichText::new(heading)
                                .font(crate::protocol::caption_font())
                                .color(chrome::colour(sem.text.muted)),
                        );
                    });
                    for view in rows {
                        let label = menu_label(view.longname, &view.label);
                        let mut item = meridian_egui::MenuItem::new(&label).cursor(cursor == at);
                        if let Some(key) = view.keycap.as_deref() {
                            item = item.keystroke(key);
                        }
                        if let Some(sentence) = view.unavailable.as_deref() {
                            item = item.unavailable(sentence);
                        }
                        let response = meridian_egui::menu_item(ui, item);
                        drawn.push((view.longname, response.response.rect));
                        let available = view.unavailable.is_none();
                        if response.clicked || (enter && cursor == at && available) {
                            picked = Some(view.longname);
                        }
                        if let Some(sentence) = view.unavailable.as_deref() {
                            let full = ui.available_width();
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add_space(spacing::SPACE_4);
                                ui.scope(|ui| {
                                    ui.set_width((full - spacing::SPACE_4 * 2.0).max(0.0));
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(sentence)
                                                .font(crate::protocol::caption_font())
                                                .color(chrome::colour(sem.text.muted)),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                            ui.add_space(spacing::SPACE_1);
                        }
                        at += 1;
                    }
                }
                picked
            },
        );
        self.share_menu_drawn = drawn;
        shown
    }

    /// Open the Save a copy to share dialog over the open Protocol folder.
    pub(super) fn open_share_dialog(&mut self, ctx: &egui::Context) {
        if self.front_door_is_live() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    SHARE_PROTOCOL,
                    brightfield_keys::Need::Selected(brightfield_keys::Selected::Protocol),
                ),
            ));
            ctx.request_repaint();
            return;
        }
        if self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        let Some(dir) = self.held_protocol_dir() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                "Open a Protocol folder to share it.",
            ));
            ctx.request_repaint();
            return;
        };
        let plan = match crate::share_protocol::plan(&dir) {
            Ok(plan) => plan,
            Err(err) => {
                self.toasts.push(Toast::new(
                    Severity::Warning,
                    format!("Could not prepare Protocol to share: {err}"),
                ));
                ctx.request_repaint();
                return;
            }
        };
        let run_state = self.share_run_state(&dir);
        self.overlay = Some(Overlay::ShareProtocol(Box::new(
            crate::share_dialog::ShareDialogState {
                dir,
                plan,
                run_state,
                bring_in_error: None,
            },
        )));
        ctx.request_repaint();
    }

    /// Re-read the open Share dialog's plan and run state after `bring_in` or
    /// after a Protocol run lands in `dir`.
    pub(super) fn refresh_share_dialog(&mut self, dir: &Path) {
        let same_dir = matches!(
            self.overlay.as_ref(),
            Some(Overlay::ShareProtocol(state)) if state.dir == dir
        );
        if !same_dir {
            return;
        }
        let run_state = self.share_run_state(dir);
        let refreshed_plan = crate::share_protocol::plan(dir);
        if let Some(Overlay::ShareProtocol(state)) = self.overlay.as_mut() {
            state.run_state = run_state;
            match refreshed_plan {
                Ok(plan) => state.plan = plan,
                Err(err) => state.bring_in_error = Some(err),
            }
        }
    }

    /// Bring small outside files into the Protocol folder and start a fresh run
    /// so the Protocol and its archive read the same relative sources.
    pub(super) fn bring_in_for_share(
        &mut self,
        ctx: &egui::Context,
        dir: &Path,
        files: &[PathBuf],
    ) {
        if self.run_is_refused(ctx) {
            return;
        }
        match crate::share_protocol::bring_in(dir, files) {
            Ok(_) => {
                if let Ok(sources) = crate::own_files::read_sources(dir) {
                    if let Some(own) = self.own_protocol.as_mut().filter(|o| o.dir == dir) {
                        own.sources = sources.clone();
                    }
                    if let Some(model) = self.model.as_mut().filter(|m| m.doc.protocol.dir == dir) {
                        model.doc.protocol.sources = sources;
                    }
                }
                if let Some(Overlay::ShareProtocol(state)) = self.overlay.as_mut() {
                    state.bring_in_error = None;
                }
                let _ = self.run_protocol(ctx);
                self.refresh_share_dialog(dir);
            }
            Err(err) => {
                if let Some(Overlay::ShareProtocol(state)) = self.overlay.as_mut() {
                    state.bring_in_error = Some(err);
                }
                self.refresh_share_dialog(dir);
            }
        }
        ctx.request_repaint();
    }

    /// Write the Protocol archive for `dir` to `path` and toast the outcome.
    pub(super) fn save_protocol_archive(&mut self, ctx: &egui::Context, dir: &Path, path: &Path) {
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written = crate::share_protocol::write_archive(dir, path);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if written.is_ok() {
            self.telemetry
                .record(crate::telemetry::events::UsageEvent::ShareUsed {
                    action: crate::telemetry::events::ShareAction::ProtocolArchive,
                    format: crate::telemetry::events::ShareFormat::Zip,
                });
        }
        self.toasts.push(match written {
            Ok(_) => Toast::new(Severity::Success, format!("Saved {name}")),
            Err(e) => Toast::new(Severity::Error, format!("Could not save {name}: {e}")),
        });
        ctx.request_repaint();
    }

    /// Current run freshness of `dir` for the Share dialog: non-current if any
    /// unsaved work or refusal stands in the window, or if the newest finished
    /// whole run on disk no longer matches the manifest or any SQL step file.
    fn share_run_state(&self, dir: &Path) -> RunState {
        if !self.refused.is_empty() {
            return RunState::Failed;
        }
        if !self.charts.doc.pending_in_order().is_empty()
            || !self.charts.doc.typed_steps().is_empty()
            || self.protocol.doc.model.has_stale_edits()
        {
            return RunState::StaleOwnEdit;
        }
        protocol_run_state_on_disk(dir)
    }
}

//! **Save writes a new chart to its own file.** A picked draft chart is
//! written to `charts/<name>.yaml` in the Protocol's folder, and a draft
//! dashboard to `dashboards/<name>.yaml`, after the Protocol's own Save, so
//! one press over a data file not yet saved writes its manifest first. Each
//! reads the Protocol's tables by name: the `data:` entry that gave the draft
//! its node's rows is taken out of what is written, so no saved file holds a
//! path to a copy of them. The folder is read again, so the chart is a node of
//! the graph and a row of the spine, and the chart is read back from its file
//! and holds the canvas over its table.
//!
//! **A saved chart's edits go into its own file.** A chart or dashboard read
//! from the Protocol's `charts/` or `dashboards/` folder is saved into that
//! file, never into the page of the table the Protocol opened as. No Save
//! writes to `panels/`.

use std::path::{Path, PathBuf};

use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};

use crate::draft::DraftKind;

use super::{CanvasHolds, MeridianApp, Notification, NotificationId, Severity, Toast};

/// The banner that says a new chart could not be saved.
const DRAFT_SAVE_BANNER: &str = "save-draft";

/// The banner naming YAML text a draft's Save could only keep in Versions. Its
/// own id, so the draft's successful save does not take it down.
pub(super) const TEXT_KEPT_BANNER: &str = "draft-text-kept";

/// `name`, or the first of `name_2`, `name_3` and so on that no file of
/// `folder` holds: a name another file took since the draft was named is not
/// written over.
fn free_name(folder: &Path, name: &str) -> String {
    let taken = |n: &str| folder.join(format!("{n}.yaml")).exists();
    if !taken(name) {
        return name.to_string();
    }
    (2_u32..)
        .map(|n| format!("{name}_{n}"))
        .find(|n| !taken(n))
        .expect("some number is free")
}

/// Normalized set of table names a chart file on disk reads, for detecting
/// whether a chart Save changed the Protocol graph's incoming table edges.
pub(super) fn chart_file_read_tables(path: &Path) -> std::collections::BTreeSet<String> {
    std::fs::read_to_string(path)
        .map(|text| {
            crate::protocol_panels::protocol_tables(&text)
                .into_iter()
                .map(|t| t.to_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

impl MeridianApp {
    /// The file the chart document's saved chart or dashboard is read from,
    /// while it holds one of the Protocol's `charts/` or `dashboards/` files
    /// other than the page of the table the file opened as: what a Save of its
    /// edits writes. `None` otherwise.
    pub(super) fn saved_chart_file(&self) -> Option<PathBuf> {
        let doc = &self.charts.doc;
        doc.drawn_over.as_ref()?;
        let file = doc.spec_path.clone()?;
        let folder = file.parent()?.file_name()?.to_str()?;
        (folder == CHARTS_DIR || folder == DASHBOARDS_DIR).then_some(file)
    }

    /// Whether the chart document's chart is written to a file of its own, a
    /// picked draft's or a saved chart's, rather than as the page of the table
    /// the Protocol opened as.
    pub(super) fn chart_has_its_own_file(&self) -> bool {
        self.charts.draft.as_ref().is_some_and(|d| d.picked) || self.saved_chart_file().is_some()
    }

    /// **Save the saved chart's edits into its own file**, through
    /// [`crate::app::ChartDoc::save_chart_at`], with a version recorded as for
    /// any chart file. Answers `None` while the document holds no saved
    /// chart, and what [`Self::say_chart_saved`] made of the Save otherwise.
    pub(super) fn save_the_saved_chart(&mut self) -> Option<Result<(), String>> {
        let file = self.saved_chart_file()?;
        let tables_before = chart_file_read_tables(&file);
        let saved = self.charts.doc.save_chart_at(&file, self.history.as_ref());
        let outcome = self.say_chart_saved(saved);
        if outcome.is_ok() && chart_file_read_tables(&file) != tables_before {
            self.adopt_saved_protocol();
        }
        Some(outcome)
    }

    /// **The file the picked draft's Save writes**: `<name>.yaml` in its
    /// kind's folder of the Protocol, under the next free number when another
    /// file took the name. What the close question names, a close without
    /// saving keeps a version of, and the Save writes, so the three agree.
    /// `None` while there is no picked draft or no folder.
    pub(super) fn draft_target(&self) -> Option<PathBuf> {
        let draft = self.charts.draft.as_ref().filter(|d| d.picked)?;
        let folder = self
            .protocol
            .doc
            .model
            .source()?
            .dir
            .join(draft.kind.folder());
        let name = free_name(&folder, &draft.name);
        Some(folder.join(format!("{name}.yaml")))
    }

    /// **Save the picked draft to its own file** in the Protocol's folder:
    /// `charts/<name>.yaml` for a chart, `dashboards/<name>.yaml` for a
    /// dashboard. Answers `None` while there is no picked draft or no folder,
    /// and the file written otherwise.
    ///
    /// The Protocol's folder is read again (`Self::adopt_saved_protocol`), so
    /// the chart is a node of its graph; the chart is read back from its file
    /// over the rows it was drawn over, held, and put on the canvas over its
    /// table. A draft that could not be written stays, with a banner saying why.
    pub fn save_draft(&mut self, ctx: &egui::Context) -> Option<Result<PathBuf, String>> {
        let draft = self.charts.draft.clone().filter(|d| d.picked)?;
        let target = self.draft_target()?;
        let banner = NotificationId::new(DRAFT_SAVE_BANNER);
        // Saving the draft drops the chart behind it, so text the Protocol's
        // Save could not write for that chart is kept in Versions first
        // (`saving_a_picked_new_chart_keeps_text_it_cannot_write_as_a_version`).
        let text_kept = match self.keep_text_behind_the_draft() {
            Ok(kept) => kept,
            Err(why) => {
                self.say_unsaved_not_kept(&why);
                ctx.request_repaint();
                return Some(Err(why));
            }
        };
        let has_countries_backdrop = self.charts.doc.live_spec().is_some_and(|spec| {
            brightfield_sql::emit::collect_marks(spec)
                .into_iter()
                .any(crate::pipeline::is_countries_backdrop)
        });
        let mut added_countries = None;
        let keep_countries_backdrop = match self
            .protocol
            .doc
            .model
            .source()
            .map(|source| source.dir.clone())
        {
            Some(dir) if has_countries_backdrop => {
                if crate::boundaries::has_bundled_countries(&dir) {
                    true
                } else if let Some(runner) = self.runner.clone() {
                    let before = crate::boundaries::before(&dir).ok();
                    match crate::boundaries::add_countries(&runner, &dir) {
                        Ok(crate::boundaries::Added::Recorded) => {
                            if let Some(before) = before {
                                if let Ok(written) = crate::boundaries::written_since(&dir, &before)
                                {
                                    if !written.is_empty() {
                                        added_countries = Some((runner, dir, written));
                                    }
                                }
                            }
                            true
                        }
                        Ok(crate::boundaries::Added::AlreadyThere) => true,
                        Err(e) => {
                            eprintln!(
                                "warning: {}: saving map without countries backdrop: {e}",
                                dir.display()
                            );
                            false
                        }
                    }
                } else {
                    false
                }
            }
            _ => true,
        };
        let folder = target.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = target
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let written = std::fs::create_dir_all(&folder)
            .map_err(|e| format!("Could not create {}: {e}", folder.display()))
            .and_then(|()| {
                self.charts
                    .doc
                    .save_chart_at_with_backdrop(
                        &target,
                        self.history.as_ref(),
                        keep_countries_backdrop,
                    )
                    .map_err(|e| e.to_string())
            });
        let not_recorded = match written {
            Ok(not_recorded) => not_recorded,
            Err(why) => {
                if let Some((runner, dir, added)) = added_countries {
                    let _ = crate::boundaries::undo(&runner, &dir, &added);
                }
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, format!("Could not save {name}"))
                        .body(why.clone()),
                );
                ctx.request_repaint();
                return Some(Err(why));
            }
        };
        self.notifications.dismiss(banner);
        let _ = self.say_chart_saved(Ok(not_recorded));
        let kept_banner = NotificationId::new(TEXT_KEPT_BANNER);
        match text_kept.as_deref().and_then(Path::file_name) {
            Some(file) => self.notifications.raise(
                Notification::new(
                    kept_banner,
                    Severity::Warning,
                    "Your YAML edits were not saved to the dashboard",
                )
                .body(format!(
                    "{name} was saved, but the edits to {} were not. You can recover them from \
                     Versions, where they are listed as closed unsaved.",
                    file.to_string_lossy()
                )),
            ),
            None => {
                self.notifications.dismiss(kept_banner);
            }
        }
        // The draft is a chart of the Protocol's now: the chart it took the
        // place of is not put back.
        self.charts.draft = None;
        self.charts.four_square = None;
        self.charts.four_square_worker.withdraw();
        self.charts.draft_stash = None;
        self.adopt_saved_protocol();
        let proto = self.protocol.doc.model.protocol.clone();
        let node = match draft.kind {
            DraftKind::Chart => brightfield_protocol::chart_file::chart_node_id(&proto, &name),
            DraftKind::Dashboard => {
                brightfield_protocol::chart_file::saved_dashboard_id(&proto, &name)
            }
        };
        if let Err(e) = self.open_chart_file(&node, &draft.table) {
            self.toasts.push(Toast::new(
                Severity::Error,
                format!("Saved {name}, but could not display it from its file: {e}"),
            ));
        }
        self.protocol.doc.model.set_held_chart(Some(node.clone()));
        let saved = CanvasHolds::Dashboard {
            node,
            table: draft.table,
        };
        // The canvas goes to the saved chart from the draft; a canvas already
        // put on another node, as a Save before a move is, stays there for the
        // move to follow.
        if matches!(self.canvas_holds, CanvasHolds::Draft { .. }) {
            self.graph_reached_from = None;
            self.canvas_holds = saved.clone();
        }
        self.settled_canvas = saved;
        self.toasts
            .push(Toast::new(Severity::Success, format!("Saved {name}")));
        ctx.request_repaint();
        Some(Ok(std::path::absolute(&target).unwrap_or(target)))
    }
}

#[cfg(test)]
mod tests {
    use super::free_name;

    #[test]
    fn a_name_another_file_took_takes_the_next_number() {
        let dir = tempfile::tempdir().expect("a folder");
        assert_eq!(free_name(dir.path(), "a"), "a");
        std::fs::write(dir.path().join("a.yaml"), "").expect("a file");
        std::fs::write(dir.path().join("a_2.yaml"), "").expect("a file");
        assert_eq!(free_name(dir.path(), "a"), "a_3");
    }

    #[test]
    fn saving_a_backdrop_draft_with_no_runner_omits_unbound_countries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let csv = dir.path().join("airports.csv");
        std::fs::write(
            &csv,
            "name,city,country,longitude,latitude\n\
             Sydney,Sydney,Australia,151.18,-33.95\n\
             London,London,United Kingdom,-0.45,51.47\n\
             Tokyo,Tokyo,Japan,140.39,35.77\n",
        )
        .expect("write csv");
        let boot = crate::window::Boot::data_file(csv.to_str().expect("utf-8 path"))
            .expect("open geo csv");
        let mut app = crate::window::MeridianApp::headless(boot, crate::design::Mode::Light);
        let ctx = egui::Context::default();
        let table = app
            .protocol_model()
            .table()
            .cloned()
            .expect("table asset id");
        assert!(app.open_draft(&ctx, &table), "open four-square draft");
        let map_cell = app
            .four_square_specs()
            .expect("four-square specs")
            .iter()
            .position(|spec| {
                spec.as_deref()
                    .is_some_and(|s| s.contains("from: countries") && !s.contains("vconcat:"))
            })
            .expect("point-map cell with countries backdrop");
        assert!(app.pick_suggestion(&ctx, map_cell), "pick point-map cell");
        let saved_path = app
            .save_draft(&ctx)
            .expect("save_draft returns Some")
            .expect("save_draft succeeds");
        let written = std::fs::read_to_string(&saved_path).expect("read saved chart");
        assert!(
            !written.contains("from: countries"),
            "without a runner to add the countries step, the saved chart must not name countries:\n{written}"
        );
    }
}

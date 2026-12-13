//! Exporting: a chart's picture copied or saved to a file, a table's rows saved as a
//! spreadsheet or CSV, and a bound report exported as a PDF, each held for the save dialog
//! that runs after the frame.

use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::SystemTime;

use brightfield_workbench::RunState;
use meridian_egui::{Severity, Toast};

use super::{declared_sentence, MeridianApp, Overlay, COPY_CHART_PICTURE};

/// A picture the export verb drew, held for the save dialog that runs after
/// the frame: the pixels, the folder the dialog opens in and the name it offers.
pub(super) struct PictureToSave {
    pub(super) image: image::RgbaImage,
    pub(super) dir: Option<PathBuf>,
    pub(super) stem: String,
}

/// A table's rows a save verb asked for, held for the save dialog that runs
/// after the frame: the last run's database, the table name, the format, the
/// folder the dialog opens in and the file name it offers.
pub(super) struct RowsToSave {
    pub(super) db: PathBuf,
    pub(super) table: String,
    pub(super) format: crate::export::DataFormat,
    pub(super) dir: Option<PathBuf>,
    pub(super) file_name: String,
}

/// A bound report PDF export waiting for the save dialog that runs after the frame.
pub(super) struct ReportPdfToSave {
    pub(super) dir: Option<PathBuf>,
    pub(super) file_name: String,
    pub(super) prepared: crate::export::PreparedReport,
    pub(super) allow_failed_guards: bool,
}

/// Confirmation dialog state when a bound report has failed or unrun premise checks.
#[derive(Clone, Debug)]
pub(super) struct ExportReportConfirmSheet {
    pub(super) file_name: String,
    pub(super) failed_guards: Vec<brightfield_report::GuardNotice>,
    pub(super) prepared: crate::export::PreparedReport,
}

/// Shared availability verdict for `export-report-pdf` across the ribbon, command palette,
/// menus, and Report header bar button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ReportExportReadiness {
    Ready {
        dir: PathBuf,
        confined: bool,
        report_stem: String,
    },
    Unavailable(String),
}

type FileStamp = Option<(Option<SystemTime>, u64)>;

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiskReportState {
    NoReport,
    NotRun,
    FailedRun,
    Stale,
    UnreadableSummary,
    Ready { report_stem: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReportDiskStamps {
    manifest: FileStamp,
    report: FileStamp,
    summary: FileStamp,
    db: FileStamp,
    runs_dir: FileStamp,
    latest_run: FileStamp,
    sql_stamps: Vec<(PathBuf, FileStamp)>,
}

/// Cached disk probe for [`MeridianApp::report_export_readiness`].
pub(super) struct CachedReportExport {
    dir: PathBuf,
    confined: bool,
    revision: u64,
    report_probe_path: PathBuf,
    db_probe_path: Option<PathBuf>,
    latest_run_path: Option<PathBuf>,
    stamps: ReportDiskStamps,
    state: DiskReportState,
}

fn file_stamp(path: &Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

fn collect_report_stamps(
    dir: &Path,
    report_probe_path: &Path,
    db_probe_path: Option<&Path>,
    latest_run_path: Option<&Path>,
    sql_paths: &[PathBuf],
) -> ReportDiskStamps {
    ReportDiskStamps {
        manifest: file_stamp(&dir.join(arc::spec::MANIFEST_FILENAME)),
        report: file_stamp(report_probe_path),
        summary: file_stamp(
            &dir.join(crate::share_protocol::RESULTS_DIR)
                .join("run-summary.json"),
        ),
        db: db_probe_path.and_then(file_stamp),
        runs_dir: file_stamp(&crate::run::runs_dir(dir)),
        latest_run: latest_run_path.and_then(file_stamp),
        sql_stamps: sql_paths
            .iter()
            .map(|p| (p.clone(), file_stamp(p)))
            .collect(),
    }
}

fn safe_pdf_file_name(stem: &str) -> String {
    let cleaned = stem.trim().replace(['/', '\\'], "-");
    let stem = cleaned.trim_start_matches('.');
    let stem = if stem.is_empty() { "report" } else { stem };
    format!("{stem}.pdf")
}

fn read_shipped_summary(dir: &Path) -> Result<Option<arc::spec::RunSummary>, ()> {
    let Ok(canon_dir) = dir.canonicalize() else {
        return Err(());
    };
    let raw_summary = dir
        .join(crate::share_protocol::RESULTS_DIR)
        .join("run-summary.json");
    if !raw_summary.exists() {
        return Ok(None);
    }
    let Ok(canon_summary) = raw_summary.canonicalize() else {
        return Err(());
    };
    if !canon_summary.starts_with(&canon_dir) || !canon_summary.is_file() {
        return Err(());
    }
    let Ok(text) = std::fs::read_to_string(&canon_summary) else {
        return Err(());
    };
    let Ok(summary) = serde_json::from_str::<arc::spec::RunSummary>(&text) else {
        return Err(());
    };
    Ok(Some(summary))
}

fn sql_steps_stale(dir: &Path, manifest: &arc::spec::Manifest) -> bool {
    let Some(view) = crate::run::whole_run_paths_newest_first(dir)
        .into_iter()
        .find_map(|path| {
            let bytes = std::fs::read(&path).ok()?;
            let view = brightfield_protocol::view_from_contract_bytes(&bytes).ok()?;
            (view.run.protocol == manifest.name && view.run.complete).then_some(view)
        })
    else {
        return false;
    };
    for step in &manifest.steps {
        let Some(sql_path) = step.sql.as_deref() else {
            continue;
        };
        let Ok(disk_text) = std::fs::read_to_string(dir.join(sql_path)) else {
            return true;
        };
        let Some(ran_step) = view.steps.get(&step.name) else {
            return true;
        };
        if let Some(ran_text) = ran_step.sql_text.as_deref() {
            if disk_text.replace("\r\n", "\n") != ran_text.replace("\r\n", "\n") {
                return true;
            }
        }
    }
    false
}

fn probe_disk_report_state(dir: &Path, confined: bool, revision: u64) -> CachedReportExport {
    let manifest_bytes = std::fs::read(dir.join(arc::spec::MANIFEST_FILENAME)).ok();
    let manifest = manifest_bytes
        .as_deref()
        .and_then(|b| arc::spec::Manifest::from_yaml_str(&String::from_utf8_lossy(b)).ok());
    let report_probe_path = manifest
        .as_ref()
        .and_then(|m| m.report.as_deref())
        .map_or_else(
            || dir.join(arc::spec::DEFAULT_REPORT_FILENAME),
            |raw| dir.join(raw),
        );
    let db_probe_path = manifest
        .as_ref()
        .and_then(|m| m.db_path(dir).ok())
        .or_else(|| arc::spec::protocol_db_path(dir).ok());
    let latest_run_path = crate::run::whole_run_paths_newest_first(dir)
        .into_iter()
        .next();
    let sql_paths: Vec<PathBuf> = manifest
        .as_ref()
        .map(|m| {
            m.steps
                .iter()
                .filter_map(|s| s.sql.as_deref().map(|rel| dir.join(rel)))
                .collect()
        })
        .unwrap_or_default();
    let stamps = collect_report_stamps(
        dir,
        &report_probe_path,
        db_probe_path.as_deref(),
        latest_run_path.as_deref(),
        &sql_paths,
    );

    let report_rel = arc::spec::report_path(dir).ok().flatten();
    let Some(rel) = report_rel else {
        return CachedReportExport {
            dir: dir.to_path_buf(),
            confined,
            revision,
            report_probe_path,
            db_probe_path,
            latest_run_path,
            stamps,
            state: DiskReportState::NoReport,
        };
    };
    let report_stem = rel
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "report".to_string());

    let state = if confined {
        match read_shipped_summary(dir) {
            Ok(Some(summary)) if summary.outcome == "success" => {
                DiskReportState::Ready { report_stem }
            }
            Ok(Some(_)) => DiskReportState::FailedRun,
            Ok(None) => DiskReportState::NotRun,
            Err(()) => DiskReportState::UnreadableSummary,
        }
    } else {
        match crate::door_tree::run_state(dir) {
            RunState::Failed => DiskReportState::FailedRun,
            RunState::StaleOwnEdit | RunState::StaleUpstream => DiskReportState::Stale,
            RunState::NeverRun | RunState::Previewed => {
                let db_exists = db_probe_path.as_deref().is_some_and(Path::is_file);
                if !db_exists {
                    match read_shipped_summary(dir) {
                        Ok(Some(summary)) if summary.outcome == "success" => {
                            DiskReportState::Ready { report_stem }
                        }
                        Ok(Some(_)) => DiskReportState::FailedRun,
                        Ok(None) => DiskReportState::NotRun,
                        Err(()) => DiskReportState::UnreadableSummary,
                    }
                } else {
                    DiskReportState::NotRun
                }
            }
            RunState::Fresh => {
                let db_exists = db_probe_path.as_deref().is_some_and(Path::is_file);
                let has_source = db_exists
                    || dir
                        .join(crate::share_protocol::RESULTS_DIR)
                        .join("run-summary.json")
                        .is_file();
                if !has_source {
                    DiskReportState::NotRun
                } else if let Some(manifest) = manifest.as_ref() {
                    if sql_steps_stale(dir, manifest) {
                        DiskReportState::Stale
                    } else {
                        DiskReportState::Ready { report_stem }
                    }
                } else {
                    DiskReportState::NotRun
                }
            }
        }
    };

    CachedReportExport {
        dir: dir.to_path_buf(),
        confined,
        revision,
        report_probe_path,
        db_probe_path,
        latest_run_path,
        stamps,
        state,
    }
}

/// The default file name offered when saving `table`'s rows in `format`: the
/// node's table name with the format's extension, with any path separator
/// replaced so the name stays inside the chosen folder.
fn rows_file_name(table: &str, format: crate::export::DataFormat) -> String {
    let cleaned = table.trim().replace(['/', '\\'], "-");
    let stem = cleaned.trim_start_matches('.');
    let stem = if stem.is_empty() { "table" } else { stem };
    format!("{stem}.{}", format.extension())
}

impl MeridianApp {
    /// **The plot a picture verb is about**: the one under the pointer, as it
    /// stood before any overlay opened ([`Self::hovered_plot`]), or, with the
    /// pointer off the plots, the one the keyboard's navigation verbs address —
    /// the first, until a gesture moves them to another.
    fn picture_plot(&self) -> usize {
        self.hovered_plot
            .unwrap_or_else(|| self.charts.doc.nav_plot())
    }

    /// Where an exported picture is offered and under what name: a panel open
    /// from its tile goes to its Protocol's `exports/` under the panel's name, as
    /// `brightfield export png` writes it; a data file's Protocol to its
    /// `exports/` under the chart's title; a chart spec beside the spec under its
    /// name. A chart with no file behind it offers its title and no folder.
    fn picture_destination(&self, plot: usize) -> (Option<PathBuf>, String) {
        let composed = &self.charts.doc.composed;
        let title = composed.title.clone().unwrap_or_default();
        let stem_of = |path: &Path| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (dir, base) = if let Some(file) = self.open_tile_path() {
            let protocol = file.parent().and_then(Path::parent).map(Path::to_path_buf);
            (
                protocol.map(|d| crate::chart_picture::exports_dir(&d)),
                stem_of(&file),
            )
        } else if let Some(source) = self.protocol.doc.model.source() {
            (Some(crate::chart_picture::exports_dir(&source.dir)), title)
        } else if let Some(spec) = self.charts.doc.spec_path.as_deref() {
            (spec.parent().map(Path::to_path_buf), stem_of(spec))
        } else {
            (None, title)
        };
        let stem = crate::chart_picture::file_stem(&base, plot, composed.plots.len());
        (dir, stem)
    }

    /// Copy the chart under the pointer to the clipboard as a picture, or draw
    /// it for the save dialog, as `longname` asks. A window with no chart says
    /// so rather than doing nothing.
    pub(super) fn chart_picture(&mut self, ctx: &egui::Context, longname: &str) {
        let plot = self.picture_plot();
        let drawn = crate::chart_picture::render_plot(
            &self.charts.doc.composed,
            plot,
            crate::chart_picture::PICTURE_SCALE,
        );
        let image = match drawn {
            Ok(image) => image,
            Err(why) => {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    format!("The chart could not be drawn as a picture: {why}"),
                ));
                ctx.request_repaint();
                return;
            }
        };
        if longname == COPY_CHART_PICTURE {
            ctx.copy_image(crate::chart_picture::clipboard_image(&image));
            self.toasts.push(Toast::new(
                Severity::Success,
                "Copied the chart as a picture",
            ));
        } else {
            let (dir, stem) = self.picture_destination(plot);
            if let Some(into) = self.exports_dir.clone() {
                self.save_picture(ctx, &image, &into.join(format!("{stem}.png")));
            } else {
                self.picture_to_save = Some(PictureToSave { image, dir, stem });
            }
        }
        ctx.request_repaint();
    }

    /// Save the focused table's whole output from the last run's database as
    /// Excel or CSV, raising the save panel in the Protocol's `exports/`
    /// folder (or writing straight into [`Self::exports_dir`] in headless
    /// tests). Refuses with the verb's declared sentence when no table is in
    /// focus, the node has not run, or an Excel export exceeds the sheet limit.
    pub(super) fn save_node_rows(
        &mut self,
        ctx: &egui::Context,
        longname: &str,
        format: crate::export::DataFormat,
    ) {
        let focus = self.node_in_focus();
        let Some(table_node) = focus.as_ref().and_then(|f| f.table()).cloned() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    longname,
                    brightfield_keys::Need::Selected(brightfield_keys::Selected::NodeRows),
                ),
            ));
            ctx.request_repaint();
            return;
        };
        // Exporting runs `COPY (SELECT * FROM <table>)` in DuckDB (and may
        // load the `excel` extension), so an untrusted or restricted Protocol
        // is refused before touching its database.
        if self.restricted.is_some() || self.held_untrusted().is_some() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    longname,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted),
                ),
            ));
            ctx.request_repaint();
            return;
        }
        let target = self
            .held_protocol_dir()
            .filter(|_| self.protocol.doc.model.node_has_run(&table_node))
            .and_then(|dir| {
                let manifest = arc::spec::Manifest::load(&dir).ok()?;
                let db = crate::node_rows::run_database(&dir, &manifest)?;
                Some((dir, db))
            });
        let Some((dir, db)) = target else {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    longname,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::NodeRun),
                ),
            ));
            ctx.request_repaint();
            return;
        };
        let table = self.protocol.doc.model.node_label(&table_node).to_string();
        if format == crate::export::DataFormat::Xlsx {
            if let Some(rows) = self
                .protocol
                .doc
                .model
                .node_row_count(&table_node)
                .filter(|&rows| !crate::export::fits_a_sheet(rows))
            {
                self.toasts.push(Toast::new(
                    Severity::Info,
                    format!(
                        "{table} has {rows} rows, more than an Excel sheet holds; save it as CSV."
                    ),
                ));
                ctx.request_repaint();
                return;
            }
        }
        let file_name = rows_file_name(&table, format);
        if let Some(into) = self.exports_dir.clone() {
            self.save_rows(ctx, &db, &table, format, &into.join(&file_name));
        } else {
            self.rows_to_save = Some(RowsToSave {
                db,
                table,
                format,
                dir: Some(crate::chart_picture::exports_dir(&dir)),
                file_name,
            });
        }
        ctx.request_repaint();
    }

    /// Write `table` from `db` to `path` in `format` and say where it went, or
    /// why not.
    pub(super) fn save_rows(
        &mut self,
        ctx: &egui::Context,
        db: &Path,
        table: &str,
        format: crate::export::DataFormat,
        path: &Path,
    ) {
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written = crate::export::export_table(db, table, format, path);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.toasts.push(match written {
            Ok(_) => Toast::new(Severity::Success, format!("Saved {name}")),
            Err(e) => Toast::new(Severity::Error, format!("Could not save {name}: {e}")),
        });
        ctx.request_repaint();
    }

    /// Write an exported picture to `path` and say where it went, or why not.
    pub(super) fn save_picture(
        &mut self,
        ctx: &egui::Context,
        image: &image::RgbaImage,
        path: &Path,
    ) {
        // A picture bound for a folder inside a Protocol's folder that has gone, the default
        // `exports` beside the Protocol, would make that folder again; it is refused with the
        // banner that says the folder is gone.
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|e| e.to_string())
            .and_then(|()| image.save(path).map_err(|e| e.to_string()));
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if written.is_ok() {
            self.telemetry
                .record(crate::telemetry::events::UsageEvent::ChartExported);
        }
        self.toasts.push(match written {
            Ok(()) => Toast::new(Severity::Success, format!("Exported {name}")),
            Err(e) => Toast::new(Severity::Error, format!("Could not export {name}: {e}")),
        });
        ctx.request_repaint();
    }

    /// Clear the cached disk probe for `export-report-pdf` readiness.
    pub(super) fn invalidate_report_export_cache(&self) {
        *self
            .report_export_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn cached_disk_report_state(&self, dir: &Path, confined: bool) -> DiskReportState {
        let mut guard = self
            .report_export_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = guard.as_ref() {
            if cached.dir == dir
                && cached.confined == confined
                && cached.revision == self.report_view_revision
            {
                let sql_paths: Vec<PathBuf> = cached
                    .stamps
                    .sql_stamps
                    .iter()
                    .map(|(p, _)| p.clone())
                    .collect();
                let current_stamps = collect_report_stamps(
                    dir,
                    &cached.report_probe_path,
                    cached.db_probe_path.as_deref(),
                    cached.latest_run_path.as_deref(),
                    &sql_paths,
                );
                if current_stamps == cached.stamps {
                    return cached.state.clone();
                }
            }
        }
        let fresh = probe_disk_report_state(dir, confined, self.report_view_revision);
        let state = fresh.state.clone();
        *guard = Some(fresh);
        state
    }

    /// Single shared availability predicate for `export-report-pdf`, read identically by
    /// the Publish ribbon tab, the command palette, the menus, and the Report header bar button.
    pub(super) fn report_export_readiness(&self) -> ReportExportReadiness {
        let default_sentence = || {
            brightfield_keys::Need::Condition(brightfield_keys::Condition::ReportToExport)
                .default_sentence()
                .to_string()
        };
        if self.front_door_is_live() {
            return ReportExportReadiness::Unavailable(default_sentence());
        }
        let Some(dir) = self.held_protocol_dir() else {
            return ReportExportReadiness::Unavailable(default_sentence());
        };
        let confined = self.restricted.is_some() || self.held_untrusted().is_some();
        let disk = self.cached_disk_report_state(&dir, confined);
        match disk {
            DiskReportState::NoReport => {
                ReportExportReadiness::Unavailable("This Protocol has no report file.".to_string())
            }
            DiskReportState::UnreadableSummary => {
                ReportExportReadiness::Unavailable("Shipped report results are unreadable.".to_string())
            }
            _ if self.run_in_progress() || self.runs_folder(&dir) => {
                ReportExportReadiness::Unavailable(
                    "Wait for the run to finish before exporting its report.".to_string(),
                )
            }
            DiskReportState::FailedRun => ReportExportReadiness::Unavailable(
                "Fix the failed run before exporting its report.".to_string(),
            ),
            _ if !confined && self.unrecorded_failures.contains_key(&dir) => {
                ReportExportReadiness::Unavailable(
                    "Fix the failed run before exporting its report.".to_string(),
                )
            }
            DiskReportState::NotRun => ReportExportReadiness::Unavailable(
                "Run the Protocol before exporting its report.".to_string(),
            ),
            DiskReportState::Stale => ReportExportReadiness::Unavailable(
                "Run the Protocol again before exporting its report: the Protocol changed after its last run."
                    .to_string(),
            ),
            DiskReportState::Ready { report_stem } => {
                if !confined
                    && (!self.charts.doc.pending_in_order().is_empty()
                        || !self.charts.doc.typed_steps().is_empty()
                        || self.protocol.doc.model.has_stale_edits())
                {
                    return ReportExportReadiness::Unavailable(
                        "Save and run the Protocol before exporting its report.".to_string(),
                    );
                }
                ReportExportReadiness::Ready {
                    dir,
                    confined,
                    report_stem,
                }
            }
        }
    }

    /// Execute `export-report-pdf` from any UI entry point (Publish ribbon, command palette,
    /// or the Report header bar button). Opens the failed-guard confirmation modal when any guard
    /// failed or did not run; otherwise queues the native save dialog (or writes directly into
    /// [`Self::exports_dir`] in headless tests).
    pub(super) fn export_report_pdf(&mut self, ctx: &egui::Context) -> bool {
        let (dir, confined, report_stem) = match self.report_export_readiness() {
            ReportExportReadiness::Ready {
                dir,
                confined,
                report_stem,
            } => (dir, confined, report_stem),
            ReportExportReadiness::Unavailable(sentence) => {
                self.toasts.push(Toast::new(Severity::Info, sentence));
                ctx.request_repaint();
                return false;
            }
        };
        if self.refuse_if_the_folder_is_gone(ctx) {
            return false;
        }
        let file_name = safe_pdf_file_name(&report_stem);
        let prepared = match crate::export::prepare_report_classified(
            &dir,
            confined,
            Some(self.report_worker.chart_cache()),
        ) {
            Ok(report) => report,
            Err(crate::export::ReportLoadProblem::NeedsRun { detail, .. }) => {
                self.invalidate_report_export_cache();
                self.toasts.push(Toast::new(Severity::Warning, detail));
                ctx.request_repaint();
                return false;
            }
            Err(crate::export::ReportLoadProblem::Error(lines)) => {
                self.toasts.push(Toast::new(
                    Severity::Error,
                    format!("Could not export {file_name}: {}", lines.join("; ")),
                ));
                ctx.request_repaint();
                return false;
            }
        };

        if !prepared.failed_guards.is_empty() {
            self.overlay = Some(Overlay::ExportReportConfirm(Box::new(
                ExportReportConfirmSheet {
                    file_name,
                    failed_guards: prepared.failed_guards.clone(),
                    prepared,
                },
            )));
            ctx.request_repaint();
            return true;
        }

        self.finish_report_pdf_export(ctx, prepared, &file_name, false);
        true
    }

    /// Write an already-prepared report PDF into [`Self::exports_dir`], or queue it for
    /// the post-frame native save dialog.
    pub(super) fn finish_report_pdf_export(
        &mut self,
        ctx: &egui::Context,
        prepared: crate::export::PreparedReport,
        file_name: &str,
        allow_failed_guards: bool,
    ) {
        if let Some(into) = self.exports_dir.clone() {
            self.save_report_pdf(ctx, prepared, allow_failed_guards, &into.join(file_name));
        } else {
            let dir = prepared.report_file.parent().map(Path::to_path_buf);
            self.report_pdf_to_save = Some(ReportPdfToSave {
                dir,
                file_name: file_name.to_string(),
                prepared,
                allow_failed_guards,
            });
        }
        ctx.request_repaint();
    }

    /// Compile `prepared` to PDF at `path` and toast the outcome.
    pub(super) fn save_report_pdf(
        &mut self,
        ctx: &egui::Context,
        mut prepared: crate::export::PreparedReport,
        allow_failed_guards: bool,
        path: &Path,
    ) {
        if self
            .gone_protocol_dir()
            .is_some_and(|gone| path.starts_with(&gone))
        {
            self.say_if_the_folder_is_gone(ctx);
            return;
        }
        let written =
            crate::export::write_prepared_report_pdf(&mut prepared, path, allow_failed_guards);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.toasts.push(match written {
            Ok(()) => Toast::new(Severity::Success, format!("Exported {name}")),
            Err(lines) => Toast::new(
                Severity::Error,
                format!("Could not export {name}: {}", lines.join("; ")),
            ),
        });
        ctx.request_repaint();
    }
}

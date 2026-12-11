//! Exporting: a chart's picture copied or saved to a file, and a table's rows saved as a
//! spreadsheet or CSV, each held for the save dialog that runs after the frame.

use std::path::{Path, PathBuf};

use meridian_egui::{Severity, Toast};

use super::{declared_sentence, MeridianApp, COPY_CHART_PICTURE};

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
}

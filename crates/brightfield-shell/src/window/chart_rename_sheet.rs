//! **Rename chart**: a name field over the chart on the canvas. A saved
//! chart's file in the Protocol's `charts/` or `dashboards/` folder is moved
//! to the new name, and the dashboards that arrange a chart follow it
//! ([`crate::chart_rename::rename_chart`]); the folder is read again, so its
//! node and its spine row take the new name, and the canvas and the held chart
//! go with it. A draft takes the name its Save writes, and nothing is written.
//! A refused name is said in the field, which stays open for another.

use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
use meridian_egui::{ModalChrome, ModalLayer};

use crate::draft::DraftKind;

use super::{chrome, CanvasHolds, MeridianApp, Severity, Toast};

/// The longname of Rename chart.
pub(super) const RENAME_CHART: &str = "rename-chart";

/// The name field Rename chart opens: the name typed, and why the last one
/// was refused.
#[derive(Debug)]
pub(super) struct RenameChartSheet {
    /// The name being typed, the chart's own to begin with.
    pub(super) text: String,
    /// Why the last name was refused, said under the field.
    pub(super) refused: Option<String>,
    /// Whether the field takes the keyboard on its next frame.
    pub(super) focus: bool,
}

/// What the chart on the canvas is renamed as: a draft, or a saved file.
enum Renamed {
    /// The draft, of its kind, under its name.
    Draft(DraftKind, String),
    /// A saved chart's or dashboard's file in the Protocol's folder.
    File(DraftKind, String),
}

impl MeridianApp {
    /// What Rename chart would rename: the draft on the canvas, or the saved
    /// chart or dashboard the canvas shows from its own file, never the
    /// table's own generated dashboard. `None` otherwise.
    fn chart_to_rename(&self) -> Option<Renamed> {
        if let (CanvasHolds::Draft { .. }, Some(draft)) =
            (&self.canvas_holds, self.charts.draft.as_ref())
        {
            return Some(Renamed::Draft(draft.kind, draft.name.clone()));
        }
        let CanvasHolds::Dashboard { node, .. } = &self.canvas_holds else {
            return None;
        };
        if self.protocol.doc.model.held_chart() != Some(node) {
            return None;
        }
        let file = self.saved_chart_file()?;
        let kind = match file.parent()?.file_name()?.to_str()? {
            CHARTS_DIR => DraftKind::Chart,
            DASHBOARDS_DIR => DraftKind::Dashboard,
            _ => return None,
        };
        let name = file.file_stem()?.to_str()?.to_string();
        Some(Renamed::File(kind, name))
    }

    /// The name the chart on the canvas is kept under: a draft's name, or the
    /// stem of the saved chart's or dashboard's file, the name Rename chart
    /// shows and changes. `None` when the canvas holds neither.
    pub(super) fn chart_name_on_canvas(&self) -> Option<String> {
        match self.chart_to_rename()? {
            Renamed::Draft(_, name) | Renamed::File(_, name) => Some(name),
        }
    }

    /// The name of the saved chart the canvas shows from its own file in the
    /// Protocol's `charts/` folder; `None` when the canvas holds a draft or a
    /// dashboard instead.
    pub(super) fn saved_chart_on_canvas(&self) -> Option<String> {
        match self.chart_to_rename()? {
            Renamed::File(DraftKind::Chart, name) => Some(name),
            _ => None,
        }
    }

    /// Whether the canvas holds a chart Rename chart can rename.
    pub(super) fn has_chart_to_rename(&self) -> bool {
        self.chart_to_rename().is_some()
    }

    /// **Rename the chart on the canvas to `to`**, answering the name it is
    /// kept under. A draft's name changes and nothing is written; a saved
    /// chart's file is moved and the dashboards naming it rewritten, and the
    /// Protocol is laid out again from its folder with the chart held under
    /// its new node.
    ///
    /// # Errors
    ///
    /// Why the name was refused, or why nothing on the canvas can be renamed.
    pub fn rename_chart(&mut self, ctx: &egui::Context, to: &str) -> Result<String, String> {
        let refuse = || "Rename chart needs a new or saved chart on the canvas.".to_string();
        let renamed = self.chart_to_rename().ok_or_else(refuse)?;
        let model = &self.protocol.doc.model;
        let dir = model.source().map(|s| s.dir.clone()).ok_or_else(refuse)?;
        let tables = model.tables();
        let labels: Vec<&str> = tables.iter().map(|(_, label, _)| label.as_str()).collect();
        let name = match renamed {
            Renamed::Draft(kind, from) => {
                let name = crate::chart_rename::checked_name(&dir, &labels, kind, &from, to)?;
                if let Some(draft) = self.charts.draft.as_mut() {
                    draft.name.clone_from(&name);
                }
                name
            }
            Renamed::File(kind, from) => {
                let renamed = crate::chart_rename::rename_chart(
                    &dir,
                    &labels,
                    kind,
                    &from,
                    to,
                    self.history.as_ref(),
                )?;
                let name = renamed
                    .file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                // The file has moved: the window follows it whatever a
                // dashboard or the history store made of the rename, and then
                // says what did not follow.
                self.follow_the_renamed_file(kind, &name, renamed.file);
                if !renamed.unfollowed.is_empty() {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!(
                            "{name} was renamed, but not every dashboard follows: {}",
                            renamed.unfollowed.join(" ")
                        ),
                    ));
                }
                if let Some(why) = renamed.history_warning {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!(
                            "{name} was renamed, but its version history could not be moved: {why}"
                        ),
                    ));
                }
                name
            }
        };
        ctx.request_repaint();
        Ok(name)
    }

    /// After a saved chart's file was moved to `file`, named `name`: the chart
    /// document reads it there, the Protocol is laid out again from its
    /// folder, and the held chart and the canvas take the new node.
    fn follow_the_renamed_file(&mut self, kind: DraftKind, name: &str, file: std::path::PathBuf) {
        let file = std::path::absolute(&file).unwrap_or(file);
        self.charts.doc.spec_path = Some(file);
        self.charts.doc.wire_watch();
        self.charts.doc.versions_mut().invalidate();
        // Renaming a chart re-reads the Protocol folder to update its node and
        // spine row, without slamming open rails (such as Versions) shut.
        let collapsed = self.collapsed.clone();
        let inspector_open = self.inspector_open.clone();
        self.adopt_saved_protocol();
        self.collapsed = collapsed;
        self.inspector_open = inspector_open;
        let proto = self.protocol.doc.model.protocol.clone();
        let node = match kind {
            DraftKind::Chart => brightfield_protocol::chart_file::chart_node_id(&proto, name),
            DraftKind::Dashboard => {
                brightfield_protocol::chart_file::saved_dashboard_id(&proto, name)
            }
        };
        self.protocol.doc.model.set_held_chart(Some(node.clone()));
        if let CanvasHolds::Dashboard { table, .. } = &self.canvas_holds {
            self.canvas_holds = CanvasHolds::Dashboard {
                node,
                table: table.clone(),
            };
            self.settled_canvas = self.canvas_holds.clone();
        }
    }

    /// **Open the name field over the chart on the canvas**, holding its name.
    pub(super) fn open_rename_chart(&mut self) {
        let name = match self.chart_to_rename() {
            Some(Renamed::Draft(_, name) | Renamed::File(_, name)) => name,
            None => return,
        };
        self.overlay = Some(super::Overlay::RenameChart(RenameChartSheet {
            text: name,
            refused: None,
            focus: true,
        }));
    }

    /// Rename chart, if the registry's `rename-chart` keystroke is down this
    /// frame. Gated as the other window keys are; a key that cannot act says
    /// why.
    pub(super) fn rename_chart_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self
            .rename_chart_binding
            .is_some_and(|t| super::consume_token(ctx, t))
            && !self.refuse_key(ctx, RENAME_CHART)
        {
            self.answered(RENAME_CHART);
            self.open_rename_chart();
            ctx.request_repaint();
        }
    }

    /// **Draw the name field** and carry out what it was answered with: Enter
    /// or Rename renames, keeping the field open with the reason when the name
    /// is refused, and Esc or the backdrop cancels. Answers whether it closes.
    pub(super) fn rename_chart_ui(
        &mut self,
        ctx: &egui::Context,
        sheet: &mut RenameChartSheet,
    ) -> bool {
        // Enter submits, as Rename does; Esc and a click on the backdrop
        // cancel. Consumed before the card draws so Enter honours the footer
        // hint whether or not the text field currently holds focus, while
        // TextEdit still processes any typing delivered in the same frame
        // before `sheet.text` is read.
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let chrome = ModalChrome::new()
            .title("Rename chart")
            .enter_hint("rename")
            .esc_hint("cancel");
        let shown = ModalLayer::show(ctx, "bf-overlay-rename-chart", &chrome, |ui| {
            rename_chart_body(ui, sheet)
        });
        let (clicked, field_id) = shown.inner;
        if enter || clicked {
            let to = sheet.text.clone();
            match self.rename_chart(ctx, &to) {
                Ok(name) => {
                    if let Some(focused) = ctx.memory(egui::Memory::focused) {
                        ctx.memory_mut(|m| m.surrender_focus(focused));
                    }
                    self.toasts
                        .push(Toast::new(Severity::Success, format!("Renamed to {name}")));
                    return true;
                }
                Err(why) => {
                    sheet.refused = Some(why);
                    ctx.memory_mut(|m| m.request_focus(field_id));
                    ctx.request_repaint();
                    return false;
                }
            }
        }
        if shown.dismissed {
            if let Some(focused) = ctx.memory(egui::Memory::focused) {
                ctx.memory_mut(|m| m.surrender_focus(focused));
            }
        }
        shown.dismissed
    }
}

/// The field's body: the name, why the last one was refused, and Rename.
/// Answers whether the Rename button was clicked, and the name field's widget
/// id so the host can focus or surrender it.
fn rename_chart_body(ui: &mut egui::Ui, sheet: &mut RenameChartSheet) -> (bool, egui::Id) {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    ui.label(
        egui::RichText::new("The name its file is kept under, in the Protocol's folder.")
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(gap);
    let field = ui.add(egui::TextEdit::singleline(&mut sheet.text).id_salt("bf-rename-chart"));
    if sheet.focus {
        sheet.focus = false;
        field.request_focus();
    }
    if let Some(why) = &sheet.refused {
        ui.add_space(gap);
        ui.label(egui::RichText::new(why).color(chrome::colour(sem.text.secondary)));
    }
    ui.add_space(gap);
    (ui.button("Rename").clicked(), field.id)
}

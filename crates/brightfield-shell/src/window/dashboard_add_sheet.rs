//! **Add to dashboard**: a list of dashboards over the saved chart on the
//! canvas. The dashboards the window has open as places come first, then the
//! Protocol's other saved dashboards, then New dashboard. The one taken gets
//! the chart as a row at the foot of its page
//! ([`crate::dashboard_place::add_to_dashboard`]), or New dashboard writes one
//! arranging the chart alone ([`crate::dashboard_place::new_dashboard`]). The
//! folder is read again, so the graph draws the chart's edge to the dashboard
//! and the spine lists it; the chart stays on the canvas. A refusal is said
//! under the list, which stays open.

use brightfield_model::panel_capture::DASHBOARDS_DIR;
use meridian_egui::{ModalChrome, ModalLayer};

use super::{chrome, CanvasHolds, MeridianApp, Severity, Toast};

/// The longname of Add to dashboard.
pub(super) const ADD_TO_DASHBOARD: &str = "add-chart-to-dashboard";

/// The list's last row, which starts a new dashboard arranging the chart.
pub const NEW_DASHBOARD: &str = "New dashboard";

/// What an open dashboard's row says after its name.
const OPEN_MARK: &str = " \u{b7} open";

/// The list Add to dashboard opens: the chart it adds, the dashboards it
/// could go on, and the row chosen.
#[derive(Debug)]
pub(super) struct AddToDashboardSheet {
    /// The saved chart's name, its file's in `charts/`.
    pub(super) chart: String,
    /// The dashboards' names: the open ones first, in the places' order.
    pub(super) choices: Vec<String>,
    /// How many of `choices`, from the first, the window has open.
    pub(super) open: usize,
    /// The row chosen: one of `choices`, or New dashboard at `choices.len()`.
    pub(super) selected: usize,
    /// Why the last row taken was refused, said under the list.
    pub(super) refused: Option<String>,
    /// Whether the arrows moved the choice this frame, so the list scrolls
    /// to it.
    pub(super) scroll_to_selected: bool,
}

impl MeridianApp {
    /// The name of the saved chart on the canvas, its file's in the
    /// Protocol's `charts/` folder: what Add to dashboard adds. `None` unless
    /// the canvas shows such a chart.
    fn chart_to_place(&self) -> Option<String> {
        self.saved_chart_on_canvas()
    }

    /// Whether the canvas holds a saved chart Add to dashboard can add.
    pub(super) fn has_chart_to_place(&self) -> bool {
        self.chart_to_place().is_some()
    }

    /// The Protocol's saved dashboards, the ones open as places first in the
    /// places' order and the rest by name, and how many are open.
    fn dashboard_choices(&self) -> (Vec<String>, usize) {
        let model = &self.protocol.doc.model;
        let Some(dir) = model.source().map(|s| s.dir.clone()) else {
            return (Vec::new(), 0);
        };
        let proto = &model.protocol;
        let tables = model.tables();
        let labels: Vec<&str> = tables.iter().map(|(_, label, _)| label.as_str()).collect();
        let mut rest = crate::dashboard_place::dashboards_in(&dir, &labels);
        let mut open = Vec::new();
        for place in self.places.places() {
            let crate::spine::Place::Chart { node, .. } = place else {
                continue;
            };
            if let Some(at) = rest.iter().position(|name| {
                brightfield_protocol::chart_file::saved_dashboard_id(proto, name) == *node
            }) {
                open.push(rest.remove(at));
            }
        }
        let count = open.len();
        open.extend(rest);
        (open, count)
    }

    /// **Open the list of dashboards over the saved chart on the canvas.**
    pub(super) fn open_add_to_dashboard(&mut self) {
        let Some(chart) = self.chart_to_place() else {
            return;
        };
        let (choices, open) = self.dashboard_choices();
        self.overlay = Some(super::Overlay::AddToDashboard(AddToDashboardSheet {
            chart,
            choices,
            open,
            selected: 0,
            refused: None,
            scroll_to_selected: false,
        }));
    }

    /// Add to dashboard, if the registry's `add-chart-to-dashboard`
    /// keystroke is down this frame. Gated as the other window keys are; a
    /// key that cannot act says why.
    pub(super) fn add_to_dashboard_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self
            .add_to_dashboard_binding
            .is_some_and(|t| super::consume_token(ctx, t))
            && !self.refuse_key(ctx, ADD_TO_DASHBOARD)
        {
            self.answered(ADD_TO_DASHBOARD);
            self.open_add_to_dashboard();
            ctx.request_repaint();
        }
    }

    /// **Add the saved chart on the canvas to the dashboard `to`**, or to a
    /// new dashboard when `to` is `None`, and answer the dashboard's name.
    /// The Protocol is laid out again from its folder, and the chart stays
    /// held on the canvas.
    ///
    /// # Errors
    ///
    /// Why the chart could not be added, the sentence of a canvas that holds
    /// no saved chart, or [`super::FOLDER_GONE_TITLE`] when the Protocol's
    /// folder has gone
    /// (`a_protocol_whose_folder_has_gone_is_not_made_again`).
    pub fn add_chart_to_dashboard(
        &mut self,
        ctx: &egui::Context,
        to: Option<&str>,
    ) -> Result<String, String> {
        let refuse = || {
            "Add to dashboard needs a saved chart. Save this chart, or open a saved one."
                .to_string()
        };
        let chart = self.chart_to_place().ok_or_else(refuse)?;
        // A folder moved or deleted while open is not made again by a write
        // into it, a new `dashboards/` least of all.
        if self.refuse_if_the_folder_is_gone(ctx) {
            return Err(super::FOLDER_GONE_TITLE.to_string());
        }
        let model = &self.protocol.doc.model;
        let dir = model.source().map(|s| s.dir.clone()).ok_or_else(refuse)?;
        let tables = model.tables();
        let labels: Vec<&str> = tables.iter().map(|(_, label, _)| label.as_str()).collect();
        let added = match to {
            Some(dashboard) => crate::dashboard_place::add_to_dashboard(
                &dir,
                &labels,
                dashboard,
                &chart,
                self.history.as_ref(),
            )?,
            None => {
                crate::dashboard_place::new_dashboard(&dir, &labels, &chart, self.history.as_ref())?
            }
        };
        let name = added
            .file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        self.reread_after_dashboard_write();
        if let Some(why) = added.history_warning {
            self.toasts.push(Toast::new(
                Severity::Warning,
                format!("Added {chart} to {name}, but could not record a version: {why}"),
            ));
        }
        ctx.request_repaint();
        Ok(name)
    }

    /// After a dashboard file was written: the Protocol is laid out again from
    /// its folder, so the graph and the spine show the dashboard arranging the
    /// chart, and the held chart and the canvas stay as they were, as do the
    /// rails.
    fn reread_after_dashboard_write(&mut self) {
        let collapsed = self.collapsed.clone();
        let inspector_open = self.inspector_open.clone();
        let held = self.protocol.doc.model.held_chart().cloned();
        let holds = self.canvas_holds.clone();
        self.adopt_saved_protocol();
        self.collapsed = collapsed;
        self.inspector_open = inspector_open;
        self.protocol.doc.model.set_held_chart(held);
        if matches!(holds, CanvasHolds::Dashboard { .. }) {
            self.canvas_holds = holds;
            self.settled_canvas = self.canvas_holds.clone();
        }
    }

    /// The rows the Add to dashboard list offers, while it is open, New
    /// dashboard last, an open dashboard's row marked so: a test hook.
    #[must_use]
    pub fn add_to_dashboard_choices(&self) -> Option<Vec<String>> {
        match &self.overlay {
            Some(super::Overlay::AddToDashboard(sheet)) => Some(rows_of(sheet)),
            _ => None,
        }
    }

    /// **Draw the list** and carry out the row taken: Enter or Add adds the
    /// chart to the row chosen, keeping the list open with the reason when it
    /// is refused, the arrows move the choice, and Esc or the backdrop
    /// cancels. Answers whether it closes.
    pub(super) fn add_to_dashboard_ui(
        &mut self,
        ctx: &egui::Context,
        sheet: &mut AddToDashboardSheet,
    ) -> bool {
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let (down, up) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            )
        });
        let last = sheet.choices.len();
        if down {
            sheet.selected = (sheet.selected + 1).min(last);
        }
        if up {
            sheet.selected = sheet.selected.saturating_sub(1);
        }
        sheet.scroll_to_selected |= down || up;
        let chrome = ModalChrome::new()
            .title("Add to dashboard")
            .enter_hint("add")
            .esc_hint("cancel");
        let shown = ModalLayer::show(ctx, "bf-overlay-add-to-dashboard", &chrome, |ui| {
            add_to_dashboard_body(ui, sheet)
        });
        if enter || shown.inner {
            let to = sheet.choices.get(sheet.selected).cloned();
            return match self.add_chart_to_dashboard(ctx, to.as_deref()) {
                Ok(name) => {
                    self.toasts.push(Toast::new(
                        Severity::Success,
                        format!("Added {} to {name}", sheet.chart),
                    ));
                    true
                }
                Err(why) => {
                    sheet.refused = Some(why);
                    ctx.request_repaint();
                    false
                }
            };
        }
        shown.dismissed
    }
}

/// Each row's words: a dashboard's name, marked when the window has it open,
/// then New dashboard.
fn rows_of(sheet: &AddToDashboardSheet) -> Vec<String> {
    sheet
        .choices
        .iter()
        .enumerate()
        .map(|(at, name)| {
            if at < sheet.open {
                format!("{name}{OPEN_MARK}")
            } else {
                name.clone()
            }
        })
        .chain(std::iter::once(NEW_DASHBOARD.to_string()))
        .collect()
}

/// The list's body: what it does, each dashboard and New dashboard, why the
/// last row taken was refused, and Add. A click on a row chooses it; answers
/// whether Add was clicked.
fn add_to_dashboard_body(ui: &mut egui::Ui, sheet: &mut AddToDashboardSheet) -> bool {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let said = if sheet.choices.is_empty() {
        format!(
            "No dashboard in {DASHBOARDS_DIR}/ yet. Start one with {} on its first row.",
            sheet.chart
        )
    } else {
        format!(
            "Put {} on a row of its own at the foot of a dashboard.",
            sheet.chart
        )
    };
    ui.label(egui::RichText::new(said).color(chrome::colour(sem.text.secondary)));
    ui.add_space(gap);
    let rows = rows_of(sheet);
    // The rows scroll within a share of the window, so a Protocol of many
    // dashboards keeps the refusal and Add on screen.
    let list_max_height = (ui.ctx().content_rect().height() * 0.4).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt("add-to-dashboard-rows")
        .max_height(list_max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (at, label) in rows.iter().enumerate() {
                let row = chrome::selectable_row(ui, sheet.selected == at, label);
                if row.clicked() {
                    sheet.selected = at;
                }
                if sheet.scroll_to_selected && sheet.selected == at {
                    row.scroll_to_me(None);
                }
            }
        });
    sheet.scroll_to_selected = false;
    if let Some(why) = &sheet.refused {
        ui.add_space(gap);
        ui.label(egui::RichText::new(why).color(chrome::colour(sem.text.secondary)));
    }
    ui.add_space(gap);
    ui.button("Add").clicked()
}

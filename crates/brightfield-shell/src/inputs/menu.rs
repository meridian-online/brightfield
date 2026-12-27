//! Drawing one `input: menu` widget (`menu`, `radio`, or `checkbox`
//! presentation) onto the chart page.

use brightfield_model::inputs::menu::PageMenuModel;
use brightfield_model::inputs::InputAction;
use brightfield_model::menu::MenuStyle;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;

/// Outcome of drawing one menu widget frame on the page.
pub(crate) struct MenuOutcome {
    /// Interactive rect of the menu control.
    pub rect: egui::Rect,
    /// Rendered dropdown option rects `(label, rect)` while the popup is open.
    pub option_rects: Vec<(String, egui::Rect)>,
    /// Any [`InputAction`] triggered by clicking an option this frame.
    pub action: Option<InputAction>,
}

/// Draw `model` inside `rect` clipped to `clip`, returning the drawn geometry
/// and any [`InputAction`] triggered this frame.
pub(crate) fn draw_menu(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    clip: egui::Rect,
    model: &mut PageMenuModel,
    mode: Mode,
) -> MenuOutcome {
    let mut action = None;
    let mut drawn = rect;
    let mut option_rects = Vec::new();
    let sem = semantic(mode.is_dark());
    let text_colour = chrome::colour(sem.text.primary);
    let muted_colour = chrome::colour(sem.text.muted);

    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(clip));
        ui.spacing_mut().item_spacing.x = spacing::SPACE_2;

        match model.style {
            MenuStyle::Checkbox if !model.derived && model.options.len() == 2 => {
                ui.horizontal_centered(|ui| {
                    let mut checked = !model.cleared && model.selected == 0;
                    let label = model.label.as_deref().unwrap_or("");
                    let resp =
                        ui.checkbox(&mut checked, egui::RichText::new(label).color(text_colour));
                    drawn = resp.rect;
                    if resp.changed() {
                        let next_idx = usize::from(!checked);
                        action = model.choose(next_idx);
                    }
                });
            }
            MenuStyle::Radio if !model.derived && !model.options.is_empty() => {
                let vis_clip = rect.intersect(clip);
                ui.vertical(|ui| {
                    if let Some(label) = model.label.as_deref() {
                        ui.label(egui::RichText::new(label).small().color(text_colour));
                    }
                    let mut chosen = None;
                    for (i, opt) in model.options.iter().enumerate() {
                        let resp = ui.radio(
                            !model.cleared && model.selected == i,
                            egui::RichText::new(&opt.label).color(text_colour),
                        );
                        let opt_vis = resp.rect.intersect(vis_clip);
                        if opt_vis.width() > 0.0 && opt_vis.height() > 0.0 {
                            option_rects.push((opt.label.clone(), opt_vis));
                        }
                        if resp.clicked() {
                            chosen = Some(i);
                        }
                    }
                    if let Some(idx) = chosen {
                        action = model.choose(idx);
                    }
                });
            }
            _ => {
                ui.horizontal_centered(|ui| {
                    if let Some(label) = model.label.as_deref() {
                        if !label.is_empty() {
                            ui.label(egui::RichText::new(label).color(text_colour));
                        }
                    }
                    let combo_width = ui.available_width().max(spacing::SPACE_8 * 2.0);
                    let selected_text = model.current_label().to_string();
                    let mut chosen = None;
                    let combo_resp = egui::ComboBox::from_id_salt(("page-menu", &model.path))
                        .width(combo_width)
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            for (i, opt) in model.options.iter().enumerate() {
                                let opt_resp = ui.selectable_label(
                                    !model.cleared && model.selected == i,
                                    &opt.label,
                                );
                                option_rects.push((opt.label.clone(), opt_resp.rect));
                                if opt_resp.clicked() {
                                    chosen = Some(i);
                                }
                            }
                            if model.truncated {
                                ui.separator();
                                ui.label(
                                    egui::RichText::new("Showing first 1,000 options")
                                        .small()
                                        .color(muted_colour),
                                );
                            }
                        });
                    drawn = combo_resp.response.rect;
                    if let Some(idx) = chosen {
                        action = model.choose(idx);
                    }
                });
            }
        }
    });

    MenuOutcome {
        rect: drawn,
        option_rects,
        action,
    }
}

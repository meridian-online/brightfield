//! Drawing one `input: slider` widget onto the chart page.

use brightfield_model::inputs::slider::PageSliderModel;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;

/// Outcome of drawing one slider frame on the page.
pub(crate) struct SliderOutcome {
    /// The interactive slider track rect drawn this frame.
    pub rect: egui::Rect,
    /// `Some(new_value)` when the user moved the slider this frame.
    pub changed: Option<f64>,
    /// Whether the slider is actively being dragged this frame.
    pub dragging: bool,
}

/// Draw `model` inside `rect` clipped to `clip`, displaying `current_value`.
pub(crate) fn draw_slider(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    clip: egui::Rect,
    model: &PageSliderModel,
    current_value: f64,
    mode: Mode,
) -> SliderOutcome {
    let sem = semantic(mode.is_dark());
    let text_colour = chrome::colour(sem.text.primary);
    let mut drawn_rect = rect;
    let mut changed = None;
    let mut dragging = false;

    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(clip));
        ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
        ui.horizontal_centered(|ui| {
            let label = model.display_label();
            if !label.is_empty() {
                ui.label(egui::RichText::new(label).color(text_colour));
            }
            let (lo, hi) = (model.min.min(model.max), model.min.max(model.max));
            let mut value = current_value.clamp(lo, hi);
            let mut slider = egui::Slider::new(&mut value, lo..=hi);
            if let Some(step) = model.step {
                slider = slider.step_by(step);
            }
            let response = ui.add(slider);
            drawn_rect = response.rect;
            dragging = response.dragged();
            if response.changed() && (value - current_value).abs() > f64::EPSILON {
                changed = Some(value);
            }
        });
    });

    SliderOutcome {
        rect: drawn_rect,
        changed,
        dragging,
    }
}

//! Drawing one `input: search` widget onto the chart page.

use brightfield_model::inputs::search::PageSearchModel;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;

/// Outcome of drawing one search box frame on the page.
pub(crate) struct SearchOutcome {
    /// Interactive rect of the text edit control.
    pub rect: egui::Rect,
    /// `true` when the text changed this frame and a coalesced update is owed.
    pub changed: bool,
}

/// Draw `model` inside `rect` clipped to `clip`.
pub(crate) fn draw_search(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    clip: egui::Rect,
    model: &mut PageSearchModel,
    mode: Mode,
) -> SearchOutcome {
    let sem = semantic(mode.is_dark());
    let text_colour = chrome::colour(sem.text.primary);
    let mut drawn_rect = rect;
    let mut changed = false;

    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(clip));
        ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
        ui.horizontal_centered(|ui| {
            if let Some(label) = model.label.as_deref() {
                if !label.is_empty() {
                    ui.label(egui::RichText::new(label).color(text_colour));
                }
            }
            let has_text = !model.query.is_empty();
            let clear_reserve = if has_text { spacing::SPACE_7 } else { 0.0 };
            let edit_width = (ui.available_width() - clear_reserve).max(spacing::SPACE_8 * 2.0);
            let mut text = model.query.clone();
            let resp = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt(("page-search", &model.path))
                    .desired_width(edit_width)
                    .hint_text("Search..."),
            );
            drawn_rect = resp.rect;
            if resp.changed() {
                model.note_text(text);
                changed = true;
            }
            if has_text && ui.small_button("×").clicked() {
                model.note_text(String::new());
                changed = true;
            }
        });
    });

    SearchOutcome {
        rect: drawn_rect,
        changed,
    }
}

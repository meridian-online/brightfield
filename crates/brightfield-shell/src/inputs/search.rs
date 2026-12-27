//! Drawing one `input: search` widget onto the chart page.

use brightfield_model::inputs::search::PageSearchModel;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;

/// Outcome of drawing one search box frame on the page.
pub(crate) struct SearchOutcome {
    /// Interactive rect of the text edit control.
    pub rect: egui::Rect,
    /// Interactive rect of the `×` clear button when visible.
    pub clear_rect: Option<egui::Rect>,
    /// Screen rect of the open autocomplete popup, if drawn this frame.
    pub popup_rect: Option<egui::Rect>,
    /// Screen rects of rendered autocomplete suggestion items `(label, rect)`.
    pub suggestion_rects: Vec<(String, egui::Rect)>,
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
    let mut clear_rect = None;
    let mut popup_rect = None;
    let mut suggestion_rects = Vec::new();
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
            let clear_resp = has_text.then(|| ui.small_button("×"));
            clear_rect = clear_resp.as_ref().map(|r| r.rect);
            let clear_clicked = clear_resp.is_some_and(|r| r.clicked());
            if clear_clicked {
                model.note_text(String::new());
                changed = true;
            }

            // Show bounded autocomplete suggestions below the text box when
            // `from:` + `column:` populated suggestions. Drive popup visibility
            // via egui's popup memory rather than `resp.has_focus()` alone so
            // pressing on a suggestion item (which drops TextEdit focus before
            // release) keeps the popup alive long enough to register the click
            // (`page_search_clicking_suggestion_populates_query_and_updates_selection`).
            let matches: Vec<String> = if !model.suggestions.is_empty() {
                model
                    .matching_suggestions(8)
                    .into_iter()
                    .map(str::to_string)
                    .collect()
            } else {
                Vec::new()
            };
            let popup_id = ui.make_persistent_id(("page-search-suggestions", &model.path));
            let pointer_pos = ui.ctx().pointer_latest_pos();
            let pointer_in_popup = ui
                .ctx()
                .read_response(popup_id)
                .is_some_and(|r| pointer_pos.is_some_and(|pos| r.rect.contains(pos)));
            let pointer_in_edit = pointer_pos.is_some_and(|pos| resp.rect.contains(pos));
            let clicked_outside =
                ui.ctx().input(|i| i.pointer.any_click()) && !pointer_in_edit && !pointer_in_popup;
            let set_open = if matches.is_empty() || clear_clicked {
                Some(egui::SetOpenCommand::Bool(false))
            } else if resp.gained_focus() || resp.changed() || resp.clicked() {
                Some(egui::SetOpenCommand::Bool(true))
            } else if (resp.lost_focus() && !pointer_in_popup) || clicked_outside {
                Some(egui::SetOpenCommand::Bool(false))
            } else {
                None
            };
            let mut picked: Option<String> = None;
            let shown = egui::Popup::new(
                popup_id,
                ui.ctx().clone(),
                egui::PopupAnchor::from(resp.rect),
                ui.layer_id(),
            )
            .open_memory(set_open)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .width(edit_width)
            .show(|ui| {
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for item in &matches {
                            let item_resp = ui.selectable_label(false, item);
                            suggestion_rects.push((item.clone(), item_resp.rect));
                            if item_resp.clicked() {
                                picked = Some(item.clone());
                            }
                        }
                    });
            });
            if let Some(inner) = shown {
                popup_rect = Some(inner.response.rect);
            }
            if let Some(choice) = picked {
                model.note_text(choice);
                changed = true;
                egui::Popup::close_id(ui.ctx(), popup_id);
            }
        });
    });

    SearchOutcome {
        rect: drawn_rect,
        clear_rect,
        popup_rect,
        suggestion_rects,
        changed,
    }
}

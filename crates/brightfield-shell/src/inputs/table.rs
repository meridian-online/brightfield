//! Drawing one `input: table` widget onto the chart page.
//!
//! Renders a scrollable header-and-rows grid inside the layout rect, sorts on
//! header click (Cmd/Ctrl-click resets), requests the next batch when scrolled
//! near the end of loaded rows, and gates row hover behind pointer stillness
//! so sweeping across rows publishes only when the pointer rests.

use brightfield_model::inputs::table::{PageTableModel, TableAlign};
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;

/// Fixed row height in logical pixels for a page table's header and body rows.
const TABLE_ROW_HEIGHT: f32 = 22.0;

/// Recorded per-frame geometry for one drawn page table (used by pointer tests).
#[derive(Debug, Clone, Default)]
pub struct TableDrawnRects {
    /// Outer rect of the table widget on screen.
    pub rect: Option<egui::Rect>,
    /// Column header rects (`(column_name, screen_rect)`).
    pub headers: Vec<(String, egui::Rect)>,
    /// Visible body row rects (`(row_index, screen_rect)`).
    pub rows: Vec<(usize, egui::Rect)>,
}

/// Outcome of drawing one table frame on the page.
pub(crate) struct TableOutcome {
    /// Recorded screen rects for hit testing and window tests.
    pub drawn: TableDrawnRects,
    /// Column header clicked this frame: `(column_name, reset_modifiers_held)`.
    pub sort_click: Option<(String, bool)>,
    /// `true` when scroll neared the end of loaded rows and more exist.
    pub wants_more: bool,
    /// Row index currently under the pointer inside the table body, if any.
    pub hovered_row: Option<usize>,
    /// Horizontal scroll offset read back from the body `ScrollArea`.
    pub scroll_x: f32,
}

/// Draw `model` inside `rect` clipped to `clip`.
pub(crate) fn draw_table(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    clip: egui::Rect,
    model: &PageTableModel,
    scroll_x: f32,
    mode: Mode,
) -> TableOutcome {
    let sem = semantic(mode.is_dark());
    let text_primary = chrome::colour(sem.text.primary);
    let text_muted = chrome::colour(sem.text.muted);
    let border_colour = chrome::colour(sem.borders.subtle);
    let header_bg = chrome::colour(sem.surfaces.sunken);
    let hover_bg = chrome::colour(sem.surfaces.frame_hover);

    let mut drawn = TableDrawnRects {
        rect: Some(rect.intersect(clip)),
        headers: Vec::new(),
        rows: Vec::new(),
    };
    let mut sort_click = None;
    let mut wants_more = false;
    let mut hovered_row = None;
    let mut next_scroll_x = scroll_x;
    let pointer_pos = ui.ctx().input(|i| i.pointer.hover_pos());
    let reset_mod = ui.ctx().input(|i| i.modifiers.command || i.modifiers.ctrl);

    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        let visible_clip = rect.intersect(clip);
        ui.set_clip_rect(visible_clip);
        ui.painter().rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, border_colour),
            egui::StrokeKind::Inside,
        );

        let total_cols_w: f32 = model.columns.iter().map(|c| c.width).sum::<f32>().max(1.0);
        let avail_w = rect.width().max(1.0);
        // Scale columns up slightly only when fewer columns leave empty space,
        // keeping declared widths when wider than the box (scrollable).
        let col_scale = if total_cols_w < avail_w && !model.columns.is_empty() {
            avail_w / total_cols_w
        } else {
            1.0
        };
        let widths: Vec<f32> = model.columns.iter().map(|c| c.width * col_scale).collect();
        let row_width: f32 = widths.iter().sum::<f32>().max(avail_w);

        let header_rect =
            egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), TABLE_ROW_HEIGHT));
        let header_clip = header_rect.intersect(visible_clip);
        ui.painter().rect_filled(header_rect, 0.0, header_bg);
        ui.painter().line_segment(
            [
                egui::pos2(header_rect.left(), header_rect.bottom()),
                egui::pos2(header_rect.right(), header_rect.bottom()),
            ],
            egui::Stroke::new(1.0, border_colour),
        );

        // Scrollable body below header. Read the body ScrollArea's horizontal
        // offset so the sticky header row stays horizontally locked to the body
        // columns on wide tables.
        let body_top = rect.top() + TABLE_ROW_HEIGHT;
        let body_height = (rect.bottom() - body_top).max(TABLE_ROW_HEIGHT);
        let body_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left(), body_top),
            egui::vec2(rect.width(), body_height),
        );
        let body_clip = body_rect.intersect(visible_clip);

        // Header row, shifted by the body's horizontal scroll offset and clipped
        // to the visible header strip.
        let mut hx = rect.left() - scroll_x;
        for (col, &w) in model.columns.iter().zip(&widths) {
            let cell_rect = egui::Rect::from_min_size(
                egui::pos2(hx, rect.top()),
                egui::vec2(w, TABLE_ROW_HEIGHT),
            );
            hx += w;
            let cell_vis = cell_rect.intersect(header_clip);
            if cell_vis.width() < 2.0 || cell_vis.height() < 2.0 {
                continue;
            }
            let id = ui.make_persistent_id(("page-table-hdr", &model.path, &col.name));
            let resp = ui.interact(cell_vis, id, egui::Sense::click());
            drawn.headers.push((col.name.clone(), cell_vis));

            let sort_glyph = match &model.sort {
                Some(s) if s.column == col.name && !s.descending => " ▲",
                Some(s) if s.column == col.name && s.descending => " ▼",
                _ => "",
            };
            let title = format!("{}{sort_glyph}", col.header);
            paint_aligned_text(
                ui,
                cell_rect,
                cell_vis,
                &title,
                col.align,
                text_primary,
                true,
            );
            if resp.clicked() {
                sort_click = Some((col.name.clone(), reset_mod));
            }
        }

        ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
            ui.set_clip_rect(body_clip);
            let output = egui::ScrollArea::both()
                .id_salt(("page-table-scroll", &model.path))
                .max_height(body_height)
                .auto_shrink([false, false])
                .show_rows(ui, TABLE_ROW_HEIGHT, model.rows.len(), |ui, row_range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for row_idx in row_range {
                        let Some(row) = model.rows.get(row_idx) else {
                            continue;
                        };
                        let (row_rect, row_resp) = ui.allocate_exact_size(
                            egui::vec2(row_width, TABLE_ROW_HEIGHT),
                            egui::Sense::hover(),
                        );
                        let row_vis = row_rect.intersect(body_clip);
                        if row_vis.width() < 2.0 || row_vis.height() < 2.0 {
                            continue;
                        }
                        drawn.rows.push((row_idx, row_vis));
                        let occluded = pointer_pos.is_some_and(|p| {
                            ui.ctx()
                                .layer_id_at(p)
                                .is_some_and(|l| l.order > ui.layer_id().order)
                        });
                        let is_hovered = !occluded
                            && (row_resp.hovered()
                                || pointer_pos.is_some_and(|p| row_vis.contains(p)))
                            && pointer_pos.is_some_and(|p| row_vis.contains(p));
                        if is_hovered {
                            hovered_row = Some(row_idx);
                        }
                        if is_hovered || model.published_row == Some(row_idx) {
                            ui.painter().rect_filled(row_vis, 0.0, hover_bg);
                        }

                        let mut cx = row_rect.left();
                        for ((col, &w), cell_text) in
                            model.columns.iter().zip(&widths).zip(&row.cells)
                        {
                            let cell_rect = egui::Rect::from_min_size(
                                egui::pos2(cx, row_rect.top()),
                                egui::vec2(w, TABLE_ROW_HEIGHT),
                            );
                            cx += w;
                            let cell_vis = cell_rect.intersect(body_clip);
                            if cell_vis.width() < 2.0 || cell_vis.height() < 2.0 {
                                continue;
                            }
                            let colour = if cell_text.is_empty() {
                                text_muted
                            } else {
                                text_primary
                            };
                            paint_aligned_text(
                                ui, cell_rect, cell_vis, cell_text, col.align, colour, false,
                            );
                        }
                    }
                });

            next_scroll_x = output.state.offset.x;
            // Trigger next batch when scrolled within two rows of the loaded end.
            let content_h = output.content_size.y;
            let bottom_seen = output.state.offset.y + body_height;
            if model.has_more()
                && content_h > 0.0
                && bottom_seen >= content_h - TABLE_ROW_HEIGHT * 2.0
            {
                wants_more = true;
            }
        });
    });

    TableOutcome {
        drawn,
        sort_click,
        wants_more,
        hovered_row,
        scroll_x: next_scroll_x,
    }
}

fn paint_aligned_text(
    ui: &egui::Ui,
    cell_rect: egui::Rect,
    clip: egui::Rect,
    text: &str,
    align: TableAlign,
    colour: egui::Color32,
    strong: bool,
) {
    let pad = spacing::SPACE_2;
    let font = if strong {
        egui::FontId::proportional(11.5)
    } else {
        egui::FontId::proportional(11.0)
    };
    let (pos, anchor) = match align {
        TableAlign::Right => (
            egui::pos2(cell_rect.right() - pad, cell_rect.center().y),
            egui::Align2::RIGHT_CENTER,
        ),
        TableAlign::Center => (cell_rect.center(), egui::Align2::CENTER_CENTER),
        TableAlign::Left | TableAlign::Justify => (
            egui::pos2(cell_rect.left() + pad, cell_rect.center().y),
            egui::Align2::LEFT_CENTER,
        ),
    };
    ui.painter()
        .with_clip_rect(clip)
        .text(pos, anchor, text, font, colour);
}

//! **A section of the right rail**: a header in sentence case that folds its
//! body open and closed over [`DURATION_MORPH_S`].
//!
//! The design system's own section header draws its title in capitals and shows
//! or hides its body in one frame. This one keeps its place, height, chevron
//! and accessible name.

use egui::{Color32, Rect, Sense, Vec2};
use meridian_design::control::{CHROME_MD, ICON_SM};
use meridian_design::{semantic, spacing, typography};
use meridian_egui::motion::DURATION_MORPH_S;
use meridian_egui::theme::to_color32;
use meridian_egui::widgets::{cap_centred_galley_top, focus_ring};
use meridian_egui::{animate_eased, motion_settings};

/// What [`rail_section`] hands back.
pub(crate) struct RailSection {
    /// The header's own response; its `rect` is the header row.
    pub response: egui::Response,
    /// The header was clicked, or activated from the keyboard. The caller flips
    /// `open`.
    pub toggled: bool,
}

/// Draw the section `title` across the width `ui` has left: its header, and
/// `body` while it is open or folding shut.
pub(crate) fn rail_section(
    ui: &mut egui::Ui,
    title: &str,
    open: bool,
    body: impl FnOnce(&mut egui::Ui),
) -> RailSection {
    let spacing = ui.spacing().item_spacing;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, CHROME_MD), Sense::click());
        let enabled = ui.is_enabled();
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_expanded(open);
        });
        // Named after the title, so a section that comes or goes above this one
        // does not restart its fold.
        let id = ui.id().with(("rail-section", title));
        let (fold, _) = animate_eased(
            ui.ctx(),
            id.with("fold"),
            if open { 1.0 } else { 0.0 },
            DURATION_MORPH_S,
            motion_settings(ui.ctx()).reduced_motion,
        );
        if ui.is_rect_visible(rect) {
            paint_header(ui, rect, &response, title, fold);
        }
        if open || fold > 0.0 {
            draw_body(ui, id, width, spacing, fold, body);
        }
        RailSection {
            toggled: response.clicked(),
            response,
        }
    })
    .inner
}

/// The body, shown to `fold` of its height.
fn draw_body(
    ui: &mut egui::Ui,
    id: egui::Id,
    width: f32,
    item_spacing: Vec2,
    fold: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    let top = ui.cursor().min;
    let inset = egui::vec2(spacing::SPACE_4, spacing::SPACE_2);
    let inner = Rect::from_min_size(
        top + inset,
        egui::vec2(
            (width - 2.0 * spacing::SPACE_4).max(0.0),
            (ui.max_rect().bottom() - top.y - inset.y).max(0.0),
        ),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("body"))
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let known = ui.ctx().data(|d| d.get_temp::<f32>(id.with("height")));
    if fold < 1.0 {
        let shown = known.unwrap_or(0.0) * fold;
        child.shrink_clip_rect(Rect::from_min_size(top, egui::vec2(width, shown)));
    }
    child.spacing_mut().item_spacing = item_spacing;
    child.set_width(inner.width());
    body(&mut child);
    let height = child.min_rect().height() + inset.y + spacing::SPACE_5;
    ui.ctx()
        .data_mut(|d| d.insert_temp(id.with("height"), height));
    let shown = if fold < 1.0 { height * fold } else { height };
    ui.allocate_rect(
        Rect::from_min_size(top, egui::vec2(width, shown)),
        Sense::hover(),
    );
}

fn paint_header(ui: &egui::Ui, rect: Rect, response: &egui::Response, title: &str, fold: f32) {
    let sem = semantic(ui.visuals().dark_mode);
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(
            rect,
            meridian_design::radius::CHIP,
            to_color32(sem.containers.accordion_hover_background),
        );
    }
    let centre = egui::pos2(
        rect.left() + spacing::SPACE_2 + ICON_SM / 2.0,
        rect.center().y,
    );
    paint_chevron(painter, centre, fold, to_color32(sem.text.muted));
    let galley = painter.layout_no_wrap(
        title.to_owned(),
        egui::FontId::proportional(typography::UI_SIZE),
        to_color32(sem.text.secondary),
    );
    let top = cap_centred_galley_top(painter, &galley, rect.center().y);
    painter.galley(
        egui::pos2(centre.x + ICON_SM / 2.0 + spacing::SPACE_2, top),
        galley,
        Color32::PLACEHOLDER,
    );
    if response.has_focus() {
        focus_ring(ui, rect, meridian_design::radius::NONE);
    }
}

/// A chevron that points right when shut and turns to point down as it opens.
fn paint_chevron(painter: &egui::Painter, centre: egui::Pos2, fold: f32, ink: Color32) {
    let reach = ICON_SM * 0.2;
    let turn = egui::emath::Rot2::from_angle(fold * std::f32::consts::FRAC_PI_2);
    let points = [
        egui::vec2(-reach / 2.0, -reach * 1.2),
        egui::vec2(reach * 0.7, 0.0),
        egui::vec2(-reach / 2.0, reach * 1.2),
    ]
    .map(|p| centre + turn * p);
    painter.add(egui::Shape::line(
        points.to_vec(),
        egui::Stroke::new(1.5, ink),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draw one frame at `time` and return the section's drawn height and
    /// whether its body ran.
    fn frame(ctx: &egui::Context, time: f64, open: bool) -> (f32, bool) {
        let mut out = (0.0, false);
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            let top = ui.cursor().min.y;
            let mut ran = false;
            rail_section(ui, "Step", open, |ui| {
                ran = true;
                ui.allocate_space(egui::vec2(10.0, 200.0));
            });
            out = (ui.cursor().min.y - top, ran);
        });
        out
    }

    #[test]
    fn a_body_folds_shut_over_the_morph_and_then_is_not_drawn() {
        let ctx = egui::Context::default();
        let (full, ran) = frame(&ctx, 0.0, true);
        assert!(ran && full > 200.0, "{full}");
        frame(&ctx, 1.0, false);
        let (part, ran) = frame(&ctx, 1.0 + f64::from(DURATION_MORPH_S) / 3.0, false);
        assert!(ran && part > CHROME_MD && part < full, "{part} of {full}");
        let (shut, ran) = frame(&ctx, 2.0, false);
        assert!(!ran && shut < 60.0, "{shut}");
    }
}

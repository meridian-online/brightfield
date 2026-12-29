//! **The auto-chart mini-map card**: a collapsible live preview of the active
//! table's auto-generated hero chart standing in its own rounded raised sheet
//! above the right rail's `Columns | Details` sheet whenever the canvas shows
//! Grid alone.
//!
//! When expanded, the card draws a 34-point header (`▾ latitude × longitude`
//! with a link-blue `Open map` or `Open chart` action) over a 180-point live
//! preview composed from `HERO_PLOT` with axes, titles, legends, and
//! dense-region overlays stripped while keeping bundled geographic country
//! backdrops and active `Coordinator` selections visible. Clicking the chevron
//! collapses the card to its 34-point header bar; clicking the preview or
//! `Open map` / `Open chart` opens Split view (`⌘\`) with the full hero chart
//! beside the Grid, auto-hiding the card until the window returns to Grid
//! alone.

use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::chrome;
use meridian_design::colour::Rgba;
use meridian_design::{control, radius, semantic, spacing, typography};
use meridian_egui::icons;

use crate::app::ChartDoc;
use crate::design::Mode;
use crate::text_ink;

/// Height of the mini-map card's header row (and total height when collapsed),
/// in logical points.
pub const HEADER_HEIGHT: f32 = 34.0;

/// Height of the live auto-chart preview canvas when expanded, in logical
/// points.
pub const PREVIEW_HEIGHT: f32 = 180.0;

/// Bottom padding beneath the preview canvas inside its sheet, in logical
/// points.
pub const PREVIEW_PAD_BOTTOM: f32 = spacing::SPACE_3;

/// Minimum vertical height reserved for the Column Explorer beneath an expanded
/// mini-map card in short windows (`short_body_budgets_card_height_for_explorer`).
pub const MIN_EXPLORER_HEIGHT: f32 = 120.0;

/// Minimum preview canvas height before an expanded card falls back to the
/// header bar in short windows (`short_body_budgets_card_height_for_explorer`).
pub const MIN_PREVIEW_HEIGHT: f32 = 48.0;

/// Label of the right-aligned header control that opens the map preview on the
/// canvas.
pub const OPEN_MAP_LABEL: &str = "Open map";

/// Label of the right-aligned header control that opens a non-map chart preview
/// on the canvas.
pub const OPEN_CHART_LABEL: &str = "Open chart";

/// Legacy alias retained for callers naming the expand control.
pub const EXPAND_LABEL: &str = OPEN_MAP_LABEL;

/// Horizontal inset matching the Column Explorer below the card.
const INSET_X: f32 = spacing::PANEL_PADDING;

/// Gap between the chevron/title hit area and the right-aligned open control.
const HEADER_GAP: f32 = spacing::SPACE_3;

/// Session-scoped state for the pinned auto-chart mini-map card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MiniMapCardState {
    /// Whether the preview canvas is folded down to the 1-line header bar.
    pub collapsed: bool,
}

/// Action returned when the reader interacts with the mini-map card this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniMapCardAction {
    /// Collapse or expand the preview canvas.
    ToggleCollapsed,
    /// Expand the hero chart onto the canvas (Split view, or Chart view when
    /// Split is unavailable).
    Expand,
}

/// Inputs required to paint one frame of the mini-map card.
pub struct MiniMapCardInput<'a> {
    /// Header title (for example `Map` or `mag × depth`).
    pub title: &'a str,
    /// Right-aligned open action label (`Open map` or `Open chart`).
    pub open_label: &'a str,
    /// Live rasterised texture of the stripped `HERO_PLOT`, if a GPU device
    /// backs the window.
    pub texture: Option<egui::TextureId>,
    /// Whether clicking the open action or preview opens Split view (`⌘\`);
    /// when `false`, clicking opens Chart view (`⌥⌘C`).
    pub expand_opens_split: bool,
    /// Active colour mode.
    pub mode: Mode,
}

/// Everything one frame of the mini-map card drew, in window coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct MiniMapCardDrawn {
    /// Whole card rect, pinned at the top of the `Columns` tab.
    pub rect: egui::Rect,
    /// Header row rect.
    pub header_rect: egui::Rect,
    /// Hit rect of the chevron + title collapse toggle.
    pub toggle_rect: Option<egui::Rect>,
    /// Hit rect of the `Expand ↗` control.
    pub expand_rect: Option<egui::Rect>,
    /// Hit rect of the live preview canvas (`None` when collapsed).
    pub preview_rect: Option<egui::Rect>,
    /// Title text rendered in the header row.
    pub title: String,
    /// Whether the card drew in its collapsed 1-line state.
    pub collapsed: bool,
    /// Click-sensing controls drawn by the card, forwarded to `named_controls`
    /// (`mini_map_renders_pinned_at_top_of_columns_and_collapses_to_one_line`).
    pub controls: Vec<chrome::NamedControl>,
}

/// Total logical height of the mini-map card for `collapsed`.
#[must_use]
pub const fn card_height(collapsed: bool) -> f32 {
    if collapsed {
        HEADER_HEIGHT
    } else {
        HEADER_HEIGHT + PREVIEW_HEIGHT + PREVIEW_PAD_BOTTOM
    }
}

/// Logical size of the preview canvas inside a rail body of width `rail_width`.
#[must_use]
pub fn preview_size(rail_width: f32) -> egui::Vec2 {
    egui::vec2((rail_width - 2.0 * INSET_X).max(1.0), PREVIEW_HEIGHT)
}

/// Budgeted card height inside a rail body of height `body_height`, keeping
/// room for the Column Explorer below (`short_body_budgets_card_height_for_explorer`).
///
/// When the height left after reserving [`MIN_EXPLORER_HEIGHT`] is smaller than
/// [`MIN_PREVIEW_HEIGHT`] under the header, an expanded card falls back to the
/// header bar so sibling explorer controls stay reachable without stretching a
/// squashed preview texture.
#[must_use]
pub fn budgeted_card_height(collapsed: bool, body_height: f32) -> f32 {
    let body_h = body_height.max(0.0);
    if collapsed {
        return HEADER_HEIGHT.min(body_h);
    }
    let full = card_height(false);
    let max_for_card = (body_h - MIN_EXPLORER_HEIGHT).max(0.0);
    if max_for_card >= full {
        full
    } else if max_for_card >= HEADER_HEIGHT + MIN_PREVIEW_HEIGHT + PREVIEW_PAD_BOTTOM {
        max_for_card
    } else {
        HEADER_HEIGHT.min(body_h)
    }
}

/// Logical preview canvas size for a card allocated `card_width` × `card_height`,
/// or `None` when the card has no room for a preview
/// (`short_body_budgets_card_height_for_explorer`).
#[must_use]
pub fn preview_size_for_card(card_width: f32, card_height: f32) -> Option<egui::Vec2> {
    let w = (card_width - 2.0 * INSET_X).max(0.0);
    let h = PREVIEW_HEIGHT.min((card_height - HEADER_HEIGHT - PREVIEW_PAD_BOTTOM).max(0.0));
    (w >= 1.0 && h >= 1.0).then_some(egui::vec2(w, h))
}

/// Drop internal synthetic column names (such as `__bf_count` or
/// `__source_row`) so header titles name user-facing columns
/// (`visible_col_filters_synthetic_names`).
fn visible_col(col: Option<&str>) -> Option<&str> {
    col.filter(|name| !name.starts_with("__"))
}

/// Whether `doc`'s auto-generated hero plot is a geographic map.
#[must_use]
pub fn hero_is_map(doc: &ChartDoc) -> bool {
    doc.composed
        .plots
        .first()
        .is_some_and(|plot| plot.marks.contains(&MarkKind::Geo))
}

/// Action label for opening `doc`'s hero preview onto the canvas (`Open map`
/// for a map, `Open chart` otherwise).
#[must_use]
pub fn hero_open_label(doc: &ChartDoc) -> &'static str {
    if hero_is_map(doc) {
        OPEN_MAP_LABEL
    } else {
        OPEN_CHART_LABEL
    }
}

/// Derive a concise, plain-language header title for `doc`'s auto-generated
/// hero plot without separator dots or internal jargon.
#[must_use]
pub fn hero_card_title(doc: &ChartDoc) -> String {
    let hero = doc.composed.plots.first();
    let is_map = hero_is_map(doc);

    if let Some(plot) = hero {
        let named = |column: &'_ Option<String>| {
            let label = plot.column_label(column.as_deref()?);
            visible_col(Some(label)).map(str::to_string)
        };
        let (x, y) = (named(&plot.x_column), named(&plot.y_column));
        match (x, y) {
            (Some(x), Some(y)) if is_map => return format!("{y} \u{d7} {x}"),
            (Some(x), Some(y)) => return format!("{x} \u{d7} {y}"),
            (Some(x), None) => return x,
            (None, Some(y)) => return y,
            (None, None) => {
                if let Some(fill) = named(&plot.fill_column) {
                    return fill;
                }
            }
        }
    }

    if let Some(first) = doc.tile_columns().first() {
        if let Some(paired) = first.paired.as_deref() {
            return format!("{paired} \u{d7} {}", first.column);
        }
        return first.column.clone();
    }

    if is_map {
        "Map".to_owned()
    } else {
        "Chart".to_owned()
    }
}

/// Resolved semantic colours for one frame of the mini-map card.
#[derive(Clone, Copy, Debug)]
struct Palette {
    #[cfg(test)]
    ground: Rgba,
    preview_surface: Rgba,
    primary: Rgba,
    secondary: Rgba,
    link: Rgba,
    hover_ground: Rgba,
}

impl Palette {
    fn of(mode: Mode) -> Self {
        let dark = mode.is_dark();
        let sem = semantic(dark);
        Self {
            #[cfg(test)]
            ground: sem.surfaces.raised,
            preview_surface: sem.surfaces.sunken,
            primary: sem.text.primary,
            secondary: sem.text.secondary,
            link: sem.text.link,
            hover_ground: sem.rows.hover_background,
        }
    }
}

fn paint(c: Rgba) -> egui::Color32 {
    chrome::colour(c)
}

fn title_font(ui: &egui::Ui) -> egui::FontId {
    let semibold = egui::FontFamily::Name("Inter-SemiBold".into());
    let family = if ui.fonts(|f| f.families().contains(&semibold)) {
        semibold
    } else {
        egui::FontFamily::Proportional
    };
    egui::FontId::new(typography::CARD_TITLE_SIZE, family)
}

fn action_font() -> egui::FontId {
    egui::FontId::proportional(typography::UI_SIZE)
}

/// Draw the collapsible auto-chart mini-map card into `area` (inside a raised
/// sheet already painted by the caller) and return its drawn geometry plus any
/// action triggered this frame.
pub fn draw_mini_map_card(
    ui: &mut egui::Ui,
    area: egui::Rect,
    input: &MiniMapCardInput<'_>,
    state: &MiniMapCardState,
) -> (MiniMapCardDrawn, Option<MiniMapCardAction>) {
    let palette = Palette::of(input.mode);
    let mut drawn = MiniMapCardDrawn {
        rect: area,
        header_rect: egui::Rect::NOTHING,
        toggle_rect: None,
        expand_rect: None,
        preview_rect: None,
        title: input.title.to_owned(),
        collapsed: state.collapsed,
        controls: Vec::new(),
    };
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return (drawn, None);
    }

    let clip = area.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip);

    let header_h = HEADER_HEIGHT.min(area.height());
    let header_rect = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), header_h));
    drawn.header_rect = header_rect;

    let inner = header_rect.shrink2(egui::vec2(INSET_X, 0.0));
    let mut action = None;
    let card_title_font = title_font(ui);

    if inner.width() > 0.0 && inner.height() > 0.0 {
        // Right-aligned `Open map` / `Open chart` action; title takes what remains.
        let expand_w = painter
            .layout_no_wrap(
                input.open_label.to_owned(),
                action_font(),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x
            + 2.0 * spacing::SPACE_2;
        let expand_w = expand_w.min(inner.width());
        let expand_rect = egui::Rect::from_min_max(
            egui::pos2(inner.right() - expand_w, inner.top() + spacing::SPACE_2),
            egui::pos2(inner.right(), inner.bottom() - spacing::SPACE_2),
        );
        let toggle_right = (expand_rect.left() - HEADER_GAP).max(inner.left());
        let toggle_rect = egui::Rect::from_min_max(
            egui::pos2(inner.left(), inner.top() + spacing::SPACE_2),
            egui::pos2(toggle_right, inner.bottom() - spacing::SPACE_2),
        );

        let toggle_hit = toggle_rect.intersect(clip);
        if toggle_hit.width() > 0.0 && toggle_hit.height() > 0.0 {
            let toggle_hint = if state.collapsed {
                "Expand preview"
            } else {
                "Collapse preview"
            };
            let response = ui
                .interact(
                    toggle_hit,
                    egui::Id::new("mini-map-card-toggle"),
                    egui::Sense::click(),
                )
                .on_hover_text(toggle_hint)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    true,
                    !state.collapsed,
                    input.title,
                )
            });
            if response.clicked() {
                action = Some(MiniMapCardAction::ToggleCollapsed);
            }
            if response.hovered() {
                painter.rect_filled(toggle_rect, radius::CONTROL, paint(palette.hover_ground));
            }
            let chevron_ink = if response.hovered() {
                palette.primary
            } else {
                palette.secondary
            };
            let chevron_icon = if state.collapsed {
                icons::CHEVRON_RIGHT
            } else {
                icons::CHEVRON_DOWN
            };
            let chevron_rect = egui::Rect::from_center_size(
                egui::pos2(
                    toggle_rect.left() + control::ICON_SM * 0.5,
                    toggle_rect.center().y,
                ),
                egui::vec2(control::ICON_SM, control::ICON_SM),
            );
            chevron_icon.paint(&painter, chevron_rect, paint(chevron_ink));
            let text_left = chevron_rect.right() + spacing::SPACE_2;
            let text_room = (toggle_rect.right() - text_left).max(0.0);
            let galley = text_ink::fit(
                &painter,
                input.title,
                card_title_font,
                text_room,
                paint(palette.primary),
            );
            painter.galley(
                egui::pos2(text_left, toggle_rect.center().y - galley.size().y * 0.5),
                galley,
                paint(palette.primary),
            );
            meridian_egui::widgets::focus_ring_for(ui, &response);
            drawn.toggle_rect = Some(toggle_hit);
            drawn
                .controls
                .push(chrome::NamedControl::labelled(toggle_hit, input.title));
        }

        let expand_hit = expand_rect.intersect(clip);
        if expand_hit.width() > 0.0 && expand_hit.height() > 0.0 {
            let expand_hint = if input.expand_opens_split {
                "Open in Split view (\u{2318}\\)"
            } else {
                "Open Chart view (\u{2325}\u{2318}C)"
            };
            let response = ui
                .interact(
                    expand_hit,
                    egui::Id::new("mini-map-card-expand"),
                    egui::Sense::click(),
                )
                .on_hover_text(expand_hint)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, input.open_label)
            });
            if response.clicked() {
                action = Some(MiniMapCardAction::Expand);
            }
            if response.hovered() {
                painter.rect_filled(expand_rect, radius::CONTROL, paint(palette.hover_ground));
            }
            let galley = text_ink::fit(
                &painter,
                input.open_label,
                action_font(),
                expand_rect.width(),
                paint(palette.link),
            );
            painter.galley(
                expand_rect.center() - galley.size() * 0.5,
                galley,
                paint(palette.link),
            );
            meridian_egui::widgets::focus_ring_for(ui, &response);
            drawn.expand_rect = Some(expand_hit);
            drawn
                .controls
                .push(chrome::NamedControl::labelled(expand_hit, input.open_label));
        }
    }

    if !state.collapsed {
        let avail_h = (area.bottom() - PREVIEW_PAD_BOTTOM - header_rect.bottom()).max(0.0);
        let preview_h = PREVIEW_HEIGHT.min(avail_h);
        let preview_w = (area.width() - 2.0 * INSET_X).max(0.0);
        if preview_w > 0.0 && preview_h > 0.0 {
            let preview_rect = egui::Rect::from_min_size(
                egui::pos2(area.left() + INSET_X, header_rect.bottom()),
                egui::vec2(preview_w, preview_h),
            );
            let preview_hit = preview_rect.intersect(clip);
            if preview_hit.width() > 0.0 && preview_hit.height() > 0.0 {
                let preview_hint = if input.expand_opens_split {
                    format!("{}: click to open in Split view (\u{2318}\\)", input.title)
                } else {
                    format!(
                        "{}: click to open Chart view (\u{2325}\u{2318}C)",
                        input.title
                    )
                };
                let response = ui
                    .interact(
                        preview_hit,
                        egui::Id::new("mini-map-card-preview"),
                        egui::Sense::click(),
                    )
                    .on_hover_text(preview_hint.clone())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &preview_hint)
                });
                if response.clicked() {
                    action = Some(MiniMapCardAction::Expand);
                }
                let preview_painter = ui.painter().with_clip_rect(preview_hit);
                preview_painter.rect_filled(
                    preview_rect,
                    radius::CONTROL,
                    paint(palette.preview_surface),
                );
                if let Some(texture) = input.texture {
                    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    preview_painter.image(texture, preview_rect, uv, egui::Color32::WHITE);
                }
                meridian_egui::widgets::focus_ring_for(ui, &response);
                drawn.preview_rect = Some(preview_hit);
                drawn
                    .controls
                    .push(chrome::NamedControl::hovered(preview_hit, preview_hint));
            }
        }
    }

    (drawn, action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_events(at: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn run_card(
        ctx: &egui::Context,
        width: f32,
        state: MiniMapCardState,
        events: Vec<egui::Event>,
    ) -> (MiniMapCardDrawn, Option<MiniMapCardAction>) {
        let height = card_height(state.collapsed);
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
        let mut out = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let input = MiniMapCardInput {
                    title: "latitude \u{d7} longitude",
                    open_label: OPEN_MAP_LABEL,
                    texture: None,
                    expand_opens_split: true,
                    mode: Mode::Light,
                };
                out = Some(draw_mini_map_card(ui, area, &input, &state));
            },
        );
        out.expect("card drew")
    }

    #[test]
    fn expanded_and_collapsed_card_geometry_and_clicks() {
        let ctx = egui::Context::default();
        let expanded = MiniMapCardState { collapsed: false };
        let (drawn, action) = run_card(&ctx, 348.0, expanded, Vec::new());
        assert_eq!(action, None);
        assert!(!drawn.collapsed);
        let preview = drawn.preview_rect.expect("expanded card draws preview");
        assert!((preview.height() - PREVIEW_HEIGHT).abs() < 0.5);
        assert_eq!(drawn.controls.len(), 3);

        // Clicking preview emits Expand.
        let (_, action) = run_card(&ctx, 348.0, expanded, click_events(preview.center()));
        assert_eq!(action, Some(MiniMapCardAction::Expand));

        // Clicking Expand button emits Expand.
        let expand_btn = drawn.expand_rect.expect("expand button");
        let (_, action) = run_card(&ctx, 348.0, expanded, click_events(expand_btn.center()));
        assert_eq!(action, Some(MiniMapCardAction::Expand));

        // Clicking toggle chevron emits ToggleCollapsed.
        let toggle_btn = drawn.toggle_rect.expect("toggle chevron");
        let (_, action) = run_card(&ctx, 348.0, expanded, click_events(toggle_btn.center()));
        assert_eq!(action, Some(MiniMapCardAction::ToggleCollapsed));

        // Collapsed card is a 26 pt bar with no preview and 2 controls.
        let collapsed = MiniMapCardState { collapsed: true };
        let (drawn, action) = run_card(&ctx, 348.0, collapsed, Vec::new());
        assert_eq!(action, None);
        assert!(drawn.collapsed);
        assert!(drawn.preview_rect.is_none());
        assert!((drawn.rect.height() - HEADER_HEIGHT).abs() < 0.5);
        assert_eq!(drawn.controls.len(), 2);
    }

    #[test]
    fn narrow_rail_width_keeps_toggle_and_expand_disjoint() {
        let ctx = egui::Context::default();
        let (drawn, _) = run_card(
            &ctx,
            crate::column_explorer::MIN_WIDTH,
            MiniMapCardState { collapsed: false },
            Vec::new(),
        );
        let toggle = drawn.toggle_rect.expect("toggle fits at 220 pt");
        let expand = drawn.expand_rect.expect("expand fits at 220 pt");
        assert!(
            toggle.right() <= expand.left() + 0.5,
            "toggle ({toggle:?}) overlaps expand ({expand:?}) at 220 pt"
        );
        assert!(drawn.preview_rect.is_some());
    }

    #[test]
    fn visible_col_filters_synthetic_names() {
        assert_eq!(visible_col(Some("__bf_count")), None);
        assert_eq!(visible_col(Some("__source_row")), None);
        assert_eq!(visible_col(Some("day")), Some("day"));
    }

    #[test]
    fn short_body_budgets_card_height_for_explorer() {
        let full = card_height(false);
        // Tall rail body gets the full expanded card height and 125 pt preview.
        assert_eq!(budgeted_card_height(false, 600.0), full);
        let full_preview = preview_size_for_card(348.0, full).expect("full preview fits");
        assert_eq!(full_preview.y, PREVIEW_HEIGHT);

        // Short rail body clamps the card so the Column Explorer keeps at least
        // MIN_EXPLORER_HEIGHT and preview_size_for_card matches the clamped rect.
        let medium_body = MIN_EXPLORER_HEIGHT + HEADER_HEIGHT + 70.0 + PREVIEW_PAD_BOTTOM;
        let medium_card = budgeted_card_height(false, medium_body);
        assert!((medium_body - medium_card - MIN_EXPLORER_HEIGHT).abs() < 0.01);
        let medium_preview =
            preview_size_for_card(348.0, medium_card).expect("clamped preview fits");
        assert!((medium_preview.y - 70.0).abs() < 0.01);

        // Very short rail body falls back to the 1-line header bar with no preview.
        let tiny_body = MIN_EXPLORER_HEIGHT + HEADER_HEIGHT + 12.0;
        let tiny_card = budgeted_card_height(false, tiny_body);
        assert_eq!(tiny_card, HEADER_HEIGHT);
        assert_eq!(preview_size_for_card(348.0, tiny_card), None);
    }

    #[test]
    fn card_text_clears_aa_contrast_in_light_and_dark() {
        use meridian_design::validate::contrast;
        for mode in [Mode::Light, Mode::Dark] {
            let p = Palette::of(mode);
            for (ground_name, ground) in [("ground", p.ground), ("hover", p.hover_ground)] {
                for (ink_name, ink) in [("primary", p.primary), ("secondary", p.secondary)] {
                    let ratio = contrast(ink, ground);
                    assert!(
                        ratio >= 4.5,
                        "{mode:?}: {ink_name} on {ground_name} is {ratio:.2}:1"
                    );
                }
            }
        }
    }
}

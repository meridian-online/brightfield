//! The grid pane: the canvas as one pane holding a table's grid, the grid of a node the window
//! does not hold, the header's title, notes and switches of layout and scale, the layout, sort
//! and scale the reader chose, the preview the grid shows, and a selection kept as its filter.

use brightfield_protocol::graph::AssetId;
use brightfield_workbench::{chrome, Request, Subject};
use meridian_design::{control, radius, semantic, spacing};
use meridian_egui::{Severity, Toast};

use crate::app::{ChartDoc, CHART};
use crate::column_profiles::ProfileKey;
use crate::data_grid::DATA;
use crate::design::Mode;
use crate::protocol::{ui_font, NodeView, PreviewedColumn};

use super::canvas_panes::{
    clear_live_chart_surface, draw_chart_body, pane_body_drawn, pane_header_of, CanvasHeader,
    PaneContext,
};
use super::columns_pane::{
    draw_preview_side_list_in_rows_pane, draw_side_list_divider, draw_side_list_in_rows_pane,
    split_rows_and_side_list, wide_hero_placements_for, SideListConfig,
};
use super::{
    consume_token, CanvasHolds, CanvasPane, CanvasPanes, ChartView, MeridianApp, ModelDoc, Overlay,
    KEEP_SELECTION_AS_FILTER, SHOW_STORED_VALUES, SIDE_LIST_FROM,
};

pub(super) fn read_grid_view(
    layout: &brightfield_workbench::persist::SavedLayout,
    id: &str,
) -> (
    crate::app::GridLayout,
    crate::app::GridSort,
    crate::app::GridScale,
) {
    (
        layout.grid_layout_of(id).unwrap_or_default(),
        layout.grid_sort_of(id).unwrap_or_default(),
        layout.grid_scale_of(id).unwrap_or_default(),
    )
}

/// Paint the trailing off-screen column count in the grid pane's header band
/// when some columns did not fit on screen.
pub(super) fn grid_rows_note(
    ui: &egui::Ui,
    charts: &ChartView,
    room: egui::Rect,
    grid_right: Option<f32>,
    switch: Option<egui::Rect>,
    mode: Mode,
) -> Option<(egui::Rect, String)> {
    let rows_band = band_less_switch(room, switch);
    charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map(|drawn| format!("{} of {} columns", drawn.on_screen(), drawn.columns))
        // Left out, as the lone grid's is, rather than drawn over its own
        // header's title, crumbs or switcher.
        .filter(|text| grid_right.is_none() || band_note_fits(ui, rows_band, text))
        .map(|text| (band_note(ui, rows_band, &text, mode), text))
}

/// **The grid pane's frame beside the hero**, under `head` when the canvas is
/// split, and its content rect, with the right end of what the header drew at
/// its leading end: its title or crumbs, and its switcher.
pub(super) fn grid_pane_body(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    subject: Subject,
    head: Option<&mut CanvasHeader<'_>>,
    requests: &mut Vec<Request>,
    mode: Mode,
) -> (egui::Rect, Option<f32>, Option<egui::Rect>) {
    let Some(head) = head else {
        let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
        return (body, drawn.leading_end(), drawn.size_note);
    };
    let subject = head.apply(subject);
    let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
    let right = drawn.leading_end();
    let size_note = drawn.size_note;
    head.keep(drawn, requests);
    (body, right, size_note)
}

/// Draw the grid pane's layout switch on `band`, record it on the document and
/// hand back the state a click picked this frame.
///
/// Recorded here rather than by the caller so the drawn record and the paint
/// are one statement — [`crate::app::LayoutSwitchDrawn`] — and written by
/// each of the two arrangements as it draws: a rect left standing from a
/// previous frame aims a click at a control that has moved.
/// `the_layout_switch_reads_its_two_states_and_takes_the_pane_both_ways`
/// clicks the record in both.
fn record_layout_switch(
    ui: &mut egui::Ui,
    charts: &mut ChartView,
    band: egui::Rect,
    layout: crate::app::GridLayout,
    mode: Mode,
) -> Option<crate::app::GridLayout> {
    let drawn = draw_layout_switch(ui, band, layout, mode);
    let picked = drawn.as_ref().and_then(|(_, picked)| *picked);
    charts.doc.grid_layout_switch = drawn.map(|(record, _)| record);
    picked
}

/// Draw the grid pane's scale switch (`auto · linear · log · symlog`) on
/// `band`, record it on the document, and return any choice clicked this frame.
fn record_grid_scale_switch(
    ui: &mut egui::Ui,
    charts: &mut ChartView,
    band: egui::Rect,
    scale: crate::app::GridScale,
    mode: Mode,
) -> Option<crate::app::GridScale> {
    let drawn = draw_grid_scale_switch(ui, band, scale, mode);
    let picked = drawn.as_ref().and_then(|(_, picked)| *picked);
    charts.doc.grid_scale_switch = drawn.map(|(record, _)| record);
    picked
}

/// Record of the clickable failed-rows quarantine badge (or back link)
/// drawn in the Grid pane header on the last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct QuarantineBadgeDrawn {
    /// Exact label drawn inside the pill (for example `"353 failed rows"` or
    /// `"← Back to airports"`).
    pub label: String,
    /// Target table name switched to when clicked.
    pub target_table: String,
    /// Failed-row count when showing the quarantine pill; `None` when showing
    /// the back link from a quarantine table.
    pub failed_rows: Option<u64>,
    /// Screen rect of the clickable pill.
    pub rect: egui::Rect,
}

/// What quarantine control the Grid pane header offers for the active table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum QuarantineHeaderControl {
    /// Active table has a companion `<table>__failed` table with `> 0` rows.
    FailedRows {
        target_node: AssetId,
        info: crate::spine::QuarantineBadgeInfo,
    },
    /// Active table is `<table>__failed` with a companion parent table `<table>`.
    BackToTable {
        target_node: AssetId,
        parent_table: String,
    },
}

impl QuarantineHeaderControl {
    fn label(&self) -> String {
        match self {
            Self::FailedRows { info, .. } => info.label(),
            Self::BackToTable { parent_table, .. } => format!("\u{2190} Back to {parent_table}"),
        }
    }

    fn hover(&self) -> String {
        match self {
            Self::FailedRows { info, .. } => {
                format!("Open {} ({})", info.table_name, info.label())
            }
            Self::BackToTable { parent_table, .. } => format!("Return to {parent_table} grid"),
        }
    }

    fn target_table(&self) -> &str {
        match self {
            Self::FailedRows { info, .. } => &info.table_name,
            Self::BackToTable { parent_table, .. } => parent_table,
        }
    }

    fn target_node(&self) -> &AssetId {
        match self {
            Self::FailedRows { target_node, .. } | Self::BackToTable { target_node, .. } => {
                target_node
            }
        }
    }
}

/// Width (in logical points) needed to draw `control` in the Grid pane header,
/// including its leading gap, or `0.0` when `control` is `None`.
pub(super) fn quarantine_header_width(
    ui: &egui::Ui,
    control: Option<&QuarantineHeaderControl>,
) -> f32 {
    let Some(control) = control else {
        return 0.0;
    };
    let label = control.label();
    let text_w = ui
        .painter()
        .layout_no_wrap(label, ui_font(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    let diamond = match control {
        QuarantineHeaderControl::FailedRows { .. } => 8.0 + spacing::SPACE_1,
        QuarantineHeaderControl::BackToTable { .. } => 0.0,
    };
    (spacing::SPACE_2 * 2.0 + diamond + text_w + spacing::SPACE_3).ceil()
}

/// Draw the clickable failed-rows quarantine badge (or `← Back to <table>`
/// link) at the leading end of `room`, right beside the `[Grid | Chart]`
/// switcher. Returns the remaining room to the right of the badge, the drawn
/// record, and the target node id if clicked this frame.
pub(super) fn draw_quarantine_header_control(
    ui: &mut egui::Ui,
    room: egui::Rect,
    control: Option<&QuarantineHeaderControl>,
    mode: Mode,
) -> (egui::Rect, Option<QuarantineBadgeDrawn>, Option<AssetId>) {
    let Some(control) = control else {
        return (room, None, None);
    };
    let label = control.label();
    let font = ui_font();
    let text_size = ui
        .painter()
        .layout_no_wrap(label.clone(), font.clone(), egui::Color32::PLACEHOLDER)
        .size();
    let has_diamond = matches!(control, QuarantineHeaderControl::FailedRows { .. });
    let diamond_w = if has_diamond {
        8.0 + spacing::SPACE_1
    } else {
        0.0
    };
    let pill_w = (spacing::SPACE_2 * 2.0 + diamond_w + text_size.x).ceil();
    let pill_h = control::HEIGHT_XS.min(room.height());
    if pill_w > room.width() || pill_h <= 0.0 {
        return (room, None, None);
    }
    let rect = egui::Rect::from_min_size(
        egui::pos2(room.left(), room.center().y - pill_h / 2.0),
        egui::vec2(pill_w, pill_h),
    );
    if !ui.clip_rect().contains_rect(rect) {
        return (room, None, None);
    }
    let response = ui
        .interact(
            rect,
            egui::Id::new(("grid-quarantine-badge", control.target_table())),
            egui::Sense::click(),
        )
        .on_hover_text(control.hover());
    let sem = semantic(mode.is_dark());
    let (bg, fg, border) = match control {
        QuarantineHeaderControl::FailedRows { .. } => {
            let warn = sem.role(meridian_design::Role::Warning);
            let bg = if response.hovered() {
                warn.background.hover
            } else {
                warn.background.base
            };
            (bg, warn.foreground.base, warn.border.base)
        }
        QuarantineHeaderControl::BackToTable { .. } => {
            let neutral = sem.role(meridian_design::Role::Neutral);
            let bg = if response.hovered() {
                neutral.background.hover
            } else {
                neutral.background.base
            };
            (bg, neutral.foreground.base, neutral.border.base)
        }
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        radius::CONTROL,
        chrome::colour(bg),
        egui::Stroke::new(1.0, chrome::colour(border)),
        egui::StrokeKind::Inside,
    );
    let mut x = rect.left() + spacing::SPACE_2;
    let fg_colour = chrome::colour(fg);
    if has_diamond {
        let d = 3.5;
        let c = egui::pos2(x + d, rect.center().y);
        let pts = vec![
            c - egui::vec2(0.0, d),
            c + egui::vec2(d, 0.0),
            c + egui::vec2(0.0, d),
            c - egui::vec2(d, 0.0),
        ];
        painter.add(egui::Shape::convex_polygon(
            pts,
            fg_colour,
            egui::Stroke::NONE,
        ));
        x += 8.0 + spacing::SPACE_1;
    }
    let galley = painter.layout_no_wrap(label.clone(), font, fg_colour);
    painter.galley(
        egui::pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        fg_colour,
    );
    let rest = egui::Rect::from_min_max(
        egui::pos2(
            (rect.right() + spacing::SPACE_3).min(room.max.x),
            room.top(),
        ),
        room.max,
    );
    let failed_rows = match control {
        QuarantineHeaderControl::FailedRows { info, .. } => Some(info.failed_rows),
        QuarantineHeaderControl::BackToTable { .. } => None,
    };
    let drawn = QuarantineBadgeDrawn {
        label,
        target_table: control.target_table().to_string(),
        failed_rows,
        rect,
    };
    let clicked = response.clicked().then(|| control.target_node().clone());
    (rest, Some(drawn), clicked)
}

/// Outcomes reported by [`draw_canvas_grid_pane`] alongside the laid-out panes.
pub(super) struct GridPaneOutcome {
    pub(super) panes: CanvasPanes,
    pub(super) picked_layout: Option<crate::app::GridLayout>,
    pub(super) picked_sort: Option<crate::app::GridSort>,
    pub(super) quarantine_badge: Option<QuarantineBadgeDrawn>,
    pub(super) quarantine_clicked: Option<AssetId>,
}

/// Trailing header width (in logical points) reserved for the grid pane's
/// header switches and the node `size_note` when present, so breadcrumbs and
/// state notes truncate before running into them.
pub(super) fn grid_trailing_reserve(
    ui: &egui::Ui,
    head: Option<&CanvasHeader<'_>>,
    include_scale: bool,
) -> u16 {
    let layout_words: Vec<&str> = crate::app::GridLayout::ALL
        .iter()
        .map(|l| l.word())
        .collect();
    let mut reserve = word_switch_width(ui, &layout_words) + 2.0 * spacing::SPACE_4;
    if include_scale {
        let scale_words: Vec<&str> = crate::app::GridScale::ALL
            .iter()
            .map(|s| s.word())
            .collect();
        reserve += word_switch_width(ui, &scale_words) + spacing::SPACE_3 + spacing::SPACE_4;
    }
    if let Some(note) = head.and_then(|h| h.header.size_note.as_deref()) {
        reserve += ui
            .painter()
            .layout_no_wrap(
                note.to_owned(),
                egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        reserve.clamp(0.0, f32::from(u16::MAX)).ceil() as u16
    }
}

/// Span of `header` between the leading header content and the trailing
/// `size_note` when drawn, clamped so `min.x <= max.x`.
pub(super) fn grid_trailing_room(
    header: egui::Rect,
    leading_end: Option<f32>,
    size_note: Option<egui::Rect>,
) -> egui::Rect {
    let mut room = header;
    if let Some(note) = size_note {
        room.max.x = note.left().max(room.min.x);
    }
    if let Some(right) = leading_end {
        room.min.x = (right + spacing::SPACE_4).min(room.max.x);
    }
    room
}

/// Draw the grid pane's layout switch (`rows · list · charts`) and, when
/// `scale` is `Some`, its scale switch (`auto · linear · log · symlog`) at the
/// trailing end of `room`, returning whichever choices a click picked.
pub(super) fn draw_grid_header_switches(
    ui: &mut egui::Ui,
    charts: &mut ChartView,
    room: egui::Rect,
    layout: crate::app::GridLayout,
    scale: Option<crate::app::GridScale>,
    mode: Mode,
) -> (
    Option<crate::app::GridLayout>,
    Option<crate::app::GridScale>,
) {
    let picked_layout = record_layout_switch(ui, charts, room, layout, mode);
    let picked_scale = scale.and_then(|active| {
        let layout_rect = charts.doc.grid_layout_switch.as_ref()?.rect;
        let scale_band = band_less_switch(room, Some(layout_rect));
        record_grid_scale_switch(ui, charts, scale_band, active, mode)
    });
    (picked_layout, picked_scale)
}

/// What is left of a header band once the layout switch has taken its trailing
/// end — the box [`band_note`] paints its readout into.
///
/// The note is right-aligned and the control stands where it used to start, so
/// without this the two are drawn into one place. `no_two_texts_are_drawn_into_one_place`
/// is the exercise that measures that class; this is the seam that keeps the
/// band out of it.
fn band_less_switch(band: egui::Rect, switch: Option<egui::Rect>) -> egui::Rect {
    match switch {
        Some(rect) => egui::Rect::from_min_max(
            band.min,
            egui::pos2(
                (rect.left() - spacing::SPACE_3).max(band.left()),
                band.bottom(),
            ),
        ),
        None => band,
    }
}

/// The layout, x scale and sort order a grid is drawn in.
#[derive(Clone, Copy)]
pub(super) struct GridChoices {
    /// Which of rows, list and charts the grid is drawn as.
    pub(super) layout: crate::app::GridLayout,
    /// The x scale its column histograms are drawn on.
    pub(super) scale: crate::app::GridScale,
    /// The order its columns are listed in.
    pub(super) sort: crate::app::GridSort,
}

/// A grid's choices, with what its column list keeps from frame to frame.
pub(super) struct GridViewState<'a> {
    /// The layout, scale and sort the grid is drawn in.
    pub(super) choices: GridChoices,
    /// How far the column list or the chart rows have scrolled, in points.
    pub(super) scroll: &'a mut f32,
    /// The names of the columns whose lines are open in the list.
    pub(super) open_columns: &'a mut std::collections::BTreeSet<String>,
}

/// The grid pane's frame: where the pane goes, the title on its header band,
/// and the node header it carries when it has one.
pub(super) struct GridPaneFrame<'a, 'h> {
    /// The rect the pane fills, frame included.
    pub(super) rect: egui::Rect,
    /// The title the header band reads.
    pub(super) title: &'a str,
    /// The node header folded into the band, when the grid is a node's.
    pub(super) head: Option<&'a mut CanvasHeader<'h>>,
}

/// What the grid pane shows: the held table, the preview it may show in the
/// table's place, and whether it has other layouts to offer.
pub(super) struct GridContent<'a> {
    /// The held table's column profiles.
    pub(super) table: &'a [brightfield_engine::ColumnProfile],
    /// Whether the grid shows a step's preview.
    pub(super) has_preview: bool,
    /// The key and source the preview's column profiles are read by, when
    /// there is one.
    pub(super) preview_source: Option<&'a (ProfileKey, crate::typed_sql::TypedSource)>,
    /// Whether the header band offers the layout switch, and a wide pane the
    /// column list beside its rows.
    pub(super) offer_switches: bool,
    /// Optional failed-rows quarantine badge or back link for the Grid header.
    pub(super) quarantine: Option<&'a QuarantineHeaderControl>,
}

/// Draw the canvas as **one pane holding the table's grid**: the view a reader
/// reaches by clicking `grid` under a node in the navigator rail.
///
/// The same `pane_frame` the group's two panes are drawn through, and the
/// same [`DATA`] item the group's grid pane draws — so this is that pane given
/// the whole canvas instead of half of it, reading the same engine session
/// at the same layer. It is not a second grid.
///
/// **What it carries that the grid pane does not** is the column header band
/// at its full density: the density follows the pane's place, and this is the
/// place with room for the finetype leaf, the storage type, a bar distribution
/// and the statistics. The density is written on the document before this is
/// called, because the item cannot see where it is drawing.
///
/// **And what it now shares with the grid pane** is the `N of M columns` note
/// at the trailing end of its own header band, through the same
/// [`band_note`]. The premise for leaving it out was that a grid with the
/// whole canvas usually fits the table; the full density's 128-point floor
/// puts nine columns at 1152 points before the scrollbar, which a 1440-point
/// window does not clear once the rails and the pane inset are taken out.
/// Where the columns do fit, the note is not reached:
/// `TableDrawn::some_column_is_off_screen` gates it.
///
/// **And the grid's header switches**: when the held table has tiled columns
/// and is not a preview, [`draw_grid_header_switches`] draws the layout switch
/// (`rows · list · charts`, via [`record_layout_switch`]) left of the
/// header's `size_note` (`the_grid_view_header_offers_the_same_switches_as_the_dashboards_grid`).
/// In `Rows`, column histograms are absent, so [`record_grid_scale_switch`] is
/// omitted here and drawn beside [`record_layout_switch`] in the
/// `List`/`Charts` branch of [`MeridianApp::draw`]. [`grid_trailing_reserve`]
/// and [`grid_trailing_room`] keep the switches clear of breadcrumbs, state
/// notes and `size_note`, while [`band_less_switch`] bounds `rows_note` to the
/// space remaining left of the layout switch.
pub(super) fn draw_canvas_grid_pane(
    ui: &mut egui::Ui,
    frame: GridPaneFrame<'_, '_>,
    charts: &mut ChartView,
    content: GridContent<'_>,
    context: PaneContext<'_>,
    view: GridViewState<'_>,
    side_list_drawn: &mut bool,
) -> GridPaneOutcome {
    let GridPaneFrame { rect, title, head } = frame;
    let GridContent {
        table,
        has_preview,
        preview_source,
        offer_switches,
        quarantine,
    } = content;
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let GridViewState {
        choices,
        scroll: side_scroll,
        open_columns,
    } = view;
    let GridChoices { layout, .. } = choices;
    let mut subject = Subject::new(
        title.to_string(),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    let badge_reserve = quarantine_header_width(ui, quarantine);
    if offer_switches || badge_reserve > 0.0 {
        let switches_reserve = if offer_switches {
            f32::from(grid_trailing_reserve(ui, head.as_deref(), false))
        } else {
            0.0
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let reserve_pts = (switches_reserve + badge_reserve)
            .clamp(0.0, f32::from(u16::MAX))
            .ceil() as u16;
        subject = subject.with_trailing_reserve(reserve_pts);
    }
    let (body, header_drawn_right, size_note) =
        grid_pane_body(ui, rect, subject, head, requests, mode);
    let preview_ready = charts
        .doc
        .grid_preview()
        .is_some_and(|p| p.page().is_some());
    let show_side_list = offer_switches
        && body.width() >= SIDE_LIST_FROM
        && (!has_preview || (preview_source.is_some() && preview_ready));
    let picked_sort = if show_side_list {
        *side_list_drawn = true;
        let (rows_rect, side_rect, divider_x) = split_rows_and_side_list(body);
        let picked_sort = match (has_preview, preview_source) {
            (true, Some((key, source))) => {
                clear_live_chart_surface(&mut charts.doc);
                draw_preview_side_list_in_rows_pane(
                    ui,
                    side_rect,
                    key,
                    source,
                    charts,
                    mode,
                    GridViewState {
                        choices,
                        scroll: side_scroll,
                        open_columns,
                    },
                )
            }
            // Preview grids without `preview_source` stay off the live side list (`preview_grid_pane_without_preview_source_does_not_draw_live_side_list`).
            (true, None) => None,
            (false, _) => {
                let has_map_hero = charts
                    .doc
                    .tile_columns()
                    .first()
                    .is_some_and(|c| c.paired.is_some());
                let skip = usize::from(has_map_hero);
                let hero_w =
                    f32::from(u16::try_from(crate::dashboard::HERO_WIDTH).unwrap_or(u16::MAX));
                let gutter =
                    f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
                let from_x = if has_map_hero { hero_w + gutter } else { 0.0 };
                draw_side_list_in_rows_pane(
                    ui,
                    SideListConfig {
                        first_body: egui::Rect::NOTHING,
                        laid_min: side_rect.min,
                        laid_clip: side_rect,
                        side_rect,
                        hero_w,
                        from_x,
                        has_hero: false,
                        skip,
                        stack_columns: !has_map_hero,
                        carve_toolbar: true,
                        table,
                    },
                    charts,
                    PaneContext {
                        ws,
                        mode,
                        focused,
                        requests,
                        affordances,
                    },
                    CHART,
                    GridViewState {
                        choices,
                        scroll: side_scroll,
                        open_columns,
                    },
                )
            }
        };
        draw_side_list_divider(ui, body, divider_x, mode);
        draw_chart_body(
            ui,
            rows_rect,
            rows_rect,
            charts,
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            DATA,
        );
        picked_sort
    } else {
        if !has_preview {
            charts
                .doc
                .set_plot_placements(wide_hero_placements_for(&charts.doc, false));
            if charts.doc.set_column_stack(false) {
                ui.ctx().request_repaint();
            }
            if charts.doc.sync_grid_scales(None) {
                ui.ctx().request_repaint();
            }
        }
        clear_live_chart_surface(&mut charts.doc);
        charts.doc.wheel_taken = false;
        draw_chart_body(
            ui,
            body,
            body,
            charts,
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            DATA,
        );
        None
    };
    let header = pane_header_of(rect, body);
    let room = grid_trailing_room(header, header_drawn_right, size_note);
    let (room, quarantine_badge, quarantine_clicked) =
        draw_quarantine_header_control(ui, room, quarantine, mode);
    let picked = if offer_switches {
        draw_grid_header_switches(ui, charts, room, layout, None, mode).0
    } else {
        None
    };
    // …and what the grid could not fit, inside what the layout switch and the
    // node's size note leave of the band. Read off the cells the table drew
    // this frame, matching the dashboard's grid pane.
    let rows_band = band_less_switch(room, charts.doc.grid_layout_switch.as_ref().map(|s| s.rect));
    let rows_note = charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map(|drawn| format!("{} of {} columns", drawn.on_screen(), drawn.columns))
        // Left out, as the header leaves out its size note, rather than
        // drawn over the title, the crumbs, the switcher or the layout switch.
        .filter(|text| band_note_fits(ui, rows_band, text))
        .map(|text| (band_note(ui, rows_band, &text, mode), text));
    GridPaneOutcome {
        panes: CanvasPanes {
            panes: vec![CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect,
                header,
                body,
            }],
            rows_note,
            page: (show_side_list && !has_preview)
                .then_some(charts.doc.raster_rect)
                .flatten(),
            ..CanvasPanes::default()
        },
        picked_layout: picked,
        picked_sort,
        quarantine_badge,
        quarantine_clicked,
    }
}

/// A node the engine does not hold, as the canvas shows it.
pub(super) struct UnheldNode<'a> {
    /// The node's label, as the pane's title and empty state name it.
    pub(super) label: &'a str,
    /// Whether the pane stands for the node's chart or its grid.
    pub(super) activity: crate::node_activity::NodeActivity,
    /// What the empty state says of the node.
    pub(super) says: &'a UnheldGrid,
}

/// **The grid or chart of a node the engine does not hold**, as the canvas:
/// the pane's frame, titled for that node and `activity`, around an empty
/// state that says what `says` does: that no run has made the node, that a
/// preview of it runs, or why a preview could not show it, with *Run in full*.
/// Answers the panes drawn, and whether *Run in full* was taken.
///
/// Drawn through the same `pane_frame` the one grid is, so what a reader lands
/// on from the node's `grid` row is the grid pane — the node's — with no rows
/// to list yet, rather than the session table's rows under another name. The
/// session reads the one table the file opened as; materialising any other
/// node is a run's, and this says so rather than doing it.
pub(super) fn draw_unheld_pane(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    node: UnheldNode<'_>,
    head: &mut CanvasHeader<'_>,
    requests: &mut Vec<Request>,
    mode: Mode,
) -> (CanvasPanes, bool) {
    let UnheldNode {
        label,
        activity,
        says,
    } = node;
    let (noun, name) = match activity {
        crate::node_activity::NodeActivity::Chart => ("Chart", "chart"),
        _ => ("Grid", "grid"),
    };
    let subject = head.apply(Subject::new(
        format!("{noun} \u{b7} {label}"),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    ));
    let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
    head.keep(drawn, requests);
    let mut inside = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    let icon = brightfield_workbench::subject::Icon("table");
    let empty =
        brightfield_workbench::subject::EmptyState::new(icon, says.headline(label), says.body());
    let empty = match says {
        UnheldGrid::NoRows
        | UnheldGrid::NotRun
        | UnheldGrid::Untrusted
        | UnheldGrid::BeyondEdition
        | UnheldGrid::NewerBrightfield
        | UnheldGrid::Running
        | UnheldGrid::Unread(_) => empty,
        // The preview waits for the analyst's Run, which the pane offers: the window's own run
        // of the folder as it stands, asking for the missing secrets first.
        UnheldGrid::NeedsSecrets => empty.with_next(
            brightfield_workbench::subject::Affordance::open("Run", RUN_IN_FULL_ACTION),
        ),
        UnheldGrid::Failed(_) => empty
            // An `Open` action, which draws no keystroke beside its label: *Run in
            // full* is the window's own run of the folder as it stands, which no
            // key is bound to. It is answered here and never sent on.
            .with_next(brightfield_workbench::subject::Affordance::open(
                crate::node_preview::RUN_IN_FULL,
                RUN_IN_FULL_ACTION,
            )),
    };
    let drawn = chrome::empty_state(&mut inside, &empty, mode);
    let asked = matches!(
        drawn.activated,
        Some(brightfield_workbench::subject::Action::Open(
            RUN_IN_FULL_ACTION
        ))
    );
    let panes = CanvasPanes {
        panes: vec![CanvasPane {
            name,
            activity,
            rect,
            header: pane_header_of(rect, body),
            body,
        }],
        ..CanvasPanes::default()
    };
    (panes, asked)
}

/// The action *Run in full* answers to in a pane's empty state.
const RUN_IN_FULL_ACTION: &str = "run-in-full";

/// What the grid of a node the engine does not hold says.
pub(super) enum UnheldGrid {
    /// No run has made the node, and none is under way for it.
    NoRows,
    /// A preview of the node runs, or the move waits for a run.
    Running,
    /// A preview could not show the node, for this reason; a full run can.
    Failed(String),
    /// A step the node stands on reads a secret, so no preview runs it; Run does.
    NeedsSecrets,
    /// The node is a table of a Protocol Brightfield did not make, and no run
    /// of that Protocol has made it.
    NotRun,
    /// The Protocol is restricted until it is trusted, so no table of it is
    /// opened.
    Untrusted,
    /// The Protocol is restricted because it holds a step this edition cannot
    /// run, which trust does not lift.
    BeyondEdition,
    /// The Protocol is restricted because it holds a step whose operator this
    /// Brightfield does not know, which trust does not lift either.
    NewerBrightfield,
    /// The node's rows could not be read from the last run, for this reason.
    Unread(String),
}

/// What the grid of a table says in a trusted Protocol Brightfield did not
/// make, while no run of the Protocol has made the table.
pub const UNHELD_NOT_RUN: &str = "No run of this Protocol has made this table yet. Once the \
     Protocol has run, its rows are read here and a step can be added from this grid.";

/// What the grid of a table says in a restricted Protocol.
pub const UNHELD_UNTRUSTED: &str = "This Protocol is not trusted, so its tables are not opened. \
     Trust it from the band over its canvas to read their rows and add steps to it.";

/// What the grid of a table says in a Protocol restricted because this
/// edition cannot run one of its steps.
pub const UNHELD_BEYOND_EDITION: &str = "This edition of Brightfield cannot run this Protocol, so \
     its tables are not opened. The full edition runs it.";

/// What the grid of a table says in a Protocol restricted because one of its
/// steps uses an operator this Brightfield does not know.
pub const UNHELD_NEWER_BRIGHTFIELD: &str = "This Brightfield does not know an operator this \
     Protocol uses, so its tables are not opened. A newer Brightfield may run it.";

impl UnheldGrid {
    /// The pane's headline over the node labelled `label`: what the Columns
    /// tab says too, since it has no columns to list while the grid has no
    /// rows.
    pub(super) fn headline(&self, label: &str) -> String {
        match self {
            Self::Running => crate::node_preview::running_preview(label),
            Self::NeedsSecrets => crate::secret_check::NEEDS_SECRETS_PREVIEW.to_string(),
            Self::NoRows
            | Self::NotRun
            | Self::Untrusted
            | Self::BeyondEdition
            | Self::NewerBrightfield
            | Self::Failed(_)
            | Self::Unread(_) => unheld_grid_headline(label),
        }
    }

    /// The sentence under the pane's headline.
    pub(super) fn body(&self) -> &str {
        match self {
            Self::NoRows => {
                "The grid lists the rows the engine holds, and it holds the table \
                 this file opened as. Nothing has materialised this node yet."
            }
            Self::Running => {
                "No run has made this node yet, so Brightfield runs the Protocol as a \
                 preview. Its rows show here when the run lands."
            }
            Self::Failed(why) => why,
            Self::NeedsSecrets => crate::secret_check::NEEDS_SECRETS_PREVIEW_BODY,
            Self::NotRun => UNHELD_NOT_RUN,
            Self::Untrusted => UNHELD_UNTRUSTED,
            Self::BeyondEdition => UNHELD_BEYOND_EDITION,
            Self::NewerBrightfield => UNHELD_NEWER_BRIGHTFIELD,
            Self::Unread(why) => why,
        }
    }
}

/// **The band over the grid of a sampled node**: `note`, which says the rows
/// are a sample, and the control that runs the whole Protocol. Answers whether
/// that control was taken. Drawn as [`crate::panel_tiles::back_band`] is.
pub(super) fn draw_sample_band(
    ui: &mut egui::Ui,
    band: egui::Rect,
    note: &str,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    ui.painter()
        .rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));
    ui.painter().line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(band.shrink2(egui::vec2(spacing::SPACE_3, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.shrink_clip_rect(band);
    child.label(
        egui::RichText::new(note)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    child.add_space(spacing::SPACE_4);
    child
        .button(
            egui::RichText::new(crate::node_preview::RUN_IN_FULL)
                .font(ui_font())
                .color(chrome::colour(sem.text.primary)),
        )
        .on_hover_text("Run the whole Protocol, fetching each source in full")
        .clicked()
}

/// What *Run in full* says when work no file holds yet would be left out of
/// the run.
pub const RUN_IN_FULL_REFUSED: &str =
    "Save or discard your changes before running the whole Protocol.";

/// The headline `draw_unheld_pane` draws for `label`'s grid — named
/// once, so a test reading the frame for it and the pane that draws it cannot
/// spell it two ways.
#[must_use]
pub fn unheld_grid_headline(label: &str) -> String {
    format!("No rows for {label}")
}

/// The grid pane's header title.
///
/// **One noun for both of the grid's layouts**, because they are one pane: it
/// draws the table's rows as rows, or its columns as rows, and a title that
/// changed with the switch would read as two panes taking turns in one rect.
/// Which way round it is drawing is the switch's own business, at the
/// trailing end of the same band.
///
/// A plain noun, where the pane beside it names its columns: what the hero is
/// of changes with the file, while this pane is the file's grid whatever the
/// file is. The number that does move here — how much of the table is across — is
/// [`band_note`]'s, at the other end of the same band.
const GRID_PANE_TITLE: &str = "Grid";

/// **What the grid pane is titled this frame**: [`GRID_PANE_TITLE`], or, while
/// it shows the rows of a statement on the statement form, that noun and the
/// name the statement would be kept as. Those rows are of no table yet, so the
/// title says whose they are.
pub(super) fn grid_pane_title(doc: &ChartDoc) -> String {
    match doc.grid_preview().filter(|p| p.is_typed()) {
        Some(typed) => format!("{GRID_PANE_TITLE} \u{b7} {}", typed.step()),
        None => GRID_PANE_TITLE.to_string(),
    }
}

/// Whether [`band_note`] would draw `text` inside `band`, a `SPACE_4` in from
/// each end.
fn band_note_fits(ui: &egui::Ui, band: egui::Rect, text: &str) -> bool {
    let width = ui
        .painter()
        .layout_no_wrap(text.to_owned(), ui_font(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    width + 2.0 * spacing::SPACE_4 <= band.width()
}

/// A note at the **trailing end of a pane's header band**: muted, in the
/// chrome's own face, painted rather than laid out.
///
/// The band is drawn by [`brightfield_workbench::chrome::pane_frame`] from the
/// pane's `Subject` before the pane's body exists, so a readout that depends
/// on what the body drew cannot be part of the title without being a frame
/// stale. Painting it here instead keeps the claim and the frame the same one.
/// Takes `&egui::Ui` rather than `&mut`: allocating needs `&mut`, so this
/// cannot move the pane's content rect.
///
/// Returns the rect it painted into, for a test to read.
fn band_note(ui: &egui::Ui, band: egui::Rect, text: &str, mode: Mode) -> egui::Rect {
    let sem = semantic(mode.is_dark());
    let ink = chrome::colour(sem.text.muted);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), ui_font(), ink);
    let size = galley.size();
    let at = egui::pos2(
        band.right() - spacing::SPACE_4 - size.x,
        band.center().y - size.y / 2.0,
    );
    ui.painter().galley(at, galley, ink);
    egui::Rect::from_min_size(at, size)
}

/// What stands between the words. The scale switch's own separator, so two
/// controls a reader meets on one screen read as one kind of control.
const LAYOUT_STATE_SEPARATOR: &str = "\u{b7}";

/// The words the switch offers on hover: what the pane draws.
fn layout_switch_hover() -> String {
    "grid: rows, the column list, or chart rows".to_string()
}

/// **Draw the grid pane's layout switch on its header band and return what it
/// drew**, plus the state the pointer picked on this frame.
///
/// The tile scale switch's shape at the band: the rects
/// handed to the painter and to the hit test are the rects recorded, out of
/// one expression each, so a scripted click aimed at the record lands where a
/// reader would press. `band` is the pane's own header band —
/// [`pane_header_of`] — and the control takes its trailing end, which is where
/// [`band_note`] would otherwise start; the note is drawn inside what this
/// leaves.
///
/// `None` where the band is too short to hold the control, which is a band
/// drawn at no height: a pane whose frame drew no header.
fn draw_layout_switch(
    ui: &mut egui::Ui,
    band: egui::Rect,
    active: crate::app::GridLayout,
    mode: Mode,
) -> Option<(
    crate::app::LayoutSwitchDrawn,
    Option<crate::app::GridLayout>,
)> {
    let hover = layout_switch_hover();
    let states: Vec<_> = crate::app::GridLayout::ALL
        .iter()
        .map(|l| (*l, l.word()))
        .collect();
    let (rect, states, picked) = draw_word_switch(
        ui,
        band,
        &states,
        active,
        "grid-layout-switch",
        &hover,
        mode,
    )?;
    Some((
        crate::app::LayoutSwitchDrawn {
            rect,
            states,
            active,
            hover,
        },
        picked,
    ))
}

/// **A switch of words at the trailing end of `band`** — the states separated
/// by the scale switch's own dot, the active one in primary ink — returning the
/// control's rect, each state's rect, and the state a click picked this frame.
///
/// The grid's layout switch is this control. `None` where the band is too
/// short or too narrow to hold it.
/// What [`draw_word_switch`] drew: the control's rect, each state's rect, and
/// the state a click picked this frame.
fn grid_scale_switch_hover() -> String {
    "x scale for columns: auto, linear, log, or symlog".to_string()
}

fn draw_grid_scale_switch(
    ui: &mut egui::Ui,
    band: egui::Rect,
    active: crate::app::GridScale,
    mode: Mode,
) -> Option<(
    crate::app::GridScaleSwitchDrawn,
    Option<crate::app::GridScale>,
)> {
    let hover = grid_scale_switch_hover();
    let states: Vec<_> = crate::app::GridScale::ALL
        .iter()
        .map(|s| (*s, s.word()))
        .collect();
    let (rect, states, picked) =
        draw_word_switch(ui, band, &states, active, "grid-scale-switch", &hover, mode)?;
    Some((
        crate::app::GridScaleSwitchDrawn {
            rect,
            states,
            active,
            hover,
        },
        picked,
    ))
}

fn word_switch_layout(painter: &egui::Painter, labels: &[&str]) -> (f32, Vec<f32>, f32) {
    let font = ui_font();
    let gap = spacing::SPACE_1;
    let width_of = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let separator = width_of(LAYOUT_STATE_SEPARATOR);
    let widths: Vec<f32> = labels.iter().map(|l| width_of(l)).collect();
    #[allow(clippy::cast_precision_loss)]
    let states_less_one = labels.len().saturating_sub(1) as f32;
    let total = widths.iter().sum::<f32>() + (separator + gap * 2.0) * states_less_one;
    (total, widths, separator)
}

fn word_switch_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    word_switch_layout(ui.painter(), labels).0
}

type WordSwitch<T> = (egui::Rect, Vec<(T, egui::Rect)>, Option<T>);

fn draw_word_switch<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    band: egui::Rect,
    offered: &[(T, &'static str)],
    active: T,
    salt: &'static str,
    hover: &str,
    mode: Mode,
) -> Option<WordSwitch<T>> {
    use meridian_design::control;

    let sem = semantic(mode.is_dark());
    let font = ui_font();
    let gap = spacing::SPACE_1;
    let painter = ui.painter().clone();
    let labels: Vec<&str> = offered.iter().map(|(_, word)| *word).collect();
    let (total, widths, separator) = word_switch_layout(&painter, &labels);
    let height = control::HEIGHT_XS.min(band.height());
    if total + spacing::SPACE_4 > band.width() || band.height() <= 0.0 {
        return None;
    }
    let outer = egui::Rect::from_min_size(
        egui::pos2(
            band.right() - spacing::SPACE_4 - total,
            band.center().y - height / 2.0,
        ),
        egui::vec2(total, height),
    );

    let mut states = Vec::with_capacity(labels.len());
    let mut picked = None;
    let mut x = outer.left();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            painter.text(
                egui::pos2(x + gap + separator / 2.0, outer.center().y),
                egui::Align2::CENTER_CENTER,
                LAYOUT_STATE_SEPARATOR,
                font.clone(),
                chrome::colour(sem.text.placeholder),
            );
            x += gap * 2.0 + separator;
        }
        let seg =
            egui::Rect::from_min_size(egui::pos2(x, outer.top()), egui::vec2(widths[i], height));
        x += widths[i];
        let state = offered[i].0;
        let response = ui
            .interact(seg, egui::Id::new((salt, i)), egui::Sense::click())
            .on_hover_text(hover.to_owned());
        if response.clicked() {
            picked = Some(state);
        }
        let ink = if state == active {
            sem.text.primary
        } else if response.hovered() {
            sem.text.secondary
        } else {
            sem.text.muted
        };
        painter.text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            font.clone(),
            chrome::colour(ink),
        );
        states.push((state, seg));
    }
    Some((outer, states, picked))
}

impl MeridianApp {
    /// **Which way the reader chose to lay the grid out** — the state the
    /// switch on its header band is in. The layout the grid is drawn in can
    /// differ from it; [`Self::drawn_grid_layout`] answers that.
    #[must_use]
    pub const fn grid_layout(&self) -> crate::app::GridLayout {
        self.grid_layout
    }

    /// Put the grid pane in `layout`, as a throw of the switch on its header
    /// band does from the next frame on. For a capture whose script is fixed
    /// before the window lays out, and so cannot aim a click at the switch.
    pub fn set_grid_layout(&mut self, layout: crate::app::GridLayout) {
        self.take_grid_layout(layout, None);
    }

    /// Put the grid in `layout`. **The foot row is drawn only in the rows
    /// layout**, so a field of it being asked is put back as Esc puts it back
    /// when the grid leaves that layout, rail and all, rather than left asking
    /// where no band draws it. `ctx`, when there is one, takes the keyboard
    /// back from the field.
    pub(super) fn take_grid_layout(
        &mut self,
        layout: crate::app::GridLayout,
        ctx: Option<&egui::Context>,
    ) {
        if self.drawn_as(layout) != crate::app::GridLayout::Rows
            && self.charts.doc.foot_asking().is_some()
        {
            if let (Some(field), Some(ctx)) = (self.charts.doc.foot_cancel(), ctx) {
                ctx.memory_mut(|m| m.surrender_focus(field.id()));
            }
            self.restore_rail_after_ask();
        }
        if self.grid_layout != layout {
            self.grid_layout = layout;
            self.sync_open_doc_grid_view();
        }
    }

    /// How the columns view orders its columns for the open document.
    #[must_use]
    pub const fn grid_sort(&self) -> crate::app::GridSort {
        self.grid_sort
    }

    /// Set the columns view sort for the open document and record it on its
    /// remembered entry when one exists.
    pub fn set_grid_sort(&mut self, sort: crate::app::GridSort) {
        if self.grid_sort != sort {
            self.grid_sort = sort;
            self.sync_open_doc_grid_view();
        }
    }

    /// Which x scale the columns view applies for the open document.
    #[must_use]
    pub const fn grid_scale(&self) -> crate::app::GridScale {
        self.grid_scale
    }

    /// Set the columns view x scale for the open document and record it on its
    /// remembered entry when one exists.
    pub fn set_grid_scale(&mut self, scale: crate::app::GridScale) {
        if self.grid_scale != scale {
            self.grid_scale = scale;
            self.sync_open_doc_grid_view();
        }
    }

    fn sync_open_doc_grid_view(&mut self) {
        if let Some(id) = self.open_doc_id.as_deref() {
            self.layout.live_mut().record_grid_view(
                id,
                self.grid_layout,
                self.grid_sort,
                self.grid_scale,
            );
        }
    }

    pub(super) fn restore_grid_view(&mut self, id: &str) {
        let (layout, sort, scale) = read_grid_view(self.layout.live(), id);
        self.grid_layout = layout;
        self.grid_sort = sort;
        self.grid_scale = scale;
        self.open_doc_id = Some(id.to_string());
        self.dashboard_open_columns.clear();
        self.node_grid_open_columns.clear();
        self.side_list_scroll = 0.0;
    }

    pub(super) fn reset_grid_view(&mut self) {
        self.grid_layout = Default::default();
        self.grid_sort = Default::default();
        self.grid_scale = Default::default();
        self.open_doc_id = None;
        self.dashboard_open_columns.clear();
        self.node_grid_open_columns.clear();
        self.side_list_scroll = 0.0;
    }

    /// **The layout the grid is drawn in**, which can differ from the one
    /// chosen ([`Self::grid_layout`]). The transposed layout reads the page's column
    /// of tiles as rows, so any document with no tile column draws its grid as
    /// a table whichever layout is chosen; the choice is kept for the next
    /// document that has one. The foot row, the keys that open it and the
    /// ledger's opening height all follow this, not the choice.
    #[must_use]
    pub fn drawn_grid_layout(&self) -> crate::app::GridLayout {
        self.drawn_as(self.grid_layout)
    }

    /// Whether the grid is currently showing rows for a draft operation or a
    /// live SQL statement rather than the held table or an unrun step preview.
    fn has_typed_grid_rows(&self) -> bool {
        self.making_grid_step().is_some()
            || self
                .charts
                .doc
                .grid_preview()
                .is_some_and(crate::data_grid::GridPreview::is_typed)
            || (matches!(self.overlay, Some(Overlay::Statement(_)))
                && self
                    .typed
                    .as_ref()
                    .and_then(|typed| typed.shown())
                    .is_some_and(|answer| self.typed_where(answer).is_none()))
    }

    /// The layout the grid would be drawn in were `layout` chosen.
    fn drawn_as(&self, layout: crate::app::GridLayout) -> crate::app::GridLayout {
        if self.has_typed_grid_rows() {
            return crate::app::GridLayout::Rows;
        }
        if self.preview_request().is_some() {
            return layout;
        }
        if self.charts.doc.tile_columns().is_empty() {
            crate::app::GridLayout::Rows
        } else {
            layout
        }
    }

    /// Turn the grid between its stored and its formatted values, where the
    /// verb is available. Answers whether the grid changed.
    pub(super) fn toggle_stored_values(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(
            self.availability_of(SHOW_STORED_VALUES),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        crate::data_grid::set_showing_stored(ctx, !crate::data_grid::showing_stored(ctx));
        ctx.request_repaint();
        true
    }

    /// The columns of the step's preview the grid shows, while the canvas is on the grid of a
    /// node other than the held table and the preview has been read, with that node: a kept or
    /// recorded step that no run has made. `None` otherwise, a statement being typed included, whose rows
    /// are not a node's.
    ///
    /// Each column carries the type the Outline draws beside it: the column's profiled leaf when
    /// `column_profiles` already holds a profile of that step's table (matching the inspector),
    /// otherwise the preview batch's own DuckDB-spelled storage type.
    pub(super) fn previewed_step_columns(&mut self) -> Option<(AssetId, Vec<PreviewedColumn>)> {
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = &self.canvas_holds
        else {
            return None;
        };
        if self.protocol.doc.model.table() == Some(node) {
            return None;
        }
        let node = node.clone();
        let profiled = self
            .protocol
            .doc
            .model
            .column_table(&node)
            .and_then(|table| self.peek_column_profile(&table.table));
        let preview = self.charts.doc.grid_preview().filter(|p| !p.is_typed())?;
        let page_columns = &preview.page()?.columns;
        let columns = if page_columns.is_empty() {
            profiled
                .as_deref()
                .map(|facts| {
                    facts
                        .iter()
                        .map(|fact| PreviewedColumn {
                            name: fact.column.clone(),
                            leaf: fact.leaf.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            page_columns
                .iter()
                .map(|column| {
                    let leaf = profiled
                        .as_deref()
                        .and_then(|facts| {
                            facts
                                .iter()
                                .find(|fact| fact.column == column.name)
                                .map(|fact| fact.leaf.clone())
                        })
                        .or_else(|| column.storage.clone())
                        .unwrap_or_default();
                    PreviewedColumn {
                        name: column.name.clone(),
                        leaf,
                    }
                })
                .collect()
        };
        Some((node, columns))
    }

    /// What the grid of a node the window does not hold said under its headline on the last
    /// frame, when the canvas drew one.
    #[must_use]
    pub fn unheld_grid_said(&self) -> Option<&str> {
        self.unheld_grid_said.as_deref()
    }

    /// **Promote a brushed/selected condition into the grid's `where` filter**,
    /// from any trigger (status line click, toolbar button, palette, menu, or
    /// `Shift+W`). On refusal, leaves the brush intact and surfaces the reason
    /// in a toast.
    pub(super) fn keep_selection_as_filter(&mut self, ctx: &egui::Context) {
        match self.charts.doc.keep_selection_as_filter() {
            Ok(true) => ctx.request_repaint(),
            Ok(false) => {}
            Err(reason) => {
                self.toasts.push(Toast::new(Severity::Info, reason));
                ctx.request_repaint();
            }
        }
    }

    /// **`Shift+W` keeps a brushed selection as the grid's `where` filter**,
    /// firing from either the chart/column view or the rows grid while no
    /// overlay, shelf, text field, front door, or model pane holds the keys.
    pub(super) fn keep_selection_as_filter_key(
        &mut self,
        ctx: &egui::Context,
        graph_on_canvas: bool,
    ) {
        if graph_on_canvas
            || self.front_door_is_live()
            || self.model.as_ref().is_some_and(ModelDoc::shown)
            || self.keyboard_held
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.shelf_holds_keys()
        {
            return;
        }
        if self
            .keep_brush_binding
            .is_some_and(|t| consume_token(ctx, t))
        {
            ctx.input_mut(|i| {
                i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
            });
            if self.refuse_key(ctx, KEEP_SELECTION_AS_FILTER) {
                return;
            }
            self.answered(KEEP_SELECTION_AS_FILTER);
            self.keep_selection_as_filter(ctx);
        }
    }

    /// **The preview the grid should show this frame**: the canvas holds the
    /// grid of a node that is the table a generated step makes, so the grid
    /// previews that step through its chain from the data file. `None`
    /// otherwise.
    pub(super) fn preview_request(&self) -> Option<crate::data_grid::PreviewRequest> {
        use crate::generated::{KnownOperation, StepEffect};
        let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = self.canvas_holds()
        else {
            return None;
        };
        let model = &self.protocol.doc.model;
        let generated = model.generated()?;
        // The graph spells a table as DuckDB resolves it, case folded, while
        // the step keeps the case it was named with.
        let label = model.label_of(node)?.to_lowercase();
        let step = crate::generated::find_step_for_label(&generated.steps, &label, |s| {
            model.is_typed(&s.name)
        })?;
        let relation =
            crate::generated::step_produced_table(step).unwrap_or_else(|| step.name.clone());
        if !model.is_typed(&step.name) {
            if let Some(source) = model.source() {
                let confined = self.restricted.is_some() || self.held_untrusted().is_some();
                let keep = self.moved_rows().map(|(path, _)| path);
                if self.table_sessions.has_run_table(
                    &source.dir,
                    &relation,
                    confined,
                    self.run_in_progress(),
                    keep,
                ) {
                    return None;
                }
            }
        }
        // The steps the step reads, and theirs, back to the load, in the
        // order the manifest makes them.
        let chain = self.chain_over_model_tables(
            &generated.root_table,
            &generated.steps,
            crate::generated::preview_chain(generated, &step.name)?,
        );
        let fields = match &step.effect {
            StepEffect::Operation(KnownOperation::FilterRows) => {
                [step.argument.clone(), String::new()]
            }
            StepEffect::Operation(KnownOperation::SortRows) => {
                [String::new(), step.argument.clone()]
            }
            // Another operation's step shows no field: the foot row writes a
            // condition or an order, and this step is neither.
            StepEffect::Sql | StepEffect::Generated(_) | StepEffect::Check { .. } => {
                [String::new(), String::new()]
            }
        };
        let declared = crate::generated::declared_extensions_for_chain(
            &generated.load_extensions,
            &generated.steps,
            &chain,
        );
        let root_reader = brightfield_engine::FileReader::for_path(&generated.data);
        let extensions = crate::extensions_ensure::collect_preview_extensions(
            declared,
            &chain,
            None,
            root_reader,
            &generated.extension_pins,
        );
        let extension_config = self.preview_extension_config(Some(&generated.extension_pins));
        Some(crate::data_grid::PreviewRequest {
            step: step.name.clone(),
            data: generated.data.clone(),
            root_table: generated.root_table.clone(),
            chain,
            fields,
            ran: model.step_ran(&step.name),
            recorded: !model.is_typed(&step.name),
            run_key: self.run_binding.map(str::to_owned),
            shown: self.charts.doc.column_facts().shown().clone(),
            extensions,
            protocol_dir: Some(generated.dir.clone()),
            runner: self.runner.clone(),
            extension_config,
        })
    }
}

//! The grid pane: the canvas as one pane holding a table's grid, the grid of a node the window
//! does not hold, the header's title and notes, the column order the reader chose, the preview
//! the grid shows, and a selection kept as its filter.

use brightfield_protocol::graph::AssetId;
use brightfield_workbench::{chrome, Request, Subject};
use meridian_design::{control, radius, semantic, spacing};
use meridian_egui::{Severity, Toast};

use crate::app::ChartDoc;
use crate::data_grid::DATA;
use crate::design::Mode;
use crate::protocol::{ui_font, NodeView, PreviewedColumn};

use super::canvas_panes::{
    clear_live_chart_surface, draw_chart_body, pane_body_drawn, pane_header_of, CanvasHeader,
    PaneContext,
};
use super::{
    consume_token, CanvasHolds, CanvasPane, CanvasPanes, ChartView, MeridianApp, ModelDoc,
    KEEP_SELECTION_AS_FILTER, SHOW_STORED_VALUES,
};

/// The column order remembered for the document `id`, or source order.
pub(super) fn read_grid_sort(
    layout: &brightfield_workbench::persist::SavedLayout,
    id: &str,
) -> crate::app::GridSort {
    layout.grid_sort_of(id).unwrap_or_default()
}

/// Paint the trailing off-screen column count in the grid pane's header band
/// when some columns did not fit on screen.
pub(super) fn grid_rows_note(
    ui: &egui::Ui,
    charts: &ChartView,
    room: egui::Rect,
    grid_right: Option<f32>,
    mode: Mode,
) -> Option<(egui::Rect, String)> {
    charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map(|drawn| format!("{} of {} columns", drawn.on_screen(), drawn.columns))
        // Left out, as the lone grid's is, rather than drawn over its own
        // header's title, crumbs or switcher.
        .filter(|text| grid_right.is_none() || band_note_fits(ui, room, text))
        .map(|text| (band_note(ui, room, &text, mode), text))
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

/// Label rendered on the visible exploratory `Step back` button.
pub const STEP_BACK_LABEL: &str = "Step back";

/// Label rendered on the visible `New chart` button.
pub const NEW_CHART_LABEL: &str = "New chart";

/// Visible `Step back` button drawn in the pane header while at least one
/// uncommitted exploratory move sits on the stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StepBackHeaderControl {
    /// Platform-formatted keycap from the key registry (for example `⌥⌘Z`).
    pub(super) key_label: Option<String>,
    /// Short summary of the top exploratory move that `Step back` will peel off.
    pub(super) top_summary: String,
}

impl StepBackHeaderControl {
    fn tooltip(&self) -> String {
        match self.key_label.as_deref() {
            Some(key) => format!("{STEP_BACK_LABEL}: {} ({key})", self.top_summary),
            None => format!("{STEP_BACK_LABEL}: {}", self.top_summary),
        }
    }

    fn pill(&self) -> HeaderPill<'_> {
        HeaderPill {
            id: "pane-header-step-back",
            verb: brightfield_keys::activity::STEP_BACK,
            label: STEP_BACK_LABEL,
            text: format!("\u{21a9} {STEP_BACK_LABEL}"),
            key_label: self.key_label.as_deref(),
            tooltip: self.tooltip(),
        }
    }
}

/// Visible `New chart` button drawn in the pane header whenever `new-chart`
/// can act on the table or view in focus and the suggestion four-square is
/// not already on the canvas. It takes the same verb as ⌥⌘N, so it opens the
/// four-square the key does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NewChartHeaderControl {
    /// Platform-formatted keycap from the key registry (for example `⌥⌘N`).
    pub(super) key_label: Option<String>,
    /// The table or view the new chart would read.
    pub(super) table: String,
}

impl NewChartHeaderControl {
    /// What hovering the button, or the spine head's chip, says.
    pub(super) fn tooltip(&self) -> String {
        match self.key_label.as_deref() {
            Some(key) => format!("{NEW_CHART_LABEL} over {} ({key})", self.table),
            None => format!("{NEW_CHART_LABEL} over {}", self.table),
        }
    }

    fn pill(&self) -> HeaderPill<'_> {
        HeaderPill {
            id: "pane-header-new-chart",
            verb: brightfield_keys::activity::NEW_CHART,
            label: NEW_CHART_LABEL,
            text: format!("+ {NEW_CHART_LABEL}"),
            key_label: self.key_label.as_deref(),
            tooltip: self.tooltip(),
        }
    }
}

/// The buttons a canvas pane header carries after its switcher: `New chart`
/// first, since it is there whenever it can act and so keeps its place, then
/// `Step back`, which comes and goes with the exploratory moves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct HeaderButtons {
    /// The `New chart` button, when `new-chart` can act.
    pub(super) new_chart: Option<NewChartHeaderControl>,
    /// The `Step back` button, when a move can be peeled off.
    pub(super) step_back: Option<StepBackHeaderControl>,
}

impl HeaderButtons {
    /// Whether the header carries no button.
    pub(super) fn is_empty(&self) -> bool {
        self.new_chart.is_none() && self.step_back.is_none()
    }

    fn pills(&self) -> impl Iterator<Item = HeaderPill<'_>> {
        self.new_chart
            .iter()
            .map(NewChartHeaderControl::pill)
            .chain(self.step_back.iter().map(StepBackHeaderControl::pill))
    }
}

/// One header button as it is drawn: its widget id, the verb a click takes,
/// its name, the text on it, its keycap and what hovering it says.
struct HeaderPill<'a> {
    id: &'static str,
    verb: &'static str,
    label: &'static str,
    text: String,
    key_label: Option<&'a str>,
    tooltip: String,
}

/// Where a pane-header button drew on the last frame (test hook and
/// named-control registration).
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderButtonDrawn {
    /// Exact button label (`"Step back"` or `"New chart"`).
    pub label: String,
    /// Hover tooltip naming what the button acts on and its shortcut.
    pub tooltip: String,
    /// Screen rect where the button was painted.
    pub rect: egui::Rect,
}

/// The visible exploratory `Step back` button as it was drawn.
pub type StepBackDrawn = HeaderButtonDrawn;

/// The pane-header buttons drawn on the last frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeaderButtonsDrawn {
    /// The `New chart` button, when it was drawn.
    pub new_chart: Option<HeaderButtonDrawn>,
    /// The `Step back` button, when it was drawn.
    pub step_back: Option<HeaderButtonDrawn>,
}

impl HeaderButtonsDrawn {
    /// Whether any button was drawn.
    pub(super) fn any(&self) -> bool {
        self.new_chart.is_some() || self.step_back.is_some()
    }

    /// Each drawn button.
    pub(super) fn iter(&self) -> impl Iterator<Item = &HeaderButtonDrawn> {
        self.new_chart.iter().chain(self.step_back.iter())
    }
}

/// The sizes of a pill's text and keycap.
fn pill_sizes(ui: &egui::Ui, pill: &HeaderPill<'_>) -> (egui::Vec2, Option<egui::Vec2>) {
    let label_size = ui
        .painter()
        .layout_no_wrap(pill.text.clone(), ui_font(), egui::Color32::PLACEHOLDER)
        .size();
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let key_size = pill.key_label.map(|key| {
        ui.painter()
            .layout_no_wrap(key.to_owned(), mono, egui::Color32::PLACEHOLDER)
            .size()
    });
    (label_size, key_size)
}

/// Width the pane header holds back from its title for its buttons (each
/// with its trailing gap), or `0.0` when it holds none. Only Step back is
/// counted: New chart is always one key away, so the title keeps its room and
/// New chart takes what is left, dropping its keycap and then itself.
pub(super) fn header_buttons_width(ui: &egui::Ui, buttons: &HeaderButtons) -> f32 {
    buttons
        .step_back
        .iter()
        .map(|control| {
            let pill = control.pill();
            let (label, key) = pill_sizes(ui, &pill);
            let key_w = key.map_or(0.0, |k| spacing::SPACE_2 + k.x);
            (spacing::SPACE_2 * 2.0 + label.x + key_w + spacing::SPACE_3).ceil()
        })
        .sum()
}

/// The width a grid's `N of M columns` note takes at the trailing end of its
/// header band, its margins included, or `0.0` when every column is on
/// screen and no note is drawn.
pub(super) fn rows_note_reserve(ui: &egui::Ui, charts: &ChartView) -> f32 {
    charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map_or(0.0, |drawn| {
            let text = format!("{} of {} columns", drawn.on_screen(), drawn.columns);
            ui.painter()
                .layout_no_wrap(text, ui_font(), egui::Color32::PLACEHOLDER)
                .size()
                .x
                + 2.0 * spacing::SPACE_4
        })
}

/// Draw the pane header's buttons at the leading end of `room`, right beside
/// the `[Grid | Chart]` switcher (and after any quarantine badge), queueing
/// the verb of a button clicked this frame. Returns the remaining room and
/// what was drawn.
///
/// New chart is always one key away, so it gives way to the rest of the
/// header: it leaves Step back the room for its compact pill, and it leaves
/// `keep` at the trailing end, the grid's `N of M columns` note, which says
/// the grid is not showing every column. The note's room is kept only where
/// the note fits at all. New chart drops its keycap first, then itself.
pub(super) fn draw_header_buttons(
    ui: &mut egui::Ui,
    mut room: egui::Rect,
    buttons: &HeaderButtons,
    (mode, keep): (Mode, f32),
    requests: &mut Vec<Request>,
) -> (egui::Rect, HeaderButtonsDrawn) {
    let mut drawn = HeaderButtonsDrawn::default();
    let note = if keep > room.width() { 0.0 } else { keep };
    let step_back = buttons.step_back.as_ref().map_or(0.0, |control| {
        let (label, _) = pill_sizes(ui, &control.pill());
        (spacing::SPACE_2 * 2.0 + label.x + spacing::SPACE_3).ceil()
    });
    let keep = note + step_back;
    for pill in buttons.pills() {
        let verb = pill.verb;
        let (rest, record, clicked) = if verb == brightfield_keys::activity::NEW_CHART {
            let mut short = room;
            short.max.x = (room.max.x - keep).max(room.min.x);
            let (rest, record, clicked) = draw_header_pill(ui, short, &pill, mode);
            let rest = if record.is_some() {
                egui::Rect::from_min_max(rest.min, room.max)
            } else {
                room
            };
            (rest, record, clicked)
        } else {
            // Step back keeps clear of the note where it fits beside it, and
            // takes the room it always had where it does not.
            let mut short = room;
            short.max.x = (room.max.x - note).max(room.min.x);
            let (rest, record, clicked) = draw_header_pill(ui, short, &pill, mode);
            if record.is_some() {
                (
                    egui::Rect::from_min_max(rest.min, room.max),
                    record,
                    clicked,
                )
            } else {
                draw_header_pill(ui, room, &pill, mode)
            }
        };
        room = rest;
        if clicked {
            requests.push(Request::VerbByPointer(brightfield_workbench::Verb::new(
                verb,
            )));
        }
        if verb == brightfield_keys::activity::NEW_CHART {
            drawn.new_chart = record;
        } else {
            drawn.step_back = record;
        }
    }
    (room, drawn)
}

/// Draw one clickable pane-header button at the leading end of `room`: its
/// keycap is dropped before the button itself, and a button with no room is
/// not drawn and registers nothing. Returns the remaining room, the drawn
/// record, and whether the button was clicked this frame.
fn draw_header_pill(
    ui: &mut egui::Ui,
    room: egui::Rect,
    pill: &HeaderPill<'_>,
    mode: Mode,
) -> (egui::Rect, Option<HeaderButtonDrawn>, bool) {
    let font = ui_font();
    let (label_size, key_size) = pill_sizes(ui, pill);
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let compact_w = (spacing::SPACE_2 * 2.0 + label_size.x).ceil();
    let full_w = key_size.map_or(compact_w, |s| (compact_w + spacing::SPACE_2 + s.x).ceil());
    let (pill_w, show_key) = if full_w <= room.width() {
        (full_w, key_size.is_some())
    } else if compact_w <= room.width() {
        (compact_w, false)
    } else {
        return (room, None, false);
    };
    let pill_h = control::HEIGHT_XS.min(room.height());
    if pill_h <= 0.0 {
        return (room, None, false);
    }
    let rect = egui::Rect::from_min_size(
        egui::pos2(room.left(), room.center().y - pill_h / 2.0),
        egui::vec2(pill_w, pill_h),
    );
    if !ui.clip_rect().contains_rect(rect) {
        return (room, None, false);
    }
    let response = ui
        .interact(rect, egui::Id::new(pill.id), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(pill.tooltip.clone());
    let sem = semantic(mode.is_dark());
    let neutral = sem.role(meridian_design::Role::Neutral);
    let bg = if response.hovered() {
        neutral.background.hover
    } else {
        neutral.background.base
    };
    let fg_colour = chrome::colour(neutral.foreground.base);
    let key_colour = chrome::colour(sem.text.muted);
    let painter = ui.painter();
    painter.rect(
        rect,
        radius::CONTROL,
        chrome::colour(bg),
        egui::Stroke::new(1.0, chrome::colour(neutral.border.base)),
        egui::StrokeKind::Inside,
    );
    let x = rect.left() + spacing::SPACE_2;
    let label_galley = painter.layout_no_wrap(pill.text.clone(), font, fg_colour);
    painter.galley(
        egui::pos2(x, rect.center().y - label_galley.size().y / 2.0),
        label_galley,
        fg_colour,
    );
    if show_key {
        if let (Some(key), Some(ks)) = (pill.key_label, key_size) {
            let key_galley = painter.layout_no_wrap(key.to_owned(), mono, key_colour);
            painter.galley(
                egui::pos2(
                    x + label_size.x + spacing::SPACE_2,
                    rect.center().y - ks.y / 2.0,
                ),
                key_galley,
                key_colour,
            );
        }
    }
    let rest = egui::Rect::from_min_max(
        egui::pos2(
            (rect.right() + spacing::SPACE_3).min(room.max.x),
            room.top(),
        ),
        room.max,
    );
    let drawn = HeaderButtonDrawn {
        label: pill.label.to_string(),
        tooltip: pill.tooltip.clone(),
        rect,
    };
    (rest, Some(drawn), response.clicked())
}

/// Outcomes reported by [`draw_canvas_grid_pane`] alongside the laid-out panes.
pub(super) struct GridPaneOutcome {
    pub(super) panes: CanvasPanes,
    pub(super) quarantine_badge: Option<QuarantineBadgeDrawn>,
    pub(super) quarantine_clicked: Option<AssetId>,
    pub(super) buttons: HeaderButtonsDrawn,
    pub(super) join_actions: Vec<crate::join_profile_ui::JoinWorkbenchAction>,
    pub(super) join_workbench_drawn: Option<crate::join_profile_ui::JoinWorkbenchDrawn>,
    pub(super) join_tabs_drawn: Option<crate::join_profile_ui::JoinGridTabsDrawn>,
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

/// What the grid pane shows: the held table, or the preview it may show in the
/// table's place.
pub(super) struct GridContent<'a> {
    /// Whether the grid shows a step's preview.
    pub(super) has_preview: bool,
    /// Whether the Column Explorer's expanded auto-chart mini-map card owns
    /// `HERO_PLOT` on this frame, so this pane leaves `MiniHero` placement in
    /// place instead of resetting plots to `Skip`.
    pub(super) mini_map_active: bool,
    /// Optional failed-rows quarantine badge or back link for the Grid header.
    pub(super) quarantine: Option<&'a QuarantineHeaderControl>,
    /// The `New chart` and `Step back` buttons for the Grid header.
    pub(super) buttons: &'a HeaderButtons,
    /// Optional top-docked Join Profile workbench, diagnostic tab strip, and
    /// read-only diagnostic sub-grid rendered directly above Grid rows.
    pub(super) join_overlay: Option<super::join_workbench::GridJoinOverlay<'a>>,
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
/// at its full density while the right rail is shut: the density follows the
/// pane's place, and this is the place with room for the finetype leaf, the
/// storage type, a bar distribution and the statistics. The density is
/// written on the document before this is called, because the item cannot
/// see where it is drawing.
///
/// **And what it shares with the grid pane** is the `N of M columns` note
/// at the trailing end of its own header band, through the same
/// [`band_note`]. The premise for leaving it out was that a grid with the
/// whole canvas usually fits the table; the full density's 128-point floor
/// puts nine columns at 1152 points before the scrollbar, which a 1440-point
/// window does not clear once the rails and the pane inset are taken out.
/// Where the columns do fit, the note is not reached:
/// `TableDrawn::some_column_is_off_screen` gates it.
///
/// **No plot of the page is composed here.** The page's hero and its column
/// tiles are drawn in no part of this pane, so each is skipped
/// ([`crate::pipeline::hero_placements`] with no hero), and the session reads
/// the rows.
pub(super) fn draw_canvas_grid_pane(
    ui: &mut egui::Ui,
    frame: GridPaneFrame<'_, '_>,
    charts: &mut ChartView,
    content: GridContent<'_>,
    context: PaneContext<'_>,
) -> GridPaneOutcome {
    let GridPaneFrame { rect, title, head } = frame;
    let GridContent {
        has_preview,
        mini_map_active,
        quarantine,
        buttons,
        mut join_overlay,
    } = content;
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let mut subject = Subject::new(
        title.to_string(),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    let badge_reserve = quarantine_header_width(ui, quarantine) + header_buttons_width(ui, buttons);
    if badge_reserve > 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let reserve_pts = badge_reserve.clamp(0.0, f32::from(u16::MAX)).ceil() as u16;
        subject = subject.with_trailing_reserve(reserve_pts);
    }
    let (body, header_drawn_right, size_note) =
        grid_pane_body(ui, rect, subject, head, requests, mode);
    if !has_preview && !mini_map_active {
        charts
            .doc
            .set_plot_placements(hero_placements_for(&charts.doc, false));
    }
    clear_live_chart_surface(&mut charts.doc);
    let (table_body, join_actions, join_workbench_drawn, join_tabs_drawn) =
        if let Some(overlay) = join_overlay.as_mut() {
            let rest = super::join_workbench::draw_grid_join_in_body(ui, body, overlay, mode);
            (
                rest,
                std::mem::take(&mut overlay.actions),
                overlay.workbench_drawn.take(),
                overlay.tabs_drawn.take(),
            )
        } else {
            (Some(body), Vec::new(), None, None)
        };
    if let Some(table_body) = table_body {
        draw_chart_body(
            ui,
            table_body,
            table_body,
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
    }
    let header = pane_header_of(rect, body);
    let room = grid_trailing_room(header, header_drawn_right, size_note);
    let (room, quarantine_badge, quarantine_clicked) =
        draw_quarantine_header_control(ui, room, quarantine, mode);
    let keep = rows_note_reserve(ui, charts);
    let (room, buttons_drawn) = draw_header_buttons(ui, room, buttons, (mode, keep), requests);
    // …and what the grid could not fit, inside what the node's size note
    // leaves of the band. Read off the cells the table drew this frame,
    // matching the dashboard's grid pane.
    let rows_note = charts
        .doc
        .grid_drawn()
        .filter(|drawn| drawn.some_column_is_off_screen())
        .map(|drawn| format!("{} of {} columns", drawn.on_screen(), drawn.columns))
        // Left out, as the header leaves out its size note, rather than
        // drawn over the title, the crumbs or the switcher.
        .filter(|text| band_note_fits(ui, room, text))
        .map(|text| (band_note(ui, room, &text, mode), text));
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
            page: None,
            ..CanvasPanes::default()
        },
        quarantine_badge,
        quarantine_clicked,
        buttons: buttons_drawn,
        join_actions,
        join_workbench_drawn,
        join_tabs_drawn,
    }
}

/// The placements that compose the page's hero alone, when `has_hero`, and no
/// column tile: no surface draws a tile. `None` for a document whose page is
/// not a generated tile grid.
///
/// Counted on the live page's own plots, as a page's opening placements are,
/// and not on the table's tiles: a version on show saved when the table had
/// another column count holds another number of plots, and a plot past the
/// end of the placements would be composed whole
/// (`a_shown_version_with_a_plot_the_table_lacks_composes_its_hero_alone`).
pub(super) fn hero_placements_for(
    doc: &ChartDoc,
    has_hero: bool,
) -> Option<Vec<crate::pipeline::PlotPlacement>> {
    if !doc.supports_plot_placements() {
        return None;
    }
    let plots = doc.live_dashboard().map_or_else(
        || doc.tile_columns().len(),
        |live| brightfield_spec::layout::collect_plot_nodes(live.spec()).len(),
    );
    Some(crate::pipeline::hero_placements(plots, has_hero))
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
    let empty = brightfield_workbench::subject::EmptyState::new(
        icon,
        says.headline(label),
        says.body().as_ref(),
    );
    let empty = match says {
        UnheldGrid::NoRows
        | UnheldGrid::NotRun
        | UnheldGrid::Untrusted
        | UnheldGrid::BeyondEdition
        | UnheldGrid::HeldBack
        | UnheldGrid::NewerBrightfield
        | UnheldGrid::Running
        | UnheldGrid::Unread(_)
        | UnheldGrid::UnsavedOperator
        | UnheldGrid::UnsavedCommand => empty,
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
    /// The Protocol is restricted because it holds a step no edition is said to run: one that
    /// runs a Protocol named in the registry, or in a folder with no Protocol file to read.
    HeldBack,
    /// The Protocol is restricted because it holds a step whose operator this
    /// Brightfield does not know, which trust does not lift either.
    NewerBrightfield,
    /// The node's rows could not be read from the last run, for this reason.
    Unread(String),
    /// The node is produced by a kept, unsaved operator step: operators do not
    /// execute in preview, so Save and Run materialise it.
    UnsavedOperator,
    /// The node is produced by a kept, unsaved command step: a command runs
    /// when the Protocol does, so Save and Run make what it produces.
    UnsavedCommand,
}

/// What the grid of a table says in a trusted Protocol Brightfield did not
/// make, while no run of the Protocol has made the table.
pub const UNHELD_NOT_RUN: &str = "This table has not been made yet. Run the Protocol to see its \
     rows here and add steps from this grid.";

/// What the grid of a table says in a restricted Protocol.
pub const UNHELD_UNTRUSTED: &str = "This Protocol is not trusted, so its tables are not opened. \
     Trust this Protocol in the banner above to see their rows and add steps.";

/// What the grid of a table says in a Protocol restricted because this
/// edition cannot run one of its steps.
pub const UNHELD_BEYOND_EDITION: &str = "This edition of Brightfield cannot run this Protocol, so \
     its tables are not opened. Brightfield Studio runs it.";

/// What the grid of a table says in a Protocol restricted because one of its
/// steps runs a Protocol Brightfield cannot read before the run.
pub const UNHELD_HELD_BACK: &str = "Brightfield cannot run this Protocol as it is written, so its \
     tables are not opened. The banner above says why.";

/// What the grid of a table says in a Protocol restricted because one of its
/// steps uses an operator this Brightfield does not know.
pub const UNHELD_NEWER_BRIGHTFIELD: &str = "This version of Brightfield does not know an operator \
     this Protocol uses, so its tables are not opened. A newer Brightfield may run it.";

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
            | Self::HeldBack
            | Self::NewerBrightfield
            | Self::Failed(_)
            | Self::Unread(_)
            | Self::UnsavedOperator
            | Self::UnsavedCommand => unheld_grid_headline(label),
        }
    }

    /// The sentence under the pane's headline.
    pub(super) fn body(&self) -> std::borrow::Cow<'_, str> {
        let said: &str = match self {
            Self::NoRows => "This step has not produced a table yet. Run the Protocol to make it.",
            Self::Running => {
                "This step has not produced a table yet, so Brightfield is running the Protocol \
                 as a preview. Rows will appear here when the run finishes."
            }
            Self::Failed(why) | Self::Unread(why) => why,
            Self::NeedsSecrets => crate::secret_check::NEEDS_SECRETS_PREVIEW_BODY,
            Self::NotRun => UNHELD_NOT_RUN,
            Self::Untrusted => UNHELD_UNTRUSTED,
            Self::BeyondEdition => UNHELD_BEYOND_EDITION,
            Self::HeldBack => UNHELD_HELD_BACK,
            Self::NewerBrightfield => UNHELD_NEWER_BRIGHTFIELD,
            Self::UnsavedOperator => {
                return format!(
                    "This operator step is not saved yet. {}, then click Run to make its table.",
                    crate::inspector::save_words()
                )
                .into();
            }
            Self::UnsavedCommand => {
                return format!(
                    "This command step is not saved yet. {}, then click Run to make what it produces.",
                    crate::inspector::save_words()
                )
                .into();
            }
        };
        said.into()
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

impl MeridianApp {
    /// How the Columns tab orders its columns for the open document.
    #[must_use]
    pub const fn grid_sort(&self) -> crate::app::GridSort {
        self.grid_sort
    }

    /// Set the Columns tab's order for the open document and record it on its
    /// remembered entry when one exists.
    pub fn set_grid_sort(&mut self, sort: crate::app::GridSort) {
        if self.grid_sort != sort {
            self.grid_sort = sort;
            if let Some(id) = self.open_doc_id.as_deref() {
                self.layout.live_mut().record_grid_sort(id, self.grid_sort);
            }
        }
    }

    pub(super) fn restore_grid_view(&mut self, id: &str) {
        self.grid_sort = read_grid_sort(self.layout.live(), id);
        self.open_doc_id = Some(id.to_string());
    }

    pub(super) fn reset_grid_view(&mut self) {
        self.grid_sort = Default::default();
        self.open_doc_id = None;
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

    /// **Copy from the grid**: put what `verb`, one of
    /// [`crate::grid_copy::COPY_VERBS`], names on the clipboard and say so in a
    /// toast, or say why it was not copied. Answers whether it copied.
    pub(super) fn copy_from_grid(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        let copied = match self.availability_of(verb) {
            Some(brightfield_keys::Availability::Missing(sentence)) => Err(sentence),
            _ => self.charts.doc.copy_from_grid(verb),
        };
        let toast = match &copied {
            Ok(copied) => {
                ctx.copy_text(copied.text.clone());
                Toast::new(Severity::Success, copied.said.clone())
            }
            Err(why) => Toast::new(Severity::Info, why.clone()),
        };
        self.toasts.push(toast);
        ctx.request_repaint();
        copied.is_ok()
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
        if matches!(
            step.effect,
            StepEffect::Operator { .. } | StepEffect::Command
        ) {
            return None;
        }
        // An unsaved edit of this filter's condition is previewed in place of
        // the condition its file holds.
        let edited = self.edited_condition(&step.name).map(|_| {
            let mut generated = generated.clone();
            self.put_edited_condition(&step.name, &mut generated.steps);
            generated
        });
        let generated = edited.as_ref().unwrap_or(generated);
        let step = generated.steps.iter().find(|s| s.name == step.name)?;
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
                    self.run_in_progress() || self.runs_folder(&source.dir),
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
            StepEffect::Sql
            | StepEffect::Generated(_)
            | StepEffect::Check { .. }
            | StepEffect::Operator { .. }
            | StepEffect::Command => [String::new(), String::new()],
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
            writes_file: crate::generated::writes_file(step),
            run_key: self.run_binding.map(str::to_owned),
            shown: self.charts.doc.column_facts().shown().clone(),
            extensions,
            protocol_dir: Some(generated.dir.clone()),
            runner: self.runner.clone(),
            extension_config,
        })
    }
}

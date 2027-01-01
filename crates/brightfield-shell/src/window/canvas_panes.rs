//! The canvas's panes: a region's occupant drawn into its body, the pane group of a hero and the
//! grid beside it and the edge between them, the split, the pane header's crumbs and counts, a
//! node's activities, the canvas of a Protocol with no sources, and the banner at the canvas's
//! top.

use brightfield_keys::activity::SPLIT_CANVAS;
use brightfield_protocol::graph::AssetId;
use brightfield_workbench::behavior::NodeHeader;
use brightfield_workbench::subject::{ActivityChoice, Crumb};
use brightfield_workbench::{
    chrome, ItemId, PaneChrome, PaneKey, Request, Subject, Tone, Verb, Workspace,
};
use egui_tiles::Behavior;
use meridian_design::{semantic, spacing};

use crate::app::{ChartDoc, CHART};
use crate::data_grid::DATA;
use crate::design::Mode;
use crate::protocol::{ui_font, NodeView};
use crate::shelf::{Binding, ShelfChannels};

use super::grid_pane::{
    grid_pane_body, grid_pane_title, grid_rows_note, grid_trailing_room, hero_placements_for,
};
use super::shelf_host::{carve_shelf_band, hero_shelf_channels};
use super::{
    clear_selection_egui_key, consume_token, draw_inline_restricted_banner, CanvasHolds, ChartView,
    InlineRestrictedResult, MeridianApp, ModelDoc, ProtocolView, Restricted, CLEAR_SELECTION,
    EMPTY_CANVAS_WIDTH,
};

/// What the canvas of a Protocol with no sources says, `name` being the Protocol's.
pub(super) fn empty_canvas_words(name: &str) -> String {
    format!(
        "{name} has no sources yet. Drop a data file or a folder of them onto this window, or \
         choose one with Add source\u{2026}"
    )
}

// ---------------------------------------------------------------------------
// Drawing a region's occupant
// ---------------------------------------------------------------------------

/// What a pane's body is drawn with: where its tile is found, the theme and
/// the focus it draws in, and where what it asks for goes.
pub(super) struct PaneContext<'a> {
    /// The workspace the pane's tile is looked up in.
    pub(super) ws: &'a Workspace,
    /// The window's light or dark mode.
    pub(super) mode: Mode,
    /// The pane that holds the focus, when one does.
    pub(super) focused: Option<PaneKey>,
    /// Where the pane queues what it asks of the window.
    pub(super) requests: &'a mut Vec<Request>,
    /// Where the pane records the rect of an empty state's next step.
    pub(super) affordances: &'a mut Vec<(PaneKey, egui::Rect)>,
}

/// A [`PaneContext`] for a pane drawn with its frame, through [`PaneChrome`].
pub(super) struct PaneChromeContext<'a> {
    /// What the pane's body is drawn with.
    pub(super) pane: PaneContext<'a>,
    /// The tiles whose panes are drawn under a strip, and so draw no header
    /// band of their own.
    pub(super) headed: &'a std::collections::HashSet<egui_tiles::TileId>,
}

/// Draw one pane of the protocol document into `body`, through the same
/// [`PaneChrome`] a dock would have used.
///
/// A no-op for a pane this build's tree does not carry: the tile is what
/// `pane_ui` addresses its focus and its item context by, and a pane with no
/// tile has no address.
pub(super) fn draw_protocol_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    protocol: &mut ProtocolView,
    context: PaneChromeContext<'_>,
    item: ItemId,
) {
    let PaneChromeContext {
        pane:
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
        headed,
    } = context;
    let mut key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(body);
    let mut behavior = PaneChrome::new(
        &mut protocol.doc,
        &mut protocol.items,
        mode,
        focused,
        headed,
        requests,
        affordances,
    );
    let _ = behavior.pane_ui(&mut child, tile, &mut key);
}

/// [`draw_protocol_pane`] over the chart document.
pub(super) fn draw_chart_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    context: PaneChromeContext<'_>,
    item: ItemId,
) {
    let PaneChromeContext {
        pane:
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
        headed,
    } = context;
    let mut key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(body);
    let mut behavior = PaneChrome::new(
        &mut charts.doc,
        &mut charts.items,
        mode,
        focused,
        headed,
        requests,
        affordances,
    );
    let _ = behavior.pane_ui(&mut child, tile, &mut key);
}

/// [`draw_chart_pane`] for the canvas's one chart pane, whose header names
/// the node on the canvas: `head`'s crumbs, activities and size are folded
/// into the item's own subject, and what the header did is kept in `head`.
pub(super) fn draw_canvas_chart_pane(
    ui: &mut egui::Ui,
    body: egui::Rect,
    charts: &mut ChartView,
    context: PaneChromeContext<'_>,
    item: ItemId,
    head: &mut CanvasHeader<'_>,
    buttons: &super::grid_pane::HeaderButtons,
) -> super::grid_pane::HeaderButtonsDrawn {
    let PaneChromeContext {
        pane:
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
        headed,
    } = context;
    charts
        .doc
        .set_plot_placements(hero_placements_for(&charts.doc, true));
    let mut key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return super::grid_pane::HeaderButtonsDrawn::default();
    };
    // The pane draws its own sheet, which stops above a foot, so a foot needs one under it. Drawn
    // twice, a sheet's rounded corners come out a shade darker.
    if super::dashboard_page::foot_words(body, &charts.doc).is_some() {
        chrome::sheet(ui.painter(), body, mode);
    }
    let (inside, invite) = super::dashboard_page::carve_foot(ui, body, &charts.doc, mode);
    head.invite = invite;
    let mut node_header = head.header.clone();
    if node_header.claim.is_some() {
        node_header.trailing_reserve = super::grid_pane::claim_reserve(ui, buttons);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inside)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(inside);
    let mut behavior = PaneChrome::new(
        &mut charts.doc,
        &mut charts.items,
        mode,
        focused,
        headed,
        requests,
        affordances,
    )
    .with_node_header(key, node_header);
    let _ = behavior.pane_ui(&mut child, tile, &mut key);
    // The behaviour has already queued an activity the header was asked for.
    head.drawn = behavior.header_drawn().cloned();
    if buttons.is_empty() {
        return super::grid_pane::HeaderButtonsDrawn::default();
    }
    let Some(drawn) = head.drawn.as_ref() else {
        return super::grid_pane::HeaderButtonsDrawn::default();
    };
    let room =
        super::grid_pane::grid_trailing_room(header_row(body), drawn.leading_end(), drawn.switcher);
    super::grid_pane::draw_header_buttons(
        ui,
        room,
        buttons,
        (mode, super::grid_pane::HeaderReserves::NONE),
        requests,
    )
    .1
}

// ---------------------------------------------------------------------------
// The canvas's pane group: the map pane, and the grid pane beside it
// ---------------------------------------------------------------------------

/// The gap between two panes of the canvas's pane group, in logical points.
///
/// [`chrome::region_gap`], whole: each pane is a sheet of its own, and two
/// sheets stand the same gap apart whether a region's edge or the canvas's
/// split lies between them. The frame tone shows through it.
pub const CANVAS_PANE_GAP: f32 = chrome::region_gap();

/// The header the canvas's node pane draws, and what it did once drawn: the
/// node's crumbs, activities and size going in, the header's clicks and rects
/// coming out.
pub(super) struct CanvasHeader<'a> {
    /// What the header says of the node.
    pub(super) header: &'a NodeHeader,
    /// What it did, once the pane carrying it has drawn.
    pub(super) drawn: Option<chrome::HeaderDrawn>,
    /// What the pane's foot said, on a page where a drag on one chart filters
    /// another.
    pub(super) invite: Option<super::dashboard_page::InviteDrawn>,
}

impl CanvasHeader<'_> {
    /// Fold the node's header into `subject`.
    pub(super) fn apply(&self, subject: Subject) -> Subject {
        self.header.apply(subject)
    }

    /// Keep what the header did, and queue an activity it was asked for.
    pub(super) fn keep(&mut self, drawn: chrome::HeaderDrawn, requests: &mut Vec<Request>) {
        if let Some(verb) = drawn.activity {
            requests.push(Request::VerbByPointer(verb));
        }
        self.drawn = Some(drawn);
    }
}

/// What `split-canvas` says when the canvas holds nothing it can split: the
/// split pairs a chart with the rows it reads, and neither is on the canvas.
/// It is the sentence Split's declared need says, greyed on the palette and
/// the menus and said by a refused key.
pub const SPLIT_NEEDS: &str =
    "Split needs a chart and the table it reads. Open a chart of a table first.";

/// One pane of the canvas's pane group, as it was drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasPane {
    /// What the pane is, for a test and for a failure message: `"map"` and
    /// `"grid"` for the two the group lays out, `"grid"` again for the one
    /// pane a canvas holding a node's grid view draws instead.
    pub name: &'static str,
    /// The activity the pane shows: Chart for the hero, Grid for the rows.
    pub activity: crate::node_activity::NodeActivity,
    /// The pane's outer rect, in window-space logical points.
    pub rect: egui::Rect,
    /// The header band `pane_frame` drew at its head.
    pub header: egui::Rect,
    /// The content rect below that band and inside the pane's own inset — the
    /// box the picture is drawn in.
    pub body: egui::Rect,
}

/// What the canvas drew in one frame, as panes.
///
/// Two for the pane group a generated dashboard is drawn as, one for a canvas
/// holding a node's grid view, and empty for a canvas drawing one picture
/// through the item's own chrome — which is what a document that is one chart
/// gets. Recorded rather than declared: whether a pane drew a header band is a
/// fact about a frame, and a test that read it off the arrangement would be
/// asserting the declaration against itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasPanes {
    /// The panes, in the order the frame laid them out: for the group, the map
    /// pane then the grid pane beside it; for a node's grid view, the one pane
    /// holding it.
    pub panes: Vec<CanvasPane>,
    /// The note at the trailing end of the grid pane's header band — what it
    /// said and where it drew — on a frame where some column of the table was
    /// off screen. `None` on a frame where the grid fitted.
    pub rows_note: Option<(egui::Rect, String)>,
    /// The composed page's rect as it reached the screen, scroll included —
    /// what the map pane and the grid pane clip their share of.
    pub page: Option<egui::Rect>,
    /// What each pane's node header drew, in the order of [`Self::panes`],
    /// on a frame where the canvas was split: each pane of a split carries
    /// its own crumbs and switcher. Empty on any other frame, whose one node
    /// header is [`MeridianApp::pane_header`].
    pub headers: Vec<chrome::HeaderDrawn>,
}

impl CanvasPanes {
    /// One pane by name.
    #[must_use]
    pub fn pane(&self, name: &str) -> Option<&CanvasPane> {
        self.panes.iter().find(|p| p.name == name)
    }

    /// The pane showing `activity`, when one does.
    #[must_use]
    pub fn pane_showing(
        &self,
        activity: crate::node_activity::NodeActivity,
    ) -> Option<&CanvasPane> {
        self.panes.iter().find(|p| p.activity == activity)
    }
}

/// **The share of the canvas the hero pane takes on a fresh open**: half of
/// it, the grid pane taking the other half.
///
/// An even split because neither pane is the other's margin. The hero is the
/// picture the file is read through and the grid is the rows that picture is
/// of, and a reader moves between them rather than glancing at one — so the
/// opening state offers no opinion and the edge between them is draggable
/// from there.
///
/// The number itself is `brightfield_workbench`'s, the way [`CANVAS_PANE_GAP`]
/// is: the layout file's `canvas_split` needs it as its serde default and that
/// crate cannot see this one. One number, named on both sides of the boundary.
pub const EVEN_CANVAS_SPLIT: f32 = brightfield_workbench::persist::EVEN_CANVAS_SPLIT;

/// **The narrowest either canvas pane is dragged to**, in logical points.
///
/// Stated as the pane's own chrome plus a content width rather than as a round
/// number, so a change to the frame moves the floor with it: a pane's frame
/// takes [`chrome::pane_content_inset`] off each side, and `SPACE_9` is what
/// is left between them for the pane to draw in. Below this the grid pane's
/// header band has no room for its switch and the hero has none for a chart,
/// so the drag stops here rather than letting either pane be dragged shut —
/// a pane a reader cannot see is a pane they cannot drag back.
fn min_canvas_pane_width() -> f32 {
    2.0f32.mul_add(chrome::pane_content_inset(), spacing::SPACE_9)
}

/// **The split a drag to `edge_x` writes**, as the hero's share of the room
/// the pane gap leaves — the inverse of [`canvas_pane_rects`], clamped so
/// neither pane goes below [`min_canvas_pane_width`].
///
/// `edge_x` is the **centre of the gap**, which is where the grab zone is
/// centred and therefore where the pointer thinks the edge is; the hero's
/// width is that less half a gap. Taking it as the hero's right edge instead
/// would move the boundary half a point away from the pointer on the first
/// frame of every drag.
///
/// The floor is itself clamped to half the room, so a canvas narrower than two
/// floors still yields a split inside `0..1` rather than an inverted range for
/// `clamp` to panic on.
fn canvas_split_at(body: egui::Rect, edge_x: f32) -> f32 {
    let room = (body.width() - CANVAS_PANE_GAP).max(2.0);
    let floor = min_canvas_pane_width().min(room / 2.0);
    let hero = (edge_x - CANVAS_PANE_GAP / 2.0 - body.left()).clamp(floor, room - floor);
    hero / room
}

/// **The drag on the edge between the two canvas panes**, run after both panes
/// have drawn — the split to use from the next frame on.
///
/// Returns `split` unchanged on a frame nobody is dragging, so the caller
/// assigns unconditionally and a quiet frame writes back the number it was
/// given. That matters beyond tidiness: the split is in the layout file, and a
/// value that differed from itself frame to frame would mark the layout dirty
/// on every idle frame and rewrite the file for the rest of the session.
///
/// # Why the interaction is registered last
///
/// egui resolves overlapping interactions in favour of the widget registered
/// later, and the grab zone is [`egui::style::Interaction::resize_grab_radius_side`]
/// wide on each side of the gap's centre: wider than the gap, so it laps over
/// each pane's frame. Registered before the panes it would be the pane
/// contents that lapped over it. It does not reach either pane's *content*:
/// the frame takes [`chrome::pane_content_inset`] off each side, which is
/// wider than the radius, so a press that lands on a chart is a press on the
/// chart.
///
/// The same grab radius `egui_tiles` uses for the splitters in the rest of the
/// window, read off the style rather than typed, so this edge and the rail
/// beside it are grabbed from the same distance — which is the whole of what
/// "configurable like panes in other IDEs" asks for.
pub(super) fn drag_canvas_split(ui: &mut egui::Ui, body: egui::Rect, split: f32) -> f32 {
    let rects = canvas_pane_rects(body, split);
    let x = egui::lerp(rects.hero.right()..=rects.grid.left(), 0.5);
    let grab = ui.style().interaction.resize_grab_radius_side;
    let zone = egui::Rect::from_center_size(
        egui::pos2(x, body.center().y),
        egui::vec2(2.0 * grab, body.height()),
    );
    let response = ui.interact(zone, ui.id().with("canvas-split"), egui::Sense::drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if !response.dragged() {
        return split;
    }
    // The pointer's own position, not the accumulated delta: a delta
    // integrated frame by frame drifts away from the cursor as soon as the
    // clamp holds one end, and the edge then lags the pointer by however far
    // past the floor it was pushed.
    ui.ctx()
        .pointer_interact_pos()
        .map_or(split, |at| canvas_split_at(body, at.x))
}

/// The two outer rects of the canvas's pane group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasPaneRects {
    /// The hero pane: the canvas's leading share, at its full height.
    pub hero: egui::Rect,
    /// The grid pane: the rest of the canvas, at its full height.
    pub grid: egui::Rect,
}

/// **The pane group's two outer rects inside `body`** — the hero pane, then
/// the grid pane beside it, both at the canvas's full height, `split` of the
/// room between them going to the hero.
///
/// **The gap comes off the room before the share, not out of one pane.** The
/// two panes stand [`CANVAS_PANE_GAP`] apart, so an even split of `body`
/// itself would give the hero half of a width the grid pane cannot have; the
/// share is taken of what the gap leaves, which is what makes
/// [`EVEN_CANVAS_SPLIT`] draw two panes of the same width rather than two
/// within a gap of each other.
///
/// **Rounded to a whole logical point**, because this edge is a pane's own
/// side: a sheet's edge at a fractional x is antialiased across two device
/// columns at neither's full strength, and the pane beside it starts half a
/// pixel into the gap. `the_pane_group_clips_the_page_to_the_panes_it_is_drawn_in`
/// reads the gap back off a capture and holds every device pixel of it, a
/// pixel in from each sheet, to the frame's tone.
///
/// `split` is clamped so that each pane keeps at least a point of width: the
/// drag that writes it has its own floor, and this one is the arithmetic's,
/// so a body narrower than two panes' floors still yields two rects rather
/// than an inverted one.
#[must_use]
pub fn canvas_pane_rects(body: egui::Rect, split: f32) -> CanvasPaneRects {
    let room = (body.width() - CANVAS_PANE_GAP).max(2.0);
    let hero_width = (split * room).round().clamp(1.0, room - 1.0);
    let edge = body.left() + hero_width;
    let hero = egui::Rect::from_min_max(body.min, egui::pos2(edge, body.bottom()));
    let grid = egui::Rect::from_min_max(egui::pos2(edge + CANVAS_PANE_GAP, body.top()), body.max);
    CanvasPaneRects { hero, grid }
}

/// The map pane's title: the hero, the columns it draws, and for a map the
/// projection it draws them through.
///
/// A coordinate pair reads as the map it is; any other hero is named by its
/// own column, because the pane holds that one column's picture and the column
/// name is the shortest thing that distinguishes it from the tiles beside it.
///
/// **The projection is named here, in the pane's header, and nowhere over the
/// picture.** A plot's data area takes no chrome ink: the map's caption used to
/// be a chip painted inside it, and wherever a chip sits inside the data area
/// some file's points sit under it. The name joins the axes the header already
/// names, and the row count the chip also said is the status band's.
/// `no_chrome_ink_is_drawn_inside_the_heros_data_area` reads the drawn frame
/// for it.
///
/// **The title follows the mapping, not the tile the generator drew.**
/// `mapping` is what the hero's plot binds to x and y now, as the shelf band
/// reads it. While x holds the pair's longitude and y its latitude the pane is
/// the map; when a column the shelf put on either takes it off the pair, the
/// picture is a dot plot of the two columns, and the title says so: `Dot plot ·
/// latitude × median_income`, y before x as the map's title has them. With no
/// mapping read — no live spec — the title is the generator's tile's.
///
/// A chart with no tile column to name it by, such as a new scatter, is called
/// by `own`, the name it is or will be saved under, so its pane and the
/// Outline's heading do not call two measures a map
/// (`a_new_scatter_is_headed_by_its_own_name_and_not_map`). A picture with
/// neither, such as a shipped start, is called `Map`.
pub(crate) fn map_pane_title(
    hero: Option<&crate::one_step::ColumnFacts>,
    mapping: Option<&ShelfChannels>,
    own: Option<&str>,
) -> String {
    match hero {
        Some(facts) => match &facts.paired {
            Some(other) => match mapping.and_then(|m| off_the_pair(m, &facts.column, other)) {
                Some((y, x)) => format!("{DOT_PLOT} \u{b7} {y} \u{d7} {x}"),
                None => format!(
                    "Map \u{b7} {other} \u{d7} {} \u{b7} {}",
                    facts.column,
                    crate::chart_kinds::POINT_MAP_PROJECTION
                ),
            },
            None => facts.column.clone(),
        },
        None => own.map_or_else(|| "Map".to_string(), str::to_string),
    }
}

/// What a hero whose x and y are no longer the coordinate pair is called.
const DOT_PLOT: &str = "Dot plot";

/// **The hero pane's header**: [`map_pane_title`] over the spec drawn, ending
/// `as saved 14:02` while the Versions panel's cursor draws a saved version in
/// place of the chart, and `as closed unsaved 14:02` while it draws the chart a
/// window closed without saving, so the header does not name the picture as
/// the chart's own. `draft` is the draft the pane draws, whose name stands in
/// for a chart file that is not yet written.
pub(crate) fn hero_pane_title(
    doc: &ChartDoc,
    hero: Option<&crate::one_step::ColumnFacts>,
    draft: Option<&crate::draft::ChartDraft>,
) -> String {
    let own = draft.map(|d| d.name.clone()).or_else(|| {
        doc.spec_path
            .as_deref()
            .and_then(std::path::Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
    });
    let title = map_pane_title(hero, hero_shelf_channels(doc).as_ref(), own.as_deref());
    match doc.shown_version() {
        Some((_, at, kind)) => format!(
            "{title} \u{b7} as {} {}",
            crate::versions::as_words(kind),
            doc.versions().time_words(at)
        ),
        None => title,
    }
}

/// What a close without saving says, and keeps nothing, in a window with no
/// Protocol behind it: the chart file whose versions it would key is beside a
/// Protocol.
pub const NO_PROTOCOL_TO_KEEP_BESIDE: &str =
    "this window has no Protocol to keep the chart's versions beside";

/// What `mapping` puts on y and on x, as the pane names them, when it does not
/// hold the pair — `lon` on x and `lat` on y — and `None` while it does.
fn off_the_pair<'a>(
    mapping: &'a ShelfChannels,
    lon: &str,
    lat: &str,
) -> Option<(&'a str, &'a str)> {
    let named = |binding: &'a Binding| match binding {
        Binding::Column(name) => name.as_str(),
        Binding::Summary { column, .. } => column.as_deref().unwrap_or(crate::shelf::ROWS),
        Binding::Expression => crate::shelf::AN_EXPRESSION,
        Binding::Unset => "none",
    };
    let on_pair = matches!(&mapping.x, Binding::Column(x) if x == lon)
        && matches!(&mapping.y, Binding::Column(y) if y == lat);
    (!on_pair).then(|| (named(&mapping.y), named(&mapping.x)))
}

/// The width a pane header gives its activity switcher and its two margins.
const SWITCHER_ROOM: f32 = 140.0;

/// The most rows the chart's screen lists beneath the picture.
const MOST_ROWS_BENEATH: f32 = 6.0;

/// The fewest rows worth listing beneath the picture.
const FEWEST_ROWS_BENEATH: f32 = 2.0;

/// The share of the canvas the picture and its header keep, at the least,
/// over the rows beneath.
const PICTURE_SHARE: f32 = 0.6;

/// The least height the picture and its header keep over the rows beneath: on
/// a short window the shelf takes a large part of it, and a share alone would
/// leave the picture smaller than its rows.
const PICTURE_FLOOR: f32 = 380.0;

/// **The chart's sheet and the sheet of its rows beneath**, inside `body`.
///
/// The rows take what `MOST_ROWS_BENEATH` of them cost with their column
/// band and their foot, and fewer where that would leave the picture under
/// `PICTURE_SHARE` of the height or `PICTURE_FLOOR`. Where not even `FEWEST_ROWS_BENEATH`
/// fit, the chart has the whole of `body` and there is no second rect.
#[must_use]
pub fn rows_beneath_rects(body: egui::Rect) -> (egui::Rect, Option<egui::Rect>) {
    let band = crate::column_header::column_header_frame(
        crate::column_header::GridDensity::Compact,
        Mode::Light,
    )
    .extent();
    let fixed =
        2.0f32.mul_add(chrome::pane_content_inset(), band) + crate::grid_foot::FOOT_BAND_HEIGHT;
    let row = crate::data_grid::row_height();
    let picture = (PICTURE_SHARE * body.height()).max(PICTURE_FLOOR);
    let room = body.height() - picture - CANVAS_PANE_GAP;
    let rows = ((room - fixed) / row).floor().min(MOST_ROWS_BENEATH);
    if rows < FEWEST_ROWS_BENEATH {
        return (body, None);
    }
    let top = (body.bottom() - rows.mul_add(row, fixed)).round();
    (
        egui::Rect::from_min_max(body.min, egui::pos2(body.right(), top - CANVAS_PANE_GAP)),
        Some(egui::Rect::from_min_max(
            egui::pos2(body.left(), top),
            body.max,
        )),
    )
}

/// Where the canvas draws the rows of the table its chart reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowsPlace {
    /// Nowhere: the chart has the canvas.
    Nowhere,
    /// In a pane of their own beside the chart, the canvas being split.
    Beside,
    /// Beneath the picture, as part of the chart's screen.
    Beneath,
}

/// Draw the hero pane's chart or draft four-square inside `map_body`.
fn draw_hero_pane_body(
    ui: &mut egui::Ui,
    map_body: egui::Rect,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    item: ItemId,
) {
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    charts
        .doc
        .set_plot_placements(hero_placements_for(&charts.doc, true));
    let laid = if charts.doc.stacked_tiles().is_some_and(|tiles| tiles > 0) {
        let tile_width =
            f32::from(u16::try_from(crate::dashboard::COLUMN_TILE_WIDTH).unwrap_or(u16::MAX));
        let gutter = f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
        charts.doc.set_page_widths(map_body.width(), tile_width);
        egui::Rect::from_min_size(
            map_body.min,
            egui::vec2(map_body.width() + gutter + tile_width, map_body.height()),
        )
    } else {
        map_body
    };
    charts.doc.hero_pane = Some(map_body);
    // **A draft nothing was picked or put on draws the four-square** under its
    // shelf, in place of its empty plot. A column the shelf previews draws the
    // chart instead, so the preview is seen.
    let previewing = charts.doc.shelf_preview().is_some();
    match charts.four_square.as_mut().filter(|_| !previewing) {
        Some(square) => {
            charts.cell_picked = crate::four_square::draw(
                ui,
                map_body,
                square,
                &charts.four_square_worker,
                charts.doc.canvas_host(),
                mode,
            );
        }
        None => draw_chart_body(
            ui,
            laid,
            map_body,
            charts,
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            item,
        ),
    }
}

/// Clear transient chart-raster geometry on `doc` when drawing an unrun step's
/// preview so nothing from any background opening dashboard leaks into hit tests
/// or overlays.
pub(super) fn clear_live_chart_surface(doc: &mut ChartDoc) {
    doc.raster_rect = None;
    doc.gesture_ink = None;
    doc.hero_pane = None;
}

/// The canvas's pane group: where its two panes go, what they draw, and the
/// node header each carries.
pub(super) struct CanvasGroup<'a, 'h> {
    /// The rect the two panes share.
    pub(super) body: egui::Rect,
    /// The held table's column profiles.
    pub(super) table: &'a [brightfield_engine::ColumnProfile],
    /// The item the hero pane draws.
    pub(super) item: ItemId,
    /// The hero pane's share of the body, as [`canvas_pane_rects`] reads it.
    pub(super) split: f32,
    /// The node header the hero pane carries.
    pub(super) head: &'a mut CanvasHeader<'h>,
    /// The node header the grid pane carries, when it has one of its own.
    pub(super) grid_head: Option<&'a mut CanvasHeader<'h>>,
    /// The `New chart` and `Step back` buttons for the hero pane header.
    pub(super) buttons: &'a super::grid_pane::HeaderButtons,
}

/// Draw the canvas as a **pane group**: the hero pane, and the grid pane
/// beside it drawing the table.
///
/// # One page, drawn in one of the two panes
///
/// The tiles the emitted spec declares beside the hero are drawn nowhere: the
/// header band over the table states each column's distribution, and the
/// Columns tab describes each column. So the page composes its hero alone
/// ([`crate::pipeline::hero_placements`]), laid out at the hero pane's own
/// content width plus the gutter and a tile and clipped to the hero pane: the
/// spec still declares the column beside the hero, and a constrained `hconcat`
/// shares its box by the declared widths, so the page laid at the pane alone
/// would give the hero less than the pane. [`crate::app::ChartDoc::hero_pane`]
/// is the record of the pane's box, and a press outside it is over no page.
///
/// Skipped rather than removed from the spec, so the plots keep the indices
/// the tile columns describe them by.
///
/// # Why one composition and not two pictures
///
/// Every tile of a generated dashboard drives and reads one crossfilter
/// selection, and that selection lives in the one DuckDB session the one
/// composition holds. Two compositions would be two sessions and two
/// selections, so a brush on the map would stop reaching the histograms —
/// which is the thing the dashboard is for.
///
/// # What is vertical here
///
/// Nothing scrolls. The page is the hero and the hero is bounded to the pane
/// it is drawn in, so there is no reach to move and the wheel stays the
/// chart's own.
///
/// # The grid pane draws no part of the page
///
/// It draws the same DuckDB session read as rows — at the presenting plot's
/// `filterBy:` layer rather than at its ghost, and as a
/// [`RowsAudience::Reader`](brightfield_engine::RowsAudience::Reader) so that
/// the reading is self-excluded from no plot's contribution, which is what
/// makes a brush on the map narrow what it lists
/// (`the_grid_pane_lists_the_rows_the_brush_selects`). A pointer over it is
/// over no page, which is what [`crate::app::page_offset`] answers with
/// absence.
pub(super) fn draw_canvas_pane_group(
    ui: &mut egui::Ui,
    group: CanvasGroup<'_, '_>,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    rows: RowsPlace,
) -> (CanvasPanes, super::grid_pane::HeaderButtonsDrawn) {
    let grid_here = rows == RowsPlace::Beside;
    let CanvasGroup {
        body,
        table,
        item,
        split,
        head,
        grid_head,
        buttons,
    } = group;
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    // With the split closed the chart has the canvas's width, over its rows
    // where they are listed beneath it.
    let (map_rect, grid_rect, beneath) = match rows {
        RowsPlace::Beside => {
            let rects = canvas_pane_rects(body, split);
            (rects.hero, rects.grid, None)
        }
        RowsPlace::Beneath => {
            let (hero, beneath) = rows_beneath_rects(body);
            (hero, egui::Rect::NOTHING, beneath)
        }
        RowsPlace::Nowhere => (body, egui::Rect::NOTHING, None),
    };
    let hero = charts.doc.tile_columns().first().cloned();
    let mut map_subject = Subject::new(
        hero_pane_title(&charts.doc, hero.as_ref(), charts.draft.as_ref()),
        subject_icon(hero.as_ref()),
        brightfield_keys::BindingContext::Workspace,
    );
    let mut grid_subject = Subject::new(
        grid_pane_title(&charts.doc),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    let mut sb_reserve = super::grid_pane::header_buttons_width(ui, buttons);
    if !grid_here {
        // New chart keeps its place on a narrow window: a long title steps
        // down a size for it, and only a pane too narrow for the smaller title
        // too gives the title the room.
        let new_chart = super::grid_pane::new_chart_width(ui, buttons);
        let title = ui
            .painter()
            .layout_no_wrap(
                map_subject.title.clone(),
                ui_font(),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        if title + sb_reserve + new_chart + SWITCHER_ROOM <= map_rect.width() {
            sb_reserve += new_chart;
        }
    }
    if sb_reserve > 0.0 {
        let reserve_pts = sb_reserve.clamp(0.0, f32::from(u16::MAX)).ceil() as u16;
        if grid_here {
            // In split view the right-hand Grid header has no trailing size
            // note, so placing the buttons there keeps the Chart title
            // untruncated while giving them clean breathing room.
            grid_subject = grid_subject.with_trailing_reserve(reserve_pts);
        } else {
            map_subject = map_subject.with_trailing_reserve(reserve_pts);
        }
    }

    let mut map_subject = head.apply(map_subject);
    if map_subject.claim.is_some() && !grid_here {
        map_subject.trailing_reserve = super::grid_pane::claim_reserve(ui, buttons);
    }
    let (hero_body, hero_head) = pane_body_drawn(ui, map_rect, &map_subject, mode);
    let hero_leading_end = hero_head.leading_end();
    let hero_switcher = hero_head.switcher;
    let hero_size_note = hero_head.size_note.is_some() && hero_head.state_note.is_none();
    head.keep(hero_head, requests);
    let map_header = pane_header_of(map_rect, hero_body);
    let mut buttons_drawn = super::grid_pane::HeaderButtonsDrawn::default();
    let mut map_room = map_header;
    if !grid_here {
        map_room = grid_trailing_room(header_row(map_rect), hero_leading_end, hero_switcher);
        (map_room, buttons_drawn) = super::grid_pane::draw_header_buttons(
            ui,
            map_room,
            buttons,
            (mode, super::grid_pane::HeaderReserves::NONE),
            requests,
        );
    }
    let (map_inside, invite) = super::dashboard_page::carve_foot(ui, map_rect, &charts.doc, mode);
    head.invite = invite;
    let hero_body = if head.invite.is_some() {
        egui::Rect::from_min_max(
            hero_body.min,
            egui::pos2(
                hero_body.right(),
                map_inside.bottom() - chrome::pane_content_inset(),
            ),
        )
    } else {
        hero_body
    };
    let map_body = carve_shelf_band(ui, hero_body, charts, table, &map_subject.title, mode);
    let map_pane = CanvasPane {
        name: "map",
        activity: crate::node_activity::NodeActivity::Chart,
        rect: map_rect,
        header: map_header,
        body: map_body,
    };
    if !grid_here {
        draw_hero_pane_body(
            ui,
            map_body,
            charts,
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            item,
        );
        let mut panes = vec![map_pane];
        let mut rows_note = None;
        if let Some(rect) = beneath {
            let rows_body = rows_beneath_body(ui, rect, mode);
            draw_chart_body(
                ui,
                rows_body,
                rows_body,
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
            // How many of the columns the rows beneath show, beside the row
            // count in the one header the screen has. A claim has no row count
            // for it to follow.
            if map_subject.claim.is_none() {
                rows_note = grid_rows_note(ui, charts, map_room, hero_size_note, mode);
            }
            panes.push(CanvasPane {
                name: "rows",
                activity: crate::node_activity::NodeActivity::Grid,
                rect,
                header: egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 0.0)),
                body: rows_body,
            });
        }
        return (
            CanvasPanes {
                panes,
                rows_note,
                page: charts.doc.raster_rect,
                headers: Vec::new(),
            },
            buttons_drawn,
        );
    }

    // The grid: the same session read as rows rather than as marks, in the
    // pane beside the hero, under its own node header when the canvas is
    // split.
    let (grid_body, grid_right, grid_has_size_note, grid_switcher) =
        grid_pane_body(ui, grid_rect, grid_subject, grid_head, requests, mode);
    draw_hero_pane_body(
        ui,
        map_body,
        charts,
        PaneContext {
            ws,
            mode,
            focused,
            requests,
            affordances,
        },
        item,
    );
    draw_chart_body(
        ui,
        grid_body,
        grid_body,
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

    // What the grid could not fit, beside the row count in that pane's own
    // band. Read off the cells the table drew (this frame's) rather than off
    // the widths it was handed.
    let grid_header = pane_header_of(grid_rect, grid_body);
    let mut room = grid_trailing_room(grid_header, grid_right, grid_switcher);
    if !buttons_drawn.any() && !buttons.is_empty() {
        let keep = super::grid_pane::rows_note_reserve(ui, charts);
        let (rest, drawn) = super::grid_pane::draw_header_buttons(
            ui,
            room,
            buttons,
            (mode, super::grid_pane::HeaderReserves::rows_note(keep)),
            requests,
        );
        room = rest;
        buttons_drawn = drawn;
    }
    let rows_note = grid_rows_note(ui, charts, room, grid_has_size_note, mode);
    (
        CanvasPanes {
            panes: vec![
                map_pane,
                CanvasPane {
                    name: "grid",
                    activity: crate::node_activity::NodeActivity::Grid,
                    rect: grid_rect,
                    header: grid_header,
                    body: grid_body,
                },
            ],
            rows_note,
            page: charts.doc.raster_rect,
            headers: Vec::new(),
        },
        buttons_drawn,
    )
}

/// The sheet the rows beneath a chart stand on, and the box they are drawn
/// in: a sheet with no header band, since the chart's header above names both.
fn rows_beneath_body(ui: &egui::Ui, rect: egui::Rect, mode: Mode) -> egui::Rect {
    chrome::sheet(ui.painter(), rect, mode);
    rect.shrink(chrome::pane_content_inset())
}

/// Inputs for drawing a live standalone chart split beside its rows.
pub(super) struct StandaloneSplit<'a, 'b> {
    pub(super) body: egui::Rect,
    pub(super) item: ItemId,
    pub(super) split: f32,
    pub(super) head: &'a mut CanvasHeader<'b>,
    pub(super) buttons: &'a super::grid_pane::HeaderButtons,
}

/// Draw a live standalone chart split beside its rows: the chart pane in the
/// leading half through `draw_canvas_chart_pane`, and `DATA` in the trailing
/// half through `grid_pane_body` and `draw_chart_body`.
pub(super) fn draw_canvas_standalone_split(
    ui: &mut egui::Ui,
    spec: StandaloneSplit<'_, '_>,
    charts: &mut ChartView,
    context: PaneChromeContext<'_>,
) -> (CanvasPanes, super::grid_pane::HeaderButtonsDrawn) {
    let StandaloneSplit {
        body,
        item,
        split,
        head,
        buttons,
    } = spec;
    let PaneChromeContext {
        pane:
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
        headed,
    } = context;
    let rects = canvas_pane_rects(body, split);
    let buttons_drawn = draw_canvas_chart_pane(
        ui,
        rects.hero,
        charts,
        PaneChromeContext {
            pane: PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            headed,
        },
        item,
        head,
        buttons,
    );
    let mut chart_header = header_row(rects.hero);
    if let Some(claim) = head.drawn.as_ref().and_then(|drawn| drawn.claim.as_ref()) {
        chart_header.max.y = claim.bottom;
    }
    let chart_body = egui::Rect::from_min_max(
        egui::pos2(rects.hero.left(), chart_header.bottom()),
        rects.hero.max,
    );

    let grid_subject = Subject::new(
        grid_pane_title(&charts.doc),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    );
    let (grid_body, grid_right, grid_has_size_note, grid_switcher) =
        grid_pane_body(ui, rects.grid, grid_subject, None, requests, mode);
    draw_chart_body(
        ui,
        grid_body,
        grid_body,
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
    let grid_header = pane_header_of(rects.grid, grid_body);
    let room = grid_trailing_room(grid_header, grid_right, grid_switcher);
    let rows_note = grid_rows_note(ui, charts, room, grid_has_size_note, mode);
    (
        CanvasPanes {
            panes: vec![
                CanvasPane {
                    name: "map",
                    activity: crate::node_activity::NodeActivity::Chart,
                    rect: rects.hero,
                    header: chart_header,
                    body: chart_body,
                },
                CanvasPane {
                    name: "grid",
                    activity: crate::node_activity::NodeActivity::Grid,
                    rect: rects.grid,
                    header: grid_header,
                    body: grid_body,
                },
            ],
            rows_note,
            page: charts.doc.raster_rect,
            headers: Vec::new(),
        },
        buttons_drawn,
    )
}

/// **One pane's frame, the content rect it leaves, and what its header did** —
/// the pane group's two panes, in either arrangement, are drawn through this
/// one call, so a pane cannot acquire a frame the others do not have.
pub(super) fn pane_body_drawn(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    subject: &Subject,
    mode: Mode,
) -> (egui::Rect, chrome::HeaderDrawn) {
    let mut pane = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let (body, drawn) = chrome::pane_frame_drawn(&mut pane, subject, true, mode);
    (body.max_rect(), drawn)
}

/// The row of `pane`'s header its controls stand in: the whole of a header
/// that is one row, and the first of one that leads with a claim.
fn header_row(pane: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        pane.min,
        egui::vec2(pane.width(), chrome::header_band_height()),
    )
}

/// The header band a pane actually drew, derived from the content rect
/// [`brightfield_workbench::chrome::pane_frame`] handed back rather than from
/// the height it would have used.
///
/// A pane drawn with `header: false` has a content rect that starts one inset
/// below its own top, so this comes out zero-high and a test counting bands
/// sees the band that is not there. Deriving it from `header_band_height`
/// instead would report a band whatever was drawn.
pub(super) fn pane_header_of(rect: egui::Rect, body: egui::Rect) -> egui::Rect {
    let bottom = (body.top() - chrome::pane_content_inset()).clamp(rect.top(), rect.bottom());
    egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), bottom))
}

/// The icon the map pane's header carries: the point-map kind's own for a
/// coordinate pair, and the histogram's otherwise.
pub(super) fn subject_icon(
    hero: Option<&crate::one_step::ColumnFacts>,
) -> brightfield_workbench::subject::Icon {
    match hero.and_then(|f| f.paired.as_ref()) {
        Some(_) => brightfield_workbench::subject::Icon("map-pin"),
        None => brightfield_workbench::subject::Icon("chart-bar"),
    }
}

/// The canvas of a Protocol with no sources, into the whole of `ui`: `said`, how to add one,
/// over Add source…, in the window's theme. Answers whether Add source… was clicked.
pub(super) fn draw_empty_canvas(ui: &mut egui::Ui, said: &str, mode: Mode) -> bool {
    let sem = semantic(mode.is_dark());
    let mut add = false;
    ui.vertical_centered(|ui| {
        ui.add_space(spacing::SECTION_GAP);
        ui.set_max_width(EMPTY_CANVAS_WIDTH.min(ui.available_width()));
        ui.label(
            egui::RichText::new(said)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
        ui.add_space(spacing::CONTROL_GAP);
        add = ui
            .button(egui::RichText::new("Add source\u{2026}").font(ui_font()))
            .clicked();
    });
    add
}

/// [`draw_chart_pane`] **without the frame** — the body of a pane whose frame
/// somebody else has already drawn.
///
/// The canvas's pane group draws two frames and one picture across both, so
/// the picture cannot come through `PaneChrome::pane_ui`: that would fill and
/// inset a third rect over the two panes and the page would no longer land on
/// their content rects. `laid` is the box the item lays out in — the union,
/// moved by the scroll — and `clip` is what it may paint inside.
pub(super) fn draw_chart_body(
    ui: &mut egui::Ui,
    laid: egui::Rect,
    clip: egui::Rect,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    item: ItemId,
) {
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let key = PaneKey::new(item);
    let Some(tile) = ws.tile_of(key) else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(laid)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(clip);
    let ChartView { doc, items, .. } = charts;
    let Some(pane) = items.get_mut(&key) else {
        chrome::orphan_pane(&mut child, key, mode);
        return;
    };
    let subject = pane.subject(&*doc);
    if let Some(empty) = &subject.empty_state {
        let drawn = chrome::empty_state(&mut child, empty, mode);
        if let Some(rect) = drawn.affordance {
            affordances.push((key, rect));
        }
        match drawn.activated {
            Some(brightfield_workbench::subject::Action::Verb(verb)) => {
                requests.push(Request::VerbByPointer(verb));
            }
            Some(brightfield_workbench::subject::Action::Open(id)) => {
                requests.push(Request::Open(id));
            }
            None => {}
        }
    } else {
        let mut cx =
            brightfield_workbench::ItemCtx::new(mode, key, tile, focused == Some(key), requests);
        pane.ui(doc, &mut child, &mut cx);
    }
}

/// The key an activity's switcher option names on hover, rendered for this
/// platform: the verb's first binding, when that binding acts wherever the
/// window's focus is. Every activity key is global, so a binding that is not
/// would be a key the header could name while it does not act, and none is
/// named.
fn activity_keycap(verb: &'static str) -> Option<String> {
    let registry = brightfield_keys::registry();
    let entry = registry.iter().find(|entry| entry.longname == verb)?;
    let binding = entry.binding_specs.first()?;
    (binding.context == brightfield_keys::BindingContext::Global).then(|| {
        brightfield_keys::keys_label(binding.keystrokes, brightfield_keys::KeyPlatform::host())
    })
}

/// The **graph** canvas's head band: what is on the canvas at its left, with
/// the graph's own counts beside it where they fit.
///
/// One caller, and that is the whole of the change this is: the canvas showing
/// a chart draws no band, because each pane of its group carries its own
/// header, which names its node. The graph canvas is
/// one pane drawing a DAG, so this is the only thing on screen naming what is
/// on it.
///
/// It carried a projection toggle until the arrangement came down to one
/// projection. A control between one reading and no other is a control a reader
/// has to work out the state of, and with the band gone from the chart canvas
/// there is nowhere on that surface for one to be drawn —
/// `the_canvas_declares_one_projection_and_draws_no_head_band` in
/// `tests/arrangement.rs` reads both halves off a laid-out frame.
pub(super) fn canvas_head(
    ui: &mut egui::Ui,
    head: egui::Rect,
    name: &str,
    counts: Option<&str>,
    mode: Mode,
) {
    // The band is the head of the canvas's sheet, which the caller has
    // painted, so it takes no fill of its own.
    let sem = semantic(mode.is_dark());
    let room = (head.width() - 2.0 * spacing::SPACE_4).max(0.0);
    let primary = chrome::colour(sem.text.primary);
    let title = egui::WidgetText::from(
        egui::RichText::new(name)
            .font(chrome::screen_title_font(ui))
            .color(primary),
    )
    .into_galley(ui, Some(egui::TextWrapMode::Truncate), room, ui_font());
    let title_end = head.left() + spacing::SPACE_4 + title.size().x;
    ui.painter().galley(
        egui::pos2(
            head.left() + spacing::SPACE_4,
            head.center().y - title.size().y / 2.0,
        ),
        title,
        primary,
    );
    // The counts are the quiet half of the line, and go before the title is cut.
    if let Some(counts) = counts {
        let muted = chrome::colour(sem.text.muted);
        let galley = ui
            .painter()
            .layout_no_wrap(counts.to_owned(), ui_font(), muted);
        let left = title_end + spacing::SPACE_5;
        if left + galley.size().x <= head.right() - spacing::SPACE_4 {
            ui.painter().galley(
                egui::pos2(left, head.center().y - galley.size().y / 2.0),
                galley,
                muted,
            );
        }
    }
}

/// The frame for an inline condition banner at the top of the canvas: matches
/// `meridian_egui::Callout`'s step-2 tone wash, 1px role border, panel corner, and no shadow.
pub(crate) fn canvas_condition_frame(
    ui: &egui::Ui,
    tone: meridian_egui::CalloutTone,
) -> egui::Frame {
    use meridian_design::scales::{AMBER_DARK, AMBER_LIGHT, BLUE_DARK, BLUE_LIGHT};
    use meridian_design::Role;
    use meridian_egui::MeridianUi as _;

    let dark = ui.visuals().dark_mode;
    let sem = semantic(dark);
    let t = ui.tokens();
    let (fill, border) = match tone {
        meridian_egui::CalloutTone::Info => (
            if dark { BLUE_DARK[1] } else { BLUE_LIGHT[1] },
            sem.role(Role::Info).border.base,
        ),
        meridian_egui::CalloutTone::Warning => (
            if dark { AMBER_DARK[1] } else { AMBER_LIGHT[1] },
            sem.role(Role::Warning).border.base,
        ),
    };
    egui::Frame::new()
        .fill(chrome::colour(fill))
        .stroke(egui::Stroke::new(
            meridian_design::control::HAIRLINE,
            chrome::colour(border),
        ))
        .corner_radius(t.radius_panel)
        .inner_margin(egui::Margin::symmetric(t.space[5] as i8, t.space[4] as i8))
        .outer_margin(egui::Margin::symmetric(t.space[4] as i8, t.space[3] as i8))
        .shadow(egui::epaint::Shadow::NONE)
}

/// Draw the missing-packs calm banner inline at the top of the canvas, clear of the window's
/// chrome.
fn draw_inline_missing_packs_banner(
    ui: &mut egui::Ui,
    packs: &[crate::assets::PreflightPack],
    secrets: &[String],
    refused: Option<&str>,
) -> Option<crate::asset_confirm::BannerAction> {
    canvas_condition_frame(ui, meridian_egui::CalloutTone::Info)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            crate::asset_confirm::banner_ui(ui, packs, secrets, refused)
        })
        .inner
}

/// What the canvas banner names over a trusted Protocol: the large packs it lacks, the unsupplied
/// secrets, and why Run is greyed, when it is.
pub(super) type CanvasNeeds = (
    Vec<crate::assets::PreflightPack>,
    Vec<String>,
    Option<String>,
);

/// Draw either the restricted-Protocol banner or the banner naming missing packs and secrets
/// (one band for both) inline at the top of `CentralPanel`, handing the remaining canvas rect to
/// `body`. When neither banner is active, `body` draws directly into `ui` with no wrapper.
pub(super) fn with_canvas_banner(
    ui: &mut egui::Ui,
    restricted: Option<&Restricted>,
    missing_packs: Option<&CanvasNeeds>,
    restricted_out: &mut InlineRestrictedResult,
    missing_out: &mut Option<crate::asset_confirm::BannerAction>,
    body: impl FnOnce(&mut egui::Ui),
) {
    let drew = if let Some(restricted) = restricted {
        *restricted_out = draw_inline_restricted_banner(ui, restricted);
        true
    } else if let Some((packs, secrets, refused)) = missing_packs {
        *missing_out = draw_inline_missing_packs_banner(ui, packs, secrets, refused.as_deref());
        true
    } else {
        false
    };
    if drew {
        let remaining = ui.available_rect_before_wrap();
        ui.scope_builder(egui::UiBuilder::new().max_rect(remaining), body);
    } else {
        body(ui);
    }
}

impl MeridianApp {
    /// What the canvas over the waiting model pane is showing: a step by its name, the moved-to
    /// derived step table when viewing a ran step over a model table, otherwise the model's
    /// `in_grid` label.
    fn model_grid_showing_label(&self) -> Option<String> {
        let showing = self.model.as_ref().and_then(|m| m.in_grid.clone())?;
        if let CanvasHolds::Step { step } = &self.canvas_holds {
            return Some(step.clone());
        }
        if self.holds_a_moved_node() {
            if let Some(node) = self.protocol.doc.model.table() {
                let label = self.protocol.doc.model.label_of(node).unwrap_or(node);
                return Some(format!("Table {label}"));
            }
        }
        Some(showing)
    }

    /// Where the subject sits, most general first: what the window's title
    /// and the graph canvas's head name it by.
    ///
    /// One arm per [`CanvasHolds`] — a bool cannot tell `View` from `Chart`,
    /// and the two read differently: a view of a node names the file that fed
    /// it, the step, the node and the view (`ProtocolModel::view_crumbs`); a
    /// dashboard names the table's file, step and name, then itself as the
    /// node (`ProtocolModel::dashboard_crumbs`); the graph names itself, and the
    /// graph canvas head's counts (`Self::header_counts`) say the rest; a
    /// chart has no drill state, so its crumb line is the window's title,
    /// which is also the fallback for a view whose node the graph no longer
    /// knows.
    pub(super) fn crumb_line(&self) -> Vec<String> {
        // The model's rows open in the grid: the model, then what the grid holds (preferring the
        // moved-to derived step table's label when viewing a ran step over a model table).
        if let Some(showing) = self.model_grid_showing_label() {
            return vec!["Model".to_string(), showing];
        }
        if let CanvasHolds::Report { node } = self.canvas_holds() {
            return self.report_crumbs(node);
        }
        // A Protocol's panel open from its tile: the Protocol, then the panel.
        if matches!(self.canvas_holds(), CanvasHolds::Chart) {
            if let Some(tiles) = &self.tiles {
                let protocol = format!("Protocol \u{b7} {}", tiles.name());
                let open = tiles.panels().and_then(|panels| {
                    let tile = panels.tiles.get(tiles.selected()?)?;
                    Some(crate::panel_tiles::panel_name(&tile.file))
                });
                return match open {
                    Some(panel) => vec![protocol, panel],
                    None => vec![protocol],
                };
            }
        }
        match self.canvas_holds() {
            CanvasHolds::Graph => vec!["Protocol".to_string()],
            CanvasHolds::View { node, view } => self
                .protocol
                .doc
                .model
                .view_crumbs(node, *view)
                .unwrap_or_else(|| vec![self.subject_title()]),
            CanvasHolds::Dashboard { node, .. } => self
                .protocol
                .doc
                .model
                .dashboard_crumbs(node)
                .unwrap_or_else(|| vec![self.subject_title()]),
            // A draft names the table it reads, then itself.
            CanvasHolds::Draft { table } => self.draft_crumbs(table),
            CanvasHolds::Report { node } => self.report_crumbs(node),
            CanvasHolds::Step { step } => vec!["Protocol".to_string(), step.clone()],
            CanvasHolds::Chart => vec![self.subject_title()],
        }
    }

    fn report_crumbs(&self, node: &brightfield_protocol::graph::AssetId) -> Vec<String> {
        let protocol = if let Some(tiles) = &self.tiles {
            format!("Protocol \u{b7} {}", tiles.name())
        } else {
            format!("Protocol \u{b7} {}", self.protocol.doc.model.protocol)
        };
        vec![
            protocol,
            self.protocol.doc.model.node_label(node).to_string(),
        ]
    }

    /// The crumbs the canvas's pane header names its node with, most general
    /// first: the step that made the node, then the node (`rank › ranking`).
    ///
    /// A Protocol's panel open from its tile reads the Protocol, then the
    /// panel; the model's rows open in the grid read the model, then what the
    /// grid holds. In both the first crumb is the way back, as a link. The
    /// graph and the tiles draw no pane header, so they have no crumbs here:
    /// the graph's head names it and [`Self::header_counts`] says the rest.
    pub(super) fn header_crumb_line(&self) -> Vec<Crumb> {
        self.header_crumb_line_for(&self.canvas_holds)
    }

    /// [`Self::header_crumb_line`] for a pane holding `holds`.
    fn header_crumb_line_for(&self, holds: &CanvasHolds) -> Vec<Crumb> {
        if let Some(showing) = self.model_grid_showing_label() {
            return vec![
                Crumb::new("Model").linked("Back to the model"),
                Crumb::new(showing),
            ];
        }
        if let CanvasHolds::Report { node } = holds {
            return self
                .report_crumbs(node)
                .into_iter()
                .map(Crumb::new)
                .collect();
        }
        if matches!(holds, CanvasHolds::Chart) {
            if let Some(tiles) = &self.tiles {
                let open = tiles.panels().and_then(|panels| {
                    let tile = panels.tiles.get(tiles.selected()?)?;
                    Some(crate::panel_tiles::panel_name(&tile.file))
                });
                return match open {
                    Some(panel) => vec![
                        Crumb::new(format!("Protocol \u{b7} {}", tiles.name()))
                            .linked("Back to the gallery"),
                        Crumb::new(panel),
                    ],
                    None => Vec::new(),
                };
            }
        }
        let model = &self.protocol.doc.model;
        let labels = match holds {
            CanvasHolds::Graph => Vec::new(),
            CanvasHolds::View { node, .. } => model
                .header_crumbs(node)
                .unwrap_or_else(|| vec![self.subject_title()]),
            CanvasHolds::Dashboard { node, .. } => model
                .header_crumbs(node)
                .unwrap_or_else(|| vec![self.subject_title()]),
            CanvasHolds::Report { node } => self.report_crumbs(node),
            CanvasHolds::Draft { table } => self.draft_crumbs(table),
            CanvasHolds::Step { step } => vec!["Protocol".to_string(), step.clone()],
            CanvasHolds::Chart => vec![self.subject_title()],
        };
        labels.into_iter().map(Crumb::new).collect()
    }

    /// The labels of the crumbs the canvas's pane header draws — a test hook,
    /// for the reason [`Self::spine_rows`] is. A test proving what the header
    /// painted reads the galleys inside [`Self::pane_header`]'s rects.
    #[must_use]
    pub fn header_crumbs(&self) -> Vec<String> {
        self.header_crumb_line()
            .into_iter()
            .map(|crumb| crumb.label)
            .collect()
    }

    /// The graph's own counts, which its head draws beside its title while
    /// the graph holds the canvas — `None` on a view of a node or a chart,
    /// whose pane header ends with the node's kind and size instead.
    #[must_use]
    pub fn header_counts(&self) -> Option<String> {
        self.graph_on_canvas()
            .then(|| self.protocol.doc.model.graph_counts())
    }

    /// What the canvas's pane header says of the node on the canvas: its
    /// crumbs, its activities with the one shown, and its kind and size.
    #[must_use]
    pub fn canvas_header(&self) -> NodeHeader {
        self.canvas_header_for(&self.canvas_holds)
    }

    /// What the pane header of a canvas pane holding `holds` says of its node:
    /// [`Self::canvas_header`] for the pane with focus, and for the other half
    /// of a split, its own.
    #[must_use]
    pub fn canvas_header_for(&self, holds: &CanvasHolds) -> NodeHeader {
        let breadcrumb = self.header_crumb_line_for(holds);
        let shown = if self.model.as_deref().is_some_and(ModelDoc::shown) {
            Some(crate::node_activity::NodeActivity::Model)
        } else {
            match holds {
                CanvasHolds::View {
                    view: NodeView::Grid,
                    ..
                } => Some(crate::node_activity::NodeActivity::Grid),
                CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } => {
                    Some(crate::node_activity::NodeActivity::Chart)
                }
                CanvasHolds::Graph
                | CanvasHolds::Chart
                | CanvasHolds::Report { .. }
                | CanvasHolds::Step { .. } => None,
            }
        };
        let offers = crate::node_activity::offers(self);
        let activities = shown
            .and_then(|shown| offers.iter().position(|offer| offer.activity == shown))
            .map(|selected| {
                let choices = offers
                    .iter()
                    .map(|offer| ActivityChoice {
                        label: offer.activity.label(),
                        verb: Verb::new(offer.verb),
                        keystroke: activity_keycap(offer.verb),
                        unavailable: offer.unavailable.clone(),
                    })
                    .collect();
                (choices, selected)
            });
        let held_rows = self.charts.doc.composed.rows.map(|rows| rows.total);
        let model = &self.protocol.doc.model;
        let size_note = match holds {
            CanvasHolds::View { node, .. } | CanvasHolds::Dashboard { node, .. }
                if !self.model_behind_grid()
                    || (matches!(holds, CanvasHolds::Dashboard { .. }) && self.rows_beneath()) =>
            {
                // A chart with its rows beneath says how many it reads.
                match holds {
                    CanvasHolds::Dashboard { table, .. } if self.rows_beneath() => {
                        model.size_note(table, held_rows)
                    }
                    _ => model.size_note(node, held_rows),
                }
            }
            CanvasHolds::Draft { table } if self.rows_beneath() => {
                model.size_note(table, held_rows)
            }
            _ => None,
        };
        let is_ran_step_grid = matches!(
            holds,
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } if !self.model_behind_grid()
                && self.charts.doc.grid_preview().is_none()
                && (self.holds_ran_node(node)
                    || (model.source().is_some_and(|s| s.through_arc)
                        && model.table() == Some(node)))
        );
        let state_note = match holds {
            CanvasHolds::View { node, .. }
            | CanvasHolds::Dashboard { table: node, .. }
            | CanvasHolds::Draft { table: node }
                if !self.model_behind_grid() =>
            {
                let stale = model.node_stale_state(node);
                let ran_time = is_ran_step_grid.then(|| self.recorded_run_time()).flatten();
                match (stale, ran_time) {
                    (Some(state), Some((when, _))) => {
                        Some((format!("{} \u{b7} {when}", state.label()), state.tone()))
                    }
                    (Some(state), None) => Some((state.label().to_string(), state.tone())),
                    (None, Some((when, age))) => {
                        Some((format!("{when} \u{b7} {age}"), Tone::Neutral))
                    }
                    (None, None) => None,
                }
            }
            _ => None,
        };
        let claim = self.claim_for(holds);
        // The crumbs say which version is on show, and a claim stands in their
        // place, so the note beside it says so.
        let shown_version = self.charts.doc.shown_version().filter(|_| claim.is_some());
        let state_note = match shown_version {
            Some((_, at, kind)) => Some((
                format!(
                    "as {} {}",
                    crate::versions::as_words(kind),
                    self.charts.doc.versions().time_words(at)
                ),
                Tone::Neutral,
            )),
            None => state_note,
        };
        NodeHeader {
            breadcrumb,
            activities,
            size_note,
            state_note,
            titled: matches!(holds, CanvasHolds::Dashboard { .. }),
            claim,
            trailing_reserve: 0,
        }
    }

    /// What the canvas's pane header did on the last frame this window drew:
    /// where each crumb, the switcher and the size note landed. `None` on a
    /// frame whose canvas drew no node's header (the graph, the tiles).
    #[must_use]
    pub fn pane_header(&self) -> Option<&chrome::HeaderDrawn> {
        self.pane_header.as_ref()
    }

    /// What the canvas's foot said on the last frame, on a page where a drag on
    /// one chart filters another. `None` on any other canvas.
    #[must_use]
    pub fn drag_invite(&self) -> Option<&super::dashboard_page::InviteDrawn> {
        self.drag_invite.as_ref()
    }

    /// The content box the DAG canvas pane was handed by the last frame this
    /// window drew, or `None` if it has not drawn one.
    #[must_use]
    pub fn canvas_viewport(&self) -> Option<egui::Rect> {
        self.protocol.doc.viewport
    }

    /// How large the canvas draws the Protocol's graph, `1.0` being full size.
    #[must_use]
    pub fn graph_scale(&self) -> f32 {
        self.protocol.doc.graph_scale()
    }

    /// **Where the edge between the hero pane and the grid pane stands**, as
    /// the hero's share of the room between them — [`EVEN_CANVAS_SPLIT`] on a
    /// fresh open.
    #[must_use]
    pub const fn canvas_split(&self) -> f32 {
        self.canvas_split
    }

    /// What the canvas's pane group drew in the last frame — the panes, their
    /// header bands and their content rects.
    ///
    /// Empty on a frame the canvas drew one pane, which is every frame whose
    /// document is one picture rather than a generated dashboard.
    #[must_use]
    pub const fn canvas_panes(&self) -> &CanvasPanes {
        &self.canvas_panes
    }

    /// **The view chips the DAG canvas drew in the last frame**, in screen
    /// coordinates — which view of which node, and where a pointer has to go to
    /// hit it.
    ///
    /// Empty on every frame the canvas did not draw the graph, and on a graph
    /// whose nodes declare no views. Read off the frame for the reason
    /// [`Self::spine_rows`] is; what it is *not* is evidence that the raster
    /// painted a chip there, which is the render crate's own
    /// `the_table_node_carries_a_chip_per_view` to say.
    #[must_use]
    pub fn canvas_chips(&self) -> &[crate::protocol::CanvasChipDrawn] {
        &self.protocol.doc.canvas_chips
    }

    /// Which of the canvas's projections is showing — an index into the
    /// declared projections.
    #[must_use]
    pub const fn projection(&self) -> usize {
        self.projection
    }

    /// Switch the node in focus to an activity if one of the activity verbs'
    /// keystrokes is down this frame. Gated exactly as [`Self::home_key`] is.
    /// A key whose activity cannot be taken says why in a toast, as a menu
    /// command does.
    pub(super) fn activity_keys(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        for (token, longname) in self.activity_bindings {
            if token.is_some_and(|t| consume_token(ctx, t)) && !self.refuse_key(ctx, longname) {
                self.answered(longname);
                self.perform_activity(ctx, longname);
            }
        }
    }

    /// **The node whose activities the window offers**: the model step while
    /// the model pane holds the canvas, the node a grid lists, the chart on
    /// the canvas with the table it reads, or, over the graph, the node
    /// selected there: a viewable node, or a chart with the table it reads.
    /// `None` on the front door and for a chart with no Protocol behind it.
    #[must_use]
    pub fn node_in_focus(&self) -> Option<crate::node_activity::FocusedNode> {
        use crate::node_activity::FocusedNode;
        if self.front_door_is_live() {
            return None;
        }
        if self.model.as_deref().is_some_and(ModelDoc::shown) {
            return Some(FocusedNode::Model);
        }
        let model = &self.protocol.doc.model;
        match &self.canvas_holds {
            // Over a draft, Grid, Chart and New chart act on the table it reads.
            CanvasHolds::View { node, .. } | CanvasHolds::Draft { table: node } => {
                Some(FocusedNode::Table(node.clone()))
            }
            CanvasHolds::Dashboard { node, table } => Some(FocusedNode::Chart {
                node: node.clone(),
                table: table.clone(),
            }),
            CanvasHolds::Graph => {
                let node = model.selected()?;
                if model.is_viewable(node) {
                    return Some(FocusedNode::Table(node.clone()));
                }
                // The held chart reads the held table, whichever of its
                // tables the graph lists first.
                let table = if model.held_chart() == Some(node) {
                    model.table()?
                } else {
                    model.table_read_by(node)?
                };
                Some(FocusedNode::Chart {
                    node: node.clone(),
                    table: table.clone(),
                })
            }
            CanvasHolds::Chart if self.tiles.is_some() => {
                self.panel_focus_table().map(FocusedNode::Table)
            }
            CanvasHolds::Step { step } => self.step_active_output(step).map(FocusedNode::Table),
            CanvasHolds::Chart | CanvasHolds::Report { .. } => None,
        }
    }

    /// Active tabular output for `step`: the selected output tab when still
    /// valid for `step`, else the first tabular output written by `step`.
    #[must_use]
    pub fn step_active_output(&self, step: &str) -> Option<AssetId> {
        let outputs = self.protocol.doc.model.step_tabular_outputs(step);
        if let Some((picked_step, picked_id)) = &self.step_output_pick {
            if picked_step == step && outputs.contains(picked_id) {
                return Some(picked_id.clone());
            }
        }
        outputs.into_iter().next()
    }

    /// The primary viewable table of a panel-tile Protocol while its panel or
    /// tile gallery holds the canvas: the first table the open panel's marks
    /// read when a panel tile is open, else the viewable table currently
    /// selected in the Spine. Returns `None` on the panel gallery when no
    /// viewable table is selected so row commands do not act on a hidden table.
    fn panel_focus_table(&self) -> Option<AssetId> {
        let model = &self.protocol.doc.model;
        if self
            .tiles
            .as_ref()
            .and_then(crate::panel_tiles::PanelTiles::selected)
            .is_some()
        {
            let tables = model.tables();
            for name in &self.charts.doc.protocol_tables {
                if let Some((id, _, _)) = tables.iter().find(|(id, label, _)| {
                    label.eq_ignore_ascii_case(name) && model.is_viewable(id)
                }) {
                    return Some(id.clone());
                }
            }
        }
        model.selected().filter(|id| model.is_viewable(id)).cloned()
    }

    /// **The chart the window can draw for `table`**: of the charts that read
    /// it ([`crate::protocol::ProtocolModel::charts_reading`]), the one the chart document
    /// holds. The window holds one table's rows and one chart, so that is the
    /// held table's dashboard, and no other table has one to show.
    #[must_use]
    pub fn chart_reading(&self, table: &AssetId) -> Option<AssetId> {
        let model = &self.protocol.doc.model;
        let held = model.held_chart()?;
        (model.table() == Some(table) && model.charts_reading(table).contains(held))
            .then(|| held.clone())
    }

    /// **The chart Chart puts on the canvas for `node`**, with the table it
    /// reads, when there is one answer: for a table or view, the one chart
    /// that reads it ([`crate::protocol::ProtocolModel::charts_reading`]); for a chart or
    /// dashboard of the graph, itself, which opens from its file when the
    /// window does not hold it. `None` for a table no chart reads, where Chart
    /// opens a draft, and one several read, where it asks which.
    #[must_use]
    pub fn chart_for(
        &self,
        node: &crate::node_activity::FocusedNode,
    ) -> Option<(AssetId, AssetId)> {
        use crate::node_activity::FocusedNode;
        let model = &self.protocol.doc.model;
        match node {
            FocusedNode::Table(table) => match model.charts_reading(table).as_slice() {
                [chart] => Some((chart.clone(), table.clone())),
                _ => None,
            },
            FocusedNode::Chart { node, table } => model
                .is_chart_node(node)
                .then(|| (node.clone(), table.clone())),
            FocusedNode::Model => None,
        }
    }

    /// **Switch the node in focus to the activity `verb` names**, where the
    /// window can. Answers whether the canvas now shows it.
    ///
    /// Grid puts the node's rows on the canvas, or the rows a chart reads.
    /// Chart puts on the chart in focus, or the one chart that reads the node;
    /// over a node no chart reads it opens a draft, and over one several read
    /// it asks which ([`Self::show_chart_over`]).
    /// Relate brings the model pane back from behind a table's grid,
    /// and is already taken while the pane holds the canvas. The node, the
    /// selected column and the grid's cursor are left as they were, so a trip
    /// from the chart to the grid and back comes back to the same place.
    pub(super) fn perform_activity(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        use brightfield_keys::activity::{RELATE, SHOW_CHART, SHOW_GRID};
        if !matches!(
            self.availability_of(verb),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        let focus = self.node_in_focus();
        let table = focus.as_ref().and_then(|f| f.table()).cloned();
        // **In a split, the activity keys act on the pane with focus.** Grid
        // on the grid's pane and Chart on the chart's are already taken;
        // Chart on the grid's pane moves focus to the chart beside it while
        // that chart is the one chart that reads the table, since the window
        // draws one chart. With none or several, it opens the draft or asks
        // which, as it does outside a split. Grid on the chart's pane is the
        // table's grid, alone, as it is from a chart that is not split.
        if self.split_partner().is_some() {
            use crate::node_activity::NodeActivity;
            match (verb, self.split_focus) {
                (SHOW_GRID, NodeActivity::Grid) | (SHOW_CHART, NodeActivity::Chart) => {
                    if std::mem::take(&mut self.versions_hold) {
                        ctx.request_repaint();
                    }
                    return true;
                }
                (SHOW_CHART, NodeActivity::Grid)
                    if table
                        .as_ref()
                        .is_some_and(|t| self.only_the_held_chart_reads(t)) =>
                {
                    self.versions_hold = false;
                    self.split_focus = NodeActivity::Chart;
                    ctx.request_repaint();
                    return true;
                }
                _ => {}
            }
        }
        let taken = match verb {
            SHOW_GRID => match table {
                Some(node) => {
                    if self.tiles.is_some() && !self.prepare_leave_panel_for_grid() {
                        return false;
                    }
                    self.graph_reached_from = None;
                    self.canvas_holds = CanvasHolds::View {
                        node,
                        view: NodeView::Grid,
                    };
                    true
                }
                None => false,
            },
            SHOW_CHART => {
                if self.refuse_if_join_subgrid_readonly(ctx, "create a chart") {
                    return false;
                }
                if self.has_active_join_ephemeral_slice() {
                    self.clear_join_ephemeral_slice(
                        ctx,
                        "Diagnostic filter cleared so the chart uses the full joined table.",
                    );
                }
                self.auto_collapse_committed_join_for_chart_or_split();
                match focus {
                    Some(focus) => self.show_chart_over(ctx, &focus),
                    None => false,
                }
            }
            RELATE => self.model.as_deref().is_some_and(ModelDoc::shown) || self.back_to_model(),
            _ => false,
        };
        if taken {
            self.versions_hold = false;
            ctx.request_repaint();
        }
        taken
    }

    /// **The grid's half of the split**, while the canvas draws one: the
    /// rows of the table the dashboard on the canvas reads, as the grid's
    /// pane holds them. The canvas's own latch, [`Self::canvas_holds`], is the
    /// dashboard, whichever pane has focus ([`Self::focused_canvas_pane`]).
    ///
    /// A split pairs the chart a generated dashboard draws with the rows of
    /// the table it reads, so there is one for the held dashboard and nothing
    /// else on the canvas. `None` while the split is closed, the model or a
    /// panel holds the canvas, or the chart has no tiles to draw as the pair.
    #[must_use]
    pub fn split_partner(&self) -> Option<CanvasHolds> {
        if !self.split_open {
            return None;
        }
        self.split_partner_of(&self.canvas_holds)
    }

    /// **Whether the chart on the canvas has a few of its rows beneath it**:
    /// the canvas holds one chart of the held table, drawn as one picture, and
    /// the split is closed.
    ///
    /// The rows are part of the chart's screen and not a pane of their own:
    /// they carry no header, the chart keeps the focus, and Grid still opens
    /// the whole table. A page of several charts has the canvas to itself, as
    /// does the suggestion four-square, whose four pictures need the room. So
    /// does a chart of two tables whose rows are those of the other one: the
    /// header counts the canvas's table, not the one those rows are of.
    #[must_use]
    pub fn rows_beneath(&self) -> bool {
        !self.split_open
            && self.four_square_shown().is_none()
            && self.charts.doc.draws_one_picture()
            && self.held_chart_rows(&self.canvas_holds).is_some()
            && !self.lists_another_tables_rows()
    }

    /// Whether the canvas draws a chart and the rows it reads together, beside
    /// it in a split or beneath it.
    pub(super) fn chart_has_its_rows(&self) -> bool {
        self.split_partner().is_some() || self.rows_beneath()
    }

    /// The rows a split would pair with `holds` were the split open: what
    /// [`Self::split_partner`] answers for the canvas, asked of what the
    /// canvas would hold.
    fn split_partner_of(&self, holds: &CanvasHolds) -> Option<CanvasHolds> {
        (!self.model_behind_grid())
            .then(|| self.held_chart_rows(holds))
            .flatten()
    }

    /// The grid of the table the chart in `holds` reads, where the window holds
    /// both and draws the chart as tiles. A table opened from the model has one
    /// while the model waits behind it, though no split
    /// (`a_chart_of_a_models_table_has_its_rows_beneath_it` in
    /// `tests/which_chart.rs`).
    fn held_chart_rows(&self, holds: &CanvasHolds) -> Option<CanvasHolds> {
        if self.tiles.is_some()
            || self.model.as_deref().is_some_and(ModelDoc::shown)
            || self.charts.doc.stacked_tiles().is_none()
        {
            return None;
        }
        let model = &self.protocol.doc.model;
        // The chart the document holds: the held chart, or a draft, over the
        // held table.
        match holds {
            CanvasHolds::Dashboard { node, table }
                if model.held_chart() == Some(node) && model.table() == Some(table) =>
            {
                Some(CanvasHolds::View {
                    node: table.clone(),
                    view: NodeView::Grid,
                })
            }
            CanvasHolds::Draft { table }
                if model.table() == Some(table)
                    && self
                        .charts
                        .draft
                        .as_ref()
                        .is_some_and(|d| &d.table == table) =>
            {
                Some(CanvasHolds::View {
                    node: table.clone(),
                    view: NodeView::Grid,
                })
            }
            _ => None,
        }
    }

    /// Whether the canvas holds a standalone chart opened with no Protocol
    /// behind it (not a Protocol's panel tile).
    pub(super) fn is_standalone_chart(&self) -> bool {
        matches!(self.canvas_holds, CanvasHolds::Chart) && self.tiles.is_none()
    }

    /// Whether the canvas holds a live standalone chart whose rows Split can
    /// show beside it.
    fn standalone_chart_can_split(&self) -> bool {
        self.is_standalone_chart()
            && self.charts.doc.is_live()
            && !self.model.as_deref().is_some_and(ModelDoc::shown)
            && !self.model_behind_grid()
    }

    /// Whether the canvas holds an open panel tile (e.g. a bundled gallery
    /// start or an agent Protocol's `panels/*.yaml` tile) whose live rows
    /// Split (`⌘\`) can toggle beside it.
    fn panel_tile_can_split(&self) -> bool {
        matches!(self.canvas_holds, CanvasHolds::Chart)
            && self
                .tiles
                .as_ref()
                .is_some_and(|tiles| tiles.selected().is_some())
            && self.charts.doc.is_live()
            && self.charts.doc.stacked_tiles().is_some()
            && !self.model.as_deref().is_some_and(ModelDoc::shown)
            && !self.model_behind_grid()
    }

    /// **Whether Split would change the canvas**: a split pair to close, a
    /// live standalone chart or open panel tile to show its rows beside, a
    /// table's grid with a chart that reads it, or a chart whose rows the
    /// split would open. What [`Self::split_canvas`] does, asked without doing
    /// it, so Split is greyed with its sentence over the graph
    /// (`the_protocol_palette_greys_split_over_the_graph_with_its_sentence`).
    pub(super) fn canvas_splits(&self) -> bool {
        if self.standalone_chart_can_split()
            || self.panel_tile_can_split()
            || self.split_partner().is_some()
        {
            return true;
        }
        let opened = match &self.canvas_holds {
            CanvasHolds::View {
                node,
                view: NodeView::Grid,
            } => match self.chart_reading(node) {
                Some(chart) => CanvasHolds::Dashboard {
                    node: chart,
                    table: node.clone(),
                },
                None => return false,
            },
            holds => holds.clone(),
        };
        self.split_partner_of(&opened).is_some()
    }

    /// Whether a live standalone chart is currently split with its rows on the
    /// canvas.
    pub(super) fn standalone_split_open(&self) -> bool {
        self.split_open && self.standalone_chart_can_split()
    }

    /// The activity the canvas's pane with focus shows: in a split, the pane
    /// a press last landed in. `None` while the canvas holds no node's pane:
    /// the graph, the tiles, a bare chart.
    #[must_use]
    pub fn focused_canvas_pane(&self) -> Option<crate::node_activity::NodeActivity> {
        use crate::node_activity::NodeActivity;
        if self.model.as_deref().is_some_and(ModelDoc::shown) {
            return Some(NodeActivity::Model);
        }
        match &self.canvas_holds {
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            } => Some(NodeActivity::Grid),
            CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. }
                if self.split_partner().is_some() =>
            {
                Some(self.split_focus)
            }
            CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } => Some(NodeActivity::Chart),
            _ => None,
        }
    }

    /// **Split the canvas, or close the pane without focus.** Answers whether
    /// the canvas changed.
    ///
    /// Split, the node in focus keeps its pane and its other activity opens
    /// beside it: the chart beside a table's grid, the rows beside a chart.
    /// Where the node has no other activity the window can draw, nothing changes.
    pub(super) fn split_canvas(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(
            self.availability_of(SPLIT_CANVAS),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        if self.refuse_if_join_subgrid_readonly(ctx, "split with a chart") {
            return false;
        }
        if self.has_active_join_ephemeral_slice() {
            self.clear_join_ephemeral_slice(
                ctx,
                "Diagnostic filter cleared so the split view shows the full joined table.",
            );
        }
        self.auto_collapse_committed_join_for_chart_or_split();
        use crate::node_activity::NodeActivity;
        // A live standalone chart or an open panel tile has no paired table
        // split partner, so Split toggles its live rows beside the chart and
        // back to full width.
        if self.standalone_split_open() || (self.split_open && self.panel_tile_can_split()) {
            self.split_open = false;
            self.split_user_choice = Some(false);
            self.split_focus = NodeActivity::Chart;
            let _ = self.charts.doc.foot_cancel();
            if self.ws().focus() == Some(PaneKey::new(DATA)) {
                self.ws_mut().set_focus(PaneKey::new(CHART));
            }
            ctx.request_repaint();
            return true;
        }
        if self.standalone_chart_can_split() || self.panel_tile_can_split() {
            self.split_open = true;
            self.split_user_choice = Some(true);
            self.split_focus = NodeActivity::Chart;
            ctx.request_repaint();
            return true;
        }
        if let Some(grid) = self.split_partner() {
            // The chart's pane has focus: the rows beside it close, and the
            // chart's page stays alone until it is split again. The grid's has
            // it: the chart closes, and the grid is the table's, alone.
            // Either way the split is closed, and Chart opens full-width until
            // it is asked for again.
            if self.split_focus == NodeActivity::Grid {
                self.canvas_holds = grid;
            }
            self.split_open = false;
            self.split_user_choice = Some(false);
            ctx.request_repaint();
            return true;
        }
        let before = (
            self.split_open,
            self.split_user_choice,
            self.canvas_holds.clone(),
            self.split_focus,
        );
        // From a table's grid, its chart opens beside it and the grid keeps
        // focus; from a chart, its rows open beside it.
        if let CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } = &self.canvas_holds
        {
            if let Some(chart) = self.chart_reading(node) {
                self.canvas_holds = CanvasHolds::Dashboard {
                    node: chart,
                    table: node.clone(),
                };
                self.split_focus = NodeActivity::Grid;
            }
        } else {
            self.split_focus = NodeActivity::Chart;
        }
        self.split_open = true;
        self.split_user_choice = Some(true);
        if self.split_partner().is_none() {
            (
                self.split_open,
                self.split_user_choice,
                self.canvas_holds,
                self.split_focus,
            ) = before;
            return false;
        }
        ctx.request_repaint();
        true
    }

    /// What the canvas of a Protocol with no sources said on the last frame, when it drew one.
    #[must_use]
    pub fn empty_canvas_said(&self) -> Option<&str> {
        self.empty_canvas_said.as_deref()
    }

    /// **Esc lets go of the chart's selection**, the rung of the Esc ladder
    /// above [`Self::tile_back_key`]: an overlay, a field holding the keyboard
    /// and the shelf each take the key first.
    ///
    /// Taken with a chart on the canvas and a selection held. A widget that
    /// held the keyboard at the end of the last frame takes this Esc as its
    /// way out, as [`Self::tile_back_key`] says.
    pub(super) fn clear_selection_key(&mut self, ctx: &egui::Context, graph_on_canvas: bool) {
        if graph_on_canvas
            || !self.charts.doc.selection_active()
            || self.keyboard_held
            || self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.shelf_holds_keys()
        {
            return;
        }
        let Some(key) = clear_selection_egui_key() else {
            return;
        };
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
            self.answered(CLEAR_SELECTION);
            self.charts.doc.clear_selection();
            ctx.request_repaint();
        }
    }

    /// The plot whose part of the page is drawn under window point `at`, read
    /// as the canvas's own gestures read the pointer ([`crate::app::page_offset`]):
    /// `None` over the header bands, the gutter and the band below the panes,
    /// which the page reaches and no pane drew.
    pub(super) fn plot_under(&self, at: egui::Pos2) -> Option<usize> {
        let doc = &self.charts.doc;
        let page = doc.raster_rect?;
        let by = doc.page_offset_at(None, Some(at))?;
        let moved = page.translate(by);
        if !moved.expand(0.5).contains(at) {
            return None;
        }
        let local = at - moved.min;
        crate::chart_item::plot_at(
            &doc.composed.plots,
            kurbo::Point::new(f64::from(local.x), f64::from(local.y)),
        )
    }

    /// Where the canvas's pane header drew its linked first crumb, the way back
    /// to every panel tile or to the model, on the last frame that drew one — a
    /// test hook.
    #[must_use]
    pub fn crumb_link_rect(&self) -> Option<egui::Rect> {
        self.crumb_link_rect
    }

    /// Build the pane header for `StepPane`: `<step>` or `<step> › <active_output>`,
    /// segmented switcher (`Step`, plus `Grid ⌥⌘G` / `Chart ⌥⌘C` when
    /// `step_active_output` is `Some`), and right-aligned `<model path or op@version> · <state/duration>`.
    /// Over a waiting model pane the crumbs lead with `Model`, the link back to it.
    pub(super) fn step_pane_header(&self, step: &str) -> NodeHeader {
        use brightfield_keys::activity::{SHOW_CHART, SHOW_GRID};
        use brightfield_protocol::graph::SeamKind;
        let model = &self.protocol.doc.model;
        let active_out = self.step_active_output(step);
        let mut breadcrumb = Vec::new();
        if self.model_behind_grid() {
            breadcrumb.push(Crumb::new("Model").linked("Back to the model"));
        }
        breadcrumb.push(Crumb::new(step.to_owned()));
        if let Some(out_id) = &active_out {
            let label = model.label_of(out_id).unwrap_or(out_id.as_str());
            breadcrumb.push(Crumb::new(label.to_owned()));
        }
        let activities = active_out.as_ref().map(|_| {
            let avail_reason = |verb: &str| match self.availability_of(verb) {
                Some(brightfield_keys::Availability::Missing(s)) => Some(s),
                _ => None,
            };
            (
                vec![
                    ActivityChoice {
                        label: "Step",
                        verb: Verb::new(crate::protocol::PICK_STEP),
                        keystroke: None,
                        unavailable: None,
                    },
                    ActivityChoice {
                        label: "Grid",
                        verb: Verb::new(SHOW_GRID),
                        keystroke: activity_keycap(SHOW_GRID),
                        unavailable: avail_reason(SHOW_GRID),
                    },
                    ActivityChoice {
                        label: "Chart",
                        verb: Verb::new(SHOW_CHART),
                        keystroke: activity_keycap(SHOW_CHART),
                        unavailable: avail_reason(SHOW_CHART),
                    },
                ],
                0usize,
            )
        });
        let detail = match model.step_seam_kind(step) {
            Some(SeamKind::Sql { model: path })
            | Some(SeamKind::Check { model: path })
            | Some(SeamKind::Measure { model: path }) => Some(path),
            Some(SeamKind::Op { name, version }) => Some(format!("{name}@{version}")),
            Some(SeamKind::Command) => Some("command".to_owned()),
            Some(SeamKind::Opaque) => Some("opaque".to_owned()),
            None => None,
        };
        let state_word = if model.step_stale_state(step).is_some() {
            "stale"
        } else if model.step_ran(step) {
            "ok"
        } else {
            match model.statuses().get(step).copied() {
                Some(brightfield_protocol::contract_graph::SeamStatus::Failed) => "failed",
                Some(brightfield_protocol::contract_graph::SeamStatus::Skipped) => "skipped",
                Some(brightfield_protocol::contract_graph::SeamStatus::Running) => "running",
                _ => "not run",
            }
        };
        let duration = model
            .step_duration_ms(step)
            .map(crate::spine::duration_text);
        let state_note = detail.map(|head| {
            let text = match duration {
                Some(d) => format!("{head} \u{b7} {state_word} \u{b7} {d}"),
                None => format!("{head} \u{b7} {state_word}"),
            };
            (text, Tone::Neutral)
        });
        NodeHeader {
            breadcrumb,
            activities,
            size_note: None,
            state_note,
            titled: false,
            claim: None,
            trailing_reserve: 0,
        }
    }
}

/// Draw the `StepPane` frame (header chrome, breadcrumbs, segmented switcher)
/// and return its inner body rect for `MeridianApp::draw_step_pane_body`.
pub(super) fn draw_step_pane_frame(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    step: &str,
    header: &NodeHeader,
    mode: Mode,
    requests: &mut Vec<Request>,
) -> (egui::Rect, chrome::HeaderDrawn) {
    let base = Subject::new(
        step.to_owned(),
        brightfield_workbench::subject::Icon("code"),
        brightfield_keys::BindingContext::Workspace,
    );
    let subject = header.apply(base);
    let (body, drawn) = pane_body_drawn(ui, rect, &subject, mode);
    if let Some(verb) = drawn.activity {
        if verb.as_str() != crate::protocol::PICK_STEP {
            requests.push(Request::VerbByPointer(verb));
        }
    }
    (body, drawn)
}

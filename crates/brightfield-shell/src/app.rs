//! The chart view — the composited Vello dashboard, expressed as two
//! [`Item`]s on the workbench shell contract.
//!
//! This file declares the view and nothing around it. The window, the top bar
//! and the frame loop belong to [`crate::window::MeridianApp`], which draws
//! this view and the protocol view from one `eframe::App`; what is here is the
//! document the two panes share, the registry that is the single declaration
//! of the view's shape, and the controls rail. The chart pane itself is
//! [`crate::chart_item::ChartItem`], in its own module — one implementation
//! parameterised by mark kind, with the gesture seam and the margin legend
//! beside it.
//!
//! # What this file no longer does
//!
//! - **It no longer draws a pane header.** The right-hand panel used to open
//!   with a hand-written `RichText::new("Controls").strong()` — a pane naming
//!   itself, in a treatment nothing else in the product used. The pane declares
//!   the name now and the shell draws the band.
//! - **It no longer hand-places a side panel.** `Panel::right(…).exact_size(180.0)`
//!   is a [`Slot::Rail`] with a share, so the dock lays it out, the user can
//!   resize it, and — once the workspace shell can perform the verb — close and
//!   reopen it.
//! - **It no longer declares its window's geometry at all.** `window_size` said
//!   the rail cost 214 logical points while `main.rs` said 200, and both were
//!   pixel constants beside a panel declared at 180. All three went when
//!   [`chart_window_size`](crate::window::chart_window_size) derived the window
//!   from the controls rail's declared share; the derivation itself now lives
//!   with the window it
//!   sizes, next to the protocol view's, because one window has one answer.
//! - **It no longer owns a shell.** `ShellState` and `draw_shell` were this
//!   view's half of a two-`eframe::App` fork that made it structurally
//!   impossible for the chart and the DAG to share a window. Both are gone.
//! - **It no longer spells its own spacing.** Two bare `add_space(6.0)` calls in
//!   the rail are gone — the pane frame's padding comes from the spacing ladder.
//!
//! Two categories the protocol increment deleted **do not exist here**, and
//! saying so is more useful than inventing a deletion to match its shape:
//!
//! - **No hardcoded light-mode ink.** Both colours this file resolves — the
//!   raster's base tone and the crosshair ink — were already `match mode` arms
//!   over `INK_LIGHT`/`INK_DARK`. (The chart *raster* is a different matter:
//!   `brightfield-render`'s `axis`, `grid`, `legend`, `scene`, `text` and `mark`
//!   name `INK_LIGHT` unconditionally, so the plotted chart is light ink in both
//!   modes. That is the chart-side twin of the DAG raster fix, it is fourteen
//!   call sites in another crate, and it is not this file.)
//! - **No bespoke selection or focus treatment.** The surface *is* selectable
//!   now — a brush is a selection — and the treatment is still nobody's own:
//!   the transient gesture wears the design system's overlay token group and
//!   keyboard focus wears `meridian-egui`'s one ring, both in
//!   [`crate::chart_item`], neither invented here.
//!
//! What this surface *did* lack entirely is an empty state — a spec that
//! composed nothing would have rendered chrome and a blank rectangle. Both panes
//! declare one now, and [`brightfield_workbench::audit`] is what makes that true
//! rather than remembered.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_engine::coordinator::{Coordinator, Interaction};
use brightfield_engine::nearest::{BinProbe, BinRead, NearestProbe, NearestRead};
use brightfield_engine::{AxisExtent, ColumnProfile, NavigationExtent};
use brightfield_keys::BindingContext;
use brightfield_protocol::{write_chart_edit, ChartVersions, HistoryStore, NotRecorded};
use brightfield_render::canvas_host::{ChartSurface, Color, PixelSize};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::edit::{self, ChartEdit, UndoOutcome, UndoStack};
use brightfield_spec::layout::{
    plot_scale_key, PlotAxis, ScaleType, StackOffset, STACK_OFFSET_KEY,
};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::item::ModuleHost;
use brightfield_workbench::registry::{ChartKindId, ChartKindRegistry, DockSide, Field, Slot};
use brightfield_workbench::{
    chrome, Activity, ActivityLog, EmptyState, Icon, Item, ItemCtx, ItemId, ItemRegistry, ItemSpec,
    PaneKey, Subject, Verb,
};

use meridian_design::{semantic, spacing};

use crate::canvas::{CanvasSlot, EguiCanvasHost, EguiChartFrame};
use crate::chart_item::ChartItem;
use crate::chart_kinds;
use crate::design::Mode;
use crate::interval_drag::IntervalDrags;
use crate::navigation::{AxisLock, NavGesture, NavOutcome};
use crate::one_step::ColumnFacts;
use crate::pipeline::{Composed, IntervalControl, LiveDashboard};
use crate::shelf::{Binding, RowEdit, ShelfChannels};
use crate::watch::FileWatcher;
use brightfield_spec::layout::Rect as SpecRect;

// ---------------------------------------------------------------------------
// ChartDoc — the state every pane in this view shares.
// ---------------------------------------------------------------------------

/// What a refused edit says on a dashboard that arranges saved charts.
pub const NAMED_CHARTS_REFUSAL: &str =
    "This dashboard arranges saved charts, so it takes no edits here; open a chart to change it.";

/// The headline over a fault the engine itself reported — a mark it would not
/// run, or a re-composite that produced nothing and left the previous picture
/// standing.
const ENGINE_REFUSED: &str = "The chart is missing data the engine refused to query";

/// The headline over a column the shelf could not put on a channel, the chart
/// left as it was kept.
const SHELF_REFUSED: &str = "The column could not be put on the chart";

/// The headline over a saved version the Versions panel could not draw: a text
/// that does not read as a chart, or one the engine would not load. The chart
/// is left as it was.
pub const VERSION_REFUSED: &str = "The version could not be drawn";

/// The smallest box [`ChartDoc::reflow_to`] will compose a dashboard into, on
/// either axis, in logical points.
///
/// A plot's margins come off this before any data area is left;
/// `brightfield_render::layout::Margins::default` is what they are when the
/// spec declares none.
pub const MIN_CHART_EXTENT: f32 = 160.0;

/// The headline over a settled navigation whose re-query drew nothing.
///
/// A separate sentence from [`ENGINE_REFUSED`] because it is a separate event.
/// The engine did not refuse anything here: it ran the query the frame asked
/// for and the frame asked about empty space. Filed under the engine's own
/// wording it would read as a fault in the spec, which is the one thing it is
/// not.
const FRAME_OFF_THE_DATA: &str = "The frame moved off the data";

/// **What is wrong with the picture on screen** — one banner's worth of it.
///
/// A headline and the line under it, together, because they are read together
/// and a caller that could take one without the other would eventually put the
/// wrong headline over the right detail. See [`ChartDoc::chart_fault`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartFault {
    /// What happened, in the reader's terms — the banner's title.
    pub title: String,
    /// The supporting line: the engine's own words where they help, the
    /// gesture's where they help more.
    pub detail: String,
}

/// How a document's picture was chosen, when **one chart kind** chose the whole
/// of it.
///
/// A table opened with no spec gets a tile per column out of
/// [`crate::dashboard`], each tile a kind the registry chose for that column.
/// Where the walk produced exactly **one** tile, that tile's picture is the
/// document's picture: this record carries the kind, the column bound to it and
/// the block that kind builds, which is what lets the chart pane re-make the
/// [`ChartModule`](brightfield_workbench::item::ChartModule) that draws it,
/// frame after frame, out of the registry rather than out of a branch.
///
/// `None` in the two cases where no single kind built the picture: a dashboard
/// of several tiles, and a document composed from a spec someone **wrote** —
/// for a written spec because no route that opens one asks the registry
/// anything. Which routes those are is enumerated by
/// `a_chart_kinds_picture_carries_its_kind_and_a_written_spec_carries_none` in
/// `tests/data_file.rs`, and that is where a new one gets ruled on.
///
/// The module route reaches exactly the documents carrying one of these:
/// `module_of` in [`crate::chart_item`] opens with `doc.authored()?` and the
/// chart pane presents directly on its `None`. Widening it is not a matter of
/// hosting the same picture differently — a
/// [`ChartModule`](brightfield_workbench::item::ChartModule) rebuilds its spec
/// from a kind and bound columns every frame, and a document nobody bound
/// columns for has nothing to rebuild it from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authored {
    /// The kind that chose the picture.
    pub kind: ChartKindId,
    /// The columns bound to that kind, in the order they were offered.
    pub fields: Vec<Field>,
    /// The spec block that kind built for those columns — the picture this
    /// document draws, in the kind's own standalone form. It is what
    /// [`ChartModule`](brightfield_workbench::item::ChartModule) rebuilds every
    /// frame and what [`ChartDoc::draw_module`] compares against, so it is the
    /// kind's block rather than the document's whole source.
    pub block: String,
}

/// **The boxes one composed page is drawn in**, for a canvas drawing that page
/// across two panes: the box each view fills and how far the page is moved up
/// inside the second.
///
/// The canvas's pane group composes one page — one engine session, one
/// crossfilter selection — and each pane shows its own part of it. The column
/// is the pane that scrolls, because the hero is bounded to the map pane's
/// height ([`crate::dashboard::HERO_BOUND`]): the page is drawn at its own
/// origin in [`Self::first`] and moved up by [`Self::by`] in [`Self::second`],
/// which `a_wheel_over_the_column_moves_the_column_and_leaves_the_map_where_it_was`
/// reads back off a frame.
///
/// A pointer inside [`Self::second`] is read against the moved origin, which is
/// what keeps a brush on a scrolled tile landing on the tile under it —
/// `a_brush_on_a_scrolled_tile_lands_on_the_tile_under_the_pointer`. That is a
/// per-frame answer, and a gesture spanning frames latches its own instead:
/// [`page_offset`].
///
/// **Both boxes are here because the page reaches past them.** The page is as
/// tall as the column's tiles need and the panes are as tall as the window
/// left them, so at a short window it hangs below both — and the gutter
/// between the panes is inside its width and inside neither of them. A pointer
/// there is over a page nobody drew, which is a question about the two boxes
/// together and cannot be asked of one; [`Self::moved_at`] is the answer and
/// `a_press_over_no_pane_of_the_group_is_over_no_page` holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneViews {
    /// The box the first view fills, in window-space logical points — the pane
    /// that draws the page at the page's own origin.
    pub first: egui::Rect,
    /// The box the second view fills, in window-space logical points. Nothing
    /// it paints reaches outside this, and a pointer outside it is not in this
    /// view.
    pub second: egui::Rect,
    /// How far the page is moved **up** inside [`Self::second`], in logical
    /// points — the scroll, and zero at rest.
    pub by: f32,
    /// **Where the second view's part of the page begins**, as a page-local x
    /// in logical points: the page left of this is the first view's and the
    /// page from here on is the second's. See [`Self::second_draws`].
    pub from_x: f32,
    /// How the second view stands against the first, which decides where it
    /// draws the page — see [`PaneSplit`].
    pub split: PaneSplit,
}

/// **Where the second view draws the one page the group composes** — at the
/// page's own origin, or re-origined into a pane of its own.
///
/// Both panes of the group stand side by side, so this is not about *where the
/// pane is*: it is about what the page's own x means once it crosses
/// [`PaneViews::from_x`]. One enum rather than two booleans because the
/// placement rule and the containment rule have to agree, and an arrangement
/// is the one thing both read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaneSplit {
    /// **At the page's own origin**: the second view draws the page where the
    /// page already is, moved up by the scroll and by nothing else. The page's
    /// own x carries the split, so the page does not move across — which is
    /// also what makes [`PaneViews::sole`] a statement rather than a special
    /// case, since a page drawn in one box is a page that moved by zero.
    AtOrigin,
    /// **Re-origined**: the part of the page past [`PaneViews::from_x`] is
    /// drawn in the second view's own box — moved both across and up, so a
    /// column standing to the right of the hero on the page lands `lead`
    /// points into the second pane's leading edge.
    Rehomed {
        /// How far into the second view that part of the page is drawn, in
        /// logical points — the width of whatever the pane draws beside it at
        /// its leading edge, which for the transposed grid is a row's numbers.
        lead: f32,
    },
}

impl PaneViews {
    /// **The page drawn in one pane of the group**, the pane beside it drawing
    /// something that is not the page at all.
    ///
    /// The arrangement whose grid pane draws a *table*: the hero is the whole
    /// of what the page shows, and the tiles the emitted spec declares beside
    /// it are composed and clipped away. Both boxes are `first`, which is the
    /// statement — a plot past [`Self::from_x`] is the second view's and the
    /// second view is the first, so [`PaneSplit::AtOrigin`] leaves it exactly
    /// where the page put it, outside `first` and outside the clip.
    ///
    /// **`Some(Self::sole(..))` and not `None`**, and the difference is the
    /// pointer: [`page_offset`] reads `None` as *one view whose box IS the
    /// page's*, and this page is wider than its box. Through this, a press in
    /// the pane beside the hero answers `None` — over no page — instead of
    /// landing on whichever tile the page happens to have clipped away there.
    #[must_use]
    pub fn sole(first: egui::Rect) -> Self {
        Self {
            first,
            second: first,
            by: 0.0,
            from_x: first.width(),
            split: PaneSplit::AtOrigin,
        }
    }

    /// **Whether the second view draws the page at page-local `x`** — the
    /// containment rule for a *plot* on a page drawn at two origins, read by
    /// [`plot_window_rect`].
    ///
    /// Membership is **horizontal and page-local**, because the page's own
    /// width is what the two views share out: the hero takes the page's first
    /// [`Self::from_x`] points across and the tiles take the rest, whichever
    /// pane each of the two is drawn in. It is not a rect test, and that is
    /// the part worth stating — this is asked about a page *taller* than the
    /// pane it is drawn in, so a tile standing below the pane's content bottom
    /// is still the second view's tile. A rect test would hand that tile to
    /// the first view and report it at the unmoved origin, which is the
    /// readback `a_wheel_over_the_column_moves_the_column_and_leaves_the_map_where_it_was`
    /// holds to the offset the frame applied.
    ///
    /// **Page-local rather than window-space**, which the unmoved arrangement
    /// alone could have used: under [`PaneSplit::Rehomed`] the second pane
    /// redraws its part of the page at a window x the page never had — a tile
    /// standing to the right of the hero lands at the grid pane's own leading
    /// edge, `from_x - lead` points left of where the page put it — so a
    /// window-space test hands the tiles back to the first view and the page
    /// is drawn twice in one pane.
    ///
    /// A **pointer** is the other subject and gets [`Self::moved_at`] instead.
    /// The difference is not a missing clause on one side: a tile below the
    /// fold is still drawn, clipped, and the reader can scroll to it, whereas
    /// a pointer below the fold is on chrome that pane never painted.
    #[must_use]
    pub fn second_draws(self, x: f32) -> bool {
        x >= self.from_x
    }

    /// **The translation the second view draws `page` by**, in logical points.
    ///
    /// At the page's own origin that is the scroll, and for [`Self::sole`],
    /// where there is no scroll, it is zero.
    /// Re-origined, the page's own point `(from_x, by)` is put `lead` points
    /// into the second view: the tiles stand to the right of the hero on the
    /// page and a row's numbers at the grid pane's leading edge, and the
    /// scroll moves them up from there.
    #[must_use]
    pub fn moved(self, page: egui::Rect) -> egui::Vec2 {
        match self.split {
            PaneSplit::AtOrigin => egui::vec2(0.0, -self.by),
            PaneSplit::Rehomed { lead } => {
                self.second.min - page.min - egui::vec2(self.from_x - lead, self.by)
            }
        }
    }

    /// **Which view drew `page` under `at`**, as the translation that view
    /// moved it by — `None` where neither of them drew it.
    ///
    /// The rect test the pointer needs and the plot does not. Each pane paints
    /// inside its own box, so the page is under the pointer exactly where one
    /// of these two boxes is: the header bands above them, the gutter between
    /// them, the pane insets around them and the band below them where the
    /// page overhangs the panes are all places the page reaches and no pane
    /// drew it. `None` is that, and it is a different answer from the first
    /// view's zero — which is why this returns an [`Option`] rather than an
    /// offset a caller has to know to disbelieve.
    ///
    /// The two boxes are either disjoint by construction — a pane gap between
    /// them — or the same box, which is [`Self::sole`]. So the order of the
    /// tests here is not a tie-break: where they coincide both arms answer
    /// [`Self::moved`], and `sole`'s move is zero.
    #[must_use]
    pub fn moved_at(self, page: egui::Rect, at: egui::Pos2) -> Option<egui::Vec2> {
        if self.second.contains(at) {
            Some(self.moved(page))
        } else if self.first.contains(at) {
            Some(egui::Vec2::ZERO)
        } else {
            None
        }
    }
}

/// **How far up the page is moved for a pointer**, in logical points, or
/// `None` where no pane drew a page under the pointer: zero for the first
/// view's origin and [`PaneViews::by`] for the second's.
///
/// The one place a screen point becomes a page origin. `latched` is a gesture's
/// own origin, captured at its press edge, and when it is `Some` it is the
/// answer whatever the pointer has crossed since — including out of the pane
/// group entirely, because a sweep is the difference between two points and a
/// difference is a distance inside one origin and arithmetic across two.
///
/// **Why the answer can be absence.** A page drawn in a pane group is drawn in
/// the two boxes [`PaneViews`] names and nowhere else, and it is bigger than
/// their union: it hangs below both at a short window and the gutter runs
/// through it. Answering the first view's origin for a point in that leftover —
/// which is what an offset with no absence in it has to do — puts the pointer
/// on whichever tile the page happens to have there, so a press on the ledger
/// rail under the canvas commits a crossfilter and selects a column. See
/// [`PaneViews::moved_at`].
///
/// **Why a gesture latches and a frame does not.** A press, a hover and a wheel
/// zoom are facts about one frame, so the origin the pointer is in *now* is the
/// right one for them. A brush and a pan are relations *between* frames: the
/// drag's start and the pan's previous point were taken in the origin the press
/// chose, and differencing them against a point read in the other origin
/// subtracts across two coordinate systems. Unlatched, a sweep begun on the map
/// and released in the column committed a band taller than the same screen
/// gesture on an unscrolled column by exactly `by` points of the plot's own
/// scale, and a pan crossing the boundary jumped the frame by `by` in one step.
/// The pins are `a_brush_across_the_pane_boundary_commits_what_it_swept` and
/// `a_pan_across_the_pane_boundary_moves_by_what_the_hand_moved`.
#[must_use]
pub fn page_offset(
    views: Option<PaneViews>,
    page: egui::Rect,
    latched: Option<egui::Vec2>,
    at: Option<egui::Pos2>,
) -> Option<egui::Vec2> {
    if let Some(by) = latched {
        return Some(by);
    }
    let at = at?;
    match views {
        Some(views) => views.moved_at(page, at),
        // One view, and its box IS the page's: a document drawn in one pane
        // lays the raster out inside that pane, so the containment test that
        // matters is the raster's own and the callers already make it.
        None => Some(egui::Vec2::ZERO),
    }
}

/// **Where a plot on the page lands on the window**, given the box the page's
/// own origin was painted at and the views it was painted in.
///
/// The page is drawn at two origins when the canvas is a pane group, and a
/// plot belongs to whichever view draws its part of the page —
/// [`PaneViews::second_draws`] is that rule, and this is
/// [`PaneViews::moved_at`]'s counterpart for a plot rather than for a pointer.
///
/// Written as a function so a surface that draws chrome ON a tile and a test
/// that reads a tile's box back are asking one question. The other reader is
/// [`crate::window::MeridianApp::composed_plot_rects`], which is the test hook.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn plot_window_rect(
    page: egui::Rect,
    views: Option<PaneViews>,
    plot: &crate::pipeline::PlotHandle,
) -> egui::Rect {
    let at = egui::Rect::from_min_size(
        egui::pos2(
            page.left() + plot.rect.x as f32,
            page.top() + plot.rect.y as f32,
        ),
        egui::vec2(plot.rect.width as f32, plot.rect.height as f32),
    );
    // The centre, page-local: a plot deep inside one view's part of the page
    // cannot be handed to the other by a boundary that moved half a point.
    let centre = (plot.rect.x + plot.rect.width / 2.0) as f32;
    match views {
        Some(view) if view.second_draws(centre) => at.translate(view.moved(page)),
        _ => at,
    }
}

/// **What one hover read produced**, held for as long as the pointer stays
/// where it was read.
///
/// One row's worth of named values and the point they were read at — and
/// **not** the [`brightfield_engine::RecordBatch`] they came out of. The batch
/// stays inside the engine: [`brightfield_engine::Session::nearest_row`] hands
/// back cells, so no surface has a whole-row copy to hold across frames even by
/// accident. That is the difference between this and reading the whole of a
/// materialised batch on the client, and it is enforced by what crosses the
/// crate boundary rather than by care.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverReadout {
    /// Where the pointer was, in window-space logical points, on the frame
    /// this was read. The panel is drawn beside it.
    pub at: egui::Pos2,
    /// One line per channel the hovered layer binds to a column, in readout
    /// order, already rendered as `column: value`.
    pub lines: Vec<String>,
}

/// Resolved values of the three settings rows reachable from each positional
/// axis (`title`, `format`, `range`), read from the hero's
/// [`crate::shelf::ChannelSettings`] on frames that draw the shelf band.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AxisRowValues {
    /// X axis values, in `[title, format, range]` order.
    pub x: [String; 3],
    /// Y axis values, in `[title, format, range]` order.
    pub y: [String; 3],
}

impl AxisRowValues {
    /// Extract the three clickable row values for x and y from `settings`.
    #[must_use]
    pub fn from_settings(settings: &crate::shelf::ChannelSettings) -> Self {
        let pick = |channel: ShelfChannel| -> [String; 3] {
            let rows = settings.rows(channel);
            let value = |name: &str| {
                rows.iter()
                    .find(|row| row.name == name)
                    .map(|row| row.value.clone())
                    .unwrap_or_default()
            };
            [
                value(crate::shelf::TITLE_ROW),
                value(crate::shelf::FORMAT_ROW),
                value(crate::shelf::RANGE_ROW),
            ]
        };
        Self {
            x: pick(ShelfChannel::X),
            y: pick(ShelfChannel::Y),
        }
    }

    /// The row name and current display value for `part` on `channel`.
    #[must_use]
    pub fn for_part(
        &self,
        channel: brightfield_render::channel::Channel,
        part: crate::pipeline::AxisPart,
    ) -> (&'static str, &str) {
        let (row, idx) = match part {
            crate::pipeline::AxisPart::Title => (crate::shelf::TITLE_ROW, 0),
            crate::pipeline::AxisPart::Labels => (crate::shelf::FORMAT_ROW, 1),
            crate::pipeline::AxisPart::Line => (crate::shelf::RANGE_ROW, 2),
        };
        let value = match channel {
            brightfield_render::channel::Channel::X => self.x[idx].as_str(),
            brightfield_render::channel::Channel::Y => self.y[idx].as_str(),
            _ => "",
        };
        (row, value)
    }
}

/// Snapshot of an open shelf list's channel, tab and typing state for the
/// current frame, used by axis tooltips to print the exact key sequence that
/// reaches the hovered axis's settings tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShelfListState {
    /// Which shelf channel's list is open.
    pub channel: ShelfChannel,
    /// Which tab of the list is active.
    pub tab: crate::shelf::ListTab,
    /// Whether a text field or query filter inside the list currently owns
    /// single-character key presses.
    pub typing: bool,
}

/// **The hover chrome drawn for one hovered axis part this frame**, in
/// window-space logical points: the tint over the part, the bar along the
/// axis line, and the action tooltip naming the row and its keys.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisHoverDrawn {
    /// Which positional channel's axis is under the pointer.
    pub channel: brightfield_render::channel::Channel,
    /// Which part of that axis is under the pointer.
    pub part: crate::pipeline::AxisPart,
    /// The tinted rect painted over the part, clamped outside the plot's data
    /// area and clipped to the hero's pane.
    pub tint: egui::Rect,
    /// The bar painted along the axis line's outer edge in the channel's hue.
    pub bar: egui::Rect,
    /// The action text printed in the tooltip (e.g. `format · auto`).
    pub action: String,
    /// The keystroke chip printed beside the action (e.g. `e x Tab`, `y`), or
    /// `None` when the hovered axis's settings tab is already open or a text
    /// field in the list currently owns typing.
    pub keys: Option<String>,
    /// The tooltip's drawn rect in window-space logical points.
    pub tooltip: egui::Rect,
}

/// **What axis chrome the hero plot drew this frame**, recorded from the exact
/// rects and strings handed to the painter and tooltip.
///
/// Cleared at the head of each frame and on document swaps, and empty on frames
/// that draw no shelf band (captures, bandless pictures and published views).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisChromeDrawn {
    /// The hover tint, bar and tooltip for the axis part under the pointer, if
    /// any.
    pub hovered: Option<AxisHoverDrawn>,
    /// The bar along the outer edge of the axis whose shelf list is open
    /// (`Channel::X` or `Channel::Y`), if any.
    pub open_marker: Option<(brightfield_render::channel::Channel, egui::Rect)>,
}

/// **Which way the grid pane draws the file** — its own rows, or the tiled
/// columns as rows. See [`LayoutSwitchDrawn`] for the control that moves
/// between them.
///
/// Declared in `brightfield_workbench::persist` and named here, the way
/// [`crate::window::EVEN_CANVAS_SPLIT`] is: the state is recorded per document
/// in that crate's [`Recent`](brightfield_workbench::Recent), and a record
/// cannot be typed by a crate that does not exist from where it is written.
/// One enum, one serialised spelling, and the canvas goes on reading it under
/// the name it always used.
pub use brightfield_workbench::persist::{GridLayout, GridScale, GridSort, SortField};

/// **The grid pane's layout switch, as the last frame drew it.**
///
/// The [`ScaleSwitchDrawn`] standing, for the same reason and read the same
/// way: the rects here are the ones the painter and the hit test were handed,
/// so a scripted click aimed at this record lands on the control a reader
/// would press. In **window-space logical points**.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutSwitchDrawn {
    /// The control's outer rect — the box the hover text is offered over.
    pub rect: egui::Rect,
    /// One entry per offered state, in the order they were drawn, each with
    /// the rect a pointer has to be inside to pick it.
    pub states: Vec<(GridLayout, egui::Rect)>,
    /// The layout the pane beneath this band actually drew, so a switch
    /// reading *rows* stands over a list of rows.
    pub active: GridLayout,
    /// The words the control offers on hover, verbatim. The same `String` is
    /// handed to the tooltip, so the two cannot drift.
    pub hover: String,
}

/// **The grid pane's scale switch, as the last frame drew it.**
#[derive(Clone, Debug, PartialEq)]
pub struct GridScaleSwitchDrawn {
    /// The control's outer rect — the box the hover text is offered over.
    pub rect: egui::Rect,
    /// One entry per offered state, in draw order, each paired with its hit rect.
    pub states: Vec<(GridScale, egui::Rect)>,
    /// The choice active in the columns view this frame.
    pub active: GridScale,
    /// Hover tooltip text matching what was registered for the control.
    pub hover: String,
}

/// **One histogram tile's scale switch, as the last frame drew it.**
///
/// The record a GPU-free test reads a control back from, on the same standing
/// as [`ChartDoc::gesture_ink`] and [`ChartDoc::interval_slider_rects`]: the
/// rects here are the ones the painter and the hit test were handed, in one
/// expression each, so a readback cannot agree with a paint that has moved.
///
/// The rects are in **window-space logical points**, which is what makes
/// containment inside a tile — [`crate::window::MeridianApp::composed_plot_rects`]
/// — an assertion about the frame rather than about arithmetic repeated twice;
/// `every_histogram_tile_carries_a_scale_switch_inside_its_own_box` is the
/// test that makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct ScaleSwitchDrawn {
    /// Which plot on the page this switch acts on — an index into
    /// [`Composed::plots`] and into [`ChartDoc::tile_columns`] alike, which
    /// are one list twice.
    pub plot: usize,
    /// The column that plot bins, as the table spells it.
    pub column: String,
    /// Which positional axis carries the bins, and therefore which of
    /// `xScale` / `yScale` a pick writes.
    pub axis: PlotAxis,
    /// The control's outer rect — the box the hover text is offered over.
    pub rect: egui::Rect,
    /// One entry per offered state, in the order they were drawn, each with
    /// the rect it was painted in; a pointer picks it inside that rect's
    /// intersection with [`Self::clip`].
    pub states: Vec<(ScaleType, egui::Rect)>,
    /// The box the pane clips this control to. Each state is interacted over
    /// its rect's intersection with this, so a pointer picks a state inside
    /// that intersection, and a state wholly outside it cannot be picked —
    /// [`Self::hits`], held by
    /// `a_tile_switch_state_the_pane_clips_away_names_no_control`.
    pub clip: egui::Rect,
    /// The state the picture on screen was actually composed against, read
    /// off the plot's own scale rather than off the spec — so a switch
    /// showing `log` is a switch over a log picture.
    pub active: ScaleType,
    /// The words the control offers on hover, verbatim. The same `String` is
    /// handed to the tooltip, so the two cannot drift.
    pub hover: String,
}

impl ScaleSwitchDrawn {
    /// Each state with the part of its rect a pointer can land in — the
    /// intersection with [`Self::clip`] its hit test was handed — skipping a
    /// state the pane clips to nothing. What
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls)
    /// names this control at.
    pub fn hits(&self) -> impl Iterator<Item = (ScaleType, egui::Rect)> + '_ {
        self.states.iter().filter_map(|(state, rect)| {
            let hit = rect.intersect(self.clip);
            hit.is_positive().then_some((*state, hit))
        })
    }
}

/// **One grouped histogram's normalise control, as the last frame drew it.**
///
/// The sibling of [`ScaleSwitchDrawn`], recorded the same way and for the same
/// reason: the rects here are the ones the painter and the hit test were
/// handed, in one expression each, so a readback cannot agree with a paint that
/// has moved. In **window-space logical points**.
///
/// There is no `column` for the axis, because this control does not act on one:
/// it re-measures a stack, and the column it names in its hover text is the one
/// the stack is split BY.
#[derive(Clone, Debug, PartialEq)]
pub struct NormaliseSwitchDrawn {
    /// Which plot on the page this control acts on — an index into
    /// [`Composed::plots`].
    pub plot: usize,
    /// The column that plot's bins are split by, as the table spells it.
    pub group: String,
    /// The control's outer rect — the box the hover text is offered over.
    pub rect: egui::Rect,
    /// One entry per offered state, in the order they were drawn, each with
    /// the rect it was painted in; a pointer picks it inside that rect's
    /// intersection with [`Self::clip`].
    pub states: Vec<(StackOffset, egui::Rect)>,
    /// The box the pane clips this control to. Each state is interacted over
    /// its rect's intersection with this, so a pointer picks a state inside
    /// that intersection, and a state wholly outside it cannot be picked —
    /// [`Self::hits`], held by
    /// `a_tile_switch_state_the_pane_clips_away_names_no_control`.
    pub clip: egui::Rect,
    /// The offset the picture on screen was actually composed against, read
    /// off the plot handle rather than off the spec — so a control reading
    /// *shares* stands over a picture of shares.
    pub active: StackOffset,
    /// The words the control offers on hover, verbatim. The same `String` is
    /// handed to the tooltip, so the two cannot drift.
    pub hover: String,
}

impl NormaliseSwitchDrawn {
    /// Each state with the part of its rect a pointer can land in — the
    /// intersection with [`Self::clip`] its hit test was handed — skipping a
    /// state the pane clips to nothing. What
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls)
    /// names this control at.
    pub fn hits(&self) -> impl Iterator<Item = (StackOffset, egui::Rect)> + '_ {
        self.states.iter().filter_map(|(state, rect)| {
            let hit = rect.intersect(self.clip);
            hit.is_positive().then_some((*state, hit))
        })
    }
}

/// **One plot's regions switch, as the last frame drew it.**
///
/// The sibling of [`NormaliseSwitchDrawn`], recorded the same way: the rects
/// here are the ones the painter and the hit test were handed, in
/// **window-space logical points**. A state is `true` for regions on.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionsSwitchDrawn {
    /// Which plot on the page this switch acts on — an index into
    /// [`Composed::plots`].
    pub plot: usize,
    /// The control's outer rect — the box the hover text is offered over.
    pub rect: egui::Rect,
    /// One entry per offered state, on and then off, each with the rect it was
    /// painted in.
    pub states: Vec<(bool, egui::Rect)>,
    /// The box the pane clips this control to; see
    /// [`NormaliseSwitchDrawn::clip`].
    pub clip: egui::Rect,
    /// Whether the plot's regions are on: the spec carries no `regions: off`.
    pub active: bool,
    /// The words the control offers on hover, verbatim.
    pub hover: String,
}

/// **The note under a keyed map, as the last frame wrote it**: how many of
/// its table's rows matched no shape, and the values they hold
/// ([`crate::pipeline::ShapeLayer::unmatched_note`]). The rect is in
/// window-space logical points, as the switches' are.
#[derive(Clone, Debug, PartialEq)]
pub struct UnmatchedNoteDrawn {
    /// Which plot on the page the note is under — an index into
    /// [`Composed::plots`].
    pub plot: usize,
    /// The box the words were laid out in.
    pub rect: egui::Rect,
    /// The words, verbatim.
    pub text: String,
}

impl RegionsSwitchDrawn {
    /// Each state with the part of its rect a pointer can land in, as
    /// [`NormaliseSwitchDrawn::hits`] gives them.
    pub fn hits(&self) -> impl Iterator<Item = (bool, egui::Rect)> + '_ {
        self.states.iter().filter_map(|(state, rect)| {
            let hit = rect.intersect(self.clip);
            hit.is_positive().then_some((*state, hit))
        })
    }
}

/// What loading a page hands back: its live session and its composition.
type LoadedPage = Result<(LiveDashboard, Composed), String>;

/// **A shelf page loading on a worker**, and what it is drawn as once it lands.
///
/// Loading a page opens a DuckDB session over the chart's data and runs every
/// mark, which over a table of some thousands of rows takes long enough for the
/// window to stop answering while it runs. A window that loads the shelf's pages
/// on a worker ([`ChartDoc::set_shelf_pages_on_a_worker`]) keeps drawing the page
/// it has until this lands.
struct ShelfLoad {
    /// The channel the column is drawn on.
    channel: ShelfChannel,
    /// The column under the list's cursor. Empty where [`Self::row`] is held.
    column: String,
    /// The settings row whose typed value is drawn, when the preview is a row's.
    row: Option<&'static str>,
    /// The edits that put it there, onto the kept spec.
    ///
    /// Nothing replaces the kept page while this loads: every edit to it (a
    /// switch, a settings row, an undo, another column, a restack in columns),
    /// a version drawn and a document handed over either lets a kept load land
    /// first or drops a preview's. What may change meanwhile is the page's layout, which the pane
    /// writes into its spec as it resizes, and a landed page takes the layout
    /// drawn now.
    edits: Vec<ChartEdit>,
    /// The plot to keep it on once it lands, when a keep asked for it before it
    /// had.
    keep: Option<usize>,
    /// Where the worker sends the page.
    answer: std::sync::mpsc::Receiver<LoadedPage>,
}

/// **Load a page from `spec`**, set to what the window decided about the page
/// it replaces: its viewport, ink mode, the profiled columns the region names
/// read, and whether it is stacked in columns. `dir` is the base the first load
/// resolved relative `file:` sources against.
fn load_page(
    spec: brightfield_spec::ast::Spec,
    dir: Option<&std::path::Path>,
    viewport: brightfield_spec::layout::Rect,
    mode: Mode,
    region_columns: Vec<crate::regions::KnownColumn>,
    stacked: bool,
) -> LoadedPage {
    LiveDashboard::load(spec, dir).and_then(|mut live| {
        live.set_viewport(viewport);
        live.set_mode(mode);
        live.set_region_columns(region_columns);
        live.set_column_stacked_flag(stacked);
        live.present().map(|composed| (live, composed))
    })
}

/// A page asked of [`ShelfWorker`]: what [`load_page`] takes, and where to send
/// the page.
struct PageRequest {
    spec: brightfield_spec::ast::Spec,
    dir: Option<std::path::PathBuf>,
    viewport: brightfield_spec::layout::Rect,
    mode: Mode,
    region_columns: Vec<crate::regions::KnownColumn>,
    stacked: bool,
    send: std::sync::mpsc::Sender<LoadedPage>,
}

/// **The one thread the shelf's pages load on.**
///
/// A load opens a DuckDB session over the chart's data and runs every mark, and
/// one already running cannot be stopped. A cursor held down on a column list,
/// or a title typed into a settings row, asks for a page on almost every frame;
/// a thread for each would run dozens of loads at once, each holding its own
/// copy of the data, and the page finally wanted would wait behind them all. So
/// one load runs at a time, and a request made meanwhile waits in a single slot,
/// where a newer request replaces it. The thread ends when the slot is empty.
#[derive(Default)]
struct ShelfWorker {
    /// The newest request not yet taken.
    next: std::sync::Arc<std::sync::Mutex<Option<PageRequest>>>,
    /// Whether a thread is serving the slot.
    busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// How many loads have begun, for a test that holds requests made during a
    /// load to one more.
    begun: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Each worker started and not yet seen to finish, so dropping the worker
    /// waits for any in-flight DuckDB load to finish.
    workers: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Drop for ShelfWorker {
    fn drop(&mut self) {
        self.withdraw();
        let workers = std::mem::take(
            &mut *self
                .workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        crate::data_grid::join_preview_workers(workers);
    }
}

impl ShelfWorker {
    /// Ask for `request`'s page, replacing any request still waiting. `Err`
    /// when no thread could be started to serve it; the request is withdrawn.
    fn ask(&self, request: PageRequest) -> std::io::Result<()> {
        use std::sync::atomic::Ordering;
        *self
            .next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(request);
        if self.busy.swap(true, Ordering::AcqRel) {
            // The thread serving the slot takes it once its load finishes.
            return Ok(());
        }
        let (next, busy, begun) = (self.next.clone(), self.busy.clone(), self.begun.clone());
        let spawned = std::thread::Builder::new()
            .name("shelf-page".to_string())
            .spawn(move || Self::serve(&next, &busy, &begun));
        match spawned {
            Ok(worker) => {
                let mut workers = self
                    .workers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                workers.retain(|w| !w.is_finished());
                workers.push(worker);
            }
            Err(e) => {
                self.next
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                self.busy.store(false, Ordering::Release);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Take back the request waiting in the slot, if one is: its page is no
    /// longer wanted. A load already running runs to its end.
    fn withdraw(&self) {
        self.next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    /// Load the slot's requests, newest first, until it is empty.
    fn serve(
        next: &std::sync::Mutex<Option<PageRequest>>,
        busy: &std::sync::atomic::AtomicBool,
        begun: &std::sync::atomic::AtomicUsize,
    ) {
        use std::sync::atomic::Ordering;
        let take = || {
            next.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        loop {
            if let Some(r) = take() {
                begun.fetch_add(1, Ordering::Relaxed);
                let PageRequest {
                    spec,
                    dir,
                    viewport,
                    mode,
                    region_columns,
                    stacked,
                    send,
                } = r;
                // A load that panics fails its own request and no other: the
                // thread goes on serving the slot, so a keep waiting on a later
                // load is not left waiting on a thread that has gone.
                let page = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    load_page(
                        spec,
                        dir.as_deref(),
                        viewport,
                        mode,
                        region_columns,
                        stacked,
                    )
                }))
                .unwrap_or_else(|_| Err("loading the chart's page failed".to_string()));
                // A request replaced since has dropped its receiver.
                let _ = send.send(page);
                continue;
            }
            busy.store(false, Ordering::Release);
            // A request put in after the slot was found empty, whose asker saw
            // this thread still busy, is served here unless another thread has
            // since started for it.
            let waiting = next
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            if !waiting || busy.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    }
}

/// **A column the shelf's list is drawing on a channel and has not kept.**
///
/// The page is drawn from the previewed spec while the cursor is on the
/// column, and [`ChartDoc::live_dashboard`] is that page. What this holds is
/// what the preview replaced — the live session and the composition of the
/// kept spec — so backing out puts that page back as it stood, without a load,
/// and a cursor moved on to another column is put on the kept spec and not on
/// the column before it. A preview abandoned leaves the kept spec as it was,
/// because the kept spec was never edited: the preview's edits went onto a
/// copy.
struct ShelfPreview {
    /// The channel the column is drawn on.
    channel: ShelfChannel,
    /// The column under the list's cursor. Empty where [`Self::row`] is held.
    column: String,
    /// The settings row of `channel`'s axis whose typed value is drawn, when the
    /// preview is a row's and not a column's.
    row: Option<&'static str>,
    /// The edits that put it there, onto the kept spec, in the order
    /// [`crate::shelf_edit`] made them: what keeping it adds to the edits Save
    /// writes.
    edits: Vec<ChartEdit>,
    /// The page of the kept spec: its live session and its composition.
    kept: (LiveDashboard, Composed),
}

/// One column kept from the shelf's list, or one step back to a saved version,
/// as undo takes it back.
struct KeptShelfEdit {
    /// What the edit did, in the shelf's words: `x axis: longitude →
    /// median_income`. What the status band names.
    words: String,
    /// How many of [`ChartDoc::pending_edits`] keeping it added, which undo
    /// takes off the end again.
    added: usize,
    /// Whether the spec snapshot in `before` was stacked by
    /// [`LiveDashboard::set_column_stack`].
    stacked: bool,
    /// For a step back, the unsaved change it went over, which undo puts back
    /// whole; `None` for a column kept.
    unstep: Option<Unstep>,
}

/// **What a step back went over**: the edits held and the version stepped back
/// to before it, put back by `u` as they stood
/// (`enter_on_an_earlier_version_then_u_draws_the_unsaved_edit_again`).
struct Unstep {
    pending: Vec<ChartEdit>,
    stepped: Option<SteppedBack>,
}

/// **What a Save writes and what it replaces**: [`ChartDoc::save_text`]'s
/// answer, which a Save writes and a close without saving records.
struct SaveText {
    /// The chart file.
    target: std::path::PathBuf,
    /// The text on disk the write replaces: `None` for a chart file not there
    /// yet.
    replaced: Option<String>,
    /// The text the write puts there.
    text: String,
}

/// Write `text` as the panel file `path`, creating its folder when it is not
/// there, through [`save_spec_atomic`](brightfield_model::spec_save::save_spec_atomic):
/// the bytes are `text`'s, and a file already holding them is left untouched.
/// Answers the path written.
fn write_chart_text(path: &std::path::Path, text: &str) -> std::io::Result<std::path::PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    brightfield_model::spec_save::save_spec_atomic(text, path)?;
    Ok(path.to_path_buf())
}

/// Why a close without saving keeps nothing in a window given no store to keep
/// versions in, as the close question says it.
pub const NO_STORE: &str = "this window keeps no versions of its chart";

/// **The saved version the chart was stepped back to, as an unsaved edit.**
///
/// Its text is what Save writes, with the edits held since placed into it as
/// they would be placed into the file's own, so a step back writes the
/// version's recorded bytes and an edit made after it changes its own line and
/// no other (`an_edit_after_a_step_back_is_written_into_the_versions_text_on_its_own_line`).
struct SteppedBack {
    /// The version's id in the store.
    id: String,
    /// The text the store recorded for it.
    text: String,
}

/// **A saved version drawn while the Versions panel's cursor is on it**, and
/// the page it replaced, which `Esc` puts back.
///
/// It is a preview, as the shelf's column under the cursor is: nothing is
/// added to what Save writes, so the window's unsaved mark is as it was.
struct VersionShown {
    /// The version's id in the store.
    id: String,
    /// When the store recorded it: what the pane header's `as saved` names.
    at: std::time::SystemTime,
    /// The kind the store recorded it as, which the pane header's `as` names:
    /// `as saved`, or `as closed unsaved` for the chart a window closed
    /// without saving.
    kind: brightfield_protocol::chart_history::HistoryKind,
    /// The page drawn before the cursor moved: its live session and its
    /// composition.
    kept: (LiveDashboard, Composed),
}

/// **The kept shelf edits since the last Save, and the page each began from.**
///
/// The spec crate's [`UndoStack`] holds the specs and the barrier a Save sets;
/// what it cannot hold is what the shell says about an edit and how many of the
/// document's pending edits it made, so those are kept beside it, one for one.
/// [`Self::push`], [`Self::take`] and [`Self::seal`] each change both, which is
/// what keeps [`Self::words`] naming the edit [`Self::take`] would hand back
/// (`u_takes_back_the_colour_and_a_second_u_takes_back_x`).
///
/// A Save seals the stack ([`Self::seal`]): the edits before it are in the
/// file, and a `u` after it takes back none of them
/// (`after_a_save_u_takes_back_nothing_made_before_it`). A tile's switch seals
/// it too, because the specs here are whole snapshots: restoring one older than
/// a switch would take the switch back as well, and the pending edit it made
/// would stay on the list Save writes
/// (`u_takes_back_nothing_across_a_tiles_switch`).
#[derive(Default)]
struct ShelfUndo {
    stack: UndoStack,
    kept: Vec<KeptShelfEdit>,
}

impl ShelfUndo {
    /// Record a kept edit: `before` is the spec it was made to.
    fn push(&mut self, before: brightfield_spec::ast::Spec, edit: KeptShelfEdit) {
        self.stack.push(before);
        self.kept.push(edit);
    }

    /// The last kept edit's words, or `None` where no kept edit is left to take
    /// back.
    fn words(&self) -> Option<&str> {
        self.kept.last().map(|k| k.words.as_str())
    }

    /// Take back the last kept edit: the spec it was made to, and the edit.
    fn take(&mut self) -> Option<(brightfield_spec::ast::Spec, KeptShelfEdit)> {
        match self.stack.undo() {
            UndoOutcome::Restored(spec) => self.kept.pop().map(|edit| (*spec, edit)),
            UndoOutcome::NothingToUndo | UndoOutcome::PastCommitBarrier => None,
        }
    }

    /// Seal what is kept: nothing before this can be taken back.
    fn seal(&mut self) {
        self.stack.commit_barrier();
        self.kept.clear();
    }
}

/// **An operation being made**: which operation, its draft as it stands, and
/// where it was started from. It lives on the document from the start to the
/// keep or the Esc, so the grid, the inspector and the window read one state.
#[derive(Clone, Debug)]
pub struct Making {
    /// The operation.
    pub spec: &'static crate::operation_ui::OperationUi,
    /// Its draft as it stands.
    pub draft: crate::operation_ui::Draft,
    /// Where it was started from.
    pub start: crate::operation_ui::Start,
    /// The column it was started on, when it was started on one.
    pub column: Option<String>,
    /// The kept step it corrects, when it was started over the grid of a kept
    /// step of the same operation: keeping it replaces that step in place.
    pub corrects: Option<String>,
    /// What the draft was begun from, for its suggestions and its form.
    pub with: crate::operation_ui::BegunWith,
    /// What its in-place field offers for the value being typed.
    pub suggestions: Vec<String>,
    /// The suggestion the arrow keys are on.
    pub suggestion: Option<usize>,
    /// Whether the value its in-place field edits is selected whole, as it is
    /// when the field opens on a value or Tab moves to one: the first text
    /// typed replaces it, and Backspace empties it.
    pub whole: bool,
    /// The answer to the draft as it stands, once it has come, for its form.
    pub answer: Option<crate::operation_ui::DraftAnswer>,
    /// What its form asked for on the last frame it was drawn.
    pub form_event: crate::operation_ui::FormEvent,
}

impl Making {
    /// **The form the operation asks with now**, when it has one: always for an
    /// operation kept on Enter, and for one kept at once only while it corrects its
    /// kept step. The first draft of an operation kept at once asks for nothing, so
    /// an edit made in a form while it is read would be kept without Enter
    /// (`dedupe_rows_shows_no_form_before_its_step_is_kept`).
    #[must_use]
    pub fn form(
        &self,
    ) -> Option<
        fn(
            &mut crate::operation_ui::Draft,
            &mut egui::Ui,
            &crate::operation_ui::FormCx<'_>,
        ) -> crate::operation_ui::FormEvent,
    > {
        let asks =
            self.spec.keeps == crate::operation_ui::Keeps::OnEnter || self.corrects.is_some();
        self.spec.form.filter(|_| asks)
    }
}

/// What the Editor drew on a frame: its title, its text, and whether the text
/// could be edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorDrawn {
    /// The pane's title: a file's name, or a step's.
    pub title: String,
    /// The text on the surface.
    pub text: String,
    /// Whether the surface was read-only.
    pub read_only: bool,
}

/// One piece of work a Save records through arc
/// ([`ChartDoc::pending_in_order`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingWork {
    /// The applied grid view: its condition, then its order.
    View,
    /// The kept statement of this name.
    Typed(String),
    /// The removal of the recorded step of this name.
    Remove(String),
}

/// How a step kept and not yet saved is named to a reader, in the close
/// question and on the version a close without saving keeps: `SQL step ·
/// <name>` for a statement, and `<long name> · <name>` for a step an operation
/// made.
fn kept_words(step: &crate::typed_sql::TypedStep) -> String {
    match &step.operation {
        Some(request) => format!("{} \u{b7} {}", request.long_name, step.name),
        None => format!("SQL step \u{b7} {}", step.name),
    }
}

/// How a step removed and not yet saved is named to a reader: in the close
/// question, and on the version a close without saving keeps.
fn removal_words(step: &str) -> String {
    format!("Removed step \u{b7} {step}")
}

/// A chart document's chart, taken out while a draft is drawn in its place:
/// what [`ChartDoc::unstash`] puts back.
pub(crate) struct ChartStash {
    composed: Composed,
    live: Option<LiveDashboard>,
    spec_path: Option<std::path::PathBuf>,
    authored: Option<Authored>,
    stacked_tiles: Option<usize>,
    unread_chart: Option<std::path::PathBuf>,
    protocol_tables: Vec<String>,
    drawn_over: Option<crate::dashboard_file::DrawnOver>,
    active_selections: Vec<(String, ComponentPath)>,
}

/// The chart view's **document**: the composited dashboard, the canvas it
/// rasters into, and the chart state the panes read.
///
/// No [`Item`] holds a handle to it — the shell hands out exactly one
/// `&mut ChartDoc`, for the duration of one pane's draw. That is why the canvas
/// host lives here rather than inside the canvas pane: the rail writes state
/// the chart pane reads, so that state belongs to the view rather than to
/// either pane.
pub struct ChartDoc {
    /// The verbs a key performed in one of the document's panes since the
    /// window last took them: the editor's Save.
    keys_answered: Vec<&'static str>,
    /// The composited Vello dashboard and its logical size.
    pub composed: Composed,
    /// **What the pointer is resting on**, or `None` on a frame where it is
    /// moving, is over no plot, or came to rest with no mark inside the hit
    /// radius.
    ///
    /// Written by the chart pane's hover gate and read back by it one line
    /// later to draw the panel. It rides on the document rather than inside
    /// [`crate::chart_item::ChartItem`] for the reason [`Self::gesture_ink`]
    /// does: it is the *answer* a gesture produced, and an answer nothing
    /// outside the pane can see is one a GPU-free test has to infer from
    /// pixels. The gate's own edge detectors — where the pointer was last
    /// frame, where the last read was taken — stay view-local, because they
    /// are the pane's memory rather than the document's state.
    pub hover_readout: Option<HoverReadout>,
    /// The content box the chart pane was last handed, in window-space logical
    /// points — `None` until a frame has been laid out.
    ///
    /// Written by the chart pane before it looks for a texture, so it is
    /// observable on a *headless* document. That is what lets a GPU-free test
    /// hold [`chart_window_size`](crate::window::chart_window_size) to the box
    /// the dock actually produces, rather than to a second copy of the same
    /// arithmetic — which is the only kind of assertion that could have caught
    /// this window clipping its own raster.
    pub viewport: Option<egui::Rect>,
    /// **The boxes this document's page is drawn in**, when a canvas is
    /// drawing one page across two panes — see [`PaneViews`].
    ///
    /// `None` for a document drawn in one view, which is what an authored
    /// spec gets — `an_authored_spec_still_draws_one_pane`. Written by the
    /// canvas each frame *before* the pane draws, because it is a fact about
    /// the layout the frame chose rather than about the document.
    pub pane_views: Option<PaneViews>,
    /// **What the grid's table laid out**, as of the frame it drew in — see
    /// [`crate::data_grid::TableDrawn`].
    ///
    /// Written by the grid, read by whichever frame around it draws the
    /// readout of how much of the table is on screen. It lives on the document
    /// rather than on the pane for the reason [`Self::raster_rect`] does: the
    /// shell hands out one `&mut ChartDoc` for the duration of one pane's
    /// draw, so a fact one pane records and another reports has to pass
    /// through here.
    ///
    /// **One slot, because there is one grid.** The table is one
    /// [`crate::data_grid::DataGridItem`] under one id, drawn in one place per
    /// frame — beside the hero, or as the node's grid view — so there is one
    /// record to keep. [`Self::tables_filed`] counts the filings a
    /// frame made, which is how a second grid drawn in the same frame is seen
    /// rather than silently overwriting the first. Cleared at the start of each
    /// frame by [`Self::begin_grid_frame`], so a grid that drew nowhere this
    /// frame answers `None` rather than last frame's rect. Read it back
    /// through [`Self::grid_drawn`].
    pub table_drawn: Option<crate::data_grid::TableDrawn>,
    /// How many tables the grid filed into [`Self::table_drawn`] this frame —
    /// one when the grid drew, zero when it drew nowhere, and two when a frame
    /// drew the grid twice, which is the defect this exists to make visible.
    pub tables_filed: usize,
    /// **The grid pane's layout switch, as this frame drew it** — see
    /// [`LayoutSwitchDrawn`]. `None` on a frame whose canvas drew no grid
    /// pane: cleared by [`Self::begin_controls_frame`], which the window calls
    /// at the start of each frame, and written by each frame that draws the
    /// pane. A rect left standing from a previous frame aims a click at a
    /// control that is no longer there, and names one in
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls).
    pub grid_layout_switch: Option<LayoutSwitchDrawn>,
    /// The grid pane header's scale switch (`auto · linear · log · symlog`),
    /// drawn in columns views (`List` and `Charts`) and cleared at the head of
    /// each frame in [`Self::begin_controls_frame`].
    pub grid_scale_switch: Option<GridScaleSwitchDrawn>,
    /// **Sortable heading strip** drawn above the column list or chart rows on
    /// the last frame, in window-space logical points.
    pub column_heading_strip: Option<crate::column_rows::HeadingStripDrawn>,
    /// **What the transposed layout's rows stated**, in tile order, one entry
    /// per row the last frame drew.
    ///
    /// The cells are drawn by the band's own painter at
    /// [`GridDensity::Row`](crate::column_header::GridDensity::Row), so this
    /// is the same record the grid's header band leaves and carries the same
    /// numbers. Empty on a frame that drew the file's rows instead, and
    /// emptied rather than left standing for the reason above.
    pub transposed_rows: Vec<crate::column_header::ColumnBandDrawn>,
    /// **Full chart-row geometry** recorded by `column_rows` on the last frame,
    /// in the active sort order.
    pub column_rows_drawn: Vec<crate::column_rows::ChartRowDrawn>,
    /// **Column list geometry** recorded by `column_list` on the last frame
    /// when in List layout.
    pub column_list_drawn: Option<crate::column_list::ColumnListDrawn>,
    /// **Per-plot re-homed target rects** in window coordinates for plots drawn
    /// inside `pane_views.second` in sorted or custom row layouts. Indexed
    /// identically to `composed.plots`. When empty, `PaneViews::moved` applies
    /// uniformly as before.
    pub rehomed_plots: Vec<Option<egui::Rect>>,
    /// **Which density the grid pane's column header band draws at**, or
    /// `None` for the plain header this module drew before the band existed.
    ///
    /// The density follows where the pane is rather than what is in it, and
    /// the pane cannot see where it is: the item is handed the document and
    /// the workbench's per-draw context, and neither says whether this draw is
    /// the grid pane beneath the hero or the grid as the canvas's whole view. So
    /// the canvas writes it here before it draws, the way it writes
    /// [`Self::pane_views`] and [`Self::wheel_taken`], and the item reads it
    /// back.
    ///
    /// Written at **every** branch of the canvas that draws a chart body, not
    /// only at the two that draw the grid — a density left standing from a
    /// previous frame is a grid drawing full beneath the hero, or compact as
    /// the view. `the_grid_beneath_the_hero_draws_the_compact_band` and
    /// `the_grid_as_the_canvas_view_draws_the_full_band` read the two, and
    /// `a_table_with_no_column_facts_draws_the_plain_header` reads the third.
    pub grid_density: Option<crate::column_header::GridDensity>,
    /// **Where the grid's cursor is** — one cell of the table, so a row and a
    /// column at once — or `None` before a press has put it on a cell.
    ///
    /// On the document rather than in the grid pane because what reads the
    /// cursor's column and value is another pane, and the shell hands out one
    /// `&mut ChartDoc` per pane draw. Written by the grid on a press and by
    /// [`Self::move_grid_cursor`] on a key; cleared when the document is
    /// replaced, since it named a cell of the replaced document's table. It
    /// is not the selection — see [`crate::data_grid::GridCursor`].
    pub grid_cursor: Option<crate::data_grid::GridCursor>,
    /// Whether the grid's next draw scrolls so the cursor's cell is drawn. Set
    /// by a key's move and spent by that draw — see
    /// [`crate::data_grid::TableCursor::reveal`].
    pub grid_cursor_reveal: bool,
    /// **The view the data grid reads through** — a condition and an order
    /// over the step in front, applied to the grid's rows and to nothing else.
    /// The charts on the same step keep the rows the load gave them. Empty
    /// means the whole table. It is not in any file until a Save records it,
    /// so a non-empty view marks the document unsaved
    /// ([`Self::grid_view_unrecorded`]); cleared when the document is
    /// replaced, since it named rows of the replaced document's table. After
    /// a Save that recorded the condition and was refused the order, it keeps
    /// both: the condition is held as recorded ([`Self::grid_condition_held`])
    /// and the order waits for the next Save.
    grid_view: brightfield_engine::RowsView,
    /// **The step the view's condition was recorded as, while the order is
    /// not**: a Save recorded the condition and arc refused the order. The
    /// grid keeps showing both, the condition reads as recorded, and the order
    /// is recorded on this step's table by the next Save. `None` otherwise,
    /// since a view recorded whole leaves the row.
    grid_condition_held: Option<String>,
    /// Set when the applied view has just become fully recorded, or a kept
    /// statement has been recorded, so the window takes on the Protocol the
    /// folder now holds; see [`Self::take_pending_settled`].
    pending_settled: bool,
    /// **The statements kept from the palette and not yet saved**, in the
    /// order the Protocol lays them out after its recorded steps. No file
    /// holds them until a Save records them, so any marks the document
    /// unsaved ([`Self::has_unsaved_work`]); cleared when the document is
    /// replaced.
    typed: Vec<crate::typed_sql::TypedStep>,
    /// The order stamp each of [`Self::typed`] was kept with, index for index.
    typed_stamps: Vec<u64>,
    /// **The recorded steps removed from the spine and not yet saved**, each
    /// with the order stamp it was removed with. A removal is a draft like a
    /// kept statement: the step stays in `arcform.yaml`, struck through on the
    /// spine, until a Save takes it out, so any marks the document unsaved;
    /// cleared when the document is replaced.
    removing: Vec<(String, u64)>,
    /// The order stamp the grid view was last applied with.
    grid_view_stamp: u64,
    /// **The YAML editor's buffer, while it holds edits its file does not**:
    /// the file it edits and its text. The editor holds its buffer as pane
    /// state, which the window cannot reach, so the editor leaves it here
    /// whenever it changes, and a close without saving keeps it as a version
    /// ([`Self::editor_buffer`]).
    editor_buffer: Option<(std::path::PathBuf, String)>,
    /// **The SQL of the step in front**, for the Editor to show read-only: the
    /// step's name and its text. The window sets it each frame, since which
    /// step is in front is the window's to know and the editor holds no handle
    /// on the window ([`Self::step_sql`]).
    step_sql: Option<(String, String)>,
    /// What the Editor drew on its last frame, left here by the pane for a
    /// reader that cannot reach pane state ([`Self::editor_drawn`]).
    editor_drawn: Option<EditorDrawn>,
    /// Set whenever the editor writes its buffer so the status band resets the
    /// `"editor-saved"` transient clock on a repeated save within `SAVE_ACK_MS`.
    editor_saved_notice: bool,
    /// The operation being made, from its start until it is kept or dropped
    /// ([`Self::making`]).
    making: Option<Making>,
    /// What a column header's parts and the operations' in-place field did
    /// and drew ([`crate::operation_ui::header`]).
    pub(crate) header: crate::operation_ui::header::HeaderState,
    /// Whether the next `save-spec` the editor performs is the window's, made
    /// away from the editor, and what that save did once it has run: the
    /// window cannot reach the editor's report any other way.
    editor_save_ask: bool,
    editor_save_report: Option<crate::editor::SaveReport>,
    /// **Whether a view applied to the grid is a step of the Protocol**, a
    /// draft a Save records: true for a table's rows, false for rows no
    /// manifest step makes, such as a model's join, where a view only shows
    /// the rows and there is no table to record it on. Set again whenever the
    /// document is replaced.
    views_are_steps: bool,
    /// **The chart file this document was opened past without adopting it**, because it would
    /// not parse or load ([`Self::set_unread_chart`]): the document shows the generated dashboard
    /// instead. A Save to that file writes the generated text with the edits placed into it, and
    /// keeps the unread text as the version it replaces; nothing is placed into the unread text.
    /// Cleared by the Save that replaces it, and whenever the document is replaced.
    unread_chart: Option<std::path::PathBuf>,
    /// The next order stamp: one counter for kept statements and applied grid
    /// views, so what was made first can be recorded first.
    next_stamp: u64,
    /// **The row at the grid's foot**: the field being edited, the preview
    /// the grid reads while it is, and what the band drew. Cleared when the
    /// document is replaced, with the view it edits.
    pub(crate) grid_foot: crate::grid_foot::FootState,
    /// **The first page of a generated step nobody has run**, while the grid
    /// shows that step: the window sets it from what the canvas holds, and
    /// the grid draws it in place of the session's rows. See
    /// [`crate::data_grid::GridPreview`].
    pub(crate) grid_preview: Option<crate::data_grid::GridPreview>,
    /// The largest data file a preview reads, in bytes on disk.
    pub(crate) preview_file_limit: u64,
    /// The preview pages read so far and the read under way, kept across
    /// visits to a step's grid. See [`crate::data_grid::PreviewReads`].
    pub(crate) preview_reads: crate::data_grid::PreviewReads,
    /// **What the operation panel reads**: the table the node in view makes,
    /// and the description of the operation in hand as the window last handed
    /// it over. See [`crate::operation_panel`].
    pub(crate) operation: crate::operation_panel::OperationState,
    /// **Whether a pointer gesture is holding a page origin**, as of the last
    /// frame the chart pane drew.
    ///
    /// Written by the chart pane's gesture machine, read by the canvas before
    /// it applies the wheel, and the mirror of [`Self::wheel_taken`]: that one
    /// carries "the canvas has taken this wheel" inwards, this one carries "a
    /// gesture is in progress" outwards. A drag latches the origin the page
    /// was drawn at when the button went down and reads every later frame's
    /// pointer against it, so moving the page under a live gesture leaves the
    /// numbers pointing at tiles the hand never touched while the picture says
    /// otherwise — `a_wheel_during_a_drag_does_not_move_the_column`.
    ///
    /// It is one frame old where the canvas reads it, because the canvas
    /// decides the scroll before the pane it hands the page to has drawn.
    /// That is the right age: the frame a press lands on has already chosen
    /// its scroll, and the press latches the origin that frame drew.
    pub gesture_latched: bool,
    /// **Where the transient gesture's ink is**, in window-space logical
    /// points — `None` on a frame with no gesture in progress.
    ///
    /// The rect the brush rectangle is painted at, recorded on the frame the
    /// pane draws whether or not there is a device behind the document to
    /// paint it with. Recorded rather than re-derived: it comes from the same
    /// value the painter is handed, in one expression, so a test can hold the
    /// ink to the origin the gesture latched instead of holding a second copy
    /// of the arithmetic to itself — `the_brush_rectangle_stays_where_the_hand_is`.
    pub gesture_ink: Option<egui::Rect>,
    /// **Whether this frame's wheel travel already has a consumer.**
    ///
    /// The canvas takes the wheel when the pointer is over the pane that
    /// scrolls, and a wheel event with two consumers is one gesture doing two
    /// things — it scrolled the column and zoomed the plot under the cursor at
    /// the same time. Written by the canvas each frame, read by the chart
    /// pane's gesture machine, and false on every frame nobody claims it.
    pub wheel_taken: bool,
    /// **Whether the hero's axes are click targets this frame.** The window
    /// clears it at the head of every frame and sets it when it has drawn the
    /// shelf band: an axis is a way into its settings only where the band is
    /// drawn, because the band and the axes are authoring chrome and a capture,
    /// or a dashboard shown for reading, draws neither. False means a click on
    /// an axis is the canvas's, as it was before the axes were targets.
    pub axis_targets_live: bool,
    /// **Whether colour's list is open this frame**, on either of its tabs, so the
    /// chart rings the hero's legend in colour's hue. Cleared at the head of each
    /// frame with [`Self::axis_targets_live`] and set with it where the shelf band
    /// is carved: the ring is authoring chrome and a frame that draws no band
    /// draws no ring.
    pub colour_list_open: bool,
    /// **Which positional axis's shelf list is open this frame** (`Channel::X` or
    /// `Channel::Y`), on any of its tabs, so the chart marks that axis line's
    /// outer edge with a bar in the channel's hue. Cleared at the head of each
    /// frame with [`Self::axis_targets_live`] and set with it where the shelf band
    /// is carved.
    pub axis_list_open: Option<brightfield_render::channel::Channel>,
    /// Whether the shelf band currently holds keyboard focus (`e` pressed or a
    /// shelf list open), so axis action tooltips omit the `e` shelf-entry prefix
    /// once the shelf already owns `x` and `y`. Cleared at the head of each
    /// frame with [`Self::axis_targets_live`].
    pub shelf_holds_keys: bool,
    /// The open shelf list's channel, tab and typing state this frame, if any.
    /// Cleared at the head of each frame with [`Self::axis_targets_live`].
    pub shelf_list_state: Option<ShelfListState>,
    /// Current values of the three settings rows reachable from the hero's x and
    /// y axes (`title`, `format`, `range`), read from the shelf's settings on
    /// frames that draw the shelf band.
    pub axis_row_values: AxisRowValues,
    /// **What axis hover tint, bar, tooltip and open-list marker the hero drew
    /// this frame.** Cleared at the head of every frame and on document swaps,
    /// and populated by the chart pane from the exact rects it paints.
    pub axis_chrome: AxisChromeDrawn,
    /// The axis part a press landed on, waiting for the window, which opens that
    /// axis's settings on the part's row. Written by the chart pane's gesture
    /// machine, taken by [`Self::take_axis_request`].
    axis_request: Option<crate::pipeline::AxisHit>,
    /// The rect the raster was presented into last frame, in window-space
    /// logical points — the box the legend must never enter. Recorded for the
    /// reason [`Self::viewport`] is: the no-legend-overlaps-data exercise
    /// holds disjointness over rects a real layout pass produced.
    pub raster_rect: Option<egui::Rect>,
    /// The band the hero's legend at its right occupied last frame, in
    /// window-space logical points — `None` when the hero draws no legend
    /// there, which is itself an assertable fact. Inside the raster, beside
    /// the hero's rect: the hero gave the band up out of its own box.
    pub legend_rect: Option<egui::Rect>,
    /// **Each histogram tile's scale switch, as the last frame drew it** — see
    /// [`ScaleSwitchDrawn`].
    ///
    /// Rewritten on every frame the chart pane draws, whether or not there is
    /// a device behind the document to paint with, and empty for a document
    /// whose tiles the generator never named (an authored spec, a capture, a
    /// shipped start). A stale entry would aim a click at a control that is no
    /// longer there, which is the same failure [`Self::raster_rect`] clears
    /// itself against each frame.
    pub scale_switches: Vec<ScaleSwitchDrawn>,
    /// **Each grouped histogram's normalise control, as the last frame drew
    /// it** — the sibling list to [`Self::scale_switches`], written by the
    /// chart pane as it draws and read by a GPU-free test.
    pub normalise_switches: Vec<NormaliseSwitchDrawn>,
    /// **Each regions switch, as the last frame drew it**: one on every plot
    /// whose regions can be drawn, written by the chart pane as it draws.
    pub regions_switches: Vec<RegionsSwitchDrawn>,
    /// **Each note under a keyed map, as the last frame wrote it** — see
    /// [`UnmatchedNoteDrawn`]. Rewritten on every frame the chart pane draws.
    pub unmatched_notes: Vec<UnmatchedNoteDrawn>,
    /// **The controls the chart pane drew this frame, each with its name** —
    /// the toolbar's buttons by their labels, and each tile's scale and
    /// normalise states by their words, at what the pane's clip leaves of
    /// each state and not at all for a state it clips away.
    ///
    /// Cleared by [`Self::begin_controls_frame`], which the window calls at
    /// the start of each frame, rather than by the pane, because a frame whose
    /// canvas holds the graph does not draw this pane, and a list left
    /// standing would name controls that are not on the screen. Read into
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls).
    pub controls: Vec<brightfield_workbench::chrome::NamedControl>,
    /// Where the inspector's Column section drew the selected column's
    /// distribution bar on the last frame that drew it. Cleared by
    /// [`Self::begin_controls_frame`], as [`Self::controls`] is.
    pub(crate) column_bar: Option<egui::Rect>,
    /// Where each interval slider's track was drawn last frame, as
    /// `(control key, rect)` in window-space logical points — empty until a
    /// frame has laid the rail out, and empty for a spec that declares none.
    ///
    /// Recorded for the reason [`Self::viewport`] is, one level in: an
    /// assertion worth making about a drag is one that aims a real pointer at
    /// the widget a person would grab, and a coordinate typed by hand against
    /// a layout nothing derived it from stops landing the first time a row
    /// height moves, with no test going red.
    pub interval_slider_rects: Vec<(String, egui::Rect)>,
    /// **How many tiles stand in the column beside the hero**, when this
    /// document is a generated dashboard laid out as a hero and a column —
    /// `None` for a document that is one picture, which the canvas draws as
    /// one pane.
    ///
    /// It rides on the document because the canvas has to decide, before it
    /// draws anything, whether the region is one pane or a pane group, and the
    /// only body that knows is the generator that laid the page out. Deriving
    /// it from the composed plots' rects instead would be reading the answer
    /// off the geometry the answer produced.
    stacked_tiles: Option<usize>,
    /// **The declared widths the live page's hero and its column of tiles are
    /// laid out by**, in logical points.
    ///
    /// A constrained `hconcat` shares its residual out in proportion to its
    /// items' declared widths, so this pair is how the shell asks for a
    /// different split of one page without a second spec: the emitted values
    /// — [`crate::dashboard::HERO_WIDTH`] and
    /// [`crate::dashboard::COLUMN_TILE_WIDTH`] — are the default and are
    /// written back unchanged, so a document nobody transposed is laid out
    /// exactly as its own source says.
    page_widths: (f32, f32),
    /// The floor the composed page's height is held at, in logical points.
    ///
    /// Zero but for a dashboard drawn with its grid transposed, whose rows
    /// have a height floor: the page grows past the pane and the canvas
    /// scrolls it. See [`crate::dashboard::row_stack_extent`].
    min_page_height: f32,
    column_tile_height: Option<f32>,
    plot_placements: Option<Vec<crate::pipeline::PlotPlacement>>,
    /// How this document's picture was chosen, when a chart kind chose it —
    /// see [`Authored`]. Written by the open-a-data-file path, cleared by
    /// [`ChartDoc::open`] with the rest of the outgoing document's state.
    authored: Option<Authored>,
    /// The spec file this dashboard was composed from, when a named file
    /// composed it — what the spec editor opens beside the live chart.
    /// `None` for the shipped starts and the in-memory composes of the test
    /// and capture tiers, whose dashboards have no file behind them.
    pub spec_path: Option<std::path::PathBuf>,
    /// The tables an arc Protocol's panel reads from the Protocol's database,
    /// when this document is such a panel opened against a snapshot of them:
    /// the `data:` entries [`with_protocol_tables`](crate::protocol_panels::with_protocol_tables)
    /// added, which [`Self::save_chart_at`] takes out of what it writes. Empty
    /// for every other document; cleared by [`ChartDoc::open`].
    pub protocol_tables: Vec<String>,
    /// What this document is drawn over, when it is a chart or dashboard read
    /// from its own file in a Protocol's `charts/` or `dashboards/` folder:
    /// what its versions and an outside edit are read with. Set where such a
    /// file is opened; cleared by [`ChartDoc::open`].
    pub drawn_over: Option<crate::dashboard_file::DrawnOver>,
    /// The text a draft chart was loaded from, which no file holds yet: what
    /// the first Save of it places its edits into. Set by the window as it
    /// loads a draft; cleared by [`ChartDoc::open`].
    pub draft_text: Option<String>,
    /// Whether this document is a draft chart a cell was picked on, which no
    /// file holds: work [`Self::has_unsaved_work`] counts. Set by the window
    /// through [`Self::mark_draft_edited`]; cleared by [`ChartDoc::open`].
    draft_edited: bool,
    /// The work this document has in flight — engine queries mark themselves
    /// here, and the shell's one activity indicator reports from it. See
    /// `brightfield_workbench::activity` for why a synchronous query never
    /// draws a cue (and why that is the honest answer, not a gap).
    pub activity: ActivityLog,
    /// The mtime poll over this document's claimed files — the spec it was
    /// composed from and the `file:` data sources that spec names. Wired by
    /// [`ChartDoc::wire_watch`] when a named file composed the document;
    /// watches nothing otherwise.
    pub watch: FileWatcher,
    /// The live, session-holding dashboard behind this document, when the
    /// boot path loaded one. `None` for a one-shot composition (captures, the
    /// pixel tier, the shipped starts): every gesture entry point checks, so
    /// a still frame is still a still frame.
    live: Option<LiveDashboard>,
    /// Selections currently holding a committed gesture, as
    /// `(selection name, contributor)` — what `clear-selection` retracts.
    active_selections: Vec<(String, ComponentPath)>,
    /// Where each interval slider's handle is *right now*, and which of a
    /// drag's values are still owed a query. Public because the rail writes it
    /// and a headless test drives it; see [`crate::interval_drag`] for why the
    /// handle position cannot live in [`Self::composed`].
    pub interval_drags: IntervalDrags,
    /// Whether an input widget is being dragged on this frame — see
    /// [`Self::set_input_dragging`].
    input_dragging: bool,
    /// Why the last gesture failed to change the picture, if it did — read
    /// through [`Self::chart_fault`].
    ///
    /// Written by [`Self::apply_interaction`], which knows only that the
    /// engine refused, and RESTATED by [`Self::pump_navigation`], which knows
    /// what the refused gesture meant. A pan onto empty space fails as
    /// `no marks rendered successfully`; that is the mechanism, not the event,
    /// and the caller is the only place with enough context to say the event.
    interaction_fault: Option<ChartFault>,
    /// The sentence the status band says while an open settings field refuses
    /// its text. Derived each frame by the window from the open field's own
    /// refusal, and cleared as soon as the refusal clears or the list closes.
    shelf_refusal: Option<String>,
    /// The edits made to the live spec since the last Save, in the order they
    /// were made — what [`Self::has_unsaved_edit`] reads, and what
    /// [`Self::save_chart_at`] places into the text on disk.
    ///
    /// **The edits, and not the spec.** The live spec is what the picture was
    /// composed from and holds none of the comments in the file it came from;
    /// writing it out would lose them. Each edit is placed into the file's own
    /// text instead, as a change to one line.
    ///
    /// Pushed by [`Self::set_plot_attribute`] when a tile's switch rewrote the
    /// spec, and by [`Self::keep_shelf_column`] when the shelf's list kept a
    /// column; emptied by [`Self::open`], which replaces the document the
    /// edits were made to, and by a Save that wrote them. A column the shelf
    /// has previewed and not kept is not here: its edits are [`Self::shelf_preview`]'s
    /// until it is kept, and gone when it is backed out of.
    pending_edits: Vec<ChartEdit>,
    /// The ledger's Versions panel: what the store keeps of this chart file and
    /// what is not yet saved to it. See [`crate::versions`].
    versions: crate::versions::Versions,
    /// The saved version drawn while the Versions panel's cursor is on it, and
    /// the page it replaced. See [`VersionShown`].
    version_shown: Option<VersionShown>,
    /// The saved version the chart was stepped back to, whose text Save writes
    /// in place of the file's. See [`SteppedBack`].
    stepped_back: Option<SteppedBack>,
    /// The column the shelf's list is drawing on a channel and has not kept,
    /// and the page it replaced. See [`ShelfPreview`].
    shelf_preview: Option<ShelfPreview>,
    /// The shelf's page loading on a worker, when one is. See [`ShelfLoad`].
    shelf_load: Option<ShelfLoad>,
    /// Whether a keep asked for while its page loaded has landed since the
    /// window last rebound the shelf ([`Self::take_shelf_keep_landed`]).
    shelf_keep_landed: bool,
    /// Whether the shelf's pages load on a worker
    /// ([`Self::set_shelf_pages_on_a_worker`]).
    shelf_pages_on_a_worker: bool,
    /// The thread those pages load on. See [`ShelfWorker`].
    shelf_worker: ShelfWorker,
    /// The columns the shelf kept since the last Save, which `u` takes back one
    /// at a time. See [`ShelfUndo`].
    shelf_undo: ShelfUndo,
    /// The pan/zoom gesture in progress and the settle rule that decides when
    /// it becomes a query. Public because a headless test drives it through the
    /// same entry points the chart pane uses.
    pub nav: NavGesture,
    /// Which axes a navigation gesture may move — cycled from the keyboard, a
    /// property of the view rather than of the spec.
    pub axis_lock: AxisLock,
    /// Which plot the keyboard navigation verbs address. Follows the last plot
    /// a pointer gesture navigated, so `zoom-in` after a wheel zoom keeps
    /// working on the plot the hand was on; 0 until one has.
    nav_plot: usize,
    /// The last thing a navigation gesture REFUSED to do, and why — surfaced
    /// on the chart pane's subject so a categorical axis that will not pan says
    /// so instead of reading as a dead control. Cleared by the next gesture
    /// that does something.
    ///
    /// A **refusal**, never a failure: the gesture was understood and declined
    /// before anything was queried. A gesture that ran and could not be drawn
    /// is a different event with a different lifetime, and it goes to
    /// [`Self::interaction_fault`] and the window's banner instead.
    nav_notice: Option<String>,
    /// What each **tile** of a generated dashboard is of, in the composition's
    /// own plot order — one entry per plot, or empty for a document that was
    /// not generated from a data file.
    ///
    /// The order is the join. `Dashboard::to_spec` lays the tiles out in the
    /// order it chose them and the composition places its plots in the order
    /// the spec declares them, so plot *n* draws tile *n*'s column; this is
    /// that correspondence recorded once, at the point both are in scope,
    /// rather than re-derived from a plot's channel expression at click time.
    tile_columns: Vec<ColumnFacts>,
    /// What every column of the opened table is, in the file's own order —
    /// including the columns the dashboard declined, because the grid lists
    /// the table's columns rather than the dashboard's tiles.
    ///
    /// Set from the same `wire_columns` call [`Self::tile_columns`] is, so a
    /// window cannot move one without the other and the band cannot describe
    /// the previous file's table.
    column_facts: std::rc::Rc<crate::column_header::ColumnBandFacts>,
    /// [`Self::column_facts`] measured over the rows the grid's `where` keeps,
    /// with the condition they were measured under: the last answer the
    /// window's worker read, kept while a read of a newer condition is under
    /// way. See [`Self::grid_band_facts`].
    grid_rows_facts: Option<(String, std::rc::Rc<crate::column_header::ColumnBandFacts>)>,
    /// Cached FineType schema catalogue for the open document's bundle.
    catalogue: Option<std::sync::Arc<brightfield_engine::semantic::SchemaCatalogue>>,
    /// Which of them the inspector is showing, by index into
    /// [`Self::tile_columns`]. Set by a click on a tile, cleared with the
    /// document.
    selected_tile: Option<usize>,
    /// **The column picked by name that the dashboard draws no tile for**, so
    /// no index into [`Self::tile_columns`] can hold it: a free-text column or
    /// a key the generated dashboard declined. Held beside
    /// [`Self::selected_tile`], not with it: a tile selected takes the place of
    /// this one, and this one takes the place of a tile. A name that is a column
    /// of the table is held, which [`Self::column_facts`] answers, and a name
    /// the table has no column of is not.
    selected_untiled: Option<String>,
    canvas: CanvasSlot<CanvasKey>,
}

/// Everything the dashboard raster's pixels depend on.
///
/// The device size catches a resize or a HiDPI-scale change. `dark` catches a
/// theme switch: the base tone the scene is composited over is resolved for the
/// mode, so a raster held across a switch would keep the tone it was baked at.
/// Nothing switches mode mid-process today — the window takes a [`Mode`] at boot
/// and no code path changes it — so that field is correctness kept ahead of the
/// control that will exercise it, not a bug being fixed.
///
/// The scene itself is not in the key because it is composed once, before the
/// window opens, and never rebuilt.
///
/// **Deliberately not shared with the protocol view's key of the same name**,
/// though [`CanvasSlot`] itself now is. That one carries `expanded`, `flow` and
/// a layout `generation` as well, because a DAG re-lays-out under the user's
/// hands and a composed dashboard does not. Merging them would hand this view
/// three fields it has to remember to hold constant forever, and a cache-key
/// field nobody sets is a cache that silently never invalidates. The same note
/// is on the protocol side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanvasKey {
    dev_width: u32,
    dev_height: u32,
    dark: bool,
}

/// Why [`ChartDoc::save_chart_at`] did not write the chart. Each variant's
/// [`fmt::Display`](std::fmt::Display) is the reason the window says.
#[derive(Debug)]
pub enum ChartSaveError {
    /// Edits are held and the document has no file text to place them in: no
    /// chart file beside the Protocol and no spec file behind the document.
    NoText,
    /// The text the edits go into could not be read.
    Read {
        /// The file that would not read.
        path: std::path::PathBuf,
        /// The filesystem's answer.
        error: std::io::Error,
    },
    /// An edit could not be placed into the file's text, so none was written.
    Unplaced {
        /// The edit and the tile it was made on, as the private
        /// `ChartDoc::describe_edit` words them.
        edit: String,
        /// Why the text would not take it.
        refusal: brightfield_protocol::ChartTextRefusal,
    },
    /// The chart file could not be written.
    Write {
        /// The chart file the write was for.
        path: std::path::PathBuf,
        /// The filesystem's answer.
        error: std::io::Error,
    },
}

impl std::fmt::Display for ChartSaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoText => f.write_str("the chart has no file text to write the edit into"),
            Self::Read { path, error } => {
                write!(f, "could not read {}: {error}", path.display())
            }
            Self::Unplaced { edit, refusal } => {
                write!(f, "could not place {edit} in the chart file: {refusal}")
            }
            Self::Write { path, error } => {
                write!(f, "could not write {}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for ChartSaveError {}

/// The component path the data grid contributes its condition under.
///
/// It names no plot, so a chart never takes the grid's clause for its own
/// brush: the clause filters every chart, and only the grid retracts it.
pub const GRID_CONTRIBUTOR: &str = "grid";

/// The names of the conjunctive selections `spec` declares (`select:
/// crossfilter` or `select: intersect`). Both combine contributors with `AND`,
/// so publishing [`GRID_CONTRIBUTOR`] into them narrows charts reading them
/// and conjoins cleanly with any subsequent brush.
fn conjunctive_selection_names(spec: &brightfield_spec::ast::Spec) -> Vec<String> {
    use brightfield_spec::ast::ParamNode;
    use brightfield_spec::vocab::SelectionResolution;
    spec.params
        .iter()
        .filter_map(|(name, node)| match node {
            ParamNode::Selection(sel)
                if matches!(
                    sel.select,
                    SelectionResolution::Crossfilter | SelectionResolution::Intersect
                ) =>
            {
                Some(name.clone())
            }
            _ => None,
        })
        .collect()
}

/// Whether a mark of `plot` binds `channel` to an expression over `column` alone: the
/// columns the binding names (a bin's operand, an aggregate's column, the quoted or bare
/// identifiers of an SQL expression) are `column` and no other. `{ bin: { sql: '"revenue" / 1e9' } }`
/// qualifies for `revenue`, `"revenue" / "units"` does not, and `{ count: }` names no column.
fn expression_names_only(
    plot: &brightfield_spec::ast::PlotNode,
    channel: &str,
    column: &str,
) -> bool {
    let mut named = BTreeSet::new();
    for mark in crate::shelf_edit::marks_of(plot) {
        if let Some(brightfield_spec::ast::ValueOrParamRef::Value(value)) =
            mark.options.get(channel)
        {
            columns_named(value, &mut named);
        }
    }
    named.len() == 1 && named.contains(column)
}

/// The columns `value` names, into `out`.
fn columns_named(value: &SpecValue, out: &mut BTreeSet<String>) {
    use brightfield_spec::ast::BinOperand;
    match value {
        SpecValue::String(text) => {
            out.insert(text.clone());
        }
        SpecValue::Aggregate { column, .. } => out.extend(column.clone()),
        SpecValue::Bin { operand, .. } => match operand {
            BinOperand::Column(name) => {
                out.insert(name.clone());
            }
            BinOperand::Expression(sql) => sql_columns(sql, out),
        },
        SpecValue::Expression(node) => node.spans.iter().for_each(|span| sql_columns(span, out)),
        SpecValue::Array(items) => items.iter().for_each(|v| columns_named(v, out)),
        SpecValue::Object(map) => {
            for (key, v) in map {
                match v {
                    SpecValue::String(sql) if key == "sql" => sql_columns(sql, out),
                    _ => columns_named(v, out),
                }
            }
        }
        _ => {}
    }
}

/// The column names an SQL expression reads, as near as a scan without a parser can say: each
/// quoted identifier, with `""` read as a quote inside it, and each bare word, except a function
/// call (a word before `(`), a table's name before a `.`, the type after `::` or `AS`, and the
/// SQL keywords and type names in its list. Text in single quotes is a literal, and a number,
/// exponent and all, is no column.
fn sql_columns(sql: &str, out: &mut BTreeSet<String>) {
    const WORDS: [&str; 34] = [
        "and", "or", "not", "null", "case", "when", "then", "else", "end", "as", "cast", "is",
        "true", "false", "like", "ilike", "in", "between", "distinct", "interval", "exists",
        "similar", "glob", "escape", "double", "float", "real", "integer", "bigint", "smallint",
        "tinyint", "hugeint", "decimal", "varchar",
    ];
    let chars: Vec<char> = sql.chars().collect();
    let next_is = |from: usize, want: char| {
        chars[from.min(chars.len())..]
            .iter()
            .find(|c| !c.is_whitespace())
            == Some(&want)
    };
    let mut at = 0;
    // The word after `::` or `AS` is a type.
    let mut typed = false;
    while at < chars.len() {
        match chars[at] {
            quote @ ('"' | '\'') => {
                let mut text = String::new();
                at += 1;
                while at < chars.len() {
                    if chars[at] == quote {
                        if chars.get(at + 1) == Some(&quote) {
                            text.push(quote);
                            at += 2;
                            continue;
                        }
                        break;
                    }
                    text.push(chars[at]);
                    at += 1;
                }
                at += 1;
                if quote == '"' && !next_is(at, '.') {
                    out.insert(text);
                }
                typed = false;
            }
            ':' if chars.get(at + 1) == Some(&':') => {
                typed = true;
                at += 2;
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = at;
                while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '_') {
                    at += 1;
                }
                let word: String = chars[start..at].iter().collect();
                let lower = word.to_lowercase();
                let named = !typed && !next_is(at, '(') && !next_is(at, '.');
                if named && !WORDS.contains(&lower.as_str()) {
                    out.insert(word);
                }
                typed = lower == "as";
            }
            c if c.is_ascii_digit() => {
                // A number, with its exponent: `1e9` is no column.
                while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '.') {
                    at += 1;
                }
                typed = false;
            }
            c => {
                at += 1;
                if !c.is_whitespace() {
                    typed = false;
                }
            }
        }
    }
}

impl ChartDoc {
    /// A document over `composed`, rastering through `host`.
    #[must_use]
    pub fn new(composed: Composed, host: EguiCanvasHost) -> Self {
        Self {
            keys_answered: Vec::new(),
            composed,
            hover_readout: None,
            viewport: None,
            pane_views: None,
            table_drawn: None,
            tables_filed: 0,
            grid_density: None,
            grid_cursor: None,
            grid_cursor_reveal: false,
            grid_view: brightfield_engine::RowsView::default(),
            grid_condition_held: None,
            pending_settled: false,
            typed: Vec::new(),
            typed_stamps: Vec::new(),
            removing: Vec::new(),
            grid_view_stamp: 0,
            editor_buffer: None,
            step_sql: None,
            editor_drawn: None,
            editor_saved_notice: false,
            making: None,
            header: crate::operation_ui::header::HeaderState::default(),
            editor_save_ask: false,
            editor_save_report: None,
            views_are_steps: true,
            unread_chart: None,
            next_stamp: 0,
            grid_foot: crate::grid_foot::FootState::default(),
            grid_preview: None,
            preview_file_limit: brightfield_engine::PREVIEW_FILE_LIMIT_BYTES,
            preview_reads: crate::data_grid::PreviewReads::default(),
            operation: crate::operation_panel::OperationState::default(),
            grid_layout_switch: None,
            grid_scale_switch: None,
            column_heading_strip: None,
            transposed_rows: Vec::new(),
            column_rows_drawn: Vec::new(),
            column_list_drawn: None,
            rehomed_plots: Vec::new(),
            gesture_latched: false,
            gesture_ink: None,
            wheel_taken: false,
            axis_targets_live: false,
            colour_list_open: false,
            axis_list_open: None,
            shelf_holds_keys: false,
            shelf_list_state: None,
            axis_row_values: AxisRowValues::default(),
            axis_chrome: AxisChromeDrawn::default(),
            axis_request: None,
            raster_rect: None,
            legend_rect: None,
            scale_switches: Vec::new(),
            normalise_switches: Vec::new(),
            regions_switches: Vec::new(),
            unmatched_notes: Vec::new(),
            controls: Vec::new(),
            column_bar: None,
            interval_slider_rects: Vec::new(),
            stacked_tiles: None,
            min_page_height: 0.0,
            column_tile_height: None,
            plot_placements: None,
            page_widths: (
                crate::dashboard::HERO_WIDTH as f32,
                crate::dashboard::COLUMN_TILE_WIDTH as f32,
            ),
            authored: None,
            spec_path: None,
            protocol_tables: Vec::new(),
            drawn_over: None,
            draft_text: None,
            draft_edited: false,
            activity: ActivityLog::new(),
            watch: FileWatcher::new(),
            live: None,
            active_selections: Vec::new(),
            interval_drags: IntervalDrags::new(),
            input_dragging: false,
            interaction_fault: None,
            shelf_refusal: None,
            pending_edits: Vec::new(),
            versions: crate::versions::Versions::default(),
            version_shown: None,
            stepped_back: None,
            shelf_preview: None,
            shelf_load: None,
            shelf_keep_landed: false,
            shelf_pages_on_a_worker: false,
            shelf_worker: ShelfWorker::default(),
            shelf_undo: ShelfUndo::default(),
            nav: NavGesture::new(),
            axis_lock: AxisLock::default(),
            nav_plot: 0,
            nav_notice: None,
            tile_columns: Vec::new(),
            column_facts: std::rc::Rc::default(),
            grid_rows_facts: None,
            catalogue: None,
            selected_tile: None,
            selected_untiled: None,
            canvas: CanvasSlot::new(host),
        }
    }

    /// A document with no device behind it.
    #[must_use]
    pub fn headless(composed: Composed) -> Self {
        brightfield_render::screen_lock::require_unlocked("ChartDoc::headless");
        Self {
            keys_answered: Vec::new(),
            composed,
            hover_readout: None,
            viewport: None,
            pane_views: None,
            table_drawn: None,
            tables_filed: 0,
            grid_density: None,
            grid_cursor: None,
            grid_cursor_reveal: false,
            grid_view: brightfield_engine::RowsView::default(),
            grid_condition_held: None,
            pending_settled: false,
            typed: Vec::new(),
            typed_stamps: Vec::new(),
            removing: Vec::new(),
            grid_view_stamp: 0,
            editor_buffer: None,
            step_sql: None,
            editor_drawn: None,
            editor_saved_notice: false,
            making: None,
            header: crate::operation_ui::header::HeaderState::default(),
            editor_save_ask: false,
            editor_save_report: None,
            views_are_steps: true,
            unread_chart: None,
            next_stamp: 0,
            grid_foot: crate::grid_foot::FootState::default(),
            grid_preview: None,
            preview_file_limit: brightfield_engine::PREVIEW_FILE_LIMIT_BYTES,
            preview_reads: crate::data_grid::PreviewReads::default(),
            operation: crate::operation_panel::OperationState::default(),
            grid_layout_switch: None,
            grid_scale_switch: None,
            column_heading_strip: None,
            transposed_rows: Vec::new(),
            column_rows_drawn: Vec::new(),
            column_list_drawn: None,
            rehomed_plots: Vec::new(),
            gesture_latched: false,
            gesture_ink: None,
            wheel_taken: false,
            axis_targets_live: false,
            colour_list_open: false,
            axis_list_open: None,
            shelf_holds_keys: false,
            shelf_list_state: None,
            axis_row_values: AxisRowValues::default(),
            axis_chrome: AxisChromeDrawn::default(),
            axis_request: None,
            raster_rect: None,
            legend_rect: None,
            scale_switches: Vec::new(),
            normalise_switches: Vec::new(),
            regions_switches: Vec::new(),
            unmatched_notes: Vec::new(),
            controls: Vec::new(),
            column_bar: None,
            interval_slider_rects: Vec::new(),
            stacked_tiles: None,
            min_page_height: 0.0,
            column_tile_height: None,
            plot_placements: None,
            page_widths: (
                crate::dashboard::HERO_WIDTH as f32,
                crate::dashboard::COLUMN_TILE_WIDTH as f32,
            ),
            authored: None,
            spec_path: None,
            protocol_tables: Vec::new(),
            drawn_over: None,
            draft_text: None,
            draft_edited: false,
            activity: ActivityLog::new(),
            watch: FileWatcher::new(),
            live: None,
            active_selections: Vec::new(),
            interval_drags: IntervalDrags::new(),
            input_dragging: false,
            interaction_fault: None,
            shelf_refusal: None,
            pending_edits: Vec::new(),
            versions: crate::versions::Versions::default(),
            version_shown: None,
            stepped_back: None,
            shelf_preview: None,
            shelf_load: None,
            shelf_keep_landed: false,
            shelf_pages_on_a_worker: false,
            shelf_worker: ShelfWorker::default(),
            shelf_undo: ShelfUndo::default(),
            nav: NavGesture::new(),
            axis_lock: AxisLock::default(),
            nav_plot: 0,
            nav_notice: None,
            tile_columns: Vec::new(),
            column_facts: std::rc::Rc::default(),
            grid_rows_facts: None,
            catalogue: None,
            selected_tile: None,
            selected_untiled: None,
            canvas: CanvasSlot::headless(),
        }
    }

    /// An empty document: a dashboard with no plots on it, and no device.
    ///
    /// The value [`chart_registry`]'s audit runs against.
    #[must_use]
    pub fn empty() -> Self {
        Self::headless(Composed::empty())
    }

    /// Replace the dashboard with a freshly composed one.
    ///
    /// The `invalidate` is not belt and braces. This document's canvas key is
    /// `{dev_width, dev_height, dark}` and nothing else — the scene is not in
    /// it, because until this existed a dashboard was composed once before the
    /// window opened and never rebuilt. `CanvasSlot::present` returns early on
    /// an unchanged key, so a new dashboard that happens to be the same pixel
    /// size as the old one would leave the *old* raster on screen with no
    /// error anywhere: a stale picture that reads as a GPU fault. Dropping the
    /// presented key is what makes the next `present` actually raster.
    ///
    /// This is the **different-document** entry: it drops any live session,
    /// any committed selections, and the composing file's path, because all
    /// three belong to the spec that is being replaced. A caller holding a
    /// session for the *incoming* document puts it on afterwards, through
    /// [`ChartDoc::attach_live`] — `open_start` and `open_data_file` both do.
    /// A re-composite of the *same* live document goes through
    /// [`ChartDoc::apply_interaction`], which keeps them.
    pub fn open(&mut self, composed: Composed) {
        self.composed = composed;
        self.live = None;
        self.active_selections.clear();
        // The handle positions described the replaced document's sliders.
        self.interval_drags.clear();
        self.input_dragging = false;
        // …and the fault described the replaced document's gesture. Left
        // standing it would put the outgoing spec's banner over the incoming
        // spec's chart — the defect `open_chart` exists to prevent, re-made
        // one field down.
        self.interaction_fault = None;
        // …and an edit made to the replaced document is not this one's, nor
        // a column previewed on it.
        self.pending_edits.clear();
        self.versions.invalidate();
        self.versions.clear_cursor();
        self.version_shown = None;
        self.stepped_back = None;
        self.shelf_preview = None;
        self.forget_shelf_load();
        self.shelf_keep_landed = false;
        self.shelf_undo = ShelfUndo::default();
        // …and the extent described the replaced document's plots.
        self.nav.clear();
        self.nav_notice = None;
        self.nav_plot = 0;
        self.authored = None;
        self.spec_path = None;
        self.protocol_tables.clear();
        self.drawn_over = None;
        self.draft_text = None;
        self.draft_edited = false;
        // …and the columns described the replaced document's table.
        self.tile_columns = Vec::new();
        self.column_facts = std::rc::Rc::default();
        self.grid_rows_facts = None;
        self.selected_tile = None;
        self.selected_untiled = None;
        // …and the pane group described the replaced document's layout. A
        // document that arrives as one picture must not be drawn in the
        // outgoing dashboard's two panes.
        self.stacked_tiles = None;
        self.min_page_height = 0.0;
        self.column_tile_height = None;
        self.plot_placements = None;
        self.page_widths = (
            crate::dashboard::HERO_WIDTH as f32,
            crate::dashboard::COLUMN_TILE_WIDTH as f32,
        );
        self.pane_views = None;
        self.table_drawn = None;
        self.tables_filed = 0;
        self.grid_density = None;
        self.grid_cursor = None;
        self.grid_cursor_reveal = false;
        self.grid_view = brightfield_engine::RowsView::default();
        self.grid_condition_held = None;
        self.views_are_steps = true;
        self.unread_chart = None;
        self.pending_settled = false;
        self.typed.clear();
        self.typed_stamps.clear();
        self.removing.clear();
        self.grid_foot = crate::grid_foot::FootState::default();
        self.grid_preview = None;
        self.grid_layout_switch = None;
        self.grid_scale_switch = None;
        self.column_heading_strip = None;
        self.transposed_rows = Vec::new();
        self.column_rows_drawn = Vec::new();
        self.column_list_drawn = None;
        self.rehomed_plots = Vec::new();
        self.gesture_latched = false;
        self.gesture_ink = None;
        // …and the readout named a row of the replaced document's table. Left
        // standing it would sit over the incoming chart naming a house nobody
        // is pointing at.
        self.hover_readout = None;
        self.axis_targets_live = false;
        self.colour_list_open = false;
        self.axis_list_open = None;
        self.shelf_holds_keys = false;
        self.shelf_list_state = None;
        self.axis_row_values = AxisRowValues::default();
        self.axis_chrome = AxisChromeDrawn::default();
        // The watch list described the replaced document's files, and any
        // in-flight marks belonged to its session — both go with it.
        self.watch.watch(None, Vec::new());
        self.activity = ActivityLog::new();
        self.canvas.invalidate();
    }

    /// Point the file watcher at this document's claimed files: the spec it
    /// was composed from and the `file:` data sources that spec names. A
    /// document with no file behind it (a shipped start, an in-memory
    /// compose) watches nothing.
    ///
    /// Called by the boot path after [`Self::spec_path`] and the live session
    /// are in place — the two fields the list is derived from.
    pub fn wire_watch(&mut self) {
        let Some(spec) = self.spec_path.clone() else {
            self.watch.watch(None, Vec::new());
            return;
        };
        // The base the load used, for the reason `set_plot_scale` takes it
        // from there too: a data file named by a relative path does not sit
        // under the generated spec's scratch directory, so a watch list built
        // on that directory polls a path no file was written to.
        let data = self
            .live
            .as_ref()
            .map(|live| live.data_files(live.base_dir()))
            .unwrap_or_default();
        self.watch.watch(Some(spec), data);
    }

    /// Mark this document a draft chart a cell was picked on: no file holds
    /// it, so it is unsaved work until a document replaces it.
    pub fn mark_draft_edited(&mut self) {
        self.draft_edited = true;
    }

    /// **Take this document's chart out**, so a draft can be drawn in its place
    /// and the chart put back as it was by [`Self::unstash`]. The document is
    /// left empty, for [`ChartDoc::open`] to fill.
    pub(crate) fn stash(&mut self) -> ChartStash {
        // A column kept while its page loads is the stashed chart's edit.
        self.settle_shelf_keep();
        self.cancel_shelf_load();
        ChartStash {
            composed: std::mem::replace(&mut self.composed, Composed::empty()),
            live: self.live.take(),
            spec_path: self.spec_path.take(),
            authored: self.authored.take(),
            stacked_tiles: self.stacked_tiles.take(),
            unread_chart: self.unread_chart.take(),
            protocol_tables: std::mem::take(&mut self.protocol_tables),
            drawn_over: self.drawn_over.take(),
            active_selections: std::mem::take(&mut self.active_selections),
        }
    }

    /// Put back the chart [`Self::stash`] took out, as a document opened anew.
    pub(crate) fn unstash(&mut self, stash: ChartStash) {
        self.open(stash.composed);
        self.live = stash.live;
        self.spec_path = stash.spec_path;
        self.authored = stash.authored;
        self.stacked_tiles = stash.stacked_tiles;
        self.unread_chart = stash.unread_chart;
        self.protocol_tables = stash.protocol_tables;
        self.drawn_over = stash.drawn_over;
        self.active_selections = stash.active_selections;
        self.wire_watch();
    }

    /// Put a live, session-holding dashboard behind this document — the boot
    /// path calls this when it loaded one, and it is what arms every gesture.
    pub fn attach_live(&mut self, live: LiveDashboard) {
        self.forget_shelf_load();
        // A keep the replaced page settled was that page's, not this one's.
        self.shelf_keep_landed = false;
        self.plot_placements = live.plot_placements().map(<[_]>::to_vec);
        self.live = Some(live);
    }

    /// Take the live dashboard out of this document so it can be parked back in
    /// the session cache when moving between nodes.
    pub(crate) fn take_live(&mut self) -> Option<LiveDashboard> {
        self.settle_shelf_keep();
        self.cancel_shelf_load();
        self.live.take()
    }

    /// Take the document's active selection handles out for session parking.
    pub(crate) fn take_active_selections(&mut self) -> Vec<(String, ComponentPath)> {
        std::mem::take(&mut self.active_selections)
    }

    /// Restore previously parked active selection handles after attaching the
    /// session.
    pub(crate) fn restore_active_selections(&mut self, selections: Vec<(String, ComponentPath)>) {
        self.active_selections = selections;
    }

    /// Whether a live session is behind this document — whether gestures can
    /// re-query at all.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Whether a tile's switch, a column kept on the shelf or a step back to a
    /// saved version has changed this document's live spec since it was opened
    /// or last saved — a change the chart file does not carry, and one the
    /// window says is unsaved.
    ///
    /// A switch the chart refused is not one: the spec it left standing is the
    /// file's. Neither is a pick of the state the control already showed,
    /// which writes the value the spec holds, nor a column the shelf's list is
    /// previewing and has not kept ([`Self::preview_shelf_column`]), nor a
    /// version the Versions panel's cursor is drawing
    /// ([`Self::move_version_cursor`]). A column kept while its page loads on a
    /// worker is one from the keep. A Save that wrote the edits clears it
    /// ([`Self::save_chart_at`]); one that could not leaves it.
    #[must_use]
    pub fn has_unsaved_edit(&self) -> bool {
        !self.pending_edits.is_empty()
            || self.stepped_back.is_some()
            || self.shelf_load.as_ref().is_some_and(|l| l.keep.is_some())
    }

    /// The view the data grid reads through; see the field's note above.
    #[must_use]
    pub const fn grid_view(&self) -> &brightfield_engine::RowsView {
        &self.grid_view
    }

    /// Whether the document holds work no file does: an edit made since the
    /// last Save ([`Self::has_unsaved_edit`]), a draft chart a cell was picked
    /// on ([`Self::mark_draft_edited`]), an applied grid view not yet
    /// recorded ([`Self::grid_view_unrecorded`]), a statement kept from the
    /// palette ([`Self::typed_steps`]), or a step removed from the spine
    /// ([`Self::removing_steps`]). The one definition every reader of
    /// *unsaved* shares.
    #[must_use]
    pub fn has_unsaved_work(&self) -> bool {
        self.has_unsaved_edit()
            || self.draft_edited
            || self.grid_view_unrecorded()
            || !self.typed.is_empty()
            || !self.removing.is_empty()
    }

    /// Whether the chart itself has unsaved edits (chart spec edits or an
    /// edited draft), separate from Protocol manifest work such as a grid view
    /// or kept step.
    #[must_use]
    pub fn has_unsaved_chart_edit(&self) -> bool {
        self.has_unsaved_edit() || self.draft_edited
    }

    /// Whether this document holds work a Save records into the Protocol's
    /// manifest rather than into a chart's file: a grid view not recorded, a
    /// kept statement, or a step being removed.
    #[must_use]
    pub fn has_protocol_work(&self) -> bool {
        self.grid_view_unrecorded() || !self.typed.is_empty() || !self.removing.is_empty()
    }

    /// The SQL of the step in front, as its name and its text, when the
    /// canvas holds the grid of a step whose SQL the Editor shows.
    #[must_use]
    pub fn step_sql(&self) -> Option<&(String, String)> {
        self.step_sql.as_ref()
    }

    /// Set the SQL of the step in front, or that there is no such step. Answers
    /// whether it changed.
    pub(crate) fn set_step_sql(&mut self, sql: Option<(String, String)>) -> bool {
        let changed = self.step_sql != sql;
        self.step_sql = sql;
        changed
    }

    /// The operation being made, while one is.
    #[must_use]
    pub fn making(&self) -> Option<&Making> {
        self.making.as_ref()
    }

    /// The operation being made, to edit its draft.
    pub fn making_mut(&mut self) -> Option<&mut Making> {
        self.making.as_mut()
    }

    /// Begin making `making`, in place of an operation already being made.
    pub(crate) fn set_making(&mut self, making: Making) {
        self.making = Some(making);
    }

    /// Stop making the operation, and answer what it was.
    pub(crate) fn take_making(&mut self) -> Option<Making> {
        self.making.take()
    }

    /// What the Editor drew on the last frame it drew text: `None` before it
    /// has. It is left as it was while another tab is in front of the Editor.
    #[must_use]
    pub fn editor_drawn(&self) -> Option<&EditorDrawn> {
        self.editor_drawn.as_ref()
    }

    /// Record what the Editor drew this frame: the editor's to say.
    pub(crate) fn set_editor_drawn(&mut self, drawn: Option<EditorDrawn>) {
        if self.editor_drawn != drawn {
            self.editor_drawn = drawn;
        }
    }

    /// Record that the editor just wrote its buffer so the status band starts a
    /// fresh transient lifetime for `"editor-saved"`.
    pub(crate) fn note_editor_saved(&mut self) {
        self.editor_saved_notice = true;
    }

    /// Consume the pending editor-saved notice flag.
    pub(crate) fn take_editor_saved(&mut self) -> bool {
        std::mem::take(&mut self.editor_saved_notice)
    }

    /// Record the YAML editor's unsaved buffer, or that it has none: the
    /// editor's to say, whenever its buffer changes.
    pub(crate) fn set_editor_buffer(&mut self, buffer: Option<(std::path::PathBuf, String)>) {
        self.editor_buffer = buffer;
    }

    /// Mark the next save the editor performs as the window's, made away from
    /// the editor ([`crate::editor`]'s `save-spec`), and clear any report left.
    pub(crate) fn ask_editor_save(&mut self) {
        self.editor_save_ask = true;
        self.editor_save_report = None;
    }

    /// Whether the save the editor is performing was asked for by the window,
    /// clearing the ask.
    pub(crate) fn take_editor_save_ask(&mut self) -> bool {
        std::mem::take(&mut self.editor_save_ask)
    }

    /// Leave what a save the window asked for did, for the window to read.
    pub(crate) fn set_editor_save_report(&mut self, report: crate::editor::SaveReport) {
        self.editor_save_report = Some(report);
    }

    /// Take what the save the window asked the editor for did, if it ran.
    pub(crate) fn take_editor_save_report(&mut self) -> Option<crate::editor::SaveReport> {
        self.editor_save_ask = false;
        self.editor_save_report.take()
    }

    /// The YAML editor's buffer while it holds edits its file does not: the
    /// file it edits and its text.
    #[must_use]
    pub fn editor_buffer(&self) -> Option<&(std::path::PathBuf, String)> {
        self.editor_buffer.as_ref()
    }

    /// The statements kept from the palette and not yet saved, in the order
    /// the Protocol lays them out.
    #[must_use]
    pub fn typed_steps(&self) -> &[crate::typed_sql::TypedStep] {
        &self.typed
    }

    /// The order stamp the kept statement `name` was made with, against
    /// [`Self::grid_view_stamp`]: the lower was made first.
    #[must_use]
    pub fn typed_stamp(&self, name: &str) -> Option<u64> {
        let at = self.typed.iter().position(|s| s.name == name)?;
        self.typed_stamps.get(at).copied()
    }

    /// The order stamp the grid view was last applied with, against
    /// [`Self::typed_stamp`].
    #[must_use]
    pub const fn grid_view_stamp(&self) -> u64 {
        self.grid_view_stamp
    }

    fn take_stamp(&mut self) -> u64 {
        self.next_stamp += 1;
        self.next_stamp
    }

    /// **The work a Save records, in the order it was made**: the applied grid
    /// view, while some part of it is unrecorded, each kept statement and each
    /// step removed, by the order stamps they were made with.
    #[must_use]
    pub fn pending_in_order(&self) -> Vec<PendingWork> {
        let mut stamped: Vec<(u64, PendingWork)> = self
            .typed
            .iter()
            .zip(&self.typed_stamps)
            .map(|(step, stamp)| (*stamp, PendingWork::Typed(step.name.clone())))
            .chain(
                self.removing
                    .iter()
                    .map(|(step, stamp)| (*stamp, PendingWork::Remove(step.clone()))),
            )
            .collect();
        if self.grid_view_unrecorded() {
            stamped.push((self.grid_view_stamp, PendingWork::View));
        }
        stamped.sort_by_key(|(stamp, _)| *stamp);
        stamped.into_iter().map(|(_, work)| work).collect()
    }

    /// The kept statement `name` has been recorded as a step of the folder:
    /// it leaves the kept statements, and the window takes on the Protocol the
    /// folder holds now ([`Self::take_pending_settled`]).
    pub(crate) fn mark_typed_recorded(&mut self, name: &str) {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return;
        };
        self.typed.remove(at);
        self.typed_stamps.remove(at);
        self.pending_settled = true;
    }

    /// **The recorded steps removed from the spine and not yet saved**, in the
    /// order they were removed.
    #[must_use]
    pub fn removing_steps(&self) -> Vec<String> {
        self.removing.iter().map(|(step, _)| step.clone()).collect()
    }

    /// Whether the recorded step `name` is removed from the spine and not yet
    /// saved.
    #[must_use]
    pub fn is_removing(&self, name: &str) -> bool {
        self.removing.iter().any(|(step, _)| step == name)
    }

    /// **Remove the recorded step `name`, or take its removal back**: a step
    /// not yet removed is removed, as a draft a Save applies, and one already
    /// removed is put back. Answers whether the step is removed now.
    pub(crate) fn toggle_removal(&mut self, name: &str) -> bool {
        if let Some(at) = self.removing.iter().position(|(step, _)| step == name) {
            self.removing.remove(at);
            return false;
        }
        let stamp = self.take_stamp();
        self.removing.push((name.to_string(), stamp));
        true
    }

    /// The removal of the step `name` has been applied to the folder, or the
    /// step was gone from it already: it leaves the drafts, and the window
    /// takes on the Protocol the folder holds now
    /// ([`Self::take_pending_settled`]).
    pub(crate) fn mark_removal_recorded(&mut self, name: &str) {
        let Some(at) = self.removing.iter().position(|(step, _)| step == name) else {
            return;
        };
        self.removing.remove(at);
        self.pending_settled = true;
    }

    /// The steps removed and not yet saved, in words for the close question:
    /// `Removed step · name`.
    #[must_use]
    pub fn removal_lines(&self) -> Vec<String> {
        self.removing
            .iter()
            .map(|(step, _)| removal_words(step))
            .collect()
    }

    /// Keep `step` after the statements already kept.
    pub(crate) fn keep_typed(&mut self, step: crate::typed_sql::TypedStep) {
        let stamp = self.take_stamp();
        self.typed.push(step);
        self.typed_stamps.push(stamp);
    }

    /// Correct the kept statement `name`: it keeps its name and its place,
    /// and takes `statement`, reading `reads`. Its count, and the count of
    /// each statement kept after it, which may read it, are dropped to be
    /// taken again.
    pub(crate) fn replace_typed(&mut self, name: &str, statement: String, reads: Vec<String>) {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return;
        };
        let step = &mut self.typed[at];
        step.statement = statement;
        step.reads = reads;
        // A statement typed over it is a statement, whatever made the step.
        step.operation = None;
        for step in &mut self.typed[at..] {
            step.rows = None;
        }
    }

    /// Correct the kept step `name` to the operation `request`, whose model
    /// arc writes as `model`: it keeps its name and its place. Its count, and
    /// the count of each step kept after it, which may read it, are dropped to
    /// be taken again.
    pub(crate) fn replace_draft(
        &mut self,
        name: &str,
        request: crate::operation::StepRequest,
        model: String,
    ) {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return;
        };
        let step = &mut self.typed[at];
        step.statement = model;
        step.reads = crate::typed_sql::tables_read(&request);
        step.operation = Some(request);
        for step in &mut self.typed[at..] {
            step.rows = None;
        }
    }

    /// **Take the kept step `name` back**: it leaves the kept steps, and no
    /// file is touched, since the step is in no file. A step no longer kept is left
    /// alone.
    ///
    /// # Errors
    ///
    /// The steps kept after it that read its table, each named, while there
    /// are such steps: they would read a table no step makes. Both stay kept
    /// (`a_kept_draft_another_reads_is_not_taken_back` in
    /// `tests/operation_keep.rs`).
    pub(crate) fn discard_kept(&mut self, name: &str) -> Result<(), Vec<String>> {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return Ok(());
        };
        let readers: Vec<String> = self.typed[at + 1..]
            .iter()
            .filter(|later| later.reads.iter().any(|t| t.eq_ignore_ascii_case(name)))
            .map(|later| later.name.clone())
            .collect();
        if !readers.is_empty() {
            return Err(readers);
        }
        self.typed.remove(at);
        self.typed_stamps.remove(at);
        Ok(())
    }

    /// Note that the table the kept statement `name` makes holds `rows` rows.
    pub(crate) fn set_typed_rows(&mut self, name: &str, rows: u64) {
        if let Some(step) = self.typed.iter_mut().find(|s| s.name == name) {
            step.rows = Some(rows);
        }
    }

    /// Each kept step in words for the close question: `SQL step · <name>`
    /// for a statement, and `<long name> · <name>` for a step an operation
    /// made.
    #[must_use]
    pub fn typed_lines(&self) -> Vec<String> {
        self.typed.iter().map(kept_words).collect()
    }

    /// The unrecorded part of the grid view in words for the close question,
    /// or nothing when no part is unrecorded: `Grid view · where house_age = 28 · order by x`.
    #[must_use]
    pub fn grid_view_line(&self) -> Option<String> {
        if !self.grid_view_unrecorded() {
            return None;
        }
        let mut line = "Grid view".to_string();
        if let Some(c) = self.grid_condition_unrecorded() {
            line.push_str(&format!(" \u{b7} where {c}"));
        }
        if let Some(o) = &self.grid_view.order {
            line.push_str(&format!(" \u{b7} order by {o}"));
        }
        Some(line)
    }

    /// Apply `view` to the data grid. The grid's next draw reads through it;
    /// the cache is keyed on it, so no page read through the previous view is
    /// shown. An empty view shows the whole table and leaves nothing unrecorded.
    ///
    /// While a recorded condition is held ([`Self::grid_condition_held`]) the
    /// condition is not the caller's to change: `view`'s order is taken and
    /// the held condition kept. An empty order then leaves nothing unrecorded,
    /// so the view leaves the row and the window takes on the Protocol.
    pub fn apply_grid_view(&mut self, mut view: brightfield_engine::RowsView) {
        if self.grid_condition_held.is_some() {
            if view.order.is_none() {
                self.settle_grid_view();
                return;
            }
            view.condition.clone_from(&self.grid_view.condition);
        }
        self.grid_view = view;
        self.grid_view_stamp = self.take_stamp();
        self.publish_grid_condition();
    }

    /// Hand the applied grid condition to the charts: for each conjunctive
    /// selection the document declares (`select: crossfilter` or `select:
    /// intersect`), publish it as a clause under [`GRID_CONTRIBUTOR`], or
    /// retract it when the grid has no condition. A document that declares no
    /// such selection keeps the grid's view to the grid alone.
    ///
    /// The grid is not a plot, so no chart's own-clause exclusion matches its
    /// path: its clause narrows every chart, and only the grid retracts it.
    fn publish_grid_condition(&mut self) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let names = conjunctive_selection_names(live.spec());
        let condition = self.grid_condition();
        for name in names {
            let contributor = ComponentPath(GRID_CONTRIBUTOR.to_string());
            // What the session holds is the record of what was published, so
            // a rebuilt session (which holds nothing) is brought up to date
            // and an unchanged condition costs no re-composite.
            let held = self
                .live
                .as_ref()
                .and_then(|l| l.held_clause(&name, &contributor));
            let wanted = condition
                .as_ref()
                .map(|c| brightfield_engine::SqlPredicate::Expr(c.clone()));
            if held == wanted.as_ref() {
                continue;
            }
            let interaction = match &condition {
                Some(c) => Interaction::Select {
                    name,
                    contributor,
                    predicate: brightfield_engine::SqlPredicate::Expr(c.clone()),
                },
                None => Interaction::ClearSelect { name, contributor },
            };
            self.apply_interaction(interaction);
        }
    }

    /// The condition the grid shows, trimmed; nothing when it is blank.
    fn grid_condition(&self) -> Option<String> {
        self.grid_view
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
    }

    /// Whether some part of the applied grid view is in no file: the grid
    /// shows rows no file says it should.
    #[must_use]
    pub fn grid_view_unrecorded(&self) -> bool {
        self.views_are_steps
            && (self.grid_condition_unrecorded().is_some() || self.grid_view.order.is_some())
    }

    /// Say that a view applied to this document's grid is not a step: the
    /// rows are no table a manifest step makes, so a view only shows them,
    /// marks nothing unsaved and is recorded by no Save.
    pub fn set_views_are_steps(&mut self, are: bool) {
        self.views_are_steps = are;
    }

    /// Say that this document was opened past the chart file `chart`, which would not parse or
    /// load, and shows the generated dashboard in its place: a Save to `chart` replaces it with
    /// the generated text and its edits, keeping its own text as a version, and a close without
    /// saving keeps the edits made from the generated text.
    pub fn set_unread_chart(&mut self, chart: std::path::PathBuf) {
        self.unread_chart = Some(std::path::absolute(&chart).unwrap_or(chart));
    }

    /// Whether `target` is the chart file this document was opened past without adopting it.
    fn unread(&self, target: &std::path::Path) -> bool {
        self.unread_chart.as_deref().is_some_and(|unread| {
            std::path::absolute(target).is_ok_and(|target| target.as_path() == unread)
        })
    }

    /// Whether a view or a kept statement on this document's grid is a step
    /// of the Protocol: false over rows no manifest step makes, such as a
    /// model's join ([`Self::set_views_are_steps`]).
    #[must_use]
    pub const fn views_are_steps(&self) -> bool {
        self.views_are_steps
    }

    /// The applied condition, when no file holds it.
    #[must_use]
    pub fn grid_condition_unrecorded(&self) -> Option<&str> {
        if !self.views_are_steps {
            return None;
        }
        self.grid_condition_held
            .is_none()
            .then_some(self.grid_view.condition.as_deref())
            .flatten()
    }

    /// The step a Save recorded the applied condition as, while the order it
    /// was applied with is not recorded yet: the table the order goes on, and
    /// the reason the `where` field is read-only.
    #[must_use]
    pub fn grid_condition_held(&self) -> Option<&str> {
        self.grid_condition_held.as_deref()
    }

    /// The applied condition has been recorded as the step `step`. With no
    /// order applied the whole view is recorded and leaves the row. With one,
    /// the grid goes on showing both: the condition reads as recorded and is
    /// held, and the order is recorded on `step`'s table next.
    pub fn mark_grid_condition_recorded(&mut self, step: String) {
        if self.grid_view.order.is_none() {
            self.settle_grid_view();
        } else {
            self.grid_condition_held = Some(step);
        }
    }

    /// The applied order has been recorded, and with it the rest of the view,
    /// which leaves the row.
    pub fn mark_grid_order_recorded(&mut self) {
        self.settle_grid_view();
    }

    fn settle_grid_view(&mut self) {
        self.grid_view = brightfield_engine::RowsView::default();
        self.grid_condition_held = None;
        self.pending_settled = true;
        // The charts follow what the grid's where field shows, which is
        // nothing now.
        self.publish_grid_condition();
    }

    /// Whether the applied view became fully recorded, or a kept statement
    /// was recorded, since this was last asked: what tells the window to take
    /// on the Protocol the folder holds now. Asking clears it.
    pub fn take_pending_settled(&mut self) -> bool {
        std::mem::take(&mut self.pending_settled)
    }

    /// **Save the chart: write the edits made since the last Save into the
    /// text of the chart file `panel`.**
    ///
    /// The window passes the file its Protocol keeps the chart in
    /// ([`OneStepProtocol::chart_file`](crate::one_step::OneStepProtocol::chart_file)),
    /// or an arc Protocol's own panel opened from its tile. The text the edits are
    /// placed into is the text on disk at this Save — the chart file when one
    /// is there, and otherwise the file [`Self::spec_path`] names, which for a
    /// data file's first Save is the scratch spec the generator wrote at open.
    /// Each edit goes in through
    /// [`write_chart_edit`], a change
    /// to one line, so the generator's comments and an analyst's own come
    /// through as they were; the spec is not written afresh from the picture.
    ///
    /// **All or nothing.** The edits are placed in order into a copy of the
    /// text, and the file is written once, after every one has gone in. An edit
    /// the text cannot take — a plot the file no longer holds — is
    /// [`ChartSaveError::Unplaced`], naming it, and no file is written: the
    /// chart file is left byte-identical
    /// (`a_chart_file_that_lost_the_plot_is_left_byte_identical_and_the_edit_is_named`),
    /// and the edits stay held, so the window's unsaved mark stays.
    ///
    /// With no edit held the text is written as it is, which is the scratch
    /// text for a chart file that is not there yet and the file's own bytes
    /// for one that is — [`save_spec_atomic`](brightfield_model::spec_save::save_spec_atomic)
    /// leaves the file untouched then
    /// (`a_save_with_no_edit_leaves_a_chart_file_that_is_there_byte_identical`).
    ///
    /// A Save that wrote the file names it as this document's spec, so the
    /// editor pane shows what was saved, and watches it in place of the
    /// scratch file.
    ///
    /// **After a step back the edits go into the version's text.** The chart
    /// stepped back to a saved version ([`Self::step_back_to_cursor`]) is
    /// written as the text the store recorded for it, with each edit held since
    /// placed into it as above; the text recorded as replaced is still the
    /// file's, so a file changed on disk since the last Save stays listed.
    ///
    /// **Each Save records a version.** With a `history` store the text the
    /// write replaces is recorded in the chart file's own local history before
    /// the write, and the text written after it
    /// ([`ChartVersions`]). The history
    /// does not hold the Save back: a store that cannot be opened leaves the chart
    /// written and comes back as the `Ok` value, for the window to say.
    ///
    /// What is written has the table entries [`Self::protocol_tables`] names taken out
    /// ([`strip_protocol_tables`](crate::protocol_panels::strip_protocol_tables)),
    /// so the snapshot a tile was drawn from stays out of the panel's file
    /// (`saving_a_tile_writes_the_panel_without_injected_tables`).
    ///
    /// # Errors
    ///
    /// [`ChartSaveError`] for an edit that cannot be placed, a file that cannot
    /// be read, and a write that fails. The document is as it was.
    pub fn save_chart_at(
        &mut self,
        panel: &std::path::Path,
        history: Option<&HistoryStore>,
    ) -> Result<Option<NotRecorded>, ChartSaveError> {
        self.settle_shelf_keep();
        let Some(SaveText {
            target,
            replaced,
            text: placed,
        }) = self.save_text(panel)?
        else {
            return Ok(None);
        };
        // Begun after every edit has gone in, so a Save that places nothing
        // records nothing; the text recorded as replaced is the file's, and a
        // chart file that is not there yet replaces none.
        let versions =
            history.map(|store| ChartVersions::begin(store, &target, replaced.as_deref()));
        let written =
            write_chart_text(&target, &placed).map_err(|error| ChartSaveError::Write {
                path: target.clone(),
                error,
            })?;
        let not_recorded = versions.and_then(|versions| versions.finish(&placed).err());
        let path = std::path::absolute(&written).unwrap_or(written);
        self.pending_edits.clear();
        self.stepped_back = None;
        // The file now holds what the document shows: it is adopted, and the next Save places
        // into it as into any chart file.
        self.unread_chart = None;
        // What the Save wrote is in the file: `u` takes back no edit before it.
        self.shelf_undo.seal();
        if self.spec_path.as_deref() == Some(path.as_path()) {
            // The watch already holds this file; the write was ours.
            self.watch.note_own_write(&path);
        } else {
            self.spec_path = Some(path);
            self.wire_watch();
        }
        Ok(not_recorded)
    }

    /// **What a Save of this document to the panel file `target` would
    /// write**, and the text on disk it would replace, read and placed as
    /// [`Self::save_chart_at`] reads and places them, with
    /// [`Self::protocol_tables`] taken out; this writes no file.
    /// `None` when a Save would write no file: no chart file, no text to place
    /// into, and no edit.
    fn save_text(&self, target: &std::path::Path) -> Result<Option<SaveText>, ChartSaveError> {
        let target = target.to_path_buf();
        if self.unread(&target) && self.stepped_back.is_none() {
            return self.save_text_over_unread(target);
        }
        let (text, on_disk) = match std::fs::read_to_string(&target) {
            Ok(text) => (text, true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(stepped) = &self.stepped_back {
                    (stepped.text.clone(), false)
                } else if let Some(draft) = &self.draft_text {
                    // A draft's first Save writes the text it was loaded from.
                    (draft.clone(), false)
                } else {
                    let Some(from) = self.spec_path.clone() else {
                        // Nothing to write when nothing was edited; an edit
                        // with no text to go into is one the window cannot
                        // keep.
                        return if self.pending_edits.is_empty() {
                            Ok(None)
                        } else {
                            Err(ChartSaveError::NoText)
                        };
                    };
                    let text = std::fs::read_to_string(&from)
                        .map_err(|error| ChartSaveError::Read { path: from, error })?;
                    (text, false)
                }
            }
            Err(error) => {
                return Err(ChartSaveError::Read {
                    path: target,
                    error,
                })
            }
        };
        let mut placed = self
            .stepped_back
            .as_ref()
            .map_or_else(|| text.clone(), |stepped| stepped.text.clone());
        for edit in &self.pending_edits {
            placed =
                write_chart_edit(&placed, edit).map_err(|refusal| ChartSaveError::Unplaced {
                    edit: self.describe_edit(edit),
                    refusal,
                })?;
        }
        if !self.protocol_tables.is_empty() {
            placed = crate::protocol_panels::strip_protocol_tables(&placed, &self.protocol_tables);
        }
        Ok(Some(SaveText {
            target,
            replaced: on_disk.then_some(text),
            text: placed,
        }))
    }

    /// [`Self::save_text`] for the chart file this document was opened past without adopting it
    /// ([`Self::set_unread_chart`]): the edits are placed into the text the document shows, the
    /// generated dashboard [`Self::spec_path`] names, and the unread file's text, when it is there,
    /// is what the Save replaces, so it is recorded as a version rather than written into.
    fn save_text_over_unread(
        &self,
        target: std::path::PathBuf,
    ) -> Result<Option<SaveText>, ChartSaveError> {
        let replaced = match std::fs::read_to_string(&target) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(ChartSaveError::Read {
                    path: target,
                    error,
                })
            }
        };
        // With no edit there is nothing to save: the unread file stays as it is until an edit is.
        if self.pending_edits.is_empty() {
            return Ok(None);
        }
        let Some(from) = self.spec_path.clone() else {
            return Err(ChartSaveError::NoText);
        };
        let mut placed = std::fs::read_to_string(&from)
            .map_err(|error| ChartSaveError::Read { path: from, error })?;
        for edit in &self.pending_edits {
            placed =
                write_chart_edit(&placed, edit).map_err(|refusal| ChartSaveError::Unplaced {
                    edit: self.describe_edit(edit),
                    refusal,
                })?;
        }
        if !self.protocol_tables.is_empty() {
            placed = crate::protocol_panels::strip_protocol_tables(&placed, &self.protocol_tables);
        }
        Ok(Some(SaveText {
            target,
            replaced,
            text: placed,
        }))
    }

    /// **Keep the chart as a Save would write it, as a version of the chart
    /// file `panel`, and write no chart file**: what a close without saving
    /// records. `panel` is the file [`Self::save_chart_at`] would write and
    /// records its versions against.
    ///
    /// The text is [`Self::save_chart_at`]'s, read and placed as a Save
    /// reads and places it, and it is recorded as arcform's unsaved kind
    /// ([`record_unsaved`](brightfield_protocol::record_unsaved)), with the
    /// grid view and the typed statements no file holds written after it
    /// ([`Self::pending_steps`]), so a close keeps them with the chart
    /// (`discard_records_the_kept_filter_and_typed_sql`).
    /// The chart file and `arcform.yaml` are left as they were, and the
    /// document too: the edits stay held, for the window that closes over
    /// them.
    ///
    /// # Errors
    ///
    /// Why the chart could not be kept, in the words the close question says
    /// it in: a window given no store, an edit the text cannot take, a file
    /// that cannot be read, and a store that does not take the version.
    pub fn keep_unsaved_at(
        &self,
        panel: &std::path::Path,
        history: Option<&HistoryStore>,
    ) -> Result<(), String> {
        let store = history.ok_or_else(|| NO_STORE.to_string())?;
        let pending = self.pending_steps();
        let text = match self.save_text(panel).map_err(|e| e.to_string())? {
            Some(save) => save.text,
            // No chart text to keep, but steps that would be lost: they are
            // kept on their own, against the chart file they belong beside.
            None if !pending.is_empty() => String::new(),
            None => return Ok(()),
        };
        brightfield_protocol::record_unsaved(store, panel, &text, &pending)
            .map_err(|e| e.reason().to_string())
    }

    /// **The steps this document holds and no file does**, in the order they
    /// were made, as a close without saving keeps them: the grid view's
    /// unrecorded part in the close question's words with its condition and
    /// order as SQL, and each typed statement under its step name with the
    /// statement as typed.
    #[must_use]
    pub fn pending_steps(&self) -> Vec<brightfield_protocol::PendingStep> {
        self.pending_in_order()
            .into_iter()
            .filter_map(|work| match work {
                PendingWork::View => {
                    let words = self.grid_view_line()?;
                    let mut sql = Vec::new();
                    if let Some(c) = self.grid_condition_unrecorded() {
                        sql.push(format!("WHERE {c}"));
                    }
                    if let Some(o) = &self.grid_view.order {
                        sql.push(format!("ORDER BY {o}"));
                    }
                    Some(brightfield_protocol::PendingStep {
                        words,
                        sql: sql.join("\n"),
                    })
                }
                PendingWork::Typed(name) => {
                    let step = self.typed.iter().find(|s| s.name == name)?;
                    Some(brightfield_protocol::PendingStep {
                        words: kept_words(step),
                        sql: step.statement.clone(),
                    })
                }
                // A removal carries no SQL of its own: the step is still in
                // the folder's `arcform.yaml`, which a close does not write.
                PendingWork::Remove(name) => Some(brightfield_protocol::PendingStep {
                    words: removal_words(&name),
                    sql: String::new(),
                }),
            })
            .collect()
    }

    /// The ledger's Versions panel's state.
    #[must_use]
    pub fn versions(&self) -> &crate::versions::Versions {
        &self.versions
    }

    /// The ledger's Versions panel's state, to bring it up to date.
    pub fn versions_mut(&mut self) -> &mut crate::versions::Versions {
        &mut self.versions
    }

    /// The edits held that the chart file does not carry yet, in the order they
    /// were made. What the Versions panel reads its row for the unsaved edits
    /// from, and compares to know it has read these.
    #[must_use]
    pub fn unsaved_edits(&self) -> &[ChartEdit] {
        &self.pending_edits
    }

    /// The spec the page drawn was loaded from, when a live session is behind
    /// it: the chart as it is, a version the Versions panel's cursor draws, or a
    /// column the shelf previews. A test hook, for the reason
    /// [`Self::live_coordinator`] is public: what the page is drawn from has one
    /// honest answer, and it is this.
    #[must_use]
    pub fn live_spec(&self) -> Option<&brightfield_spec::ast::Spec> {
        self.live.as_ref().map(LiveDashboard::spec)
    }

    /// The saved version the chart was stepped back to and has not saved, by
    /// its id in the store.
    #[must_use]
    pub fn stepped_back_to(&self) -> Option<&str> {
        self.stepped_back.as_ref().map(|s| s.id.as_str())
    }

    /// The saved version the Versions panel's cursor has drawn in place of the
    /// chart, by its id, when the store recorded it, and the kind it recorded
    /// it as: `None` with the chart drawn as it is.
    #[must_use]
    pub fn shown_version(
        &self,
    ) -> Option<(
        &str,
        std::time::SystemTime,
        brightfield_protocol::chart_history::HistoryKind,
    )> {
        self.version_shown
            .as_ref()
            .map(|v| (v.id.as_str(), v.at, v.kind))
    }

    /// **What each tile is called, by the path of the plot it draws**: the
    /// column a tile bins, and `Map` for the hero that draws a coordinate pair.
    /// What the Versions panel leads a change with.
    #[must_use]
    pub fn tile_names(&self) -> Vec<(String, String)> {
        self.composed
            .plots
            .iter()
            .enumerate()
            .filter_map(|(i, plot)| {
                let facts = self.tile_columns.get(i)?;
                let name = if facts.paired.is_some() {
                    "Map".to_string()
                } else {
                    facts.column.clone()
                };
                Some((self.canonical_plot_path(&plot.path), name))
            })
            .collect()
    }

    /// **What a Save would change in the chart file**, as the changes between
    /// the text on disk and the text the held edits would write, into the
    /// version stepped back to where there is one: the Versions panel's row for
    /// the change not yet saved, worded as a listed version is.
    ///
    /// Reads the text a Save reads and places the edits as a Save places them,
    /// and writes nothing. An edit the text cannot take, or a text that cannot
    /// be read, leaves the list empty: the Save's own refusal says why.
    #[must_use]
    pub fn unsaved_changes(
        &self,
        target: &std::path::Path,
    ) -> Vec<brightfield_protocol::ChartChange> {
        let Some(text) = std::fs::read_to_string(target).ok().or_else(|| {
            self.spec_path
                .as_ref()
                .and_then(|from| std::fs::read_to_string(from).ok())
        }) else {
            return Vec::new();
        };
        let mut placed = self
            .stepped_back
            .as_ref()
            .map_or_else(|| text.clone(), |stepped| stepped.text.clone());
        for edit in &self.pending_edits {
            match write_chart_edit(&placed, edit) {
                Ok(next) => placed = next,
                Err(_) => return Vec::new(),
            }
        }
        brightfield_protocol::chart_history::changes_between(&text, &placed)
    }

    /// What `edit` is about, in words a reader who never saw a plot path can
    /// follow: the edit and the tile it was made on, by the column the tile
    /// draws, or by the plot's path for a plot no tile is recorded for.
    fn describe_edit(&self, edit: &ChartEdit) -> String {
        let plot = self.live_plot_path(edit.plot_path());
        let tile = self
            .composed
            .plots
            .iter()
            .position(|p| p.path == plot)
            .and_then(|i| self.tile_columns.get(i));
        match tile {
            Some(facts) => format!("{} on the {} tile", edit.summary(), facts.column),
            None => format!("{} on the plot at {plot}", edit.summary()),
        }
    }

    fn is_column_stacked(&self) -> bool {
        self.drawn_over.is_none()
            && !self.tile_columns.is_empty()
            && self
                .live
                .as_ref()
                .is_some_and(LiveDashboard::is_column_stacked)
    }

    fn canonical_plot_path(&self, path: &str) -> String {
        if self.is_column_stacked() {
            crate::pipeline::canonical_path_for_stacked(path)
        } else {
            path.to_string()
        }
    }

    fn live_plot_path(&self, path: &str) -> String {
        if self.is_column_stacked() {
            crate::pipeline::stacked_path_for_canonical(path)
        } else {
            path.to_string()
        }
    }

    fn canonicalize_edit(&self, edit: ChartEdit) -> ChartEdit {
        self.canonicalize_edit_for(
            edit,
            self.live
                .as_ref()
                .is_some_and(LiveDashboard::is_column_stacked),
        )
    }

    fn canonicalize_edit_for(&self, mut edit: ChartEdit, stacked: bool) -> ChartEdit {
        if self.drawn_over.is_none() && !self.tile_columns.is_empty() && stacked {
            let next = crate::pipeline::canonical_path_for_stacked(edit.plot_path());
            edit.plot_path_mut().0 = next;
        }
        edit
    }

    /// Lay the dashboard out into a box of `size` logical points and re-present
    /// it, returning whether the picture changed.
    ///
    /// `false` on a document with no live session, on a box this one is already
    /// composed into, and on a re-composite the engine refused — the previous
    /// picture stands in that last case, as it does for a refused gesture.
    ///
    /// The offered box is floored to whole points and held at or above
    /// [`MIN_CHART_EXTENT`] on each axis, so a pane reported at a fractional
    /// or vanishing size cannot re-query once per frame or ask for a scene
    /// with no range in it.
    ///
    /// **The page's height and the hero's are two numbers here, not one.** The
    /// box offered is the taller of the room and [`Self::set_min_page_height`]'s
    /// floor, because the column's tiles do not compress past their own; what
    /// the floor added is then handed to
    /// [`LiveDashboard::set_hero_bound`](crate::pipeline::LiveDashboard::set_hero_bound)
    /// so the hero is composed at the room it was offered and the growth is the
    /// column's alone. Both are written before the re-present, and either being
    /// news is what makes one happen.
    ///
    /// **And the hero's room is `size`'s height as offered.** The caller offers
    /// the height the first view has left after the chart's own toolbar, and
    /// the first view's body already stands below anything carved from the head
    /// of its pane, the shelf band. The second view's height does not enter: a
    /// sibling pane taller than the hero's, as the transposed layout's rows are
    /// beside a hero with a band above it, leaves the hero the room its own
    /// pane has, and the band is taken from that room once.
    /// `with_the_grid_transposed_the_rows_pane_and_the_page_are_as_before`
    /// reads the hero's plot against the foot of its pane, and
    /// `the_hero_is_composed_whole_inside_the_map_pane` holds it inside.
    pub fn reflow_to(&mut self, size: egui::Vec2) -> bool {
        let room = size.y.floor().max(MIN_CHART_EXTENT);
        let page = size
            .y
            .max(self.min_page_height)
            .floor()
            .max(MIN_CHART_EXTENT);
        let box_ = SpecRect::new(
            0.0,
            0.0,
            f64::from(size.x.floor().max(MIN_CHART_EXTENT)),
            f64::from(page),
        );
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let bound = live.set_hero_bound(f64::from((page - room).max(0.0)));
        let widths =
            live.set_page_widths(f64::from(self.page_widths.0), f64::from(self.page_widths.1));
        let tile_height = live.set_column_tile_height(self.column_tile_height.map(f64::from));
        let placements = live.set_plot_placements(self.plot_placements.clone());
        if !live.set_viewport(box_) && !bound && !widths && !tile_height && !placements {
            return false;
        }
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: reflow re-composite failed: {e}");
                self.interaction_fault = Some(ChartFault {
                    title: ENGINE_REFUSED.to_string(),
                    detail: e.to_string(),
                });
                false
            }
        }
    }

    /// **Put `kind` on the plot's binned axis, and recompose the page from the
    /// rewritten spec.**
    ///
    /// The switch's whole effect, in one call. It is a document EDIT and not
    /// view state: [`ChartEdit::SetPlotAttribute`] writes `xScale: log` into
    /// the live AST through [`brightfield_spec::edit::apply`], and the page is
    /// then rebuilt by [`LiveDashboard::load`] over the rewritten spec — which
    /// re-analyses, re-lowers and re-queries, so the tile's bins are cut in
    /// the new space by the engine rather than redrawn from the old ones.
    ///
    /// **What survives the rebuild and what does not.** The viewport, the hero
    /// bound and the ink mode are put back onto the new dashboard before it
    /// presents, because they are facts about the window this page is drawn in
    /// and the edit did not change the window. The engine session does not
    /// survive: a committed selection is dropped, because the reload builds a
    /// fresh coordinator. Today the switch is thrown before a brush is swept.
    ///
    /// Returns whether the picture changed. `false` — with the previous page
    /// standing, the way a refused gesture leaves it — for a document with no
    /// live session behind it, a plot index off the end, an axis with no
    /// attribute key, an edit the reload gate refused, and a reload or a
    /// present the engine refused.
    pub fn set_plot_scale(&mut self, plot: usize, axis: PlotAxis, kind: ScaleType) -> bool {
        let Some(key) = plot_scale_key(axis) else {
            return false;
        };
        self.set_plot_attribute(plot, key, kind.wire_name(), "the scale switch was refused")
    }

    /// **Write one plot's `stackOffset` and rebuild the page from it** — the
    /// normalise control's half of [`Self::set_plot_scale`], through the same
    /// edit, the same reload gate and the same rebuild.
    ///
    /// Returns whether the picture changed, refusing on the same five
    /// conditions the scale switch does.
    pub fn set_plot_stack_offset(&mut self, plot: usize, offset: StackOffset) -> bool {
        self.set_plot_attribute(
            plot,
            STACK_OFFSET_KEY,
            offset.wire_name(),
            "the normalise control was refused",
        )
    }

    /// Write one string attribute onto one plot's node in the LIVE spec and
    /// rebuild the page from it.
    ///
    /// The one write path both tile controls take, so what survives a pick —
    /// the viewport, the hero bound, the ink mode; not the engine session —
    /// cannot come to depend on which control was thrown. It holds the edit
    /// for the next Save, which marks the document [`Self::has_unsaved_edit`],
    /// after the rebuild succeeds: a refused switch leaves the previous page
    /// standing, and a page rebuilt over the spec it already had is not an
    /// edit.
    fn set_plot_attribute(&mut self, plot: usize, key: &str, value: &str, refused: &str) -> bool {
        let edit = |plot| ChartEdit::SetPlotAttribute {
            plot,
            key: key.to_string(),
            value: SpecValue::String(value.to_string()),
        };
        self.edit_plot(plot, edit, refused)
    }

    /// **Turn one plot's regions off or on, and rebuild the page.** Off writes
    /// `regions: off` on the plot through the edit the scale switch makes, so
    /// Save keeps it; on takes the key out, so a spec turned off and on again
    /// saves as it was, with no key that is not plain Mosaic.
    ///
    /// Returns whether the picture changed. `false`, with the previous page
    /// standing, for a plot index off the end, a document with no live session
    /// behind it, an edit [`brightfield_spec::edit::apply`] refused, and a
    /// reload or a present the engine refused.
    pub fn set_plot_regions(&mut self, plot: usize, on: bool) -> bool {
        let refused = "the regions switch was refused";
        if on {
            let edit = |plot| ChartEdit::RemovePlotAttribute {
                plot,
                key: brightfield_spec::parse::REGIONS_KEY.to_string(),
            };
            self.edit_plot(plot, edit, refused)
        } else {
            self.set_plot_attribute(
                plot,
                brightfield_spec::parse::REGIONS_KEY,
                brightfield_spec::parse::REGIONS_OFF,
                refused,
            )
        }
    }

    /// Whether the dashboard names saved charts, in which case the edit is
    /// refused: the file holds an entry for each such chart where the edit would
    /// need the plot's own text. Raises [`NAMED_CHARTS_REFUSAL`] as the fault.
    fn refuse_edit_on_named_charts(&mut self) -> bool {
        if !self.live.as_ref().is_some_and(LiveDashboard::names_charts) {
            return false;
        }
        self.interaction_fault = Some(ChartFault {
            title: NAMED_CHARTS_REFUSAL.to_string(),
            detail: String::new(),
        });
        true
    }

    /// Apply `edit`, made for one plot's node, to the LIVE spec and rebuild the
    /// page from it: what [`Self::set_plot_attribute`] and
    /// [`Self::set_plot_regions`] share.
    fn edit_plot(
        &mut self,
        plot: usize,
        edit: impl FnOnce(ComponentPath) -> ChartEdit,
        refused: &str,
    ) -> bool {
        // A switch thrown while the shelf's list draws a column it has not
        // kept is made to the kept page: the preview is put back first, so the
        // switch's edit is not made on a spec whose other edit is never saved.
        // A version the Versions panel's cursor draws is put back for the same
        // reason.
        if self.refuse_edit_on_named_charts() {
            return false;
        }
        // A column kept while its page loads is on the page this edit is made to.
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let path = ComponentPath(handle.path.clone());
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let stacked = live.is_column_stacked();
        let mut spec = live.spec_without_grid_scales();
        let clean_before = spec.clone();
        let edit = edit(path);
        if let Err(reason) = edit::apply(&mut spec, &edit) {
            self.interaction_fault = Some(ChartFault {
                title: refused.to_string(),
                detail: reason.reason().to_string(),
            });
            return false;
        }
        // A pick of the state already showing writes the value the spec holds,
        // and that is not an edit: it rebuilds the page and leaves the file
        // exactly as it was.
        let changed = spec != clean_before;
        match self.rebuild(spec, stacked) {
            Ok((live, composed)) => {
                self.live = Some(live);
                self.composed = composed;
                self.forget_gestures();
                self.publish_grid_condition();
                if changed {
                    let canonical = self.canonicalize_edit(edit);
                    self.pending_edits.push(canonical);
                    // The shelf's snapshots are whole specs, so one older than
                    // this switch would take the switch back with it.
                    self.shelf_undo.seal();
                }
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault {
                    title: ENGINE_REFUSED.to_string(),
                    detail: e,
                });
                false
            }
        }
    }

    /// Forget the gestures this document recorded, keeping the grid's: what a
    /// page drawn from a fresh session needs, since that session holds no
    /// gesture's clause and the grid's is published to it again. Without it
    /// the document would report a selection held over a session holding
    /// none, and Escape would be spent clearing nothing.
    fn forget_gestures(&mut self) {
        self.active_selections
            .retain(|(_, c)| c.0 == GRID_CONTRIBUTOR);
    }

    /// **Load the page again from `spec`**, with what the window decided about
    /// the page it replaces put back onto it: the viewport, the ink mode, the
    /// table's profiled columns the region names read, and `stacked` for
    /// whether `spec` is currently stacked in columns layout.
    /// The engine session is the new load's, so a committed selection is not
    /// carried. `Err` with the engine's words for a spec it would not load or
    /// present. The one rebuild the tile switches and the shelf both take.
    fn rebuild(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        stacked: bool,
    ) -> Result<(LiveDashboard, Composed), String> {
        // A column kept while its page loads lands before another page replaces
        // the one it was kept over.
        self.settle_shelf_keep();
        let Some(live) = self.live.as_ref() else {
            return Err("no live session is behind this chart".to_string());
        };
        let viewport = live.viewport();
        let mode = live.mode();
        // The open profiled the table once; the spec's edit did not change it,
        // so the region names keep reading the columns as typed.
        let region_columns = live.region_columns().to_vec();
        // The base the FIRST load resolved this spec's relative `file:` sources
        // against, carried on the dashboard itself — see
        // [`LiveDashboard::base_dir`]. NOT the parent of `spec_path`, which for
        // a dashboard generated from a data file is the scratch directory that
        // generated spec was written to: a file named by a relative path was
        // then looked for underneath it, and the switch replaced the picture
        // with the engine's refusal to query a file that is not there.
        let dir = live.base_dir().map(std::path::Path::to_path_buf);
        self.activity.begin(Activity::EngineQuery);
        let rebuilt = load_page(
            spec,
            dir.as_deref(),
            viewport,
            mode,
            region_columns,
            stacked,
        );
        self.activity.end(Activity::EngineQuery);
        // A page that drew is a new picture, and the fault described the last.
        if rebuilt.is_ok() {
            self.interaction_fault = None;
        }
        rebuilt.map_err(|e| e.to_string())
    }

    /// **Draw the plot at `plot` with `column` on `channel`, as a preview**: the
    /// page is loaded from the kept spec with the column put on the channel,
    /// and nothing is added to the edits Save writes, so the window is not
    /// marked unsaved by it.
    ///
    /// The column is put on the **kept** spec, not on the one drawn: a cursor
    /// moved from one column to the next previews the next one alone. A column
    /// the kept spec already has on the channel puts the kept page back, which
    /// is how a cursor moved back to the channel's own column draws the chart
    /// as it was. x and y are put by [`crate::shelf_edit::put_column`] and
    /// colour by [`crate::shelf_edit::put_colour`], against `table`, the
    /// profile of the table the chart reads; the mark's cell takes no column.
    ///
    /// Returns whether the page drawn changed. A refusal — a column the table
    /// does not have, a plot with no mark, a spec the engine will not load —
    /// puts the kept page back and says why in [`Self::chart_fault`], so the
    /// chart is not left drawn with a column the cursor is not on.
    pub fn preview_shelf_column(
        &mut self,
        plot: usize,
        channel: ShelfChannel,
        column: &str,
        table: &[ColumnProfile],
    ) -> bool {
        if self
            .shelf_load
            .as_ref()
            .is_some_and(|l| l.row.is_none() && l.channel == channel && l.column == column)
        {
            // Its page is already loading, as a preview or kept: asked for
            // again, as a chip still under the pointer after its click asks, it
            // is not waited for.
            return false;
        }
        // A column kept while its page loads is part of the spec this one is
        // put on, so it lands first.
        self.settle_shelf_keep();
        // A version the Versions panel's cursor draws is not the chart the
        // shelf edits: the chart as it is now is put back first.
        self.return_to_now();
        if self
            .shelf_preview
            .as_ref()
            .is_some_and(|p| p.row.is_none() && p.channel == channel && p.column == column)
        {
            // The cursor came back to the column drawn: a page loading for
            // another is not wanted.
            self.cancel_shelf_load();
            return false;
        }
        let Some((path, mut spec, stacked)) = self.shelf_kept_target(plot) else {
            return false;
        };
        let put = match channel {
            ShelfChannel::X | ShelfChannel::Y => {
                let axis = if channel == ShelfChannel::X {
                    PlotAxis::X
                } else {
                    PlotAxis::Y
                };
                let old = self.rule_written(plot, &spec, &path, axis);
                crate::shelf_edit::put_column_over(&mut spec, &path, axis, column, table, &old)
            }
            ShelfChannel::Colour => crate::shelf_edit::put_colour(&mut spec, &path, column, table),
            ShelfChannel::Mark => return false,
        };
        let edits = match put {
            Ok(edits) => edits,
            Err(refusal) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault {
                    title: SHELF_REFUSED.to_string(),
                    detail: refusal.to_string(),
                });
                return false;
            }
        };
        if edits.is_empty() {
            // The kept spec already has the column there.
            return self.drop_shelf_preview();
        }
        self.install_shelf_preview(spec, channel, column.to_string(), None, edits, stacked)
    }

    /// **Preview `kind` as the mark of `plot`**, without marking the window
    /// unsaved or writing into Save's pending edits.
    ///
    /// Applies [`crate::shelf_edit::put_mark`] onto the kept spec (so moving
    /// across marks previews each mark against the kept chart alone). Asking
    /// for the kind the kept plot already holds drops the preview and restores
    /// the kept page.
    pub fn preview_shelf_mark(&mut self, plot: usize, kind: MarkKind) -> bool {
        let wire = kind.wire_name();
        if self
            .shelf_load
            .as_ref()
            .is_some_and(|l| l.row.is_none() && l.channel == ShelfChannel::Mark && l.column == wire)
        {
            return false;
        }
        self.settle_shelf_keep();
        self.return_to_now();
        if self
            .shelf_preview
            .as_ref()
            .is_some_and(|p| p.row.is_none() && p.channel == ShelfChannel::Mark && p.column == wire)
        {
            self.cancel_shelf_load();
            return false;
        }
        let Some((path, mut spec, stacked)) = self.shelf_kept_target(plot) else {
            return false;
        };
        let edits = match crate::shelf_edit::put_mark(&mut spec, &path, kind) {
            Ok(edits) => edits,
            Err(refusal) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault {
                    title: SHELF_REFUSED.to_string(),
                    detail: refusal.to_string(),
                });
                return false;
            }
        };
        if edits.is_empty() {
            return self.drop_shelf_preview();
        }
        self.install_shelf_preview(
            spec,
            ShelfChannel::Mark,
            wire.to_string(),
            None,
            edits,
            stacked,
        )
    }

    /// The kept page: the one a preview standing replaced, or else the page
    /// drawn. What the shelf's band and an open list read as the channels the
    /// plot holds, since a preview is not kept.
    pub(crate) fn shelf_kept_page(&self) -> Option<(&LiveDashboard, &Composed)> {
        match &self.shelf_preview {
            Some(preview) => Some((&preview.kept.0, &preview.kept.1)),
            None => self.live.as_ref().map(|live| (live, &self.composed)),
        }
    }

    /// Plot path, kept spec, and column-stack state for the page a shelf
    /// preview edits: `preview.kept` when a preview is already up, or
    /// `self.live` otherwise.
    fn shelf_kept_target(
        &self,
        plot: usize,
    ) -> Option<(ComponentPath, brightfield_spec::ast::Spec, bool)> {
        match (&self.shelf_preview, &self.live) {
            (Some(preview), _) => preview.kept.1.plots.get(plot).map(|h| {
                (
                    ComponentPath(h.path.clone()),
                    preview.kept.0.spec_without_grid_scales(),
                    preview.kept.0.is_column_stacked(),
                )
            }),
            (None, Some(live)) => self.composed.plots.get(plot).map(|h| {
                (
                    ComponentPath(h.path.clone()),
                    live.spec_without_grid_scales(),
                    live.is_column_stacked(),
                )
            }),
            (None, None) => None,
        }
    }

    /// **Draw the page loaded from `spec` as the shelf's preview**, keeping the
    /// page it replaces so backing out puts it back as it stood: the tail a
    /// column's preview and a typed row's share. A spec the engine will not load
    /// puts the kept page back and says why in [`Self::chart_fault`].
    ///
    /// Where the shelf's pages load on a worker
    /// ([`Self::set_shelf_pages_on_a_worker`]) the page is asked for here and
    /// drawn on the frame it lands ([`Self::poll_shelf_load`]); until then the
    /// page drawn stays up and the window answers input. Returns whether the
    /// page drawn changed, or whether its load began.
    fn install_shelf_preview(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        channel: ShelfChannel,
        column: String,
        row: Option<&'static str>,
        edits: Vec<ChartEdit>,
        stacked: bool,
    ) -> bool {
        if self.shelf_pages_on_a_worker {
            return self.begin_shelf_load(spec, channel, column, row, edits, stacked);
        }
        let rebuilt = self.rebuild(spec, stacked);
        self.show_shelf_page(rebuilt, channel, column, row, edits)
    }

    /// Draw `page`, when it loaded, as the shelf's preview of `column` (or of
    /// `row`) on `channel`, keeping the page it replaces; put the kept page
    /// back and say why when it did not.
    fn show_shelf_page(
        &mut self,
        page: LoadedPage,
        channel: ShelfChannel,
        column: String,
        row: Option<&'static str>,
        edits: Vec<ChartEdit>,
    ) -> bool {
        match page {
            Ok((live, composed)) => {
                let shown_live = self.live.replace(live);
                let shown_composed = std::mem::replace(&mut self.composed, composed);
                // The page before this one is the kept page when no preview
                // was up, and the previous preview's — dropped — when one was.
                let kept = match self.shelf_preview.take() {
                    Some(previous) => previous.kept,
                    None => match shown_live {
                        Some(live) => (live, shown_composed),
                        None => return false,
                    },
                };
                self.shelf_preview = Some(ShelfPreview {
                    channel,
                    column,
                    row,
                    edits,
                    kept,
                });
                self.publish_grid_condition();
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault {
                    title: ENGINE_REFUSED.to_string(),
                    detail: e,
                });
                false
            }
        }
    }

    /// **Load the shelf's pages on a worker**, `on`, or on the window's thread
    /// before the call that asked for one returns, which is what a test that
    /// reads the page in the next line needs. The window `main` builds turns it
    /// on: a page's load opens a DuckDB session over the chart's data and runs
    /// every mark, and over a file of thousands of rows the window stopped
    /// answering for as long as each column under the list's cursor took.
    pub fn set_shelf_pages_on_a_worker(&mut self, on: bool) {
        self.shelf_pages_on_a_worker = on;
    }

    /// The column, and its channel, the shelf last asked to draw as a preview:
    /// the one whose page is loading on a worker, or else the one drawn
    /// ([`Self::shelf_preview`]).
    #[must_use]
    pub fn shelf_preview_asked(&self) -> Option<(ShelfChannel, &str)> {
        match self.shelf_load.as_ref() {
            Some(load) if load.keep.is_none() && load.row.is_none() => {
                Some((load.channel, load.column.as_str()))
            }
            _ => self.shelf_preview(),
        }
    }

    /// How many of the shelf's pages have begun loading on its worker.
    #[must_use]
    pub fn shelf_pages_begun(&self) -> usize {
        self.shelf_worker
            .begun
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether a shelf page is loading on a worker.
    #[must_use]
    pub fn shelf_page_loading(&self) -> bool {
        self.shelf_load.is_some()
    }

    /// Ask a worker for the page `spec` draws, as the shelf's preview of
    /// `column` (or of `row`) on `channel`. A load already under way is
    /// dropped: the last page asked for is the one drawn.
    fn begin_shelf_load(
        &mut self,
        spec: brightfield_spec::ast::Spec,
        channel: ShelfChannel,
        column: String,
        row: Option<&'static str>,
        edits: Vec<ChartEdit>,
        stacked: bool,
    ) -> bool {
        // A keep under way is never replaced: it lands first.
        self.settle_shelf_keep();
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let viewport = live.viewport();
        let mode = live.mode();
        let region_columns = live.region_columns().to_vec();
        let dir = live.base_dir().map(std::path::Path::to_path_buf);
        let (send, answer) = std::sync::mpsc::channel();
        let asked = self.shelf_worker.ask(PageRequest {
            spec,
            dir,
            viewport,
            mode,
            region_columns,
            stacked,
            send,
        });
        if let Err(e) = asked {
            // No thread to load on: the page drawn stays, and the preview is not drawn.
            eprintln!("warning: no thread to load the chart's page on: {e}");
            self.cancel_shelf_load();
            return false;
        }
        if self.shelf_load.is_none() {
            self.activity.begin(Activity::EngineQuery);
        }
        self.shelf_load = Some(ShelfLoad {
            channel,
            column,
            row,
            edits,
            keep: None,
            answer,
        });
        true
    }

    /// Drop the shelf page loading on a worker as a preview, if one is: its
    /// page is not drawn when it lands. A page whose keep was asked for is an
    /// edit made, not a preview, and is left to land.
    fn cancel_shelf_load(&mut self) {
        if self.shelf_load.as_ref().is_some_and(|l| l.keep.is_none()) {
            self.forget_shelf_load();
        }
    }

    /// Drop the shelf page loading on a worker, kept or not: what a document
    /// replaced by another does, since the edit was the replaced document's.
    fn forget_shelf_load(&mut self) {
        if self.shelf_load.take().is_some() {
            // The slot holds this load's request, if any: the newest asked for.
            self.shelf_worker.withdraw();
            self.activity.end(Activity::EngineQuery);
        }
    }

    /// **Draw the shelf's page if its worker has loaded it**: called once a
    /// frame. The page is drawn at the viewport and ink the window has now, and
    /// a keep asked for while it loaded is kept. Nothing compares specs here:
    /// every edit to the kept page, a version drawn and a document replaced
    /// either lets a kept load land first or drops a preview's. Returns whether
    /// a page landed, drawn or not.
    pub fn poll_shelf_load(&mut self) -> bool {
        let Some(load) = self.shelf_load.as_ref() else {
            return false;
        };
        let page = match load.answer.try_recv() {
            Ok(page) => page,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("the chart's page stopped loading before it finished".to_string())
            }
        };
        self.land_shelf_load(page);
        true
    }

    /// Whether a keep asked for while its page loaded has landed since the
    /// last call, by [`Self::poll_shelf_load`] or [`Self::settle_shelf_keep`]:
    /// the edit kept changed the channels the page binds, and the shelf's band
    /// and an open list read them before it. The window rebinds them when this
    /// answers true. Clears what it reports.
    pub fn take_shelf_keep_landed(&mut self) -> bool {
        std::mem::take(&mut self.shelf_keep_landed)
    }

    /// Whether a keep has landed that [`Self::take_shelf_keep_landed`] has
    /// not yet reported.
    #[must_use]
    pub fn shelf_keep_landed(&self) -> bool {
        self.shelf_keep_landed
    }

    /// Wait for a shelf page whose keep was asked for, and keep it: what Save
    /// and undo need before they read the edits kept.
    pub fn settle_shelf_keep(&mut self) {
        let Some(load) = self.shelf_load.as_ref().filter(|l| l.keep.is_some()) else {
            return;
        };
        let page = load.answer.recv().unwrap_or_else(|_| {
            Err("the chart's page stopped loading before it finished".to_string())
        });
        self.land_shelf_load(page);
    }

    /// Draw `page`, the one [`Self::shelf_load`] asked for, and keep it where a
    /// keep was asked for, which [`Self::take_shelf_keep_landed`] then reports.
    fn land_shelf_load(&mut self, page: LoadedPage) {
        let Some(load) = self.shelf_load.take() else {
            return;
        };
        self.activity.end(Activity::EngineQuery);
        // The window may have resized or changed its ink while the page loaded.
        let page = page.map(|(mut live, mut composed)| {
            if let Some(shown) = self.live.as_ref() {
                let moved = live.set_viewport(shown.viewport());
                let inked = live.set_mode(shown.mode());
                if moved || inked {
                    if let Ok(again) = live.present() {
                        composed = again;
                    }
                }
            }
            (live, composed)
        });
        if page.is_ok() {
            self.interaction_fault = None;
        }
        let ShelfLoad {
            channel,
            column,
            row,
            edits,
            keep,
            ..
        } = load;
        let shown = self.show_shelf_page(page, channel, column.clone(), row, edits);
        if let (true, Some(plot)) = (shown, keep) {
            if self.keep_standing_preview(plot, channel, &column) {
                self.shelf_keep_landed = true;
            }
        }
    }

    /// **Keep `column` on `channel`**: the page is drawn with it, as
    /// [`Self::preview_shelf_column`] draws it, and its edits join the edits
    /// Save writes, which marks the window [`Self::has_unsaved_edit`].
    ///
    /// A column already previewed there is kept without loading the page
    /// again. A column the kept spec already has on the channel is no edit, and
    /// keeping it adds nothing. A column whose page is loading on a worker is
    /// kept when the page lands ([`Self::poll_shelf_load`]). Returns whether an
    /// edit was kept, or will be once its page lands.
    pub fn keep_shelf_column(
        &mut self,
        plot: usize,
        channel: ShelfChannel,
        column: &str,
        table: &[ColumnProfile],
    ) -> bool {
        if self.refuse_edit_on_named_charts() {
            return false;
        }
        self.preview_shelf_column(plot, channel, column, table);
        if let Some(load) = self
            .shelf_load
            .as_mut()
            .filter(|l| l.row.is_none() && l.channel == channel && l.column == column)
        {
            // Its page is loading on a worker: it is kept when it lands.
            load.keep = Some(plot);
            return true;
        }
        self.keep_standing_preview(plot, channel, column)
    }

    /// **Keep `kind` as the mark of `plot`**: the page is drawn with it, as
    /// [`Self::preview_shelf_mark`] draws it, and its [`ChartEdit::ChangeMarkType`]
    /// edits join the edits Save writes, marking the window
    /// [`Self::has_unsaved_edit`].
    pub fn keep_shelf_mark(&mut self, plot: usize, kind: MarkKind) -> bool {
        if self.refuse_edit_on_named_charts() {
            return false;
        }
        let wire = kind.wire_name();
        self.preview_shelf_mark(plot, kind);
        if let Some(load) = self
            .shelf_load
            .as_mut()
            .filter(|l| l.row.is_none() && l.channel == ShelfChannel::Mark && l.column == wire)
        {
            load.keep = Some(plot);
            return true;
        }
        self.keep_standing_preview(plot, ShelfChannel::Mark, wire)
    }

    /// Keep the shelf's preview of `column` on `channel` standing on the plot at
    /// `plot`: the tail of [`Self::keep_shelf_column`]. Returns whether an edit
    /// was kept; a preview standing of another column is backed out of.
    fn keep_standing_preview(&mut self, plot: usize, channel: ShelfChannel, column: &str) -> bool {
        let Some(preview) = self.shelf_preview.take() else {
            return false;
        };
        if preview.channel != channel || preview.column != column {
            // The preview standing is another column's: put it back.
            self.shelf_preview = Some(preview);
            self.drop_shelf_preview();
            return false;
        }
        let before = preview.kept.0.spec_without_grid_scales();
        let stacked = preview.kept.0.is_column_stacked();
        let words = format!(
            "{}{}",
            Self::shelf_words(plot, channel, &preview.kept.1, &before, column),
            self.range_note(plot, channel, &preview.kept.1, &before, &preview.edits)
        );
        self.shelf_undo.push(
            before,
            KeptShelfEdit {
                words,
                added: preview.edits.len(),
                stacked,
                unstep: None,
            },
        );
        let canonical: Vec<ChartEdit> = preview
            .edits
            .into_iter()
            .map(|e| self.canonicalize_edit_for(e, stacked))
            .collect();
        self.pending_edits.extend(canonical);
        // The preview's page, drawn from a fresh session, is now the kept one.
        self.forget_gestures();
        true
    }

    /// **Write one settings row of the plot's `channel` axis and draw the chart
    /// at once**: a step of `h` `l`, a click on the row's value, a value typed
    /// into a row, or the `⌫` that puts it back to auto.
    ///
    /// The write is the shelf's edit path ([`crate::shelf_edit::put_setting`]):
    /// the value goes in as the type the key takes (a string, a switch, a
    /// number), a value equal to brightfield's own comes out as the key taken
    /// out, and the edit is applied as a fresh load applies it, so a title needs
    /// no writer of its own. The edit is kept at once, joins the edits Save
    /// writes, and is one `u` takes back; unlike a tile's switch it does not
    /// seal the shelf's undo, so a `u` steps over it to the edits before it.
    /// A scale change on the axis puts a range the file set back to auto in the
    /// same edit, so the one `u` takes both back.
    /// Returns whether the picture changed.
    pub fn set_axis_row(&mut self, plot: usize, edit: &RowEdit) -> bool {
        if self.refuse_edit_on_named_charts() {
            return false;
        }
        // A column kept while its page loads is on the page this edit is made to.
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let path = ComponentPath(handle.path.clone());
        let Some(live) = self.live.as_ref() else {
            return false;
        };
        let stacked = live.is_column_stacked();
        let before = live.spec_without_grid_scales();
        let (spec, applied) = match Self::axis_row_written(&before, &path, edit) {
            Ok(Some(written)) => written,
            Ok(None) => return false,
            Err(refusal) => {
                self.interaction_fault = Some(ChartFault {
                    title: SHELF_REFUSED.to_string(),
                    detail: refusal.to_string(),
                });
                return false;
            }
        };
        let was = self.setting_text(plot, &before, &path, edit.channel, edit.row);
        // Only an axis has a range, and a scale change there is the one write of
        // more than one edit that takes it out; colour's scale writes several
        // keys and has no range to name.
        let axis = matches!(edit.channel, ShelfChannel::X | ShelfChannel::Y);
        let range_note = if axis && applied.len() > 1 {
            let ends =
                self.setting_text(plot, &before, &path, edit.channel, crate::shelf::RANGE_ROW);
            format!(", and its range {ends} \u{2192} auto")
        } else {
            String::new()
        };
        let added = applied.len();
        match self.rebuild(spec, stacked) {
            Ok((live, composed)) => {
                // The plot is read where the rebuilt page holds it: a legend
                // moved below wraps the plot in a `vconcat`, and one moved from
                // below unwraps it.
                let after = composed
                    .plots
                    .get(plot)
                    .map_or(path, |h| ComponentPath(h.path.clone()));
                let now = self.setting_text(plot, live.spec(), &after, edit.channel, edit.row);
                self.live = Some(live);
                self.composed = composed;
                self.forget_gestures();
                self.publish_grid_condition();
                self.shelf_undo.push(
                    before,
                    KeptShelfEdit {
                        words: format!(
                            "{} {}: {was} \u{2192} {now}{range_note}",
                            edit.channel.word(),
                            edit.row
                        ),
                        added,
                        stacked,
                        unstep: None,
                    },
                );
                let canonical: Vec<ChartEdit> = applied
                    .into_iter()
                    .map(|e| self.canonicalize_edit(e))
                    .collect();
                self.pending_edits.extend(canonical);
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.interaction_fault = Some(ChartFault {
                    title: ENGINE_REFUSED.to_string(),
                    detail: e,
                });
                false
            }
        }
    }

    /// **Draw the plot at `plot` with a settings row set to what is being typed
    /// into it, as a preview**: the title's words or the tick count, drawn on the
    /// axis as they are typed, with nothing added to the edits Save writes and
    /// the window not marked unsaved.
    ///
    /// The value is written onto the **kept** spec by the path [`Self::set_axis_row`]
    /// keeps it by, so what the preview draws is what keeping it draws, and a
    /// value typed after another previews the new one alone. A value that is no
    /// edit — brightfield's own, or what the file already says — puts the kept
    /// page back, which is how a field typed back to the title the axis already
    /// has draws the chart as it was. Returns whether the page drawn changed.
    pub fn preview_axis_row(&mut self, plot: usize, edit: &RowEdit) -> bool {
        self.settle_shelf_keep();
        self.return_to_now();
        let Some((path, kept_spec, stacked)) = self.shelf_kept_target(plot) else {
            return false;
        };
        match Self::axis_row_written(&kept_spec, &path, edit) {
            Ok(Some((spec, applied))) => self.install_shelf_preview(
                spec,
                edit.channel,
                String::new(),
                Some(edit.row),
                applied,
                stacked,
            ),
            Ok(None) => self.drop_shelf_preview(),
            Err(refusal) => {
                self.drop_shelf_preview();
                self.interaction_fault = Some(ChartFault {
                    title: SHELF_REFUSED.to_string(),
                    detail: refusal.to_string(),
                });
                false
            }
        }
    }

    /// `edit` written onto `before`, the plot at `path`: the spec it makes and the
    /// edit applied, or `None` where the spec already reads as asked or the row
    /// has no key to write.
    ///
    /// The value goes in as the type the key takes, and one equal to brightfield's
    /// own comes out as the key taken out. For the title brightfield's own is the
    /// column's name, which only the plot knows, so it is read off the plot's
    /// binding; a plot that binds no column has no derived title, and no typed
    /// words equal it.
    fn axis_row_written(
        before: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        edit: &RowEdit,
    ) -> Result<
        Option<(brightfield_spec::ast::Spec, Vec<ChartEdit>)>,
        crate::shelf_edit::ShelfRefusal,
    > {
        use crate::shelf::SettingValue;
        use crate::shelf_edit::SettingWrite;
        if let SettingValue::ColourScale(write) = &edit.value {
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_colour_scale(&mut spec, path, write)?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        if edit.channel == ShelfChannel::Colour
            && edit.row == crate::shelf::SCALE_ROW
            && edit.value == SettingValue::Auto
        {
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_colour_scale(
                &mut spec,
                path,
                &crate::shelf::ColourScaleWrite::Linear,
            )?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        // A count typed into the steps row is always written: Mosaic's
        // thresholds differ from the default's, so the file names the count the
        // scale is drawn with, and auto is the default count by name.
        if let (ShelfChannel::Colour, crate::shelf::STEPS_ROW) = (edit.channel, edit.row) {
            let count = match &edit.value {
                SettingValue::Count(count) => *count,
                SettingValue::Auto => brightfield_spec::layout::DEFAULT_COLOUR_STEPS,
                _ => return Ok(None),
            };
            let mut spec = before.clone();
            let edits = crate::shelf_edit::put_colour_scale(
                &mut spec,
                path,
                &crate::shelf::ColourScaleWrite::Steps { count },
            )?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        // The pivot is written by name for the same reason: Mosaic's is 0. Its
        // auto is a number only the column's profile knows, which the list sends
        // as one, so an auto with no number has nothing to write.
        if edit.channel == ShelfChannel::Colour
            && edit.row == crate::shelf::PIVOT_ROW
            && edit.value == SettingValue::Auto
        {
            return Ok(None);
        }
        // On a diverging scale the scheme row chooses between brightfield's
        // pair, held as its colours, and `rdbu`, which the pair's `colorRange`
        // would otherwise cover. Either replaces colours of the analyst's own.
        if edit.channel == ShelfChannel::Colour && edit.row == crate::shelf::SCHEME_ROW {
            let rdbu = match &edit.value {
                SettingValue::Word(word) if word == "rdbu" => Some(true),
                SettingValue::Auto => Some(false),
                _ => None,
            };
            let diverging = edit::plot_at_path(before, &path.0).is_some_and(|plot| {
                brightfield_spec::layout::resolve_colour_scale_diverging(plot, &before.params)
            });
            if let (true, Some(rdbu)) = (diverging, rdbu) {
                let mut spec = before.clone();
                let edits = crate::shelf_edit::put_diverging_scheme(&mut spec, path, rdbu)?;
                return Ok((!edits.is_empty()).then_some((spec, edits)));
            }
            // On a linear or stepped scale over colours of the analyst's own, a
            // scheme chosen, or `⌫`, takes the colours out: they are drawn in
            // place of any scheme.
            let own_colours = edit::plot_at_path(before, &path.0)
                .is_some_and(|plot| crate::shelf::own_colour_range(before, plot).is_some());
            if !diverging && own_colours {
                let scheme = match &edit.value {
                    SettingValue::Word(word) => {
                        match brightfield_render::scale::SequentialScheme::from_wire(word) {
                            Some(scheme) => Some(scheme),
                            None => return Ok(None),
                        }
                    }
                    SettingValue::Auto => None,
                    _ => return Ok(None),
                };
                let mut spec = before.clone();
                let edits = crate::shelf_edit::put_scheme_over_range(&mut spec, path, scheme)?;
                return Ok((!edits.is_empty()).then_some((spec, edits)));
            }
        }
        // Colour's legend row places the legend. Right is what the colour edit
        // writes, so a file with no legend node is given one at the right
        // rather than the choice being dropped as a default.
        if edit.channel == ShelfChannel::Colour && edit.row == crate::shelf::LEGEND_ROW {
            let at = match &edit.value {
                SettingValue::Word(word) => edit::LegendPlacement::from_wire(word),
                SettingValue::Auto => Some(edit::LegendPlacement::Right),
                _ => None,
            };
            let Some(at) = at else { return Ok(None) };
            if edit::colour_legend_placement(before, &path.0) == at {
                return Ok(None);
            }
            let mut spec = before.clone();
            let placed = ChartEdit::PlaceColourLegend {
                plot: path.clone(),
                at,
            };
            edit::apply_for_fresh_load(&mut spec, &placed)
                .map_err(crate::shelf_edit::ShelfRefusal::Edit)?;
            return Ok(Some((spec, vec![placed])));
        }
        let Some(key) = crate::shelf::row_key(edit.channel, edit.row) else {
            return Ok(None);
        };
        let default = if edit.row == crate::shelf::TITLE_ROW {
            SpecValue::String(Self::derived_title(before, path, edit.channel).unwrap_or_default())
        } else if let Some(default) = crate::shelf::row_default(edit.row) {
            default
        } else {
            return Ok(None);
        };
        // `⌫` on colour's scheme row names viridis where the plot names a scheme
        // and is no edit where it names none: a saved file names the scheme it
        // is drawn in, since brightfield's default is not Mosaic's.
        if edit.row == crate::shelf::SCHEME_ROW && edit.value == SettingValue::Auto {
            let names_one =
                edit::plot_at_path(before, &path.0).is_some_and(|p| p.attributes.contains_key(key));
            if !names_one {
                return Ok(None);
            }
        }
        let write = match &edit.value {
            SettingValue::Auto if edit.row == crate::shelf::SCHEME_ROW => {
                SettingWrite::Value(SpecValue::String(
                    brightfield_render::scale::SequentialScheme::default()
                        .wire_name()
                        .to_string(),
                ))
            }
            // Mosaic reads `Fixed` with its capital.
            SettingValue::Word(word)
                if edit.row == crate::shelf::DOMAIN_ROW && word == crate::shelf::FIXED_DOMAIN =>
            {
                SettingWrite::Value(SpecValue::String("Fixed".to_string()))
            }
            SettingValue::Word(word) => SettingWrite::Value(SpecValue::String(word.clone())),
            SettingValue::Text(words) => SettingWrite::Value(SpecValue::String(words.clone())),
            SettingValue::Switch(on) => SettingWrite::Value(SpecValue::Bool(*on)),
            SettingValue::Count(n) => {
                SettingWrite::Value(SpecValue::Integer(i64::try_from(*n).unwrap_or(i64::MAX)))
            }
            SettingValue::Ends(ends) => SettingWrite::Value(SpecValue::Array(vec![
                crate::shelf_edit::number_value(ends.lo),
                crate::shelf_edit::number_value(ends.hi),
            ])),
            SettingValue::Number(n) => {
                SettingWrite::Value(crate::shelf_edit::number_value(n.get()))
            }
            // Written whole above.
            SettingValue::ColourScale(_) => return Ok(None),
            SettingValue::Auto => SettingWrite::Auto,
        };
        let mut spec = before.clone();
        // `⌫` on the range row takes the axis's ends out wherever the file holds
        // them: a pair under `xyDomain` is handed to the other axis, which the
        // axis's own key does not name.
        if edit.row == crate::shelf::RANGE_ROW && write == SettingWrite::Auto {
            let axis = match edit.channel {
                ShelfChannel::X => PlotAxis::X,
                ShelfChannel::Y => PlotAxis::Y,
                ShelfChannel::Mark | ShelfChannel::Colour => return Ok(None),
            };
            let edits = crate::shelf_edit::put_range_to_auto(&mut spec, path, axis)?;
            return Ok((!edits.is_empty()).then_some((spec, edits)));
        }
        let Some(applied) = crate::shelf_edit::put_setting(&mut spec, path, key, &default, &write)?
        else {
            return Ok(None);
        };
        let mut edits = vec![applied];
        // A scale change puts a range the file set back to auto, in the same edit.
        if edit.row == crate::shelf::SCALE_ROW {
            let axis = match edit.channel {
                ShelfChannel::X => Some(PlotAxis::X),
                ShelfChannel::Y => Some(PlotAxis::Y),
                ShelfChannel::Mark | ShelfChannel::Colour => None,
            };
            if let Some(axis) = axis {
                edits.extend(crate::shelf_edit::put_range_to_auto(&mut spec, path, axis)?);
            }
        }
        Ok(Some((spec, edits)))
    }

    /// The words that add a range put back to auto to an edit's, from the spec
    /// `before` it: empty where `edits` take no range out.
    fn range_note(
        &self,
        plot: usize,
        channel: ShelfChannel,
        composed: &Composed,
        before: &brightfield_spec::ast::Spec,
        edits: &[ChartEdit],
    ) -> String {
        let cleared = edits.iter().any(|e| match e {
            ChartEdit::RemovePlotAttribute { key, .. }
            | ChartEdit::SetPlotAttribute { key, .. } => key.ends_with("Domain"),
            _ => false,
        });
        let Some(handle) = composed.plots.get(plot) else {
            return String::new();
        };
        // Only an axis has a range: a column put on colour takes the old
        // column's domain out, which is no range.
        if !cleared || !matches!(channel, ShelfChannel::X | ShelfChannel::Y) {
            return String::new();
        }
        let ends = self.setting_text(
            plot,
            before,
            &ComponentPath(handle.path.clone()),
            channel,
            crate::shelf::RANGE_ROW,
        );
        format!(", and its range {ends} \u{2192} auto")
    }

    /// The title brightfield draws on `channel`'s axis of the plot at `path` when
    /// the file names none: the name of the column the axis holds.
    fn derived_title(
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        channel: ShelfChannel,
    ) -> Option<String> {
        let plot = edit::plot_at_path(spec, &path.0)?;
        let channels = ShelfChannels::of_plot(plot)?;
        let held = match channel {
            ShelfChannel::X => channels.x,
            ShelfChannel::Y => channels.y,
            ShelfChannel::Colour | ShelfChannel::Mark => return None,
        };
        match held {
            Binding::Column(name) => Some(name),
            Binding::Unset | Binding::Expression => None,
        }
    }

    /// What `channel`'s settings row `row` reads on the plot at `path` in `spec`,
    /// which stands as the page's plot number `plot`: the words the shelf names an
    /// edit by. The rows are read as the inspector reads them, with the formats the
    /// rule gives each axis's column.
    fn setting_text(
        &self,
        plot: usize,
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        channel: ShelfChannel,
        row: &str,
    ) -> String {
        edit::plot_at_path(spec, &path.0)
            .and_then(|node| {
                let channels = ShelfChannels::of_plot(node)?;
                let (x, y) = self.rule_formats(plot, node, &channels);
                let settings =
                    crate::shelf::ChannelSettings::of_plot(spec, node, &path.0, &channels)
                        .with_rule_formats(x.as_deref(), y.as_deref());
                settings
                    .rows(channel)
                    .iter()
                    .find(|r| r.name == row)
                    .map(|r| r.value.clone())
            })
            .unwrap_or_else(|| crate::shelf::AUTO.to_string())
    }

    /// The format the rule gives each of `node`'s axes from its column's type, for the
    /// page's plot number `plot`: the held column's own, or, on an axis drawn from an
    /// expression, the tile column's when the expression names that column and no other.
    pub(crate) fn rule_formats(
        &self,
        plot: usize,
        node: &brightfield_spec::ast::PlotNode,
        channels: &ShelfChannels,
    ) -> (Option<String>, Option<String>) {
        let rule = |axis: &Binding, key: &str| {
            let column = self.rule_column(plot, node, axis, key)?;
            self.column_facts
                .get(column)?
                .representation
                .tick_format
                .clone()
        };
        (rule(&channels.x, "x"), rule(&channels.y, "y"))
    }

    /// The column the rule reads for an axis of `node`, the page's plot number `plot`, that
    /// holds `binding` under the channel `key`: the held column, or, for an expression, the
    /// tile column when the expression names that column and no other.
    fn rule_column<'a>(
        &'a self,
        plot: usize,
        node: &brightfield_spec::ast::PlotNode,
        binding: &'a Binding,
        key: &str,
    ) -> Option<&'a str> {
        match binding {
            Binding::Column(name) => Some(name.as_str()),
            Binding::Expression => self
                .tile_columns()
                .get(plot)
                .map(|c| c.column.as_str())
                .filter(|t| expression_names_only(node, key, t)),
            Binding::Unset => None,
        }
    }

    /// What a generated tile writes on `axis` of the plot at `path` in `spec`, the page's plot
    /// number `plot`, for the column the axis holds: the rule's tick format for it, and its name
    /// with and without the rule's unit. Empty where the axis holds no column the rule reads.
    fn rule_written(
        &self,
        plot: usize,
        spec: &brightfield_spec::ast::Spec,
        path: &ComponentPath,
        axis: PlotAxis,
    ) -> crate::shelf_edit::RuleWritten {
        let Some(node) = edit::plot_at_path(spec, &path.0) else {
            return crate::shelf_edit::RuleWritten::default();
        };
        let Some(channels) = ShelfChannels::of_plot(node) else {
            return crate::shelf_edit::RuleWritten::default();
        };
        let (binding, key) = match axis {
            PlotAxis::X => (&channels.x, "x"),
            PlotAxis::Y => (&channels.y, "y"),
        };
        let Some(column) = self.rule_column(plot, node, binding, key) else {
            return crate::shelf_edit::RuleWritten::default();
        };
        let shown = self.column_facts.get(column).map(|f| &f.representation);
        let mut titles = vec![column.to_string()];
        if let Some(unit) = shown.and_then(|r| r.title_unit.as_ref()) {
            titles.push(format!("{column} ({unit})"));
        }
        crate::shelf_edit::RuleWritten {
            tick_format: shown.and_then(|r| r.tick_format.clone()),
            titles,
        }
    }

    /// **The shelf's words for putting `column` on `channel`**, from the spec
    /// `before` the edit: `x axis: longitude → median_income`. A channel that
    /// held no column reads `none` and one that held an expression reads
    /// [`crate::shelf::AN_EXPRESSION`].
    fn shelf_words(
        plot: usize,
        channel: ShelfChannel,
        composed: &Composed,
        before: &brightfield_spec::ast::Spec,
        column: &str,
    ) -> String {
        if channel == ShelfChannel::Mark {
            let was = composed
                .plots
                .get(plot)
                .and_then(|h| edit::plot_at_path(before, &h.path))
                .and_then(ShelfChannels::of_plot)
                .map(|c| c.mark)
                .unwrap_or_else(|| "none".to_string());
            return format!("{}: {was} \u{2192} {column}", channel.word());
        }
        let held = composed
            .plots
            .get(plot)
            .and_then(|h| edit::plot_at_path(before, &h.path))
            .and_then(ShelfChannels::of_plot)
            .map(|c| match channel {
                ShelfChannel::X => c.x,
                ShelfChannel::Y => c.y,
                ShelfChannel::Colour => c.colour,
                ShelfChannel::Mark => Binding::Unset,
            });
        let was = match held {
            Some(Binding::Column(name)) => name,
            Some(Binding::Expression) => crate::shelf::AN_EXPRESSION.to_string(),
            Some(Binding::Unset) | None => "none".to_string(),
        };
        format!("{}: {was} \u{2192} {column}", channel.word())
    }

    /// **Take back the last column kept from the shelf**: the page is drawn
    /// from the spec the column was kept onto, and the edits it added come off
    /// the edits Save writes, so a window with no other edit is no longer marked
    /// [`Self::has_unsaved_edit`] and a Save writes no trace of it
    /// (`after_the_only_edit_is_taken_back_the_title_is_clean_and_save_writes_no_trace`).
    ///
    /// A column the list is previewing and has not kept is backed out of first,
    /// so what `u` takes back is a kept edit and not the preview. Where the shelf
    /// has no column kept since the last Save, the document is as it was; so it
    /// is where the engine would not load the page the edit began from, which
    /// leaves the edit kept and says why in [`Self::chart_fault`]. Returns
    /// the words of the edit taken back.
    pub fn undo_shelf_edit(&mut self) -> Option<String> {
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        self.return_to_now();
        let (before, edit) = self.shelf_undo.take()?;
        match self.rebuild(before.clone(), edit.stacked) {
            Ok((live, composed)) => {
                self.live = Some(live);
                self.composed = composed;
                self.forget_gestures();
                self.publish_grid_condition();
                let KeptShelfEdit {
                    words,
                    added,
                    stacked: _,
                    unstep,
                } = edit;
                if let Some(unstep) = unstep {
                    // A step back taken back: the change it went over is held
                    // again, as it stood.
                    self.pending_edits = unstep.pending;
                    self.stepped_back = unstep.stepped;
                } else {
                    let kept = self.pending_edits.len().saturating_sub(added);
                    self.pending_edits.truncate(kept);
                }
                self.canvas.invalidate();
                Some(words)
            }
            Err(e) => {
                self.shelf_undo.push(before, edit);
                self.interaction_fault = Some(ChartFault {
                    title: ENGINE_REFUSED.to_string(),
                    detail: e,
                });
                None
            }
        }
    }

    /// The sentence the status band says while an open settings field refuses
    /// its text.
    #[must_use]
    pub fn shelf_refusal(&self) -> Option<&str> {
        self.shelf_refusal.as_deref()
    }

    /// Record this frame's open-field refusal for the status band, or clear it.
    pub fn set_shelf_refusal(&mut self, sentence: Option<String>) {
        self.shelf_refusal = sentence;
    }

    /// Note that a key performed `verb` in one of the document's panes.
    pub fn note_key_answered(&mut self, verb: &'static str) {
        self.keys_answered.push(verb);
    }

    /// The verbs a key performed in the document's panes since this was last
    /// called.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// The last column kept from the shelf since the last Save, in the shelf's
    /// words — what `u` would take back, which the status band names.
    #[must_use]
    pub fn last_shelf_edit(&self) -> Option<&str> {
        self.shelf_undo.words()
    }

    /// **Back out of the column previewed**: the kept page is put back as it
    /// stood, the viewport and ink mode the window has now carried onto it,
    /// and nothing is added to the edits Save writes. Returns whether a
    /// preview was up to back out of.
    pub fn drop_shelf_preview(&mut self) -> bool {
        self.cancel_shelf_load();
        let Some(preview) = self.shelf_preview.take() else {
            return false;
        };
        self.put_back(preview.kept);
        true
    }

    /// Put `kept` back as the page drawn, the viewport and ink mode the window
    /// has now carried onto it: what backing out of a preview does, the
    /// shelf's column or the Versions panel's version.
    fn put_back(&mut self, kept: (LiveDashboard, Composed)) {
        let (mut live, mut composed) = kept;
        if let Some(shown) = self.live.as_ref() {
            let moved = live.set_viewport(shown.viewport());
            let inked = live.set_mode(shown.mode());
            if moved || inked {
                self.activity.begin(Activity::EngineQuery);
                if let Ok(again) = live.present() {
                    composed = again;
                }
                self.activity.end(Activity::EngineQuery);
            }
        }
        self.live = Some(live);
        self.composed = composed;
        self.publish_grid_condition();
        self.canvas.invalidate();
    }

    /// The column the shelf's list is drawing and has not kept, and the
    /// channel it is drawn on.
    #[must_use]
    pub fn shelf_preview(&self) -> Option<(ShelfChannel, &str)> {
        self.shelf_preview
            .as_ref()
            .map(|p| (p.channel, p.column.as_str()))
    }

    /// **Move the Versions panel's cursor a row and draw the chart as the
    /// version it moves to**, older for `down` and newer for not.
    ///
    /// The version is drawn as a preview, as the shelf draws a column under its
    /// cursor: the page is loaded from the version's text, the page it replaced
    /// is kept for [`Self::return_to_now`], and no edit is added to what Save
    /// writes, so the window's unsaved mark is as it was. A move past the
    /// oldest or the newest row leaves the cursor where it is
    /// (`j_and_k_move_the_cursor_and_draw_the_chart_as_the_version_under_it`).
    ///
    /// A version the store will not give up, whose text does not read as a
    /// chart, or that the engine will not load is not drawn: the chart stays as
    /// it was and [`Self::chart_fault`] says why under [`VERSION_REFUSED`]. The
    /// cursor stays on its row, so the next move goes past it. Returns whether
    /// the chart was drawn as the version.
    pub fn move_version_cursor(&mut self, down: bool) -> bool {
        let Some(row) = self.versions.move_cursor(down) else {
            return false;
        };
        match self.versions.read_version(&row.id) {
            Ok(text) => self.show_version(&row.id, row.at, row.recorded, &text),
            Err(why) => {
                self.refuse_version(why);
                false
            }
        }
    }

    /// Draw the chart as the version `id`, recorded `at` as `kind` with `text`,
    /// keeping the page drawn before the cursor first moved. See
    /// [`Self::move_version_cursor`].
    fn show_version(
        &mut self,
        id: &str,
        at: std::time::SystemTime,
        kind: brightfield_protocol::chart_history::HistoryKind,
        text: &str,
    ) -> bool {
        // A column kept while its page loads is on the page a version replaces.
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        if self.version_shown.as_ref().is_some_and(|v| v.id == id) {
            return true;
        }
        let spec = match version_spec(text, self.spec_path.as_deref(), self.drawn_over.as_ref()) {
            Ok(spec) => spec,
            Err(e) => {
                self.refuse_version(format!("the version's text does not read as a chart: {e}"));
                return false;
            }
        };
        match self.rebuild(spec, false) {
            Ok((live, composed)) => {
                let shown_live = self.live.replace(live);
                let shown_composed = std::mem::replace(&mut self.composed, composed);
                // The page kept is the one drawn before the cursor first
                // moved, not the version drawn before this one.
                let kept = match self.version_shown.take() {
                    Some(previous) => previous.kept,
                    None => match shown_live {
                        Some(live) => (live, shown_composed),
                        None => return false,
                    },
                };
                self.version_shown = Some(VersionShown {
                    id: id.to_string(),
                    at,
                    kind,
                    kept,
                });
                // A refusal named the version drawn before this one.
                self.interaction_fault = None;
                self.publish_grid_condition();
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.refuse_version(e);
                false
            }
        }
    }

    /// Leave the chart as it is drawn and say why a version was not drawn.
    fn refuse_version(&mut self, why: String) {
        self.interaction_fault = Some(ChartFault {
            title: VERSION_REFUSED.to_string(),
            detail: why,
        });
    }

    /// **Draw the chart as it was before the Versions panel's cursor moved**:
    /// the page kept when it first moved is put back, with the viewport and ink
    /// mode the window has now carried onto it, and the cursor leaves the rows.
    /// The edits held and the unsaved mark are as they were, because drawing a
    /// version changed neither. Returns whether a version was drawn to leave.
    pub fn return_to_now(&mut self) -> bool {
        self.versions.clear_cursor();
        let Some(shown) = self.version_shown.take() else {
            return false;
        };
        self.put_back(shown.kept);
        true
    }

    /// **Step the chart back to the version under the Versions panel's
    /// cursor, as an unsaved edit**, which Save writes.
    ///
    /// The version is left drawn, the window is marked unsaved, and the chart
    /// file is as it was until Save, which writes the version's text
    /// ([`Self::save_chart_at`];
    /// `enter_steps_back_as_an_unsaved_edit_and_save_writes_the_versions_bytes`). The change it steps over —
    /// the edits held and any step back before it — is put on the undo stack
    /// as one edit, so `u` draws the chart with it again and holds it as it
    /// stood. A version that cannot be drawn is not stepped back to, and says
    /// why as [`Self::move_version_cursor`] does. Returns whether it stepped
    /// back.
    pub fn step_back_to_cursor(&mut self) -> bool {
        let Some((id, at, kind)) = self
            .versions
            .cursor_row()
            .map(|(_, row)| (row.id.clone(), row.at, row.recorded))
        else {
            return false;
        };
        let text = match self.versions.read_version(&id) {
            Ok(text) => text,
            Err(why) => {
                self.refuse_version(why);
                return false;
            }
        };
        if !self.show_version(&id, at, kind, &text) {
            return false;
        }
        let Some(shown) = self.version_shown.take() else {
            return false;
        };
        let before = shown.kept.0.spec_without_grid_scales();
        let stacked = shown.kept.0.is_column_stacked();
        let words = format!(
            "stepped back to the version {} at {}",
            crate::versions::as_words(kind),
            self.versions.time_words(at)
        );
        let unstep = Unstep {
            pending: std::mem::take(&mut self.pending_edits),
            stepped: self.stepped_back.take(),
        };
        self.shelf_undo.push(
            before,
            KeptShelfEdit {
                words,
                added: 0,
                stacked,
                unstep: Some(unstep),
            },
        );
        self.stepped_back = Some(SteppedBack { id, text });
        self.versions.clear_cursor();
        // The version's page, drawn from a fresh session, is now the kept one.
        self.forget_gestures();
        true
    }

    /// What the grid laid out on this frame, if it drew — the read half of
    /// [`Self::table_drawn`].
    ///
    /// `None` for a frame that drew no table, which is the answer a caller
    /// wants: a rect left standing from a frame that did draw one would aim a
    /// readout at a table the reader is no longer looking at.
    #[must_use]
    pub fn grid_drawn(&self) -> Option<&crate::data_grid::TableDrawn> {
        self.table_drawn.as_ref()
    }

    /// How many tables the grid filed this frame — see [`Self::tables_filed`].
    #[must_use]
    pub const fn tables_filed(&self) -> usize {
        self.tables_filed
    }

    /// Forget the last frame's table record before this frame's grid draws.
    ///
    /// Called by the window once per frame, ahead of the canvas, so what the
    /// record holds afterwards is what this frame drew and nothing older.
    pub fn begin_grid_frame(&mut self) {
        self.table_drawn = None;
        self.tables_filed = 0;
        self.column_rows_drawn.clear();
        self.column_list_drawn = None;
        self.rehomed_plots.clear();
    }

    /// Where the inspector's Column section drew the selected column's
    /// distribution bar on the last frame, while it drew one.
    #[must_use]
    pub fn column_bar_rect(&self) -> Option<egui::Rect> {
        self.column_bar
    }

    /// Forget the controls the last frame drew on this document — the chart
    /// pane's list and the grid pane's two switches — before this frame draws
    /// any.
    ///
    /// Called by the window at the top of each frame, the front door's
    /// included, because the door and a canvas holding the graph draw neither
    /// pane, and a record left standing would name a control that is not on
    /// the screen: without it
    /// `with_the_graph_on_the_canvas_every_control_still_carries_a_name`
    /// finds a stale layout-switch state. These three records are read into
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls),
    /// so what they hold is this frame's.
    pub fn begin_controls_frame(&mut self) {
        self.controls.clear();
        self.column_bar = None;
        self.grid_layout_switch = None;
        self.grid_scale_switch = None;
        self.column_heading_strip = None;
        // A band the last frame did not draw holds no keys this frame, however
        // it held them when it was last drawn.
        if self.grid_foot.drawn.take().is_none() {
            self.grid_foot.release_keys();
        }
    }

    /// Move the grid's cursor one cell along `step`, and say whether it moved.
    ///
    /// Bounded by the table the grid last drew: a move past its last row or
    /// last column, or before its first, leaves the cursor where it was. A move
    /// asks the grid's next draw to scroll the cursor's cell into view. With
    /// no cursor, or no table drawn, nothing moves.
    ///
    /// Called before this frame's grid draws, so [`Self::grid_drawn`] is the
    /// last frame's table — the one the reader pressed the key over.
    pub fn move_grid_cursor(&mut self, step: crate::data_grid::CursorStep) -> bool {
        let (Some(at), Some(table)) = (self.grid_cursor, self.table_drawn.as_ref()) else {
            return false;
        };
        let Some(to) = at.moved(step, table.rows, table.columns) else {
            return false;
        };
        self.grid_cursor = Some(to);
        self.grid_cursor_reveal = true;
        true
    }

    /// File what the grid's table laid out this frame, and count the filing.
    pub fn file_table_drawn(&mut self, drawn: Option<crate::data_grid::TableDrawn>) {
        if drawn.is_some() {
            self.tables_filed += 1;
        }
        self.table_drawn = drawn;
    }

    /// The live coordinator behind this document, when one is attached — the
    /// data-grid pane's read path: the windowed step-rows seam, plus the
    /// interaction generation those reads are cache-keyed to. `None` for a
    /// one-shot composition, whose stillness has nothing to read back.
    ///
    /// Public because "did the picture actually change" has exactly one
    /// honest answer — the rows the session now returns — and a gate that
    /// asserted it from a field the code under test writes would be asserting
    /// against itself. [`LiveDashboard::coordinator`] is public for the same
    /// reason one level down.
    pub fn live_coordinator(&mut self) -> Option<&mut Coordinator> {
        self.live.as_mut().map(LiveDashboard::coordinator)
    }

    /// The live dashboard behind this document, read-only — the extent stores
    /// and the spec it was composed from.
    ///
    /// Public for the reason [`Self::live_coordinator`] is: "do the axes and
    /// the rows describe the same range" has exactly one honest answer, and a
    /// gate that asserted it from a field the code under test writes would be
    /// asserting against itself.
    #[must_use]
    pub fn live_dashboard(&self) -> Option<&LiveDashboard> {
        self.live.as_ref()
    }

    /// **The nearest drawn row to a point on one of this document's marks** —
    /// one engine query returning at most one row.
    ///
    /// `None` for a document with no session behind it (a capture, the pixel
    /// tier, a shipped start), which is the same answer a still frame gives
    /// the other gesture entry points here.
    ///
    /// **A failed read is not a chart fault.** The engine calls on this
    /// document raise the banner when they fail, because each of them is a
    /// picture the reader asked for and did not get. A hover that cannot be
    /// answered has no picture behind it: the reader moved a pointer, and the
    /// honest response is to say so by drawing no readout rather than by
    /// putting a banner over the chart. The reason still goes to stderr, on the
    /// same terms as an unsampled-facts query that fails.
    ///
    /// This does not touch [`Self::apply_interaction`]: no [`Interaction`] is
    /// produced, no predicate is pushed, and [`Coordinator::generation`] does
    /// not move — `a_hover_is_not_an_interaction`, and see
    /// [`LiveDashboard::nearest_row`].
    pub fn nearest_row(&mut self, mark: usize, probe: &NearestProbe) -> Option<NearestRead> {
        match self.live.as_mut()?.nearest_row(mark, probe) {
            Ok(read) => Some(read),
            Err(e) => {
                eprintln!("warning: hover read on mark {mark}: {e}");
                None
            }
        }
    }

    /// **The histogram bin under the pointer**, through [`LiveDashboard::bin_at`].
    ///
    /// `None` on a document with no live session, when no bar covers the
    /// pointer, or when the engine refused the read (which is logged to stderr
    /// on the same terms as [`Self::nearest_row`]).
    pub fn bin_at(&mut self, mark: usize, probe: &BinProbe) -> Option<BinRead> {
        match self.live.as_mut()?.bin_at(mark, probe) {
            Ok(read) => read,
            Err(e) => {
                eprintln!("warning: hover bin read on mark {mark}: {e}");
                None
            }
        }
    }

    /// Whether any selection currently holds a committed gesture.
    #[must_use]
    pub fn selection_active(&self) -> bool {
        self.active_selections
            .iter()
            .any(|(_, c)| c.0 != GRID_CONTRIBUTOR)
    }

    /// The clause `contributor` is currently holding in the selection `name`,
    /// if any — [`LiveDashboard::held_clause`], through the live session this
    /// document was opened with. `None` on a document with no live
    /// session — a still frame, where a capture publishes no gesture, so there
    /// is no clause for one to be repeating.
    #[must_use]
    pub fn held_clause(
        &self,
        name: &str,
        contributor: &ComponentPath,
    ) -> Option<brightfield_engine::SqlPredicate> {
        self.live.as_ref()?.held_clause(name, contributor).cloned()
    }

    /// The selection a click at raster-local `p` on plot `plot` makes on a
    /// region drawn there, or `None` off the regions — see
    /// [`crate::regions::region_clause_at`]. `None` on a document with no live
    /// session, which draws no regions.
    #[must_use]
    pub fn region_clause_at(
        &self,
        plot: usize,
        p: kurbo::Point,
    ) -> Option<brightfield_engine::SqlPredicate> {
        let handle = self.composed.plots.get(plot)?;
        let local = (p.x - handle.rect.x, p.y - handle.rect.y);
        self.live.as_ref()?.region_clause_at(handle, local)
    }

    /// The selection a click at page-local `p` on plot `plot` makes on the
    /// shape drawn there, or `None` where no shape is drawn — see
    /// [`LiveDashboard::shape_clause`]. `None` on a document with no live
    /// session.
    pub fn shape_clause_at(
        &mut self,
        plot: usize,
        p: kurbo::Point,
    ) -> Option<brightfield_engine::SqlPredicate> {
        let handle = self.composed.plots.get(plot)?;
        let shapes = handle.shapes.as_ref()?;
        let row = shapes.row_at(&handle.rect, p)?;
        self.live.as_mut()?.shape_clause(shapes, row)
    }

    /// **The SQL the gestures on this chart are currently holding**, as one
    /// line — `$brush = ("temp" >= 8.6 AND "temp" <= 15.2)`, several selections
    /// joined by ` · `. `None` when nothing is held, which is what makes a
    /// cleared selection clear the readout rather than leave `WHERE TRUE`
    /// standing.
    ///
    /// The clause text is [`LiveDashboard::selection_clauses`]'s, verbatim: the
    /// same `Display` of the same [`SqlPredicate`](brightfield_engine::SqlPredicate)
    /// value that goes into the
    /// emitted query. **Not rounded and not prettified** — a brush lands on
    /// `8.600000000000001` because inverting a pixel through a linear scale
    /// lands there, Mosaic's `literalToSQL` renders a number as bare
    /// `${value}` exactly the same way, and a readout that tidied the digits
    /// would be showing a string nothing executed. Shown *is* executed, or the
    /// readout is a second opinion about the filter rather than a view of it.
    ///
    /// The one exception is a region's cells (`readable_clause`): the SQL
    /// lists the cells one by one, hundreds for a large region, so the readout names its
    /// two columns, how many cells it holds and the grid they are on.
    ///
    /// # Why `$name = clause` and not "Filter:"
    ///
    /// Four things make "the filter" ambiguous, and this phrasing is chosen to
    /// be true under all of them — it reports the VALUE a selection holds, and
    /// claims nothing about which rows any particular query dropped.
    ///
    /// 1. **Crossfilter self-exclusion.** Under `select: crossfilter` a plot's
    ///    own query omits its own clause, so "this is your filter" is false for
    ///    exactly the plot the reader is looking at. What every consumer *does*
    ///    agree on is what `$name` holds.
    /// 2. **The executed WHERE is wider than this.** A static `data.filter`, a
    ///    navigation extent pushed into a plot's query and a pushed-down sample
    ///    are all in the SQL and in no selection store. This line is a floor on
    ///    what ran; saying `$name =` rather than `WHERE` is what keeps it from
    ///    reading as the whole clause.
    /// 3. **Highlight does not filter.** Under `highlight, by: $sel` the same
    ///    clause is projected as a per-row boolean and DIMS rows instead of
    ///    removing them, so the word "filter" would be wrong there. "`$sel`
    ///    holds this" is right in both modes, because it is a statement about
    ///    the selection rather than about the rows.
    /// 4. **Nothing held.** No entry at all — not "no filter", which would be a
    ///    claim about the query, and not `TRUE`, which is a clause nobody drew.
    ///
    /// [`LiveDashboard::selection_clauses`]: crate::pipeline::LiveDashboard::selection_clauses
    #[must_use]
    pub fn selection_sql(&self) -> Option<String> {
        let held = self.live.as_ref()?.selection_clauses();
        if held.is_empty() {
            return None;
        }
        Some(
            held.iter()
                .map(|(name, clause)| format!("${name} = {}", readable_clause(clause)))
                .collect::<Vec<_>>()
                .join(" · "),
        )
    }

    /// **The executable SQL condition held by conjunctive chart gestures
    /// alone** (brushes, point clicks, regions on `select: crossfilter` or
    /// `select: intersect` selections), excluding the grid's own `where`
    /// clause.
    ///
    /// Restricting to conjunctive selections matches `publish_grid_condition`,
    /// so charts reading the kept selection remain narrowed under
    /// [`GRID_CONTRIBUTOR`] after the ephemeral brush is retired.
    ///
    /// Unlike [`Self::selection_sql`], this emits raw DuckDB SQL via
    /// [`SqlPredicate`](brightfield_engine::SqlPredicate)'s `Display` rather
    /// than human-prose cell summaries, so it can be placed directly into the
    /// grid's footer `where` and recorded through arc as a `filter-rows` step.
    /// Multiple active selections are conjoined with `AND`.
    #[must_use]
    pub fn brush_filter_sql(&self) -> Option<String> {
        fn unwrap_single(
            mut pred: &brightfield_engine::SqlPredicate,
        ) -> &brightfield_engine::SqlPredicate {
            while let brightfield_engine::SqlPredicate::And(parts) = pred {
                if let [only] = parts.as_slice() {
                    pred = only;
                } else {
                    break;
                }
            }
            pred
        }
        let live = self.live.as_ref()?;
        let allowed = conjunctive_selection_names(live.spec());
        let held: Vec<_> = live
            .gesture_selection_clauses()
            .into_iter()
            .filter(|(name, _)| allowed.iter().any(|a| a == name))
            .collect();
        match held.as_slice() {
            [] => None,
            [(_, clause)] => Some(unwrap_single(clause).to_string()),
            many => {
                let predicates: Vec<_> =
                    many.iter().map(|(_, c)| unwrap_single(c).clone()).collect();
                Some(brightfield_engine::SqlPredicate::And(predicates).to_string())
            }
        }
    }

    /// Retract committed chart gestures on conjunctive (`crossfilter` or
    /// `intersect`) selections alone, leaving [`GRID_CONTRIBUTOR`] and any
    /// non-conjunctive selections (such as `highlight` / `single`) intact.
    pub(crate) fn clear_conjunctive_gestures(&mut self) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let allowed = conjunctive_selection_names(live.spec());
        let (to_clear, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.active_selections)
            .into_iter()
            .partition(|(name, c)| c.0 != GRID_CONTRIBUTOR && allowed.iter().any(|a| a == name));
        self.active_selections = keep;
        for (name, contributor) in to_clear {
            self.apply_interaction(Interaction::ClearSelect { name, contributor });
        }
    }

    /// Push one interaction through the coordinator seam and present the
    /// re-composite: the predicate goes into DuckDB, the affected marks
    /// re-query, and the identical layout/scene path repaints. Returns whether
    /// anything was applied (`false` on a document with no live session).
    ///
    /// A failed re-composite keeps the previous picture rather than blanking a
    /// window over one gesture, and records what went wrong for
    /// [`Self::chart_fault`] — which is where the window gets the banner it
    /// raises. It used to report to stderr and nowhere else, which for a
    /// windowed application is the same as not reporting: a control that
    /// quietly stops filtering, under a handle that says it does, is exactly
    /// the failure nobody sees.
    pub fn apply_interaction(&mut self, interaction: Interaction) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        match &interaction {
            Interaction::Select {
                name, contributor, ..
            } => {
                let entry = (name.clone(), contributor.clone());
                if !self.active_selections.contains(&entry) {
                    self.active_selections.push(entry);
                }
            }
            Interaction::ClearSelect { name, contributor } => {
                self.active_selections
                    .retain(|(n, c)| !(n == name && c == contributor));
            }
            Interaction::SetParam { .. } | Interaction::Navigate { .. } => {}
        }
        // The engine seam marks its work. Synchronous today, so begin/end
        // resolve inside one frame and no cue is drawn — see the activity
        // module for why that is the honest answer; the mark is what lights
        // the indicator up unchanged when this moves off the UI thread.
        self.activity.begin(Activity::EngineQuery);
        let applied = live.apply(interaction);
        self.activity.end(Activity::EngineQuery);
        match applied {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                // A gesture that lands clears the last one that did not: the
                // fault describes the picture on screen, and this is a new one.
                self.interaction_fault = None;
                true
            }
            Err(e) => {
                eprintln!("warning: interaction re-composite failed: {e}");
                self.interaction_fault = Some(ChartFault {
                    title: ENGINE_REFUSED.to_string(),
                    detail: e.to_string(),
                });
                false
            }
        }
    }

    /// What is wrong with the picture on screen, if anything — the words the
    /// window puts in a banner.
    ///
    /// Two sources, folded here because a reader has one question. A whole
    /// re-composite that failed leaves the previous picture standing and is
    /// recorded by [`Self::apply_interaction`]; a composition that ran but had
    /// marks the engine refused carries them on
    /// [`Composed::mark_faults`](crate::pipeline::Composed::mark_faults), and
    /// that is the common case — one bad mark does not fail a composition, it
    /// silently leaves a hole in it.
    ///
    /// This is the runtime half of a defence whose other half is static. A
    /// cross-filter column a subscriber's INLINE source cannot bind is refused
    /// at load by
    /// [`validate_crossfilter_columns`](brightfield_spec::analysis::validate_crossfilter_columns),
    /// because there the schema is in the spec text. Against a `query:` source
    /// there is no schema until DuckDB has one, so the same typo is not
    /// decidable at load by anything — it can only be caught when the binder
    /// rejects it, and the only question left is whether anyone is told.
    #[must_use]
    pub fn chart_fault(&self) -> Option<ChartFault> {
        if let Some(fault) = &self.interaction_fault {
            return Some(fault.clone());
        }
        if self.composed.mark_faults.is_empty() {
            return None;
        }
        Some(ChartFault {
            title: ENGINE_REFUSED.to_string(),
            detail: self
                .composed
                .mark_faults
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        })
    }

    /// Retract every committed gesture — the `clear-selection` verb's chart
    /// arm. A no-op on a document with nothing committed.
    pub fn clear_selection(&mut self) {
        // The grid's clause is the grid's to retract: it follows the
        // condition the grid shows, and a verb aimed at gestures leaves it.
        let (grid, gestures): (Vec<_>, Vec<_>) = std::mem::take(&mut self.active_selections)
            .into_iter()
            .partition(|(_, c)| c.0 == GRID_CONTRIBUTOR);
        self.active_selections = grid;
        for (name, contributor) in gestures {
            self.apply_interaction(Interaction::ClearSelect { name, contributor });
        }
    }

    /// Record that an interval slider's handle was dragged to `value`.
    ///
    /// Nothing is queried here. The value becomes what the handle renders at
    /// and the newest value owed a query; [`Self::pump_interval_drags`] is
    /// what turns at most one of them into an interaction. Splitting the two
    /// is the coalescing — see [`crate::interval_drag`].
    pub fn note_interval_drag(&mut self, control: &IntervalControl, value: f64) {
        self.interval_drags.note(control.key(), value);
    }

    /// Record whether an input widget, a param or interval slider, is being
    /// dragged on this frame. The controls rail writes it each frame it draws
    /// its sliders. While it is `true` no region run starts: each step of the
    /// drag changes the rows the plots draw, and a run per step would be
    /// stopped by the next. The first frame it is `false` again asks once.
    pub fn set_input_dragging(&mut self, dragging: bool) {
        self.input_dragging = dragging;
    }

    /// Dispatch at most one owed value per interval slider, newest only.
    ///
    /// Each dispatch is an `Interaction::Select` carrying the structured
    /// interval clause — the SELECTION path, the one a plot brush takes, so a
    /// drag gets the pre-aggregation cube. It is deliberately not
    /// `set_param`: a param change is a re-emit with a new literal and no cube
    /// behind it, which is what made a slider feel like a series of stalls.
    ///
    /// Returns the number of sliders that dispatched (0 or more), so the frame
    /// loop can tell a settled rail from a moving one.
    pub fn pump_interval_drags(&mut self, controls: &[IntervalControl]) -> usize {
        let mut dispatched = 0;
        for control in controls {
            let Some(value) = self.interval_drags.take_dispatch(control.key()) else {
                continue;
            };
            // Whether the re-query succeeded or failed, the dispatch is over:
            // a handle left permanently outstanding would take the slider out
            // of service for the rest of the session.
            self.apply_interaction(control.interaction(value));
            self.interval_drags.finish(control.key());
            dispatched += 1;
        }
        dispatched
    }

    // -----------------------------------------------------------------------
    // Navigation — the frame moves continuously, the data re-queries once.
    // -----------------------------------------------------------------------

    /// Which plot the keyboard navigation verbs address.
    #[must_use]
    pub fn nav_plot(&self) -> usize {
        self.nav_plot
    }

    /// What the last navigation gesture refused to do, if it refused anything.
    #[must_use]
    pub fn nav_notice(&self) -> Option<&str> {
        self.nav_notice.as_deref()
    }

    /// Whether any plot is currently held at a navigation extent — what the
    /// reset affordance keys its enabled state on.
    ///
    /// Read off the RENDER store, which is where the axes are: a settled
    /// gesture whose re-query drew nothing rolls the query store back and
    /// leaves the axes moved (see [`LiveDashboard::apply`]), and in that state
    /// there is still a frame to reset.
    #[must_use]
    pub fn navigated(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| !live.view_extents().is_empty())
    }

    /// **What the frame does not scope.** The marks on navigated plots whose
    /// query the extent could not be pushed into, named by kind — the sentence
    /// the chart pane rails for as long as such a plot is held at an extent.
    ///
    /// This is the honesty channel for a bail that is otherwise invisible.
    /// `examples/regression.yaml` is the case: a `dot` scatter and a
    /// `regressionY` fit share one plot and one pair of columns, the scatter
    /// narrows to the frame, and the fit — a scalar aggregate with no grouping
    /// key to filter beneath — returns the byte-identical row it returned at
    /// full extent. The reader is then shown an ordinary-least-squares line
    /// computed from points that are not on screen, spanning an x range wider
    /// than the frame. Nothing about the drawing says so, so the pane does.
    ///
    /// Derived, never stored: it is a fact about the extent in force, and it
    /// has to stop being said the moment a reset widens the frame back out.
    /// `None` at full extent, on a still document, and when every mark
    /// rescoped.
    #[must_use]
    pub fn nav_scope_notice(&self) -> Option<String> {
        let live = self.live.as_ref()?;
        if live.view_extents().is_empty() {
            return None;
        }
        let mut kinds: Vec<String> = Vec::new();
        for plot in &self.composed.plots {
            for declined in live.declined_navigation(&plot.path) {
                let name = declined.kind.to_string();
                if !kinds.contains(&name) {
                    kinds.push(name);
                }
            }
        }
        if kinds.is_empty() {
            return None;
        }
        // Plural agreement done rather than dodged: this line is read by
        // someone deciding whether to trust a number on the screen, and
        // "the regressionY, heatmap mark still summarises" reads as a bug.
        let (subject, verb, them) = if kinds.len() == 1 {
            (format!("the {} mark", kinds[0]), "summarises", "it")
        } else {
            (
                format!("the {} marks", kinds.join(", ")),
                "summarise",
                "them",
            )
        };
        Some(format!(
            "{subject} still {verb} data outside the frame — navigation cannot rescope {them}"
        ))
    }

    /// Cycle the axis lock and say so.
    pub fn cycle_axis_lock(&mut self) {
        self.axis_lock = self.axis_lock.cycle();
        self.nav_notice = Some(format!("navigation moves {}", self.axis_lock.label()));
    }

    /// Record one step of a navigation gesture on `plot`: the axes move NOW,
    /// and nothing is queried.
    ///
    /// Returns whether the frame actually moved. A gesture every axis refused
    /// leaves the extent alone and files the reason, so the pane can say why
    /// rather than look broken.
    pub fn note_navigation(&mut self, plot: usize, outcome: &NavOutcome) -> bool {
        self.nav_plot = plot;
        self.nav_notice = outcome.refused.first().map(|(axis, why)| why.message(axis));
        if outcome.extent.x.is_none() && outcome.extent.y.is_none() {
            return false;
        }
        let Some(path) = self.composed.plots.get(plot).map(|p| p.path.clone()) else {
            return false;
        };
        self.nav.moved(plot, outcome.extent.clone());
        let Some(live) = self.live.as_mut() else {
            return true;
        };
        live.set_view_extent(&path, outcome.extent.clone());
        // Re-composite at the new extent WITHOUT re-querying. Every mark's SQL
        // is unchanged — the session's extent moves only on settle — so this
        // is served from the batches already materialised, and a sampled
        // plot's unsampled facts from the measurement keyed to that same
        // unchanged SQL. The axes track the hand while the data waits for the
        // gesture to stop. A failed re-composite (a frame moved onto empty
        // space) keeps the previous picture, the same posture an interaction
        // takes.
        match live.present() {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
            }
            Err(e) => eprintln!("warning: navigation re-composite failed: {e}"),
        }
        true
    }

    /// The gesture on the plot has ended — the extent it stopped at is now owed
    /// exactly one query.
    pub fn settle_navigation(&mut self) {
        self.nav.settle();
    }

    /// Issue the settled gesture's re-query, if one is owed. Returns whether a
    /// query was issued — **at most one per settled gesture, ever**.
    ///
    /// The extent is translated to the engine's own form here, against the
    /// plot's channel columns: an axis whose plot names no column for it is
    /// dropped, because a bound with no column to bind to is not a filter.
    pub fn pump_navigation(&mut self) -> bool {
        let Some((plot, extent)) = self.nav.take_settled() else {
            return false;
        };
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let (path, x_col, y_col) = (
            handle.path.clone(),
            handle.x_column.clone(),
            handle.y_column.clone(),
        );
        let engine_extent = NavigationExtent {
            x: extent
                .x
                .zip(x_col)
                .map(|((lo, hi), col)| AxisExtent::new(col, lo, hi)),
            y: extent
                .y
                .zip(y_col)
                .map(|((lo, hi), col)| AxisExtent::new(col, lo, hi)),
        };
        let applied = self.apply_interaction(Interaction::Navigate {
            plot: ComponentPath(path),
            extent: engine_extent,
        });
        // The extent has settled, so the regions are found again over it.
        self.request_regions();
        if !applied {
            // The settled frame composed nothing — a gesture that landed off
            // the data. The dashboard has rolled its query store back, so the
            // rows on screen are honest; what would still be missing is anyone
            // saying why the picture stopped changing.
            //
            // It is said ONCE, on the banner, and deliberately not also on the
            // rail. The two surfaces are not two audiences, they are two
            // lifetimes: the rail carries what is true of the extent currently
            // in force — `nav_scope_notice`'s declining mark, which stands
            // until a reset — and the banner carries what one gesture just did,
            // which the reader can dismiss because it is over. A dead end is
            // the second kind. Saying it in both places would put a permanent
            // rail entry under a dismissable banner about the same instant, and
            // the reader would have to work out that they are one event.
            //
            // `apply_interaction` has already filed the engine's own account of
            // it — `no marks rendered successfully`, which names the mechanism
            // and leaves the reader to guess the cause. This replaces it,
            // because this is the frame that knows the gesture was a pan.
            self.interaction_fault = Some(ChartFault {
                title: FRAME_OFF_THE_DATA.to_string(),
                detail: "Nothing to draw in this range. The rows on screen are the \
                         ones from before the gesture; the axes are where the gesture \
                         left them. Reset the frame to bring the two back together."
                    .to_string(),
            });
        }
        applied
    }

    /// Start a region run for each plot not yet answered at the extent it is
    /// drawn at, unless a gesture is still moving the frame or an input
    /// widget is being dragged: a run per pointer step would be work thrown
    /// away. The first frame after the gesture ends asks once, for where it
    /// left the plot.
    fn request_regions(&mut self) {
        if self.nav.is_moving() || self.input_dragging {
            return;
        }
        if let Some(live) = self.live.as_mut() {
            live.request_regions(&self.composed.plots);
        }
    }

    /// The frame's turn for the regions: start the runs the page is owed and
    /// take the answers that have landed, redrawing the page when one has.
    /// True when the page changed. `wake`, when given, is asked for a frame
    /// whenever a run finishes.
    pub fn tend_regions(&mut self, wake: Option<&egui::Context>) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if let Some(ctx) = wake.filter(|_| !live.regions().has_wake()) {
            let ctx = ctx.clone();
            live.regions_mut().set_wake(move || ctx.request_repaint());
        }
        // A drag ends with the pointer's button up, whether or not the pane
        // whose slider it was is still drawn to say so.
        if wake.is_some_and(|ctx| !ctx.input(|i| i.pointer.any_down())) {
            self.input_dragging = false;
        }
        self.request_regions();
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if !live.regions_mut().poll() {
            return false;
        }
        // Only the overlay is new, so it is drawn over the page already held
        // rather than the page being composed again on this thread.
        if live.reink(&mut self.composed) {
            self.canvas.invalidate();
            return true;
        }
        match live.present() {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: the regions' re-composite failed: {e}");
                false
            }
        }
    }

    /// Whether a region run is under way.
    #[must_use]
    pub fn regions_pending(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.regions().pending())
    }

    /// The region job for the plot at `plot` at the extent it is drawn at, for
    /// a caller that runs it itself.
    #[must_use]
    pub fn region_job(&self, plot: usize) -> Option<crate::regions::RegionJob> {
        let live = self.live.as_ref()?;
        live.region_job(self.composed.plots.get(plot)?)
    }

    /// Return every plot to full extent — the **explicit reset**, and the only
    /// thing that clears a navigation extent.
    ///
    /// Deliberately not folded into `clear-selection`: a brush and a frame are
    /// different state, and one key that silently undid both would make a zoom
    /// impossible to keep while working a cross-filter.
    pub fn reset_navigation(&mut self) -> bool {
        let paths: Vec<String> = self
            .live
            .as_ref()
            .map(|live| live.view_extents().keys().cloned().collect())
            .unwrap_or_default();
        self.nav.clear();
        self.nav_notice = None;
        if paths.is_empty() {
            return false;
        }
        let mut applied = false;
        for path in paths {
            if let Some(live) = self.live.as_mut() {
                live.set_view_extent(&path, brightfield_render::scale::ViewExtent::default());
            }
            applied |= self.apply_interaction(Interaction::Navigate {
                plot: ComponentPath(path),
                extent: NavigationExtent::default(),
            });
        }
        applied
    }

    /// A keyboard pan of the addressed plot, by a fraction of the frame's
    /// width/height — one discrete gesture, so it settles the moment it happens.
    pub fn pan_view(&mut self, fx: f64, fy: f64) -> bool {
        let plot = self.nav_plot;
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let (dx, dy) = (handle.rect.width * fx, handle.rect.height * fy);
        let outcome = crate::navigation::pan(&handle.scales, self.axis_lock, dx, dy);
        self.discrete_navigation(plot, &outcome)
    }

    /// A keyboard zoom of the addressed plot about its centre — one discrete
    /// gesture. `factor` above 1 zooms in.
    pub fn zoom_view(&mut self, factor: f64) -> bool {
        let plot = self.nav_plot;
        let Some(handle) = self.composed.plots.get(plot) else {
            return false;
        };
        let outcome = crate::navigation::zoom(&handle.scales, self.axis_lock, None, factor);
        self.discrete_navigation(plot, &outcome)
    }

    /// A gesture that begins and ends in the same instant (a keystroke): step,
    /// settle, query — one of each.
    fn discrete_navigation(&mut self, plot: usize, outcome: &NavOutcome) -> bool {
        if !self.note_navigation(plot, outcome) {
            return false;
        }
        self.settle_navigation();
        self.pump_navigation()
    }

    /// Drive one spec-declared scalar parameter — the controls rail's slider,
    /// bound to the seam instead of to a field nothing reads.
    pub fn set_param(&mut self, name: &str, value: f64) -> bool {
        self.apply_interaction(Interaction::SetParam {
            name: name.to_string(),
            value: SpecValue::Float(value),
        })
    }

    /// The dashboard's presenting mark kind: the first mark of the first
    /// plot. `None` over an empty document.
    #[must_use]
    pub fn primary_mark(&self) -> Option<MarkKind> {
        self.composed
            .plots
            .first()
            .and_then(|p| p.marks.first())
            .copied()
    }

    /// How this document's picture was chosen, when a chart kind chose it.
    #[must_use]
    pub const fn authored(&self) -> Option<&Authored> {
        self.authored.as_ref()
    }

    /// Record that a chart kind chose this document's picture.
    ///
    /// Called by the open-a-data-file path after [`ChartDoc::open`] has taken
    /// the composed dashboard, for the reason [`ChartDoc::attach_live`] is
    /// called there: `open` is the different-document entry and clears
    /// everything that belonged to the outgoing spec, this included.
    pub fn set_authored(&mut self, authored: Authored) {
        self.authored = Some(authored);
    }

    /// Declare what each tile of this dashboard is of, in plot order — the
    /// open-a-data-file path's, and nothing else's.
    /// Declare that this document is a generated dashboard laid out as a hero
    /// beside a column of `tiles`, or (with `None`) that it is one picture.
    ///
    /// Set by the open-a-data-file path from
    /// [`Dashboard::hero_index`](crate::dashboard::Dashboard::hero_index),
    /// which is where the layout is decided, and to `Some(0)` by opening a
    /// Protocol's panel, which is drawn beside its grid with no column.
    pub fn set_stacked_tiles(&mut self, tiles: Option<usize>) {
        self.stacked_tiles = tiles;
    }

    /// How many tiles stand in the column beside the hero — see
    /// [`Self::set_stacked_tiles`].
    #[must_use]
    pub const fn stacked_tiles(&self) -> Option<usize> {
        self.stacked_tiles
    }

    /// Hold the composed page at `height` logical points or taller.
    ///
    /// The transposed layout's rows have a height floor, so a grid pane too
    /// short to give them one composes a page taller than the pane and is
    /// scrolled. See [`crate::dashboard::row_stack_extent`].
    pub fn set_min_page_height(&mut self, height: f32) {
        self.min_page_height = height;
    }

    /// The floor [`Self::set_min_page_height`] last set: the page is composed
    /// at the taller of this and the room it is offered.
    #[must_use]
    pub const fn min_page_height(&self) -> f32 {
        self.min_page_height
    }

    /// Hold each column tile at `height` during layout when `Some`, or restore
    /// proportional stretching when `None`.
    pub fn set_column_tile_height(&mut self, height: Option<f32>) {
        self.column_tile_height = height;
    }

    /// Whether this document is a live generated tile grid rather than a
    /// non-tile, saved `drawn_over`, or historical `version_shown` view.
    #[must_use]
    pub(crate) fn supports_plot_placements(&self) -> bool {
        !self.tile_columns.is_empty() && self.drawn_over.is_none() && self.version_shown.is_none()
    }

    /// Set partial/re-homed per-plot placements for scoped list/wide-grid
    /// compositions (`None` restores standard full composition).
    pub(crate) fn set_plot_placements(
        &mut self,
        placements: Option<Vec<crate::pipeline::PlotPlacement>>,
    ) {
        self.plot_placements = if self.supports_plot_placements() {
            placements
        } else {
            None
        };
    }

    /// Window-space rect where plot `index` is drawn, respecting per-plot
    /// re-homing in [`Self::rehomed_plots`] when active.
    #[must_use]
    pub fn plot_window_rect_at(
        &self,
        page: egui::Rect,
        index: usize,
        plot: &crate::pipeline::PlotHandle,
    ) -> egui::Rect {
        if let Some(Some(rect)) = self.rehomed_plots.get(index) {
            return *rect;
        }
        if plot.rect.width <= 0.0 || plot.rect.height <= 0.0 {
            return egui::Rect::NOTHING;
        }
        plot_window_rect(page, self.pane_views, plot)
    }

    /// Page-to-window translation for pointer position `at`, accounting for
    /// per-plot re-homing in [`Self::rehomed_plots`] when active.
    #[must_use]
    pub fn page_offset_at(
        &self,
        page: egui::Rect,
        latched: Option<egui::Vec2>,
        at: Option<egui::Pos2>,
    ) -> Option<egui::Vec2> {
        if let Some(by) = latched {
            return Some(by);
        }
        if !self.rehomed_plots.is_empty() {
            if let Some(views) = self.pane_views {
                let at = at?;
                if views.second.contains(at) {
                    for (i, target) in self.rehomed_plots.iter().enumerate() {
                        let Some(target_rect) = target else {
                            continue;
                        };
                        if target_rect.contains(at) {
                            let plot = self.composed.plots.get(i)?;
                            #[allow(clippy::cast_possible_truncation)]
                            let raster_plot_min =
                                page.min + egui::vec2(plot.rect.x as f32, plot.rect.y as f32);
                            return Some(target_rect.min - raster_plot_min);
                        }
                    }
                    return None;
                }
                return views.first.contains(at).then_some(egui::Vec2::ZERO);
            }
        }
        page_offset(self.pane_views, page, latched, at)
    }

    /// Lay the page's hero out `hero` points wide and its tiles `tile` points
    /// wide, as declared widths a constrained `hconcat` shares its residual by
    /// — the pair [`Self::reflow_to`] writes on the live spec.
    ///
    /// Written on the live spec by the next [`Self::reflow_to`], which is
    /// where the offered box that goes with them is set: the two are one
    /// layout and a frame that wrote the widths without the box would compose
    /// a hero at the wrong share of the page.
    pub fn set_page_widths(&mut self, hero: f32, tile: f32) {
        self.page_widths = (hero, tile);
    }

    /// Switch between stacking the tiles of a generated multi-tile dashboard
    /// vertically (including plot 0) and placing plot 0 beside the column,
    /// returning whether the composition changed.
    pub fn set_column_stack(&mut self, stack: bool) -> bool {
        if self.drawn_over.is_some() || self.tile_columns.is_empty() {
            return false;
        }
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.restacks_to(stack))
        {
            // A restack renames the plots a shelf load's edits were put on: a
            // kept load lands on the stacking it was made for first, and a
            // preview's is dropped.
            self.settle_shelf_keep();
            self.cancel_shelf_load();
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let Some(remap) = live.set_column_stack(stack) else {
            return false;
        };
        for (_, contrib) in &mut self.active_selections {
            if let Some(next) = remap.get(&contrib.0) {
                contrib.0.clone_from(next);
            }
        }
        let _ = live.set_plot_placements(self.plot_placements.clone());
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: column stack reshape re-composite failed: {e}");
                false
            }
        }
    }

    /// Synchronise ephemeral x-scale overrides and x-axis title suppression on
    /// column tiles drawn in the grid's columns view. Passing `None` restores
    /// any prior transient overrides without mutating saved specs or pending edits.
    pub fn sync_grid_scales(&mut self, view: Option<(GridScale, usize, &[ColumnProfile])>) -> bool {
        if self.drawn_over.is_some() || self.version_shown.is_some() {
            self.plot_placements = None;
            return false;
        }
        if view.is_none() && self.tile_columns.len() <= crate::pipeline::WIDE_GRID_TILE_LIMIT {
            self.plot_placements = None;
        } else if view.is_some() && self.tile_columns.is_empty() {
            self.plot_placements = None;
            return false;
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if live.names_charts() {
            return false;
        }
        let mut targets = BTreeMap::new();
        if let Some((chosen, skip, table)) = view {
            let moments_by_col: std::collections::HashMap<
                &str,
                Option<&brightfield_engine::ColumnMoments>,
            > = table
                .iter()
                .map(|p| (p.name.as_str(), p.moments.as_ref()))
                .collect();
            for (i, facts) in self.tile_columns.iter().enumerate().skip(skip) {
                let Some(plot) = self.composed.plots.get(i) else {
                    continue;
                };
                targets.insert(
                    (plot.path.clone(), "xLabel".to_string()),
                    crate::pipeline::GridAttrTarget::Value(Some(
                        brightfield_spec::ast::SpecValue::Null,
                    )),
                );
                if facts.tile.as_deref() != Some(crate::chart_kinds::BINNED_HISTOGRAM.as_str()) {
                    continue;
                }
                let Some(axis) = crate::chart_item::binned_axis(plot, &facts.column) else {
                    continue;
                };
                let Some(key) = plot_scale_key(axis) else {
                    continue;
                };
                let moments = moments_by_col
                    .get(facts.column.as_str())
                    .copied()
                    .flatten()
                    .or(facts.moments.as_ref());
                let resolved = crate::grid_scale::resolve(chosen, moments);
                targets.insert(
                    (plot.path.clone(), key.to_string()),
                    crate::pipeline::GridAttrTarget::Scale(resolved.scale),
                );
            }
        }
        let scales_changed = live.apply_grid_scales(&targets);
        let placements_changed = live.set_plot_placements(self.plot_placements.clone());
        if !scales_changed && !placements_changed {
            return false;
        }
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: grid scale re-composite failed: {e}");
                false
            }
        }
    }

    pub fn set_tile_columns(&mut self, columns: Vec<ColumnFacts>) {
        self.tile_columns = columns;
        self.selected_tile = None;
        self.selected_untiled = None;
    }

    /// What every column of the table is, for the grid pane's header band.
    pub fn set_column_facts(&mut self, columns: &[ColumnFacts]) {
        self.column_facts = std::rc::Rc::new(crate::column_header::ColumnBandFacts::new(columns));
        self.grid_rows_facts = None;
    }

    /// **What the grid's header band describes**: [`Self::column_facts`]
    /// while the grid holds no condition, and those facts measured over the rows
    /// the grid's `where` keeps while one holds, once the window has read
    /// them. Until the first read under a condition answers, the band keeps
    /// the whole table's figures; while a newer condition is read, the last
    /// answer stays, as the grid's row count does.
    #[must_use]
    pub fn grid_band_facts(&self) -> std::rc::Rc<crate::column_header::ColumnBandFacts> {
        match &self.grid_rows_facts {
            Some((_, facts)) if self.grid_condition().is_some() => std::rc::Rc::clone(facts),
            _ => self.column_facts(),
        }
    }

    /// The condition the grid's band was last measured under, while the band
    /// describes filtered rows: `None` while it describes the whole table.
    #[must_use]
    pub fn grid_band_condition(&self) -> Option<&str> {
        self.grid_rows_facts
            .as_ref()
            .filter(|_| self.grid_condition().is_some())
            .map(|(condition, _)| condition.as_str())
    }

    /// Keep `profiles`, the columns of the rows `condition` keeps, as what the
    /// grid's band describes while that condition holds.
    pub(crate) fn set_grid_rows_profile(
        &mut self,
        condition: String,
        profiles: &[brightfield_engine::ColumnProfile],
    ) {
        let facts = std::rc::Rc::new(self.column_facts.narrowed(profiles));
        self.grid_rows_facts = Some((condition, facts));
    }

    /// Let the band describe the whole table again.
    pub(crate) fn clear_grid_rows_facts(&mut self) {
        self.grid_rows_facts = None;
    }

    /// The band's facts about this document's columns.
    ///
    /// Handed back behind an [`std::rc::Rc`] rather than as a reference, and
    /// that is load-bearing at exactly one call site: the grid item reads the
    /// facts and the live coordinator off the one `&mut ChartDoc` a pane's
    /// draw is handed, and the coordinator's accessor needs `&mut`. A cheap
    /// handle satisfies both borrows; a reference satisfies neither, and a
    /// clone would copy a column profile — the distribution's counts included
    /// — once per frame.
    #[must_use]
    pub fn column_facts(&self) -> std::rc::Rc<crate::column_header::ColumnBandFacts> {
        std::rc::Rc::clone(&self.column_facts)
    }

    /// Cache the FineType schema catalogue for the open document's bundle.
    pub fn set_catalogue(
        &mut self,
        catalogue: Option<std::sync::Arc<brightfield_engine::semantic::SchemaCatalogue>>,
    ) {
        self.catalogue = catalogue;
    }

    /// The FineType schema catalogue for the open document's bundle, if loaded.
    #[must_use]
    pub fn catalogue(&self) -> Option<&brightfield_engine::semantic::SchemaCatalogue> {
        self.catalogue.as_deref()
    }

    /// What each tile is of, in plot order.
    #[must_use]
    pub fn tile_columns(&self) -> &[ColumnFacts] {
        &self.tile_columns
    }

    /// Ask the window to open the settings of the axis part `hit` names.
    pub fn request_axis(&mut self, hit: crate::pipeline::AxisHit) {
        self.axis_request = Some(hit);
    }

    /// The axis part a press landed on since the window last asked, once.
    pub fn take_axis_request(&mut self) -> Option<crate::pipeline::AxisHit> {
        self.axis_request.take()
    }

    /// Select the column tile `plot` draws. Out-of-range indices select
    /// nothing rather than panicking: a document with no declared tile columns
    /// is the ordinary case for every dashboard that came from a spec.
    pub fn select_tile(&mut self, plot: usize) {
        self.selected_tile = (plot < self.tile_columns.len()).then_some(plot);
        self.selected_untiled = None;
    }

    /// Select by column name — what an outline row's click resolves to.
    /// A column this document draws no tile for is still selected, by name
    /// ([`Self::selected_column_name`]): the Outline's cursor lands on its row
    /// and `z` puts it on a channel, as a chip on the row does. A name the
    /// table has no column of selects nothing.
    ///
    /// Prefers an entry that is **not** the other half's joint tile: of a
    /// coordinate pair's two columns, the one sharing its name with the
    /// joint map's own [`Tile::column`](crate::dashboard::Tile::column) names
    /// two entries in [`Self::tile_columns`] — the map's and its own
    /// histogram's — and [`crate::one_step::OneStepProtocol::tiles`] — what
    /// [`Self::tile_columns`] is set from — lists the map ahead of either
    /// coordinate's own histogram, so a plain forward search meets the map
    /// first for that column's row. The map's own entry is the one with
    /// [`ColumnFacts::paired`] set — the histogram entry a coordinate column
    /// also has is drawn on its own, so `paired` is `None` on it — so
    /// filtering that out first and falling back to an unfiltered search
    /// keeps the outline picking the map when a name has no separate entry of
    /// its own to fall back to.
    pub fn select_column(&mut self, column: &str) {
        self.selected_tile = self
            .tile_columns
            .iter()
            .position(|c| c.column == column && c.paired.is_none())
            .or_else(|| self.tile_columns.iter().position(|c| c.column == column));
        self.selected_untiled = match self.selected_tile {
            Some(_) => None,
            None => self.column_facts.get(column).map(|c| c.column.clone()),
        };
    }

    /// The name of the column selected, whether the dashboard draws a tile for
    /// it or not — what the Outline's cursor follows. [`Self::selected_column`]
    /// is the tile's facts and is `None` for a column with no tile.
    #[must_use]
    pub fn selected_column_name(&self) -> Option<&str> {
        self.selected_column()
            .map(|c| c.column.as_str())
            .or(self.selected_untiled.as_deref())
    }

    /// The column the inspector is showing, if one is selected.
    #[must_use]
    pub fn selected_column(&self) -> Option<&ColumnFacts> {
        self.selected_tile.and_then(|i| self.tile_columns.get(i))
    }

    /// Reserve the raster's rect in `ui` and paint the composited dashboard
    /// into it, returning the rect — `None` when the surface reserved nothing.
    ///
    /// **The one place the chart's picture reaches the screen**, reached the
    /// two ways the chart pane's `match module_of(doc)` has arms for: through
    /// [`ModuleHost::draw_module`] for a document carrying an [`Authored`]
    /// record, and directly for a document carrying none. One routine rather
    /// than two, so the two documents cannot drift into two pictures — what
    /// differs between them is which of them a registry gets to decide, not
    /// how the pixels arrive.
    ///
    /// With no device behind the document the raster is blank rather than
    /// apologetic — a headless document is a test fixture — but the *layout*
    /// still happens: the geometry the exercise tests hold is produced with
    /// and without a GPU alike.
    pub fn present_raster(&mut self, ui: &mut egui::Ui) -> Option<egui::Rect> {
        let (w, h) = (self.composed.width, self.composed.height);
        let rect = match self.canvas_texture() {
            Some(texture) => {
                let mut frame = EguiChartFrame::new(ui, texture);
                frame.present(PixelSize {
                    width: w,
                    height: h,
                });
                frame.reserved()
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(w as f32, h as f32),
                    egui::Sense::click_and_drag(),
                );
                Some(rect)
            }
        };
        self.raster_rect = rect;
        rect
    }

    /// The presented texture, if a device is behind this document and a frame
    /// has rastered. The chart pane's read — the canvas slot itself stays
    /// private to this module.
    #[must_use]
    pub(crate) fn canvas_texture(&self) -> Option<egui::TextureId> {
        self.canvas.texture()
    }

    /// The device this document rasters on, when there is one: what a
    /// Protocol's panel tiles raster into, each in a slot of its own, while
    /// the canvas shows them rather than this document.
    pub(crate) fn canvas_host(&mut self) -> Option<&mut EguiCanvasHost> {
        self.canvas.host_mut()
    }

    /// Whether there is a dashboard to draw.
    ///
    /// A composed dashboard's size is the union of its placed plots' rects, and
    /// [`crate::pipeline::compose_spec`] fails outright rather than returning a
    /// dashboard with none, so zero area means zero plots.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.composed.width == 0 || self.composed.height == 0
    }

    /// The dashboard's title, or the product's if the spec named none.
    #[must_use]
    pub fn title(&self) -> &str {
        self.composed.title.as_deref().unwrap_or("Brightfield")
    }

    /// Declare which panes the frame laid out, so the host can free the canvas
    /// slot of any pane that has gone. See [`crate::window::MeridianApp`]'s
    /// sweep, which is the only caller and which explains what it hands in.
    pub(crate) fn sweep(&mut self, visible: &BTreeSet<PaneKey>) {
        if let Some(host) = self.canvas.host_mut() {
            host.end_frame(visible);
        }
    }

    /// Draw this document's picture in `mode`, re-composing it if it was drawn
    /// in the other one — and say whether the picture changed.
    ///
    /// A composed scene is a finished list of drawing commands whose brushes
    /// are already resolved, so there is no in-place re-ink: a mode the picture
    /// does not agree with means composing again. That is only possible with a
    /// live session behind the document; a one-shot composition (the capture
    /// tiers, the shipped starts) keeps the mode it was composed at, which is
    /// why the compose entry points take one.
    ///
    /// `false` when the picture already agrees, when there is no session, and
    /// when the engine refused the re-composite — the previous picture stands
    /// in that last case, as it does for a refused gesture and a refused
    /// reflow.
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.composed.mode == mode {
            return false;
        }
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        if !live.set_mode(mode) {
            return false;
        }
        self.activity.begin(Activity::EngineQuery);
        let presented = live.present();
        self.activity.end(Activity::EngineQuery);
        match presented {
            Ok(composed) => {
                self.composed = composed;
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                eprintln!("warning: re-composite for the {mode:?} theme failed: {e}");
                false
            }
        }
    }

    /// Rasterise the Vello dashboard onto a shared-device texture at the current
    /// HiDPI scale and register it for zero-copy egui sampling — only when
    /// [`CanvasKey`] actually changed.
    ///
    /// The composited scene is in logical coordinates, so it is scaled by `ppp`
    /// onto the device-resolution texture (the same scale-the-scene step the
    /// app's dump path uses) — otherwise the logical-sized scene would fill only
    /// the top-left corner of the larger texture.
    ///
    /// The mode reaches the SCENE here, through [`Self::set_mode`], rather than
    /// reaching the base tone under it and stopping. That ordering is the fix:
    /// the key below has carried `dark` since the theme work landed, so a dark
    /// window already re-rastered — over a scene whose colours were still
    /// resolved from light tokens, which is what put a white slab where the
    /// chart is. `the_generated_dashboard_dark_baseline` in
    /// `tests/dashboard_baseline.rs` holds it: remove this line and it counts
    /// 210639 light-surface pixels in a dark window.
    pub(crate) fn present(&mut self, ppp: f32, mode: Mode) {
        self.set_mode(mode);
        let dev = PixelSize {
            width: ((self.composed.width as f32) * ppp).round().max(1.0) as u32,
            height: ((self.composed.height as f32) * ppp).round().max(1.0) as u32,
        };
        let key = CanvasKey {
            dev_width: dev.width,
            dev_height: dev.height,
            dark: mode.is_dark(),
        };
        if self.canvas.presented(&key) {
            return;
        }
        let Some(host) = self.canvas.host_mut() else {
            return;
        };
        // The raster's base tone, under the composited scene. It used to be
        // `INK_LIGHT.page`/`INK_DARK.page` — the page behind a window. The
        // raster sits inside a pane now, so it takes the pane's surface: the
        // same token `chrome::pane_frame` fills the pane with, and the same one
        // the DAG raster resolves. `compose_dashboard` paints its own background
        // across the whole extent, so this shows through the scene's antialiased
        // edges rather than as an area of its own.
        let base = Color::from_token(semantic(mode.is_dark()).surfaces.raised);
        let mut scaled = vello::Scene::new();
        scaled.append(
            &self.composed.scene,
            Some(kurbo::Affine::scale(f64::from(ppp))),
        );
        let id = host.present_keyed(CHART_PANE, &scaled, dev, base);
        self.canvas.record(key, id);
    }
}

// ---------------------------------------------------------------------------
// The document as a chart-module host.
// ---------------------------------------------------------------------------

/// The chart document hosts the shell's chart kinds.
///
/// This is the seam [`brightfield_workbench`] draws between "a chart kind is
/// data" and "something has to rasterise it": a kind builds a spec and stops,
/// and the spec comes back to the document, which owns the composer, the canvas
/// host and the GPU handle that crate has none of.
impl ModuleHost for ChartDoc {
    /// Spec **source** — see [`crate::chart_kinds`] for why a chart kind in
    /// this shell builds a document rather than a structured intermediate.
    type Spec = String;

    fn chart_kinds(&self) -> &ChartKindRegistry<String> {
        chart_kinds::registry()
    }

    /// Present the picture this module's spec asked for.
    ///
    /// **What this checks, and what it does not.** The spec a module hands over
    /// is rebuilt from its kind and its columns every frame, and the block in
    /// [`Authored`] is what the kind built when the document was opened — so an
    /// equal pair means the module still names the picture on screen, over the
    /// same columns. It is not the source the raster was composed from: that is
    /// the whole generated dashboard, and the tile form of a kind is not its
    /// standalone form (`dashboard`'s header says why). Presenting under a
    /// module whose spec has changed would put one chart under another chart's
    /// module, so a disagreement draws nothing rather than something wrong. It
    /// does not compose the incoming spec — a document whose module has moved on
    /// stays blank until something re-opens it, and composing here is the
    /// follow-on that would fix that.
    ///
    /// No shipped kind can reach the disagreement today, and the two reasons
    /// are each checkable rather than remembered: no kind declares a control
    /// (`chart_kinds`'s
    /// `no_kind_declares_a_control_that_the_pane_would_have_to_remember`), and
    /// `ChartModule::set_fields` has no call site in the workspace, so a
    /// module's columns are whatever the document handed it. It is reachable
    /// from a test, which is where it is held.
    fn draw_module(&mut self, spec: &String, ui: &mut egui::Ui) {
        if self.authored.as_ref().map(|a| a.block.as_str()) != Some(spec.as_str()) {
            return;
        }
        self.present_raster(ui);
    }
}

// ---------------------------------------------------------------------------
// The registry: the one declaration of this view's shape.
// ---------------------------------------------------------------------------

/// The composited dashboard — the view's centre pane.
pub const CHART: ItemId = ItemId::new("chart-canvas");
/// The controls rail.
pub const CONTROLS: ItemId = ItemId::new("chart-controls");

/// Add this view's item ids to the process's layout vocabulary.
///
/// Called at boot from [`crate::window::MeridianApp`], before any layout file
/// could be read. Idempotent, so a test binary that builds two windows neither
/// falls over nor grows the vocabulary.
///
/// The ids come from [`chart_registry`] and nowhere else. The protocol view
/// learned that the hard way: a hand-written `static [ItemId; 4]` beside its
/// registry was a second declaration of the view's shape, one a fifth pane could
/// be added to the registry without.
///
/// Published from the gallery-*inclusive* registry, whatever the dev flag
/// says: a layout saved while the gallery flag was on names its pane, and an
/// id that stops being published makes that whole file unloadable. The pane
/// itself stays flag-gated — an unpublished id corrupts the file, an
/// uninstantiated item merely draws the orphan-pane treatment.
pub fn publish_item_ids() {
    chart_registry_with(true).publish_ids();
    // The one inspector is the right rail's pane and no document's item: the
    // window draws it from this document's panes and the protocol's. It is
    // published with this view's ids because the rail holds this view's
    // inspector.
    // The ledger's retired Rows pane is published beside it: no item is made
    // under it, and a layout saved while the ledger had it names it, which an
    // unpublished id would make unloadable.
    ItemId::publish(&[
        brightfield_workbench::arrangement::INSPECTOR,
        crate::data_grid::ROWS,
    ]);
}

/// The chart pane's address — the key its Vello texture slot is filed under.
const CHART_PANE: PaneKey = PaneKey::new(CHART);

/// The controls rail's share of the window. Declared once and read twice: the
/// registry lays the dock out with it, and
/// [`chart_window_size`](crate::window::chart_window_size) sizes the window from
/// it. It replaces three numbers that disagreed — a panel pinned at 180 logical
/// points, a `window_size` that budgeted 214 for it, and a `main.rs` that
/// budgeted 200.
pub(crate) const CONTROLS_SHARE: f32 = 0.2;

/// The rail's icon is a *name*, resolved to paint at draw time. The Meridian
/// icon set has not landed in this workspace's chrome, so the chrome reserves
/// the glyph's box without painting into it. The chart pane's icon is the
/// mark kind's own, named by [`ChartItem`].
const ICON_CONTROLS: Icon = Icon("sliders");

/// The chart document's registry: the chart canvas, its data-grid peer, the
/// controls rail, the spec editor, the Versions panel and the operation panel,
/// where each sits, and the verbs that show and hide them.
///
/// This is the **only** declaration of this document's panes. The window's
/// default arrangement ([`window_tree`](brightfield_workbench::window_tree)),
/// the live item map ([`ItemRegistry::instantiate`]) and the published id
/// vocabulary ([`ItemRegistry::publish_ids`], via [`publish_item_ids`]) are
/// derived from this list, so a pane cannot be added to one and forgotten in
/// another.
#[must_use]
pub fn chart_registry() -> ItemRegistry<ChartDoc> {
    chart_registry_with(crate::gallery::enabled())
}

/// [`chart_registry`] with the gallery decision explicit — the form the
/// contract tests hold both arrangements through, without touching the
/// process environment. `gallery: true` appends the dev gallery tab
/// ([`crate::gallery::gallery_spec`]); `false` is the shipping arrangement.
#[must_use]
pub fn chart_registry_with(gallery: bool) -> ItemRegistry<ChartDoc> {
    let mut specs = vec![
        ItemSpec {
            id: CHART,
            slot: Slot::Centre,
            toggle: None,
            make: || Box::new(ChartItem::new()),
        },
        crate::data_grid::data_grid_spec(),
        ItemSpec {
            id: CONTROLS,
            slot: Slot::Rail {
                side: DockSide::Right,
                share: CONTROLS_SHARE,
            },
            toggle: Some(Verb::new("toggle-inspector-rail")),
            make: || Box::new(ControlsPane),
        },
        crate::editor::editor_spec(),
        crate::versions::versions_spec(),
        crate::operation_panel::operation_spec(),
    ];
    if gallery {
        specs.push(crate::gallery::gallery_spec());
    }
    ItemRegistry::new(specs)
}

// ---------------------------------------------------------------------------
// The controls rail. (The chart pane is [`ChartItem`], in its own module.)
// ---------------------------------------------------------------------------

/// The controls rail: the native egui widgets the render trait does not cover.
///
/// A unit struct for the same reason [`ChartItem`] holds no document handle —
/// the values these widgets drive belong to the document, because the chart
/// pane reads them.
struct ControlsPane;

impl Item<ChartDoc> for ControlsPane {
    fn item_id(&self) -> ItemId {
        CONTROLS
    }

    /// No affordance here on purpose: this rail sits beside the front door,
    /// and two buttons offering different things on a first launch is a
    /// choice nobody asked to make. It says what fills it and points at the
    /// pane that offers the way in.
    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        doc.is_empty().then(|| {
            EmptyState::new(
                ICON_CONTROLS,
                "No dashboard to control",
                "These controls act on a composed dashboard. Open one from the \
                 chart pane.",
            )
        })
    }

    fn describe(&self, _doc: &ChartDoc) -> Subject {
        Subject::new("Controls", ICON_CONTROLS, BindingContext::Workspace)
    }

    fn ui(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // The legend that used to sit above these controls is gone for good:
        // a hardcoded "Series A/B/C" swatch block duplicated the chart's own
        // legend and, being fixed at three series, mislabelled a single-series
        // bar chart. The one legend is [`crate::legend`]'s margin panel,
        // drawn by the chart pane from each chart's real series.
        //
        // The slider is two things depending on what the spec declared. A
        // spec with a slider-backed scalar param gets one slider **per
        // declared param**, labelled with the param's name, spanning the
        // widget's own range, and wired through the coordinator seam — a drag
        // is an `Interaction::SetParam`, a pushed value and a re-query, never
        // a Rust-side filter. A spec with no declared params draws no slider at
        // all.
        // Whether any slider here is under the pointer's drag this frame,
        // which holds the region runs until it lets go.
        let mut dragging = false;
        let params = doc.composed.params.clone();
        if doc.is_live() && !params.is_empty() {
            for control in params {
                ui.label(&control.name);
                let mut value = control.value;
                let mut slider = egui::Slider::new(&mut value, control.min..=control.max);
                if let Some(step) = control.step {
                    slider = slider.step_by(step);
                }
                let response = ui.add(slider);
                dragging |= response.dragged();
                if response.changed() && (value - control.value).abs() > f64::EPSILON {
                    doc.set_param(&control.name, value);
                }
            }
        }
        // The other slider: an interval slider writes a SELECTION, not a
        // param, so it dispatches an `Interaction::Select` carrying the same
        // structured interval clause a plot brush pushes — which is what puts
        // a sustained drag on the pre-aggregated path.
        //
        // Three things separate it from the param slider above. Its handle is
        // read out of the document's own drag state rather than re-seeded from
        // the composition, so under a drag it shows the POINTER's value and
        // not the last completed query's. It records rather than dispatches:
        // the pump below sends at most one value per slider per frame, newest
        // only. And it never touches the spec — no buffer, no file, no dirty
        // flag moves, because a selection is live state and not an edit.
        let intervals = doc.composed.intervals.clone();
        doc.interval_slider_rects.clear();
        if doc.is_live() && !intervals.is_empty() {
            for control in &intervals {
                ui.label(control.label.as_deref().unwrap_or(&control.selection));
                let mut value = doc.interval_drags.shown(control.key(), control.value);
                let mut slider = egui::Slider::new(&mut value, control.min..=control.max);
                if let Some(step) = control.step {
                    slider = slider.step_by(step);
                }
                let response = ui.add(slider);
                dragging |= response.dragged();
                doc.interval_slider_rects
                    .push((control.key().to_string(), response.rect));
                if response.changed() {
                    doc.note_interval_drag(control, value);
                }
            }
            if doc.pump_interval_drags(&intervals) > 0 || doc.interval_drags.any_pending() {
                // A drag that outran its queries has work left; keep frames
                // coming so the next one goes out without waiting on a
                // pointer event that may never arrive.
                ui.ctx().request_repaint();
            }
        }
        doc.set_input_dragging(dragging);
        if crate::devtools::enabled() {
            ui.add_space(spacing::CONTROL_GAP);
            let sem = semantic(cx.mode.is_dark());
            ui.label(
                egui::RichText::new(format!(
                    "{}×{} logical",
                    doc.composed.width, doc.composed.height
                ))
                .monospace()
                .color(chrome::colour(sem.text.muted)),
            );
        }
    }
}

/// A held clause as the selection readout writes it: as its SQL, except that a
/// region's cells read as their columns, their count and their grid, such as
/// `longitude, latitude in 212 of 100×100 cells`, where the SQL lists each
/// cell. An `And` or `Or` around one is written as the SQL writes it.
fn readable_clause(clause: &brightfield_engine::SqlPredicate) -> String {
    use brightfield_engine::SqlPredicate as P;
    let joined = |parts: &[P], op: &str, empty: &str| {
        if parts.is_empty() {
            return empty.to_string();
        }
        let parts: Vec<String> = parts.iter().map(readable_clause).collect();
        format!("({})", parts.join(op))
    };
    match clause {
        P::Cells {
            x,
            y,
            extent,
            cells,
        } => format!(
            "{x}, {y} in {} of {}\u{d7}{} cells",
            cells.len(),
            extent.bins,
            extent.bins
        ),
        P::And(parts) => joined(parts, " AND ", "TRUE"),
        P::Or(parts) => joined(parts, " OR ", "FALSE"),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Unit tests — the document's live seam, which only this module can drive
// through the private fields.
// ---------------------------------------------------------------------------

/// The spec a version's `text` draws.
///
/// A chart or dashboard read from its own file is drawn over `drawn`, and so
/// is each of its versions: each `chart:` entry replaced and each table it
/// reads by name given the rows the file was opened over
/// ([`DrawnOver::bind`](crate::dashboard_file::DrawnOver::bind)).
///
/// Otherwise a dashboard's version may still name saved charts, as a file in
/// the Protocol's `dashboards/` folder may, so for `file` in that folder each
/// `chart:` entry is first replaced by the chart it names in the Protocol's
/// `charts/` folder. Text that names no chart, or that is the version of a
/// file in no such folder, is read as it is.
///
/// # Errors
///
/// The text names charts and cannot be read as a dashboard, or does not parse
/// as a chart spec.
fn version_spec(
    text: &str,
    file: Option<&std::path::Path>,
    drawn: Option<&crate::dashboard_file::DrawnOver>,
) -> Result<brightfield_spec::Spec, String> {
    use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
    let resolved = match drawn {
        Some(drawn) => Some(drawn.bind(text)?.text),
        None => {
            let folder = file.and_then(std::path::Path::parent);
            let in_a_chart_folder = folder
                .and_then(std::path::Path::file_name)
                .is_some_and(|name| name == DASHBOARDS_DIR || name == CHARTS_DIR);
            let charts = folder
                .filter(|_| in_a_chart_folder)
                .and_then(std::path::Path::parent)
                .map(|protocol| protocol.join(CHARTS_DIR));
            match charts {
                Some(charts) if !crate::dashboard_file::chart_names(text).is_empty() => {
                    Some(crate::dashboard_file::resolve(text, &charts)?.text)
                }
                _ => None,
            }
        }
    };
    brightfield_spec::parse_spec(
        resolved.as_deref().unwrap_or(text),
        brightfield_spec::Format::Yaml,
    )
    .map(|parsed| parsed.spec)
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::LiveDashboard;
    use brightfield_engine::SqlPredicate;
    use brightfield_sql::ir::ScalarValue;

    /// A brushable spec with a slider-backed param — both live seams in one
    /// fixture.
    const SPEC: &str = r#"
params:
  brush:
    select: intersect
  threshold: 0
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush, filter: "x > $threshold" }
    x: x
    y: y
"#;

    /// A dashboard's version may name saved charts, as its file may: its text
    /// reads as a chart once each name is replaced by the chart it names in the
    /// Protocol's `charts/` folder.
    #[test]
    fn a_dashboard_version_naming_a_chart_reads_as_the_chart_it_names() {
        let dir = tempfile::tempdir().expect("a folder");
        let charts = dir
            .path()
            .join(brightfield_model::panel_capture::CHARTS_DIR);
        std::fs::create_dir_all(&charts).expect("the charts folder");
        std::fs::write(
            charts.join("a.yaml"),
            "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - mark: dot\n    \
             data: { from: t }\n    x: x\n    y: y\n",
        )
        .expect("the chart writes");
        let file = dir.path().join("dashboards").join("d.yaml");
        let text = "vconcat:\n  - chart: a\n";
        assert!(
            brightfield_spec::parse_spec(text, brightfield_spec::Format::Yaml).is_err(),
            "the parser reads a chart's name on its own"
        );
        let spec = version_spec(text, Some(&file), None).expect("the version reads as a chart");
        assert!(
            spec.data.contains_key("t"),
            "the named chart's data is merged"
        );

        // A file under `dashboards/tables/` is a table's copy, in no folder
        // charts are read from: its text is read as it is.
        let copy = dir.path().join("dashboards").join("tables").join("d.yaml");
        assert!(
            version_spec(text, Some(&copy), None).is_err(),
            "a table copy's version was resolved against a folder it is not in"
        );
    }

    /// A saved chart's version reads its tables by name, as its file does:
    /// it is drawn over the rows its file was opened over.
    #[test]
    fn a_saved_charts_version_is_drawn_over_the_rows_its_file_was() {
        let dir = tempfile::tempdir().expect("a folder");
        let rows = dir.path().join("prices.csv");
        std::fs::write(&rows, "price,beds\n10,1\n").expect("the rows");
        let drawn = crate::dashboard_file::DrawnOver {
            charts_dir: dir
                .path()
                .join(brightfield_model::panel_capture::CHARTS_DIR),
            rows: vec![("prices".to_string(), rows)],
        };
        let file = dir.path().join("charts").join("a.yaml");
        let text = "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";
        let spec = version_spec(text, Some(&file), Some(&drawn)).expect("the version reads");
        assert!(spec.data.contains_key("prices"), "the table has no rows");
    }

    fn live_doc() -> ChartDoc {
        let mut live = LiveDashboard::load_str(SPEC, None).expect("load");
        let composed = live.present().expect("first paint");
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc
    }

    /// The chart-side gesture path end to end: a STRUCTURED interval clause
    /// through `apply_interaction` re-queries and re-presents, the committed
    /// selection is tracked, and `clear_selection` retracts it — the
    /// clear-selection verb's whole arm, without a window anywhere.
    #[test]
    fn a_structured_interval_brush_applies_and_clears_through_the_document() {
        let mut doc = live_doc();
        assert!(doc.is_live());
        assert!(!doc.selection_active(), "nothing committed at boot");

        let applied = doc.apply_interaction(Interaction::Select {
            name: "brush".to_string(),
            contributor: ComponentPath("root/plot[9]".to_string()),
            predicate: SqlPredicate::Interval {
                column: "x".to_string(),
                lo: ScalarValue::Float(2.0),
                hi: ScalarValue::Float(3.0),
                meta: None,
            },
        });
        assert!(applied, "a live document applies");
        assert!(doc.selection_active(), "the commitment is tracked");
        assert!(
            doc.composed.width > 0 && doc.composed.height > 0,
            "the re-composite replaced the picture"
        );

        doc.clear_selection();
        assert!(!doc.selection_active(), "clear-selection retracts");
    }

    /// A one-shot document refuses every interaction — a still frame is a
    /// still frame, and the capture tiers depend on that.
    #[test]
    fn a_one_shot_document_applies_nothing() {
        let mut doc = ChartDoc::empty();
        assert!(!doc.apply_interaction(Interaction::SetParam {
            name: "threshold".to_string(),
            value: SpecValue::Float(2.0),
        }));
        assert!(!doc.set_param("threshold", 2.0));
        assert!(!doc.is_live());
    }

    /// The param seam over a spec with a real slider widget: `set_param`
    /// pushes the value into DuckDB, and the next composition's surfaced
    /// control carries the value the slider was dragged to — not the spec's
    /// boot value, which is what would make the control snap back under the
    /// user's pointer.
    #[test]
    fn set_param_re_queries_and_the_surfaced_control_keeps_the_new_value() {
        const SLIDER_SPEC: &str = r#"
params:
  threshold: 1
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
vconcat:
  - plot:
      - { mark: dot, data: { from: t, filter: "x > $threshold" }, x: x, y: y }
  - input: slider
    label: Threshold
    as: $threshold
    min: 0
    max: 3
    step: 1
"#;
        let mut live = LiveDashboard::load_str(SLIDER_SPEC, None).expect("load");
        let composed = live.present().expect("first paint");
        assert_eq!(
            composed.params,
            vec![crate::pipeline::ParamControl {
                name: "threshold".to_string(),
                value: 1.0,
                min: 0.0,
                max: 3.0,
                step: Some(1.0),
            }],
            "the widget's own range is what the rail binds"
        );
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);

        assert!(doc.set_param("threshold", 2.0));
        let control = doc
            .composed
            .params
            .iter()
            .find(|p| p.name == "threshold")
            .expect("the control survives the re-composite");
        assert!(
            (control.value - 2.0).abs() < f64::EPSILON,
            "the surfaced control snapped back to {}",
            control.value
        );
    }
    /// The plot of `yaml`'s one histogram-shaped mark, with `x` written as `x`.
    fn plot_with_x(x: &str) -> brightfield_spec::ast::Spec {
        let text = format!(
            "data:\n  t:\n    - {{ revenue: 1, units: 2 }}\nplot:\n  - mark: rectY\n    data: {{ from: t }}\n    x: {x}\n    y: {{ count: }}\nwidth: 600\nheight: 300\n"
        );
        brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
            .expect("the spec parses")
            .spec
    }

    fn names_only(x: &str, column: &str) -> bool {
        let spec = plot_with_x(x);
        let plot = edit::plot_at_path(&spec, "root").expect("a plot");
        expression_names_only(plot, "x", column)
    }

    /// A bin over one column's expression follows that column; Debug-only names such as
    /// `steps` or `operand` match nothing, and a second column in the expression
    /// takes the claim away.
    #[test]
    fn an_expression_names_the_tile_column_only_when_it_names_no_other() {
        assert!(names_only(
            "{ bin: { sql: '\"revenue\" / 1e9' } }",
            "revenue"
        ));
        assert!(names_only("{ bin: revenue }", "revenue"));
        assert!(
            !names_only("{ bin: { sql: '\"revenue\" / 1e9' } }", "operand"),
            "a name the expression does not hold, even one the AST's own words spell"
        );
        assert!(!names_only("{ bin: { sql: '\"revenue\" / 1e9' } }", "sql"));
        assert!(
            !names_only("{ bin: { sql: '\"revenue\" / \"units\"' } }", "revenue"),
            "a ratio of two columns is neither's"
        );
        assert!(!names_only("{ count: }", "revenue"));
    }

    fn columns_of(sql: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        sql_columns(sql, &mut out);
        out.into_iter().collect()
    }

    /// The scan reads a quote escaped inside an identifier, as the generator writes one, and
    /// counts no type, keyword or table name as a column.
    #[test]
    fn an_sql_expression_names_its_columns_and_no_keyword_type_or_table() {
        assert_eq!(columns_of(r#""a""b" / 1e9"#), [r#"a"b"#]);
        assert!(names_only(r#"{ bin: { sql: '"a""b" / 1e9' } }"#, r#"a"b"#));
        assert_eq!(columns_of("revenue::FLOAT / 1e9"), ["revenue"]);
        assert_eq!(columns_of("CAST(revenue AS VARCHAR)"), ["revenue"]);
        assert_eq!(columns_of("CAST(revenue AS DECIMAL(18, 2))"), ["revenue"]);
        assert_eq!(
            columns_of("revenue IS NOT NULL AND flag = TRUE"),
            ["flag", "revenue"]
        );
        assert_eq!(columns_of("t.revenue / 1e9"), ["revenue"]);
        assert_eq!(columns_of(r#""t"."revenue" / 1e9"#), ["revenue"]);
        assert_eq!(columns_of("'it''s' || name"), ["name"]);
        assert_eq!(
            columns_of(r#""rev"#),
            ["rev"],
            "an unclosed quote ends the text"
        );
    }

    #[test]
    fn pending_edits_stay_canonical_across_column_stack_and_save_on_the_right_plot() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("metrics.csv");
        let mut body = String::from("age,income\n");
        for i in 1..=60 {
            body.push_str(&format!("{},{}.0\n", 10 + i * 2, i * 10));
        }
        std::fs::write(&csv, body).expect("csv writes");

        let profiles = crate::data_file::columns_of(
            &csv,
            &crate::data_file::OpenOptions {
                extension_directory: Some(dir.path().join("cold-ext")),
                ..crate::data_file::OpenOptions::default()
            },
        )
        .expect("profiles");
        let dash = crate::dashboard::Dashboard::of(&csv, &profiles);
        assert!(dash
            .tiles()
            .first()
            .is_some_and(|t| t.paired_column().is_none()));
        let spec_text = dash.to_spec();
        let chart_path = dir.path().join("chart.yaml");
        std::fs::write(&chart_path, &spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(&spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let tiles = crate::one_step::tiles_in_plot_order(&profiles, &dash);

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());
        doc.set_tile_columns(tiles);

        // (a) Edit tile 1 while unstacked, then switch to Columns stacking.
        assert!(doc.set_plot_scale(1, PlotAxis::X, ScaleType::Log));
        assert_eq!(doc.unsaved_edits().len(), 1);
        assert_eq!(
            doc.unsaved_edits()[0].plot_path(),
            "root/hconcat[2]/vconcat[0]"
        );

        assert!(doc.set_column_stack(true));
        assert!(doc.is_column_stacked());
        assert_eq!(
            doc.unsaved_edits()[0].plot_path(),
            "root/hconcat[2]/vconcat[0]",
            "set_column_stack must keep pending_edits in canonical unstacked paths"
        );
        assert!(
            !doc.unsaved_changes(&chart_path).is_empty(),
            "unsaved_changes must remain populated while stacked"
        );
        let save = doc
            .save_text(&chart_path)
            .expect("save_text while stacked succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        assert_eq!(
            edit::plot_at_path(&saved_spec, "root/hconcat[2]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
        assert!(
            edit::plot_at_path(&saved_spec, "root/hconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale"))
                .is_none()
        );

        // (b) Make an additional edit on tile 0 while in Columns stacked mode.
        assert!(doc.set_plot_scale(0, PlotAxis::X, ScaleType::Log));
        assert_eq!(doc.unsaved_edits().len(), 2);
        assert_eq!(
            doc.unsaved_edits()[1].plot_path(),
            "root/hconcat[0]/vconcat[0]",
            "edits recorded while stacked must canonicalize to the unstacked path"
        );
        assert!(
            !doc.unsaved_changes(&chart_path).is_empty(),
            "unsaved_changes must reflect edits made while stacked"
        );
        let save_both = doc
            .save_text(&chart_path)
            .expect("save_text after stacked edit succeeds")
            .expect("save_text yields text");
        let saved_both =
            brightfield_spec::parse_spec(&save_both.text, brightfield_spec::Format::Yaml)
                .expect("saved YAML parses")
                .spec;
        assert_eq!(
            edit::plot_at_path(&saved_both, "root/hconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
        assert_eq!(
            edit::plot_at_path(&saved_both, "root/hconcat[2]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );

        // `save_text_over_unread` and `keep_unsaved_at` also succeed while stacked.
        let history = brightfield_protocol::HistoryStore::At(dir.path().join("versions"));
        doc.keep_unsaved_at(&chart_path, Some(&history))
            .expect("keep_unsaved_at while stacked succeeds");

        let unread = dir.path().join("unread.yaml");
        std::fs::write(&unread, "plot:\n  - mark: dot\n").expect("unread chart writes");
        doc.set_unread_chart(unread.clone());
        let save_unread = doc
            .save_text(&unread)
            .expect("save_text_over_unread while stacked succeeds")
            .expect("save_text_over_unread yields text");
        let saved_unread =
            brightfield_spec::parse_spec(&save_unread.text, brightfield_spec::Format::Yaml)
                .expect("unread override YAML parses")
                .spec;
        assert_eq!(
            edit::plot_at_path(&saved_unread, "root/hconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
    }

    #[test]
    fn below_colour_legend_in_column_stack_saves_canonically_and_unstacks() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("metrics.csv");
        let mut body = String::from("age,income\n");
        for i in 1..=60 {
            body.push_str(&format!("{},{}.0\n", 10 + i * 2, i * 10));
        }
        std::fs::write(&csv, body).expect("csv writes");

        let profiles = crate::data_file::columns_of(
            &csv,
            &crate::data_file::OpenOptions {
                extension_directory: Some(dir.path().join("cold-ext")),
                ..crate::data_file::OpenOptions::default()
            },
        )
        .expect("profiles");
        let dash = crate::dashboard::Dashboard::of(&csv, &profiles);
        let spec_text = dash.to_spec();
        let chart_path = dir.path().join("chart.yaml");
        std::fs::write(&chart_path, &spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(&spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let tiles = crate::one_step::tiles_in_plot_order(&profiles, &dash);

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());
        doc.set_tile_columns(tiles);

        assert!(doc.set_column_stack(true));
        assert!(doc.is_column_stacked());

        // Put colour on tile 1, then move its colour legend below while stacked.
        assert!(doc.keep_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(doc.set_axis_row(
            1,
            &RowEdit {
                channel: ShelfChannel::Colour,
                row: crate::shelf::LEGEND_ROW,
                value: crate::shelf::SettingValue::Word("below".to_string()),
            },
        ));
        assert!(
            doc.is_column_stacked(),
            "wrapping a tile in a vconcat for a below legend must keep column_stacked true"
        );
        assert!(
            matches!(
                doc.unsaved_edits().last(),
                Some(ChartEdit::PlaceColourLegend {
                    plot,
                    at: edit::LegendPlacement::Below,
                }) if plot.0 == "root/hconcat[2]/vconcat[0]"
            ),
            "PlaceColourLegend must be stored on the canonical unstacked path: {:?}",
            doc.unsaved_edits()
        );
        assert_eq!(doc.composed.plots[1].path, "root/vconcat[1]/vconcat[0]");

        // A follow-up edit targets the nested path inside the stacked wrapper
        // and must also canonicalize to the matching nested unstacked path.
        assert!(doc.set_plot_scale(1, PlotAxis::X, ScaleType::Log));
        assert_eq!(
            doc.unsaved_edits().last().map(ChartEdit::plot_path),
            Some("root/hconcat[2]/vconcat[0]/vconcat[0]")
        );

        assert!(
            !doc.unsaved_changes(&chart_path).is_empty(),
            "unsaved_changes must remain populated with legend and nested edits"
        );
        let save = doc
            .save_text(&chart_path)
            .expect("save_text while stacked with below legend succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        assert_eq!(
            edit::colour_legend_placement(&saved_spec, "root/hconcat[2]/vconcat[0]/vconcat[0]"),
            edit::LegendPlacement::Below
        );
        assert_eq!(
            edit::plot_at_path(&saved_spec, "root/hconcat[2]/vconcat[0]/vconcat[0]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );

        // Switching back to Rows cleanly unstacks the legend-wrapped tile.
        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());
        assert_eq!(
            doc.composed.plots[1].path,
            "root/hconcat[2]/vconcat[0]/vconcat[0]"
        );
        let save_unstacked = doc
            .save_text(&chart_path)
            .expect("save_text after unstacking succeeds")
            .expect("save_text yields text");
        let saved_unstacked =
            brightfield_spec::parse_spec(&save_unstacked.text, brightfield_spec::Format::Yaml)
                .expect("saved YAML after unstacking parses")
                .spec;
        assert_eq!(
            edit::colour_legend_placement(
                &saved_unstacked,
                "root/hconcat[2]/vconcat[0]/vconcat[0]"
            ),
            edit::LegendPlacement::Below
        );
    }

    #[test]
    fn authored_vconcat_chart_keeps_edit_paths_when_not_stacked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chart_path = dir.path().join("vconcat_chart.yaml");
        let spec_text = "\
data:
  t:
    - { a: 1, b: 10 }
    - { a: 2, b: 20 }
    - { a: 4, b: 40 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
    width: 300
    height: 180
  - plot:
      - mark: dot
        data: { from: t }
        x: b
        y: a
    width: 300
    height: 180
";
        std::fs::write(&chart_path, spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());

        assert!(
            doc.live_dashboard().is_some_and(|l| !l.is_column_stacked()),
            "an authored vconcat chart must not report column_stacked"
        );
        assert!(!doc.is_column_stacked());
        assert!(!doc.set_column_stack(false));
        assert!(!doc.set_column_stack(true));

        // Edits on an unstacked chart whose root is its own `vconcat` keep
        // their `root/vconcat[...]` paths unchanged.
        assert!(doc.set_plot_scale(1, PlotAxis::X, ScaleType::Log));
        assert_eq!(doc.unsaved_edits().len(), 1);
        assert_eq!(doc.unsaved_edits()[0].plot_path(), "root/vconcat[1]");

        let save = doc
            .save_text(&chart_path)
            .expect("save_text on authored vconcat succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        assert_eq!(
            edit::plot_at_path(&saved_spec, "root/vconcat[1]")
                .and_then(|p| p.attributes.get("xScale")),
            Some(&SpecValue::String("log".to_string()))
        );
        assert!(edit::plot_at_path(&saved_spec, "root/vconcat[0]")
            .and_then(|p| p.attributes.get("xScale"))
            .is_none());
    }

    #[test]
    fn moving_shelf_preview_after_switching_to_rows_keeps_stack_flag_and_saves_canonically() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("metrics.csv");
        let mut body = String::from("age,income,score\n");
        for i in 1..=60 {
            body.push_str(&format!("{},{}.0,{}\n", 10 + i * 2, i * 10, i * 3));
        }
        std::fs::write(&csv, body).expect("csv writes");

        let profiles = crate::data_file::columns_of(
            &csv,
            &crate::data_file::OpenOptions {
                extension_directory: Some(dir.path().join("cold-ext")),
                ..crate::data_file::OpenOptions::default()
            },
        )
        .expect("profiles");
        let dash = crate::dashboard::Dashboard::of(&csv, &profiles);
        let spec_text = dash.to_spec();
        let chart_path = dir.path().join("chart.yaml");
        std::fs::write(&chart_path, &spec_text).expect("chart writes");

        let mut live = LiveDashboard::load_str(&spec_text, None).expect("live loads");
        let composed = live.present().expect("first paint");
        let tiles = crate::one_step::tiles_in_plot_order(&profiles, &dash);

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_path.clone());
        doc.set_tile_columns(tiles);

        // Start in Columns, preview a shelf column, then switch the grid to Rows.
        assert!(doc.set_column_stack(true));
        assert!(doc.is_column_stacked());
        assert!(doc.preview_shelf_column(1, ShelfChannel::Colour, "age", &profiles));
        assert!(doc.is_column_stacked());

        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());

        // Moving the preview to another column rebuilds `preview.kept` (still
        // stacked), so the rebuilt live dashboard must keep `column_stacked`
        // true rather than copying `false` from the unstacked preview.
        assert!(doc.preview_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(doc.is_column_stacked());

        // Also check `preview_axis_row` against the stacked `preview.kept`
        // after switching to Rows, then move back to the column preview.
        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());
        assert!(doc.preview_axis_row(
            1,
            &RowEdit {
                channel: ShelfChannel::X,
                row: crate::shelf::TITLE_ROW,
                value: crate::shelf::SettingValue::Word("Preview X".to_string()),
            },
        ));
        assert!(doc.is_column_stacked());
        assert!(doc.preview_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(doc.is_column_stacked());

        // Switching back to Rows must unstack cleanly, and keeping the previewed
        // edit must store a canonical `root/hconcat[...]` path that saves.
        assert!(doc.set_column_stack(false));
        assert!(!doc.is_column_stacked());
        assert_eq!(doc.composed.plots[1].path, "root/hconcat[2]/vconcat[0]");

        assert!(doc.keep_shelf_column(1, ShelfChannel::Colour, "income", &profiles));
        assert!(!doc.unsaved_edits().is_empty());
        assert!(
            doc.unsaved_edits()
                .iter()
                .all(|e| e.plot_path() == "root/hconcat[2]/vconcat[0]"),
            "all kept edits must store canonical unstacked paths: {:?}",
            doc.unsaved_edits()
        );
        assert_eq!(doc.last_shelf_edit(), Some("colour: none \u{2192} income"));

        let save = doc
            .save_text(&chart_path)
            .expect("save_text after unstacked keep succeeds")
            .expect("save_text yields text");
        let saved_spec = brightfield_spec::parse_spec(&save.text, brightfield_spec::Format::Yaml)
            .expect("saved YAML parses")
            .spec;
        let saved_plot = edit::plot_at_path(&saved_spec, "root/hconcat[2]/vconcat[0]")
            .expect("canonical plot exists in saved spec");
        assert_eq!(
            ShelfChannels::of_plot(saved_plot).map(|c| c.colour),
            Some(Binding::Column("income".to_string()))
        );
    }

    #[test]
    fn sync_grid_scales_clears_plot_placements_when_drawn_over_version_or_tiles_disallow() {
        let mut doc = ChartDoc::empty();
        doc.plot_placements = Some(vec![crate::pipeline::PlotPlacement::Hero]);
        assert!(!doc.supports_plot_placements());
        assert!(!doc.sync_grid_scales(None));
        assert!(doc.plot_placements.is_none());

        doc.tile_columns = vec![crate::one_step::facts_of_column(
            &brightfield_engine::ColumnProfile {
                name: "x".to_string(),
                type_name: "DOUBLE".to_string(),
                non_null: 10,
                nulls: 0,
                distinct: 5,
                min: None,
                max: None,
                semantic: brightfield_engine::SemanticType::NotAsked,
                temporal: None,
                top: None,
                example: None,
                moments: None,
            },
        )];
        assert!(doc.supports_plot_placements());
        doc.set_plot_placements(Some(vec![crate::pipeline::PlotPlacement::Hero]));
        assert!(doc.plot_placements.is_some());

        doc.drawn_over = Some(crate::dashboard_file::DrawnOver {
            charts_dir: std::path::PathBuf::new(),
            rows: Vec::new(),
        });
        assert!(!doc.supports_plot_placements());
        assert!(!doc.sync_grid_scales(None));
        assert!(doc.plot_placements.is_none());

        doc.set_plot_placements(Some(vec![crate::pipeline::PlotPlacement::Hero]));
        assert!(doc.plot_placements.is_none());
    }
}

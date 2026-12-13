//! Drawn chart-pane geometry, split views, and per-frame control records.

use brightfield_spec::layout::{PlotAxis, ScaleType, StackOffset};
use brightfield_workbench::channel::ShelfChannel;

/// The smallest box [`ChartDoc::reflow_to`](super::ChartDoc::reflow_to) will compose a dashboard into, on
/// either axis, in logical points.
///
/// A plot's margins come off this before any data area is left;
/// `brightfield_render::layout::Margins::default` is what they are when the
/// spec declares none.
pub const MIN_CHART_EXTENT: f32 = 160.0;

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
/// as [`ChartDoc::gesture_ink`](super::ChartDoc::gesture_ink) and [`ChartDoc::interval_slider_rects`](super::ChartDoc::interval_slider_rects): the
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
    /// [`Composed::plots`](crate::pipeline::Composed::plots) and into [`ChartDoc::tile_columns`](super::ChartDoc::tile_columns) alike, which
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
    /// [`Composed::plots`](crate::pipeline::Composed::plots).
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
    /// [`Composed::plots`](crate::pipeline::Composed::plots).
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
    /// [`Composed::plots`](crate::pipeline::Composed::plots).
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

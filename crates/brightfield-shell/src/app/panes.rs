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
/// in one pane of a pane group: the box each view fills and how far the page
/// is moved up inside the second.
///
/// The type is shaped for a page drawn at two origins, a first view at the
/// page's own origin and a second moved up by [`Self::by`], and the canvas
/// builds it only through [`Self::sole`], where both views are the hero
/// pane's box and nothing is moved. What it still answers is the pointer: a
/// point outside the hero pane is over no page ([`Self::moved_at`]), so a
/// press beside the hero lands on nothing rather than at the page's origin.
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
}

impl PaneViews {
    /// **The page drawn in one pane of the group**, the pane beside it drawing
    /// something that is not the page at all.
    ///
    /// The arrangement whose grid pane draws a *table*: the hero is the whole
    /// of what the page shows. Both boxes are `first`, the second view is the
    /// first, and the page is drawn at its own origin.
    ///
    /// **`Some(Self::sole(..))` and not `None`**, and the difference is the
    /// pointer: [`page_offset`] reads `None` as *one view whose box IS the
    /// page's*. Through this, a press in the pane beside the hero answers
    /// `None`, over no page.
    #[must_use]
    pub fn sole(first: egui::Rect) -> Self {
        Self {
            first,
            second: first,
            by: 0.0,
            from_x: first.width(),
        }
    }

    /// **Whether the second view draws the page at page-local `x`** — the
    /// containment rule for a *plot* on a page drawn at two origins, read by
    /// [`plot_window_rect`].
    ///
    /// Membership is **horizontal and page-local**: the first view takes the
    /// page's first [`Self::from_x`] points across and the second the rest.
    /// A **pointer** is the other subject and gets [`Self::moved_at`] instead.
    #[must_use]
    pub fn second_draws(self, x: f32) -> bool {
        x >= self.from_x
    }

    /// **The translation the second view draws the page by**, in logical
    /// points: the scroll, drawn at the page's own origin, and for
    /// [`Self::sole`], where there is no scroll, zero.
    #[must_use]
    pub fn moved(self) -> egui::Vec2 {
        egui::vec2(0.0, -self.by)
    }

    /// **Which view drew `page` under `at`**, as the translation that view
    /// moved it by — `None` where neither of them drew it.
    ///
    /// The rect test the pointer needs and the plot does not. Each pane paints
    /// inside its own box, so the page is under the pointer exactly where one
    /// of these two boxes is. `None` is everywhere else, and it is a different
    /// answer from the first view's zero, which is why this returns an
    /// [`Option`] rather than an offset a caller has to know to disbelieve.
    ///
    /// The two boxes are either disjoint by construction — a pane gap between
    /// them — or the same box, which is [`Self::sole`]. So the order of the
    /// tests here is not a tie-break: where they coincide both arms answer
    /// [`Self::moved`], and `sole`'s move is zero.
    #[must_use]
    pub fn moved_at(self, at: egui::Pos2) -> Option<egui::Vec2> {
        if self.second.contains(at) {
            Some(self.moved())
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
/// **Why the answer can be absence.** A page drawn in a pane group is drawn
/// in the boxes [`PaneViews`] names and nowhere else. Answering the first
/// view's origin for a point outside them would put the pointer on whatever
/// the page has there. See [`PaneViews::moved_at`].
///
/// **Why a gesture latches and a frame does not.** A press, a hover and a wheel
/// zoom are facts about one frame, so the origin the pointer is in *now* is the
/// right one for them. A brush and a pan are relations *between* frames: the
/// drag's start and the pan's previous point were taken in the origin the press
/// chose, and differencing them against a point read in another origin would
/// subtract across two coordinate systems.
#[must_use]
pub fn page_offset(
    views: Option<PaneViews>,
    latched: Option<egui::Vec2>,
    at: Option<egui::Pos2>,
) -> Option<egui::Vec2> {
    if let Some(by) = latched {
        return Some(by);
    }
    let at = at?;
    match views {
        Some(views) => views.moved_at(at),
        // One view, and its box IS the page's: a document drawn in one pane
        // lays the raster out inside that pane, so the containment test that
        // matters is the raster's own and the callers already make it.
        None => Some(egui::Vec2::ZERO),
    }
}

/// **Where a plot on the page lands on the window**, given the box the page's
/// own origin was painted at and the views it was painted in.
///
/// A plot belongs to whichever view draws its part of the page —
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
        Some(view) if view.second_draws(centre) => at.translate(view.moved()),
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

/// **How the Columns tab orders a table's columns.**
///
/// Declared in `brightfield_workbench::persist` and named here, the way
/// [`crate::window::EVEN_CANVAS_SPLIT`] is: the order is recorded per document
/// in that crate's [`Recent`](brightfield_workbench::Recent), and a record
/// cannot be typed by a crate that does not exist from where it is written.
pub use brightfield_workbench::persist::{GridSort, SortField};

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
/// `only_a_histogram_hero_carries_a_scale_switch_inside_its_own_box` is the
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
    /// [`Self::hits`].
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
    /// [`Self::hits`].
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

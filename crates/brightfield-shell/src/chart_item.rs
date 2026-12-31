//! The chart pane: **one** [`Item`] implementation, parameterised by mark
//! kind.
//!
//! # Three shells, one implementation
//!
//! The retired gpui side hosted a chart through three separate `Element`
//! shells — a canvas surface, a legend element, a slider element — each with
//! its own framework glue and its own idea of what "selected" looked like.
//! This module is their egui replacement expressed the other way round: one `ChartItem`
//! whose behaviour is a *function of the mark kind* it presents. The kind is
//! data ([`ChartDoc`] carries it, per plot, off the composition that actually
//! happened), so a dot plot, a bar chart and an area chart are one type with
//! one draw path and one gesture router — `mark_icon` and `gesture_for` are
//! total over [`MarkKind`], and a new mark kind is a new match arm, not a new
//! shell.
//!
//! # Mark kinds and chart kinds are two vocabularies, not one
//!
//! They are named alike and they are different lists, so the distinction is
//! stated here rather than left to be inferred. A [`MarkKind`] is what a plot
//! draws with — `dot`, `rectY`, `cell` — and it comes off the composition. A
//! **chart kind** is an entry in [`crate::chart_kinds::registry`]: an id, an
//! icon, the column slots it takes, and a builder that turns bound columns
//! into a whole spec. The two lists are declared apart — a `MarkKind` is a
//! variant of an enum in `brightfield_spec`, a chart kind's id is a string
//! literal in [`crate::chart_kinds`] — and neither is derived from the other.
//! This pane is parameterised by the first and draws a document the second
//! chose through that kind's `ChartModule`; see `module_of`.
//!
//! # One selection treatment
//!
//! Everything transient the pointer does to the chart is painted from the
//! design system's **overlay** token group (`brush_fill` / `brush_border` /
//! `focus_ring` — the "never in the data scene" inks), and keyboard focus
//! anywhere on the chart surfaces is `meridian-egui`'s one `focus_ring`. The
//! five treatments this retired were the gpui shells': the brush overlay's own
//! constants, the legend element's selected-entry dim, its hover lighten, the
//! slider's focus treatment, and the workbench's second focus ring.
//!
//! # Gestures are queries
//!
//! A brush or a click never filters pixels or batches here. It resolves —
//! through the plot's *displayed* scales — to a **structured** predicate
//! ([`SqlPredicate::Interval`] / [`SqlPredicate::Point`]) and goes through
//! [`ChartDoc::apply_interaction`] into the coordinator seam: the engine
//! pushes it into DuckDB and the affected marks re-execute. The structured
//! clause variants are preferred over flattened strings deliberately — they
//! render byte-identical SQL, and keep the column, bounds and gesture context
//! machine-readable downstream.

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::nearest::{BinProbe, NearestAxis, NearestProbe};
use brightfield_engine::SqlPredicate;
use brightfield_keys::BindingContext;
use brightfield_render::axis::{AxisTargets, PlotAxes};
use brightfield_render::canvas_host::{Color, OverlayPainter, SurfaceCursor};
use brightfield_render::channel::Channel;
use brightfield_render::mark::Projection;
use brightfield_render::scale::Scale;
use brightfield_spec::analysis::{BrushKind, ChannelField};
use brightfield_spec::ast::SpecValue;
use brightfield_spec::layout::{FrameEdge, PlotAxis, ScaleType, StackOffset};
use brightfield_spec::vocab::MarkKind;
use brightfield_sql::ir::ScalarValue;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::item::{ChartModule, ModuleHost};
use brightfield_workbench::subject::RunState;
use brightfield_workbench::{
    chrome, Affordance, EmptyState, Icon, Item, ItemCtx, ItemId, Subject, ToolbarEntry,
    ToolbarLocation, Verb,
};
use meridian_design::chrome::{OverlayTokens, INK_DARK, INK_LIGHT, OVERLAY_DARK, OVERLAY_LIGHT};
use meridian_design::semantic::{semantic, Role};
use meridian_design::{control, radius, spacing, typography, Elevation};

use crate::app::PartRequest;
use crate::app::{
    AxisChromeDrawn, AxisHoverDrawn, AxisRowValues, ChartDoc, HoverReadout, NormaliseSwitchDrawn,
    RegionsSwitchDrawn, ScaleSwitchDrawn, ShelfListState, UnmatchedNoteDrawn, CHART,
};
use crate::canvas::{set_surface_cursor, surface_input, EguiOverlay};
use crate::design::Mode;
use crate::legend;
use crate::navigation::{self, verb::RESET_EXTENT};
use crate::outcomes::Part;
use crate::pick::{as_value, Pick};
use crate::pipeline::{
    AxisBound, AxisHit, AxisPart, GestureBinding, HoverKind, HoverLayer, PlotHandle, ShapeLayer,
};
use crate::starts;
use crate::window::HERO_PLOT;

/// The predicate readout's status-entry id — the handle a headless test asserts
/// the readout by, and the name the rail records in [`chrome::StatusDrawn`]
/// when it draws the line.
///
/// **Not a replacement key.** Nothing dedups status entries by id:
/// [`chrome::status_band`] draws every entry it is handed, in order. A redrawn
/// brush cannot stack a second readout beside the first because [`Subject`] is
/// rebuilt from scratch each time [`Item::subject`] is called — it takes
/// `&self` and `&ChartDoc`, starts from an empty [`Subject`], and adds this
/// entry at most once — so the rail's contents are a function of the document,
/// not an accumulation over frames. What the id buys is that a headless test
/// can pick this line out of the several the same rail carries without matching
/// on its text. Nothing in production reads it: dismissal routes on the
/// entry's [`brightfield_workbench::subject::Verb`], never on this.
pub const PREDICATE_READOUT: &str = "chart-predicate";

/// How many logical pixels of wheel travel double the visible span.
///
/// It is a GESTURE-SHAPE constant, not a timing one: it converts the wheel's
/// own units into a zoom factor, the way a scroll surface converts travel into
/// distance. Ln-2 scaled, so travelling this far in and then back out returns
/// the frame to exactly where it started rather than somewhere near it.
const WHEEL_ZOOM_PIXELS: f64 = 180.0 / std::f64::consts::LN_2;

/// How close the pointer has to be to a mark, in logical pixels, for that mark
/// to be the one it is resting on.
///
/// A **distance**, not a delay: this gate has no clock in it, and the frame a
/// read is issued on is decided by the pointer having stopped rather than by
/// any elapsed time — see [`ChartItem::hover_at`].
///
/// Three times the default dot radius (`brightfield_render`'s own `DOT_RADIUS`,
/// 4.0), which is what makes it a distance a hand can hit: at one radius a
/// reader has to land inside a four-pixel disc, and the readout would blink in
/// and out along a row of dots. At the other end it must stay well under the
/// gap between neighbouring marks or a rest anywhere on the plot names *some*
/// row; the radius test is what makes empty space read as empty —
/// `a_rest_outside_the_hit_radius_reads_no_row`.
const HOVER_RADIUS: f64 = 12.0;

/// How far the readout is offset from the pointer, in logical points.
///
/// The pointer's own hot-spot is at its top-left, so the panel is placed down
/// and right of it: any smaller and the cursor glyph covers the first line it
/// is meant to be reading out.
const HOVER_READOUT_OFFSET: f32 = meridian_design::spacing::SPACE_6;

/// Thickness of the channel-hue bar painted along an axis line's outer edge on
/// hover or while that axis's shelf list is open.
pub const AXIS_BAR_WIDTH: f32 = control::TAB_BAR_WIDTH;

/// This frame's wheel travel in logical pixels, summed from the raw events.
///
/// Line and page units are converted through egui's own configured speeds, so
/// a wheel that reports lines and a trackpad that reports points agree about
/// how far the hand moved.
fn wheel_travel(ctx: &egui::Context) -> f64 {
    let per_line = ctx.options(|o| f64::from(o.input_options.line_scroll_speed));
    // A page is a screenful. egui has no constant for one, so it is expressed
    // in lines rather than invented in pixels — twenty of them, the usual
    // terminal page.
    let per_page = per_line * 20.0;
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                    egui::MouseWheelUnit::Point => f64::from(delta.y),
                    egui::MouseWheelUnit::Line => f64::from(delta.y) * per_line,
                    egui::MouseWheelUnit::Page => f64::from(delta.y) * per_page,
                }),
                _ => None,
            })
            .sum()
    })
}

/// The mode's overlay tokens — the transient-gesture ink group.
fn overlay_tokens(mode: Mode) -> &'static OverlayTokens {
    match mode {
        Mode::Light => &OVERLAY_LIGHT,
        Mode::Dark => &OVERLAY_DARK,
    }
}

/// The icon a mark kind wears, from the Meridian icon set — the visible half
/// of "parameterised by mark kind": one function, total over the vocabulary,
/// instead of one shell per chart shape.
#[must_use]
pub fn mark_icon(kind: Option<MarkKind>) -> Icon {
    let name = match kind {
        Some(
            MarkKind::BarY
            | MarkKind::BarX
            | MarkKind::Rect
            | MarkKind::RectX
            | MarkKind::RectY
            | MarkKind::Cell,
        ) => "chart-bar",
        Some(MarkKind::AreaY | MarkKind::AreaX) => "chart-area",
        Some(MarkKind::Line | MarkKind::LineY | MarkKind::LineX) => "chart-line",
        // Dots, densities, rasters, geo — everything mark-shaped without a
        // closer glyph presents as the dot chart.
        Some(_) | None => "chart-dots",
    };
    Icon(name)
}

/// Which gesture class a brush binding drives on a plot of this mark kind —
/// the behavioural half of the parameterisation. Interval brushes sweep a
/// range on continuous axes; the other three read the elements the marks drew.
/// The *spec's* interactor decides which was asked for; the mark kind decides
/// nothing extra today, and taking it as a parameter anyway is what keeps
/// this the one place a kind-specific gesture rule would land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureClass {
    /// Drag sweeps an interval (x, y, or both).
    Interval,
    /// Click on a drawn element chooses its values, or on a shape its rows.
    Point,
    /// Resting the pointer picks the row nearest it.
    Rest,
    /// Drag picks the drawn elements the rectangle touches.
    Region,
}

/// The gesture class of a brush kind. Total, so a new interactor kind is a
/// compile error here rather than a silent dead gesture.
#[must_use]
pub fn gesture_for(kind: BrushKind) -> GestureClass {
    match kind {
        BrushKind::IntervalX | BrushKind::IntervalY | BrushKind::IntervalXY => {
            GestureClass::Interval
        }
        BrushKind::Point | BrushKind::PointX | BrushKind::PointY | BrushKind::Shape => {
            GestureClass::Point
        }
        BrushKind::Nearest(_) => GestureClass::Rest,
        BrushKind::Region => GestureClass::Region,
    }
}

// ---------------------------------------------------------------------------
// The run-state pill — the shell's render of the one status vocabulary.
// ---------------------------------------------------------------------------

/// The icon each [`RunState`] wears. Icon and label always travel together
/// (the pill draws both), so colour is never the only signal — and two states
/// never share an icon, so the icon alone is not a lie either.
#[must_use]
pub fn run_state_icon(state: RunState) -> meridian_egui::Icon {
    let name = match state {
        RunState::NeverRun => "clock",
        RunState::Fresh => "circle-check",
        RunState::StaleOwnEdit => "refresh",
        RunState::StaleUpstream => "alert-triangle",
        RunState::Failed => "circle-x",
        RunState::Previewed => "eye",
    };
    meridian_egui::Icon::by_name(name).unwrap_or_else(|| {
        unreachable!("run-state icon {name:?} is in the Meridian icon set — pinned by test")
    })
}

/// The design-system role each [`RunState`] resolves to — the reconciliation
/// of the old gpui emitter's ad-hoc feedback roles and the viz status inks
/// into ONE mapping, routed through the state's own [`Tone`]: fresh wears
/// success, both stales wear warning, failure wears danger, and never-run
/// stays neutral — the absence of a run, not a good or bad one.
///
/// [`Tone`]: brightfield_workbench::subject::Tone
#[must_use]
pub fn run_state_role(state: RunState) -> Role {
    use brightfield_workbench::subject::Tone;
    match state.tone() {
        Tone::Good => Role::Success,
        Tone::Warning => Role::Warning,
        Tone::Critical => Role::Danger,
        Tone::Accent => Role::Accent,
        Tone::Neutral => Role::Neutral,
    }
}

/// The run-state pill: `meridian-egui`'s `status_pill` speaking the
/// [`RunState`] vocabulary — the workbench contract's five states, never a
/// second parallel set. Words from [`RunState::label`], colour from
/// [`run_state_role`], icon from [`run_state_icon`]; the gloss rides the
/// hover.
pub fn run_state_pill(ui: &mut egui::Ui, state: RunState) -> egui::Response {
    let icon = run_state_icon(state);
    meridian_egui::widgets::status_pill(ui, &icon, state.label(), run_state_role(state))
        .on_hover_text(state.gloss())
}

// ---------------------------------------------------------------------------
// The item.
// ---------------------------------------------------------------------------

/// An in-progress brush drag, in raster-local logical pixels — view-local
/// state, which is the only state an [`Item`] may hold. The *committed*
/// selection lives where it belongs: in the engine, as a pushed predicate.
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// The plot index the drag started in — a drag never crosses plots.
    plot: usize,
    /// Where the primary button went down.
    start: kurbo::Point,
    /// The pointer now.
    current: kurbo::Point,
    /// **The page origin this gesture was latched to**, as the offset
    /// [`crate::app::page_offset`] answered at the press edge.
    ///
    /// [`Self::start`] is in this origin and so is [`Self::current`], for as
    /// long as the button is down, so a sweep that leaves the hero pane keeps
    /// measuring the hand rather than losing the page under the pointer.
    by: egui::Vec2,
    /// **This is a move, not a draw** — `Some` with the committed rectangle
    /// as it stood at the press edge, raster-local and in the same origin as
    /// [`Self::start`], when the press landed inside it. `None` starts an
    /// ordinary sweep, exactly as before this field existed.
    ///
    /// [`Self::start`] and [`Self::current`] stay the real pointer positions
    /// either way — the click-vs-sweep slop in `resolve_gesture` reads the
    /// hand's own travel, not the rectangle's — and [`Self::corners`] is
    /// where the two modes diverge: this origin displaced by that travel for
    /// a move, the two pointer points themselves for a draw.
    move_from: Option<kurbo::Rect>,
}

impl Drag {
    /// Whether the hand travelled far enough on either axis to be a sweep and
    /// not a click.
    fn swept(&self) -> bool {
        const CLICK_SLOP: f64 = 3.0;
        (self.current.x - self.start.x).abs() > CLICK_SLOP
            || (self.current.y - self.start.y).abs() > CLICK_SLOP
    }

    /// The two opposite corners `drag_rect` resolves the rectangle against,
    /// for the paint and for the commit (`resolve_gesture` reads
    /// `drag_rect`): the moved committed rectangle for a move, the press and
    /// the pointer for a draw. This is the one seam that lets a move reuse
    /// the sweep's rectangle unchanged, so a brush moved against the data
    /// area's edge narrows there, in its ink and its clause alike.
    fn corners(&self) -> (kurbo::Point, kurbo::Point) {
        match self.move_from {
            Some(origin) => {
                let dx = self.current.x - self.start.x;
                let dy = self.current.y - self.start.y;
                (
                    kurbo::Point::new(origin.x0 + dx, origin.y0 + dy),
                    kurbo::Point::new(origin.x1 + dx, origin.y1 + dy),
                )
            }
            None => (self.start, self.current),
        }
    }
}

/// An in-progress pan: the plot it started on, where the press landed, where
/// the pointer was last frame, the page origin the press latched, and whether
/// it is driven by the primary button (declared pan/zoom with no brush) or the
/// secondary button.
///
/// The latch is here for the same reason it is on [`Drag`] — the pan's step is
/// `p - last`, and `last` was read a frame ago.
#[derive(Clone, Copy, Debug)]
struct Pan {
    /// The plot index the pan is moving.
    plot: usize,
    /// Where the button went down, in the latched origin.
    start: kurbo::Point,
    /// Where the pointer was last frame, in the latched origin.
    last: kurbo::Point,
    /// The offset [`crate::app::page_offset`] answered at the press edge.
    by: egui::Vec2,
    /// Whether the primary button owns this pan (declared pan/zoom without a
    /// brush on the same plot).
    primary: bool,
    /// Whether the hand has stepped the frame at least once during this pan.
    moved: bool,
}

/// The chart pane. See the module docs for what this one type replaces.
pub struct ChartItem {
    drag: Option<Drag>,
    /// The press on a legend in progress, until the button comes up.
    legend_press: Option<LegendPress>,
    /// Whether the primary button was down on the last frame the legends
    /// were read on: the edge detector of a press on a legend.
    legend_was_down: bool,
    /// The part of the chart a press landed on, until the button comes up. No
    /// brush starts from a press on an axis, the legend or the title. The click
    /// is asked of the window on the release, if the pointer is still on the
    /// part. A press that a legend takes for its selection
    /// ([`ChartItem::drive_legends`]) is not also a press on a part.
    part_press: Option<PartPress>,
    /// Whether the primary button was down over the raster last frame — the
    /// edge detector the drag state machine runs on.
    was_down: bool,
    /// The secondary-button pan in progress, or `None` while the button is up.
    ///
    /// A pan is the SECONDARY button on purpose: the primary drag is the brush,
    /// and one button cannot mean both "select these rows" and "move the frame"
    /// without a mode nobody can see.
    pan: Option<Pan>,
    /// Whether the secondary button was down last frame — the pan's edge
    /// detector, and its settle: the release is the gesture's end.
    was_secondary_down: bool,
    /// Whether a wheel zoom was still arriving last frame. A frame with no
    /// wheel delta after one that had some IS the gesture's end — the settle
    /// test for a gesture with no button to let go of.
    was_scrolling: bool,
    /// Where the pointer was on the last frame this pane drew, in window-space
    /// logical points — the whole of the pointer-stillness gate's memory.
    ///
    /// A frame on which this equals the pointer's position *now* is a frame
    /// the pointer did not move on, and that is the only kind of frame a
    /// nearest-point read is issued on. There is no duration in it and no
    /// debounce: a hover is not a gesture that settles over time, it is a
    /// question asked once the hand has stopped.
    hover_at: Option<egui::Pos2>,
    /// Where the last nearest-point read was **taken**, including the reads
    /// that found nothing.
    ///
    /// [`ChartDoc::hover_readout`] cannot carry this: a rest over empty space
    /// is a read that produced no readout, and without somewhere to record
    /// that it happened the rest would re-ask on each frame something else
    /// caused. One query per rest is a property of this field, and
    /// `a_rest_outside_the_hit_radius_issues_one_query_and_no_more` is what
    /// holds it.
    hover_read_at: Option<egui::Pos2>,
}

/// The rectangle a region was drawn as, kept for as long as the clause it
/// published is the one its contributor holds.
#[derive(Clone, Debug)]
pub(crate) struct RegionDrawn {
    selection: String,
    contributor: brightfield_spec::analysis::ComponentPath,
    clause: SqlPredicate,
    x: Span,
    y: Span,
}

impl RegionDrawn {
    /// Whether `other` is a later rectangle of the same interaction.
    pub(crate) fn replaced_by(&self, other: &Self) -> bool {
        (&self.selection, &self.contributor) == (&other.selection, &other.contributor)
    }

    /// The rectangle a released region covers, where [`region_clause`] has one.
    fn of(binding: &GestureBinding, pick: &Pick, plot: &PlotHandle, drag: Drag) -> Option<Self> {
        let (area, clause) = region_clause(binding.kind, pick, plot, drag)?;
        Some(Self {
            selection: binding.selection.clone(),
            contributor: binding.contributor.clone(),
            clause,
            x: Span::of(plot, Channel::X, area.x0, area.x1),
            y: Span::of(plot, Channel::Y, area.y0, area.y1),
        })
    }

    /// The rectangle on the page, over `plot`: the part of it inside the data
    /// area, or `None` when it lies outside, as after a zoom elsewhere.
    fn on(&self, plot: &PlotHandle) -> Option<kurbo::Rect> {
        let (x0, x1) = self.x.on(plot, Channel::X)?;
        let (y0, y1) = self.y.on(plot, Channel::Y)?;
        let drawn = kurbo::Rect::new(x0, y0, x1, y1) + kurbo::Vec2::new(plot.rect.x, plot.rect.y);
        let area = plot.data_area();
        let shown = drawn.intersect(kurbo::Rect::new(
            area.x,
            area.y,
            area.x + area.width,
            area.y + area.height,
        ));
        (shown.width() > 0.0 && shown.height() > 0.0).then_some(shown)
    }
}

/// One side of a region's rectangle, kept so it stays over the marks it was
/// drawn around when the plot is resized, zoomed or given new axis limits.
#[derive(Clone, Debug)]
enum Span {
    /// The axis values at the two edges.
    Values(f64, f64),
    /// On an axis with no value at a pixel, the edges as shares of its length,
    /// for as long as it shows the same categories.
    Shares(f64, f64, Vec<String>),
}

impl Span {
    /// The span from `p0` to `p1`, in the plot's own pixels.
    fn of(plot: &PlotHandle, axis: Channel, p0: f64, p1: f64) -> Self {
        let scale = plot.scales.get(axis);
        let value = |p| scale.and_then(|s| s.inverse_f64(p));
        if let (Some(v0), Some(v1)) = (value(p0), value(p1)) {
            return Self::Values(v0, v1);
        }
        let (start, length) = Self::length(plot, axis);
        Self::Shares(
            (p0 - start) / length,
            (p1 - start) / length,
            Self::categories(plot, axis),
        )
    }

    /// Where the span lies on `plot` now, in its own pixels, low edge first.
    fn on(&self, plot: &PlotHandle, axis: Channel) -> Option<(f64, f64)> {
        let (a, b) = match self {
            Self::Values(v0, v1) => {
                let scale = plot.scales.get(axis)?;
                scale.inverse_f64(0.0)?;
                (scale.map_f64(*v0), scale.map_f64(*v1))
            }
            Self::Shares(s0, s1, categories) => {
                if *categories != Self::categories(plot, axis) {
                    return None;
                }
                let (start, length) = Self::length(plot, axis);
                (start + s0 * length, start + s1 * length)
            }
        };
        Some(min_max(a, b))
    }

    /// Where the data area starts along `axis`, and how long it is.
    fn length(plot: &PlotHandle, axis: Channel) -> (f64, f64) {
        let area = plot.data_area();
        match axis {
            Channel::Y => (area.y - plot.rect.y, area.height),
            _ => (area.x - plot.rect.x, area.width),
        }
    }

    fn categories(plot: &PlotHandle, axis: Channel) -> Vec<String> {
        match plot.scales.get(axis) {
            Some(Scale::Band { categories, .. }) => categories.clone(),
            _ => Vec::new(),
        }
    }
}

/// How a standing region is drawn. With no `brush:` it is a dotted line in the
/// page's own ink with no fill. A `brush:` that leaves out the fill or the line
/// has a grey fill at 0.3 and a solid white line for them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RegionStyle {
    fill: Option<egui::Color32>,
    stroke: Option<egui::Color32>,
    width: f32,
    /// The lengths of a dash and of the gap after it, or `None` for a solid line.
    dash: Option<(f32, f32)>,
}

impl RegionStyle {
    fn of(brush: Option<&SpecValue>, mode: Mode) -> Self {
        let ink = chrome::colour(match mode {
            Mode::Light => INK_LIGHT.ink_primary,
            Mode::Dark => INK_DARK.ink_primary,
        });
        let written = |key: &str| match brush {
            Some(SpecValue::Object(style)) => match style.get(key)? {
                SpecValue::String(text) => Some(text.clone()),
                SpecValue::Integer(n) => Some(n.to_string()),
                SpecValue::Float(n) => Some(n.to_string()),
                _ => None,
            },
            _ => None,
        };
        let share = |key: &str, unset: f32| {
            written(key)
                .and_then(|text| text.parse::<f32>().ok())
                .map_or(unset, |share| share.clamp(0.0, 1.0))
        };
        let whole = share("opacity", 1.0);
        let colour = |key: &str, unset: &str, alpha: f32| {
            let name = written(key).unwrap_or_else(|| unset.to_string());
            if name.eq_ignore_ascii_case("none") {
                return None;
            }
            // `currentColor`, and a name this build cannot paint, is the ink.
            let base = brightfield_render::mark::parse_colour_literal(&name).map_or(ink, |c| {
                let [r, g, b, a] = c.to_rgba8().to_u8_array();
                egui::Color32::from_rgba_unmultiplied(r, g, b, a)
            });
            Some(base.gamma_multiply(alpha * whole))
        };
        let numbers = |text: String| -> Vec<f32> {
            text.split([',', ' '])
                .filter_map(|n| n.trim().parse().ok())
                .collect()
        };
        Self {
            fill: match brush {
                Some(_) => colour("fill", "#777777", share("fillOpacity", 0.3)),
                None => None,
            },
            stroke: match brush {
                Some(_) => colour("stroke", "#ffffff", share("strokeOpacity", 1.0)),
                None => Some(ink),
            },
            width: written("strokeWidth")
                .and_then(|w| w.parse().ok())
                .unwrap_or(1.0),
            dash: match written("strokeDasharray").map(numbers).as_deref() {
                Some([dash, gap, ..]) => Some((*dash, *gap)),
                Some([dash]) => Some((*dash, *dash)),
                Some([]) => None,
                None => brush.is_none().then_some((1.0, 1.0)),
            }
            .filter(|(dash, gap)| *dash > 0.0 && *gap > 0.0),
        }
    }

    fn paint(&self, painter: &egui::Painter, r: egui::Rect) {
        if let Some(fill) = self.fill {
            painter.rect_filled(r, 0.0, fill);
        }
        let Some(colour) = self.stroke else { return };
        let stroke = egui::Stroke::new(self.width, colour);
        let corners = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
            r.left_top(),
        ];
        match self.dash {
            Some((dash, gap)) => {
                painter.extend(egui::Shape::dashed_line(&corners, stroke, dash, gap));
            }
            None => {
                painter.add(egui::Shape::line(corners.to_vec(), stroke));
            }
        }
    }
}

impl ChartItem {
    /// A chart pane with no gesture in progress.
    #[must_use]
    pub fn new() -> Self {
        Self {
            drag: None,
            part_press: None,
            was_down: false,
            legend_press: None,
            legend_was_down: false,
            pan: None,
            was_secondary_down: false,
            was_scrolling: false,
            hover_at: None,
            hover_read_at: None,
        }
    }

    /// The rectangle `binding`'s region stands as on `plot`, while the clause it
    /// published is still held.
    fn region_on(
        doc: &ChartDoc,
        binding: &GestureBinding,
        plot: &PlotHandle,
    ) -> Option<kurbo::Rect> {
        let held = doc.held_clause(&binding.selection, &binding.contributor)?;
        doc.regions_drawn()
            .iter()
            .find(|r| {
                r.contributor == binding.contributor
                    && r.selection == binding.selection
                    && r.clause == held
            })
            .and_then(|r| r.on(plot))
    }

    /// The pane's toolbar, declared once and read twice — `describe` puts it
    /// on the subject (the auditable declaration) and `ui` draws the same
    /// list through the chrome's collapsing `Toolbar`.
    ///
    /// Three controls: `clear-selection`, `keep-selection-as-filter`, and
    /// `reset-extent`. On a dashboard with no brushable plot, `clear-selection`
    /// is **`Hidden`** — still declared, so the vocabulary stays greppable and
    /// the verb stays audited, while the row itself disappears. That is the
    /// quiet-when-nothing-to-show mechanism, not a convention.
    ///
    /// `clear-selection`'s visibility is keyed on the *composition* (does any
    /// plot declare a gesture?), not on liveness, so the toolbar row's height
    /// at rest stays a pure function of [`Composed`](crate::pipeline::Composed)
    /// for [`chart_window_size`](crate::window::chart_window_size).
    /// `keep-selection-as-filter` and `reset-extent` stay hidden at rest from
    /// live state and appear beside `clear-selection` only while a brush or
    /// navigation extent is held. Whether a visible control can *act* right
    /// now is `enabled`, which is where "can" belongs.
    fn toolbar_entries(doc: &ChartDoc) -> Vec<ToolbarEntry> {
        let bindable = doc.composed.plots.iter().any(|p| !p.gestures.is_empty());
        let mut entry = ToolbarEntry::button(
            "chart-clear-selection",
            "Clear selection",
            Verb::new("clear-selection"),
        )
        .enabled(doc.selection_active());
        entry.tooltip = Some("Retract every committed brush and re-query".to_string());
        if !bindable {
            entry = entry.at(ToolbarLocation::Hidden);
        }

        // Keep as filter: promotes an active brush/selection into the grid's
        // footer `where` filter so Save records it as a filter-rows step.
        // Hidden while nothing is brushed so the toolbar stays quiet at rest.
        let can_keep = doc.can_keep_selection_as_filter();
        let mut keep = ToolbarEntry::button(
            "chart-keep-selection-as-filter",
            "Keep as a step",
            Verb::new(crate::window::KEEP_SELECTION_AS_FILTER),
        )
        .enabled(can_keep);
        keep.tooltip = Some(
            "Put the brushed condition into the grid's where filter so Save records it".to_string(),
        );
        if !can_keep {
            keep = keep.at(ToolbarLocation::Hidden);
        }

        // The navigation reset. Declared beside the selection clear and kept
        // separate from it on purpose: a brush and a frame are different state,
        // and one control that undid both would make a zoom impossible to keep
        // while working a cross-filter.
        let navigated = doc.navigated();
        let mut reset =
            ToolbarEntry::button("chart-reset-extent", "Reset view", Verb::new(RESET_EXTENT))
                .enabled(navigated);
        reset.tooltip = Some("Return every plot to its full extent".to_string());
        if !navigated {
            // Quiet when there is nothing to undo: a chart nobody has
            // navigated has no view to reset, and a permanently greyed button
            // on every chart is chrome that means nothing.
            reset = reset.at(ToolbarLocation::Hidden);
        }
        vec![entry, keep, reset]
    }

    /// A click or a drag on a legend that names a selection: the press is
    /// latched on the button's way down over a row or a ramp
    /// (`legend_target`), and what it publishes is resolved on the way up
    /// (`resolve_legend_press`). Until then a drag along a ramp is drawn as
    /// the span it covers, and nothing is published.
    ///
    /// Read from the context and not through an `egui::Response`, as the
    /// canvas's gestures are, so it runs with no device behind the document.
    /// `shown` is what the pane shows of the page, and a pointer off it, or on
    /// a layer drawn over the chart, presses nothing.
    ///
    /// Returns whether the caller should ask for another frame.
    fn drive_legends(
        &mut self,
        doc: &mut ChartDoc,
        ui: &egui::Ui,
        shown: egui::Rect,
        mode: Mode,
        textured: bool,
    ) -> bool {
        let ctx = ui.ctx();
        let (at, down, adding) = ctx.input(|i| {
            (
                i.pointer.hover_pos(),
                i.pointer.primary_down(),
                i.modifiers.shift || i.modifiers.command,
            )
        });
        let covered = at.is_some_and(|p| {
            ctx.layer_id_at(p)
                .is_some_and(|layer| layer.order > ui.layer_id().order)
        });
        let over = at
            .filter(|p| shown.contains(*p) && !covered)
            .and_then(|p| legend_target(doc, p).map(|(drawn, target)| (p, drawn, target)));
        if down && !self.legend_was_down {
            self.legend_press = over.map(|(p, drawn, target)| LegendPress {
                legend: drawn.legend.path.clone(),
                plot_path: drawn.plot_path.clone(),
                target,
                start: p,
                current: p,
            });
            // The row or the ramp of a legend that names a selection is the
            // selection's: the same press is not also a click on a part of the
            // chart, which would open what the legend or the plot could become
            // over a click that filters.
            if self.legend_press.is_some() {
                self.part_press = None;
            }
        }
        if let (Some(press), Some(p)) = (self.legend_press.as_mut(), at) {
            press.current = p;
        }
        if over.is_some() && self.drag.is_none() && self.pan.is_none() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let released = !down && self.legend_was_down;
        self.legend_was_down = down;
        let mut repaint = false;
        if released {
            if let Some(press) = self.legend_press.take() {
                if let Some(interaction) = resolve_legend_press(doc, &press, adding) {
                    doc.apply_interaction(interaction);
                    repaint = true;
                }
            }
        }
        // The span a drag along a ramp covers so far, in the ink of a brush.
        if let Some(press) = &self.legend_press {
            let drawn = press.drawn(&doc.legends_drawn);
            let ramp = drawn
                .and_then(legend::DrawnLegend::ramp)
                .filter(|ramp| press.target == LegendTarget::Ramp && press.swept(ramp));
            if let (Some(drawn), Some(ramp), true) = (drawn, ramp, textured) {
                let span = legend::ramp_span(
                    ramp.rect,
                    ramp.horizontal,
                    legend::ramp_fraction(ramp.rect, ramp.horizontal, press.start),
                    legend::ramp_fraction(ramp.rect, ramp.horizontal, press.current),
                );
                // Held to the legend's own room, as the span is once the drag
                // is let go.
                let room = shown.intersect(drawn.rect);
                legend::paint_span(&ui.painter().with_clip_rect(room), span, mode);
            }
            repaint = true;
        }
        repaint
    }

    /// The pointer gesture machine: the brush drag, the pan, the wheel zoom
    /// and the settled navigation's one re-query.
    ///
    /// **Lifted out of the texture branch on purpose.** It used to sit inside
    /// the arm that runs only when a wgpu device is behind the document, so a
    /// GPU-free window laid the raster out and then returned before any gesture
    /// was read — every pointer gesture on the chart was unreachable to a
    /// headless test, including the brush that shipped before this. Nothing in
    /// here needs the frame: the gesture reads input and writes the document,
    /// and only the transient overlay needs somewhere to paint.
    ///
    /// Returns whether the caller should ask for another frame.
    fn drive_gestures(
        &mut self,
        doc: &mut ChartDoc,
        ctx: &egui::Context,
        raster: egui::Rect,
        ui_layer: egui::LayerId,
    ) -> (bool, GestureFrame) {
        let mut repaint = false;
        // **Where the page is for each reader.** `raster` is the page as it
        // was painted. `page_offset` answers no page for a pointer outside the
        // hero pane, and takes a gesture's latched origin when there is one;
        // read its docs for why a frame and a gesture answer differently.
        let at = ctx.input(|i| i.pointer.hover_pos());
        let page_of = |latched: Option<egui::Vec2>| {
            doc.page_offset_at(latched, at)
                .map(|by| page_at(raster, by))
        };
        let frame_by = doc.page_offset_at(None, at);
        let frame_page = page_of(None);
        let drag_page = page_of(self.drag.map(|d| d.by));
        let pan_page = page_of(self.pan.map(|p| p.by));

        // Gestures and the transient overlay, before the legends so
        // the frame borrow ends inside this scope.
        //
        // Read against THIS frame's origin: the press edge, the hover
        // crosshair and the wheel zoom below are all facts about one frame.
        // The two gesture updates read `drag_page` and `pan_page` instead,
        // wherever the hand is: the page is the hero alone, so a sweep or a
        // pan that leaves it, into the grid pane or past the pane's edge, is
        // still measured, and the brush is clamped to its plot's data area.
        let input = surface_input(ctx, frame_page);
        let hovered = input.hovered;
        let pointer = input.pointer_pos;
        // The legend may be drawn past the raster's edge, under it or at its
        // right, so a point on it is read on the page without being cut to it.
        // Past the hero pane there is no page, so a legend the pane cuts off
        // takes no click there: `a_legend_cut_off_by_its_pane_takes_no_click`.
        let legend_pointer = hand_on_page(at, frame_page);
        let drag_pointer = hand_on_page(at, drag_page);
        let pan_pointer = hand_on_page(at, pan_page);
        let down = matches!(
            input.pointer_primary,
            brightfield_render::canvas_host::ButtonState::Down
        );

        // **A press on a tile's overlay control is a press on chrome**, and the
        // canvas under it never hears it: neither the tile selection below nor
        // the brush the press would otherwise start.
        //
        // The controls are drawn by the caller before this runs, into
        // [`ChartDoc::scale_switches`], [`ChartDoc::normalise_switches`], and
        // [`ChartDoc::regions_switches`], so what is tested here are the rects
        // this frame's controls actually occupy. The gate is needed because
        // the gesture machine reads the pointer out of the context rather than
        // through an `egui::Response`, so egui's own paint-order precedence,
        // which does suppress the widget *under* a widget, does not reach it.
        // Without it, throwing one tile's control also moved the window's
        // selected tile to that tile, renamed what the inspector was
        // describing, and started a brush under the control:
        // `a_press_on_the_switch_is_not_a_press_on_the_canvas`,
        // `a_press_on_the_normalise_control_is_not_a_press_on_the_canvas`, and
        // `a_press_on_the_regions_switch_is_not_a_press_on_the_canvas`.
        let on_chrome = at.is_some_and(|at| {
            doc.scale_switches.iter().any(|s| s.rect.contains(at))
                || doc.normalise_switches.iter().any(|s| s.rect.contains(at))
                || doc.regions_switches.iter().any(|s| s.rect.contains(at))
                || doc.page_inputs.contains_pointer(at)
        });

        // **A press on something drawn over the canvas is not the canvas's**,
        // for the reason a press on a tile's control is not: the gesture
        // machine reads the pointer out of the context, so egui's paint order
        // does not keep it from a press that landed on a layer above. The
        // shelf's list is such a layer, a card hung from its cell over the
        // plot, and without this a click that kept a column there also
        // selected the tile under the row and started a brush.
        let covered = at.is_some_and(|p| {
            ctx.layer_id_at(p)
                .is_some_and(|layer| layer.order > ui_layer.order)
        });

        // The drag state machine: press starts a brush in the plot under
        // the pointer, release commits it. Edge-triggered on the button.
        if down && !self.was_down && !on_chrome && !covered {
            if legend_pointer.is_some_and(|p| on_hero_legend(doc, p)) {
                self.part_press = Some(PartPress::Named(Part::Legend));
            } else if let Some((p, by)) = pointer.zip(frame_by) {
                // `frame_by` is `Some` wherever `pointer` is — the pointer is
                // page-local against the box that offset named — and taken
                // together rather than unwrapped so the press cannot latch an
                // origin the page was not read in.
                if let Some(plot) = plot_at(&doc.composed.plots, p) {
                    // Pressing on a tile selects the column it draws, whatever
                    // else the press goes on to do. It is here, on the press
                    // edge and outside the two conditions below, because
                    // selecting is not a gesture: a tile with no brush binding
                    // and a document with no session behind it are both still
                    // tiles of a column, and a reader who clicks one is asking
                    // the same question either way. On a dashboard that
                    // declared no tile columns the index is out of range and
                    // the selection is left empty — see
                    // `ChartDoc::select_tile`.
                    doc.select_tile(plot);
                    // **A press on an axis, the legend or the title is a way
                    // into what that part could become**, and the canvas under
                    // it never hears it: no brush starts from a title. Asked
                    // before the brush is, because it is not also a sweep.
                    let chrome = chrome_part_under(doc, plot, p);
                    let on_chrome_part = chrome.is_some();
                    self.part_press = chrome.or_else(|| {
                        (doc.axis_targets_live && plot == HERO_PLOT).then_some(PartPress::Body(p))
                    });
                    let handle = &doc.composed.plots[plot];
                    let has_pan = !handle.pan_zoom.is_empty();
                    let has_brush = brush_of(handle).is_some();
                    let pressed = handle
                        .gestures
                        .iter()
                        .any(|g| gesture_for(g.kind) != GestureClass::Rest);
                    if !on_chrome_part && doc.is_live() {
                        if has_pan && !has_brush {
                            // A plot that declares pan/zoom and no brush pans
                            // on a plain primary drag. If it also declares a
                            // click toggle, keep a pending drag until the hand
                            // travels past click slop so clicks still toggle.
                            self.pan = Some(Pan {
                                plot,
                                start: p,
                                last: p,
                                by,
                                primary: true,
                                moved: false,
                            });
                            if pressed {
                                self.drag = Some(Drag {
                                    plot,
                                    start: p,
                                    current: p,
                                    by,
                                    move_from: None,
                                });
                            }
                        } else if pressed {
                            // A press inside the plot's own committed rectangle
                            // moves it instead of starting a fresh sweep. Gated on
                            // the plot having a brush, so a point toggle alone,
                            // whose commitment is a set of categories rather than
                            // a rectangle a press can land inside, takes the
                            // ordinary draw path below unchanged.
                            let move_from = brush_of(handle)
                                .and_then(|brush| match gesture_for(brush.kind) {
                                    GestureClass::Region => Self::region_on(doc, brush, handle),
                                    _ => handle.committed_rect.map(surface_rect_corners),
                                })
                                .filter(|r| holds(*r, p));
                            self.drag = Some(Drag {
                                plot,
                                start: p,
                                current: p,
                                by,
                                move_from,
                            });
                        }
                    }
                }
            }
        } else if down {
            if let Some(mut pan) = self.pan.filter(|p| p.primary) {
                if let Some(p) = pan_pointer {
                    // A press that may yet be a click on the marks holds the
                    // pan until the hand has moved past one.
                    let may_click = matches!(self.part_press, Some(PartPress::Body(_)));
                    let past_slop = pan.moved
                        || (self.drag.is_none() && !may_click)
                        || (p.x - pan.start.x).abs() > 3.0
                        || (p.y - pan.start.y).abs() > 3.0;
                    let (dx, dy) = (p.x - pan.last.x, p.y - pan.last.y);
                    if past_slop && (dx.abs() > f64::EPSILON || dy.abs() > f64::EPSILON) {
                        self.drag = None;
                        self.part_press = None;
                        let outcome = doc.composed.plots.get(pan.plot).and_then(|handle| {
                            let lock = handle.declared_pan_lock()?;
                            let moves_allowed = (lock.moves_x() && dx.abs() > f64::EPSILON)
                                || (lock.moves_y() && dy.abs() > f64::EPSILON);
                            moves_allowed.then(|| navigation::pan(&handle.scales, lock, dx, dy))
                        });
                        if let Some(outcome) = outcome {
                            if doc.note_navigation(pan.plot, &outcome) {
                                pan.moved = true;
                            }
                        }
                        pan.last = p;
                    } else if let Some(drag) = self.drag.as_mut() {
                        drag.current = p;
                    }
                    self.pan = Some(pan);
                }
            } else if let (Some(drag), Some(p)) = (self.drag.as_mut(), drag_pointer) {
                // The origin the press latched, not this frame's: a sweep that
                // crosses into the other view is still the sweep the hand made.
                drag.current = p;
            }
        }
        let released = !down && self.was_down;
        self.was_down = down;
        if released && self.pan.is_some_and(|p| p.primary) {
            if let Some(pan) = self.pan.take() {
                if pan.moved {
                    doc.settle_navigation();
                }
            }
        }
        // **The click on a part of the chart is the release**, as a button's
        // is, and it is asked of the window then rather than on the press: a
        // press on the marks may be the start of a sweep, which is not a
        // click. The pointer must still be on the part the press began on.
        if released {
            if let Some(pressed) = self.part_press.take() {
                let over = match pressed {
                    PartPress::Named(Part::Legend) => legend_pointer,
                    _ => pointer,
                };
                if let Some(request) = over.and_then(|p| part_clicked(doc, pressed, p)) {
                    doc.request_part(request);
                    repaint = true;
                }
            }
        }

        // ---------------------------------------------------------------
        // Navigation: the frame moves on every sample, the data re-queries
        // once the gesture has ended. See `crate::navigation`.
        // ---------------------------------------------------------------
        let secondary_down = matches!(
            input.pointer_secondary,
            brightfield_render::canvas_host::ButtonState::Down
        );
        // Whether the wheel is turning on THIS frame, hoisted out of the live
        // branch below because the hover gate reads it and a still document
        // has no wheel to turn.
        let mut scrolled = false;
        if doc.is_live() {
            // A secondary-button drag pans the plot it started on (used for
            // plots with no declared pan/zoom, and for plots that declare both
            // a brush and a pan). A primary-button pan already in progress is
            // left undisturbed.
            if !self.pan.is_some_and(|p| p.primary) {
                if secondary_down && !self.was_secondary_down && covered {
                    self.pan = None;
                } else if secondary_down && !self.was_secondary_down {
                    self.pan = pointer.zip(frame_by).and_then(|(p, by)| {
                        plot_at(&doc.composed.plots, p).map(|plot| Pan {
                            plot,
                            start: p,
                            last: p,
                            by,
                            primary: false,
                            moved: false,
                        })
                    });
                } else if secondary_down {
                    // Both points in the origin the press latched, so a pan that
                    // leaves the hero pane keeps stepping by the hand's travel
                    // rather than stopping where the page is not drawn.
                    if let (Some(mut pan), Some(p)) = (self.pan.filter(|p| !p.primary), pan_pointer)
                    {
                        let fallback = doc.axis_lock;
                        let (dx, dy) = (p.x - pan.last.x, p.y - pan.last.y);
                        let outcome = doc.composed.plots.get(pan.plot).and_then(|handle| {
                            let lock = if !handle.pan_zoom.is_empty() {
                                handle.declared_pan_lock()?
                            } else {
                                fallback
                            };
                            let moves_allowed = (lock.moves_x() && dx.abs() > f64::EPSILON)
                                || (lock.moves_y() && dy.abs() > f64::EPSILON);
                            moves_allowed.then(|| navigation::pan(&handle.scales, lock, dx, dy))
                        });
                        if let Some(outcome) = outcome {
                            if doc.note_navigation(pan.plot, &outcome) {
                                pan.moved = true;
                            }
                        }
                        self.pan = Some(Pan { last: p, ..pan });
                    }
                }
                if !secondary_down && self.was_secondary_down {
                    // Release IS the settle.
                    if let Some(pan) = self.pan.take() {
                        if pan.moved {
                            doc.settle_navigation();
                        }
                    }
                }
            }

            // The wheel zooms about the pointer. Read from THIS frame's wheel
            // EVENTS rather than from the smoothed delta, and both halves of
            // that matter.
            //
            // The magnitude has to be the travel the hand actually produced:
            // the exponent below turns pixels into a multiplicative factor, so
            // zooming in and back out by the same travel returns to exactly the
            // frame you started from — a property a smoothed, lagging delta
            // does not have.
            //
            // And the SETTLE has to be a fact about the input. The smoothed
            // delta decays across frames after the wheel stops (measured: 47 →
            // 32 with no further travel), so "the delta is zero" is not the end
            // of a gesture, it is some frames after it. A frame carrying no
            // wheel event is.
            //
            // A wheel turned over a layer drawn over the chart is that layer's:
            // the shelf's card scrolls its rows there, and the plot under it
            // does not zoom. A zoom under way when the pointer reaches such a
            // layer settles on that frame, as on one with no wheel event.
            let scroll = wheel_travel(ctx);
            let scrolling = !covered && scroll.abs() > f64::EPSILON;
            let mut zoomed = false;
            if scrolling {
                if let Some(p) = pointer {
                    if let Some(plot) = plot_at(&doc.composed.plots, p) {
                        let fallback = doc.axis_lock;
                        let outcome = doc.composed.plots.get(plot).and_then(|handle| {
                            let lock = if !handle.pan_zoom.is_empty() {
                                handle.declared_zoom_lock()?
                            } else {
                                fallback
                            };
                            let local = (p.x - handle.rect.x, p.y - handle.rect.y);
                            Some(navigation::zoom(
                                &handle.scales,
                                lock,
                                Some(local),
                                (scroll / WHEEL_ZOOM_PIXELS).exp(),
                            ))
                        });
                        if let Some(outcome) = outcome {
                            if doc.note_navigation(plot, &outcome) {
                                zoomed = true;
                            }
                        }
                    }
                }
            }
            if !zoomed && self.was_scrolling {
                // A frame with no wheel travel after one that had some is
                // the end of the gesture — no clock in it.
                doc.settle_navigation();
            }
            self.was_scrolling = zoomed;
            scrolled = zoomed;
        }
        self.was_secondary_down = secondary_down;
        // Release: resolve the gesture to a structured predicate and push
        // it through the seam. A click (no sweep) on an interval binding
        // clears that plot's contribution instead — the crossfilter
        // convention — and on a point binding a click that would republish
        // the clause already standing retracts it instead, which is the same
        // convention arriving at the other gesture class.
        //
        // **This take now happens BEFORE the overlay is painted**, where it used
        // to happen after — the one shipped-rendering consequence of lifting
        // the gesture machine out of the texture branch, and a deliberate
        // choice rather than an accident of the move. The brush rectangle is
        // the transient picture of an UNCOMMITTED sweep; the frame the button
        // comes up on is the frame the sweep stops being a sweep and becomes a
        // selection. Painting it once more would draw a control that has
        // already been resolved, over a raster that is about to be replaced by
        // the result of resolving it. It costs one frame of ink (~16 ms) and no
        // golden covers it, which is why it has to be said here instead.
        if doc.pump_navigation() {
            repaint = true;
        }
        // The regions are found off this thread; a frame starts the runs the
        // page is owed and draws the answers that have landed.
        if doc.tend_regions(Some(ctx)) {
            repaint = true;
        }
        // So are pictures, which the page is drawn again with as they land.
        if doc.tend_pictures(Some(ctx)) {
            repaint = true;
        }

        if released {
            if let Some(drag) = self.drag.take() {
                // Every gesture the plot declares hears the release, in file
                // order: a sweep is the brush's, a click is each point
                // gesture's and clears the brush. All are resolved against the
                // picture the hand was over before any is applied, since
                // applying one composes a new picture.
                let gestures = doc.composed.plots[drag.plot].gestures.clone();
                let adding = ctx.input(|i| i.modifiers.shift || i.modifiers.command);
                let mut resolved = Vec::new();
                let mut drawn = Vec::new();
                for binding in &gestures {
                    if let Some(pick) = &binding.pick {
                        let plot = &doc.composed.plots[drag.plot];
                        let (selection, by) = (&binding.selection, &binding.contributor);
                        resolved.extend(match gesture_for(binding.kind) {
                            GestureClass::Point => {
                                let standing = doc.standing_clause(selection, by);
                                resolve_click(binding, pick, plot, drag, standing.as_ref(), adding)
                            }
                            GestureClass::Region => {
                                let held = doc.held_clause(selection, by);
                                if drag.swept() {
                                    drawn.extend(RegionDrawn::of(binding, pick, plot, drag));
                                }
                                resolve_region(binding, pick, plot, drag, held.as_ref())
                            }
                            GestureClass::Interval | GestureClass::Rest => None,
                        });
                        continue;
                    }
                    // The rows a click means that no scale says: the shape under
                    // it on a map, or the region under it on a plot whose brush
                    // takes both axes. A region's clause names both of its
                    // columns, and only a two-axis selection is listened for
                    // that way.
                    let picked = match binding.kind {
                        BrushKind::Shape => doc.shape_clause_at(drag.plot, drag.current),
                        BrushKind::IntervalXY => doc.region_clause_at(drag.plot, drag.start),
                        _ => None,
                    };
                    // What this contributor is holding right now, read out of
                    // the live session rather than remembered here — see
                    // `ChartDoc::held_clause`.
                    let held = doc.held_clause(&binding.selection, &binding.contributor);
                    let plot = &doc.composed.plots[drag.plot];
                    let interaction = resolve_gesture(binding, plot, drag, held.as_ref(), picked);
                    // A click clears a brush only where there is one to clear.
                    let idle = held.is_none()
                        && matches!(interaction, Some(Interaction::ClearSelect { .. }));
                    resolved.extend(interaction.filter(|_| !idle));
                }
                for region in drawn {
                    doc.keep_region(region);
                }
                for interaction in clears_first(resolved) {
                    doc.apply_interaction(interaction);
                    repaint = true;
                }
            }
        }
        // ---------------------------------------------------------------
        // **The pointer-stillness gate** — the ONE site a nearest-point read
        // is issued from.
        //
        // The condition is a comparison between two frames' pointer
        // positions and nothing else. There is no duration constant here and
        // no debounce, deliberately: a hover is not a gesture that settles
        // over time the way a pan does, it is a question the hand asks by
        // stopping, and "the pointer is where it was last frame" is that fact
        // stated directly. A clock would additionally have to be pumped —
        // egui draws on input, so the frame a timer expires on is a frame
        // somebody has to ask for anyway.
        //
        // What IS asked for is one frame after each move. Without it the
        // condition could never hold at all: the last frame of a sweep is
        // drawn because the pointer moved, and if nothing requests another
        // one the pointer's having stopped is never observed. That is one
        // extra frame per rest, and the still frame itself requests nothing,
        // so a pointer left on the chart costs no frames at all.
        //
        // A gesture in progress reads nothing. A sweep with the button down
        // pauses mid-drag all the time — the hand hesitating over where to
        // release — and a readout appearing then would answer a question
        // nobody asked, over ink that is about to become a selection.
        let gesturing =
            down || secondary_down || self.drag.is_some() || self.pan.is_some() || scrolled;
        let occluded = covered;
        let axis_candidate = if doc.axis_targets_live && !gesturing && !on_chrome && !occluded {
            pointer.and_then(|p| doc.composed.plots.get(HERO_PLOT)?.axis_part_at(p))
        } else {
            None
        };
        let on_outer_axis = axis_candidate.is_some_and(|hit| !hit.in_data_area);

        let moved = at != self.hover_at;
        self.hover_at = at;
        // A row picked by a resting pointer is let go the moment the pointer is
        // off its plot. A layer over the chart is not off it.
        if !gesturing && !occluded {
            for interaction in rest_left(doc, pointer) {
                doc.apply_interaction(interaction);
                repaint = true;
            }
        }
        if moved || gesturing || on_outer_axis || occluded {
            // What is on screen names a pixel the pointer has left (or an outer
            // axis part, where the axis tooltip owns the pointer instead of a
            // nearest-mark readout), or the pointer rests on a layer drawn
            // over the chart, such as the shelf's card, and a readout there
            // would name a mark the reader cannot see.
            doc.hover_readout = None;
            self.hover_read_at = None;
            if at.is_some() && !gesturing && !on_outer_axis && !occluded {
                repaint = true;
            }
        } else if at.is_some() && at != self.hover_read_at {
            self.hover_read_at = at;
            for interaction in clears_first(pointer.map_or_else(Vec::new, |p| rest_on(doc, p))) {
                doc.apply_interaction(interaction);
                repaint = true;
            }
            doc.hover_readout = pointer.zip(at).and_then(|(p, at)| hover_read(doc, p, at));
        }

        let axis_hover = axis_candidate.and_then(|hit| {
            if hit.in_data_area {
                // Inside the axis line's reach into the data area, a mark under
                // the pointer takes precedence over the axis. Wait for the
                // stillness gate's single query instead of querying on every
                // pointer-move frame.
                let hero = doc.composed.plots.get(HERO_PLOT)?;
                let p = pointer?;
                if self.hover_read_at != at
                    || doc.hover_readout.is_some()
                    || mark_under_without_query(hero, p)
                {
                    return None;
                }
            }
            Some((hit, at?))
        });

        // The origin the transient ink is painted in: the drag's own while one
        // is in progress, and this frame's otherwise. The brush rectangle
        // belongs to the gesture, so it stays with the sweep when the pointer
        // leaves the hero pane, where this frame reads no page.
        let page = self
            .drag
            .map_or(frame_page, |d| Some(page_at(raster, d.by)));
        (
            repaint,
            GestureFrame {
                // A pointer on a layer over the chart is not over the chart,
                // so no crosshair is drawn under that layer.
                hovered: hovered && !occluded,
                pointer,
                page,
                axis_hover,
            },
        )
    }
}

/// **The axis part a press at `p` is a click on**, or `None` when the press is
/// the canvas's.
///
/// The hero's axes are targets while the window draws the shelf band
/// ([`ChartDoc::axis_targets_live`]) and not otherwise: the band and the axes are authoring
/// chrome, and a document shown without the band keeps a click on an axis as it
/// was. The title and the tick labels lie outside the data area. The axis line's
/// strip reaches into it, and there **a mark under the pointer is the click's
/// before the axis is**: a press the marks would take is left to them.
fn axis_target_under(
    doc: &mut ChartDoc,
    plot: usize,
    p: kurbo::Point,
) -> Option<crate::pipeline::AxisHit> {
    if !doc.axis_targets_live || plot != HERO_PLOT {
        return None;
    }
    let hit = doc.composed.plots.get(plot)?.axis_part_at(p)?;
    if hit.in_data_area && mark_under(doc, plot, p) {
        return None;
    }
    Some(hit)
}

/// What a press on the hero landed on, held until its release says whether it
/// was a click.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PartPress {
    /// A part of an axis.
    Axis(AxisHit),
    /// The title, or the legend.
    Named(Part),
    /// Anywhere else on the plot, at this point.
    Body(kurbo::Point),
}

/// How far the pointer may move between a press and its release for the two to
/// be a click on the plot, in logical pixels: a sweep moves further.
const CLICK_REACH: f64 = 3.0;

/// **The part of the hero drawn outside its marks at `p`**: an axis part, the
/// title or the legend, while the window draws the shelf band
/// ([`ChartDoc::axis_targets_live`]).
fn chrome_part_under(doc: &mut ChartDoc, plot: usize, p: kurbo::Point) -> Option<PartPress> {
    if let Some(hit) = axis_target_under(doc, plot, p) {
        return Some(PartPress::Axis(hit));
    }
    if !doc.axis_targets_live || plot != HERO_PLOT {
        return None;
    }
    let handle = doc.composed.plots.get(plot)?;
    let local = kurbo::Point::new(p.x - handle.rect.x, p.y - handle.rect.y);
    handle
        .title_box
        .is_some_and(|title| title.contains(local))
        .then_some(PartPress::Named(Part::Title))
}

/// Whether `p` is on the hero's legend, which stands beside the plot's own box
/// or under it. A file may keep a band for a legend the chart has none to draw
/// in, and that band is not one.
fn on_hero_legend(doc: &ChartDoc, p: kurbo::Point) -> bool {
    let Some(handle) =
        doc.composed.plots.get(HERO_PLOT).filter(|plot| {
            doc.axis_targets_live && crate::legend::LegendSpec::of_plot(plot).is_some()
        })
    else {
        return false;
    };
    [handle.legend_right, handle.legend_below]
        .into_iter()
        .flatten()
        .any(|r| p.x >= r.x && p.x <= r.x + r.width && p.y >= r.y && p.y <= r.y + r.height)
}

/// **The part a press and its release at `p` clicked**, or `None` when the
/// pointer left what it pressed.
///
/// On the plot itself, a click is on the marks where one is under the pointer.
/// A plot whose marks cannot be asked what is under a point takes every click
/// on it as one on its marks, since those are what fills it. The search box is
/// given the keys unless the click was also a selection's, whose keys stay the
/// chart's.
fn part_clicked(doc: &mut ChartDoc, pressed: PartPress, p: kurbo::Point) -> Option<PartRequest> {
    let request = |part, lead, keys| PartRequest { part, lead, keys };
    match pressed {
        PartPress::Axis(was) => {
            let hit = axis_target_under(doc, HERO_PLOT, p)?;
            let part = match hit.channel {
                Channel::X => Part::X,
                _ => Part::Y,
            };
            ((hit.channel, hit.part) == (was.channel, was.part))
                .then(|| request(part, Some(hit.part), true))
        }
        PartPress::Named(Part::Legend) => {
            on_hero_legend(doc, p).then(|| request(Part::Legend, None, true))
        }
        PartPress::Named(part) => (chrome_part_under(doc, HERO_PLOT, p) == Some(pressed))
            .then(|| request(part, None, true)),
        PartPress::Body(was) => {
            if (p - was).hypot() > CLICK_REACH {
                return None;
            }
            let handle = doc.composed.plots.get(HERO_PLOT)?;
            let mut clicked = handle
                .gestures
                .iter()
                .filter(|g| gesture_for(g.kind) == GestureClass::Point)
                .peekable();
            let selects = clicked.peek().is_some();
            let answers = handle.hover.is_some()
                || answering_shapes(handle).is_some()
                || clicked.any(|g| g.pick.is_some());
            let part = if !answers || mark_under(doc, HERO_PLOT, p) {
                Part::Marks
            } else {
                Part::Space
            };
            Some(request(part, None, !selects))
        }
    }
}

/// Cheap, query-free mark checks at `p` (page-local logical pixels): an element
/// a click would choose, or an interactive/tipped shape.
fn mark_under_without_query(handle: &PlotHandle, p: kurbo::Point) -> bool {
    if handle.gestures.iter().any(|binding| {
        gesture_for(binding.kind) == GestureClass::Point
            && binding
                .pick
                .as_ref()
                .is_some_and(|pick| pick.at(&handle.scales, on_plot(handle, p)).is_some())
    }) {
        return true;
    }
    answering_shapes(handle).is_some_and(|s| s.row_at(&handle.rect, p).is_some())
}

/// `handle`'s shapes where they answer the pointer, with a tip or a selection.
/// A map's countries that do neither say nothing of what is under a point.
fn answering_shapes(handle: &PlotHandle) -> Option<&ShapeLayer> {
    let selects = handle.gestures.iter().any(|b| b.kind == BrushKind::Shape);
    handle.shapes.as_ref().filter(|s| s.tip || selects)
}

/// Whether a mark of `plot` is under `p` (page-local logical pixels): the
/// element a click would choose, a shape that answers the press
/// with a tip or a selection, or a row the hover reads within [`HOVER_RADIUS`]
/// of it.
///
/// A shape that does neither, such as the countries drawn behind a map's
/// points, is not a mark the press is for, so a press on land under an axis
/// line is the axis's (`a_press_on_a_backdrop_country_under_the_axis_is_the_axis`).
fn mark_under(doc: &mut ChartDoc, plot: usize, p: kurbo::Point) -> bool {
    let handle = &doc.composed.plots[plot];
    if mark_under_without_query(handle, p) {
        return true;
    }
    hover_read(doc, p, egui::Pos2::ZERO).is_some()
}

/// **What the mark under `p` is**, as one engine query returning one row or
/// one histogram bin.
///
/// `p` is page-local logical pixels, `at` is the same point in window space —
/// the readout is drawn beside the pointer, and the panel is chrome, so it is
/// placed in the window's coordinates and not the page's.
///
/// `None` is the answer whenever there is no datum to name, and the reasons are
/// deliberately not distinguished: the pointer is on no plot, the plot's top
/// layer has no hover layer, an axis cannot be inverted, or no mark covers the
/// pointer. A readout that appeared saying "no row here" would be chrome
/// following the pointer around an empty plot.
///
/// **No row set crosses into this function.** It hands the engine a probe and
/// receives one row's named cells or one bin's edges and count; the batch the
/// query produced is assembled, read and dropped inside
/// [`brightfield_engine::Session::nearest_row`] or
/// [`brightfield_engine::Session::bin_at`]. See [`HoverReadout`].
fn hover_read(doc: &mut ChartDoc, p: kurbo::Point, at: egui::Pos2) -> Option<HoverReadout> {
    enum HoverTarget {
        Rows(NearestProbe),
        Bin {
            axis: Channel,
            expression: Option<String>,
            nonlinear_bin: bool,
            normalised_stack: bool,
            on_time: bool,
            probe: BinProbe,
        },
    }
    // The plot's own facts are taken first and the borrow released, because
    // the read that follows needs the document mutably. Both are cheap: a
    // handful of column names and floats.
    let (layer, target) = {
        let plot = doc.composed.plots.get(plot_at(&doc.composed.plots, p)?)?;
        if let Some(lines) = plot
            .shapes
            .as_ref()
            .and_then(|s| shape_tip(s, &plot.rect, p))
        {
            return Some(HoverReadout { at, lines });
        }
        let layer = plot.hover.clone()?;
        let target = match &layer.kind {
            HoverKind::Rows => HoverTarget::Rows(hover_probe(plot, &layer, p)?),
            HoverKind::Bin { axis, expression } => {
                let probe = bin_hover_probe(plot, *axis, p)?;
                let nonlinear_bin = matches!(
                    plot.scales.get(*axis),
                    Some(Scale::Log { .. } | Scale::Symlog { .. } | Scale::Pow { .. })
                );
                HoverTarget::Bin {
                    axis: *axis,
                    expression: expression.clone(),
                    nonlinear_bin,
                    normalised_stack: plot.stack_offset == StackOffset::Normalize,
                    on_time: matches!(plot.scales.get(*axis), Some(Scale::Time { .. })),
                    probe,
                }
            }
        };
        (layer, target)
    };
    match target {
        HoverTarget::Rows(probe) => {
            let read = match doc.try_nearest_row(layer.mark, &probe)? {
                Ok(read) => read,
                Err(e) if !layer.tooltip_channels.is_empty() => {
                    eprintln!("warning: hover read on mark {}: {e}", layer.mark);
                    let fallback = hover_probe_channels_only(&probe, &layer);
                    doc.nearest_row(layer.mark, &fallback)?
                }
                Err(e) => {
                    eprintln!("warning: hover read on mark {}: {e}", layer.mark);
                    return None;
                }
            };
            if read.cells.is_empty() {
                return None;
            }
            let facts = doc.column_facts();
            Some(HoverReadout {
                at,
                lines: read
                    .cells
                    .iter()
                    .map(|cell| {
                        let label = layer
                            .tooltip_channels
                            .iter()
                            .find(|(_, col)| col == &cell.column)
                            .map(|(label, _)| label.as_str());
                        let label = label.or_else(|| {
                            layer
                                .labels
                                .iter()
                                .find(|(column, _)| column == &cell.column)
                                .map(|(_, label)| label.as_str())
                        });
                        hover_line(facts.shown(), &layer, label, &cell.column, &cell.value)
                    })
                    .collect(),
            })
        }
        HoverTarget::Bin {
            axis,
            expression,
            nonlinear_bin,
            normalised_stack,
            on_time,
            probe,
        } => {
            let read = doc.bin_at(layer.mark, &probe)?;
            let facts = doc.column_facts();
            let generated_scale = doc.generated_scale(&read.source_column);
            Some(HoverReadout {
                at,
                lines: bin_hover_lines(
                    facts.shown(),
                    generated_scale,
                    &layer.tick_formats,
                    BinHoverAxis {
                        axis,
                        expression: expression.as_deref(),
                        nonlinear_bin,
                        normalised_stack,
                        on_time,
                    },
                    &read,
                ),
            })
        }
    }
}

/// The [`BinProbe`] a rest at `p` (page-local logical pixels) on a binned rect
/// plot means: the pointer inverted through the plot's displayed x and y scales.
fn bin_hover_probe(plot: &PlotHandle, axis: Channel, p: kurbo::Point) -> Option<BinProbe> {
    let x = plot
        .scales
        .get(Channel::X)?
        .inverse_f64(p.x - plot.rect.x)?;
    let y = plot
        .scales
        .get(Channel::Y)?
        .inverse_f64(p.y - plot.rect.y)?;
    let (bin_at, value_at) = match axis {
        Channel::X => (x, y),
        _ => (y, x),
    };
    Some(BinProbe { bin_at, value_at })
}

/// A date or a time in microseconds since 1970, as DuckDB writes one: a date
/// alone when it falls at midnight.
fn moment(micros: f64) -> String {
    let Some(at) = chrono::DateTime::from_timestamp_micros(micros as i64) else {
        return tip_number(micros);
    };
    let midnight = at.time() == chrono::NaiveTime::MIN;
    at.format(if midnight {
        "%Y-%m-%d"
    } else {
        "%Y-%m-%d %H:%M:%S"
    })
    .to_string()
}

/// Axis geometry of a hovered histogram bin.
struct BinHoverAxis<'a> {
    axis: Channel,
    expression: Option<&'a str>,
    nonlinear_bin: bool,
    normalised_stack: bool,
    /// The bin is a stretch of time.
    on_time: bool,
}

/// The readout lines for a hovered histogram bin: the column's bin range at the
/// bin step's precision, its count, and (for a stacked histogram) its group
/// category.
fn bin_hover_lines(
    shown: &crate::data_grid::Shown,
    generated_scale: Option<crate::representation::Scale>,
    tick_formats: &brightfield_spec::layout::TickFormats,
    bin_axis: BinHoverAxis<'_>,
    read: &brightfield_engine::nearest::BinRead,
) -> Vec<String> {
    let BinHoverAxis {
        axis,
        expression,
        nonlinear_bin,
        normalised_stack,
        on_time,
    } = bin_axis;
    let number_format = |f: Option<&brightfield_spec::layout::AxisFormat>| match f {
        Some(brightfield_spec::layout::AxisFormat::Number(format)) => Some(*format),
        _ => None,
    };
    let (bin_axis_fmt, count_axis_fmt) = match axis {
        Channel::X => (
            number_format(tick_formats.x.as_ref()),
            (!normalised_stack)
                .then(|| number_format(tick_formats.y.as_ref()))
                .flatten(),
        ),
        _ => (
            number_format(tick_formats.y.as_ref()),
            (!normalised_stack)
                .then(|| number_format(tick_formats.x.as_ref()))
                .flatten(),
        ),
    };
    let raw_rep = shown.get(&read.source_column);
    let mut restored_scaled_rep = None;
    let (rep, scaled_bin) = match expression {
        None => (raw_rep, false),
        Some(expr)
            if brightfield_spec::transform::parse_struct_sql_path(expr)
                .is_some_and(|path| path.join(".") == read.source_column) =>
        {
            (raw_rep, false)
        }
        Some(expr) => {
            let active_scale = raw_rep.and_then(|r| r.scale).or(generated_scale);
            let matched = active_scale.filter(|scale| {
                crate::representation::matches_scale_expression(
                    expr,
                    &read.source_column,
                    scale.divisor,
                )
            });
            match (matched, raw_rep) {
                (Some(scale), Some(rep)) if rep.scale == Some(scale) => (Some(rep), true),
                (Some(scale), Some(rep)) => {
                    let restored =
                        restored_scaled_rep.insert(crate::representation::Representation {
                            scale: Some(scale),
                            ..rep.clone()
                        });
                    (Some(&*restored), true)
                }
                _ => (None, false),
            }
        }
    };
    let range = crate::representation::format_bin_range(
        rep,
        bin_axis_fmt.as_ref(),
        scaled_bin,
        nonlinear_bin,
        read.low,
        read.high,
        read.step,
    );
    let range = if on_time {
        format!("{} to {}", moment(read.low), moment(read.high))
    } else {
        range
    };
    let mut lines = vec![
        format!("{}: {range}", read.source_column),
        format!(
            "count: {}",
            crate::representation::format_count(count_axis_fmt.as_ref(), read.count)
        ),
    ];
    if let Some((col, val)) = &read.group {
        lines.push(format!("{col}: {val}"));
    }
    lines
}

/// **What the tip of the shape under `p` says**: its name, and the value its
/// fill was drawn from, as `count: 12`. `None` where no shape is drawn, on a layer that
/// asks for no tip, and for a shape with neither a name nor a value to show.
/// Read off the rows the layer drew, so it costs no query.
fn shape_tip(
    shapes: &ShapeLayer,
    rect: &brightfield_spec::layout::Rect,
    p: kurbo::Point,
) -> Option<Vec<String>> {
    if !shapes.tip {
        return None;
    }
    let row = shapes.row_at(rect, p)?;
    let mut lines = Vec::new();
    if let Some(name) = shapes.names.get(row).cloned().flatten() {
        lines.push(name);
    }
    if let Some(label) = &shapes.value_label {
        let value = shapes
            .values
            .get(row)
            .copied()
            .flatten()
            .map_or_else(|| "no rows".to_string(), tip_number);
        lines.push(format!("{label}: {value}"));
    }
    (!lines.is_empty()).then_some(lines)
}

/// A tip's number: whole numbers without a fraction, others to two places.
fn tip_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

/// One readout line: the column a cell is of, and its value in that column's unit.
///
/// A cell is read on the axes of `layer` that its column is on, and printed the way that axis
/// was drawn ([`crate::representation::format_on_axis`]). A column the file's facts do not
/// know, an unlabelled one among them, and a value that is not a number keep the engine's text.
/// A name that is an expression's text, as a bin over an expression is aliased to, is replaced by
/// the column the expression reads when it quotes exactly one known column, and its value is left
/// as the engine wrote it, since the expression may have changed its unit. An expression that
/// quotes several or none keeps its text.
fn hover_line(
    shown: &crate::data_grid::Shown,
    layer: &HoverLayer,
    label_override: Option<&str>,
    column: &str,
    value: &str,
) -> String {
    let Some(rep) = shown.get(column) else {
        if let Some(label) = label_override {
            return format!("{label}: {value}");
        }
        let mut quoted = shown
            .keys()
            .filter(|name| column.contains(&format!("\"{name}\"")));
        let source = quoted.next().filter(|_| quoted.next().is_none());
        return format!("{}: {value}", source.map_or(column, String::as_str));
    };
    let axis = [Channel::X, Channel::Y]
        .into_iter()
        .find(|c| layer.column(*c) == Some(column))
        .and_then(|c| match c {
            Channel::X => layer.tick_formats.x.as_ref(),
            _ => layer.tick_formats.y.as_ref(),
        });
    let axis = match axis {
        Some(brightfield_spec::layout::AxisFormat::Number(format)) => Some(format),
        _ => None,
    };
    let text = match value.parse::<f64>() {
        Ok(number) => crate::representation::format_on_axis(rep, axis, number)
            .unwrap_or_else(|| value.to_string()),
        Err(_) => value.to_string(),
    };
    let display = label_override.unwrap_or(column);
    format!("{display}: {text}")
}

/// The probe a rest at `p` (page-local logical pixels) on `plot` means.
///
/// The two positional axes are inverted through the plot's **displayed**
/// scales — the same set a brush inverts through, so a hover and a sweep at
/// the same pixel are talking about the same data value — and each carries the
/// scale's own data-units-per-pixel so the engine can measure distance on
/// screen rather than in data units. See [`brightfield_engine::nearest`].
///
/// `None` when either positional channel is missing or its scale cannot be
/// measured along. That second refusal is the same one
/// [`crate::pipeline::units_per_pixel`] makes when the plot's hover layer is
/// decided, so a plot that offers a layer has already passed it here; the check
/// stays because the alternative is a function whose correctness depends on a
/// caller having asked something else first.
fn hover_probe(plot: &PlotHandle, layer: &HoverLayer, p: kurbo::Point) -> Option<NearestProbe> {
    let axis = |channel: Channel, pixel: f64| -> Option<NearestAxis> {
        let scale = plot.scales.get(channel)?;
        Some(NearestAxis {
            column: layer.column(channel)?.to_string(),
            at: scale.inverse_f64(pixel)?,
            per_pixel: crate::pipeline::units_per_pixel(scale)?,
        })
    };
    // The columns to read back: declared tooltip channels first (so identity
    // columns such as name, city and country lead the readout), followed by the
    // layer's own encoded channels in readout order, with each column asked for
    // once. The probe's projection is exactly this list, so the shell cannot
    // come to hold a column no channel of this plot declares.
    let mut read: Vec<String> = Vec::new();
    for (_, column) in &layer.tooltip_channels {
        if !read.iter().any(|c| c == column) {
            read.push(column.clone());
        }
    }
    for (_, column) in &layer.channels {
        if !read.iter().any(|c| c == column) {
            read.push(column.clone());
        }
    }
    Some(NearestProbe {
        x: axis(Channel::X, p.x - plot.rect.x)?,
        y: axis(Channel::Y, p.y - plot.rect.y)?,
        read,
        radius: HOVER_RADIUS,
    })
}

/// Narrow `probe` to only the layer's own encoded channels, used as a fallback
/// when a hand-written `channels:` entry names a missing column or expression.
fn hover_probe_channels_only(probe: &NearestProbe, layer: &HoverLayer) -> NearestProbe {
    let mut read: Vec<String> = Vec::new();
    for (_, column) in &layer.channels {
        if !read.iter().any(|c| c == column) {
            read.push(column.clone());
        }
    }
    NearestProbe {
        x: probe.x.clone(),
        y: probe.y.clone(),
        read,
        radius: probe.radius,
    }
}

/// The shared Meridian overlay card frame used by the chart's hover readout and
/// its axis action tooltip: overlay fill, `0.5 px` warm surface ring, panel
/// corner radius (`10 px`), and diffused overlay shadow.
fn overlay_card_frame(mode: Mode) -> egui::Frame {
    let dark = mode.is_dark();
    let mut frame = chrome::overlay_frame(mode)
        .inner_margin(egui::Margin::symmetric(
            spacing::SPACE_4 as i8,
            spacing::SPACE_3 as i8,
        ))
        .stroke(egui::Stroke::new(
            meridian_design::elevation::SURFACE_RING,
            chrome::colour(meridian_design::elevation::overlay(dark).ring),
        ))
        .corner_radius(radius::PANEL);
    if let Some(shadow) = Elevation::Overlay.shadow(dark) {
        frame = frame.shadow(egui::epaint::Shadow {
            offset: [shadow.x.round() as i8, shadow.y.round() as i8],
            blur: shadow.blur.round() as u8,
            spread: 0,
            color: chrome::colour(shadow.colour),
        });
    }
    frame
}

/// The readout panel: what the mark under the pointer is, beside the pointer.
///
/// **Native egui chrome, not raster ink**, and the two consequences are the
/// reason. It carries an accesskit node per line, so what a reader sees is
/// what a headless test reads — `a_hover_on_the_hero_map_names_the_coordinate_pair`
/// asks the accessibility tree for the exact line. And it is absent from a
/// chart-only PNG export, which is correct: an export is the picture, and the
/// picture does not include where somebody's pointer was.
///
/// Drawn in an [`egui::Area`] rather than inside the pane's own `Ui` because
/// the pane clips to its content rect and a panel beside a mark near the pane's
/// edge would be cut in half by it. `constrain` keeps it inside the window
/// instead, which is the bound that matters.
///
/// The frame is the workbench's own overlay treatment plus the warm surface
/// ring and diffused shadow [`Elevation::Overlay`] declares — read off the
/// design system rather than typed here, so a change to what an overlay looks
/// like moves this with the rest of the chrome.
fn hover_readout(ctx: &egui::Context, readout: &HoverReadout, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let frame = overlay_card_frame(mode);
    egui::Area::new(egui::Id::new("chart-hover-readout"))
        .order(egui::Order::Foreground)
        .fixed_pos(readout.at + egui::Vec2::splat(HOVER_READOUT_OFFSET))
        .constrain(true)
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.vertical(|ui| {
                    for line in &readout.lines {
                        ui.label(egui::RichText::new(line).color(chrome::colour(sem.text.primary)));
                    }
                });
            });
        });
}

/// Map a positional render [`Channel`] to its [`ShelfChannel`].
fn axis_shelf_channel(channel: Channel) -> Option<ShelfChannel> {
    match channel {
        Channel::X => Some(ShelfChannel::X),
        Channel::Y => Some(ShelfChannel::Y),
        _ => None,
    }
}

/// Look up `channel`'s [`AxisTargets`] on `axes`.
fn axis_targets_for(axes: &PlotAxes, channel: Channel) -> Option<AxisTargets> {
    match channel {
        Channel::X => axes.x,
        Channel::Y => axes.y,
        _ => None,
    }
}

/// The edge of `data` the axis whose parts are `axis` was drawn along: the one
/// its line is nearer.
fn axis_edge(
    channel: Channel,
    tile_origin: egui::Pos2,
    axis: &AxisTargets,
    data: egui::Rect,
) -> FrameEdge {
    let line = axis.line.center();
    let line = tile_origin + egui::vec2(line.x as f32, line.y as f32);
    match channel {
        Channel::X if line.y < data.center().y => FrameEdge::Top,
        Channel::X => FrameEdge::Bottom,
        _ if line.x > data.center().x => FrameEdge::Right,
        _ => FrameEdge::Left,
    }
}

/// The [`AXIS_BAR_WIDTH`] bar along `edge`, immediately outside `data` (checked
/// outside the plot's data area by
/// `axis_bar_and_tint_rects_stay_outside_the_data_area`).
fn axis_bar_rect(edge: FrameEdge, data: egui::Rect) -> egui::Rect {
    let mut bar = data;
    match edge {
        FrameEdge::Top => (bar.min.y, bar.max.y) = (data.top() - AXIS_BAR_WIDTH, data.top()),
        FrameEdge::Right => (bar.min.x, bar.max.x) = (data.right(), data.right() + AXIS_BAR_WIDTH),
        FrameEdge::Bottom => {
            (bar.min.y, bar.max.y) = (data.bottom(), data.bottom() + AXIS_BAR_WIDTH);
        }
        FrameEdge::Left => (bar.min.x, bar.max.x) = (data.left() - AXIS_BAR_WIDTH, data.left()),
    }
    bar
}

/// The tinted rect for `part` of the axis along `edge` in window space, clamped
/// strictly outside `data` so the axis line's 8 px hit reach into the data area
/// draws no ink there.
fn axis_part_tint_rect(
    edge: FrameEdge,
    part: AxisPart,
    tile_origin: egui::Pos2,
    axis: &AxisTargets,
    data: egui::Rect,
) -> Option<egui::Rect> {
    let local = match part {
        AxisPart::Title => axis.title?,
        AxisPart::Labels => axis.labels?,
        AxisPart::Line => axis.line,
    };
    let mut rect = egui::Rect::from_min_max(
        tile_origin + egui::vec2(local.x0 as f32, local.y0 as f32),
        tile_origin + egui::vec2(local.x1 as f32, local.y1 as f32),
    );
    match edge {
        FrameEdge::Top => rect.max.y = rect.max.y.min(data.top()),
        FrameEdge::Right => rect.min.x = rect.min.x.max(data.right()),
        FrameEdge::Bottom => rect.min.y = rect.min.y.max(data.bottom()),
        FrameEdge::Left => rect.max.x = rect.max.x.min(data.left()),
    }
    rect.is_positive().then_some(rect)
}

/// Action label and optional keystroke chip text for hovering `part` on
/// `channel`.
///
/// Builds the key sequence that reaches `channel`'s settings tab from the
/// current focus and open-list state:
/// - No list open and shelf unfocused: `e x Tab` / `e y Tab` (so pressing it
///   enters the shelf instead of running Workspace's `x` or `y`).
/// - No list open and shelf focused: `x Tab` / `y Tab`.
/// - A list is open and typing owns single characters: `None` (no key chip).
/// - A list is open and not typing: the channel key if switching channels (which
///   keeps the current tab), plus the `Tab` presses needed to reach
///   [`crate::shelf::ListTab::Settings`] (0 from Settings, 1 from Columns, 2
///   from Set); `None` when the hovered channel is already on Settings.
fn axis_tooltip_text(
    values: &AxisRowValues,
    shelf_holds_keys: bool,
    open_list: Option<ShelfListState>,
    channel: Channel,
    part: AxisPart,
) -> Option<(String, Option<String>)> {
    use crate::shelf::ListTab;

    let shelf_ch = axis_shelf_channel(channel)?;
    let (row, value) = values.for_part(channel, part);
    let action = if value.is_empty() {
        row.to_string()
    } else {
        format!("{row} \u{00b7} {value}")
    };
    let cell = crate::shelf::cell_key(shelf_ch);
    let turn = crate::shelf::turn_list_key();
    let keys = match open_list {
        None if !shelf_holds_keys => Some(format!("{} {cell} {turn}", crate::shelf::enter_key())),
        None => Some(format!("{cell} {turn}")),
        Some(list) if list.typing => None,
        Some(list) => {
            let mut parts: Vec<&str> = Vec::with_capacity(3);
            if list.channel != shelf_ch {
                parts.push(cell);
            }
            match list.tab {
                ListTab::Settings => {}
                ListTab::Columns => parts.push(turn),
                ListTab::Set => {
                    parts.push(turn);
                    parts.push(turn);
                }
            }
            (!parts.is_empty()).then(|| parts.join(" "))
        }
    };
    Some((action, keys))
}

/// Conservative estimate of the rendered axis action tooltip's outer size, used
/// to choose a side that fits inside `screen` without entering `data`.
fn estimate_axis_tooltip_size(ui: &egui::Ui, action: &str, keys: Option<&str>) -> egui::Vec2 {
    let label = ui
        .painter()
        .layout_no_wrap(
            action.to_owned(),
            egui::TextStyle::Body.resolve(ui.style()),
            egui::Color32::PLACEHOLDER,
        )
        .size();
    let (chip_total_w, chip_h) = match keys {
        Some(keys) => {
            let chip_text = ui
                .painter()
                .layout_no_wrap(
                    keys.to_owned(),
                    egui::FontId::monospace(typography::CHART_LABEL_SIZE),
                    egui::Color32::PLACEHOLDER,
                )
                .size();
            // Row keycap width: text + 2 * (chip padding + 1 px hairline), plus
            // a small margin so the side-fit check never underestimates.
            let chip_w = chip_text.x + 2.0 * (spacing::SPACE_3 + 1.0) + 4.0;
            (
                2.0 * ui.spacing().item_spacing.x + spacing::ICON_LABEL_GAP + chip_w,
                control::KEYCAP_HEIGHT,
            )
        }
        None => (0.0, 0.0),
    };
    let width = label.x + chip_total_w + 2.0 * (spacing::SPACE_4 + 1.0);
    let height = label.y.max(chip_h) + 2.0 * (spacing::SPACE_3 + 1.0);
    egui::vec2(width, height)
}

/// Place the axis action tooltip hanging from `pointer`, clear of the axis's
/// tick labels and strictly outside `data`.
fn axis_tooltip_anchor(
    edge: FrameEdge,
    pointer: egui::Pos2,
    tip_size: egui::Vec2,
    data: egui::Rect,
    axis: &AxisTargets,
    tile_origin: egui::Pos2,
    screen: egui::Rect,
) -> (egui::Align2, egui::Pos2) {
    let gap = spacing::SPACE_2;
    let pad = spacing::SPACE_2;
    let offset = HOVER_READOUT_OFFSET;
    // Beside a y axis whose side has no room, the tooltip goes above the plot or
    // below it.
    let above_or_below = || {
        let fits_above = data.top() - gap - tip_size.y >= screen.top() + pad;
        let fits_below = data.bottom() + gap + tip_size.y <= screen.bottom() - pad;
        let max_x = (screen.right() - tip_size.x - pad).max(screen.left() + pad);
        let x = (pointer.x + offset).clamp(screen.left() + pad, max_x);
        if (pointer.y < data.center().y && fits_above) || !fits_below {
            (egui::Align2::LEFT_BOTTOM, egui::pos2(x, data.top() - gap))
        } else {
            (egui::Align2::LEFT_TOP, egui::pos2(x, data.bottom() + gap))
        }
    };
    match edge {
        FrameEdge::Top => {
            let labels_top = axis
                .labels
                .map_or(data.top(), |l| tile_origin.y + l.y0 as f32);
            let clear_above = if labels_top - gap - tip_size.y >= screen.top() + pad {
                labels_top - gap
            } else {
                data.top() - gap
            };
            let min_y = (screen.top() + tip_size.y + pad).min(data.top());
            let y = (pointer.y - offset)
                .min(clear_above)
                .clamp(min_y, data.top());
            let max_x = (screen.right() - tip_size.x - pad).max(screen.left() + pad);
            let x = (pointer.x + offset).clamp(screen.left() + pad, max_x);
            (egui::Align2::LEFT_BOTTOM, egui::pos2(x, y))
        }
        FrameEdge::Right => {
            let labels_right = axis
                .labels
                .map_or(data.right(), |l| tile_origin.x + l.x1 as f32);
            let furthest = screen.right() - pad - tip_size.x;
            let clear_right = if labels_right + gap <= furthest {
                labels_right + gap
            } else {
                data.right() + gap
            };
            if clear_right > furthest {
                return above_or_below();
            }
            let x = (pointer.x + offset).clamp(clear_right, furthest);
            let max_y = (screen.bottom() - tip_size.y - pad).max(screen.top() + pad);
            let y = (pointer.y + offset).clamp(screen.top() + pad, max_y);
            (egui::Align2::LEFT_TOP, egui::pos2(x, y))
        }
        FrameEdge::Bottom => {
            let labels_bottom = axis
                .labels
                .map_or(data.bottom(), |l| tile_origin.y + l.y1 as f32);
            let clear_below = if labels_bottom + gap + tip_size.y <= screen.bottom() - pad {
                labels_bottom + gap
            } else {
                data.bottom() + gap
            };
            let max_y = (screen.bottom() - tip_size.y - pad).max(data.bottom());
            let y = (pointer.y + offset)
                .max(clear_below)
                .clamp(data.bottom(), max_y);
            let max_x = (screen.right() - tip_size.x - pad).max(screen.left() + pad);
            let x = (pointer.x + offset).clamp(screen.left() + pad, max_x);
            (egui::Align2::LEFT_TOP, egui::pos2(x, y))
        }
        FrameEdge::Left => {
            let labels_left = axis
                .labels
                .map_or(data.left(), |l| tile_origin.x + l.x0 as f32);
            let clear_left = if labels_left - gap - tip_size.x >= screen.left() + pad {
                labels_left - gap
            } else {
                data.left() - gap
            };
            if clear_left - tip_size.x >= screen.left() + pad {
                let right =
                    (pointer.x - offset).clamp(screen.left() + pad + tip_size.x, clear_left);
                let max_y = (screen.bottom() - tip_size.y - pad).max(screen.top() + pad);
                let y = (pointer.y + offset).clamp(screen.top() + pad, max_y);
                (egui::Align2::RIGHT_TOP, egui::pos2(right, y))
            } else {
                above_or_below()
            }
        }
    }
}

/// Paint the axis action tooltip in the design system's overlay card and action
/// layout (`action` label + optional `key_chip`) at `(align, pos)`, returning
/// its rect.
fn axis_tooltip(
    ctx: &egui::Context,
    align: egui::Align2,
    pos: egui::Pos2,
    action: &str,
    keys: Option<&str>,
    mode: Mode,
) -> egui::Rect {
    let sem = semantic(mode.is_dark());
    let frame = overlay_card_frame(mode);
    let response = egui::Area::new(egui::Id::new("chart-axis-tooltip"))
        .order(egui::Order::Foreground)
        .pivot(align)
        .fixed_pos(pos)
        .constrain(true)
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(action).color(chrome::colour(sem.text.primary)));
                    if let Some(keys) = keys {
                        ui.add_space(spacing::ICON_LABEL_GAP);
                        meridian_egui::key_chip(ui, keys);
                    }
                });
            });
        });
    response.response.rect
}

/// Paint the hero plot's authoring axis chrome — open-list bar, hover part
/// tint, hover axis bar and action tooltip — strictly outside the plot's data
/// area, and record what was drawn in [`ChartDoc::axis_chrome`].
///
/// Returns early when [`ChartDoc::axis_targets_live`] is false (presentation,
/// captures, bandless and published dashboards; held by
/// `no_axis_chrome_is_drawn_without_the_shelf_band_or_in_a_published_dashboard`).
fn draw_axis_chrome(
    doc: &mut ChartDoc,
    ui: &mut egui::Ui,
    axis_hover: Option<(AxisHit, egui::Pos2)>,
    mode: Mode,
) {
    doc.axis_chrome = AxisChromeDrawn::default();
    if !doc.axis_targets_live {
        return;
    }
    let (Some(plot), Some(raster)) = (doc.composed.plots.get(HERO_PLOT), doc.raster_rect) else {
        return;
    };
    let hero_rect = doc.plot_window_rect_at(raster, plot);
    let area = plot.data_area();
    let data = egui::Rect::from_min_size(
        raster.min + egui::vec2(area.x as f32, area.y as f32),
        egui::vec2(area.width as f32, area.height as f32),
    );
    let pane = doc
        .hero_pane
        .map_or(ui.clip_rect(), |hero| hero.intersect(ui.clip_rect()));
    let painter = ui.painter().with_clip_rect(pane);

    let open_bar = doc.axis_list_open.and_then(|channel| {
        let axis = axis_targets_for(&plot.axes, channel)?;
        let shelf_ch = axis_shelf_channel(channel)?;
        let edge = axis_edge(channel, hero_rect.min, &axis, data);
        let bar = axis_bar_rect(edge, data).intersect(pane);
        bar.is_positive().then_some((channel, shelf_ch, bar))
    });

    let hover_parts = axis_hover.and_then(|(hit, pointer_at)| {
        let axis = axis_targets_for(&plot.axes, hit.channel)?;
        let shelf_ch = axis_shelf_channel(hit.channel)?;
        let edge = axis_edge(hit.channel, hero_rect.min, &axis, data);
        let tint = axis_part_tint_rect(edge, hit.part, hero_rect.min, &axis, data)?.intersect(pane);
        let bar = axis_bar_rect(edge, data).intersect(pane);
        (tint.is_positive() && bar.is_positive())
            .then_some((hit, pointer_at, axis, shelf_ch, tint, bar))
    });

    // Paint the hover tint first, then the opaque focus-ink bars on top so a
    // line hover keeps a crisp bar along the axis's outer edge.
    let sem = semantic(mode.is_dark());
    if let Some((_, _, _, _shelf_ch, tint, _)) = hover_parts {
        painter.rect_filled(tint, 0.0, chrome::colour(sem.rows.selected_background));
    }
    if let Some((open_ch, _shelf_ch, bar)) = open_bar {
        painter.rect_filled(bar, 0.0, chrome::colour(sem.borders.focus));
        doc.axis_chrome.open_marker = Some((open_ch, bar));
    }
    if let Some((hit, pointer_at, axis, _shelf_ch, tint, bar)) = hover_parts {
        if open_bar.is_none_or(|(open_ch, _, _)| open_ch != hit.channel) {
            painter.rect_filled(bar, 0.0, chrome::colour(sem.borders.focus));
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if let Some((action, keys)) = axis_tooltip_text(
            &doc.axis_row_values,
            doc.shelf_holds_keys,
            doc.shelf_list_state,
            hit.channel,
            hit.part,
        ) {
            let tip_size = estimate_axis_tooltip_size(ui, &action, keys.as_deref());
            let screen = ui.ctx().content_rect();
            let (align, pos) = axis_tooltip_anchor(
                axis_edge(hit.channel, hero_rect.min, &axis, data),
                pointer_at,
                tip_size,
                data,
                &axis,
                hero_rect.min,
                screen,
            );
            let tooltip = axis_tooltip(ui.ctx(), align, pos, &action, keys.as_deref(), mode);
            doc.axis_chrome.hovered = Some(AxisHoverDrawn {
                channel: hit.channel,
                part: hit.part,
                tint,
                bar,
                action,
                keys,
                tooltip,
            });
        }
    }
}

/// `raster` moved by `by` — the page as the view with that translation draws it.
///
/// A pointer position is only meaningful against the origin it is read in.
/// Which offset applies is [`crate::app::page_offset`]'s answer.
fn page_at(raster: egui::Rect, by: egui::Vec2) -> egui::Rect {
    raster.translate(by)
}

/// A window-space point in the origin of `page`, on the page or off it: where
/// a gesture's hand is once the press has latched the page. A sweep or a pan
/// that leaves the page keeps following the hand, and the brush it draws is
/// clamped to its plot's data area (`drag_rect`).
///
/// For the pages this frame's input was *not* read against, the origins a
/// drag and a pan latched. `page` is an [`Option`] for the reason
/// [`surface_input`]'s rect is: there are frames on which the pointer is
/// reading no page.
fn hand_on_page(at: Option<egui::Pos2>, page: Option<egui::Rect>) -> Option<kurbo::Point> {
    let (p, page) = at.zip(page)?;
    Some(kurbo::Point::new(
        f64::from(p.x - page.min.x),
        f64::from(p.y - page.min.y),
    ))
}

/// The chart module this document's picture is drawn as, or `None` when no
/// chart kind chose it and none is missing.
///
/// **Rebuilt from the document every frame, not held.** A
/// [`ChartModule`]'s own state is the kind it names, the columns bound to it
/// and the state of the controls that kind hangs on itself — and every kind
/// this build ships declares no control, so all three are a function of the
/// document. `no_kind_declares_a_control_that_the_pane_would_have_to_remember`
/// in [`crate::chart_kinds`] is what says so, and it is the test that will
/// redden on the first kind that needs this pane to hold its module across
/// frames instead.
///
/// `None` also when the document's kind is not in this build's registry, which
/// is a different answer from "no kind chose this picture" and is why
/// [`Item::empty_state`] says which of the two happened rather than letting the
/// pane draw a header and silence.
fn module_of(doc: &ChartDoc) -> Option<ChartModule> {
    let authored = doc.authored()?;
    let kind = doc.chart_kinds().find(authored.kind)?;
    Some(ChartModule::new(
        CHART,
        doc.title().to_string(),
        kind,
        authored.fields.clone(),
    ))
}

/// The part of a legend a press landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LegendTarget {
    /// The row at this index of a list.
    Entry(usize),
    /// The ramp.
    Ramp,
}

/// A press on a legend, from the button going down to its coming up.
#[derive(Clone, Debug)]
struct LegendPress {
    /// The component path of the legend pressed.
    legend: Option<String>,
    /// The component path of its plot.
    plot_path: String,
    /// The part the press landed on.
    target: LegendTarget,
    /// Where the button went down, in window space.
    start: egui::Pos2,
    /// The pointer now.
    current: egui::Pos2,
}

impl LegendPress {
    /// The legend this press is on, among those drawn.
    fn drawn<'a>(&self, drawn: &'a [legend::DrawnLegend]) -> Option<&'a legend::DrawnLegend> {
        drawn
            .iter()
            .find(|d| d.legend.path == self.legend && d.plot_path == self.plot_path)
    }

    /// Whether the hand has travelled past a click's slop along `ramp`.
    fn swept(&self, ramp: &legend::RampDrawn) -> bool {
        let travel = self.current - self.start;
        let along = if ramp.horizontal { travel.x } else { travel.y };
        along.abs() > legend::CLICK_SLOP
    }
}

/// The legend among `doc`'s drawn legends, and the part of it, that a press
/// at `at` acts on: a row that names a value or a ramp a brush reads, of a
/// legend that names a selection. `None` over a legend that names no
/// selection, over a stepped legend, over a row that stands for several
/// categories, and over the room between a legend's rows. The pointer's
/// cursor and the press read this one answer.
fn legend_target(doc: &ChartDoc, at: egui::Pos2) -> Option<(&legend::DrawnLegend, LegendTarget)> {
    doc.legends_drawn.iter().find_map(|drawn| {
        legend::act_of(&doc.composed, &drawn.legend, &drawn.plot_path)?;
        drawn.parts.iter().find_map(|part| match part {
            legend::LegendPart::Entry { index, rect }
                if rect.contains(at) && drawn.legend.spec.name_at(*index).is_some() =>
            {
                Some((drawn, LegendTarget::Entry(*index)))
            }
            legend::LegendPart::Ramp { rect, .. }
                if rect.contains(at) && drawn.ramp().is_some() =>
            {
                Some((drawn, LegendTarget::Ramp))
            }
            _ => None,
        })
    })
}

/// What letting go of `press` publishes, read against the legends as this
/// frame drew them and the clause their selection held when the page was
/// composed. `adding` is whether Shift or Command is held.
///
/// On a row, a release still on that row within a click's slop is a click on
/// its name ([`legend::entry_click`]). On a ramp, a release past the slop
/// along the ramp is a brush between the two ends ([`legend::ramp_brush`]),
/// and one within it is a click ([`legend::ramp_click`]).
fn resolve_legend_press(doc: &ChartDoc, press: &LegendPress, adding: bool) -> Option<Interaction> {
    let drawn = press.drawn(&doc.legends_drawn)?;
    let act = legend::act_of(&doc.composed, &drawn.legend, &drawn.plot_path)?;
    match press.target {
        LegendTarget::Entry(index) => {
            let still = (press.current - press.start).length() <= legend::CLICK_SLOP
                && drawn.parts.iter().any(|part| {
                    matches!(part, legend::LegendPart::Entry { index: i, rect }
                        if *i == index && rect.contains(press.current))
                });
            let name = drawn.legend.spec.name_at(index).filter(|_| still)?;
            legend::entry_click(act, name, adding)
        }
        LegendTarget::Ramp => {
            let ramp = drawn.ramp()?;
            if press.swept(&ramp) {
                legend::ramp_brush(act, &ramp, press.start, press.current)
            } else {
                legend::ramp_click(act, &ramp, press.start)
            }
        }
    }
}

/// What the gesture machine leaves for the overlay to draw with.
struct GestureFrame {
    /// Whether the pointer is over the raster.
    hovered: bool,
    /// Where it is, in raster-local logical pixels.
    pointer: Option<kurbo::Point>,
    /// **The page rect the transient ink is painted against** — the origin the
    /// drag in progress latched, or this frame's when there is no drag, and
    /// `None` on a frame with neither a drag nor a pointer over a page. See
    /// [`crate::app::page_offset`].
    page: Option<egui::Rect>,
    /// The hero axis part under the pointer and its window-space position, when
    /// authoring axis targets are live and no gesture or mark owns the pointer.
    axis_hover: Option<(AxisHit, egui::Pos2)>,
}

impl Default for ChartItem {
    fn default() -> Self {
        Self::new()
    }
}

impl Item<ChartDoc> for ChartItem {
    fn item_id(&self) -> ItemId {
        CHART
    }

    /// The chart view's **front door**.
    ///
    /// This empty state is what a launch with no spec on the command line
    /// opens on, so its prose cannot assume a spec was ever named — the copy
    /// it replaces opened "This spec composed no plots", which is a report
    /// about a spec that does not exist. It names the one way in: a shipped
    /// start, offered as a button.
    ///
    /// The affordance is an [`Action::Open`](brightfield_workbench::Action)
    /// rather than a verb. There is no registered command that means "open the
    /// example dashboard" and inventing one would put a keystroke and a palette
    /// entry behind a fixture; worse, the chrome renders an affordance's verb's
    /// real keystroke next to its label, so borrowing an unrelated verb would
    /// ship a button that claims a key it does not have.
    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        if doc.has_no_charts() {
            return Some(EmptyState::new(
                mark_icon(None),
                "No chart for this table",
                "None of its columns can be charted. Open Grid to see its rows.",
            ));
        }
        if !doc.is_empty() {
            // A picture a chart kind chose is drawn by that kind's module, so
            // a build whose registry no longer has the kind has nothing to
            // draw it with. Saying which kind is missing is the answer the
            // module itself would give; the pane gives it because a module
            // cannot be built without the kind it names.
            let missing = doc
                .authored()
                .filter(|a| doc.chart_kinds().find(a.kind).is_none());
            return missing.map(|authored| {
                EmptyState::new(
                    mark_icon(doc.primary_mark()),
                    "This build has no chart of that kind",
                    format!(
                        "The picture was drawn as {}, which is not in this \
                         build's chart registry.",
                        authored.kind
                    ),
                )
            });
        }
        let mut empty = EmptyState::new(
            mark_icon(None),
            "Nothing to draw",
            "No spec is open, or the one that is composed no plots. Start \
             from the example below.",
        );
        if let Some(start) = starts::for_pane(crate::app::CHART) {
            empty = empty.with_next(Affordance::open(start.label, start.id));
        }
        Some(empty)
    }

    fn describe(&self, doc: &ChartDoc) -> Subject {
        let mut subject = Subject::new(
            "Chart",
            mark_icon(doc.primary_mark()),
            BindingContext::Workspace,
        );
        for entry in Self::toolbar_entries(doc) {
            subject = subject.with_toolbar(entry);
        }
        if let Some(state) = doc.composed.run_state {
            // The one vocabulary, spelled by its own type — the same entry a
            // protocol surface rails, so a stale preview here and a stale
            // step there say it identically.
            //
            // **This pane owns the line, and the data grid does not**, though
            // both draw the same document's materialised output and both draw
            // `run_state_pill` in their own body. The rail collects the status
            // lines of each placed pane, so a document-level fact declared by
            // two panes of one view is drawn twice; one of them has to own it.
            //
            // It is this one because the chart is `Slot::Centre` with no
            // toggle verb, while the grid is a `Slot::CentreTab` the
            // `split-canvas` verb shows and hides. `ItemRegistry::new` rejects a
            // view that does not have exactly one `Slot::Centre`, so the
            // centre pane is in the tree whatever else is; `ItemSpec::toggle`
            // records why that is the slot allowed to carry no verb. The test
            // `chart_contract.rs::the_pane_that_owns_the_run_state_line_cannot_be_closed`
            // holds both halves. Had the grid owned the line, closing the Data tab would
            // take the honesty label off the rail while the chart went on
            // drawing rows from the same run — a label the user can dismiss by
            // closing an unrelated tab is worse than one that was never there,
            // because its absence reads as "nothing to report".
            //
            // The same reasoning already put the document's activity and
            // watcher entries here, below.
            subject = subject.with_status(state.status_entry(RunState::RAIL_ID));
        }
        // The document's in-flight work and file notices, reported here
        // because this pane is the view's presenting surface: activity in
        // the typed entries the shell's one indicator collects, and the
        // watcher's facts about files — which are conditions beside the
        // run-state entry above, never a re-spelling of it.
        for entry in doc.activity.entries() {
            subject = subject.with_status(entry);
        }
        for entry in doc.watch.entries() {
            subject = subject.with_status(entry);
        }
        // What a navigation gesture refused to do, and why. A categorical axis
        // cannot be panned or zoomed — there is no continuous range to move —
        // and a control that simply did nothing would read as broken. The
        // refusal is stated instead.
        if let Some(text) = doc.nav_notice() {
            subject = subject.with_status(brightfield_workbench::subject::StatusEntry {
                id: "chart-navigation",
                side: brightfield_workbench::subject::StatusSide::Trailing,
                text: text.to_string(),
                tone: brightfield_workbench::subject::Tone::Neutral,
                hide: brightfield_workbench::subject::HideAffordance::WithRail,
            });
        }
        // What the frame did NOT scope. A second entry rather than a second
        // vocabulary: the same rail, the same `StatusEntry`, and deliberately
        // not folded into the refusal above, because the two differ in what
        // they are about and in how long they last. The refusal is about one
        // gesture and stops being said when the next one succeeds; this is about
        // the extent currently in force and stands until it is reset.
        //
        // The two ids differ because the two lines do, not to keep them from
        // colliding: sharing one id would draw BOTH, one after the other under a
        // single name, since nothing dedups by id and the rail draws every entry
        // it is handed. What the separate ids buy is that a test — and the rail's
        // own `StatusDrawn` record — can tell which of the two is on screen.
        //
        // `Warning`, not `Neutral`: a declining mark is not an inert control,
        // it is a drawn quantitative claim about rows the reader cannot see.
        if let Some(text) = doc.nav_scope_notice() {
            subject = subject.with_status(brightfield_workbench::subject::StatusEntry {
                id: "chart-navigation-scope",
                side: brightfield_workbench::subject::StatusSide::Trailing,
                text,
                tone: brightfield_workbench::subject::Tone::Warning,
                hide: brightfield_workbench::subject::HideAffordance::WithRail,
            });
        }
        // **The predicate readout** — the SQL the gestures on this chart are
        // holding, said out loud instead of only executed. A chart that can
        // report how many rows are selected but never the condition that
        // selected them is asking to be trusted; this is the answer to "what
        // am I looking at", and it is the condition itself, byte for byte.
        //
        // Leading, not trailing: it is what the reader came for, not a notice
        // about the frame, and the trailing end is where the navigation
        // entries and the run state stand. The wording — `$name = clause`
        // rather than "Filter:" — is argued at [`ChartDoc::selection_sql`],
        // which is the only place that judgement should have to be made.
        //
        // Dismissed by `clear-selection`, the verb that actually retracts it.
        // `WithRail` would offer to hide a line while the state it describes
        // went on filtering the picture, which is the one dismissal a readout
        // like this must not have.
        if let Some(text) = doc.selection_sql() {
            let dismiss = if !doc.selection_active()
                && doc
                    .live_dashboard()
                    .is_some_and(crate::pipeline::LiveDashboard::has_pan_zoom_selection)
            {
                Verb::new(RESET_EXTENT)
            } else {
                Verb::new("clear-selection")
            };
            subject = subject.with_status(brightfield_workbench::subject::StatusEntry {
                id: PREDICATE_READOUT,
                side: brightfield_workbench::subject::StatusSide::Leading,
                text,
                tone: brightfield_workbench::subject::Tone::Neutral,
                hide: brightfield_workbench::subject::HideAffordance::Verb(dismiss),
            });
        }
        subject
    }

    fn ui(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // Recorded *before* the texture check, so a headless document still
        // reports the box the dock gave this pane. See `ChartDoc::viewport`.
        doc.viewport = Some(ui.max_rect());
        let mode = cx.mode;

        // The toolbar row — through the collapsing Toolbar, so a document
        // with nothing to offer draws no row at all rather than a blank band.
        let entries = Self::toolbar_entries(doc);
        let drawn = chrome::Toolbar::new(&entries).show(ui, mode);
        for verb in drawn.activated {
            cx.request_by_pointer(verb);
        }
        doc.controls.extend(drawn.controls);

        // The run-state banner, only when this preview shows materialised run
        // output at all: icon + label + tone, never colour alone. A live or
        // one-shot composition claims nothing and draws nothing.
        if let Some(state) = doc.composed.run_state {
            run_state_pill(ui, state);
        }

        // The dashboard is laid out into the room this pane has left, so the
        // raster below is a re-layout of the chart at the pane's size rather
        // than a fixed picture the window was sized around. A legend at a
        // plot's right is inside that room: the plot gave its band up out of
        // its own box ([`legend::carve_right`]).
        let room = ui.available_size();
        // A changed composition needs a frame to be rastered in:
        // [`ChartDoc::present`] runs at the top of `MeridianApp::draw`, before
        // the dock reaches this pane, so the texture painted below this call is
        // the previous composition stretched into the new rect. The gesture
        // paths further down act on the same signal for the same reason.
        if doc.reflow_to(room) {
            cx.request_repaint();
        }

        // The raster. Each legend is drawn after it, in the band its plot gave
        // up: OUTSIDE every plot's rect, by layout rather than by hope.
        let ctx = ui.ctx().clone();
        let textured = doc.canvas_texture().is_some();
        let mut axis_hover = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // **The raster, drawn through the chart-kind registry.** A picture
            // a chart kind chose is drawn by that kind's `ChartModule`: the
            // module resolves its kind out of the document's registry, builds
            // the spec from the columns bound to it, and hands that spec back
            // to the document — which is where the composer and the canvas
            // host live. A document carrying no `Authored` record has no kind
            // to build a module from (see `Authored` for which routes record
            // one) and presents directly.
            //
            // `raster_rect` is cleared first because the module route can draw
            // nothing at all — a kind this build no longer has, columns that
            // no longer fit — and a rect left standing from the last frame
            // would aim this frame's gestures at a raster that is not there.
            doc.raster_rect = None;
            doc.gesture_ink = None;
            doc.region_ink.clear();
            doc.legends_drawn.clear();
            // **The hero pane's own clip.** A page laid out wider than the
            // hero pane (`ChartDoc::hero_pane`) reaches past the pane's right
            // edge into the grid pane beside it. The clip is narrowed to the
            // hero pane for the paint and put back afterwards, because
            // `Ui::interact` takes its hit rect from the clip and a gesture
            // that started on the chart keeps its drag past the pane's edge.
            let laid = ui.clip_rect();
            if let Some(hero) = doc.hero_pane {
                ui.shrink_clip_rect(hero);
            }
            let rect = match module_of(doc) {
                Some(mut module) => {
                    Item::ui(&mut module, doc, ui, cx);
                    // The module reserved its raster inside the child `Ui`
                    // `module_frame` hands it, and a child's allocations do not
                    // move the parent's cursor. Unadvanced, the room allocated
                    // under the raster for a legend below its plot would be
                    // laid out at the raster's own top and sit on the data.
                    if let Some(rect) = doc.raster_rect {
                        ui.advance_cursor_after_rect(rect);
                    }
                    doc.raster_rect
                }
                None => doc.present_raster(ui),
            };
            ui.set_clip_rect(laid);
            let Some(rect) = rect else {
                return;
            };

            // **Each histogram tile's own scale switch**, drawn over the page
            // the two paints above just put down and recorded on the document
            // — [`ChartDoc::scale_switches`].
            //
            // Before the gestures, for two reasons in one line. The press edge
            // in `drive_gestures` reads the record to tell a press on the
            // control from a press on the canvas, so the record has to be this
            // frame's. And the control is chrome, like the toolbar and the
            // readout above: drawn whether or not there is a device behind the
            // document, because a GPU-free window is exactly where it is read
            // from.
            let (switches, picked) = draw_scale_switches(doc, ui, rect, mode);
            // The normalise control, beside the switch that has just been
            // placed — it reads that record for its right edge, so the two
            // cannot overlap however wide either one's words are.
            let (normalise, normalise_picked) =
                draw_normalise_switches(doc, ui, rect, mode, &switches);
            // Each state is named where a pointer can land on it, so a tile
            // the pane clips away names nothing.
            doc.controls.extend(switches.iter().flat_map(|switch| {
                switch
                    .hits()
                    .map(|(state, rect)| chrome::NamedControl::labelled(rect, state.wire_name()))
            }));
            doc.controls.extend(normalise.iter().flat_map(|switch| {
                switch.hits().map(|(state, rect)| {
                    chrome::NamedControl::labelled(rect, normalise_state_label(state))
                })
            }));
            // The regions switch, in the corner of each plot's frame.
            let (regions, regions_picked) = draw_regions_switches(doc, ui, rect, mode);
            doc.controls.extend(regions.iter().flat_map(|switch| {
                switch.hits().map(|(state, rect)| {
                    chrome::NamedControl::labelled(rect, regions_state_label(state))
                })
            }));
            doc.scale_switches = switches;
            doc.normalise_switches = normalise;
            doc.regions_switches = regions;
            // The note under each keyed map, at the left of the row the
            // regions switch takes the right of.
            doc.unmatched_notes = draw_unmatched_notes(doc, ui, rect, mode);

            // Spec-declared inputs (`menu`, `slider`, `search`, `table`) drawn
            // at the rects layout placed them in on the page. Drawn before
            // `drive_gestures` so pointer presses on a page input register as
            // `on_chrome` rather than starting a plot brush underneath.
            if crate::inputs::draw_page_inputs(doc, ui, rect, mode) {
                cx.request_repaint();
            }

            // Same gestures with a device and without one. The overlay is the
            // only thing a headless document loses: it has nowhere to paint.
            //
            // The page as it was painted goes in; where each reader finds it
            // is decided inside, because a press and a sweep do not get the
            // same answer outside the hero pane: `crate::app::page_offset`.
            let (repaint, gesture) = self.drive_gestures(doc, &ctx, rect, ui.layer_id());
            if repaint {
                cx.request_repaint();
            }
            let (hovered, pointer, page) = (gesture.hovered, gesture.pointer, gesture.page);
            axis_hover = gesture.axis_hover;

            // The pick, applied after the gestures so one frame carries one
            // change to the page. It rewrites the plot's `xScale` in the live
            // AST and rebuilds the composition from it — see
            // [`ChartDoc::set_plot_scale`] for what survives that and what
            // does not.
            if let Some((plot, axis, state)) = picked {
                if doc.set_plot_scale(plot, axis, state) {
                    cx.request_repaint();
                }
            }
            // The normalise pick is a view-only interaction toggle that
            // re-presents in memory while preserving active selections — see
            // [`ChartDoc::set_plot_stack_offset`].
            if let Some((plot, state)) = normalise_picked {
                if doc.set_plot_stack_offset(plot, state) {
                    cx.request_repaint();
                }
            }
            // The regions pick follows the scale switch's saved-edit path —
            // see [`ChartDoc::set_plot_regions`].
            if let Some((plot, on)) = regions_picked {
                if doc.set_plot_regions(plot, on) {
                    cx.request_repaint();
                }
            }

            // The regions that stand, each as the rectangle it was drawn as and
            // in the style the file gives it. One being moved is drawn as the
            // drag below.
            let standing: Vec<(kurbo::Rect, RegionStyle)> = doc
                .composed
                .plots
                .iter()
                .enumerate()
                .filter(|(i, _)| self.drag.is_none_or(|d| d.plot != *i))
                .flat_map(|(_, plot)| plot.gestures.iter().map(move |g| (plot, g)))
                .filter_map(|(plot, g)| {
                    let rect = Self::region_on(doc, g, plot)?;
                    let brush = g.pick.as_ref()?.source.brush.as_ref();
                    Some((rect, RegionStyle::of(brush, mode)))
                })
                .collect();
            doc.region_ink = standing
                .iter()
                .filter_map(|(r, _)| {
                    let page = page?;
                    Some(egui::Rect::from_min_max(
                        page.min + egui::vec2(r.x0 as f32, r.y0 as f32),
                        page.min + egui::vec2(r.x1 as f32, r.y1 as f32),
                    ))
                })
                .collect();
            if textured {
                for (at, (_, style)) in doc.region_ink.iter().zip(&standing) {
                    let clip = doc.hero_pane.unwrap_or(rect);
                    style.paint(
                        &ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())),
                        *at,
                    );
                }
            }

            // The one transient-gesture treatment: the overlay token group.
            // `drive_gestures` above has already taken a released drag, so the
            // rectangle is gone on the release frame rather than one frame
            // later — see the note at that take.
            // The brush rectangle, as one value: the page-local rect and the
            // page it is against, resolved once and then both recorded and
            // painted. Recorded on every frame a gesture is in progress and
            // painted only where there is a texture to paint over, which is
            // what lets a GPU-free test read the ink back — see
            // [`ChartDoc::gesture_ink`].
            let ink = self
                .drag
                .zip(page)
                .map(|(drag, page)| (page, drag_rect(&doc.composed.plots[drag.plot], drag)));
            doc.gesture_ink =
                ink.map(|(page, r)| crate::canvas::overlay_rect(page.min.to_vec2(), r));
            if textured {
                if let Some((page, r)) = ink {
                    let tokens = overlay_tokens(mode);
                    if let Some(clip) = doc.hero_pane {
                        ui.scope(|ui| {
                            ui.shrink_clip_rect(clip);
                            let mut painter = EguiOverlay::new(ui, page);
                            painter.fill_rect(r, Color::from_token(tokens.brush_fill));
                            painter.stroke_rect(r, Color::from_token(tokens.brush_border), 1.0);
                        });
                    } else {
                        let mut painter = EguiOverlay::new(ui, page);
                        painter.fill_rect(r, Color::from_token(tokens.brush_fill));
                        painter.stroke_rect(r, Color::from_token(tokens.brush_border), 1.0);
                    }
                } else if hovered && axis_hover.is_none() {
                    // The hover crosshair — the chart's own ink layer, matched
                    // to the raster's palette rather than the chrome's, and
                    // bounded by the plot the pointer is in. See
                    // `crosshair_segments`.
                    //
                    // Unconditional. It used to be armed by a *hover overlay*
                    // checkbox in the controls rail, which is gone: a control
                    // whose whole effect was to stop the chart answering the
                    // pointer is not a preference, and the first screen had it
                    // sitting unexplained beside the sliders.
                    if let Some((p, page)) = pointer.zip(page) {
                        if let Some(segments) = crosshair_segments(&doc.composed.plots, p) {
                            let focus = match mode {
                                Mode::Light => INK_LIGHT.focus,
                                Mode::Dark => INK_DARK.focus,
                            };
                            let stroke = Color::from_token_alpha(focus, 0.9);
                            let paint_crosshair = |ui: &mut egui::Ui| {
                                let mut painter = EguiOverlay::new(ui, page);
                                for (a, b) in segments {
                                    painter.line(a, b, stroke, 1.0);
                                }
                                painter.fill_circle(p, 3.0, stroke);
                            };
                            paint_crosshair(ui);
                        }
                    }
                    set_surface_cursor(ui.ctx(), SurfaceCursor::Grab);
                }
            }
        });

        // **The legend at a plot's right**, drawn from the same scales the
        // raster was composed against, into the band the plot gave up for it.
        // `legend_rect` is the hero's band, in window space.
        let mut rights: Vec<legend::DrawnLegend> = Vec::new();
        doc.legend_rect = doc.raster_rect.and_then(|raster| {
            let band = doc.composed.plots.get(HERO_PLOT)?.legend_right?;
            Some(egui::Rect::from_min_size(
                raster.min + egui::vec2(band.x as f32, band.y as f32),
                egui::vec2(band.width as f32, band.height as f32),
            ))
        });
        // A window with no device behind it paints no raster, and no legend
        // beside one. Its legends are still laid out, into an invisible `Ui`,
        // so what a pointer does on a legend is the same with a device and
        // without one.
        let unseen = (!textured)
            .then(|| ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()).invisible()));
        let mut pages: Vec<legend::DrawnLegend> = Vec::new();
        if let Some(raster) = doc.raster_rect {
            let into = unseen.as_ref().unwrap_or(ui);
            rights = legend::draw_right_legends(into, raster.min, &doc.composed);
            // The legends of plots that hold no mark, each in its own box.
            pages = legend::draw_page_legends(into, raster.min, &doc.composed);
        }

        // **The legend under its plot**, when the file puts it there. The layout
        // reserved the band out of the height this pane offered it, so the
        // raster above is already the height that is left; what this adds is
        // the room under the raster that the band stands in, and the legend
        // drawn into the layout's own rect.
        let mut belows: Vec<legend::DrawnLegend> = Vec::new();
        if let Some(raster) = doc.raster_rect {
            let overhang = legend::below_overhang(&doc.composed);
            if overhang > 0.0 {
                ui.allocate_exact_size(egui::vec2(raster.width(), overhang), egui::Sense::hover());
            }
            let into = unseen.as_ref().unwrap_or(ui);
            belows = legend::draw_below_legends(into, raster.min, &doc.composed, mode);
        }

        // **A click or a drag on a legend that names a selection.** The
        // legends are recorded as this frame drew them, each cut at what the
        // pane shows of it, and the pointer is read against that record, so a
        // row the pane hides takes no click.
        let shown = doc
            .hero_pane
            .map_or(ui.clip_rect(), |hero| hero.intersect(ui.clip_rect()));
        doc.legends_drawn = rights
            .iter()
            .chain(&pages)
            .chain(&belows)
            .cloned()
            .map(|drawn| drawn.within(shown))
            .collect();
        if self.drive_legends(doc, ui, shown, mode, textured) {
            cx.request_repaint();
        }

        // **The ring round the hero's legend while colour's list is open**, in
        // `borders.focus`, so the block the list is choosing for reads as the
        // list's. It is cut back at the plot's data area and drawn after both
        // placements, over the legend and clear of every mark. With no legend
        // there is no block, and nothing is drawn.
        if doc.colour_list_open {
            let hero = rights
                .iter()
                .chain(belows.iter())
                .find(|drawn| {
                    drawn.plot == Some(HERO_PLOT)
                        && drawn.legend.channel == brightfield_spec::vocab::LegendChannel::Color
                })
                .map(|drawn| drawn.rect);
            if let (Some(block), Some(plot), Some(raster)) =
                (hero, doc.composed.plots.get(HERO_PLOT), doc.raster_rect)
            {
                let area = plot.data_area();
                let data = egui::Rect::from_min_size(
                    raster.min + egui::vec2(area.x as f32, area.y as f32),
                    egui::vec2(area.width as f32, area.height as f32),
                );
                let ring_ink = chrome::colour(semantic(mode.is_dark()).borders.focus);
                // The ring is cut back at the pane's edge as it is at the data
                // area, so where the legend is the last thing in the pane the
                // ring's outer side lies on the edge and is still drawn. On the
                // canvas the clip spans the grid's view as well, so the edge is
                // the hero's own view.
                let pane = doc
                    .hero_pane
                    .map_or(ui.clip_rect(), |hero| hero.intersect(ui.clip_rect()));
                ui.painter().rect_stroke(
                    legend::ring_rect(block, data).intersect(pane),
                    0.0,
                    egui::Stroke::new(legend::RING_WIDTH, ring_ink),
                    egui::StrokeKind::Inside,
                );
            }
        }

        // **The hero's authoring axis chrome**: open-list bar, hover tint, hover
        // bar and action tooltip, all strictly outside the data area and quiet
        // whenever no shelf band is drawn.
        draw_axis_chrome(doc, ui, axis_hover, mode);

        // The readout, outside the horizontal so its own layer is placed
        // against the window rather than against the raster's row. Drawn
        // whether or not there is a device behind the document: it is egui
        // chrome, and a GPU-free window is exactly where it is read from.
        if let Some(readout) = doc.hover_readout.clone() {
            hover_readout(ui.ctx(), &readout, mode);
        }
    }
}

// ---------------------------------------------------------------------------
// The per-tile scale switch — chrome over the raster, state in the document.
// ---------------------------------------------------------------------------

/// The states the switch offers, in the order it draws them.
///
/// Declared as one array so the picker, the hit test and the readback cannot
/// disagree about what is on offer.
const SCALE_STATES: [ScaleType; 3] = [ScaleType::Linear, ScaleType::Log, ScaleType::Symlog];

/// What separates one state from the next, in the quietest ink the type ramp
/// has.
const SCALE_STATE_SEPARATOR: &str = "·";

/// The chart-kind id whose tiles carry a scale switch.
///
/// **One kind, on purpose.** The switch acts on a *binned* positional axis:
/// it re-cuts the bins in the transformed space, which is a thing to offer
/// where there are bins and nowhere else. The hero point map on the generated
/// dashboard binds two raw columns and bins neither, so it draws none —
/// `only_a_histogram_hero_carries_a_scale_switch_inside_its_own_box`.
const SWITCHABLE_TILE: brightfield_workbench::registry::ChartKindId =
    crate::chart_kinds::BINNED_HISTOGRAM;

/// The transform the picture on screen was composed against, on `axis`.
///
/// Read off the plot's own [`Scale`] rather than off the spec: the switch
/// reports the state of the *picture*, so a spec asking for a scale the
/// composition did not draw shows what was drawn. A band or a time axis has
/// no place on the switch's ladder and reads linear, which is the state a plot
/// with no `xScale` key has.
fn composed_scale_type(plot: &PlotHandle, axis: PlotAxis) -> ScaleType {
    let channel = match axis {
        PlotAxis::X => Channel::X,
        PlotAxis::Y => Channel::Y,
    };
    match plot.scales.get(channel) {
        Some(Scale::Log { .. }) => ScaleType::Log,
        Some(Scale::Symlog { .. }) => ScaleType::Symlog,
        Some(Scale::Pow { .. }) => ScaleType::Pow,
        _ => ScaleType::Linear,
    }
}

/// Which of the plot's positional axes carries `column`'s bins, or `None`
/// where neither does.
///
/// A binned histogram's binned axis is the one bound to the tile's own column;
/// the other carries the count. Answered from the composed plot's channel
/// columns rather than from the tile's declared shape, so a generator that
/// emitted the device transposed puts the switch on the transposed axis
/// instead of writing `xScale` at a `y` axis's bins.
pub(crate) fn binned_axis(plot: &PlotHandle, column: &str) -> Option<PlotAxis> {
    let matches = |channel: Option<&str>| {
        let Some(actual) = channel else {
            return false;
        };
        actual == column
            || brightfield_spec::transform::parse_struct_sql_path(actual)
                .is_some_and(|path| path.join(".") == column)
            || crate::representation::scale_expression_divisor(actual, column).is_some()
    };
    if matches(plot.x_column.as_deref()) {
        Some(PlotAxis::X)
    } else if matches(plot.y_column.as_deref()) {
        Some(PlotAxis::Y)
    } else {
        None
    }
}

/// The words the control offers on hover: what it is, and which tile's.
///
/// It names the column so the tooltip says which tile the control acts on,
/// which is also a readback that can tell a control aimed at the wrong plot
/// from one aimed at the right one.
/// `the_switch_names_its_own_column_in_its_hover_text` reads it.
fn scale_switch_hover(column: &str) -> String {
    format!("scale: {column}")
}

/// **One tile's claim on a switch**: which plot it is, the column it bins,
/// which positional axis carries those bins, and the transform the picture on
/// screen is currently drawn against.
///
/// The four travel together because they are one tile's answer, resolved once
/// per tile in [`draw_scale_switches`] and read once in [`draw_scale_switch`];
/// passed separately they were eight arguments to one function.
struct SwitchSubject<'a> {
    plot: usize,
    column: &'a str,
    axis: PlotAxis,
    active: ScaleType,
}

/// Tile geometry used to keep a head-corner control clear of both the plot's
/// heading and its frame.
#[derive(Clone, Copy)]
struct HeadBounds {
    tile: egui::Rect,
    title_box: Option<kurbo::Rect>,
    frame_top: f32,
}

impl HeadBounds {
    fn for_plot(tile: egui::Rect, plot: &PlotHandle) -> Self {
        Self {
            tile,
            title_box: plot.title_box,
            frame_top: tile.top() + plot.layout.plot_y_start() as f32,
        }
    }
}

/// Vertical top for a head-corner tile control (`scale` or `normalise`) whose
/// left edge would sit at `left` and height is `height`, or `None` when a long
/// or wrapped plot title forces the control below the heading and the top
/// margin above `frame_top` cannot hold it without overlapping the plot frame.
///
/// Sits at `tile.top() + inset` when the plot has no title or the title ends
/// clear of `left`, keeping short-titled and untitled tiles on one head row.
/// When a long or wrapped plot title reaches into the control's horizontal
/// span, drops below the title's measured ink box (`title_box.y1 + inset`) so
/// the control sits in the clear top margin above the plot frame rather than
/// painting over the heading.
fn head_control_top(
    bounds: HeadBounds,
    left: f32,
    height: f32,
    inset: f32,
    gap: f32,
) -> Option<f32> {
    let head = bounds.tile.top() + inset;
    let Some(title) = bounds.title_box else {
        return Some(head);
    };
    let title_right = bounds.tile.left() + title.x1 as f32;
    if left < title_right + gap * 2.0 {
        let dropped = bounds.tile.top() + title.y1 as f32 + inset;
        (dropped + height <= bounds.frame_top).then_some(dropped)
    } else {
        Some(head)
    }
}

/// **Draw one histogram tile's scale switch and return what it drew**, plus
/// the state the pointer picked on this frame.
///
/// The rects handed to the painter and to the hit test are the rects recorded,
/// out of one expression each — see [`ScaleSwitchDrawn`]. `clip` is the view
/// the tile's own pane painted in, so a tile scrolled below the fold neither
/// paints its control over the pane below nor answers a pointer there.
fn draw_scale_switch(
    ui: &mut egui::Ui,
    bounds: HeadBounds,
    clip: egui::Rect,
    subject: &SwitchSubject<'_>,
    mode: Mode,
) -> Option<(ScaleSwitchDrawn, Option<ScaleType>)> {
    let tile = bounds.tile;
    let SwitchSubject {
        plot,
        column,
        axis,
        active,
    } = *subject;
    let sem = semantic(mode.is_dark());
    let font = egui::FontId::proportional(typography::CHART_LABEL_SIZE);
    let gap = spacing::SPACE_2;
    let painter = ui.painter().with_clip_rect(clip);

    let width_of = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let labels: Vec<&str> = SCALE_STATES.iter().map(|s| s.wire_name()).collect();
    let separator = width_of(SCALE_STATE_SEPARATOR);
    let widths: Vec<f32> = labels.iter().map(|l| width_of(l)).collect();
    let total: f32 = widths.iter().sum::<f32>()
        + separator * (labels.len() as f32 - 1.0)
        + gap * (labels.len() as f32 - 1.0) * 2.0;
    let height = control::HEIGHT_XS;

    // The head of the tile's own box, at its trailing end — the corner a
    // long-tailed histogram leaves empty. A tile with no room for the control
    // draws no control rather than drawing one over its neighbour, and
    // `only_a_histogram_hero_carries_a_scale_switch_inside_its_own_box`
    // reddens if the hero ever gets that small.
    let inset = spacing::SPACE_2;
    let left = tile.right() - inset - total;
    let top = head_control_top(bounds, left, height, inset, gap)?;
    if left < tile.left() + inset || top + height + inset > tile.bottom() {
        return None;
    }
    let outer = egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(total, height));

    // The words the control offers on hover, on every one of its states: the
    // name belongs to the switch rather than to the state under the pointer,
    // and a reader crossing it wants to know what it is wherever they are.
    // The same `String` is recorded, so the two cannot drift.
    let hover = scale_switch_hover(column);
    let mut states = Vec::with_capacity(labels.len());
    let mut picked = None;
    let mut x = outer.left();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            painter.text(
                egui::pos2(x + gap + separator / 2.0, outer.center().y),
                egui::Align2::CENTER_CENTER,
                SCALE_STATE_SEPARATOR,
                font.clone(),
                chrome::colour(sem.text.placeholder),
            );
            x += gap * 2.0 + separator;
        }
        let seg =
            egui::Rect::from_min_size(egui::pos2(x, outer.top()), egui::vec2(widths[i], height));
        x += widths[i];
        let state = SCALE_STATES[i];
        let hit = seg.intersect(clip);
        let response = ui
            .interact(
                hit,
                egui::Id::new(("tile-scale-switch", plot, i)),
                egui::Sense::click(),
            )
            .on_hover_text(hover.clone());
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

    Some((
        ScaleSwitchDrawn {
            plot,
            column: column.to_owned(),
            axis,
            rect: outer,
            states,
            clip,
            active,
            hover,
        },
        picked,
    ))
}

/// The states the normalise control offers, in the order it draws them.
///
/// Declared as one array for the reason [`SCALE_STATES`] is: the picker, the
/// hit test and the readback read the same list.
const NORMALISE_STATES: [StackOffset; 2] = [StackOffset::None, StackOffset::Normalize];

/// The word the control puts on a state.
///
/// Not [`StackOffset::wire_name`]. That is the spelling the spec carries —
/// Observable Plot's `normalize`, kept as Plot spells it — and *none* is the
/// name of an absent offset rather than a reading a bar can have. What the two
/// states mean on a grouped histogram is that a bar stands for a count or for a
/// share, so that is what the control says.
fn normalise_state_label(state: StackOffset) -> &'static str {
    match state {
        StackOffset::None => "count",
        StackOffset::Normalize => "share",
    }
}

/// The words the normalise control offers on hover: what it is, and which
/// tile's.
///
/// It names the column the bins are SPLIT by, not the column they are cut on,
/// because that is the column the control changes the reading of — and because
/// the scale switch beside it already names the other one, so a page carrying
/// both offers two different sentences rather than the same one twice.
fn normalise_hover(group: &str) -> String {
    format!("normalise: {group}")
}

/// **Draw one grouped histogram's normalise control and return what it drew**,
/// plus the state the pointer picked on this frame.
///
/// The chrome is the scale switch's — the same font, the same gap, the same
/// separator, the same small-face height — because there is one kind of tile
/// control and this is it wearing a different pair of words. `scale_rect` is
/// the scale switch's rect on a tile that carries one; when both sit on the
/// same row this control ends to its left, otherwise at the tile's own
/// trailing inset.
///
/// `None` when the tile has no room for it, which is the same refusal
/// [`draw_scale_switch`] makes and for the same reason: a control drawn over
/// the neighbouring tile is worse than no control.
fn draw_normalise_switch(
    ui: &mut egui::Ui,
    bounds: HeadBounds,
    clip: egui::Rect,
    scale_rect: Option<egui::Rect>,
    subject: (usize, &str, StackOffset),
    mode: Mode,
) -> Option<(NormaliseSwitchDrawn, Option<StackOffset>)> {
    let tile = bounds.tile;
    let (plot, group, active) = subject;
    let sem = semantic(mode.is_dark());
    let font = egui::FontId::proportional(typography::CHART_LABEL_SIZE);
    let gap = spacing::SPACE_2;
    let painter = ui.painter().with_clip_rect(clip);

    let width_of = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let labels: Vec<&str> = NORMALISE_STATES
        .iter()
        .map(|s| normalise_state_label(*s))
        .collect();
    let separator = width_of(SCALE_STATE_SEPARATOR);
    let widths: Vec<f32> = labels.iter().map(|l| width_of(l)).collect();
    let total: f32 = widths.iter().sum::<f32>()
        + separator * (labels.len() as f32 - 1.0)
        + gap * (labels.len() as f32 - 1.0) * 2.0;
    let height = control::HEIGHT_XS;

    let inset = spacing::SPACE_2;
    let head_top = tile.top() + inset;
    let head_right = scale_rect.map_or(tile.right() - inset, |s| s.left() - gap * 2.0);
    let top = head_control_top(bounds, head_right - total, height, inset, gap)?;
    let right = if top > head_top {
        // Dropped below the title: align to the tile's trailing edge unless
        // the scale switch also dropped onto this same row.
        scale_rect
            .filter(|s| (s.top() - top).abs() < 1.0)
            .map_or(tile.right() - inset, |s| s.left() - gap * 2.0)
    } else {
        head_right
    };
    if right - total < tile.left() + inset || top + height + inset > tile.bottom() {
        return None;
    }
    let outer =
        egui::Rect::from_min_size(egui::pos2(right - total, top), egui::vec2(total, height));

    let hover = normalise_hover(group);
    let mut states = Vec::with_capacity(labels.len());
    let mut picked = None;
    let mut x = outer.left();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            painter.text(
                egui::pos2(x + gap + separator / 2.0, outer.center().y),
                egui::Align2::CENTER_CENTER,
                SCALE_STATE_SEPARATOR,
                font.clone(),
                chrome::colour(sem.text.placeholder),
            );
            x += gap * 2.0 + separator;
        }
        let seg =
            egui::Rect::from_min_size(egui::pos2(x, outer.top()), egui::vec2(widths[i], height));
        x += widths[i];
        let state = NORMALISE_STATES[i];
        let hit = seg.intersect(clip);
        let response = ui
            .interact(
                hit,
                egui::Id::new(("tile-normalise-switch", plot, i)),
                egui::Sense::click(),
            )
            .on_hover_text(hover.clone());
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

    Some((
        NormaliseSwitchDrawn {
            plot,
            group: group.to_owned(),
            rect: outer,
            states,
            clip,
            active,
            hover,
        },
        picked,
    ))
}

/// The pane clip rect a plot's overlay switch paints into: the hero pane, or
/// `laid` on a page drawn in one view.
fn plot_switch_clip(doc: &ChartDoc, laid: egui::Rect) -> egui::Rect {
    doc.hero_pane.unwrap_or(laid)
}

/// **Every grouped histogram's normalise control on this page**, drawn and
/// recorded, with the pick the pointer made on this frame.
///
/// The offer is read off [`PlotHandle::group_column`], which the composition
/// writes from the mark's own channel map — so the control appears exactly
/// where a stack was drawn, and nowhere a stack was not.
/// `a_histogram_hero_with_no_colour_group_draws_no_normalise_control` holds
/// that half: a histogram hero with no colour group draws its scale switch
/// and no normalise control.
///
/// `switches` is the scale-switch record this frame has already written, and
/// it decides only where this control ENDS: beside the switch on a tile that
/// carries one, at the tile's own trailing inset on a tile that does not.
fn draw_normalise_switches(
    doc: &ChartDoc,
    ui: &mut egui::Ui,
    page: egui::Rect,
    mode: Mode,
    switches: &[ScaleSwitchDrawn],
) -> (Vec<NormaliseSwitchDrawn>, Option<(usize, StackOffset)>) {
    let laid = ui.clip_rect();
    let mut drawn = Vec::new();
    let mut pick = None;
    for (i, plot) in doc.composed.plots.iter().enumerate() {
        let Some(group) = plot.group_column.as_deref() else {
            continue;
        };
        let clip = plot_switch_clip(doc, laid);
        let bounds = HeadBounds::for_plot(doc.plot_window_rect_at(page, plot), plot);
        let scale_rect = switches.iter().find(|s| s.plot == i).map(|s| s.rect);
        let Some((record, picked)) = draw_normalise_switch(
            ui,
            bounds,
            clip,
            scale_rect,
            (i, plot.column_label(group), plot.stack_offset),
            mode,
        ) else {
            continue;
        };
        if let Some(state) = picked {
            pick = Some((i, state));
        }
        drawn.push(record);
    }
    (drawn, pick)
}

/// The states the regions switch offers, on and then off, in the order it
/// draws them.
const REGIONS_STATES: [bool; 2] = [true, false];

/// The words the regions switch puts on a state: the feature's own name with
/// `on` for on, so the switch says what it is without a hover, and `off`, the
/// word the spec carries, for off.
///
/// On is `regions on` and not `regions` alone, because the pair then read as
/// one phrase: a switch whose regions were on and drawn said `regions · off`,
/// which a reader took for the state.
fn regions_state_label(on: bool) -> &'static str {
    if on {
        "regions on"
    } else {
        "off"
    }
}

/// The words the regions switch offers on hover, naming the plot's two columns
/// so two plots' switches on one page read differently.
fn regions_hover(plot: &PlotHandle) -> String {
    match (plot.x_column.as_deref(), plot.y_column.as_deref()) {
        (Some(x), Some(y)) => {
            let (x, y) = (plot.column_label(x), plot.column_label(y));
            format!("regions: {x} by {y}")
        }
        _ => "regions".to_string(),
    }
}

/// **Draw one plot's regions switch and return what it drew**, plus the state
/// the pointer picked on this frame.
///
/// The words are the scale switch's chrome, one kind of control wearing its
/// own pair of words, but the switch sits at the tile's bottom-right, in the
/// row the x axis's title is written in, below the tick labels, rather than
/// in the tile's head: the head is where a plot's title is written, and a
/// long title runs the width of the tile, so a switch there was painted over
/// it. The plot's data area stays free of chrome, as the first screen's map
/// has always kept it. `row` is that row: its top, below the frame and the
/// tick labels, and the x title's box when the axis has one. `floor` is the
/// lowest the switch may reach: the tile's bottom, or the top of the notice
/// band a sampled plot paints across its foot. `None` when the row has no room
/// for the switch clear of the title and above the floor.
fn draw_regions_switch(
    ui: &mut egui::Ui,
    tile: egui::Rect,
    row: (f32, Option<egui::Rect>),
    floor: f32,
    clip: egui::Rect,
    subject: (usize, String, bool),
    mode: Mode,
) -> Option<(RegionsSwitchDrawn, Option<bool>)> {
    let (plot, hover, active) = subject;
    let sem = semantic(mode.is_dark());
    let font = egui::FontId::proportional(typography::CHART_LABEL_SIZE);
    let gap = spacing::SPACE_2;
    let painter = ui.painter().with_clip_rect(clip);

    let width_of = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let labels: Vec<&str> = REGIONS_STATES
        .iter()
        .map(|s| regions_state_label(*s))
        .collect();
    let separator = width_of(SCALE_STATE_SEPARATOR);
    let widths: Vec<f32> = labels.iter().map(|l| width_of(l)).collect();
    let total: f32 = widths.iter().sum::<f32>()
        + separator * (labels.len() as f32 - 1.0)
        + gap * (labels.len() as f32 - 1.0) * 2.0;
    let height = control::HEIGHT_XS;

    let inset = spacing::SPACE_2;
    let (below, title) = row;
    // Level with the x title when there is one, and never above the row's top.
    let top = title.map_or(below + spacing::SPACE_1, |t| {
        (t.center().y - height / 2.0).max(below)
    });
    // The press gate in `drive_gestures` reads this rect, so a press on the
    // words is a press on chrome and starts no brush underneath.
    let outer = egui::Rect::from_min_size(
        egui::pos2(tile.right() - inset - total, top),
        egui::vec2(total, height),
    );
    let clear_of_title = title.is_none_or(|t| outer.left() >= t.right() + gap * 2.0);
    if outer.left() < tile.left() + inset || outer.bottom() > floor || !clear_of_title {
        return None;
    }

    let mut states = Vec::with_capacity(labels.len());
    let mut picked = None;
    let mut x = outer.left();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            painter.text(
                egui::pos2(x + gap + separator / 2.0, outer.center().y),
                egui::Align2::CENTER_CENTER,
                SCALE_STATE_SEPARATOR,
                font.clone(),
                chrome::colour(sem.text.placeholder),
            );
            x += gap * 2.0 + separator;
        }
        let seg =
            egui::Rect::from_min_size(egui::pos2(x, outer.top()), egui::vec2(widths[i], height));
        x += widths[i];
        let state = REGIONS_STATES[i];
        let hit = seg.intersect(clip);
        let response = ui
            .interact(
                hit,
                egui::Id::new(("tile-regions-switch", plot, i)),
                egui::Sense::click(),
            )
            .on_hover_text(hover.clone());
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

    Some((
        RegionsSwitchDrawn {
            plot,
            rect: outer,
            states,
            clip,
            active,
            hover,
        },
        picked,
    ))
}

/// **Every regions switch on this page**, drawn and recorded, with the pick
/// the pointer made on this frame.
///
/// Offered on each plot [`crate::regions::offers_regions_switch`] names: one
/// whose regions could be drawn at the extent it is drawn at, whether they are
/// on or off now. A document with no live session behind it draws none, as it
/// has no spec to write the choice into. Each sits at its tile's foot, so it
/// never meets the scale switch or the normalise control, which sit in the
/// tile's head. A plot drawing a count of rows past the end of its x axis at
/// the right writes that count in the switch's corner, and draws no switch.
fn draw_regions_switches(
    doc: &ChartDoc,
    ui: &mut egui::Ui,
    page: egui::Rect,
    mode: Mode,
) -> (Vec<RegionsSwitchDrawn>, Option<(usize, bool)>) {
    let Some(live) = doc.live_dashboard() else {
        return (Vec::new(), None);
    };
    let laid = ui.clip_rect();
    let mut drawn = Vec::new();
    let mut pick = None;
    for (i, plot) in doc.composed.plots.iter().enumerate() {
        if !live.offers_regions_switch(plot) {
            continue;
        }
        let clip = plot_switch_clip(doc, laid);
        let tile = doc.plot_window_rect_at(page, plot);
        // A count of rows past the end of x drawn at the right is written at
        // the right of this row, where the switch would sit; one at the left
        // leaves the corner free. The low end is at the right on an axis that
        // runs from high to low, as `render_rows_past` draws it.
        let at_right = plot.scales.get(Channel::X).map_or(0, |scale| {
            if scale.range_start() <= scale.range_end() {
                plot.rows_past.x.high
            } else {
                plot.rows_past.x.low
            }
        });
        if at_right > 0 {
            continue;
        }
        // The axes report their parts in the plot's own pixels from its
        // top-left corner, which is where the tile's rect starts.
        let placed = |r: kurbo::Rect| {
            egui::Rect::from_min_max(
                tile.min + egui::vec2(r.x0 as f32, r.y0 as f32),
                tile.min + egui::vec2(r.x1 as f32, r.y1 as f32),
            )
        };
        // Below the tick labels the axis reports, or, on a map, which reports
        // none, below its graticule labels, which sit where tick labels do.
        let labels_bottom =
            tile.top() + brightfield_render::axis::x_tick_labels_bottom(&plot.layout) as f32;
        let x_axis = plot.axes.x;
        let below = x_axis
            .iter()
            .flat_map(|axis| axis.labels.into_iter().chain([axis.line]))
            .map(|r| placed(r).bottom())
            .fold(labels_bottom, f32::max);
        let title = x_axis.and_then(|axis| axis.title).map(placed);
        // A sampled plot paints its notice band across the tile's foot, below
        // the tick labels and any x title, so the switch stops at its top.
        let floor = if plot.sample.is_some() {
            let band = brightfield_render::sample_notice::NOTICE_BAND;
            tile.bottom()
                .min(tile.top() + (plot.layout.height - band) as f32)
        } else {
            tile.bottom()
        };
        let active = !crate::regions::regions_switched_off(live.spec(), &plot.path);
        let subject = (i, regions_hover(plot), active);
        let Some((record, picked)) =
            draw_regions_switch(ui, tile, (below, title), floor, clip, subject, mode)
        else {
            continue;
        };
        if let Some(state) = picked {
            pick = Some((i, state));
        }
        drawn.push(record);
    }
    (drawn, pick)
}

/// **The note under each keyed map on this page**, written and recorded: how
/// many of its table's rows matched no shape, and the values they hold
/// ([`crate::pipeline::ShapeLayer::unmatched_note`]). A map whose rows all
/// matched has none.
///
/// Written in the tile's foot, below the map, in the chart's label type and
/// the muted ink, at the left, where it never meets the regions switch at the
/// right. Cut short with an ellipsis where the tile is narrower than the
/// words.
fn draw_unmatched_notes(
    doc: &ChartDoc,
    ui: &egui::Ui,
    page: egui::Rect,
    mode: Mode,
) -> Vec<UnmatchedNoteDrawn> {
    let sem = semantic(mode.is_dark());
    let font = egui::FontId::proportional(typography::CHART_LABEL_SIZE);
    let clip = doc.hero_pane.unwrap_or_else(|| ui.clip_rect());
    let inset = spacing::SPACE_2;
    let mut drawn = Vec::new();
    for (i, plot) in doc.composed.plots.iter().enumerate() {
        let Some(text) = plot.shapes.as_ref().and_then(|s| s.unmatched_note()) else {
            continue;
        };
        let tile = crate::app::plot_window_rect(page, plot);
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.clone(),
            font.clone(),
            chrome::colour(sem.text.muted),
        );
        job.wrap =
            egui::text::TextWrapping::truncate_at_width((tile.width() - inset * 2.0).max(0.0));
        let painter = ui.painter().with_clip_rect(clip);
        let galley = painter.layout_job(job);
        let at = egui::pos2(
            tile.left() + inset,
            tile.bottom() - spacing::SPACE_1 - galley.size().y,
        );
        let rect = egui::Rect::from_min_size(at, galley.size());
        painter.galley(at, galley, chrome::colour(sem.text.muted));
        drawn.push(UnmatchedNoteDrawn {
            plot: i,
            rect,
            text,
        });
    }
    drawn
}

/// **Every histogram tile's switch on this page**, drawn and recorded, with
/// the pick the pointer made on this frame.
///
/// The tiles are read off [`ChartDoc::tile_columns`] rather than off the
/// channel expressions: that list is one entry per plot, in the order the
/// composition places its plots, and it carries the chart kind the generator
/// chose. A document the generator did not name — an authored spec, a
/// capture, a shipped start — has an empty list and draws no switch, which
/// `an_authored_binned_histogram_draws_no_scale_switch` holds over a spec
/// that draws the same binned device a tile does.
fn draw_scale_switches(
    doc: &ChartDoc,
    ui: &mut egui::Ui,
    page: egui::Rect,
    mode: Mode,
) -> (Vec<ScaleSwitchDrawn>, Option<(usize, PlotAxis, ScaleType)>) {
    let laid = ui.clip_rect();
    let mut drawn = Vec::new();
    let mut pick = None;
    for (i, facts) in doc.tile_columns().iter().enumerate() {
        if facts.tile.as_deref() != Some(SWITCHABLE_TILE.as_str()) {
            continue;
        }
        // A skipped tile is a zero-sized stub: nothing is drawn there, so
        // no switch is either.
        let Some(plot) = doc
            .composed
            .plots
            .get(i)
            .filter(|plot| plot.rect.width > 0.0 && plot.rect.height > 0.0)
        else {
            continue;
        };
        let Some(axis) = binned_axis(plot, &facts.column) else {
            continue;
        };
        let clip = plot_switch_clip(doc, laid);
        let bounds = HeadBounds::for_plot(doc.plot_window_rect_at(page, plot), plot);
        let subject = SwitchSubject {
            plot: i,
            column: &facts.column,
            axis,
            active: composed_scale_type(plot, axis),
        };
        let Some((record, picked)) = draw_scale_switch(ui, bounds, clip, &subject, mode) else {
            continue;
        };
        if let Some(state) = picked {
            pick = Some((i, axis, state));
        }
        drawn.push(record);
    }
    (drawn, pick)
}

// ---------------------------------------------------------------------------
// Gesture geometry — pure, and unit-tested as such.
// ---------------------------------------------------------------------------

/// The index of the plot whose placed rect contains `p` (raster-local
/// logical pixels), if any.
pub(crate) fn plot_at(plots: &[PlotHandle], p: kurbo::Point) -> Option<usize> {
    plots.iter().position(|plot| {
        plot.rect.width > 0.0
            && plot.rect.height > 0.0
            && p.x >= plot.rect.x
            && p.x <= plot.rect.x + plot.rect.width
            && p.y >= plot.rect.y
            && p.y <= plot.rect.y + plot.rect.height
    })
}

/// The two segments a hover crosshair draws at `p` (raster-local logical
/// pixels): the vertical one first, then the horizontal one. Each spans the
/// placed rect of the plot **under the pointer** and stops there.
///
/// `None` when the pointer is over the raster but over no plot. A crosshair
/// reads out a position within a plot, so there is nothing to read out there.
///
/// A dashboard is one chart document rendered to one raster, so the plot rect
/// — not the raster — is the extent a reader can attribute a line to.
fn crosshair_segments(
    plots: &[PlotHandle],
    p: kurbo::Point,
) -> Option<[(kurbo::Point, kurbo::Point); 2]> {
    let rect = plots.get(plot_at(plots, p)?)?.rect;
    Some([
        (
            kurbo::Point::new(p.x, rect.y),
            kurbo::Point::new(p.x, rect.y + rect.height),
        ),
        (
            kurbo::Point::new(rect.x, p.y),
            kurbo::Point::new(rect.x + rect.width, p.y),
        ),
    ])
}

/// The brush rectangle a drag paints, clamped to its plot's data area and
/// axis-locked to the binding's brush kind (an x-interval sweeps the data
/// area's full height, a y-interval its full width). It is also the
/// rectangle a sweep commits (`resolve_gesture`), so the clause covers what
/// the ink covers and no more
/// (`a_sweep_past_a_zoomed_heros_edge_commits_only_what_is_in_view`).
///
/// The data area, not the allocation: the margins around it hold the tick
/// labels and the axis titles, and a rectangle spanning the allocation paints
/// over them. See [`PlotHandle::data_area`].
///
/// The two corners are [`Drag::corners`] — the press and the pointer for an
/// ordinary sweep, the committed rectangle displaced by the pointer's travel
/// for a move — so this reads identically for both and the axis lock applies
/// the same way to either: an x-interval's rectangle is the data area's full
/// height whether it was just swept or is being slid sideways.
///
/// The kind is the plot's brush, or its first gesture where it declares none.
fn drag_rect(plot: &PlotHandle, drag: Drag) -> brightfield_render::canvas_host::SurfaceRect {
    let kind = brush_of(plot).or(plot.gestures.first()).map(|g| g.kind);
    drag_rect_of(kind, plot, drag)
}

/// [`drag_rect`] for one of the plot's gestures.
fn drag_rect_of(
    kind: Option<BrushKind>,
    plot: &PlotHandle,
    drag: Drag,
) -> brightfield_render::canvas_host::SurfaceRect {
    use brightfield_render::canvas_host::SurfaceRect;
    let (a, b) = drag.corners();
    let (x0, x1) = min_max(a.x, b.x);
    let (y0, y1) = min_max(a.y, b.y);
    let area = plot.data_area();
    let (px0, px1) = (area.x, area.x + area.width);
    let (py0, py1) = (area.y, area.y + area.height);
    // The axis the kind locks spans the data area; a free one follows the
    // pointer. Both are then put inside the data area the same way.
    let (x0, x1) = match kind {
        Some(BrushKind::IntervalY | BrushKind::PointY) => (px0, px1),
        _ => (x0, x1),
    };
    let (y0, y1) = match kind {
        Some(BrushKind::IntervalX | BrushKind::PointX) => (py0, py1),
        _ => (y0, y1),
    };
    let (x0, x1) = within(x0, x1, px0, px1);
    let (y0, y1) = within(y0, y1, py0, py1);
    SurfaceRect::new(x0, y0, x1 - x0, y1 - y0)
}

/// The brush a sweep on `plot` draws, the first the file declares.
pub(crate) fn brush_of(plot: &PlotHandle) -> Option<&GestureBinding> {
    plot.gestures.iter().find(|g| {
        matches!(
            gesture_for(g.kind),
            GestureClass::Interval | GestureClass::Region
        )
    })
}

fn min_max(a: f64, b: f64) -> (f64, f64) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// The span `a..=b` (`a <= b`) put inside `lo..=hi`: both edges moved in, so a
/// span lying wholly past one edge collapses onto that edge rather than
/// keeping its position outside with no size, which the brush's one-pixel
/// border still draws as a line.
///
/// `min` and `max` rather than `f64::clamp`, which panics when `lo > hi`: a
/// plot the window placed smaller than its margins has an inverted data area,
/// and there the span collapses to the point `hi` instead of widening into a
/// band across the margins.
fn within(a: f64, b: f64, lo: f64, hi: f64) -> (f64, f64) {
    let a = a.max(lo).min(hi);
    (a, b.min(hi).max(a))
}

/// Whether raster-local point `p` falls inside `r`, its edges included — the
/// press-inside-the-committed-rectangle test the move gesture is gated on.
fn holds(r: kurbo::Rect, p: kurbo::Point) -> bool {
    p.x >= r.x0 && p.x <= r.x1 && p.y >= r.y0 && p.y <= r.y1
}

/// `r`'s two opposite corners, as [`Drag::move_from`] stores them.
fn surface_rect_corners(r: brightfield_render::canvas_host::SurfaceRect) -> kurbo::Rect {
    kurbo::Rect::new(r.x, r.y, r.x + r.width, r.y + r.height)
}

/// Resolve a finished drag to the interaction it means, or `None` when there
/// is no interaction to push (no channel column, a degenerate scale, or a
/// move the hand did not move).
///
/// - An **interval** sweep becomes [`SqlPredicate::Interval`] per swept axis
///   (both, `And`-ed, for `intervalXY`), bounds inverted through the plot's
///   displayed scales — the same clause whether the two corners are a fresh
///   sweep's or a moved committed rectangle's, since [`Drag::corners`] is
///   where that distinction already resolved.
/// - An interval **click** (no sweep) **on a plot with nothing committed**
///   retracts this plot's contribution — the click-clears convention. The
///   *same* click on a committed rectangle's own move — a press inside it
///   the hand did not carry anywhere — leaves the selection exactly as it
///   was: `None`, not a clear, because the press landed on a selection that
///   is still there to leave alone.
/// - An interval click **inside a drawn region** — `region`, the region's
///   [`SqlPredicate::Cells`], which the caller offers on an `intervalXY`
///   plot and on no other kind of brush — selects the region's rows in place
///   of whatever the plot held, and a click that would publish the clause already held clears
///   it, the point click's toggle below. A press on a committed rectangle
///   still leaves the rectangle alone.
/// - A click on a **shape** becomes the clause the caller read for the shape
///   under the pointer, offered as `region` on a plot whose binding is
///   [`BrushKind::Shape`], and a click on the sea publishes nothing
///   (`a_click_selects_every_spelling_of_the_country`). A
///   click that would publish the clause already held clears it, as a point
///   click does.
fn resolve_gesture(
    binding: &GestureBinding,
    plot: &PlotHandle,
    drag: Drag,
    held: Option<&SqlPredicate>,
    region: Option<SqlPredicate>,
) -> Option<Interaction> {
    let swept = drag.swept();
    match gesture_for(binding.kind) {
        GestureClass::Interval => {
            if !swept {
                if drag.move_from.is_some() {
                    return None;
                }
                return Some(match region {
                    Some(predicate) if held != Some(&predicate) => Interaction::Select {
                        name: binding.selection.clone(),
                        contributor: binding.contributor.clone(),
                        predicate,
                    },
                    _ => Interaction::ClearSelect {
                        name: binding.selection.clone(),
                        contributor: binding.contributor.clone(),
                    },
                });
            }
            // The rectangle the ink paints, so the clause is what the reader
            // sees covered: a sweep the hand carried past the plot's data
            // area, into the grid pane or off a zoomed plot's edge, stops at
            // that edge in the clause as it does on the screen.
            let inked = drag_rect_of(Some(binding.kind), plot, drag);
            // Ink with no width on an axis the brush sweeps covers no row:
            // a drag wholly past the data area's edge, in its margin, or a
            // level drag on a brush that sweeps both axes. A sweep then
            // commits nothing and leaves any standing brush as it was, and a
            // move leaves the brush where the press found it
            // (`a_gesture_with_no_width_on_a_swept_axis_commits_nothing`).
            let sweeps_x = !matches!(binding.kind, BrushKind::IntervalY);
            let sweeps_y = !matches!(binding.kind, BrushKind::IntervalX);
            if (sweeps_x && inked.width <= 0.0) || (sweeps_y && inked.height <= 0.0) {
                return None;
            }
            let a = kurbo::Point::new(inked.x, inked.y);
            let b = kurbo::Point::new(inked.x + inked.width, inked.y + inked.height);
            // A sweep's bounds are cut outward, so the clause covers the ink.
            // A move's rectangle is the stored clause's own, already on its
            // digits, shifted: cut to the nearest digit it keeps its width,
            // where an outward cut would widen the brush on every move.
            let cut = if drag.move_from.is_some() {
                Cut::Nearest
            } else {
                Cut::Outward
            };
            let predicate = interval_predicate(binding, plot, a, b, cut)?;
            Some(Interaction::Select {
                name: binding.selection.clone(),
                contributor: binding.contributor.clone(),
                predicate,
            })
        }
        GestureClass::Point => {
            if swept {
                return None;
            }
            let predicate = region?;
            // A click that would publish the clause this contributor is
            // already holding retracts it instead. That is Mosaic's toggle,
            // and it is what a reader who filtered by clicking reaches for
            // first — the gesture that applied the filter is the gesture they
            // try to take it off with. A click on a *different* member
            // replaces, as it did.
            //
            // Compared against the live session's own slot rather than
            // against a copy kept here, so a clause this plot's brush or the
            // legend replaced is seen rather than mirrored — the same read
            // `crossfilter`'s legend toggle makes for the same decision.
            if held == Some(&predicate) {
                return Some(Interaction::ClearSelect {
                    name: binding.selection.clone(),
                    contributor: binding.contributor.clone(),
                });
            }
            Some(Interaction::Select {
                name: binding.selection.clone(),
                contributor: binding.contributor.clone(),
                predicate,
            })
        }
        GestureClass::Rest | GestureClass::Region => None,
    }
}

/// `p`, a point on the page, in `plot`'s own pixels.
fn on_plot(plot: &PlotHandle, p: kurbo::Point) -> kurbo::Point {
    kurbo::Point::new(p.x - plot.rect.x, p.y - plot.rect.y)
}

/// `resolved` with its clears ahead of what it publishes. Under a `single`
/// selection a clear removes whichever clause stands, so one applied last would
/// take away what another interaction of the same gesture had just chosen.
fn clears_first(mut resolved: Vec<Interaction>) -> Vec<Interaction> {
    resolved.sort_by_key(|i| !matches!(i, Interaction::ClearSelect { .. }));
    resolved
}

/// What a click publishes from the element under it. `standing` is the clause it
/// adds to or takes from, and `adding` is whether Shift or Command was held.
/// See [`brightfield_model::toggle::after_click`]; a click that leaves nothing
/// chosen clears what stands.
fn resolve_click(
    binding: &GestureBinding,
    pick: &Pick,
    plot: &PlotHandle,
    drag: Drag,
    standing: Option<&SqlPredicate>,
    adding: bool,
) -> Option<Interaction> {
    if drag.swept() {
        return None;
    }
    let chosen = standing.map(|c| pick.chosen(c)).unwrap_or_default();
    let hit = pick.at(&plot.scales, on_plot(plot, drag.start));
    match brightfield_model::toggle::after_click(&chosen, hit.as_ref(), adding) {
        Some(tuples) => Some(Interaction::Select {
            name: binding.selection.clone(),
            contributor: binding.contributor.clone(),
            predicate: pick.clause(tuples),
        }),
        None => standing.map(|_| Interaction::ClearSelect {
            name: binding.selection.clone(),
            contributor: binding.contributor.clone(),
        }),
    }
}

/// The rectangle a region drag covers, in the plot's own pixels, and the clause
/// for the elements it touches. `None` for a drag outside the data area, such
/// as one along the tick labels, and for a mark whose rows lack a column the
/// region reads, which would otherwise keep no row anywhere.
fn region_clause(
    kind: BrushKind,
    pick: &Pick,
    plot: &PlotHandle,
    drag: Drag,
) -> Option<(kurbo::Rect, SqlPredicate)> {
    let inked = drag_rect_of(Some(kind), plot, drag);
    if inked.width <= 0.0 || inked.height <= 0.0 || !pick.is_readable() {
        return None;
    }
    let area = surface_rect_corners(inked) - kurbo::Vec2::new(plot.rect.x, plot.rect.y);
    let clause = pick.clause(pick.touching(&plot.scales, area));
    Some((area, clause))
}

/// What a released region publishes. A click off its rectangle clears it, and a
/// drag that touches the same elements as before, or covers none of the data
/// area, publishes nothing.
fn resolve_region(
    binding: &GestureBinding,
    pick: &Pick,
    plot: &PlotHandle,
    drag: Drag,
    held: Option<&SqlPredicate>,
) -> Option<Interaction> {
    let (name, contributor) = (binding.selection.clone(), binding.contributor.clone());
    if !drag.swept() {
        return (drag.move_from.is_none() && held.is_some())
            .then_some(Interaction::ClearSelect { name, contributor });
    }
    let (_, predicate) = region_clause(binding.kind, pick, plot, drag)?;
    (held != Some(&predicate)).then_some(Interaction::Select {
        name,
        contributor,
        predicate,
    })
}

/// Each nearest-row pick of the plots drawn, with the plot's index.
fn rests(doc: &ChartDoc) -> impl Iterator<Item = (usize, &PlotHandle, &GestureBinding, &Pick)> {
    doc.composed
        .plots
        .iter()
        .enumerate()
        .flat_map(|(i, plot)| plot.gestures.iter().map(move |g| (i, plot, g)))
        .filter(|(_, _, g)| gesture_for(g.kind) == GestureClass::Rest)
        .filter_map(|(i, plot, g)| Some((i, plot, g, g.pick.as_ref()?)))
}

/// What a pointer resting at `p` publishes: the row nearest it, for each nearest
/// pick of the plot it is on, where that is not what is held already. A row out
/// of reach clears a selection and leaves a plain value as it was.
fn rest_on(doc: &ChartDoc, p: kurbo::Point) -> Vec<Interaction> {
    let Some(under) = plot_at(&doc.composed.plots, p) else {
        return Vec::new();
    };
    rests(doc)
        .filter(|(i, ..)| *i == under)
        .filter_map(|(_, plot, binding, pick)| {
            let BrushKind::Nearest(along) = binding.kind else {
                return None;
            };
            let picked = pick.nearest(&plot.scales, along, on_plot(plot, p));
            let name = binding.selection.clone();
            if pick.source.to_value {
                let value = as_value(&picked?);
                return (doc.param_value(&name) != Some(&value))
                    .then_some(Interaction::SetParam { name, value });
            }
            let contributor = binding.contributor.clone();
            let held = doc.held_clause(&name, &contributor);
            match picked.map(|tuple| pick.clause(vec![tuple])) {
                Some(predicate) => {
                    (held.as_ref() != Some(&predicate)).then_some(Interaction::Select {
                        name,
                        contributor,
                        predicate,
                    })
                }
                None => held.map(|_| Interaction::ClearSelect { name, contributor }),
            }
        })
        .collect()
}

/// The clears for each nearest pick still held by a plot the pointer is not on.
/// A plain value has no clear and keeps what it was last set to.
fn rest_left(doc: &ChartDoc, pointer: Option<kurbo::Point>) -> Vec<Interaction> {
    let under = pointer.and_then(|p| plot_at(&doc.composed.plots, p));
    rests(doc)
        .filter(|(i, _, _, pick)| Some(*i) != under && !pick.source.to_value)
        .filter(|(_, _, g, _)| doc.held_clause(&g.selection, &g.contributor).is_some())
        .map(|(_, _, g, _)| Interaction::ClearSelect {
            name: g.selection.clone(),
            contributor: g.contributor.clone(),
        })
        .collect()
}

/// The structured interval clause(s) a sweep from `a` to `b` (raster-local)
/// means on this plot: per-axis `Interval`s, `And`-ed when the binding
/// sweeps both.
fn interval_predicate(
    binding: &GestureBinding,
    plot: &PlotHandle,
    a: kurbo::Point,
    b: kurbo::Point,
    cut: Cut,
) -> Option<SqlPredicate> {
    let mut clauses = Vec::new();
    if matches!(binding.kind, BrushKind::IntervalX | BrushKind::IntervalXY) {
        let field = binding.x_field.as_ref()?;
        clauses.push(axis_interval(
            field,
            binding.x_bound,
            plot,
            Channel::X,
            (a.x - plot.rect.x, b.x - plot.rect.x),
            cut,
        )?);
    }
    if matches!(binding.kind, BrushKind::IntervalY | BrushKind::IntervalXY) {
        let field = binding.y_field.as_ref()?;
        clauses.push(axis_interval(
            field,
            binding.y_bound,
            plot,
            Channel::Y,
            (a.y - plot.rect.y, b.y - plot.rect.y),
            cut,
        )?);
    }
    match clauses.len() {
        0 => None,
        1 => clauses.pop(),
        _ => Some(SqlPredicate::And(clauses)),
    }
}

/// One axis's structured interval: two plot-local pixels inverted through the
/// displayed scale, ordered into inclusive `[lo, hi]` bounds.
///
/// The clause names a column as a SQL **identifier** rather than by the
/// spelling the binding carries — see [`crate::sql_ident`], and
/// [`Pick::clause`] for the failure that made it matter. Both clause
/// producers on this path quote, because a file column named with a space is as
/// legal in an interval as in a point. A binned expression is not a name and is
/// not quoted: it is written in parentheses, as the histogram's query bins it.
///
/// # The second inversion a projected plot needs
///
/// A projected plot's axes are in the projection's planar units, so
/// `Scale::inverse_f64` hands back a `u` or a `v` — under Mercator a latitude of
/// 64° is a `v` of 1.47 — while the column this clause names holds degrees.
/// `projection` closes that gap through the per-axis inverse `axis` selects, and
/// is `None` for a cartesian plot, where there is no gap.
///
/// It is exact wherever it answers: `build_brushable_bindings` installs no
/// interval brush on a projection whose axes do not invert separately — held by
/// `an_interval_brush_is_not_installed_over_a_curved_projection` — so a conic or
/// an azimuthal does not arrive here. If one did, the inverse answers `None` and
/// this returns no clause, which is a brush that filters no rows rather than one
/// filtering on numbers nobody swept —
/// `a_brush_over_a_curved_projection_builds_no_clause` drives that case.
///
/// The inversion runs BEFORE the bounds are ordered, because `reflect-y`'s
/// inverse decreases: ordering first would name a `lo` above its `hi`.
///
/// # Bounds a reader can read
///
/// A map's data area is wider than the globe whenever the plot's shape is not
/// the projection's, so a sweep near a pole inverts to a latitude past 90°. A
/// geographic bound is held to the globe (latitude within ±90°, longitude
/// within -180° to 360°, which takes in both the ±180° and the 0° to 360°
/// conventions): no row holds a coordinate past it, so the rows selected are
/// the same and the clause no longer names a place that does not exist.
///
/// Each numeric bound is then cut to the digits one pixel can tell apart
/// ([`snap_to_pixel`]), as `cut` says. A fresh sweep cuts `lo` down and `hi`
/// up, so the clause covers the rows the ink covers and at most a pixel's
/// worth more (`a_bound_is_cut_outward_to_the_digits_a_pixel_tells_apart`).
/// A move cuts each bound to its nearest digit, which can leave it up to half
/// a pixel inside the ink, so the brush keeps its width however often it is
/// moved (`a_brush_moved_there_and_back_keeps_its_width_and_its_bounds`). The rounding happens here,
/// before the clause is stored, so the status band's readout is still the
/// string DuckDB runs, only without the sixteen digits no pointer chose.
fn axis_interval(
    field: &ChannelField,
    kind: AxisBound,
    plot: &PlotHandle,
    axis: Channel,
    (p0, p1): (f64, f64),
    cut: Cut,
) -> Option<SqlPredicate> {
    let scale = plot.scales.get(axis)?;
    let projection = plot.scales.projection();
    let globe = match (projection, axis) {
        (Some(Projection::Equirectangular | Projection::Mercator), Channel::Y) => {
            Some((-90.0, 90.0))
        }
        (Some(Projection::Equirectangular | Projection::Mercator), _) => Some((-180.0, 360.0)),
        _ => None,
    };
    let invert = |p: f64| {
        let v = scale.inverse_f64(p)?;
        let v = match (projection, axis) {
            (None, _) => Some(v),
            (Some(proj), Channel::Y) => proj.invert_lat(v),
            (Some(proj), _) => proj.invert_lon(v),
        }?;
        Some(globe.map_or(v, |(lo, hi)| v.clamp(lo, hi)))
    };
    let (v0, v1) = (invert(p0)?, invert(p1)?);
    let ((lo, lo_px), (hi, hi_px)) = if v0 <= v1 {
        ((v0, p0), (v1, p1))
    } else {
        ((v1, p1), (v0, p0))
    };
    // What one pixel spans in the column's units at each end: a log or a
    // Mercator axis spans a different amount at each.
    let pixel_at = |p: f64| match (invert(p - 0.5), invert(p + 0.5)) {
        (Some(a), Some(b)) => (b - a).abs(),
        _ => f64::NAN,
    };
    let bound = |v: f64, px: f64, toward: Toward| match (kind, scale) {
        (AxisBound::Time { zoned: true }, _) => ScalarValue::TimestampTzMicros(v.round() as i64),
        (AxisBound::Time { zoned: false }, _) | (_, Scale::Time { .. }) => {
            ScalarValue::TimestampMicros(v.round() as i64)
        }
        (AxisBound::Number, _) => ScalarValue::Float(snap_to_pixel(v, pixel_at(px), toward)),
    };
    let (down, up) = match cut {
        Cut::Outward => (Toward::Down, Toward::Up),
        Cut::Nearest => (Toward::Nearest, Toward::Nearest),
    };
    Some(SqlPredicate::Interval {
        column: field.clause(crate::sql_ident::quote),
        lo: bound(lo, lo_px, down),
        hi: bound(hi, hi_px, up),
        meta: None,
    })
}

/// How a brush's bounds are cut to a pixel's digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// A fresh sweep: the low bound down and the high bound up, so the clause
    /// covers every row the ink does.
    Outward,
    /// A committed brush moved: each bound to its nearest digit, so the brush
    /// keeps its width however often it is moved.
    Nearest,
}

/// Which way [`snap_to_pixel`] cuts one bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Toward {
    Down,
    Up,
    Nearest,
}

/// `v` cut to the decimal digits a pixel spanning `pixel` (in `v`'s units) can
/// tell apart, in the direction `toward` names: down or up moves it by less
/// than one pixel, nearest by at most half of one. The result is parsed from its
/// decimal spelling, so it prints as those digits and no float noise after
/// them (`117.6`, not `117.60000000000001`). `v` is returned as it was when
/// `pixel` is not a finite, positive span.
pub(crate) fn snap_to_pixel(v: f64, pixel: f64, toward: Toward) -> f64 {
    if !(v.is_finite() && pixel.is_finite() && pixel > 0.0) {
        return v;
    }
    // The fewest digits whose last place is no wider than a pixel. Held under
    // f64's own precision, past which there is nothing left to cut.
    // The log of a power of ten can land a hair past its integer, which would
    // ask for one digit more than the pixel tells apart.
    let digits = ((-pixel.log10() - 1e-9).ceil() as i32).min(15);
    let scaled = v * 10f64.powi(digits);
    if !scaled.is_finite() {
        return v;
    }
    // A bound already on a digit, give or take the inversion's float noise,
    // stays on it rather than stepping a whole place outward. `+ 0.0` turns a
    // `-0` into `0`, so a bound at zero does not print as `-0`.
    let near = scaled.round();
    let whole = if (scaled - near).abs() < 1e-6 {
        near
    } else {
        match toward {
            Toward::Down => scaled.floor(),
            Toward::Up => scaled.ceil(),
            Toward::Nearest => near,
        }
    } + 0.0;
    format!("{whole}e{}", -digits).parse().unwrap_or(v)
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_readout_never_names_a_column_by_an_expressions_text() {
        let shown: crate::data_grid::Shown = [
            (
                "revenue".to_string(),
                crate::representation::Representation::default(),
            ),
            (
                "price".to_string(),
                crate::representation::Representation::default(),
            ),
        ]
        .into_iter()
        .collect();
        let layer = HoverLayer {
            mark: 0,
            channels: Vec::new(),
            tooltip_channels: Vec::new(),
            labels: Vec::new(),
            tick_formats: brightfield_spec::layout::TickFormats::default(),
            kind: HoverKind::Rows,
        };
        assert_eq!(
            hover_line(&shown, &layer, None, "\"revenue\" / 1e9", "2.4"),
            "revenue: 2.4"
        );
        assert_eq!(hover_line(&shown, &layer, None, "other", "x"), "other: x");
        assert_eq!(
            hover_line(&shown, &layer, None, "\"revenue\" / \"price\"", "2"),
            "\"revenue\" / \"price\": 2"
        );
    }

    use brightfield_render::layout::ChartLayout;
    use brightfield_render::scale::ScaleSet;
    use brightfield_spec::analysis::ComponentPath;
    use brightfield_spec::layout::Rect;

    fn linear(range: (f64, f64), domain: (f64, f64)) -> Scale {
        Scale::Linear {
            domain_min: domain.0,
            domain_max: domain.1,
            range_start: range.0,
            range_end: range.1,
            tuning: Default::default(),
        }
    }

    fn plot(scales: ScaleSet, kind: BrushKind) -> PlotHandle {
        PlotHandle {
            path: "root".to_string(),
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            scales,
            layout: ChartLayout::new(100.0, 100.0),
            marks: vec![MarkKind::Dot],
            gestures: vec![GestureBinding {
                selection: "brush".to_string(),
                contributor: ComponentPath("root".to_string()),
                kind,
                x_field: Some(ChannelField::Column("x".to_string())),
                y_field: Some(ChannelField::Column("y".to_string())),
                x_bound: AxisBound::Number,
                y_bound: AxisBound::Number,
                pick: None,
            }],
            pan_zoom: Vec::new(),
            x_column: Some("x".to_string()),
            y_column: Some("y".to_string()),
            group_column: None,
            fill_column: None,
            column_labels: Vec::new(),
            stack_offset: StackOffset::None,
            sample: None,
            rows_past: brightfield_render::past_ends::PastEnds::default(),
            hover: Some(HoverLayer {
                mark: 0,
                channels: vec![(Channel::X, "x".to_string()), (Channel::Y, "y".to_string())],
                tooltip_channels: Vec::new(),
                labels: Vec::new(),
                tick_formats: brightfield_spec::layout::TickFormats::default(),
                kind: HoverKind::Rows,
            }),
            undrawn_splits: Vec::new(),
            shapes: None,
            navigated_empty: false,
            committed_rect: None,
            legend_declared: false,
            legend_label: brightfield_spec::layout::AxisTitle::Derive,
            legend_below: None,
            legend_right: None,
            legends: crate::legend::PlotLegends::default(),
            axes: brightfield_render::axis::PlotAxes::default(),
            title_box: None,
            y_tick_label_boxes: Vec::new(),
            bar_label_boxes: Vec::new(),
        }
    }

    /// The wave constraint in one assertion: a sweep resolves to the
    /// STRUCTURED interval clause — column, typed bounds — not a flattened
    /// string, and it renders exactly the SQL its hand-written form would.
    #[test]
    fn an_x_sweep_resolves_to_a_structured_interval_clause() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        let plot = plot(scales, BrushKind::IntervalX);
        let binding = plot.gestures[0].clone();
        let predicate = interval_predicate(
            &binding,
            &plot,
            kurbo::Point::new(20.0, 5.0),
            kurbo::Point::new(80.0, 60.0),
            Cut::Outward,
        )
        .expect("a sweep inverts");
        let SqlPredicate::Interval { column, lo, hi, .. } = &predicate else {
            panic!("expected the structured Interval variant, got {predicate:?}");
        };
        assert_eq!(
            column, "\"x\"",
            "the clause names the column as an identifier"
        );
        assert_eq!(*lo, ScalarValue::Float(2.0));
        assert_eq!(*hi, ScalarValue::Float(8.0));
        // The structured clause renders byte-identically to the string form.
        assert_eq!(predicate.to_string(), "(\"x\" >= 2 AND \"x\" <= 8)");
    }

    /// A reversed drag still yields ordered inclusive bounds.
    #[test]
    fn a_right_to_left_sweep_orders_its_bounds() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        let plot = plot(scales, BrushKind::IntervalX);
        let binding = plot.gestures[0].clone();
        let SqlPredicate::Interval { lo, hi, .. } = interval_predicate(
            &binding,
            &plot,
            kurbo::Point::new(80.0, 0.0),
            kurbo::Point::new(20.0, 0.0),
            Cut::Outward,
        )
        .expect("inverts") else {
            panic!("structured clause");
        };
        assert_eq!(lo, ScalarValue::Float(2.0));
        assert_eq!(hi, ScalarValue::Float(8.0));
    }

    /// A 2D sweep is one `And` of two structured intervals — the y axis
    /// inverted through the y scale's flipped pixel range.
    #[test]
    fn an_xy_sweep_ands_two_intervals() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        // y pixel range runs top-down: pixel 0 is the domain max.
        scales.insert(Channel::Y, linear((100.0, 0.0), (0.0, 50.0)));
        let plot = plot(scales, BrushKind::IntervalXY);
        let binding = plot.gestures[0].clone();
        let predicate = interval_predicate(
            &binding,
            &plot,
            kurbo::Point::new(10.0, 10.0),
            kurbo::Point::new(90.0, 90.0),
            Cut::Outward,
        )
        .expect("inverts");
        let SqlPredicate::And(clauses) = &predicate else {
            panic!("an XY sweep is a conjunction, got {predicate:?}");
        };
        assert_eq!(clauses.len(), 2);
        let SqlPredicate::Interval { column, lo, hi, .. } = &clauses[1] else {
            panic!("y clause is structured");
        };
        assert_eq!(column, "\"y\"");
        // Pixels 10 and 90 on a flipped 100→0 range are domain 45 and 5.
        let (ScalarValue::Float(lo), ScalarValue::Float(hi)) = (lo, hi) else {
            panic!("linear bounds are floats");
        };
        assert!((lo - 5.0).abs() < 1e-9, "lo inverted to {lo}");
        assert!((hi - 45.0).abs() < 1e-9, "hi inverted to {hi}");
    }

    /// **A brush over a PROJECTED plot names degrees, not planar units.**
    ///
    /// The plot's axes are in the projection's units — under Mercator a latitude
    /// of 60° is a `v` of about 1.317 — while the column the clause names holds
    /// degrees. Without the second inversion the filter reads
    /// `latitude BETWEEN 0.55 AND 1.32`, which selects a band around the equator
    /// and looks exactly like a brush that worked.
    ///
    /// The expected numbers come from the Gudermannian written out here,
    /// `2·atan(e^v) − π/2`, not from `Projection::invert_lat`.
    #[test]
    fn a_brush_over_a_projected_plot_names_degrees_not_planar_units() {
        let gudermannian =
            |v: f64| (2.0 * v.exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
        // The y axis spans Mercator's `v` for 0°..70°N over 100 pixels, top-down.
        let v_top = (std::f64::consts::FRAC_PI_2 / 2.0 + 70.0_f64.to_radians() / 2.0)
            .tan()
            .ln();
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        scales.insert(Channel::Y, linear((100.0, 0.0), (0.0, v_top)));
        scales.set_projection(Projection::Mercator, None);
        let plot = plot(scales, BrushKind::IntervalY);
        let binding = plot.gestures[0].clone();
        let SqlPredicate::Interval { lo, hi, .. } = interval_predicate(
            &binding,
            &plot,
            kurbo::Point::new(0.0, 20.0),
            kurbo::Point::new(0.0, 80.0),
            Cut::Outward,
        )
        .expect("a sweep over a separable projection inverts") else {
            panic!("structured clause");
        };
        let (ScalarValue::Float(lo), ScalarValue::Float(hi)) = (lo, hi) else {
            panic!("linear bounds are floats");
        };
        // Pixels 80 and 20 on a flipped 100→0 range are `v = 0.2·v_top` and
        // `v = 0.8·v_top`; through the Gudermannian those are latitudes.
        // Each bound is cut to a pixel's digits, outward, so it lies within one
        // pixel's worth of latitude outside the exact one (under a degree here).
        let (want_lo, want_hi) = (gudermannian(0.2 * v_top), gudermannian(0.8 * v_top));
        assert!(
            lo <= want_lo && want_lo - lo < 1.0 && hi >= want_hi && hi - want_hi < 1.0,
            "the clause must name latitudes [{want_lo}, {want_hi}]; got [{lo}, {hi}]"
        );
        // And the control that makes this a real inversion rather than a
        // coincidence: the raw planar bounds are an order of magnitude smaller,
        // so a clause that skipped the inverse could not pass the assertion above.
        assert!(
            hi > 4.0 * (0.8 * v_top),
            "the planar `v` and the latitude must be far apart at this span"
        );
    }

    /// **A map brush swept past a pole names the pole, in a pixel's digits.**
    ///
    /// An equirectangular plot whose data area runs from 140°S to 140°N (a map
    /// drawn into a plot taller than the globe) inverts a sweep at its top edge
    /// to a latitude past 90°, and a raw inversion names it to sixteen digits.
    /// Both bounds must land on the globe, and each must print as a short
    /// decimal, as the status band reads it.
    #[test]
    fn a_map_brush_past_a_pole_is_held_to_the_globe_in_a_pixels_digits() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (-250.0, 250.0)));
        scales.insert(Channel::Y, linear((100.0, 0.0), (-140.0, 140.0)));
        scales.set_projection(Projection::Equirectangular, None);
        let plot = plot(scales, BrushKind::IntervalXY);
        let binding = plot.gestures[0].clone();
        // From the top-left corner to a point inside: x from -250°, past 180°W,
        // and y from 140°, past 90°N.
        let predicate = interval_predicate(
            &binding,
            &plot,
            kurbo::Point::new(0.0, 0.0),
            kurbo::Point::new(63.0, 41.0),
            Cut::Outward,
        )
        .expect("inverts");
        let SqlPredicate::And(clauses) = &predicate else {
            panic!("an XY sweep is a conjunction, got {predicate:?}");
        };
        let bounds = |c: &SqlPredicate| {
            let SqlPredicate::Interval { lo, hi, .. } = c else {
                panic!("structured clause");
            };
            let (ScalarValue::Float(lo), ScalarValue::Float(hi)) = (lo, hi) else {
                panic!("linear bounds are floats");
            };
            (*lo, *hi)
        };
        let (lon_lo, lon_hi) = bounds(&clauses[0]);
        let (lat_lo, lat_hi) = bounds(&clauses[1]);
        assert_eq!(lon_lo, -180.0, "a longitude past 180°W is 180°W");
        assert_eq!(lat_hi, 90.0, "a latitude past the pole is the pole");
        // Exact: x 63 is 65°, y 41 is 25.2°. At 5° and 2.8° a pixel, both are
        // cut to whole degrees outward.
        assert_eq!(lon_hi, 65.0);
        assert_eq!(lat_lo, 25.0);
        let text = predicate.to_string();
        assert!(
            !text.contains("250") && !text.contains("140"),
            "no bound past the globe is named: {text}"
        );
        for token in text.split(|c: char| c.is_whitespace() || c == '(' || c == ')') {
            if let Ok(value) = token.parse::<f64>() {
                assert!(
                    token.trim_start_matches('-').len() <= 6,
                    "bound {value} prints to more digits than a pixel tells apart: {text}"
                );
            }
        }
    }

    /// **A moved brush keeps its width.** A move's rectangle is the stored
    /// clause's bounds put back through the scale and shifted, so cutting it
    /// outward again would widen the brush a digit at each end on every move.
    /// Moved by 7.3 pixels and back, it holds its width both times and comes
    /// back to the bounds the sweep committed.
    #[test]
    fn a_brush_moved_there_and_back_keeps_its_width_and_its_bounds() {
        let mut scales = ScaleSet::new();
        // A pixel is 0.1 of the column, so bounds are cut to one decimal.
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        scales.insert(Channel::Y, linear((100.0, 0.0), (0.0, 10.0)));
        let plot = plot(scales, BrushKind::IntervalX);
        let binding = plot.gestures[0].clone();
        let bounds = |a: f64, b: f64, cut: Cut| {
            let SqlPredicate::Interval { lo, hi, .. } = interval_predicate(
                &binding,
                &plot,
                kurbo::Point::new(a, 0.0),
                kurbo::Point::new(b, 0.0),
                cut,
            )
            .expect("inverts") else {
                panic!("structured clause");
            };
            let (ScalarValue::Float(lo), ScalarValue::Float(hi)) = (lo, hi) else {
                panic!("linear bounds are floats");
            };
            (lo, hi)
        };
        let swept = bounds(13.37, 47.21, Cut::Outward);
        assert_eq!(swept, (1.3, 4.8), "a sweep is cut outward");
        // The stored bounds back in pixels, shifted as a move shifts them.
        let px = |v: f64| v * 10.0;
        let moved = bounds(px(swept.0) + 7.3, px(swept.1) + 7.3, Cut::Nearest);
        assert!(
            ((moved.1 - moved.0) - (swept.1 - swept.0)).abs() < 1e-9,
            "a move widened the brush from {swept:?} to {moved:?}"
        );
        let back = bounds(px(moved.0) - 7.3, px(moved.1) - 7.3, Cut::Nearest);
        assert_eq!(
            back, swept,
            "moved there and back, the brush is not where it was"
        );
        // The control: cut outward, the same move widens the brush.
        let widened = bounds(px(swept.0) + 7.3, px(swept.1) + 7.3, Cut::Outward);
        assert!(widened.1 - widened.0 > swept.1 - swept.0 + 0.05);
    }

    /// The pixel cut: digits enough that one place is no wider than a pixel,
    /// down for a low bound and up for a high one, and a bound already on a
    /// digit left there rather than stepped outward by float noise.
    #[test]
    fn a_bound_is_cut_outward_to_the_digits_a_pixel_tells_apart() {
        assert_eq!(snap_to_pixel(117.528_753_5, 0.28, Toward::Up), 117.6);
        assert_eq!(snap_to_pixel(117.528_753_5, 0.28, Toward::Down), 117.5);
        assert_eq!(snap_to_pixel(-33.871_234_5, 0.004, Toward::Down), -33.872);
        assert_eq!(snap_to_pixel(8.600_000_000_000_001, 0.1, Toward::Down), 8.6);
        assert_eq!(snap_to_pixel(4.999_999_999_9, 0.1, Toward::Down), 5.0);
        assert_eq!(snap_to_pixel(12_345.0, 250.0, Toward::Up), 12_400.0);
        assert_eq!(snap_to_pixel(-0.04, 0.1, Toward::Up).to_string(), "0");
        assert_eq!(
            snap_to_pixel(1.234, f64::NAN, Toward::Up),
            1.234,
            "no span, no cut"
        );
        assert_eq!(
            snap_to_pixel(1.234, 0.0, Toward::Up),
            1.234,
            "no span, no cut"
        );
        assert_eq!(
            snap_to_pixel(0.1 + 0.2, 0.01, Toward::Up).to_string(),
            "0.3"
        );
    }

    /// A brush over a plot whose axes do NOT invert separately builds no clause
    /// at all, rather than one naming planar units as if they were degrees.
    ///
    /// `build_brushable_bindings` does not install such a brush, which
    /// `an_interval_brush_is_not_installed_over_a_curved_projection` holds. This
    /// is the second guard behind that, and the one that decides what happens if
    /// the first is ever wrong.
    #[test]
    fn a_brush_over_a_curved_projection_builds_no_clause() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (-1.0, 1.0)));
        scales.insert(Channel::Y, linear((100.0, 0.0), (-1.0, 1.0)));
        scales.set_projection(Projection::Orthographic, None);
        let curved = plot(scales, BrushKind::IntervalXY);
        let binding = curved.gestures[0].clone();
        assert!(
            interval_predicate(
                &binding,
                &curved,
                kurbo::Point::new(10.0, 10.0),
                kurbo::Point::new(90.0, 90.0),
                Cut::Outward,
            )
            .is_none(),
            "an orthographic plot's brush has no per-axis inverse, so it names nothing"
        );
        // The control: the SAME sweep on the same scales with no projection does
        // build a clause, so the refusal is about the projection.
        let mut cartesian = ScaleSet::new();
        cartesian.insert(Channel::X, linear((0.0, 100.0), (-1.0, 1.0)));
        cartesian.insert(Channel::Y, linear((100.0, 0.0), (-1.0, 1.0)));
        let unprojected = plot(cartesian, BrushKind::IntervalXY);
        let binding = unprojected.gestures[0].clone();
        assert!(
            interval_predicate(
                &binding,
                &unprojected,
                kurbo::Point::new(10.0, 10.0),
                kurbo::Point::new(90.0, 90.0),
                Cut::Outward,
            )
            .is_some(),
            "control: an unprojected plot's brush still filters"
        );
    }

    /// A plot of three bars, `North` 4, `South` 8 and `East` 2, over a pixel
    /// range of 90 by 100, with one gesture that picks from them.
    fn bars(kind: BrushKind) -> PlotHandle {
        use arrow::array::{Float64Array, StringArray};
        use brightfield_spec::analysis::{PickField, PickSource};
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Band {
                categories: vec!["North".into(), "South".into(), "East".into()],
                range_start: 0.0,
                range_end: 90.0,
                padding: 0.1,
                spacing: None,
            },
        );
        scales.insert(Channel::Y, linear((100.0, 0.0), (0.0, 10.0)));
        let rows = arrow::record_batch::RecordBatch::try_from_iter([
            (
                "x",
                std::sync::Arc::new(StringArray::from(vec!["North", "South", "East"]))
                    as arrow::array::ArrayRef,
            ),
            (
                "y",
                std::sync::Arc::new(Float64Array::from(vec![4.0, 8.0, 2.0])),
            ),
        ])
        .expect("two columns of three rows");
        let mut channels = brightfield_render::channel::ChannelMap::new();
        channels.insert(Channel::X, "x".to_string());
        channels.insert(Channel::Y, "y".to_string());
        let mut plot = plot(scales, kind);
        // The data area is the whole plot, so a region can miss every bar.
        plot.layout = ChartLayout::with_margins(
            100.0,
            100.0,
            brightfield_render::layout::Margins {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
        );
        plot.gestures[0].pick = Some(Pick {
            source: PickSource {
                mark: ComponentPath("root/plot[0]/mark[barY]".to_string()),
                behind: Vec::new(),
                fields: vec![PickField {
                    column: "x".to_string(),
                    clause: ChannelField::Column("x".to_string()),
                }],
                max_radius: 40.0,
                to_value: false,
                brush: None,
            },
            mark: Some(crate::pick::DrawnMark {
                kind: MarkKind::BarY,
                rows,
                channels,
            }),
            behind: Vec::new(),
        });
        plot
    }

    /// A chart set aside for a draft comes back with its region where it was
    /// drawn, and the draft shows none.
    #[test]
    fn a_region_comes_back_with_a_chart_that_was_set_aside() {
        let spec = "data:\n  t: [{ a: 1, b: 1, name: p }, { a: 9, b: 9, name: q }]\n\
                    width: 400\nheight: 300\nplot:\n\
                    - { mark: dot, data: { from: t }, x: a, y: b, z: name }\n\
                    - { select: region, channels: [z], as: $pick }\n";
        let spec = brightfield_spec::parse_spec(spec, brightfield_spec::Format::Yaml)
            .expect("parses")
            .spec;
        let mut live = crate::pipeline::LiveDashboard::load(spec, None).expect("loads");
        let composed = live.present().expect("composes");
        let plot = &composed.plots[0];
        let area = plot.data_area();
        // The whole plot, so both rows are in it.
        let whole = from_to(
            (area.x + 1.0, area.y + 1.0),
            (area.x + area.width - 1.0, area.y + area.height - 1.0),
        );
        let binding = plot.gestures[0].clone();
        let pick = binding.pick.clone().expect("a region picks");
        let chosen = resolve_region(&binding, &pick, plot, whole, None).expect("publishes");
        let region = RegionDrawn::of(&binding, &pick, plot, whole).expect("has a rectangle");

        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        doc.keep_region(region);
        assert!(doc.apply_interaction(chosen));
        let drawn = ChartItem::region_on(&doc, &binding, &doc.composed.plots[0]);
        assert!(drawn.is_some());

        let aside = doc.stash();
        assert!(doc.regions_drawn().is_empty());
        doc.unstash(aside);
        assert_eq!(
            ChartItem::region_on(&doc, &binding, &doc.composed.plots[0]),
            drawn
        );
    }

    fn from_to(start: (f64, f64), current: (f64, f64)) -> Drag {
        Drag {
            plot: 0,
            start: start.into(),
            current: current.into(),
            by: egui::Vec2::ZERO,
            move_from: None,
        }
    }

    /// A click on a bar publishes its category as a quoted equality. Shift adds
    /// a second bar and takes one away, a click on the only bar chosen clears,
    /// and so does a click above the bars, in a bar's slot and not on it.
    #[test]
    fn a_click_on_a_bar_chooses_it_and_empty_space_clears() {
        let plot = bars(BrushKind::PointX);
        let binding = plot.gestures[0].clone();
        let pick = binding.pick.clone().expect("it picks");
        let click = |at: (f64, f64), standing: Option<&SqlPredicate>, adding| {
            resolve_click(&binding, &pick, &plot, from_to(at, at), standing, adding)
        };
        let clause = |interaction| match interaction {
            Some(Interaction::Select { predicate, .. }) => predicate,
            other => panic!("expected a clause, got {other:?}"),
        };
        let (south, north, above_south) = ((45.0, 60.0), (15.0, 80.0), (45.0, 10.0));

        let one = clause(click(south, None, false));
        assert_eq!(one.to_string(), "\"x\" = 'South'");
        let two = clause(click(north, Some(&one), true));
        assert_eq!(two.to_string(), "(\"x\" = 'South' OR \"x\" = 'North')");
        assert_eq!(
            clause(click(south, Some(&two), true)).to_string(),
            "\"x\" = 'North'"
        );
        assert_eq!(
            clause(click(north, Some(&one), false)).to_string(),
            "\"x\" = 'North'"
        );
        for (at, adding) in [(south, false), (south, true), (above_south, false)] {
            assert!(
                matches!(
                    click(at, Some(&one), adding),
                    Some(Interaction::ClearSelect { .. })
                ),
                "{at:?} with adding {adding}"
            );
        }
        assert_eq!(click(above_south, None, false), None);
    }

    /// A region publishes each category it touches once, publishes nothing when
    /// they are the ones held, keeps no row when it touches none, and is cleared
    /// by a click off it.
    #[test]
    fn a_region_publishes_what_it_touches() {
        let plot = bars(BrushKind::Region);
        let binding = plot.gestures[0].clone();
        let pick = binding.pick.clone().expect("it picks");
        let release =
            |drag, held: Option<&SqlPredicate>| resolve_region(&binding, &pick, &plot, drag, held);
        let area = plot.data_area();
        let (left, right) = (area.x, area.x + area.width);
        let mid = |share: f64| area.y + area.height * share;

        let wide = from_to((left, mid(0.0)), (right, mid(1.0)));
        let Some(Interaction::Select { predicate, .. }) = release(wide, None) else {
            panic!("a region over the bars publishes");
        };
        let SqlPredicate::Point { values, .. } = &predicate else {
            panic!("one field, no nulls: {predicate}");
        };
        assert!(
            values.contains(&ScalarValue::Text("South".to_string())),
            "{predicate}"
        );
        assert_eq!(release(wide, Some(&predicate)), None);

        let empty = from_to((left, area.y), (right, area.y + 4.0));
        let Some(Interaction::Select {
            predicate: nothing, ..
        }) = release(empty, Some(&predicate))
        else {
            panic!("a region over nothing still publishes");
        };
        assert_eq!(nothing.to_string(), "FALSE");

        // Along the tick labels, past the data area's lower edge.
        let below = area.y + area.height + 5.0;
        let margin = from_to((left, below), (right, below + 10.0));
        assert_eq!(release(margin, None), None);

        let click = from_to((left, mid(0.5)), (left, mid(0.5)));
        assert!(matches!(
            release(click, Some(&predicate)),
            Some(Interaction::ClearSelect { .. })
        ));
        assert_eq!(release(click, None), None);
    }

    /// An interval click (no sweep) retracts the plot's contribution — the
    /// click-clears convention — and a point sweep does nothing at all.
    #[test]
    fn clicks_and_sweeps_route_by_gesture_class() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        let interval = plot(scales.clone(), BrushKind::IntervalX);
        let click = Drag {
            plot: 0,
            start: kurbo::Point::new(40.0, 40.0),
            current: kurbo::Point::new(41.0, 41.0),
            by: egui::Vec2::ZERO,
            move_from: None,
        };
        let binding = interval.gestures[0].clone();
        assert!(matches!(
            resolve_gesture(&binding, &interval, click, None, None),
            Some(Interaction::ClearSelect { .. })
        ));

        let point = bars(BrushKind::PointX);
        let sweep = from_to((10.0, 90.0), (80.0, 90.0));
        let binding = point.gestures[0].clone();
        let pick = binding.pick.clone().expect("it picks");
        assert_eq!(
            resolve_click(&binding, &pick, &point, sweep, None, false),
            None
        );
    }

    /// **A sweep or a move whose ink has no width on a swept axis commits
    /// nothing**: a sweep made wholly past the data area's edge, in its
    /// margin, and a committed rectangle moved wholly past that edge, would
    /// otherwise commit the edge alone, a clause that keeps almost no row and
    /// a rectangle one pixel wide that cannot be grabbed. `None` is what the
    /// window keeps the standing brush on, and a move's brush where it was.
    /// The control in each case is the same gesture kept inside the area,
    /// which still selects.
    #[test]
    fn a_gesture_with_no_width_on_a_swept_axis_commits_nothing() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        scales.insert(Channel::Y, linear((100.0, 0.0), (0.0, 10.0)));
        for kind in [BrushKind::IntervalX, BrushKind::IntervalXY] {
            let p = plot(scales.clone(), kind);
            let binding = p.gestures[0].clone();
            let area = p.data_area();
            let (left, right) = (area.x, area.x + area.width);
            let (top, bottom) = (area.y, area.y + area.height);
            let mid_y = top + area.height * 0.5;
            let drag = |start: (f64, f64), current: (f64, f64)| Drag {
                plot: 0,
                start: kurbo::Point::new(start.0, start.1),
                current: kurbo::Point::new(current.0, current.1),
                by: egui::Vec2::ZERO,
                move_from: None,
            };

            // A sweep wholly past the right edge, and one wholly past the left.
            for sweep in [
                drag((right + 4.0, mid_y - 10.0), (right + 30.0, mid_y + 10.0)),
                drag((left - 30.0, mid_y - 10.0), (left - 4.0, mid_y + 10.0)),
            ] {
                assert_eq!(
                    resolve_gesture(&binding, &p, sweep, None, None),
                    None,
                    "{kind:?}: a sweep wholly past the x edge committed"
                );
            }
            let inside = drag((left + 10.0, mid_y - 10.0), (left + 40.0, mid_y + 10.0));
            assert!(
                matches!(
                    resolve_gesture(&binding, &p, inside, None, None),
                    Some(Interaction::Select { .. })
                ),
                "{kind:?}: control: the same sweep inside the area selects"
            );

            // A committed rectangle moved wholly past the right edge.
            let committed = kurbo::Rect::new(left + 20.0, top + 20.0, left + 40.0, bottom - 20.0);
            let press = committed.center();
            let away = Drag {
                plot: 0,
                start: press,
                current: kurbo::Point::new(press.x + area.width, press.y),
                by: egui::Vec2::ZERO,
                move_from: Some(committed),
            };
            assert_eq!(
                resolve_gesture(&binding, &p, away, None, None),
                None,
                "{kind:?}: a move wholly past the x edge committed"
            );
            let nudged = Drag {
                current: kurbo::Point::new(press.x + 10.0, press.y),
                ..away
            };
            assert!(
                matches!(
                    resolve_gesture(&binding, &p, nudged, None, None),
                    Some(Interaction::Select { .. })
                ),
                "{kind:?}: control: a move that stays inside commits"
            );
        }

        // A two-axis brush swept, or moved, wholly below the area: its y has
        // no height.
        let xy = plot(scales, BrushKind::IntervalXY);
        let binding = xy.gestures[0].clone();
        let area = xy.data_area();
        let bottom = area.y + area.height;
        let below = Drag {
            plot: 0,
            start: kurbo::Point::new(area.x + 10.0, bottom + 4.0),
            current: kurbo::Point::new(area.x + 40.0, bottom + 30.0),
            by: egui::Vec2::ZERO,
            move_from: None,
        };
        assert_eq!(
            resolve_gesture(&binding, &xy, below, None, None),
            None,
            "a two-axis sweep wholly below the y edge committed"
        );
        // A two-axis sweep exactly level inside the area has no height either.
        let mid = area.y + area.height * 0.5;
        let level = Drag {
            start: kurbo::Point::new(area.x + 10.0, mid),
            current: kurbo::Point::new(area.x + 60.0, mid),
            ..below
        };
        assert_eq!(
            resolve_gesture(&binding, &xy, level, None, None),
            None,
            "a level two-axis sweep committed"
        );
        let committed =
            kurbo::Rect::new(area.x + 10.0, area.y + 10.0, area.x + 40.0, area.y + 30.0);
        let down = Drag {
            start: committed.center(),
            current: kurbo::Point::new(committed.center().x, committed.center().y + area.height),
            move_from: Some(committed),
            ..below
        };
        assert_eq!(
            resolve_gesture(&binding, &xy, down, None, None),
            None,
            "a two-axis move wholly below the y edge committed"
        );
    }

    /// A click on a region selects its cells, a click on the region already
    /// held clears it, and a press on a committed rectangle leaves the
    /// rectangle alone even with a region under it.
    #[test]
    fn a_region_click_selects_toggles_and_spares_a_committed_rectangle() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, linear((0.0, 100.0), (0.0, 10.0)));
        scales.insert(Channel::Y, linear((0.0, 100.0), (0.0, 10.0)));
        let xy = plot(scales, BrushKind::IntervalXY);
        let binding = xy.gestures[0].clone();
        let extent = brightfield_sql::regions::GridExtent {
            x: (0.0, 10.0),
            y: (0.0, 10.0),
            bins: 100,
        };
        let region = |cells| SqlPredicate::cells("x", "y", extent.clone(), cells).expect("usable");
        let click = Drag {
            plot: 0,
            start: kurbo::Point::new(40.0, 40.0),
            current: kurbo::Point::new(41.0, 41.0),
            by: egui::Vec2::ZERO,
            move_from: None,
        };

        let other = region(vec![1, 2]);
        assert_eq!(
            resolve_gesture(&binding, &xy, click, Some(&other), Some(region(vec![7, 8]))),
            Some(Interaction::Select {
                name: binding.selection.clone(),
                contributor: binding.contributor.clone(),
                predicate: region(vec![7, 8]),
            }),
            "a region other than the one held is selected"
        );

        let held = region(vec![7, 8]);
        assert!(
            matches!(
                resolve_gesture(&binding, &xy, click, Some(&held), Some(region(vec![8, 7]))),
                Some(Interaction::ClearSelect { .. })
            ),
            "the region already held is cleared"
        );

        let on_rectangle = Drag {
            move_from: Some(kurbo::Rect::new(20.0, 20.0, 60.0, 60.0)),
            ..click
        };
        assert_eq!(
            resolve_gesture(&binding, &xy, on_rectangle, None, Some(region(vec![7, 8]))),
            None,
            "a press on the committed rectangle selects no region"
        );
    }

    /// Two plots placed side by side on one raster, as a root `hconcat` of
    /// two places them: same height, edge-adjacent, the first at the raster's
    /// origin.
    fn two_placed_plots() -> Vec<PlotHandle> {
        let mut left = plot(ScaleSet::new(), BrushKind::IntervalX);
        left.rect = Rect::new(0.0, 0.0, 360.0, 300.0);
        let mut right = plot(ScaleSet::new(), BrushKind::IntervalX);
        right.path = "root/hconcat[1]".to_string();
        right.rect = Rect::new(360.0, 0.0, 360.0, 300.0);
        vec![left, right]
    }

    /// The crosshair spans the plot the pointer is in, and stops at its edges.
    #[test]
    fn a_crosshair_spans_the_hovered_plot_and_no_more() {
        let plots = two_placed_plots();
        let at = kurbo::Point::new(100.0, 70.0);
        let [(v0, v1), (h0, h1)] =
            crosshair_segments(&plots, at).expect("the pointer is on a plot");

        // Vertical: held at the pointer's x, spanning the plot's own height.
        assert_eq!((v0.x, v1.x), (100.0, 100.0));
        assert_eq!((v0.y, v1.y), (0.0, 300.0));
        // Horizontal: held at the pointer's y, spanning the plot's own width.
        assert_eq!((h0.y, h1.y), (70.0, 70.0));
        assert_eq!((h0.x, h1.x), (0.0, 360.0));
    }

    /// The neighbour is untouched: a segment drawn for a pointer on one plot
    /// stays out of the other's interior. These two share a boundary, so an
    /// endpoint landing on it is placement; ink past it is the sighting this
    /// fix answers — one pointer, crosshairs on both plots of a two-plot
    /// dashboard.
    #[test]
    fn a_crosshair_stays_out_of_the_neighbouring_plots_interior() {
        let plots = two_placed_plots();
        for (hovered, neighbour) in [(0usize, 1usize), (1, 0)] {
            let r = plots[hovered].rect;
            let at = kurbo::Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0);
            let segments = crosshair_segments(&plots, at).expect("the pointer is on a plot");
            let n = plots[neighbour].rect;
            for (a, b) in segments {
                let (x0, x1) = min_max(a.x, b.x);
                let (y0, y1) = min_max(a.y, b.y);
                assert!(
                    x1 <= n.x || x0 >= n.x + n.width || y1 <= n.y || y0 >= n.y + n.height,
                    "a segment drawn for plot {hovered} runs {a:?} to {b:?}, \
                     through plot {neighbour}'s interior"
                );
            }
        }
    }

    /// A pointer the plot rects do not contain draws no crosshair, rather than
    /// one attributed to whichever plot comes first.
    #[test]
    fn a_pointer_on_no_plot_draws_no_crosshair() {
        let plots = two_placed_plots();
        assert_eq!(
            crosshair_segments(&plots, kurbo::Point::new(800.0, 150.0)),
            None
        );
        assert_eq!(
            crosshair_segments(&plots, kurbo::Point::new(100.0, 400.0)),
            None
        );
        assert_eq!(
            crosshair_segments(&[], kurbo::Point::new(100.0, 70.0)),
            None
        );

        // A ragged `vconcat`: the row takes the widest child's width, so the
        // area beside a narrower plot is on the raster and on no plot.
        let mut wide = plot(ScaleSet::new(), BrushKind::IntervalX);
        wide.path = "root/vconcat[0]".to_string();
        wide.rect = Rect::new(0.0, 0.0, 720.0, 300.0);
        let mut narrow = plot(ScaleSet::new(), BrushKind::IntervalX);
        narrow.path = "root/vconcat[1]".to_string();
        narrow.rect = Rect::new(0.0, 300.0, 360.0, 300.0);
        assert_eq!(
            crosshair_segments(&[wide, narrow], kurbo::Point::new(540.0, 450.0)),
            None
        );
    }

    /// The vertical segment's height is constrained by the hovered plot's own
    /// rect, not the union of all plots. This is invisible to guards that hover
    /// an equal-height pair, so a ragged vertical dashboard would ship the
    /// defect with the suite green.
    #[test]
    fn a_crosshair_vertical_span_is_constrained_by_the_hovered_plot() {
        // Hover the narrow plot: vertical span should be 300-600 only.
        // A ragged `vconcat`: the row takes the widest child's width.
        let mut wide = plot(ScaleSet::new(), BrushKind::IntervalX);
        wide.path = "root/vconcat[0]".to_string();
        wide.rect = Rect::new(0.0, 0.0, 720.0, 300.0);
        let mut narrow = plot(ScaleSet::new(), BrushKind::IntervalX);
        narrow.path = "root/vconcat[1]".to_string();
        narrow.rect = Rect::new(0.0, 300.0, 360.0, 300.0);
        let [(v0, v1), _] = crosshair_segments(&[wide, narrow], kurbo::Point::new(180.0, 450.0))
            .expect("the pointer is on the narrow plot");
        assert_eq!(
            (v0.y, v1.y),
            (300.0, 600.0),
            "vertical span must match the hovered plot's height, not the union"
        );

        // Hover the wide plot: vertical span should be 0-300 only.
        let mut wide = plot(ScaleSet::new(), BrushKind::IntervalX);
        wide.path = "root/vconcat[0]".to_string();
        wide.rect = Rect::new(0.0, 0.0, 720.0, 300.0);
        let mut narrow = plot(ScaleSet::new(), BrushKind::IntervalX);
        narrow.path = "root/vconcat[1]".to_string();
        narrow.rect = Rect::new(0.0, 300.0, 360.0, 300.0);
        let [(v0, v1), _] = crosshair_segments(&[wide, narrow], kurbo::Point::new(180.0, 150.0))
            .expect("the pointer is on the wide plot");
        assert_eq!(
            (v0.y, v1.y),
            (0.0, 300.0),
            "vertical span must match the hovered plot's height, not the union"
        );
    }

    /// One implementation, every mark kind: the parameterisation is total —
    /// each implemented kind resolves an icon from the Meridian set, so a
    /// dot, a bar and an area chart are match arms, not shells.
    #[test]
    fn the_mark_kind_parameterisation_is_total_over_the_vocabulary() {
        for kind in [
            MarkKind::Dot,
            MarkKind::BarY,
            MarkKind::BarX,
            MarkKind::AreaY,
            MarkKind::AreaX,
            MarkKind::Line,
            MarkKind::LineY,
            MarkKind::LineX,
            MarkKind::Rect,
            MarkKind::Cell,
        ] {
            let icon = mark_icon(Some(kind));
            assert!(
                meridian_egui::Icon::by_name(icon.as_str()).is_some(),
                "{kind:?} resolves to {:?}, which is not in the icon set",
                icon.as_str()
            );
        }
        assert_eq!(mark_icon(None).as_str(), "chart-dots");
    }

    /// Every brush kind routes to exactly one gesture class — a new
    /// interactor kind must choose here before it can compile.
    #[test]
    fn every_brush_kind_has_a_gesture_class() {
        for (kind, class) in [
            (BrushKind::IntervalX, GestureClass::Interval),
            (BrushKind::IntervalY, GestureClass::Interval),
            (BrushKind::IntervalXY, GestureClass::Interval),
            (BrushKind::Point, GestureClass::Point),
            (BrushKind::PointX, GestureClass::Point),
            (BrushKind::PointY, GestureClass::Point),
            (BrushKind::Shape, GestureClass::Point),
            (
                BrushKind::Nearest(brightfield_spec::analysis::Along::X),
                GestureClass::Rest,
            ),
            (
                BrushKind::Nearest(brightfield_spec::analysis::Along::Y),
                GestureClass::Rest,
            ),
            (
                BrushKind::Nearest(brightfield_spec::analysis::Along::Both),
                GestureClass::Rest,
            ),
            (BrushKind::Region, GestureClass::Region),
        ] {
            assert_eq!(gesture_for(kind), class);
        }
    }

    // -- The run-state pill: the one vocabulary, rendered -------------------

    /// The pill speaks the workbench vocabulary and nothing else: five
    /// states, five distinct icons that all exist in the icon set, and the
    /// role mapping is the tone reconciliation — never-run is neutral, not
    /// an error and not success.
    #[test]
    fn the_run_state_pill_consumes_the_one_vocabulary() {
        let mut seen = std::collections::BTreeSet::new();
        for state in RunState::ALL {
            let icon = run_state_icon(state);
            assert!(seen.insert(format!("{icon:?}")), "{state:?} shares an icon");
        }
        assert_eq!(run_state_role(RunState::Fresh), Role::Success);
        assert_eq!(run_state_role(RunState::StaleOwnEdit), Role::Warning);
        assert_eq!(run_state_role(RunState::StaleUpstream), Role::Warning);
        assert_eq!(run_state_role(RunState::Failed), Role::Danger);
        assert_eq!(run_state_role(RunState::NeverRun), Role::Neutral);
    }

    // -- The brush rectangle: inside the data area, whatever the kind -------

    /// A dot plot composed through the real pipeline, with a derived x title,
    /// a derived y title and a plot title, so the bottom, left and top margins
    /// each hold a title band beside the tick labels: the furniture a brush
    /// rectangle spanning the allocation paints over.
    fn titled_plot(kind: BrushKind) -> PlotHandle {
        let source = "data:\n  t:\n    - { temp: 1, power: 2 }\n    - { temp: 4, power: 9 }\n\
                      plot:\n  - mark: dot\n    data: { from: t }\n    x: temp\n    y: power\n\
                      title: Readings\nwidth: 400\nheight: 300\n";
        let mut composed =
            crate::pipeline::compose_spec_str(source, None).expect("the titled plot composes");
        assert_eq!(composed.plots.len(), 1, "one plot placed");
        let mut plot = composed.plots.remove(0);
        plot.gestures = vec![GestureBinding {
            selection: "brush".to_string(),
            contributor: ComponentPath("root".to_string()),
            kind,
            x_field: Some(ChannelField::Column("temp".to_string())),
            y_field: Some(ChannelField::Column("power".to_string())),
            x_bound: AxisBound::Number,
            y_bound: AxisBound::Number,
            pick: None,
        }];
        plot
    }

    fn sweep(from: kurbo::Point, to: kurbo::Point) -> Drag {
        Drag {
            plot: 0,
            start: from,
            current: to,
            by: egui::Vec2::ZERO,
            move_from: None,
        }
    }

    /// The data area read straight off the margins the plot was laid out
    /// with, rather than through [`PlotHandle::data_area`] — which is what
    /// `drag_rect` reads, so measuring against it would pass whatever it
    /// returned.
    fn inside_the_margins(plot: &PlotHandle) -> Rect {
        let m = plot.layout.margins();
        Rect::new(
            plot.rect.x + m.left,
            plot.rect.y + m.top,
            plot.rect.width - m.left - m.right,
            plot.rect.height - m.top - m.bottom,
        )
    }

    const ALL_BRUSH_KINDS: [BrushKind; 7] = [
        BrushKind::IntervalX,
        BrushKind::IntervalY,
        BrushKind::IntervalXY,
        BrushKind::Point,
        BrushKind::PointX,
        BrushKind::PointY,
        BrushKind::Region,
    ];

    /// The margins the rectangle must stay out of are really there: the data
    /// area sits inside the allocation by at least the default margin plus a
    /// title band on the left, the bottom and the top. Without this the
    /// containment test below could pass on a plot whose data area IS its
    /// allocation, where there is no margin to paint into.
    #[test]
    fn the_titled_plot_holds_labels_and_titles_outside_its_data_area() {
        use brightfield_render::layout::Margins;
        use brightfield_render::title::{PLOT_TITLE_BAND, TITLE_BAND};
        let plot = titled_plot(BrushKind::IntervalX);
        let (rect, area) = (plot.rect, plot.data_area());
        let d = Margins::default();
        assert!(
            area.x - rect.x >= d.left + TITLE_BAND,
            "left: {rect:?} vs {area:?}"
        );
        assert!(
            area.y - rect.y >= d.top + PLOT_TITLE_BAND,
            "top: {rect:?} vs {area:?}"
        );
        assert!(
            (rect.y + rect.height) - (area.y + area.height) >= d.bottom + TITLE_BAND,
            "bottom: {rect:?} vs {area:?}"
        );
        assert!(area.width > 0.0 && area.height > 0.0, "{area:?}");
    }

    /// **No brush kind paints outside the data area.** Three drags per kind:
    /// one swept from beyond the allocation's top-left to beyond its
    /// bottom-right, one from the middle of the data area into the bottom-left
    /// corner where the tick labels and both axis titles are, and a move of a
    /// committed rectangle pushed down past the plot. Each painted rectangle is
    /// asserted to lie within the data area — containment, so a rectangle that
    /// reaches into a margin by any amount fails, whichever edge it crosses.
    #[test]
    fn no_brush_kind_paints_outside_the_data_area() {
        for kind in ALL_BRUSH_KINDS {
            let plot = titled_plot(kind);
            let (rect, area) = (plot.rect, inside_the_margins(&plot));
            let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
            let middle = kurbo::Point::new(area.x + area.width / 2.0, area.y + area.height / 2.0);
            let committed = kurbo::Rect::new(
                middle.x - 10.0,
                middle.y - 10.0,
                middle.x + 10.0,
                middle.y + 10.0,
            );
            let drags = [
                (
                    "a sweep past every edge",
                    sweep(
                        kurbo::Point::new(rect.x - 50.0, rect.y - 50.0),
                        kurbo::Point::new(right + 50.0, bottom + 50.0),
                    ),
                ),
                (
                    "a sweep into the labelled corner",
                    sweep(middle, kurbo::Point::new(rect.x + 4.0, bottom - 4.0)),
                ),
                (
                    "a move pushed down past the plot",
                    Drag {
                        move_from: Some(committed),
                        ..sweep(middle, kurbo::Point::new(middle.x, bottom + 200.0))
                    },
                ),
            ];
            for (what, drag) in drags {
                let painted = drag_rect(&plot, drag);
                let eps = 1e-9;
                assert!(
                    painted.x >= area.x - eps
                        && painted.y >= area.y - eps
                        && painted.x + painted.width <= area.x + area.width + eps
                        && painted.y + painted.height <= area.y + area.height + eps,
                    "{kind:?}, {what}: painted {painted:?} reaches outside the data area \
                     {area:?} of the allocation {rect:?}"
                );
            }
        }
    }

    /// **An x-range brush spans the data area's full height and stops at its
    /// edge** — the full height is what the gesture means, a temperature range
    /// at every power — and a y-range brush its full width. Asserted as
    /// equality with the data area's extent, so a rectangle that falls short
    /// fails here as surely as one that overshoots fails above.
    #[test]
    fn an_axis_locked_brush_spans_the_data_area_on_its_free_axis() {
        for kind in ALL_BRUSH_KINDS {
            let plot = titled_plot(kind);
            let area = inside_the_margins(&plot);
            let from = kurbo::Point::new(area.x + area.width * 0.3, area.y + area.height * 0.4);
            let to = kurbo::Point::new(area.x + area.width * 0.6, area.y + area.height * 0.7);
            let painted = drag_rect(&plot, sweep(from, to));
            let full_height =
                (painted.y - area.y).abs() < 1e-9 && (painted.height - area.height).abs() < 1e-9;
            let full_width =
                (painted.x - area.x).abs() < 1e-9 && (painted.width - area.width).abs() < 1e-9;
            match kind {
                BrushKind::IntervalX | BrushKind::PointX => {
                    assert!(full_height, "{kind:?}: {painted:?} against {area:?}");
                    assert!(
                        !full_width,
                        "{kind:?} follows the pointer across: {painted:?}"
                    );
                }
                BrushKind::IntervalY | BrushKind::PointY => {
                    assert!(full_width, "{kind:?}: {painted:?} against {area:?}");
                    assert!(
                        !full_height,
                        "{kind:?} follows the pointer down: {painted:?}"
                    );
                }
                BrushKind::IntervalXY
                | BrushKind::Point
                | BrushKind::Shape
                | BrushKind::Region
                | BrushKind::Nearest(_) => {
                    assert!(!full_width && !full_height, "{kind:?}: {painted:?}");
                }
            }
        }
    }

    /// **A plot placed smaller than its margins paints no band.** The parse
    /// refuses a spec that declares such a plot, and [`ChartLayout`] collapses
    /// a tile smaller than its margins to zero width and height inside the tile
    /// rather than inverting it. No kind may panic there, and none may turn its
    /// locked axis into a band across the margins — the axis-locked rectangle
    /// has no data area to span. `within` also stays panic-free if handed an
    /// inverted `(lo, hi)` directly.
    #[test]
    fn an_inverted_data_area_paints_nothing_and_does_not_panic() {
        assert_eq!(within(-10.0, 60.0, 40.0, 30.0), (30.0, 30.0));
        for kind in ALL_BRUSH_KINDS {
            let mut plot = plot(ScaleSet::new(), kind);
            // Default margins are 40 + 20 across and 20 + 30 down.
            plot.rect = Rect::new(0.0, 0.0, 50.0, 40.0);
            plot.layout = ChartLayout::new(50.0, 40.0);
            let area = plot.data_area();
            assert!(
                area.width == 0.0 && area.height == 0.0,
                "collapsed: {area:?}"
            );
            let painted = drag_rect(
                &plot,
                sweep(
                    kurbo::Point::new(-10.0, -10.0),
                    kurbo::Point::new(60.0, 50.0),
                ),
            );
            assert!(
                painted.width == 0.0 && painted.height == 0.0,
                "{kind:?}: a collapsed data area {area:?} painted {painted:?}"
            );
        }
    }

    /// The toolbar declaration follows the document: hidden (row disappears)
    /// with nothing to act on, offered-but-disabled with a live bindable
    /// dashboard and no committed brush. Declared either way, so the verb
    /// stays greppable and audited.
    #[test]
    fn the_clear_selection_control_is_hidden_exactly_when_it_cannot_act() {
        let doc = ChartDoc::empty();
        let entries = ChartItem::toolbar_entries(&doc);
        // All three controls are declared — the vocabulary stays greppable —
        // and all three are hidden on a dashboard with nothing to brush and no
        // plot to navigate.
        assert_eq!(entries.len(), 3, "all three controls stay declared");
        assert!(
            entries
                .iter()
                .all(|e| e.location == ToolbarLocation::Hidden),
            "{entries:#?}"
        );
        assert!(
            !chrome::Toolbar::new(&entries).has_something_to_say(),
            "a hidden-only toolbar summons no row"
        );
    }
    /// The rects a shape carries, however deep in a `Shape::Vec` a frame put them.
    fn collect_rects(shape: &egui::Shape, out: &mut Vec<egui::epaint::RectShape>) {
        match shape {
            egui::Shape::Rect(r) => out.push(r.clone()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_rects(s, out)),
            _ => {}
        }
    }

    /// **The hover readout is drawn as an elevated overlay card**: a `0.5 px`
    /// warm surface ring (`elevation::SURFACE_RING`), the panel corner radius,
    /// and the diffused overlay shadow offset and blurred by the token.
    ///
    /// Read off the paint list of the frame the readout is drawn in, in both
    /// modes: the card is the rect that carries the ring, and the shadow is
    /// found by its own rect and colour, so neither is taken for the other.
    #[test]
    fn the_hover_readout_draws_the_surface_ring_and_diffused_overlay_shadow() {
        for mode in [Mode::Light, Mode::Dark] {
            let dark = mode.is_dark();
            let ring = meridian_design::elevation::overlay(dark).ring;
            let shadow = Elevation::Overlay
                .shadow(dark)
                .expect("an overlay casts a shadow");
            let readout = HoverReadout {
                at: egui::pos2(100.0, 100.0),
                lines: vec!["a: 1".to_string(), "b: 2".to_string()],
            };
            let ctx = egui::Context::default();
            let mut rects = Vec::new();
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 300.0),
                    )),
                    ..Default::default()
                };
                let out = ctx.run_ui(raw, |ui| hover_readout(ui.ctx(), &readout, mode));
                rects.clear();
                for clipped in &out.shapes {
                    collect_rects(&clipped.shape, &mut rects);
                }
            }
            let card: Vec<&egui::epaint::RectShape> =
                rects.iter().filter(|r| !r.stroke.is_empty()).collect();
            assert_eq!(
                card.len(),
                1,
                "{mode:?}: the readout drew {} ruled rects",
                card.len()
            );
            let card = card[0];
            assert_eq!(
                card.stroke.width,
                meridian_design::elevation::SURFACE_RING,
                "{mode:?}: the surface ring is {} wide",
                card.stroke.width
            );
            assert_eq!(
                card.stroke.color,
                chrome::colour(ring),
                "{mode:?}: the ring is not the overlay surface ring ink"
            );
            assert_eq!(
                card.corner_radius,
                egui::CornerRadius::same(radius::PANEL as u8),
                "{mode:?}: the readout does not round as a panel card"
            );
            let cast = rects
                .iter()
                .find(|r| r.fill == chrome::colour(shadow.colour) && r.rect != card.rect)
                .unwrap_or_else(|| {
                    panic!(
                        "{mode:?}: the readout drew no shadow in {:?}",
                        shadow.colour
                    )
                });
            assert_eq!(
                cast.blur_width,
                shadow.blur.round(),
                "{mode:?}: the shadow blur does not match the overlay token"
            );
            assert_eq!(
                cast.corner_radius, card.corner_radius,
                "{mode:?}: the shadow does not follow the card's corner"
            );
            assert!(
                (cast.rect.min - card.rect.min - egui::vec2(shadow.x, shadow.y))
                    .abs()
                    .max_elem()
                    < 0.51,
                "{mode:?}: the shadow {:?} is not the card {:?} offset by the token",
                cast.rect,
                card.rect
            );
        }
    }

    /// A sweep over a histogram that bins an EXPRESSION, driven through the
    /// clause builder the pointer uses and committed to a live dashboard.
    ///
    /// Two things have to hold, and each failed while the clause quoted the
    /// expression as if it were a column name: the tile filtered by the brush
    /// still runs and keeps the rows inside the swept billions, and the
    /// committed band is drawn back on the histogram's own x axis.
    #[test]
    fn a_sweep_over_a_binned_expression_filters_and_draws_its_band() {
        const SPEC: &str = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { revenue: 300000000, n: 1 }
    - { revenue: 1200000000, n: 2 }
    - { revenue: 1500000000, n: 3 }
    - { revenue: 1700000000, n: 4 }
    - { revenue: 2400000000, n: 5 }
    - { revenue: 3900000000, n: 6 }
hconcat:
  - plot:
    - mark: rectY
      data: { from: t }
      x: { bin: { sql: '"revenue" / 1e9' } }
      y: { count: }
      fill: steelblue
    - select: intervalX
      as: $brush
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: revenue
      y: n
"#;
        let mut live = crate::pipeline::LiveDashboard::load_str(SPEC, None).expect("loads");
        let composed = live.present().expect("presents");
        let histogram = composed
            .plots
            .iter()
            .find(|p| !p.gestures.is_empty())
            .expect("the histogram carries the brush");
        let binding = histogram.gestures[0].clone();
        let scale = histogram.scales.get(Channel::X).expect("an x scale");
        let at = |v: f64| kurbo::Point::new(histogram.rect.x + scale.map_f64(v), histogram.rect.y);
        let predicate = interval_predicate(&binding, histogram, at(1.0), at(2.0), Cut::Outward)
            .expect("a sweep inverts");
        let SqlPredicate::Interval { column, .. } = &predicate else {
            panic!("expected one interval clause, got {predicate:?}");
        };
        assert_eq!(
            column, "(\"revenue\" / 1e9)",
            "the expression is written as SQL, not quoted as a name"
        );

        let composed = live
            .apply(Interaction::Select {
                name: binding.selection.clone(),
                contributor: binding.contributor.clone(),
                predicate,
            })
            .expect("the dashboard re-presents under the brush");
        let results = live.coordinator().session_mut().execute_all();
        let filtered = results[1].as_ref().expect("the filtered tile executes");
        let mut kept: Vec<i64> = Vec::new();
        for batch in filtered {
            let n = arrow::compute::cast(
                batch.column_by_name("n").expect("the tile carries n"),
                &arrow::datatypes::DataType::Int64,
            )
            .expect("n casts to Int64");
            let n = n
                .as_any()
                .downcast_ref::<arrow::array::Int64Array>()
                .expect("cast to Int64");
            kept.extend(n.iter().flatten());
        }
        kept.sort_unstable();
        assert_eq!(
            kept,
            vec![2, 3, 4],
            "revenue / 1e9 in [1.0, 2.0] keeps 1.2, 1.5 and 1.7 billion"
        );

        let band = composed
            .plots
            .iter()
            .find(|p| p.path == histogram.path)
            .and_then(|p| p.committed_rect)
            .expect("the committed band is drawn on the histogram");
        let swept = (at(1.0).x, at(2.0).x);
        assert!(
            (band.x - swept.0).abs() < 1.0 && (band.x + band.width - swept.1).abs() < 1.0,
            "the band spans the swept x range {swept:?}, got {band:?}"
        );
    }

    /// A brush can sweep a later mark's column than the one that named the axis:
    /// here bars of row counts name x, and the brush takes the dots' `price`.
    /// Its committed band is still drawn, over the range swept.
    #[test]
    fn a_sweep_over_a_later_marks_column_draws_its_band() {
        const SPEC: &str = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { shop: a, price: 1.0 }
    - { shop: a, price: 2.0 }
    - { shop: b, price: 3.0 }
    - { shop: b, price: 4.0 }
plot:
  - { mark: barX, data: { from: t }, x: { count: }, y: shop }
  - { mark: dot, data: { from: t }, x: price, y: shop }
  - { select: intervalX, as: $brush }
"#;
        let mut live = crate::pipeline::LiveDashboard::load_str(SPEC, None).expect("loads");
        let composed = live.present().expect("presents");
        let plot = &composed.plots[0];
        let binding = plot
            .gestures
            .first()
            .cloned()
            .expect("the plot carries the brush");
        assert_eq!(
            binding.x_field.as_ref().and_then(ChannelField::column),
            Some("price")
        );
        assert!(
            plot.x_column.as_deref().is_some_and(|c| c != "price"),
            "the bars name the axis, got {:?}",
            plot.x_column
        );
        let scale = plot.scales.get(Channel::X).expect("an x scale");
        let at = |v: f64| kurbo::Point::new(plot.rect.x + scale.map_f64(v), plot.rect.y);
        let predicate = interval_predicate(&binding, plot, at(1.5), at(3.5), Cut::Outward)
            .expect("a sweep inverts");
        let swept = (at(1.5).x, at(3.5).x);

        let composed = live
            .apply(Interaction::Select {
                name: binding.selection.clone(),
                contributor: binding.contributor.clone(),
                predicate,
            })
            .expect("the plot re-presents under the brush");
        let band = composed.plots[0]
            .committed_rect
            .expect("the committed band is drawn");
        assert!(
            (band.x - swept.0).abs() < 1.0 && (band.x + band.width - swept.1).abs() < 1.0,
            "the band spans the swept x range {swept:?}, got {band:?}"
        );
    }

    /// A vertical brush on a second layer whose y column shares its name with
    /// the first layer's x column draws its committed band horizontally along y
    /// rather than stealing x.
    #[test]
    fn a_y_brush_whose_column_matches_an_earlier_layers_x_draws_on_y() {
        const SPEC: &str = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { price: 1.0, score: 10.0, target: 100.0 }
    - { price: 5.0, score: 50.0, target: 200.0 }
    - { price: 9.0, score: 90.0, target: 300.0 }
width: 400
height: 300
plot:
  - { mark: dot, data: { from: t }, x: price, y: score }
  - { mark: dot, data: { from: t }, x: target, y: price }
  - { select: intervalY, as: $brush }
"#;
        let mut live = crate::pipeline::LiveDashboard::load_str(SPEC, None).expect("loads");
        let composed = live.present().expect("presents");
        let plot = &composed.plots[0];
        let binding = plot
            .gestures
            .first()
            .cloned()
            .expect("the plot carries the y brush");
        assert_eq!(binding.kind, BrushKind::IntervalY);
        assert_eq!(
            binding.y_field.as_ref().and_then(ChannelField::column),
            Some("price")
        );
        assert_eq!(plot.x_column.as_deref(), Some("price"));
        assert_eq!(plot.y_column.as_deref(), Some("score"));

        let y_scale = plot.scales.get(Channel::Y).expect("a y scale");
        let at_y = |v: f64| kurbo::Point::new(plot.rect.x, plot.rect.y + y_scale.map_f64(v));
        let predicate = interval_predicate(&binding, plot, at_y(2.0), at_y(8.0), Cut::Outward)
            .expect("a y sweep inverts");
        let y_lo = at_y(8.0).y.min(at_y(2.0).y);
        let y_hi = at_y(8.0).y.max(at_y(2.0).y);
        let data_area = plot.data_area();

        let composed = live
            .apply(Interaction::Select {
                name: binding.selection.clone(),
                contributor: binding.contributor.clone(),
                predicate,
            })
            .expect("the plot re-presents under the y brush");
        let band = composed.plots[0]
            .committed_rect
            .expect("the committed y band is drawn");
        assert!(
            (band.x - data_area.x).abs() < 1.0 && (band.width - data_area.width).abs() < 1.0,
            "a y brush spans the full plot width ({:?}), not a slice of x: {band:?}",
            data_area
        );
        assert!(
            (band.y - y_lo).abs() < 1.0 && (band.y + band.height - y_hi).abs() < 1.0,
            "the band spans the swept y range ({y_lo}, {y_hi}), got {band:?}"
        );
    }

    #[test]
    fn axis_bar_and_tint_rects_stay_outside_the_data_area() {
        let tile = egui::pos2(240.0, 100.0);
        let data = egui::Rect::from_min_max(egui::pos2(300.0, 140.0), egui::pos2(760.0, 620.0));
        let x_axis = AxisTargets {
            title: Some(kurbo::Rect::new(220.0, 545.0, 340.0, 560.0)),
            labels: Some(kurbo::Rect::new(60.0, 525.0, 500.0, 540.0)),
            // Reaches 8 px above data.bottom() (local y = 520) into the data area.
            line: kurbo::Rect::new(60.0, 512.0, 520.0, 525.0),
        };
        let y_axis = AxisTargets {
            title: Some(kurbo::Rect::new(4.0, 220.0, 18.0, 340.0)),
            labels: Some(kurbo::Rect::new(24.0, 40.0, 52.0, 520.0)),
            // Reaches 8 px right of data.left() (local x = 60) into the data area.
            line: kurbo::Rect::new(52.0, 40.0, 68.0, 520.0),
        };

        let x_bar = axis_bar_rect(FrameEdge::Bottom, data);
        assert_eq!(x_bar.top(), data.bottom());
        assert_eq!(x_bar.height(), AXIS_BAR_WIDTH);
        assert_eq!(x_bar.width(), data.width());

        let y_bar = axis_bar_rect(FrameEdge::Left, data);
        assert_eq!(y_bar.right(), data.left());
        assert_eq!(y_bar.width(), AXIS_BAR_WIDTH);
        assert_eq!(y_bar.height(), data.height());

        for part in [AxisPart::Title, AxisPart::Labels, AxisPart::Line] {
            let xt = axis_part_tint_rect(FrameEdge::Bottom, part, tile, &x_axis, data)
                .unwrap_or_else(|| panic!("x {part:?} tint"));
            assert!(
                xt.top() >= data.bottom(),
                "x {part:?} tint {xt:?} enters data area {data:?}"
            );
            let yt = axis_part_tint_rect(FrameEdge::Left, part, tile, &y_axis, data)
                .unwrap_or_else(|| panic!("y {part:?} tint"));
            assert!(
                yt.right() <= data.left(),
                "y {part:?} tint {yt:?} enters data area {data:?}"
            );
        }
        // The line tint keeps only the outer tick-mark strip (5 px on x, 8 px on y).
        let x_line_tint =
            axis_part_tint_rect(FrameEdge::Bottom, AxisPart::Line, tile, &x_axis, data)
                .expect("x line tint");
        assert_eq!(x_line_tint.top(), data.bottom());
        assert_eq!(x_line_tint.height(), 5.0);
        let y_line_tint = axis_part_tint_rect(FrameEdge::Left, AxisPart::Line, tile, &y_axis, data)
            .expect("y line tint");
        assert_eq!(y_line_tint.right(), data.left());
        assert_eq!(y_line_tint.width(), 8.0);
    }

    #[test]
    fn axis_tooltip_anchor_stays_outside_data_area_and_clear_of_labels() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let tip_size = egui::vec2(170.0, 28.0);
        let tile = egui::pos2(240.0, 100.0);
        let data = egui::Rect::from_min_max(egui::pos2(300.0, 140.0), egui::pos2(760.0, 620.0));
        let x_axis = AxisTargets {
            title: Some(kurbo::Rect::new(220.0, 545.0, 340.0, 560.0)),
            labels: Some(kurbo::Rect::new(60.0, 525.0, 500.0, 540.0)),
            line: kurbo::Rect::new(60.0, 512.0, 520.0, 525.0),
        };
        let y_axis = AxisTargets {
            title: Some(kurbo::Rect::new(4.0, 220.0, 18.0, 340.0)),
            labels: Some(kurbo::Rect::new(24.0, 40.0, 52.0, 520.0)),
            line: kurbo::Rect::new(52.0, 40.0, 68.0, 520.0),
        };

        // X axis: below data area and clear of x tick labels (640.0 in window space).
        let (align, pos) = axis_tooltip_anchor(
            FrameEdge::Bottom,
            egui::pos2(500.0, 617.0),
            tip_size,
            data,
            &x_axis,
            tile,
            screen,
        );
        assert_eq!(align, egui::Align2::LEFT_TOP);
        assert!(
            pos.y >= tile.y + 540.0,
            "x tooltip top {} overlaps x tick labels",
            pos.y
        );
        assert!(pos.y >= data.bottom());

        // Y axis with open rail: right-aligned left of y tick labels (264.0 in window space).
        let (align, pos) = axis_tooltip_anchor(
            FrameEdge::Left,
            egui::pos2(290.0, 380.0),
            tip_size,
            data,
            &y_axis,
            tile,
            screen,
        );
        assert_eq!(align, egui::Align2::RIGHT_TOP);
        assert!(
            pos.x <= tile.x + 24.0,
            "y tooltip right {} overlaps y tick labels",
            pos.x
        );
        assert!(pos.x <= data.left());

        // Y axis with collapsed rail (narrow left margin): falls back above or below data.
        let narrow_tile = egui::pos2(32.0, 100.0);
        let narrow_data =
            egui::Rect::from_min_max(egui::pos2(92.0, 140.0), egui::pos2(760.0, 620.0));
        let (align_top, pos_top) = axis_tooltip_anchor(
            FrameEdge::Left,
            egui::pos2(60.0, 200.0),
            tip_size,
            narrow_data,
            &y_axis,
            narrow_tile,
            screen,
        );
        assert_eq!(align_top, egui::Align2::LEFT_BOTTOM);
        assert!(pos_top.y <= narrow_data.top());

        let (align_bot, pos_bot) = axis_tooltip_anchor(
            FrameEdge::Left,
            egui::pos2(60.0, 550.0),
            tip_size,
            narrow_data,
            &y_axis,
            narrow_tile,
            screen,
        );
        assert_eq!(align_bot, egui::Align2::LEFT_TOP);
        assert!(pos_bot.y >= narrow_data.bottom());
    }

    #[test]
    fn axis_tooltip_draws_action_label_and_key_chip_in_overlay_card() {
        for mode in [Mode::Light, Mode::Dark] {
            let dark = mode.is_dark();
            let ring = meridian_design::elevation::overlay(dark).ring;
            let ctx = egui::Context::default();
            meridian_egui::theme::apply(&ctx, mode);
            let mut rects = Vec::new();
            let mut tip_rect = egui::Rect::NOTHING;
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 400.0),
                    )),
                    ..Default::default()
                };
                let out = ctx.run_ui(raw, |ui| {
                    tip_rect = axis_tooltip(
                        ui.ctx(),
                        egui::Align2::LEFT_TOP,
                        egui::pos2(120.0, 200.0),
                        "format \u{00b7} auto",
                        Some("e x Tab"),
                        mode,
                    );
                });
                rects.clear();
                for clipped in &out.shapes {
                    collect_rects(&clipped.shape, &mut rects);
                }
            }
            assert!(
                tip_rect.is_positive(),
                "{mode:?}: tooltip has positive size"
            );
            assert!(
                rects.iter().any(|r| {
                    r.stroke.width == meridian_design::elevation::SURFACE_RING
                        && r.stroke.color == chrome::colour(ring)
                        && r.corner_radius == egui::CornerRadius::same(radius::PANEL as u8)
                }),
                "{mode:?}: axis tooltip did not draw the Meridian overlay card surface ring"
            );
        }
    }

    #[test]
    fn axis_tooltip_keys_follow_shelf_focus_and_open_list_tab() {
        use crate::shelf::ListTab;

        let values = AxisRowValues {
            x: [
                "population".to_string(),
                "auto".to_string(),
                "3 to 35682".to_string(),
            ],
            y: [
                "median_income".to_string(),
                "auto".to_string(),
                "0.5 to 15".to_string(),
            ],
        };
        let keys_for = |holds, open, ch| {
            axis_tooltip_text(&values, holds, open, ch, AxisPart::Labels)
                .expect("positional axis")
                .1
        };

        // No list open: canvas focus prefixes `e`, shelf focus omits it.
        assert_eq!(
            keys_for(false, None, Channel::X).as_deref(),
            Some("e x Tab")
        );
        assert_eq!(
            keys_for(false, None, Channel::Y).as_deref(),
            Some("e y Tab")
        );
        assert_eq!(keys_for(true, None, Channel::X).as_deref(), Some("x Tab"));
        assert_eq!(keys_for(true, None, Channel::Y).as_deref(), Some("y Tab"));

        // Open list on same channel: 0 Tabs from Settings, 1 from Columns, 2 from Set.
        let open = |channel, tab, typing| {
            Some(ShelfListState {
                channel,
                tab,
                typing,
            })
        };
        assert_eq!(
            keys_for(
                true,
                open(ShelfChannel::X, ListTab::Settings, false),
                Channel::X
            ),
            None
        );
        assert_eq!(
            keys_for(
                true,
                open(ShelfChannel::X, ListTab::Columns, false),
                Channel::X
            )
            .as_deref(),
            Some("Tab")
        );
        assert_eq!(
            keys_for(true, open(ShelfChannel::X, ListTab::Set, false), Channel::X).as_deref(),
            Some("Tab Tab")
        );

        // Open list on another channel: channel key keeps current tab, then Tabs.
        assert_eq!(
            keys_for(
                true,
                open(ShelfChannel::X, ListTab::Settings, false),
                Channel::Y
            )
            .as_deref(),
            Some("y")
        );
        assert_eq!(
            keys_for(
                true,
                open(ShelfChannel::X, ListTab::Columns, false),
                Channel::Y
            )
            .as_deref(),
            Some("y Tab")
        );
        assert_eq!(
            keys_for(true, open(ShelfChannel::X, ListTab::Set, false), Channel::Y).as_deref(),
            Some("y Tab Tab")
        );

        // While typing inside the open list, no single-key navigation chip is shown.
        assert_eq!(
            keys_for(
                true,
                open(ShelfChannel::X, ListTab::Columns, true),
                Channel::Y
            ),
            None
        );
    }

    fn int_column(batches: &[arrow::record_batch::RecordBatch], name: &str) -> Vec<i64> {
        use arrow::array::Int64Array;
        let mut out = Vec::new();
        for batch in batches {
            let col = batch
                .column_by_name(name)
                .expect("column present")
                .as_any()
                .downcast_ref::<Int64Array>()
                .expect("i64 column");
            out.extend(col.values().iter().copied());
        }
        out.sort_unstable();
        out
    }

    /// A brush over a `TIMESTAMPTZ` axis writes UTC bounds
    /// (`ScalarValue::TimestampTzMicros`, cast from text with a `+00` offset
    /// rather than `AT TIME ZONE`, which needs the `icu` extension), so under
    /// a non-UTC session `TimeZone` (here `Australia/Sydney`, UTC+11 in
    /// January) the filtered chart keeps the exact brushed hours rather than
    /// shifting by the UTC offset.
    #[test]
    fn a_brush_over_times_with_a_time_zone_filters_in_utc_under_another_zone() {
        for x in [
            "at",
            "{ sql: '\"at\" + INTERVAL 1 HOUR - INTERVAL 1 HOUR' }",
        ] {
            let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    query: SELECT make_timestamp(1704067200000000 + i * 3600000000) AT TIME ZONE 'UTC' AS at, i AS v FROM range(48) r(i)
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: X_CHANNEL, y: v }
      - { select: intervalX, as: $brush }
    width: 480
    height: 240
  - plot:
      - { mark: dot, data: { from: t, filterBy: $brush }, x: at, y: v }
    width: 480
    height: 240
"#
        .replace("X_CHANNEL", x);
            let mut dash =
                crate::pipeline::LiveDashboard::load_str(&yaml, None).expect("spec loads");
            dash.coordinator()
                .session_mut()
                .set_time_zone("Australia/Sydney")
                .expect("set Sydney time zone");
            let composed = dash.present().expect("dashboard presents");
            let plot0 = &composed.plots[0];
            let binding = &plot0.gestures[0];
            assert_eq!(binding.x_bound, AxisBound::Time { zoned: true }, "{x}");

            let x_scale = plot0.scales.get(Channel::X).expect("x time scale");
            let hour_us = |h: i64| 1_704_067_200_000_000_i64 + h * 3_600_000_000;
            let px_of = |h: i64| plot0.rect.x + x_scale.map_f64(hour_us(h) as f64);
            let mid_y = plot0.data_area().y + plot0.data_area().height / 2.0;

            let drag = Drag {
                plot: 0,
                start: kurbo::Point::new(px_of(10), mid_y),
                current: kurbo::Point::new(px_of(14), mid_y),
                by: egui::Vec2::ZERO,
                move_from: None,
            };
            let interaction =
                resolve_gesture(binding, plot0, drag, None, None).expect("sweep resolves");
            let Interaction::Select { ref predicate, .. } = interaction else {
                panic!("expected Select interaction, got {interaction:?}");
            };
            let SqlPredicate::Interval { lo, hi, .. } = predicate else {
                panic!("expected Interval predicate, got {predicate:?}");
            };
            assert!(
                matches!(lo, ScalarValue::TimestampTzMicros(_))
                    && matches!(hi, ScalarValue::TimestampTzMicros(_)),
                "zoned axis must emit TimestampTzMicros bounds, got {lo:?} .. {hi:?}"
            );

            let after = dash.apply(interaction).expect("brush applies");
            assert!(
                after.plots[0].committed_rect.is_some(),
                "committed brush ink must draw for TimestampTzMicros bounds"
            );
            let filtered = dash
                .coordinator()
                .session_mut()
                .execute_mark(1)
                .expect("filtered mark executes");
            assert_eq!(int_column(&filtered, "v"), vec![10, 11, 12, 13, 14], "{x}");
        }
    }

    /// A calculated axis publishes in the type its rows are returned in, for a
    /// brush and a pan alike. A date cut as a number is an axis of numbers.
    #[test]
    fn a_calculated_time_axis_is_published_as_the_time_it_is_drawn_in() {
        let zoned = AxisBound::Time { zoned: true };
        for (x, bound) in [
            ("{ sql: '\"at\" + INTERVAL 1 HOUR' }", zoned),
            ("{ bin: at, interval: day }", zoned),
            ("{ bin: at, interval: number }", AxisBound::Number),
        ] {
            let yaml = r#"
params:
  brush: { select: crossfilter }
  xs: { select: intersect }
data:
  t:
    query: SELECT make_timestamp(1704067200000000 + i * 3600000000) AT TIME ZONE 'UTC' AS at, i AS v FROM range(48) r(i)
plot:
  - { mark: dot, data: { from: t }, x: X_CHANNEL, y: { max: v } }
  - { select: intervalX, as: $brush }
  - { select: panZoomX, x: $xs }
width: 400
height: 240
"#
            .replace("X_CHANNEL", x);
            let composed = crate::pipeline::compose_spec_str(&yaml, None).expect("spec composes");
            let plot = &composed.plots[0];
            assert_eq!(plot.gestures[0].x_bound, bound, "brush over {x}");
            assert_eq!(plot.pan_zoom[0].x_bound, bound, "pan over {x}");
        }
    }

    /// A `TIMESTAMPTZ` column on the y axis (`intervalY` and `intervalXY`)
    /// writes UTC bounds too, so filtering under `Australia/Sydney` keeps the
    /// exact brushed hours.
    #[test]
    fn a_y_brush_over_times_with_a_time_zone_filters_in_utc_under_another_zone() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    query: SELECT i AS v, make_timestamp(1704067200000000 + i * 3600000000) AT TIME ZONE 'UTC' AS at FROM range(48) r(i)
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: v, y: at }
      - { select: intervalY, as: $brush }
    width: 300
    height: 480
  - plot:
      - { mark: dot, data: { from: t, filterBy: $brush }, x: v, y: at }
    width: 300
    height: 480
"#;
        let mut dash = crate::pipeline::LiveDashboard::load_str(yaml, None).expect("spec loads");
        dash.coordinator()
            .session_mut()
            .set_time_zone("Australia/Sydney")
            .expect("set Sydney time zone");
        let composed = dash.present().expect("dashboard presents");
        let plot0 = &composed.plots[0];
        let binding = &plot0.gestures[0];
        assert_eq!(binding.y_bound, AxisBound::Time { zoned: true });

        let y_scale = plot0.scales.get(Channel::Y).expect("y time scale");
        let hour_us = |h: i64| 1_704_067_200_000_000_i64 + h * 3_600_000_000;
        let py_of = |h: i64| plot0.rect.y + y_scale.map_f64(hour_us(h) as f64);
        let mid_x = plot0.data_area().x + plot0.data_area().width / 2.0;

        let drag = Drag {
            plot: 0,
            start: kurbo::Point::new(mid_x, py_of(10)),
            current: kurbo::Point::new(mid_x, py_of(14)),
            by: egui::Vec2::ZERO,
            move_from: None,
        };
        let interaction =
            resolve_gesture(binding, plot0, drag, None, None).expect("sweep resolves");
        let Interaction::Select { ref predicate, .. } = interaction else {
            panic!("expected Select interaction");
        };
        assert!(
            matches!(
                predicate,
                SqlPredicate::Interval {
                    lo: ScalarValue::TimestampTzMicros(_),
                    hi: ScalarValue::TimestampTzMicros(_),
                    ..
                }
            ),
            "y brush on TIMESTAMPTZ must emit TimestampTzMicros, got {predicate:?}"
        );

        dash.apply(interaction).expect("brush applies");
        let filtered = dash
            .coordinator()
            .session_mut()
            .execute_mark(1)
            .expect("filtered mark executes");
        assert_eq!(int_column(&filtered, "v"), vec![10, 11, 12, 13, 14]);
    }

    /// Naive `TIMESTAMP` and `DATE` columns stay unzoned (`make_timestamp(us)`),
    /// so under `Australia/Sydney` DuckDB does not shift them by the local UTC
    /// offset either.
    #[test]
    fn a_brush_over_naive_times_and_dates_stays_unzoned_under_another_zone() {
        let cases = [
            (
                "naive TIMESTAMP",
                "SELECT make_timestamp(1704067200000000 + i * 3600000000) AS at, i AS v FROM range(48) r(i)",
                3_600_000_000_i64,
                10_i64,
                14_i64,
                vec![10, 11, 12, 13, 14],
            ),
            (
                "DATE",
                "SELECT DATE '2024-01-01' + i::INTEGER AS at, i AS v FROM range(30) r(i)",
                86_400_000_000_i64,
                5_i64,
                9_i64,
                vec![5, 6, 7, 8, 9],
            ),
        ];
        for (label, query, step_us, lo_i, hi_i, expected) in cases {
            let yaml = format!(
                "params:\n\
                 \x20 brush: {{ select: crossfilter }}\n\
                 data:\n\
                 \x20 t:\n\
                 \x20   query: {query}\n\
                 hconcat:\n\
                 \x20 - plot:\n\
                 \x20     - {{ mark: dot, data: {{ from: t }}, x: at, y: v }}\n\
                 \x20     - {{ select: intervalX, as: $brush }}\n\
                 \x20   width: 480\n\
                 \x20   height: 240\n\
                 \x20 - plot:\n\
                 \x20     - {{ mark: dot, data: {{ from: t, filterBy: $brush }}, x: at, y: v }}\n\
                 \x20   width: 480\n\
                 \x20   height: 240\n"
            );
            let mut dash =
                crate::pipeline::LiveDashboard::load_str(&yaml, None).expect("spec loads");
            dash.coordinator()
                .session_mut()
                .set_time_zone("Australia/Sydney")
                .expect("set Sydney time zone");
            let composed = dash.present().expect("dashboard presents");
            let plot0 = &composed.plots[0];
            let binding = &plot0.gestures[0];
            assert_eq!(
                binding.x_bound,
                AxisBound::Time { zoned: false },
                "{label} must be unzoned"
            );

            let x_scale = plot0.scales.get(Channel::X).expect("x time scale");
            let at_us = |k: i64| 1_704_067_200_000_000_i64 + k * step_us;
            let px_of = |k: i64| plot0.rect.x + x_scale.map_f64(at_us(k) as f64);
            let mid_y = plot0.data_area().y + plot0.data_area().height / 2.0;

            let drag = Drag {
                plot: 0,
                start: kurbo::Point::new(px_of(lo_i), mid_y),
                current: kurbo::Point::new(px_of(hi_i), mid_y),
                by: egui::Vec2::ZERO,
                move_from: None,
            };
            let interaction =
                resolve_gesture(binding, plot0, drag, None, None).expect("sweep resolves");
            let Interaction::Select { ref predicate, .. } = interaction else {
                panic!("{label}: expected Select");
            };
            assert!(
                matches!(
                    predicate,
                    SqlPredicate::Interval {
                        lo: ScalarValue::TimestampMicros(_),
                        hi: ScalarValue::TimestampMicros(_),
                        ..
                    }
                ),
                "{label}: expected naive TimestampMicros, got {predicate:?}"
            );

            dash.apply(interaction).expect("brush applies");
            let filtered = dash
                .coordinator()
                .session_mut()
                .execute_mark(1)
                .expect("filtered mark executes");
            assert_eq!(
                int_column(&filtered, "v"),
                expected,
                "{label}: wrong filtered rows under Australia/Sydney"
            );
        }
    }

    /// When a plot layers two marks with the same column name and different
    /// time types, the interactor reads the type of the mark nearest before it,
    /// matching `interactor_channels`.
    #[test]
    fn a_brush_over_zoned_times_uses_the_mark_before_the_interactor() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  naive:
    query: SELECT make_timestamp(1704067200000000 + i * 3600000000) AS at, i AS v FROM range(6) r(i)
  zoned:
    query: SELECT make_timestamp(1704067200000000 + i * 3600000000) AT TIME ZONE 'UTC' AS at, i AS v FROM range(6) r(i)
plot:
  - { mark: dot, data: { from: naive }, x: at, y: v }
  - { mark: dot, data: { from: zoned }, x: at, y: v }
  - { select: intervalX, as: $brush }
width: 400
height: 240
"#;
        let composed = crate::pipeline::compose_spec_str(yaml, None).expect("spec composes");
        let binding = &composed.plots[0].gestures[0];
        assert_eq!(binding.x_bound, AxisBound::Time { zoned: true });
    }

    /// On bars a click selects, a click above a short one is on the empty space,
    /// as it is for the selection, which such a click clears.
    #[test]
    fn a_click_above_a_short_bar_is_on_the_space() {
        let text = "data:\n  t:\n    - { kind: a, n: 2 }\n    - { kind: b, n: 10 }\nplot:\n  \
                    - { mark: barY, data: { from: t }, x: kind, y: n }\n  \
                    - { select: toggleX, as: $picked }\nwidth: 400\nheight: 300\n";
        let mut live = crate::pipeline::LiveDashboard::load_str(text, None).expect("it loads");
        let composed = live.present().expect("it draws");
        let mut doc = ChartDoc::headless(composed);
        doc.attach_live(live);
        let area = doc.composed.plots[HERO_PLOT].data_area();
        let mut clicked = |across: f64, down: f64| {
            let p = kurbo::Point::new(area.x + area.width * across, area.y + area.height * down);
            part_clicked(&mut doc, PartPress::Body(p), p).expect("a click")
        };
        assert_eq!(clicked(0.25, 0.3).part, Part::Space, "above the short bar");
        assert_eq!(clicked(0.25, 0.95).part, Part::Marks, "on the short bar");
        assert_eq!(clicked(0.75, 0.3).part, Part::Marks, "on the tall bar");
        assert!(!clicked(0.75, 0.3).keys, "the selection keeps the keys");
    }

    /// Shapes with a tip are asked what is under a click. Shapes with none
    /// cannot say, so a click among them is on the marks.
    #[test]
    fn a_click_on_shapes_that_answer_nothing_is_on_the_marks() {
        let part = |tip: &str, across: f64| {
            let text = format!(
                "data:\n  t:\n    - {{ v: 1.5, geom: '{{\"type\":\"Polygon\",\"coordinates\":\
                 [[[0,0],[10,0],[10,30],[0,30],[0,0]]]}}' }}\n    \
                 - {{ v: 2.5, geom: '{{\"type\":\"Polygon\",\"coordinates\":\
                 [[[30,0],[40,0],[40,30],[30,30],[30,0]]]}}' }}\nplot:\n  \
                 - {{ mark: geo, data: {{ from: t }}, fill: v{tip} }}\nwidth: 400\nheight: 300\n"
            );
            let mut live = crate::pipeline::LiveDashboard::load_str(&text, None).expect("loads");
            let composed = live.present().expect("it draws");
            let mut doc = ChartDoc::headless(composed);
            doc.attach_live(live);
            let area = doc.composed.plots[HERO_PLOT].data_area();
            assert!(doc.composed.plots[HERO_PLOT].shapes.is_some());
            let p = kurbo::Point::new(area.x + area.width * across, area.y + area.height * 0.5);
            part_clicked(&mut doc, PartPress::Body(p), p)
                .expect("a click")
                .part
        };
        assert_eq!(part(", tip: true", 0.5), Part::Space, "between the shapes");
        assert_eq!(part(", tip: true", 0.15), Part::Marks, "on a shape");
        assert_eq!(part("", 0.15), Part::Marks);
        assert_eq!(part("", 0.5), Part::Marks);
    }

    #[test]
    fn struct_field_histogram_matches_binned_axis_and_preserves_hover_formatting() {
        let yaml = r#"
data:
  t:
    query: "SELECT struct_pack(margin := i * 1.5) AS category FROM range(10) r(i)"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: { sql: '"category"."margin"' } }
    y: { count: }
width: 400
height: 240
"#;
        let composed = crate::pipeline::compose_spec_str(yaml, None).expect("spec composes");
        let plot = &composed.plots[0];
        assert_eq!(binned_axis(plot, "category.margin"), Some(PlotAxis::X));
        assert_eq!(binned_axis(plot, "margin"), None);

        let scaled_struct_yaml = r#"
data:
  t:
    query: "SELECT struct_pack(revenue := (i + 1) * 1e9) AS category FROM range(10) r(i)"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: { sql: '"category"."revenue" / 1e9' } }
    y: { count: }
width: 400
height: 240
"#;
        let scaled_struct_composed =
            crate::pipeline::compose_spec_str(scaled_struct_yaml, None).expect("spec composes");
        let scaled_struct_plot = &scaled_struct_composed.plots[0];
        assert_eq!(
            binned_axis(scaled_struct_plot, "category.revenue"),
            Some(PlotAxis::X)
        );
        assert_eq!(binned_axis(scaled_struct_plot, "revenue"), None);

        let scaled_top_yaml = r#"
data:
  t:
    query: "SELECT (i + 1) * 1e9 AS revenue FROM range(10) r(i)"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: { sql: '"revenue" / 1e9' } }
    y: { count: }
width: 400
height: 240
"#;
        let scaled_top_composed =
            crate::pipeline::compose_spec_str(scaled_top_yaml, None).expect("spec composes");
        let scaled_top_plot = &scaled_top_composed.plots[0];
        assert_eq!(binned_axis(scaled_top_plot, "revenue"), Some(PlotAxis::X));
        assert_eq!(binned_axis(scaled_top_plot, "other"), None);

        let currency = crate::representation::Representation {
            symbol: Some("$".to_string()),
            ..crate::representation::Representation::default()
        };
        let mut shown = crate::data_grid::Shown::new();
        shown.insert("category.margin".to_string(), currency);

        let unscaled_read = brightfield_engine::nearest::BinRead {
            source_column: "category.margin".to_string(),
            low: 10.0,
            high: 20.0,
            step: 10.0,
            count: 4,
            group: None,
        };
        let tick_formats = brightfield_spec::layout::TickFormats::default();
        let unscaled_lines = bin_hover_lines(
            &shown,
            None,
            &tick_formats,
            BinHoverAxis {
                axis: Channel::X,
                expression: Some("\"category\".\"margin\""),
                nonlinear_bin: false,
                normalised_stack: false,
                on_time: false,
            },
            &unscaled_read,
        );
        assert!(
            unscaled_lines[0].starts_with("category.margin: $"),
            "unscaled struct bin hover must keep currency representation: {unscaled_lines:?}"
        );

        let scaled_currency = crate::representation::Representation {
            symbol: Some("$".to_string()),
            scale: Some(crate::representation::Scale {
                divisor: 1e9,
                unit: "bn",
            }),
            ..crate::representation::Representation::default()
        };
        shown.insert("category.revenue".to_string(), scaled_currency);
        let scaled_read = brightfield_engine::nearest::BinRead {
            source_column: "category.revenue".to_string(),
            low: 1.0,
            high: 2.0,
            step: 1.0,
            count: 3,
            group: None,
        };
        let scaled_lines = bin_hover_lines(
            &shown,
            None,
            &tick_formats,
            BinHoverAxis {
                axis: Channel::X,
                expression: Some("\"category\".\"revenue\" / 1e9"),
                nonlinear_bin: false,
                normalised_stack: false,
                on_time: false,
            },
            &scaled_read,
        );
        assert!(
            scaled_lines[0].starts_with("category.revenue: $") && scaled_lines[0].contains("bn"),
            "scaled struct bin hover must format scaled currency: {scaled_lines:?}"
        );

        // Arbitrary compound expressions drop column representation.
        let compound_lines = bin_hover_lines(
            &shown,
            None,
            &tick_formats,
            BinHoverAxis {
                axis: Channel::X,
                expression: Some("\"category\".\"margin\" * 2"),
                nonlinear_bin: false,
                normalised_stack: false,
                on_time: false,
            },
            &unscaled_read,
        );
        assert!(
            !compound_lines[0].contains('$'),
            "compound struct expression must not reuse raw column representation: {compound_lines:?}"
        );
    }
}

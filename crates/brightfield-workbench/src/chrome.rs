//! The one drawing file.
//!
//! Every pixel of chrome in the workbench is painted here: the pane frame and
//! its header band, the breadcrumb, the toolbar row, the status rail, the
//! empty state, the focus ring and the selection wash. Nowhere else in the
//! workspace may draw any of those, and the framework helps as far as it can:
//! an [`crate::Item`] is handed a `Ui` whose `max_rect` *and* clip rect both
//! start below the header band, so anything the item paints through that `Ui`
//! is clipped away. That is a clip, not a capability boundary — see
//! [`pane_frame`] for what it does and does not reach.
//!
//! # The rules this file encodes
//!
//! - **One colour boundary.** [`colour`] is the only place a design token
//!   becomes an `egui::Color32`. Everything else composes it. There are no
//!   literal colours in this crate.
//! - **One geometry ladder.** Row heights, control heights, icon sizes, text
//!   size and padding all come from `meridian_design::control::binding(row)`
//!   as a set, so a row's contents cannot drift apart from its height.
//!   Nothing here computes a dimension from a number typed at a call site.
//! - **One name per pane.** A pane whose parent is a tab container has its
//!   title drawn by the strip directly above it, so its header band is
//!   suppressed; anywhere else the header band is the only name the pane has.
//!   That rule is mechanical, and it replaces three hand-written headers that
//!   had drifted into three different treatments of the same idea.
//! - **One accent.** The interaction accent is reserved for interaction —
//!   focus and selection. A pane that wants to say "good" or "warning" says
//!   so with a [`Tone`], and this file decides what that looks like.
//! - **No headings.** All chrome text is the 12px UI size. The two top bars
//!   this crate replaces differed by four pixels because one used a heading
//!   and the other did not, and nobody had decided that.
//! - **Two tones, and no line between regions.** The bands and the ground
//!   between regions are `surfaces.frame`; content stands on that ground as
//!   sheets of `surfaces.raised` with [`radius::PANEL`] corners, a
//!   [`region_gap`] apart. The step in tone is what separates two regions, so
//!   a sheet has no outline. Rules stay inside a sheet: the divider under a
//!   header band or a strip, and a row's hairline.
//!
//! # Not here yet
//!
//! Icon glyphs. [`crate::subject::Icon`] is a name, and the Meridian icon set has not landed
//! in this workspace; the private `icon_slot` helper therefore reserves the
//! icon's box from the row's binding without painting into it, so layout is
//! already correct and adding the set is a paint change rather than a reflow.
//! The shell-level `top_bar`, the modal card, and the list/grid row primitives
//! land with their first callers rather than being written speculatively here.
//!
//! # What the chrome is for
//!
//! `docs/chrome.md` says what the window's chrome is for and what each region
//! carries. Its rule for this file is that Brightfield draws no stand-in for a
//! component the design system does not have yet.

use meridian_design::{control, focus, radius, semantic, spacing, typography, viz, Rgba};

use crate::arrangement::RegionFrame;
use crate::item::PaneKey;
use crate::subject::{
    Action, Affordance, Crumb, EmptyState, HideAffordance, StatusEntry, StatusSide, Subject, Tone,
    ToolbarEntry, ToolbarLocation, Verb,
};
use crate::Mode;

/// The header band's rung. The grid rung rather than the dense one because a
/// header carries an inline control (the dirty marker, and shortly a pane
/// menu), and the dense rung's 18px control misses the pointer-target floor.
const HEADER_ROW: f32 = spacing::ROW_GRID;

/// The header band's height, in logical points.
///
/// Uses [`spacing::BAND_HEIGHT`] (`36` pt), matching the title and status bands
/// and fitting an 18 pt screen title beside `CHROME_MD` (`28` pt) controls.
///
/// Public because a shell that sizes a window around a pane's *content* has to
/// know what the chrome above that content costs, and the alternative — a shell
/// keeping its own copy of this number — is exactly the drift this crate exists
/// to end. [`pane_frame`] reads it too, so there is one declaration.
#[must_use]
pub const fn header_band_height() -> f32 {
    spacing::BAND_HEIGHT
}

/// The inset [`pane_frame`] leaves between a pane's outer rect and the content
/// rect it hands the item, on **every** side.
///
/// The panel padding, widened to the focus ring's bleed if that were ever the
/// larger of the two — the ring is painted inside the pane, so its bleed is
/// reserved here rather than clipped away at the moment it matters.
///
/// Public for the same reason [`header_band_height`] is: a window sized to fit
/// a fixed-size raster has to budget for it, and budgeting for it by writing
/// `12.0` at the call site is how the two answers drift apart.
#[must_use]
pub fn pane_content_inset() -> f32 {
    spacing::PANEL_PADDING.max(focus::RING_BLEED)
}

// ---------------------------------------------------------------------------
// The colour boundary
// ---------------------------------------------------------------------------

/// The **one** conversion from a Meridian token to an egui colour.
///
/// Tokens are sRGB with straight alpha in 0–1; `Color32` is gamma sRGB with
/// straight alpha in 0–255. Keeping this in one function is what makes "is
/// this colour a token?" answerable by grep.
#[must_use]
pub fn colour(c: Rgba) -> egui::Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(q(c.r), q(c.g), q(c.b), q(c.a))
}

/// What a [`Tone`] looks like.
///
/// [`Tone::Accent`] resolves to the focus border and nothing else, which is
/// the mechanism behind "one accent, reserved for interaction": a pane that
/// wants to draw attention has `Good`, `Warning` and `Critical` available and
/// cannot quietly appropriate the interaction colour for emphasis.
#[must_use]
pub fn tone_colour(tone: Tone, mode: Mode) -> egui::Color32 {
    let sem = semantic(mode.is_dark());
    match tone {
        Tone::Neutral => colour(sem.text.secondary),
        Tone::Accent => colour(sem.borders.focus),
        Tone::Good => colour(meridian_design::viz::STATUS.good),
        Tone::Warning => colour(meridian_design::viz::STATUS.warning),
        Tone::Critical => colour(meridian_design::viz::STATUS.critical),
    }
}

/// The label ink a toggled-on toolbar entry takes.
///
/// Split out because it is the whole of the disabled-toggle rule and a rule
/// worth naming: the on-state is drawn *after* the button, so it is the last
/// thing to touch those pixels and it alone decides whether the control still
/// reads as unavailable.
fn toggle_ink(enabled: bool, mode: Mode) -> Rgba {
    let sem = semantic(mode.is_dark());
    if enabled {
        sem.text.primary
    } else {
        sem.text.disabled
    }
}

fn ui_font() -> egui::FontId {
    egui::FontId::proportional(typography::UI_SIZE)
}

/// Monospace UI font for numeric status counts (including while `· working`
/// is shown via `ActivityIndicator`) so rolling digits keep stable tabular
/// width without shifting adjacent status entries horizontally.
fn status_entry_font(entry: &StatusEntry) -> egui::FontId {
    if matches!(
        entry.id,
        "status-count" | "chart-selected-rows" | crate::activity::ActivityIndicator::ID
    ) {
        egui::FontId::monospace(typography::UI_SIZE)
    } else {
        ui_font()
    }
}

/// A small proportional face, for chrome that names something beside the UI
/// text rather than as part of it — [`rail_stub`]'s own label.
fn label_font() -> egui::FontId {
    egui::FontId::proportional(typography::CHART_LABEL_SIZE)
}

/// The default mark colour for `mode` — the ink [`rail_stub`]'s selection dot
/// draws in, copying the shape [`tone_colour`] resolves a semantic token by.
#[must_use]
pub fn mark_colour(mode: Mode) -> egui::Color32 {
    if mode.is_dark() {
        colour(viz::MARK_DEFAULT_DARK)
    } else {
        colour(viz::MARK_DEFAULT_LIGHT)
    }
}

// ---------------------------------------------------------------------------
// The region frames
// ---------------------------------------------------------------------------
//
// One function per kind of region, and the frame each returns is what the
// shell's draw path hands the panel. The shape is `re_ui`'s — a function that
// answers "what does a band look like" rather than a palette of colours a
// call site assembles one from. What each is used by is declared in
// `crate::arrangement`: a `Region` names its `RegionFrame`, and
// `region_frame` below is where that name becomes an `egui::Frame`.
//
// Before these existed the bands took whatever frame egui defaults a panel
// to and the rails built one inline in the draw path, so "does this region
// have a style?" was a question with no object to ask it of. The values did
// not move when they were named: the band margin below is the same measure
// egui's own default carries, said on the spacing ladder instead of as two
// numbers inside egui.

/// The inner margin a band leaves around its row of chrome — wider across
/// than down, because a band is one row tall and its content is a line.
///
/// On the spacing ladder rather than typed at the frame: a band's padding is
/// a box-model measure like any other, and the ladder is what stops the next
/// band being inset by a number somebody liked the look of.
#[must_use]
pub fn band_margin() -> egui::Margin {
    egui::Margin::symmetric(spacing::SPACE_4 as i8, spacing::SPACE_1 as i8)
}

/// The padding a region leaves around an occupant that brings none of its
/// own.
///
/// A pane brings [`pane_content_inset`]; the front door and anything else
/// drawn straight onto a region take this. Named for the same reason
/// [`header_band_height`] is: a window arithmetic that has to subtract it
/// cannot read it out of a literal at one call site.
#[must_use]
pub const fn view_padding() -> f32 {
    spacing::SPACE_4
}

/// The gap between two neighbouring sheets, in logical points.
///
/// The one number the window's gaps are derived from. A region that holds a
/// sheet insets it by [`sheet_inset`], half of this, inside its own
/// rectangle, so two neighbours stand this far apart and the declared regions
/// still tile the window. The canvas's split stands its two sheets the whole
/// of it apart, and a sheet on the window's own left or right edge stands the
/// whole of it in ([`sheet_margin`]).
#[must_use]
pub const fn region_gap() -> f32 {
    spacing::SPACE_3
}

/// What a region leaves between its own rectangle and the sheet it holds, on
/// a side it shares with a neighbour: half of [`region_gap`].
#[must_use]
pub const fn sheet_inset() -> f32 {
    region_gap() / 2.0
}

/// What a side rail's margin takes out of its width: the whole gap at the
/// window's edge and half of it towards the canvas ([`sheet_margin`]).
///
/// A side rail declares its extents with this added, so the sheet it stands
/// on the frame keeps the width the rail's rows were laid out for.
#[must_use]
pub const fn side_rail_gaps() -> f32 {
    region_gap() + sheet_inset()
}

/// What the bottom rail's margin takes out of its height: half the gap above
/// its sheet and half below.
#[must_use]
pub const fn bottom_rail_gaps() -> f32 {
    2.0 * sheet_inset()
}

/// Which of a region's sides lie on the window's own edge.
///
/// The title band runs the window's width above every rail and the canvas, so
/// no sheet meets the window's top. The status band runs below them wherever
/// it is drawn; the front door draws none, and its sheets meet the window's
/// foot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowSides {
    /// The region's left side is the window's left edge.
    pub left: bool,
    /// The region's right side is the window's right edge.
    pub right: bool,
    /// The region's foot is the window's bottom edge: no band is drawn below
    /// it.
    pub bottom: bool,
}

impl WindowSides {
    /// A region with a neighbour on both sides.
    pub const NONE: Self = Self {
        left: false,
        right: false,
        bottom: false,
    };
    /// A region whose left side is the window's.
    pub const LEFT: Self = Self {
        left: true,
        right: false,
        bottom: false,
    };
    /// A region whose right side is the window's.
    pub const RIGHT: Self = Self {
        left: false,
        right: true,
        bottom: false,
    };
    /// A region that runs the window's width.
    pub const BOTH: Self = Self {
        left: true,
        right: true,
        bottom: false,
    };

    /// These sides, for a region with no band below it: its foot is the
    /// window's bottom edge too.
    #[must_use]
    pub const fn at_the_foot(self) -> Self {
        Self {
            bottom: true,
            ..self
        }
    }
}

/// The margin a region leaves round its sheet: [`sheet_inset`] on a side it
/// shares with a neighbour, and the whole [`region_gap`] on a side that is the
/// window's own edge, where no neighbour brings the other half.
#[must_use]
pub fn sheet_margin(at: WindowSides) -> egui::Margin {
    let side = |window: bool| {
        if window {
            region_gap() as i8
        } else {
            sheet_inset() as i8
        }
    };
    egui::Margin {
        left: side(at.left),
        right: side(at.right),
        top: sheet_inset() as i8,
        bottom: side(at.bottom),
    }
}

/// The frame tone, as a frame with no inset: what a region draws in when its
/// content stands straight on the window's frame.
///
/// A band is this with [`band_margin`]. A side rail collapsed to its stub, or
/// to the thin column of step marks, is this alone: it holds no sheet, so it
/// leaves no gap round one.
pub fn ground_frame(mode: Mode) -> egui::Frame {
    egui::Frame::new().fill(colour(semantic(mode.is_dark()).surfaces.frame))
}

/// The frame a band draws in: the frame tone, inset by [`band_margin`].
pub fn band_frame(mode: Mode) -> egui::Frame {
    ground_frame(mode).inner_margin(band_margin())
}

/// The frame a rail draws in: the frame tone, with [`sheet_margin`] left
/// round the sheet the rail stands on it.
///
/// The margin is inside the rail's own rectangle, so the rectangle a rail
/// declares and the one it is drawn in stay the same and the gap between two
/// regions belongs half to each. The rail's sheet is painted by [`sheet`]
/// over what the margin leaves; its strip and its pane are measured from
/// that. A rail on the window's own edge passes its side to [`sheet_margin`]
/// and sets the result on this frame.
pub fn rail_frame(mode: Mode) -> egui::Frame {
    ground_frame(mode).inner_margin(sheet_margin(WindowSides::NONE))
}

/// The frame the canvas draws in.
///
/// The same box as [`rail_frame`] today, and a separate function rather than
/// a call to it: the canvas is the one region whose extent is subtraction,
/// and a change to how a rail is boxed should have to be made deliberately
/// here rather than arriving as a side effect.
pub fn canvas_frame(mode: Mode) -> egui::Frame {
    ground_frame(mode).inner_margin(sheet_margin(WindowSides::NONE))
}

/// The frame a floating region draws in: the status bar's own fill.
///
/// Deliberately not the panel fill. An overlay takes no space from its
/// siblings, so the only thing that says it is a layer rather than part of
/// the window is how it is painted.
///
/// Takes a [`Mode`] rather than a `Ui` because the layer this frames is
/// anchored to the window rather than nested in a panel, so there is no
/// parent `Ui` whose visuals it should inherit.
pub fn overlay_frame(mode: Mode) -> egui::Frame {
    egui::Frame::new().fill(colour(
        semantic(mode.is_dark()).containers.status_bar_background,
    ))
}

/// The frame a region with no declared style draws in: none at all.
///
/// [`RegionFrame::Unstyled`] is the honesty device rather than a treatment,
/// so this is deliberately not a plausible-looking default. A region that
/// reaches it draws with no fill and no inset, which reads as unfinished on
/// screen — which is the point, and is why
/// `audit_arrangement` refuses one in a shipped arrangement.
pub const fn unstyled_frame() -> egui::Frame {
    egui::Frame::NONE
}

/// The frame a region declares, resolved.
///
/// The one place a [`RegionFrame`] becomes an `egui::Frame`, and the reason
/// the enum is safe to grow: this match is exhaustive, so a variant added
/// without a function beside it does not compile.
pub fn region_frame(frame: RegionFrame, mode: Mode) -> egui::Frame {
    match frame {
        RegionFrame::Band => band_frame(mode),
        RegionFrame::Rail => rail_frame(mode),
        RegionFrame::Canvas => canvas_frame(mode),
        RegionFrame::Overlay => overlay_frame(mode),
        RegionFrame::Unstyled => unstyled_frame(),
    }
}

// ---------------------------------------------------------------------------
// The pane frame
// ---------------------------------------------------------------------------

/// The rung a sheet's corners draw at: [`pane_frame`]'s fill, a rail's
/// [`sheet`], and [`orphan_pane`]'s fill for a tile whose item is missing.
///
/// [`radius::PANEL`]. A sheet stands on the frame tone with a [`region_gap`]
/// between it and the next, so a rounded corner shows the frame through it
/// and not another pane. Floating
/// chrome (the command palette, the help sheet, popovers) takes the same rung
/// through `meridian_egui`'s own modal frame.
const SHEET_RADIUS: f32 = radius::PANEL;

/// A sheet's corners where only its head is rounded: a strip or a header
/// band, whose foot runs on into the body under it.
///
/// Public for a band the shell draws as the head of a sheet, which a fill
/// with four square corners would square off.
#[must_use]
pub fn sheet_head_corners() -> egui::CornerRadius {
    let r = SHEET_RADIUS as u8;
    egui::CornerRadius {
        nw: r,
        ne: r,
        sw: 0,
        se: 0,
    }
}

/// A sheet's corners where only its foot is rounded: a pane drawn under a
/// strip, whose head carries on from the strip above it.
///
/// Public for an occupant that paints the foot of its rail's sheet in a
/// colour of its own palette, where [`sheet_foot`] paints the sheet's.
#[must_use]
pub fn sheet_foot_corners() -> egui::CornerRadius {
    let r = SHEET_RADIUS as u8;
    egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: r,
        se: r,
    }
}

/// Paint `band` as the head of a sheet whose body is the pane drawn directly
/// under it: the raised tone, rounded at the band's head, and carried a
/// corner's depth down at either end of its foot.
///
/// The pane under the band paints a sheet of its own with four rounded
/// corners. Where the band's foot meets it, the pane's two outer corners would
/// each leave a notch of the frame's tone, so those two are filled here. A
/// pane group's inner corners, on its own gap, stay round.
pub fn sheet_head(painter: &egui::Painter, band: egui::Rect, mode: Mode) {
    let raised = colour(semantic(mode.is_dark()).surfaces.raised);
    painter.rect_filled(band, sheet_head_corners(), raised);
    let corner = egui::Vec2::splat(SHEET_RADIUS);
    for left in [band.left(), band.right() - SHEET_RADIUS] {
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(left, band.bottom()), corner),
            radius::NONE,
            raised,
        );
    }
}

/// Paint a sheet over `rect`: the raised tone at the sheet's corner, and no
/// outline.
///
/// What content stands on. A rail paints one over the whole of what its
/// frame's margin leaves and draws its strip and its pane on it; the canvas
/// does the same under an occupant that is not a pane. A pane drawn through
/// [`pane_frame`] paints its own.
pub fn sheet(painter: &egui::Painter, rect: egui::Rect, mode: Mode) {
    let sem = semantic(mode.is_dark());
    painter.rect_filled(rect, SHEET_RADIUS, colour(sem.surfaces.raised));
}

/// Paint the part of a sheet that stands under its strip over `rect`: the
/// raised tone, square at its head where it carries on from the strip and
/// rounded at its foot as the sheet is.
///
/// For a rail's occupant that paints its own ground and is no pane. A fill
/// with four square corners there would cover the sheet's rounded foot.
pub fn sheet_foot(painter: &egui::Painter, rect: egui::Rect, mode: Mode) {
    let sem = semantic(mode.is_dark());
    painter.rect_filled(rect, sheet_foot_corners(), colour(sem.surfaces.raised));
}

/// Draw a pane's frame and return the `Ui` its item may draw into.
///
/// The frame is a sheet: the raised tone with the sheet's corners and no
/// outline. A pane with a header is a whole sheet, rounded at each corner. A
/// pane without one stands under the strip that names it, so its head is
/// square and carries on from the strip, and only its foot is rounded.
///
/// `header` is the de-duplication rule already decided by the caller: `false`
/// when the pane's parent is a tab container, because the strip above it is
/// already showing the title.
///
/// The returned `Ui`'s `max_rect` **and** its clip rect are both the content
/// rect *below* the header band and inside the panel padding.
///
/// **This is a default, not an enforcement, and the distinction matters
/// because a lot of code will be written against it.** A pane that simply
/// draws — `ui.painter()`, its widgets, any nested `Ui` derived from it — is
/// clipped to the content rect and cannot reach the header band. `max_rect`
/// alone would not do that: `Ui::new_child` clones the parent's painter and
/// leaves its clip rect untouched, so `max_rect` seeds layout only, and the
/// [`Ui::shrink_clip_rect`](egui::Ui::shrink_clip_rect) below is what makes
/// the default hold.
///
/// A pane that *sets out* to escape can. `Ui::set_clip_rect` widens the clip
/// on the very `&mut Ui` the item is handed; `egui::Area`, `egui::Window` and
/// `ctx.layer_painter` take a fresh layer from the `Context` entirely. egui
/// offers no way to withhold any of that from a `&mut Ui` holder, and no
/// phrasing of this comment will change it.
///
/// So the honest statement is: **a pane cannot draw a header by accident**,
/// and the contract tests pin that. A pane that means to draw one is a code
/// review, and the reason to expect review to be enough is that no [`Subject`]
/// field asks for a header — a pane wanting one is already off the contract.
pub fn pane_frame(ui: &mut egui::Ui, subject: &Subject, header: bool, mode: Mode) -> egui::Ui {
    pane_frame_drawn(ui, subject, header, mode).0
}

/// [`pane_frame`], and what its header did this frame: a click on a linked
/// crumb or on an activity, and where each was drawn.
///
/// A pane drawn with `header: false` reports [`HeaderDrawn::default`].
pub fn pane_frame_drawn(
    ui: &mut egui::Ui,
    subject: &Subject,
    header: bool,
    mode: Mode,
) -> (egui::Ui, HeaderDrawn) {
    let sem = semantic(mode.is_dark());
    let outer = ui.max_rect();

    let corners = if header {
        egui::CornerRadius::same(SHEET_RADIUS as u8)
    } else {
        sheet_foot_corners()
    };
    ui.painter()
        .rect_filled(outer, corners, colour(sem.surfaces.raised));

    let mut content = outer;
    let mut drawn = HeaderDrawn::default();
    if header {
        let row =
            egui::Rect::from_min_size(outer.min, egui::vec2(outer.width(), header_band_height()));
        drawn = header_band(ui, row, subject, mode);
        content.min.y = drawn.claim.as_ref().map_or(row.bottom(), |c| c.bottom);
    }

    let content = content.shrink(pane_content_inset());

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(*ui.layout()),
    );
    // `max_rect` seeds the `Placer` and nothing else — `new_child` clones the
    // parent's painter, clip rect included, so without this line a pane could
    // paint straight over the header band with `ui.painter()`. Shrinking the
    // clip is what turns the doc comment above into a measured fact.
    child.shrink_clip_rect(content);
    (child, drawn)
}

// ---------------------------------------------------------------------------
// The region controls: a rail's selector strip, and the canvas's one toggle
// ---------------------------------------------------------------------------

/// The height of a rail's selector strip, in logical points.
///
/// The grid rung, because the names in it are pointer targets. It is a split
/// of the rail's rect rather than something painted inside the rail's body.
/// A side rail collapsed to this many points of *width* keeps the measure and
/// loses the names, which is what [`rail_stub`] draws. The bottom rail keeps
/// nothing when it is collapsed.
///
/// Which regions collapse, and to what, is declared in
/// [`crate::arrangement`], not decided here — see [`Collapse`] there.
///
/// [`Collapse`]: crate::arrangement::Collapse
#[must_use]
pub const fn rail_selector_height() -> f32 {
    spacing::ROW_GRID
}

/// Which way a rail's collapse control points: the direction the rail moves
/// when it is clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caret {
    /// Points up.
    Up,
    /// Points down.
    Down,
    /// Points left.
    Left,
    /// Points right.
    Right,
}

/// How a control's name reaches a reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedBy {
    /// The words drawn on the control are its name.
    Label,
    /// The control draws no words that name it — a caret, a mark, a chip
    /// whose one word is ambiguous — so its name is the hover text over it.
    Hover,
}

/// One control a frame drew: where a pointer takes it, and the name a
/// stranger reads for it.
///
/// Recorded by the drawing that interacts the control, from the same value it
/// paints, so the name a test reads and the name on the screen are one
/// string rather than two spellings free to drift.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedControl {
    /// The rect a pointer has to be inside to take the control.
    pub rect: egui::Rect,
    /// The control's name: its label, or its hover text, as [`Self::by`]
    /// says.
    pub name: String,
    /// Whether [`Self::name`] is drawn on the control or offered on hover.
    pub by: NamedBy,
}

impl NamedControl {
    /// A control whose drawn words are its name.
    #[must_use]
    pub fn labelled(rect: egui::Rect, name: impl Into<String>) -> Self {
        Self {
            rect,
            name: name.into(),
            by: NamedBy::Label,
        }
    }

    /// A control named by the hover text over it.
    #[must_use]
    pub fn hovered(rect: egui::Rect, name: impl Into<String>) -> Self {
        Self {
            rect,
            name: name.into(),
            by: NamedBy::Hover,
        }
    }
}

/// A rail's collapse control, as the caller declares it: which way its caret
/// points, and the words hovering it offers.
///
/// The words are the caller's because the rail's name is: this file draws the
/// caret for any rail and knows none of them by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Collapse<'a> {
    /// Which way the caret points.
    pub caret: Caret,
    /// What hovering the control says. A caret draws no words, so this is
    /// the whole of the control's name.
    pub hint: &'a str,
    /// The word a strip draws the control as, in place of the caret: a quiet
    /// button at the strip's trailing end, named by this word, with
    /// [`Self::hint`] and [`Self::key`] offered on hover. A stub and a thin
    /// head draw the caret whatever this says.
    pub word: Option<&'a str>,
    /// The key that does what the control does, named on hover beside
    /// [`Self::hint`] where the control is drawn as a word.
    pub key: Option<&'a str>,
}

impl<'a> Collapse<'a> {
    /// The control as a caret, named by `hint` on hover.
    #[must_use]
    pub const fn caret(caret: Caret, hint: &'a str) -> Self {
        Self {
            caret,
            hint,
            word: None,
            key: None,
        }
    }
}

/// What one frame of a rail's strip drew, and what the pointer did to it.
///
/// Returned rather than kept: a test aims a click at a rect the frame reports,
/// and a control nobody can find is indistinguishable from one that is not
/// drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct StripDrawn {
    /// The strip's outer rect.
    pub rect: egui::Rect,
    /// One rect per name, in the order they were offered.
    pub names: Vec<egui::Rect>,
    /// Where the collapse control drew, on a rail that declares one.
    pub control: Option<egui::Rect>,
    /// Where the trailing summary drew, on a strip that was given one.
    ///
    /// Content of the strip rather than a control: it is not a pointer target
    /// and it takes its room out of the same trailing end the control does,
    /// so a name that would reach under it is dropped by the rule the control
    /// already imposes.
    pub summary: Option<egui::Rect>,
    /// Where the trailing keycap drew, on a strip that was given one — see
    /// [`Trailing::keycap`].
    pub keycap: Option<egui::Rect>,
    /// Where the trailing action drew, on a strip that was given one — see
    /// [`StripAction`].
    pub action: Option<egui::Rect>,
    /// Whether the pointer took the trailing action this frame. Never `true`
    /// for an action drawn disabled.
    pub acted: bool,
    /// The name the pointer picked this frame.
    pub picked: Option<usize>,
    /// Whether the pointer clicked the collapse control this frame.
    pub toggled: bool,
    /// Where [`rail_stub`]'s rotated label landed, on a stub drawn with one
    /// — the label's **visual** bounding rect, after rotation, so a reader of
    /// this field does not re-derive the rotation to ask where the words
    /// actually are. `None` on a strip [`rail_selector`] drew, or on a stub
    /// [`rail_stub`] drew with its `label` argument `None`.
    pub stub_label: Option<egui::Rect>,
    /// Where [`rail_stub`]'s selection dot landed, on a stub whose label
    /// carried a selection. `None` on a strip with no dot drawn, which is the
    /// answer for a stub with a name and an unselected rail alike.
    pub stub_dot: Option<egui::Pos2>,
    /// The strip's controls with their names, in the order drawn: the
    /// collapse control by its [`Collapse::hint`], the trailing action by its
    /// label, then each name drawn by its own words — the same rects as
    /// [`Self::control`], [`Self::action`] and [`Self::names`].
    pub controls: Vec<NamedControl>,
}

/// What a strip carries at its trailing end, left of its collapse control.
///
/// Three things, each optional and each the caller's answer rather than this
/// file's: a line of the rail's own content, the key that opens and closes
/// the rail, and a verb that changes what that line says.
/// The navigator and inspector rails draw `Trailing::default()`, a strip with
/// no summary, keycap or action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trailing<'a> {
    /// A line of the rail's own content, drawn in muted ink against the
    /// trailing end.
    pub summary: Option<&'a str>,
    /// The key that opens and closes the rail, as its keycap reads, drawn as a
    /// key chip after [`Self::summary`] and against the collapse control it
    /// stands for. The caller passes one only where the key acts now, so a
    /// keycap on the strip is always a key that works.
    pub keycap: Option<&'a str>,
    /// A verb drawn as a control immediately before [`Self::summary`].
    pub action: Option<StripAction<'a>>,
}

/// A verb a strip offers beside its summary: the control that produces the
/// state the summary reads.
///
/// **Beside the summary, not among the names**, and the placement is the
/// point. The names pick which pane the rail shows; this acts on the document
/// the rail reports on, so drawn among them it would read as a fourth pane.
/// Drawn before the summary it reads as what makes the summary change — the
/// ledger's Run control beside *last run · not run*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripAction<'a> {
    /// The words on the control.
    pub label: &'a str,
    /// Whether the control can be taken now. A disabled action is still drawn,
    /// with its label, so a control that is busy reads as busy rather than as
    /// gone.
    pub enabled: bool,
    /// What hovering the control says — the caller appends the keystroke, as
    /// [`toolbar_button`] does, because the caller knows the verb and the strip does not.
    pub tooltip: Option<&'a str>,
}

/// A rail's rect, split into the strip at its head and the body under it.
#[must_use]
pub fn rail_split(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let cut = (rect.top() + rail_selector_height()).min(rect.bottom());
    (
        egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), cut)),
        egui::Rect::from_min_max(egui::pos2(rect.left(), cut), rect.max),
    )
}

/// The strip that says which of a rail's panes is showing, and — on a rail
/// the arrangement declares collapsible — the control that puts the rail away
/// and brings it back.
///
/// Drawn through `meridian-egui`'s line tabs: the names in a row over one rule,
/// the open one in the primary ink with a bar under it. It is the same strip a
/// pane's tabs are drawn as ([`crate::PaneChrome`]), so the two rows of tabs on
/// one window read as one kind of control.
///
/// The collapse control takes a square of [`rail_selector_height`] at the
/// strip's trailing end and the names get what is left, so a name that would
/// reach under it is dropped instead. `collapse` is `None` for a rail that
/// does not collapse, which is the arrangement's answer rather than this
/// function's.
///
/// `trailing` is what the strip carries at that trailing end — a line of the
/// rail's own content, and a verb beside it — each drawn left of the control
/// and taking its room out of the same end, so the dropping rule above covers
/// both without a second rule. See [`Trailing`].
///
/// A collapse control that carries a word ([`Collapse::word`]) is drawn as a
/// quiet button of that word at the same trailing end, as wide as the word
/// needs.
pub fn rail_selector(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    names: &[&str],
    active: usize,
    collapse: Option<Collapse<'_>>,
    trailing: Trailing<'_>,
    mode: Mode,
) -> StripDrawn {
    strip(ui, rect, names, active, collapse, trailing, mode)
}

/// The rule under a line-tab strip, in logical points: the thickness of the
/// rule `meridian-egui`'s `line_tabs` draws under its own names, which a strip
/// with something at its trailing end extends to match.
pub(crate) const LINE_TAB_RULE: f32 = 1.0;

/// The face a line tab's word is set in — the one `line_tabs` sets its own in,
/// so a word measured here is the width it lays out.
pub(crate) fn line_tab_font(ui: &egui::Ui) -> egui::FontId {
    egui::TextStyle::Button.resolve(ui.style())
}

/// The width one word takes in a line-tab strip: its text with the ladder's
/// padding on both sides, which is how `line_tabs` sizes each word's cell.
pub(crate) fn line_tab_width(word: &egui::Galley) -> f32 {
    word.size().x + 2.0 * meridian_egui::TOKENS.space[4]
}

/// The selector strip itself.
///
/// The head of a sheet: the sheet's own tone, rounded where the sheet is, with
/// the strip's rule kept at its foot.
fn strip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    names: &[&str],
    active: usize,
    collapse: Option<Collapse<'_>>,
    trailing: Trailing<'_>,
    mode: Mode,
) -> StripDrawn {
    let sem = semantic(mode.is_dark());
    ui.painter()
        .rect_filled(rect, sheet_head_corners(), colour(sem.surfaces.raised));

    let mut control = None;
    let mut toggled = false;
    let mut controls = Vec::with_capacity(names.len() + 2);
    let mut room = rect;
    if let Some(collapse) = collapse {
        if let Some(word) = collapse.word {
            let (drawn, clicked) = collapse_word(ui, rect, word, collapse);
            toggled = clicked;
            control = Some(drawn);
            controls.push(NamedControl::labelled(drawn, word));
            room.max.x = drawn.left() - spacing::SPACE_4;
        } else {
            let square = control_square(rect);
            toggled = collapse_control(ui, square, collapse, Ground::Sheet, mode);
            control = Some(square);
            controls.push(NamedControl::hovered(square, collapse.hint));
            room.max.x = square.left();
        }
    }

    // The keycap, against the control it opens and closes, so the key reads as
    // the control's and the summary stays the line's last word before it.
    let keycap = trailing.keycap.map(|key| {
        let mut chip_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("rail-keycap", rect.min.x as i32, rect.min.y as i32))
                .max_rect(room.shrink2(egui::vec2(spacing::SPACE_4, 0.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let drawn = meridian_egui::key_chip(&mut chip_ui, key).rect;
        room.max.x = drawn.left() - spacing::SPACE_4;
        drawn
    });

    // The summary, against the trailing end of what the control left. Muted
    // ink and the same face as the names: it is what the rail is about rather
    // than one of the things it offers, so it must not read as a fourth name
    // the pointer can pick.
    let summary = trailing.summary.map(|text| {
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_owned(), ui_font(), colour(sem.text.muted));
        let size = galley.size();
        let at = egui::pos2(
            room.right() - spacing::SPACE_4 - size.x,
            rect.center().y - size.y / 2.0,
        );
        ui.painter().galley(at, galley, colour(sem.text.muted));
        let drawn = egui::Rect::from_min_size(at, size);
        room.max.x = drawn.left() - spacing::SPACE_4;
        drawn
    });

    // The action, against what the summary left: the same trailing-end rule,
    // one step further in, so a name that would reach under it is dropped the
    // way a name reaching under the summary is.
    let mut acted = false;
    let action = trailing.action.map(|action| {
        let (drawn, clicked) = strip_action(ui, rect, room, action, mode);
        acted = clicked;
        controls.push(NamedControl::labelled(drawn, action.label));
        room.max.x = drawn.left() - spacing::SPACE_4;
        drawn
    });

    // The names are `meridian-egui`'s line tabs: words in a row over one rule,
    // the open one over a bar. `line_tabs` lays out the names it is handed and
    // hands back no rect for a name, so the words are measured here the way it
    // lays them out and the ones that end before `room` does are handed
    // over: a name drawn under the control would be a target the pointer cannot
    // reach, which reads as a dead control.
    let font = line_tab_font(ui);
    let mut fit = 0;
    let mut ends = Vec::with_capacity(names.len());
    let mut x = rect.left();
    for name in names {
        let galley = ui.painter().layout_no_wrap(
            (*name).to_owned(),
            font.clone(),
            egui::Color32::PLACEHOLDER,
        );
        x += line_tab_width(&galley);
        if room.right() < x {
            break;
        }
        ends.push(x);
        fit += 1;
    }
    let names_rect = egui::Rect::from_min_max(rect.min, egui::pos2(room.right(), rect.bottom()));
    let mut tabs_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("rail-selector", rect.min.x as i32, rect.min.y as i32))
            .max_rect(names_rect),
    );
    let tabs = meridian_egui::line_tabs(
        &mut tabs_ui,
        meridian_egui::LineTabs::new(&names[..fit], active),
    );
    // The rule runs under the whole strip, and `line_tabs` draws it as far as
    // the names' room: the rest is the summary's and the control's end.
    let tail = egui::Rect::from_min_max(
        egui::pos2(names_rect.right(), rect.bottom() - LINE_TAB_RULE),
        rect.right_bottom(),
    );
    ui.painter()
        .rect_filled(tail, radius::NONE, colour(sem.borders.divider));

    let mut drawn = Vec::with_capacity(fit);
    let mut left = rect.left();
    for (name, right) in names.iter().zip(&ends) {
        let hit = egui::Rect::from_min_max(
            egui::pos2(left, tabs.response.rect.top()),
            egui::pos2(*right, tabs.response.rect.bottom()),
        );
        left = *right;
        controls.push(NamedControl::labelled(hit, *name));
        drawn.push(hit);
    }
    // `line_tabs` reports a click on a closed name and does not report one on
    // the open name, because the open one is where its caller already is. A
    // rail reports a click on its open name as a pick too, and leaves what a
    // pick of the pane on show does to its caller.
    let picked = tabs.clicked.or_else(|| {
        let hit = *drawn.get(active)?;
        let open = ui.interact(
            hit,
            ui.id()
                .with(("rail-selector-open", rect.min.x as i32, rect.min.y as i32)),
            egui::Sense::click(),
        );
        open.clicked().then_some(active)
    });

    StripDrawn {
        rect,
        names: drawn,
        control,
        summary,
        keycap,
        action,
        acted,
        picked,
        toggled,
        stub_label: None,
        stub_dot: None,
        controls,
    }
}

/// A collapse control drawn as its word: a quiet button against the trailing
/// end of `strip`, with the control's hint and its key on hover. Answers where
/// it drew and whether it was clicked.
fn collapse_word(
    ui: &mut egui::Ui,
    strip: egui::Rect,
    word: &str,
    collapse: Collapse<'_>,
) -> (egui::Rect, bool) {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("rail-collapse-word", strip.min.x as i32, strip.min.y as i32))
            .max_rect(strip.shrink2(egui::vec2(spacing::SPACE_4, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let drawn = meridian_egui::button(
        &mut child,
        meridian_egui::Button::new(word)
            .weight(meridian_egui::Weight::Quiet)
            .dense(),
    );
    let rect = drawn.response.rect;
    let _ = meridian_egui::tooltip_for_action(drawn.response, collapse.hint, collapse.key);
    (rect, drawn.clicked)
}

/// A [`StripAction`], drawn against the trailing end of `room` and centred on
/// `strip`'s height, and whether it was taken.
///
/// The control is [`toolbar_button`]'s: the same `egui::Button` at the same
/// control binding, corner radius and focus ring, so the one verb a strip
/// carries looks like the toolbar's verbs rather than like a name of the
/// strip. What differs is that a strip lays itself out by
/// rect, not by `Ui` flow, so the button is put where the trailing end says.
fn strip_action(
    ui: &mut egui::Ui,
    strip: egui::Rect,
    room: egui::Rect,
    action: StripAction<'_>,
    mode: Mode,
) -> (egui::Rect, bool) {
    // The strip's own row binding: a control of `b.control` inside a row of
    // `rail_selector_height`, `b.pad_x` either side of its label. The button's
    // padding is set to that rather than left at egui's, because egui's grows
    // the button past the width measured here, which truncated the label.
    let b = control::binding(rail_selector_height());
    let label = ui.painter().layout_no_wrap(
        action.label.to_owned(),
        ui_font(),
        colour(semantic(mode.is_dark()).text.primary),
    );
    let size = egui::vec2(
        label.size().x + 2.0 * b.pad_x,
        b.control.min(strip.height()),
    );
    let at = egui::Rect::from_min_size(
        egui::pos2(room.right() - size.x, strip.center().y - size.y / 2.0),
        size,
    );
    let button = egui::Button::new(egui::RichText::new(action.label).font(ui_font()))
        .wrap_mode(egui::TextWrapMode::Extend)
        .corner_radius(radius::CONTROL)
        .min_size(size);
    let response = ui
        .add_enabled_ui(action.enabled, |ui| {
            ui.spacing_mut().button_padding = egui::vec2(b.pad_x, 0.0);
            // egui raises a button to `interact_size.y` whatever its
            // `min_size` says, which put this one's foot under the strip's
            // bottom edge.
            ui.spacing_mut().interact_size.y = size.y;
            ui.put(at, button)
        })
        .inner;
    meridian_egui::widgets::focus_ring_for(ui, &response);
    let clicked = response.clicked();
    if let Some(tip) = action.tooltip {
        response.on_hover_text(tip);
    }
    (at, clicked && action.enabled)
}

/// What a collapsed side rail's stub carries, when it carries one: the words
/// [`rail_stub`] sets on their side under the collapse control.
///
/// `None` is a caller whose stub draws the control that reopens the rail and
/// no label. The window's navigator and inspector stubs pass one, so
/// a collapsed side rail still says what it hides.
pub struct StubLabel {
    /// The rail's own name, drawn on its own in every state — never
    /// appended with a selection. Two of the three named places a clicked
    /// column already reads (the outline row, the grid header) carry it;
    /// the stub does not need a third. Hugh's ruling, 2026-09-12.
    pub name: String,
    /// What is selected in the document this rail answers for. Drives the
    /// dot alone: `Some` paints it, `None` does not, and [`Self::name`] is
    /// what is drawn either way.
    pub selection: Option<String>,
}

/// The stub's selection dot's radius, in logical points — the same 2.5 the
/// Protocol spine's own marker draws at, named here rather than typed again
/// at this call site.
const STUB_DOT_RADIUS: f32 = 2.5;

/// What a side rail leaves behind when it is collapsed: the control that
/// reopens it, and, where `label` says so, a dot for a live selection and the
/// rail's own name set on its side.
///
/// A side rail collapses along its *width*, so what is left is
/// [`rail_selector_height`] of width. That is the difference between this and
/// [`rail_selector`], and it is why the arrangement declares what a region
/// collapses to per region rather than once: the same measure reads as a
/// whole strip on one axis and as a stub on the other.
///
/// The stub stands straight on the window's frame, as the thin column of step
/// marks does: it holds no content, so it is no sheet, and its control takes
/// the frame's own hover fill.
pub fn rail_stub(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    collapse: Collapse<'_>,
    mode: Mode,
    label: Option<StubLabel>,
) -> StripDrawn {
    let sem = semantic(mode.is_dark());
    ui.painter()
        .rect_filled(rect, radius::NONE, colour(sem.surfaces.frame));

    let square = control_square(rect);
    let toggled = collapse_control(ui, square, collapse, Ground::Frame, mode);
    let (stub_label, stub_dot) = match label {
        Some(label) => stub_label_ui(ui, rect, square, &label, mode),
        None => (None, None),
    };
    StripDrawn {
        rect,
        names: Vec::new(),
        control: Some(square),
        summary: None,
        keycap: None,
        action: None,
        acted: false,
        picked: None,
        toggled,
        stub_label,
        stub_dot,
        controls: vec![NamedControl::hovered(square, collapse.hint)],
    }
}

/// The top control of the thin navigator rail, centred across the thin width,
/// and the body rectangle below it where the column of step marks sits.
///
/// Replaces [`rail_stub`] in the navigator when the Protocol has steps to show:
/// the reopen caret stays at the top in the same place, and the rail below it
/// belongs to the step marks rather than a rotated stub label. Head and body
/// both stand on the window's frame.
pub fn rail_thin_head(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    collapse: Collapse<'_>,
    mode: Mode,
) -> (StripDrawn, egui::Rect) {
    let sem = semantic(mode.is_dark());
    let (head, body) = rail_split(rect);
    ui.painter()
        .rect_filled(head, radius::NONE, colour(sem.surfaces.frame));
    let side = rail_selector_height().min(head.width()).min(head.height());
    let square = egui::Rect::from_min_size(
        egui::pos2(head.center().x - side / 2.0, head.top()),
        egui::vec2(side, side),
    );
    let toggled = collapse_control(ui, square, collapse, Ground::Frame, mode);
    let strip = StripDrawn {
        rect: head,
        names: Vec::new(),
        control: Some(square),
        summary: None,
        keycap: None,
        action: None,
        acted: false,
        picked: None,
        toggled,
        stub_label: None,
        stub_dot: None,
        controls: vec![NamedControl::hovered(square, collapse.hint)],
    };
    (strip, body)
}

/// [`rail_stub`]'s dot and rotated label, painted under `square` and reported
/// back the way [`StripDrawn::stub_label`] and [`StripDrawn::stub_dot`]
/// promise.
///
/// `SPACE_5` under the control for the dot's centre, `SPACE_7` for the
/// label's top — the contract's own offsets, off [`control_square`]'s drawn
/// bottom rather than the stub's declared height, so a caret clipped by a
/// too-short strip still anchors what follows it to where the control
/// actually ended. The label reads top to bottom: laid out on one line at
/// [`label_font`], then rotated a quarter turn clockwise about its own
/// top-left corner, which is what [`egui::epaint::TextShape::with_angle`]
/// pivots on — so its drawn top-left is the position handed in, and its
/// drawn top-right, after the turn, is `SPACE_5` short of the dot's own row.
/// Truncated to the room under that top rather than clipped by the painter,
/// so the promise is a measurable galley width a test can read back rather
/// than a clip rect it cannot see.
fn stub_label_ui(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    square: egui::Rect,
    label: &StubLabel,
    mode: Mode,
) -> (Option<egui::Rect>, Option<egui::Pos2>) {
    let sem = semantic(mode.is_dark());
    let top = square.bottom();

    let dot = label.selection.is_some().then(|| {
        let centre = egui::pos2(rect.center().x, top + spacing::SPACE_5);
        ui.painter()
            .circle_filled(centre, STUB_DOT_RADIUS, mark_colour(mode));
        centre
    });

    let text = label.name.clone();
    let room = (rect.bottom() - (top + spacing::SPACE_7)).max(0.0);
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat::simple(label_font(), colour(sem.text.muted)),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.painter().layout_job(job);
    let pos = egui::pos2(
        rect.center().x + galley.size().y / 2.0,
        top + spacing::SPACE_7,
    );
    let shape = egui::epaint::TextShape::new(pos, galley, colour(sem.text.muted))
        .with_angle(std::f32::consts::FRAC_PI_2);
    let label_rect = shape.visual_bounding_rect();
    ui.painter().add(shape);
    (Some(label_rect), dot)
}

/// The square the collapse control takes: [`rail_selector_height`] on a side,
/// anchored at the strip's trailing top corner, and clipped to a strip too
/// small to hold it.
///
/// One rule for both pictures. On a bottom rail's full-width strip it is the
/// right-hand end; on a side rail's stub, whose width is that same measure, it
/// is the whole head of the stub.
fn control_square(rect: egui::Rect) -> egui::Rect {
    let side = rail_selector_height().min(rect.width()).min(rect.height());
    egui::Rect::from_min_size(
        egui::pos2(rect.right() - side, rect.top()),
        egui::vec2(side, side),
    )
}

/// What a control stands on, which decides the fill it takes under the
/// pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ground {
    /// A sheet: the caret's ink alone answers the pointer.
    Sheet,
    /// The window's frame: the control takes `surfaces.frame_hover`, since an
    /// ink change alone is faint on the darker tone.
    Frame,
}

/// The caret that collapses a rail and reopens it, and whether it was clicked.
///
/// The caret draws no words, so [`Collapse::hint`] is offered on hover and is
/// the whole of the control's name; the caller records the same value.
///
/// A chevron rather than a glyph because the Meridian icon set has not landed
/// here — see the module docs — and a chevron is two strokes off the row's own
/// binding rather than a shape invented at a call site.
fn collapse_control(
    ui: &mut egui::Ui,
    square: egui::Rect,
    collapse: Collapse<'_>,
    ground: Ground,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    let b = control::binding(rail_selector_height());
    let response = ui.interact(
        square,
        ui.id().with((
            "rail-collapse",
            square.left_top().x as i32,
            square.left_top().y as i32,
        )),
        egui::Sense::click(),
    );
    let ink = if response.hovered() {
        sem.text.secondary
    } else {
        sem.tabs.foreground
    };
    if ground == Ground::Frame && response.hovered() {
        ui.painter().rect_filled(
            square.shrink(spacing::SPACE_1),
            radius::CONTROL,
            colour(sem.surfaces.frame_hover),
        );
    }
    let response = response.on_hover_text(collapse.hint);

    let centre = square.center();
    let arm = b.icon / 3.0;
    let points = match collapse.caret {
        Caret::Up => vec![
            egui::pos2(centre.x - arm, centre.y + arm / 2.0),
            egui::pos2(centre.x, centre.y - arm / 2.0),
            egui::pos2(centre.x + arm, centre.y + arm / 2.0),
        ],
        Caret::Down => vec![
            egui::pos2(centre.x - arm, centre.y - arm / 2.0),
            egui::pos2(centre.x, centre.y + arm / 2.0),
            egui::pos2(centre.x + arm, centre.y - arm / 2.0),
        ],
        Caret::Left => vec![
            egui::pos2(centre.x + arm / 2.0, centre.y - arm),
            egui::pos2(centre.x - arm / 2.0, centre.y),
            egui::pos2(centre.x + arm / 2.0, centre.y + arm),
        ],
        Caret::Right => vec![
            egui::pos2(centre.x - arm / 2.0, centre.y - arm),
            egui::pos2(centre.x + arm / 2.0, centre.y),
            egui::pos2(centre.x - arm / 2.0, centre.y + arm),
        ],
    };
    ui.painter().add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, colour(ink)),
    ));

    response.clicked()
}

/// Draw a module's own chrome inside the module's rect, and return the `Ui`
/// the module's body may draw into.
///
/// The pane header band names the pane and belongs to the surface around it.
/// This is the other thing: the controls a **module** declares, which act on
/// that module alone — a log/linear toggle rescales the chart it sits on and
/// nothing else on the canvas — so they are drawn attached to the module,
/// inside the rect the module was given, below whatever chrome the pane
/// already has.
///
/// This *extends* [`pane_frame`]; it does not fork it. A module is drawn
/// inside a pane like any other item, so it has already been through
/// `pane_frame` by the time this runs, and everything here happens within the
/// content rect that call handed over.
///
/// **A module that declares nothing costs nothing.** `entries` empty — or
/// every entry withheld, which [`Toolbar`] treats the same way — takes zero
/// height, paints nothing, and returns a `Ui` over the whole rect with the
/// same clip, so the module draws exactly where an item with no chrome at all
/// draws. That is not a claim about a code path being similar: it is the same
/// rect, and `a_module_that_declares_no_chrome_draws_where_a_plain_item_does`
/// tessellates both and compares the triangles.
pub fn module_frame(
    ui: &mut egui::Ui,
    entries: &[ToolbarEntry],
    mode: Mode,
) -> (egui::Ui, ToolbarDrawn) {
    let outer = ui.max_rect();
    let mut body = outer;
    let toolbar = Toolbar::new(entries);

    let drawn = if toolbar.has_something_to_say() {
        let out = toolbar.show(ui, mode);
        let sem = semantic(mode.is_dark());
        let y = ui.cursor().min.y;
        // A hairline under the strip, the same divider the header band closes
        // with, so a module's own controls read as belonging to the module
        // rather than floating above its ink.
        ui.painter().line_segment(
            [egui::pos2(outer.left(), y), egui::pos2(outer.right(), y)],
            egui::Stroke::new(1.0, colour(sem.borders.divider)),
        );
        body.min.y = y + spacing::SPACE_2;
        out
    } else {
        ToolbarDrawn::default()
    };

    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(*ui.layout()));
    // The same reason `pane_frame` shrinks its child's clip: `new_child` clones
    // the parent's painter, clip rect included, so without this a module could
    // paint over its own control strip.
    child.shrink_clip_rect(body);
    (child, drawn)
}

/// What a pane's header did in one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeaderDrawn {
    /// Each crumb the header drew, by its label and where it landed, most
    /// general first. Empty when the header drew the title instead.
    pub crumbs: Vec<(String, egui::Rect)>,
    /// Where the title was drawn, when the header drew it in place of crumbs.
    pub title: Option<egui::Rect>,
    /// The linked crumb, where it was drawn and whether it was clicked.
    pub crumb_link: Option<(egui::Rect, bool)>,
    /// Where the activity switcher was drawn, when it was.
    pub switcher: Option<egui::Rect>,
    /// Each of the switcher's options, by its label and where a pointer takes
    /// it, left to right.
    pub options: Vec<(String, egui::Rect)>,
    /// The labels of the options whose hover names a key: each one that can be chosen and
    /// whose activity is bound. No option draws its key at rest.
    pub option_tips: Vec<String>,
    /// The verb of the activity clicked this frame.
    pub activity: Option<Verb>,
    /// Where the size note was drawn, when it was.
    pub size_note: Option<egui::Rect>,
    /// Where the stale state note was drawn beside the table name, when it was.
    pub state_note: Option<egui::Rect>,
    /// The claim the header led with, when its subject has one. Its title is
    /// also [`Self::title`].
    pub claim: Option<ClaimDrawn>,
}

/// A claim as a pane's header drew it.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaimDrawn {
    /// Where the line under the claim was drawn, when it has one.
    pub line: Option<egui::Rect>,
    /// The size the claim was set in, in logical points.
    pub size: f32,
    /// Whether the claim or its line was cut short. The hover then says it
    /// whole.
    pub cut: bool,
    /// Whether the claim stands under the header's controls, with their row to
    /// themselves, and not beside them.
    pub under_controls: bool,
    /// Where the header ends and the pane's content may start.
    pub bottom: f32,
}

impl HeaderDrawn {
    /// Where the header's leading end stops: the right edge of the furthest of
    /// its title or crumbs, its size note, and its state note. Controls placed
    /// between the leading content and the right-aligned activity switcher
    /// start right of this, so nothing lands on them. A claim that stands under
    /// the controls leaves their row clear, so it is not counted.
    #[must_use]
    pub fn leading_end(&self) -> Option<f32> {
        let under = self
            .claim
            .as_ref()
            .is_some_and(|claim| claim.under_controls);
        self.title
            .filter(|_| !under)
            .into_iter()
            .chain(self.size_note)
            .chain(self.state_note)
            .chain(self.crumbs.iter().map(|(_, rect)| *rect))
            .map(|rect| rect.right())
            .reduce(f32::max)
    }
}

/// The font a pane's screen title is drawn in: [`typography::TITLE_SIZE`]
/// (`18` pt) in Inter SemiBold, falling back to the proportional family when
/// the design system's fonts are not installed.
fn screen_title_font(ui: &egui::Ui) -> egui::FontId {
    title_font(ui, typography::TITLE_SIZE)
}

/// The titles' weight, Inter SemiBold, at `size`.
fn title_font(ui: &egui::Ui, size: f32) -> egui::FontId {
    let semibold = egui::FontFamily::Name("Inter-SemiBold".into());
    let family = if ui.fonts(|f| f.families().contains(&semibold)) {
        semibold
    } else {
        egui::FontFamily::Proportional
    };
    egui::FontId::new(size, family)
}

/// The least width a claim is given beside the header's controls. The state note gives way to keep
/// it, and with no note left to drop the claim stands under the controls instead.
const CLAIM_LEAST_WIDTH: f32 = 240.0;

/// The most rows a claim takes at [`typography::CLAIM_SIZE`]. A longer one
/// steps down to [`typography::TITLE_SIZE`], and is cut short past as many
/// rows of that.
const CLAIM_ROWS: usize = 2;

/// The most rows the line under a claim takes.
const CLAIM_LINE_ROWS: usize = 2;

/// Draw `claim` at the head of a pane: its title between `x.0` and `x.1`,
/// clear of the controls in `row`, or under them across the header where that
/// is too narrow, and the line under it across the header.
fn draw_claim(
    ui: &egui::Ui,
    row: egui::Rect,
    x: (f32, f32),
    claim: &crate::subject::Claim,
    mode: Mode,
    drawn: &mut HeaderDrawn,
) {
    let sem = semantic(mode.is_dark());
    let laid = |text: &str, font: egui::FontId, ink: Rgba, width: f32, rows: usize| {
        let mut job =
            egui::text::LayoutJob::simple(text.to_owned(), font, colour(ink), width.max(0.0));
        job.wrap.max_rows = rows;
        ui.painter().layout_job(job)
    };
    let across = row.right() - spacing::PANEL_PADDING - x.0;
    let under_controls = x.1 - x.0 < CLAIM_LEAST_WIDTH;
    let (top, title_width) = if under_controls {
        (row.bottom(), across)
    } else {
        (row.top() + spacing::SPACE_4, x.1 - spacing::SPACE_4 - x.0)
    };
    let title = |size: f32| {
        laid(
            &claim.title,
            title_font(ui, size),
            sem.text.primary,
            title_width,
            CLAIM_ROWS,
        )
    };
    let mut size = typography::CLAIM_SIZE;
    let mut galley = title(size);
    if galley.elided {
        size = typography::TITLE_SIZE;
        galley = title(size);
    }
    let mut cut = galley.elided;
    let title_rect = egui::Rect::from_min_size(egui::pos2(x.0, top), galley.size());
    ui.painter()
        .galley(title_rect.min, galley, colour(sem.text.primary));
    let mut bottom = title_rect.bottom();
    let line = claim.line.as_deref().map(|line| {
        let galley = laid(line, ui_font(), sem.text.secondary, across, CLAIM_LINE_ROWS);
        cut |= galley.elided;
        let rect = egui::Rect::from_min_size(
            egui::pos2(x.0, title_rect.bottom() + spacing::SPACE_2),
            galley.size(),
        );
        ui.painter()
            .galley(rect.min, galley, colour(sem.text.secondary));
        bottom = rect.bottom();
        rect
    });
    // The title and the line each take the pointer over their own words. One rect round both would
    // reach over the controls beside the title, and take their hover from them.
    let id = ui.id().with("claim");
    let mut response = ui.interact(title_rect, id, egui::Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, claim.title.as_str())
    });
    if let Some(line) = line {
        response |= ui.interact(line, id.with("line"), egui::Sense::hover());
    }
    if cut {
        response.on_hover_ui(|ui| {
            ui.set_max_width(CLAIM_HOVER_WIDTH);
            ui.label(&claim.title);
            if let Some(line) = &claim.line {
                ui.label(line);
            }
        });
    }
    drawn.title = Some(title_rect);
    drawn.claim = Some(ClaimDrawn {
        line,
        size,
        cut,
        under_controls,
        bottom: bottom.max(row.bottom()),
    });
}

/// The widest the hover that says a cut claim whole is drawn.
const CLAIM_HOVER_WIDTH: f32 = 420.0;

/// Choose the screen title font (`18` pt SemiBold) when the full title or crumb
/// trail fits in `room`, stepping down to UI-sized SemiBold (`13` pt) when a
/// narrow split pane carries a long chart title or version suffix so the trail
/// stays readable without dropping crumbs or truncating its ending.
fn fitted_title_font(ui: &egui::Ui, subject: &Subject, room: f32) -> egui::FontId {
    let large = screen_title_font(ui);
    let label = subject
        .breadcrumb
        .last()
        .map_or(subject.title.as_str(), |c| c.label.as_str());
    let needed = ui
        .painter()
        .layout_no_wrap(label.to_owned(), large.clone(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    if needed <= room {
        large
    } else {
        egui::FontId::new(typography::UI_SIZE, large.family)
    }
}

/// The pane header: the screen's title (preceded by any linked back-crumb),
/// its quiet size and state notes beside the title, and at the right end the
/// activity switcher and dirty marker.
///
/// Private, with exactly one call site. Three hand-written variants of this —
/// one with a leading space and a separator, one strong inside a frame with a
/// margin the others lacked, one with a trailing explanatory sentence — is
/// what the workbench exists to collapse.
///
/// When the header is too narrow for all of it, the size note is dropped before
/// touching the trailing controls, and the title truncates with an ellipsis
/// while keeping a readable stub.
fn header_band(ui: &mut egui::Ui, rect: egui::Rect, subject: &Subject, mode: Mode) -> HeaderDrawn {
    let sem = semantic(mode.is_dark());
    let b = control::binding(HEADER_ROW);
    let pad_x = spacing::PANEL_PADDING;
    let mut drawn = HeaderDrawn::default();

    // The head of the pane's sheet, in the sheet's own tone: the divider at
    // its foot is what sets it off from the body.
    ui.painter()
        .rect_filled(rect, sheet_head_corners(), colour(sem.surfaces.raised));

    let mut x = rect.left() + pad_x;

    // The right end: dirty marker, then the activity switcher right-aligned.
    let mut right_edge = rect.right() - pad_x;
    if subject.dirty == crate::subject::Dirty::Edited {
        let r = egui::pos2(right_edge - b.icon / 2.0, rect.center().y);
        ui.painter()
            .circle_filled(r, b.icon / 4.0, colour(sem.borders.focus));
        right_edge -= b.icon + spacing::ICON_LABEL_GAP;
    }

    let options: Vec<meridian_egui::segmented::SegmentedOption<'_>> = subject
        .activities
        .iter()
        .flat_map(|(choices, _)| choices)
        .map(|choice| {
            // No key is drawn on an option at rest: its hover names it, below.
            let mut option = meridian_egui::segmented::SegmentedOption::new(choice.label);
            if let Some(reason) = &choice.unavailable {
                option = option.unavailable(reason);
            }
            option
        })
        .collect();
    let switcher_width = subject.activities.as_ref().map(|(_, selected)| {
        let mut sizing = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("activity-switcher-sizing")
                .max_rect(rect)
                .sizing_pass()
                .invisible()
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        meridian_egui::segmented::segmented(
            &mut sizing,
            meridian_egui::segmented::Segmented::new(&options, *selected),
        )
        .response
        .rect
        .width()
    });

    // Draw the activity switcher right-aligned at the trailing edge of the header.
    let mut controls_left = right_edge;
    if let Some((choices, selected)) = &subject.activities {
        let sw = switcher_width.unwrap_or(0.0);
        let start = (right_edge - sw).max(x);
        let room = egui::Rect::from_min_max(
            egui::pos2(start, rect.top()),
            egui::pos2(right_edge.max(start), rect.bottom()),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(room)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let response = meridian_egui::segmented::segmented(
            &mut child,
            meridian_egui::segmented::Segmented::new(&options, *selected)
                .accessible_name("Activity"),
        );
        let switcher = response.response.rect;
        controls_left = (switcher.left() - spacing::SPACE_3).max(x);
        drawn.switcher = Some(switcher);
        // The control interacts each option under its box's id with
        // `("segmented", index)`; read back, they are the rects a pointer
        // takes. `the_switchers_options_tile_it_left_to_right` fails if that
        // scheme moves and these come back empty.
        drawn.options = choices
            .iter()
            .enumerate()
            .filter_map(|(i, choice)| {
                let id = response.response.id.with(("segmented", i));
                let option = ui.ctx().read_response(id)?;
                let rect = option.rect;
                // An option that can be chosen names itself and its key under the pointer.
                // A greyed one says why in the popover below, which names the key too.
                if choice.unavailable.is_none() {
                    let _ = meridian_egui::tooltip_for_action(
                        option,
                        choice.label,
                        choice.keystroke.as_deref(),
                    );
                    if choice.keystroke.is_some() {
                        drawn.option_tips.push(choice.label.to_string());
                    }
                }
                Some((choice.label.to_string(), rect))
            })
            .collect();
        drawn.activity = response
            .clicked
            .and_then(|i| choices.get(i))
            .map(|choice| choice.verb);
        if let Some((i, at)) = response.pointed_unavailable {
            if let Some(reason) = choices.get(i).and_then(|c| c.unavailable.as_deref()) {
                let _ = meridian_egui::popover::Popover::show_reason(
                    ui.ctx(),
                    ui.id().with(("activity-reason", i)),
                    at,
                    reason,
                    choices[i].keystroke.as_deref(),
                );
            }
        }
    }

    let state_galley = subject.state_note.as_ref().map(|(words, tone)| {
        let color = tone_colour(*tone, mode);
        let galley = ui.painter().layout_no_wrap(
            words.clone(),
            egui::FontId::monospace(typography::UI_SIZE - 1.0),
            color,
        );
        (galley, color)
    });
    let state_reserved = state_galley
        .as_ref()
        .map_or(0.0, |(g, _)| g.size().x + spacing::SPACE_3);

    // The title or crumbs take what the right-aligned switcher, state note and
    // any trailing controls leave, truncating cleanly with an ellipsis while
    // keeping a readable stub.
    let trailing_reserve = f32::from(subject.trailing_reserve);
    let normal_limit = (controls_left - spacing::SPACE_4 - state_reserved).max(x);
    let limit =
        (normal_limit - trailing_reserve).max((x + spacing::SPACE_4 * 2.0).min(normal_limit));
    // A claim takes the header's whole leading end, and the header grows under
    // the row its controls stand in.
    if let Some(claim) = &subject.claim {
        if let Some((galley, color)) = state_galley {
            let size = galley.size();
            let at = egui::pos2(
                controls_left - trailing_reserve - size.x,
                rect.center().y - size.y / 2.0,
            );
            // With no room for both, the claim keeps it: the spine's row says
            // the state too.
            if at.x > x + CLAIM_LEAST_WIDTH {
                ui.painter().galley(at, galley, color);
                drawn.state_note = Some(egui::Rect::from_min_size(at, size));
            }
        }
        let right = drawn
            .state_note
            .map_or(controls_left - trailing_reserve, |note| note.left());
        draw_claim(ui, rect, (x, right), claim, mode, &mut drawn);
        return drawn;
    }

    let title_font = fitted_title_font(ui, subject, (limit - x).max(0.0));
    if subject.breadcrumb.is_empty() {
        let mut job = egui::text::LayoutJob::simple_singleline(
            subject.title.clone(),
            title_font,
            colour(sem.text.primary),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(0.0));
        let galley = ui.painter().layout_job(job);
        let size = galley.size();
        let at = egui::pos2(x, rect.center().y - size.y / 2.0);
        ui.painter().galley(at, galley, colour(sem.text.primary));
        drawn.title = Some(egui::Rect::from_min_size(at, size));
        x += size.x;
    } else {
        x = header_crumbs(
            ui,
            rect,
            x,
            limit,
            &subject.breadcrumb,
            &title_font,
            mode,
            &mut drawn,
        );
    }

    let note_limit = (controls_left - trailing_reserve).max(x);
    if let Some(note) = &subject.size_note {
        let galley =
            ui.painter()
                .layout_no_wrap(note.clone(), ui_font(), colour(sem.text.secondary));
        let size = galley.size();
        let start = x + spacing::SPACE_4;
        if start + size.x <= note_limit - state_reserved {
            let at = egui::pos2(start, rect.center().y - size.y / 2.0);
            ui.painter().galley(at, galley, colour(sem.text.secondary));
            drawn.size_note = Some(egui::Rect::from_min_size(at, size));
            x = start + size.x;
        }
    }

    if let Some((galley, color)) = state_galley {
        let size = galley.size();
        let start = x + spacing::SPACE_3;
        if start + size.x <= note_limit {
            let at = egui::pos2(start, rect.center().y - size.y / 2.0);
            ui.painter().galley(at, galley, color);
            drawn.state_note = Some(egui::Rect::from_min_size(at, size));
        }
    }

    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, colour(sem.borders.divider)),
    );
    drawn
}

/// The header's title and any preceding linked back-crumb, from `x`: a
/// preceding crumb sits in secondary/focus ink joined by a muted `›`, and the
/// final label is drawn in `title_font` (`18` pt SemiBold) as the screen's
/// title. Returns where the trail ends.
#[allow(clippy::too_many_arguments)]
fn header_crumbs(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    mut x: f32,
    limit: f32,
    crumbs: &[Crumb],
    title_font: &egui::FontId,
    mode: Mode,
    drawn: &mut HeaderDrawn,
) -> f32 {
    let sem = semantic(mode.is_dark());
    let last = crumbs.len() - 1;
    let budgets = crumb_budgets(ui, crumbs, title_font, limit - x);
    let mut first = true;
    for (i, crumb) in crumbs.iter().enumerate() {
        if i < last && budgets[i] <= 0.0 {
            continue;
        }
        // A crumb with no room for a letter is left out, its separator with
        // it, rather than drawn as a lone ellipsis.
        if limit - x < spacing::SPACE_4 * 2.0 {
            break;
        }
        if !first {
            let sep = ui.painter().layout_no_wrap(
                "\u{203a}".to_owned(),
                ui_font(),
                colour(sem.text.muted),
            );
            let width = sep.size().x;
            x += spacing::ICON_LABEL_GAP;
            ui.painter().galley(
                egui::pos2(x, rect.center().y - sep.size().y / 2.0),
                sep,
                colour(sem.text.muted),
            );
            x += width + spacing::ICON_LABEL_GAP;
        }
        let ink = if crumb.link.is_some() {
            sem.borders.focus
        } else if i == last {
            sem.text.primary
        } else {
            sem.text.secondary
        };
        let font = if i == last && crumb.link.is_none() {
            title_font.clone()
        } else {
            ui_font()
        };
        let room = budgets[i].min(limit - x).max(0.0);
        let mut job =
            egui::text::LayoutJob::simple_singleline(crumb.label.clone(), font, colour(ink));
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let galley = ui.painter().layout_job(job);
        let at = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
        let hit = egui::Rect::from_min_size(at, galley.size());
        if let Some(about) = &crumb.link {
            let response = ui
                .interact(
                    hit,
                    ui.id().with(("header-crumb-link", i)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(about);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Link, true, &crumb.label)
            });
            if response.hovered() {
                ui.painter().line_segment(
                    [hit.left_bottom(), hit.right_bottom()],
                    egui::Stroke::new(1.0, colour(ink)),
                );
            }
            drawn.crumb_link = Some((hit, response.clicked()));
        }
        x += galley.size().x;
        ui.painter().galley(at, galley, colour(ink));
        if i == last && crumbs.len() == 1 {
            drawn.title = Some(hit);
        }
        drawn.crumbs.push((crumb.label.clone(), hit));
        first = false;
    }
    x
}

/// The width each crumb may take when the trail has `room`: its own width
/// when all of them fit. When they do not, the general crumbs give way first,
/// most general first, each down to a letter and its ellipsis, then left out
/// (a budget of zero), and only then is the last one cut: it names what the
/// pane shows, and its end may say which version.
fn crumb_budgets(
    ui: &egui::Ui,
    crumbs: &[Crumb],
    title_font: &egui::FontId,
    room: f32,
) -> Vec<f32> {
    let width = |text: &str, font: egui::FontId| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let last = crumbs.len() - 1;
    let sep = width("\u{203a}", ui_font()) + 2.0 * spacing::ICON_LABEL_GAP;
    let mut budgets: Vec<f32> = crumbs
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let font = if i == last && c.link.is_none() {
                title_font.clone()
            } else {
                ui_font()
            };
            width(&c.label, font)
        })
        .collect();
    let seps = sep * crumbs.len().saturating_sub(1) as f32;
    let mut excess = budgets.iter().sum::<f32>() + seps - room;
    for budget in &mut budgets[..last] {
        if excess <= 0.0 {
            break;
        }
        let give = (*budget - spacing::SPACE_4 * 2.0).max(0.0).min(excess);
        *budget -= give;
        excess -= give;
    }
    // Still too long: leave general crumbs out, most general first, each
    // taking its separator with it.
    for budget in &mut budgets[..last] {
        if excess <= 0.0 {
            break;
        }
        excess -= *budget + sep;
        *budget = 0.0;
    }
    if excess > 0.0 {
        budgets[last] -= excess;
    }
    budgets
}

/// A pane whose item is missing — a layout referenced something this build
/// cannot construct.
///
/// Visible and named rather than blank: a silent empty pane is
/// indistinguishable from a bug in the pane itself, and this one has a
/// specific cause worth reporting.
pub fn orphan_pane(ui: &mut egui::Ui, key: PaneKey, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let rect = ui.max_rect();
    ui.painter()
        .rect_filled(rect, SHEET_RADIUS, colour(sem.surfaces.sunken));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        format!("no item registered for {key}"),
        ui_font(),
        colour(sem.text.muted),
    );
}

// ---------------------------------------------------------------------------
// Selection — one treatment, not five
// ---------------------------------------------------------------------------

/// The selection wash.
///
/// One treatment for "this is selected", replacing five: a hand-rolled accent
/// outline at a radius nothing else used, the framework's own wash with an
/// ink swap layered on top, a text marker with an ink swap and no wash at
/// all, and the selection restated as a breadcrumb hop.
pub fn selection_wash(ui: &egui::Ui, rect: egui::Rect, mode: Mode) {
    ui.painter().add(selection_wash_shape(rect, mode));
}

/// The selection wash as a shape, for a caller that cannot paint it before the
/// content it sits under.
///
/// [`selection_wash`] is this plus a paint, and every caller should prefer it.
/// This exists for one shape of caller: a row whose rect is not known until its
/// cells have been laid out — an `egui::Grid` row is the case in hand — where
/// the wash has to be reserved with `Painter::add` and filled in afterwards
/// with `Painter::set`. Returning the same shape both ways is what keeps that
/// from becoming a sixth treatment of "this is selected".
pub fn selection_wash_shape(rect: egui::Rect, mode: Mode) -> egui::Shape {
    wash_shape(rect, radius::NONE, mode)
}

/// The selection wash at `corner`: square on a row, the control's corner on a
/// toggle that is on, so the wash follows the shape it marks.
fn wash_shape(rect: egui::Rect, corner: f32, mode: Mode) -> egui::Shape {
    let sem = semantic(mode.is_dark());
    egui::Shape::Vec(vec![
        egui::Shape::rect_filled(rect, corner, colour(sem.rows.selected_background)),
        egui::Shape::rect_stroke(
            rect,
            corner,
            egui::Stroke::new(1.0, colour(sem.rows.selected_border)),
            egui::StrokeKind::Inside,
        ),
    ])
}

/// The **chip**: a short word in a small box, filled while it names the state
/// the surface is already in.
///
/// One box in two states, and the states are what a chip says rather than a
/// decoration on it. **Unfilled** — a hairline in `borders.subtle` — is a way
/// to somewhere else. **Filled** — `tabs.active_background` behind a
/// `borders.default_` hairline — is where the surface already is. Both are the
/// same rectangle at [`control::HEIGHT_XS`] tall with [`radius::CHIP`] corners
/// and [`spacing::CHIP_PADDING_X`] each side of the word, so the pair reads as
/// one control changing state rather than as two controls.
///
/// The word is set in `font`, which the caller supplies because the two
/// surfaces that draw a chip do not share a face: the navigator rail's head is
/// mono, at the size the caption rows beside it take.
///
/// `rect` is where to draw it. The caller places it, because both call sites
/// place a chip against an edge rather than in a flow — the rail's head puts it
/// at the trailing end of a row, and a node's foot lays a row of them from the
/// leading edge in.
///
/// **The DAG raster draws the same chip in vello and not through this
/// function** — `brightfield_render::asset_scene`'s `draw_view_chips` — because
/// a node's foot is inside a rasterised scene rather than an egui layout. The
/// two are one treatment because both read the height, the corner radius and
/// the padding from these three design tokens and neither carries a measure of
/// its own; `brightfield_protocol::layout`'s `view_chip_rects` is the one place
/// the node chips' rectangles are worked out.
pub fn chip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &str,
    font: egui::FontId,
    filled: bool,
    sense: egui::Sense,
    mode: Mode,
) -> egui::Response {
    let sem = semantic(mode.is_dark());
    let id = ui.id().with(("chip", label));
    let response = ui.interact(rect, id, sense);
    let painter = ui.painter();
    if filled {
        painter.rect_filled(rect, radius::CHIP, colour(sem.tabs.active_background));
    }
    painter.rect_stroke(
        rect,
        radius::CHIP,
        egui::Stroke::new(
            1.0,
            colour(if filled {
                sem.borders.default_
            } else {
                sem.borders.subtle
            }),
        ),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        colour(if filled {
            sem.tabs.active_foreground
        } else {
            sem.tabs.foreground
        }),
    );
    response
}

/// How wide a chip carrying `label` in `font` needs to be — the word measured
/// plus [`spacing::CHIP_PADDING_X`] each side.
///
/// Measured rather than counted, unlike the raster's twin: this side has a
/// font stack in front of it, and a chip sized off a char count would be wrong
/// by whatever the face's advance widths are not.
pub fn chip_width(ui: &egui::Ui, label: &str, font: egui::FontId) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER);
    galley.size().x + 2.0 * spacing::CHIP_PADDING_X
}

// ---------------------------------------------------------------------------
// Breadcrumb, toolbar, status rail
// ---------------------------------------------------------------------------

/// The breadcrumb trail, most general hop first.
pub fn breadcrumb(ui: &mut egui::Ui, crumbs: &[Crumb], mode: Mode) {
    if crumbs.is_empty() {
        return;
    }
    let sem = semantic(mode.is_dark());
    let last = crumbs.len() - 1;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::ICON_LABEL_GAP;
        for (i, crumb) in crumbs.iter().enumerate() {
            let ink = if i == last {
                sem.text.primary
            } else {
                sem.text.secondary
            };
            ui.label(
                egui::RichText::new(&crumb.label)
                    .font(ui_font())
                    .color(colour(ink)),
            );
            if i != last {
                ui.label(
                    egui::RichText::new("›")
                        .font(ui_font())
                        .color(colour(sem.text.muted)),
                );
            }
        }
    });
}

/// What a toolbar row did this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolbarDrawn {
    /// The ids actually drawn, in draw order. The test hook behind the
    /// assertion that a [`ToolbarLocation::Hidden`] entry is declared but
    /// never painted.
    pub drawn: Vec<&'static str>,
    /// The verbs the user activated.
    pub activated: Vec<Verb>,
    /// Each drawn button by its label and where it landed, index-aligned with
    /// [`Self::drawn`]. A disabled button is here too: greyed, its label
    /// still reads.
    pub controls: Vec<NamedControl>,
}

/// A pane's toolbar, with the collapse rule attached: a row in which **every**
/// control is withheld does not exist this frame.
///
/// [`toolbar_row`] draws whatever it is handed — an all-[`Hidden`] list still
/// costs a row of empty air, because `ui.horizontal` allocates its height
/// before any entry is filtered. That is the wrong default for a pane whose
/// controls are all conditional: an item with nothing to say returns `Hidden`
/// for everything, and the honest render of that is **no row at all**, not a
/// blank band above the content. This type is the mechanical source of "quiet
/// when there is nothing to show" — the item goes on *declaring* its controls
/// (so the vocabulary stays greppable and the audit stays able to check the
/// verbs), and the chrome decides existence from the declaration.
///
/// [`Hidden`]: ToolbarLocation::Hidden
#[derive(Clone, Copy, Debug)]
pub struct Toolbar<'a> {
    entries: &'a [ToolbarEntry],
}

impl<'a> Toolbar<'a> {
    /// A toolbar over a pane's declared controls.
    #[must_use]
    pub const fn new(entries: &'a [ToolbarEntry]) -> Self {
        Self { entries }
    }

    /// Whether this toolbar has anything to say — any entry in a *drawn*
    /// group. [`ToolbarLocation::Hidden`] entries are declared-but-withheld
    /// by definition, and [`ToolbarLocation::Overflow`] entries do not count
    /// either while the overflow affordance remains unbuilt ([`toolbar_row`]
    /// draws them nowhere, so a row summoned for them alone would be exactly
    /// the blank band this type exists to remove).
    #[must_use]
    pub fn has_something_to_say(&self) -> bool {
        self.entries.iter().any(|e| {
            matches!(
                e.location,
                ToolbarLocation::Leading | ToolbarLocation::Trailing
            )
        })
    }

    /// Draw the row — or nothing at all.
    ///
    /// When every entry is withheld this allocates **zero height**: the row
    /// disappears entirely rather than reserving a blank band, and the
    /// returned [`ToolbarDrawn`] is empty, which is the same answer
    /// [`toolbar_row`] gives for the entries it filters out.
    pub fn show(self, ui: &mut egui::Ui, mode: Mode) -> ToolbarDrawn {
        if !self.has_something_to_say() {
            return ToolbarDrawn::default();
        }
        toolbar_row(ui, self.entries, mode)
    }
}

/// The toolbar row: leading group, spacer, trailing group.
///
/// [`ToolbarLocation::Overflow`] entries are collected but not yet drawn —
/// the overflow affordance lands with the first row long enough to need one,
/// and until then they are reported in neither `drawn` nor `activated`, which
/// the contract test pins.
///
/// This draws unconditionally — an all-hidden list still allocates the row's
/// height, because the horizontal container reserves it before the filter
/// runs. A caller whose controls are all conditional wants [`Toolbar`], which
/// adds the existence rule on top of this.
pub fn toolbar_row(ui: &mut egui::Ui, entries: &[ToolbarEntry], mode: Mode) -> ToolbarDrawn {
    let mut out = ToolbarDrawn::default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing::CONTROL_GAP;
        for entry in entries
            .iter()
            .filter(|e| e.location == ToolbarLocation::Leading)
        {
            let (rect, verb) = toolbar_button_at(ui, entry, mode);
            out.activated.extend(verb);
            out.drawn.push(entry.id);
            out.controls
                .push(NamedControl::labelled(rect, entry.label.clone()));
        }
        let trailing: Vec<&ToolbarEntry> = entries
            .iter()
            .filter(|e| e.location == ToolbarLocation::Trailing)
            .collect();
        if !trailing.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for entry in trailing.iter().rev() {
                    let (rect, verb) = toolbar_button_at(ui, entry, mode);
                    out.activated.extend(verb);
                    out.drawn.push(entry.id);
                    out.controls
                        .push(NamedControl::labelled(rect, entry.label.clone()));
                }
            });
        }
    });
    out
}

/// One toolbar control, drawn on its own: the button, its toggle on-state,
/// its tooltip with the registry keystroke appended — and the **one** keyboard
/// focus treatment, `meridian-egui`'s [`focus_ring_for`], the same ring every
/// Meridian surface draws. Returns the entry's verb when it was activated.
///
/// Public as the primitive [`toolbar_row`]'s groups are made of, so a caller
/// composing a row shape this file does not offer still gets the identical
/// control — a second spelling of the toolbar button is how a toolbar stops
/// feeling like one thing.
///
/// [`focus_ring_for`]: meridian_egui::widgets::focus_ring_for
pub fn toolbar_button(ui: &mut egui::Ui, entry: &ToolbarEntry, mode: Mode) -> Option<Verb> {
    toolbar_button_at(ui, entry, mode).1
}

/// [`toolbar_button`], and the rect the button landed in — what
/// [`toolbar_row`] records against the entry's label in
/// [`ToolbarDrawn::controls`].
fn toolbar_button_at(
    ui: &mut egui::Ui,
    entry: &ToolbarEntry,
    mode: Mode,
) -> (egui::Rect, Option<Verb>) {
    let b = control::binding(HEADER_ROW);
    let sem = semantic(mode.is_dark());

    let text = egui::RichText::new(&entry.label).font(ui_font());
    let button = egui::Button::new(text)
        .corner_radius(radius::CONTROL)
        .min_size(egui::vec2(0.0, b.control));
    let response = ui.add_enabled(entry.enabled, button);

    if entry.on {
        // A disabled toggle still has to say it is on, but it must not come
        // back looking available. `add_enabled(false, …)` greys the button and
        // painting the full selection treatment on top put it straight back —
        // a wash at selected strength and a label at primary ink is exactly
        // what an *enabled* toggle looks like. So the on-state steps down with
        // the control: outline instead of wash, disabled ink instead of
        // primary.
        // The on-state follows the button's own corner, as its focus ring
        // does; only a row's wash is square.
        if entry.enabled {
            ui.painter()
                .add(wash_shape(response.rect, radius::CONTROL, mode));
        } else {
            ui.painter().rect_stroke(
                response.rect,
                radius::CONTROL,
                egui::Stroke::new(1.0, colour(sem.borders.subtle)),
                egui::StrokeKind::Inside,
            );
        }
        ui.painter().text(
            response.rect.center(),
            egui::Align2::CENTER_CENTER,
            &entry.label,
            ui_font(),
            colour(toggle_ink(entry.enabled, mode)),
        );
    }

    // The one focus treatment: the design system's ring, drawn only when the
    // control holds keyboard focus. egui 0.35 folds `has_focus()` into the
    // same visuals bucket as *pressed*, so without this a focused-but-idle
    // control is indistinguishable from an idle one.
    meridian_egui::widgets::focus_ring_for(ui, &response);

    let response = match &entry.tooltip {
        // The keystroke is appended here, from the registry, so a rebinding
        // can never leave a tooltip claiming a key that no longer works.
        Some(tip) => match entry.verb.keys() {
            Some(keys) => response.on_hover_text(format!("{tip}  ({keys})")),
            None => response.on_hover_text(tip.clone()),
        },
        None => response,
    };

    (response.rect, response.clicked().then_some(entry.verb))
}

/// What the status band did this frame.
///
/// `Eq` is gone from the derive because [`StatusDrawn::rect`] is a rect and a
/// rect is floats. Nothing compared two of these for equality; every reader
/// reads one field.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusDrawn {
    /// The ids drawn, in draw order.
    pub drawn: Vec<&'static str>,
    /// The verbs the user activated by a click on an entry: one that
    /// dismisses it, or the command of an entry that is a control.
    pub dismissed: Vec<Verb>,
    /// The band's rect in window space.
    pub rect: Option<egui::Rect>,
    /// Each entry a click acts on, by the hover text that says what the click
    /// does and the rect its line landed in: one a click dismisses, and one
    /// that is a control. Any other entry is a readout and is not here.
    pub controls: Vec<NamedControl>,
    /// Each entry drawn, by id, with the rect its text took, in the order
    /// they read: a leading entry cut short to leave room for the trailing
    /// ones ends where its ellipsis does, and an entry that is a control has
    /// the rect its click is taken in.
    pub rects: Vec<(&'static str, egui::Rect)>,
}

/// What sits in the middle of the status band, between its leading and trailing
/// entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusCentre<'a> {
    /// Nothing in the middle.
    #[default]
    None,
    /// A surface's key grammar, such as the asset graph's motion keys.
    Grammar(&'a str),
    /// A command's key, taught after a pointer use.
    Teaching {
        /// The command's label.
        command: &'a str,
        /// The keystroke that runs it.
        keystroke: &'a str,
    },
}

/// The height of the status band, in logical points: the design system's
/// [`spacing::BAND_HEIGHT`] (`36 pt`), matching the title and ribbon bands.
#[must_use]
pub const fn status_rail_height() -> f32 {
    spacing::BAND_HEIGHT
}

/// The per-context clock record for [`HideAffordance::Transient`] entries.
#[derive(Clone, Default)]
struct TransientClock {
    first_seen: std::collections::HashMap<(&'static str, String), f64>,
}

const TRANSIENT_CLOCK_ID: &str = "workbench-status-transient";

/// Clear any active [`HideAffordance::Transient`] timer for entries carrying
/// `id`, so a repeated event with the same text starts a fresh lifetime.
pub fn reset_status_transient(ctx: &egui::Context, id: &'static str) {
    ctx.data_mut(|data| {
        let clock =
            data.get_temp_mut_or_default::<TransientClock>(egui::Id::new(TRANSIENT_CLOCK_ID));
        clock.first_seen.retain(|(entry_id, _), _| *entry_id != id);
    });
}

/// Filter `entries` against [`HideAffordance::Transient`], tracking each
/// transient entry's arrival time in `ctx`'s memory and scheduling a repaint
/// when the soonest live one expires.
fn live_status_entries<'a>(
    ctx: &egui::Context,
    entries: &'a [StatusEntry],
) -> Vec<&'a StatusEntry> {
    let now = ctx.input(|i| i.time);
    let present: std::collections::HashSet<(&'static str, String)> = entries
        .iter()
        .filter(|e| matches!(e.hide, HideAffordance::Transient { .. }))
        .map(|e| (e.id, e.text.clone()))
        .collect();

    let id = egui::Id::new(TRANSIENT_CLOCK_ID);
    let (live_flags, min_remaining) = ctx.data_mut(|data| {
        let clock = data.get_temp_mut_or_default::<TransientClock>(id);
        clock.first_seen.retain(|k, _| present.contains(k));

        let mut flags = Vec::with_capacity(entries.len());
        let mut soonest: Option<f64> = None;
        for entry in entries {
            let keep = match entry.hide {
                HideAffordance::Transient { ms } => {
                    let key = (entry.id, entry.text.clone());
                    let first = clock.first_seen.entry(key).or_insert(now);
                    if now < *first {
                        *first = now;
                    }
                    let limit = f64::from(ms) / 1000.0;
                    let elapsed = now - *first;
                    if elapsed < limit {
                        let remaining = limit - elapsed;
                        soonest = Some(soonest.map_or(remaining, |r| r.min(remaining)));
                        true
                    } else {
                        false
                    }
                }
                HideAffordance::Verb(_) | HideAffordance::WithRail | HideAffordance::Control(_) => {
                    true
                }
            };
            flags.push(keep);
        }
        (flags, soonest)
    });

    if let Some(remaining) = min_remaining {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
    }

    entries
        .iter()
        .zip(live_flags)
        .filter_map(|(entry, keep)| keep.then_some(entry))
        .collect()
}

/// The status band: leading entries at the left, an optional centre line
/// (a surface's key grammar or a taught command key), and trailing entries at
/// the right.
///
/// Drawn inside a fixed bottom `Panel` framed with [`band_frame`]. Enforces
/// [`HideAffordance::Transient`] by dropping entries whose lifetime has
/// elapsed and requesting a repaint for the next expiry.
pub fn status_band(
    ui: &mut egui::Ui,
    entries: &[StatusEntry],
    centre: StatusCentre<'_>,
    mode: Mode,
) -> StatusDrawn {
    let mut out = StatusDrawn::default();
    let rect = ui.max_rect();
    out.rect = Some(rect);

    let live = live_status_entries(ui.ctx(), entries);
    let mut left_end = rect.left();
    let mut right_start = rect.right();

    // Draw trailing entries first so the right end keeps its space even in a
    // narrow window; append their drawn records after leading entries so
    // `StatusDrawn::drawn` keeps leading-then-trailing order.
    let trailing: Vec<&StatusEntry> = live
        .iter()
        .copied()
        .filter(|e| e.side == StatusSide::Trailing)
        .collect();
    let mut trailing_out = StatusDrawn::default();
    if !trailing.is_empty() {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        child.shrink_clip_rect(rect);
        child.spacing_mut().item_spacing.x = spacing::CONTROL_GAP;
        for entry in trailing.iter().rev() {
            let drawn_rect = draw_status_entry(&mut child, entry, None, mode, &mut trailing_out);
            right_start = right_start.min(drawn_rect.left());
        }
    }

    let leading: Vec<&StatusEntry> = live
        .iter()
        .copied()
        .filter(|e| e.side == StatusSide::Leading)
        .collect();
    if !leading.is_empty() {
        let leading_right = if right_start < rect.right() {
            (right_start - spacing::SPACE_3).max(rect.left())
        } else {
            rect.right()
        };
        let leading_rect =
            egui::Rect::from_min_max(rect.min, egui::pos2(leading_right, rect.bottom()));
        if leading_rect.width() > 0.0 {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(leading_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            child.shrink_clip_rect(leading_rect);
            child.spacing_mut().item_spacing.x = spacing::CONTROL_GAP;
            let limits = leading_widths(&child, &leading, leading_rect.width());
            for (entry, limit) in leading.into_iter().zip(limits) {
                let drawn_rect = draw_status_entry(&mut child, entry, limit, mode, &mut out);
                left_end = left_end.max(drawn_rect.right().min(leading_right));
            }
        }
    }

    // The trailing entries were drawn from the right edge inward, and are
    // recorded in the order they read, left to right.
    out.drawn.extend(trailing_out.drawn.into_iter().rev());
    out.dismissed.extend(trailing_out.dismissed);
    out.controls.extend(trailing_out.controls.into_iter().rev());
    out.rects.extend(trailing_out.rects.into_iter().rev());

    let avail_left = if left_end > rect.left() {
        left_end + spacing::SPACE_3
    } else {
        rect.left()
    };
    let avail_right = if right_start < rect.right() {
        right_start - spacing::SPACE_3
    } else {
        rect.right()
    };
    if avail_right > avail_left {
        draw_status_centre(ui, rect, avail_left, avail_right, centre, mode);
    }

    out
}

#[derive(Clone, Default)]
struct TeachingWidthCache {
    last: Option<(String, String, f32)>,
}

const TEACHING_WIDTH_CACHE_ID: &str = "workbench-status-teaching-width";

fn draw_status_centre(
    ui: &mut egui::Ui,
    band: egui::Rect,
    avail_left: f32,
    avail_right: f32,
    centre: StatusCentre<'_>,
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    let (text, font, color) = match centre {
        StatusCentre::None => return,
        StatusCentre::Grammar(line) => (
            line.to_string(),
            egui::TextStyle::Small.resolve(ui.style()),
            colour(sem.text.muted),
        ),
        StatusCentre::Teaching { command, keystroke } => {
            draw_status_teaching(ui, band, avail_left, avail_right, command, keystroke);
            return;
        }
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.clone(), font.clone(), color);
    let width = galley.size().x;
    let avail_width = avail_right - avail_left;
    let left = if width <= avail_width {
        let ideal = band.center().x - width * 0.5;
        ideal.clamp(avail_left, avail_right - width)
    } else {
        avail_left
    };
    let slot = egui::Rect::from_min_max(
        egui::pos2(left, band.top()),
        egui::pos2((left + width).min(avail_right), band.bottom()),
    );
    let clip = egui::Rect::from_min_max(
        egui::pos2(avail_left, band.top()),
        egui::pos2(avail_right, band.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(slot)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.shrink_clip_rect(clip);
    child.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).truncate());
}

/// Draw [`meridian_egui::teaching_message`] centred on `band` within
/// `[avail_left, avail_right]`, caching the measured width so subsequent passes
/// place it at the exact centre without duplicating its width math.
fn draw_status_teaching(
    ui: &mut egui::Ui,
    band: egui::Rect,
    avail_left: f32,
    avail_right: f32,
    command: &str,
    keystroke: &str,
) {
    let avail_width = avail_right - avail_left;
    let clip = egui::Rect::from_min_max(
        egui::pos2(avail_left, band.top()),
        egui::pos2(avail_right, band.bottom()),
    );
    let top = band.center().y - spacing::ROW_GRID * 0.5;
    let cached = ui.ctx().data(|data| {
        data.get_temp::<TeachingWidthCache>(egui::Id::new(TEACHING_WIDTH_CACHE_ID))
            .and_then(|c| c.last)
            .filter(|(c, k, _)| c == command && k == keystroke)
            .map(|(_, _, w)| w)
    });
    let (slot, layout) = if let Some(width) = cached {
        let left = if width <= avail_width {
            let ideal = band.center().x - width * 0.5;
            ideal.clamp(avail_left, avail_right - width)
        } else {
            avail_left
        };
        (
            egui::Rect::from_min_max(
                egui::pos2(left, top),
                egui::pos2((left + width).min(avail_right), top + spacing::ROW_GRID),
            ),
            egui::Layout::left_to_right(egui::Align::Center),
        )
    } else {
        (
            egui::Rect::from_min_max(
                egui::pos2(avail_left, top),
                egui::pos2(avail_right, top + spacing::ROW_GRID),
            ),
            egui::Layout::top_down(egui::Align::Center),
        )
    };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(slot).layout(layout));
    child.shrink_clip_rect(clip);
    let response = meridian_egui::teaching_message(&mut child, command, keystroke);
    let width = response.rect.width();
    if cached.is_none_or(|w| (w - width).abs() > 0.5) {
        ui.ctx().data_mut(|data| {
            let cache = data.get_temp_mut_or_default::<TeachingWidthCache>(egui::Id::new(
                TEACHING_WIDTH_CACHE_ID,
            ));
            cache.last = Some((command.to_string(), keystroke.to_string(), width));
        });
        let ideal_left = if width <= avail_width {
            (band.center().x - width * 0.5).clamp(avail_left, avail_right - width)
        } else {
            avail_left
        };
        if (response.rect.left() - ideal_left).abs() > 0.5 {
            ui.ctx().request_discard("centre teaching message");
            ui.ctx().request_repaint();
        }
    }
}

/// The least width a leading entry is cut to before the next widest gives way:
/// enough for a word and its ellipsis.
const STATUS_ENTRY_FLOOR: f32 = 48.0;

/// The width each of `leading` may take in `room`, `None` for an entry drawn
/// whole. When the entries do not fit, the widest gives way first, cut down to
/// what leaves the rest room (no further than [`STATUS_ENTRY_FLOOR`]), then the
/// next widest, so a long line such as a brush's condition is shortened before
/// the short counts and actions after it are pushed out of the band.
fn leading_widths(ui: &egui::Ui, leading: &[&StatusEntry], room: f32) -> Vec<Option<f32>> {
    let natural: Vec<f32> = leading
        .iter()
        .map(|entry| {
            ui.painter()
                .layout_no_wrap(
                    entry.text.clone(),
                    status_entry_font(entry),
                    egui::Color32::PLACEHOLDER,
                )
                .size()
                .x
        })
        .collect();
    let mut widths = natural.clone();
    let gaps = ui.spacing().item_spacing.x * leading.len().saturating_sub(1) as f32;
    let mut over = widths.iter().sum::<f32>() + gaps - room;
    while over > 0.5 {
        let Some((at, &widest)) = widths
            .iter()
            .enumerate()
            .filter(|(_, w)| **w > STATUS_ENTRY_FLOOR)
            .max_by(|a, b| a.1.total_cmp(b.1))
        else {
            break;
        };
        let cut = (widest - over).max(STATUS_ENTRY_FLOOR);
        over -= widest - cut;
        widths[at] = cut;
    }
    widths
        .into_iter()
        .zip(natural)
        .map(|(w, n)| (w < n).then_some(w))
        .collect()
}

/// The registry's verb a status entry can carry to take back what it names.
const UNDO_VERB: &str = "undo";
/// The registry's verb a status entry can carry to promote a brushed selection
/// into the grid's `where` filter.
const KEEP_SELECTION_AS_FILTER_VERB: &str = "keep-selection-as-filter";

/// A status entry that is a control: its mark, when it has one, then its words,
/// on the frame's hover fill under the pointer. A click runs its command, which
/// the caller reads from [`StatusDrawn::dismissed`] beside the dismissals.
fn draw_status_control(
    ui: &mut egui::Ui,
    entry: &StatusEntry,
    control: crate::subject::StatusControl,
    mode: Mode,
    out: &mut StatusDrawn,
) -> egui::Rect {
    let sem = semantic(mode.is_dark());
    // Reserved before the words are drawn, so the hover fill lies under them.
    let ground = ui.painter().add(egui::Shape::Noop);
    let trailing = ui.layout().main_dir() == egui::Direction::RightToLeft;
    // The control's own padding is laid out either side of its words, so the
    // room its hover fill takes is room no neighbour is drawn in.
    ui.add_space(spacing::SPACE_2);
    let drawn = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::ICON_LABEL_GAP;
            let words = |ui: &mut egui::Ui| {
                let text = egui::RichText::new(&entry.text)
                    .font(ui_font())
                    .color(tone_colour(entry.tone, mode));
                ui.add(egui::Label::new(text).extend().selectable(false))
                    .rect
            };
            let mark = |ui: &mut egui::Ui| {
                control
                    .mark
                    .map(|mark| meridian_egui::step_mark(ui, mark, false).rect)
            };
            // The mark stands before the words at either end of the band.
            let (mark, words) = if trailing {
                let words = words(ui);
                (mark(ui), words)
            } else {
                let mark = mark(ui);
                (mark, words(ui))
            };
            mark.map_or(words, |mark| mark.union(words))
        })
        .inner;
    ui.add_space(spacing::SPACE_2);
    // Sensed over the mark and the words together, after both are drawn, so
    // the one control answers the pointer wherever on it the pointer is.
    let hit = egui::Rect::from_center_size(
        drawn.center(),
        egui::vec2(
            drawn.width() + 2.0 * spacing::SPACE_2,
            spacing::ROW_GRID.min(ui.max_rect().height()),
        ),
    );
    out.rects.push((entry.id, hit));
    out.controls.push(NamedControl::hovered(hit, control.hover));
    let response = ui.interact(
        hit,
        ui.id().with(("status-control", entry.id)),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.painter().set(
            ground,
            egui::Shape::rect_filled(hit, radius::CONTROL, colour(sem.surfaces.frame_hover)),
        );
    }
    let hint = control.verb.keys().map_or_else(
        || control.hover.to_string(),
        |k| format!("{}  ({k})", control.hover),
    );
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked()
    {
        out.dismissed.push(control.verb);
    }
    hit
}

fn draw_status_entry(
    ui: &mut egui::Ui,
    entry: &StatusEntry,
    limit: Option<f32>,
    mode: Mode,
    out: &mut StatusDrawn,
) -> egui::Rect {
    out.drawn.push(entry.id);
    if let HideAffordance::Control(control) = entry.hide {
        return draw_status_control(ui, entry, control, mode, out);
    }
    let text = egui::RichText::new(&entry.text)
        .font(status_entry_font(entry))
        .color(tone_colour(entry.tone, mode));
    let label = match limit {
        // Cut short with an ellipsis; the whole line is the label's hover text.
        Some(width) => {
            ui.scope(|ui| {
                ui.set_max_width(width);
                ui.add(egui::Label::new(text).truncate())
            })
            .inner
        }
        None => ui.add(egui::Label::new(text).extend()),
    };
    out.rects.push((entry.id, label.rect));
    if let HideAffordance::Verb(verb) = entry.hide {
        // A dismissable entry says so by being clickable, and the keystroke
        // that also clears it comes from the registry. The word is what a
        // click does: an entry that names an edit takes the edit back, and
        // promoting a brush keeps it as the grid's filter.
        let word = match verb.as_str() {
            UNDO_VERB => "undo",
            KEEP_SELECTION_AS_FILTER_VERB => "keep as filter",
            _ => "dismiss",
        };
        let hint = verb
            .keys()
            .map_or_else(|| word.to_string(), |k| format!("{word}  ({k})"));
        out.controls
            .push(NamedControl::hovered(label.rect, hint.clone()));
        if label
            .interact(egui::Sense::click())
            .on_hover_text(hint)
            .clicked()
        {
            out.dismissed.push(verb);
        }
    }
    label.rect
}

// ---------------------------------------------------------------------------
// The empty state
// ---------------------------------------------------------------------------

/// What an empty state did this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EmptyStateDrawn {
    /// Set when the user took the resolving action.
    pub activated: Option<Action>,
    /// Where the resolving action's button drew, in window-space logical
    /// points — `None` when the empty state offers none.
    ///
    /// Reported for the reason a top bar reports its switcher's rect: the test
    /// that proves a user can actually take this action has to *click* the
    /// button, and the empty state is drawn by the chrome rather than by the
    /// pane, so no [`crate::Item`] can record it. A coordinate typed against a
    /// layout nothing derived it from lands today and goes on being green
    /// while clicking empty pane the first time a headline wraps.
    pub affordance: Option<egui::Rect>,
}

/// Paint an empty state, centred in the pane.
///
/// The shell calls this *instead of* the item's own draw, which is what makes
/// an empty state impossible to forget: it is not a branch a pane author has
/// to remember to write.
pub fn empty_state(ui: &mut egui::Ui, empty: &EmptyState, mode: Mode) -> EmptyStateDrawn {
    let sem = semantic(mode.is_dark());
    let mut out = EmptyStateDrawn::default();
    ui.vertical_centered(|ui| {
        ui.add_space(spacing::SECTION_GAP);
        ui.label(
            egui::RichText::new(&empty.headline)
                .font(ui_font())
                .color(colour(sem.text.primary)),
        );
        ui.add_space(spacing::SPACE_3);
        ui.label(
            egui::RichText::new(&empty.body)
                .font(ui_font())
                .color(colour(sem.text.muted)),
        );
        if let Some(next) = &empty.next {
            ui.add_space(spacing::CONTROL_GAP);
            let button = affordance_button(ui, next);
            out.affordance = Some(button.rect);
            if button.clicked() {
                out.activated = Some(next.action);
            }
        }
    });
    out
}

fn affordance_button(ui: &mut egui::Ui, next: &Affordance) -> egui::Response {
    let b = control::binding(spacing::ROW_GRID);
    // A verb's keystroke is rendered from the registry, never stored on the
    // affordance — one source of truth, so a rebinding cannot make the label
    // lie. An `Action::Open` has no keystroke to render and gets none, which
    // is what stops it borrowing an unrelated verb's key to look bindable.
    let label = match next.action {
        Action::Verb(verb) => verb
            .keys()
            .map_or_else(|| next.label.clone(), |k| format!("{}  {k}", next.label)),
        Action::Open(_) => next.label.clone(),
    };
    ui.add(
        egui::Button::new(egui::RichText::new(label).font(ui_font()))
            .corner_radius(radius::CONTROL)
            .min_size(egui::vec2(0.0, b.control)),
    )
}

/// A row that can be selected, drawn by egui's selectable button with square
/// corners.
///
/// `theme::apply` gives egui's own widgets the control corner, so a bare
/// `Ui::selectable_label` or `selectable_value` rounds its hover and selection
/// fills. A row's fills stay square, as the design system's corner ruling
/// says, so every list of choices built from egui's selectable widget goes
/// through here.
pub fn selectable_row<'a>(
    ui: &mut egui::Ui,
    selected: bool,
    text: impl egui::IntoAtoms<'a>,
) -> egui::Response {
    ui.add(egui::Button::selectable(selected, text).corner_radius(radius::NONE))
}

// ---------------------------------------------------------------------------
// Unit tests — the Toolbar existence rule, which is a property of this file.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use brightfield_keys::BindingContext;

    use super::*;
    use crate::subject::{Icon, ToolbarEntry};

    /// A real registered verb — the entries here must survive `Verb::new`'s
    /// debug assertion, and inventing one would trip it by design.
    fn verb() -> Verb {
        let name = brightfield_keys::registry()
            .first()
            .expect("the keyboard registry is not empty")
            .longname;
        Verb::new(name)
    }

    /// Run one frame and report how much vertical space `add` consumed.
    fn height_consumed(add: impl FnOnce(&mut egui::Ui) -> ToolbarDrawn) -> (ToolbarDrawn, f32) {
        let ctx = egui::Context::default();
        let mut slot = None;
        let mut add = Some(add);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(400.0, 300.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            if let Some(add) = add.take() {
                let before = ui.cursor().min.y;
                let drawn = add(ui);
                let after = ui.cursor().min.y;
                slot = Some((drawn, after - before));
            }
        });
        slot.expect("the frame ran")
    }

    /// The existence rule itself: a toolbar in which every control is
    /// withheld does not exist — zero height, nothing drawn, nothing
    /// activatable. This is the mechanical source of "quiet when there is
    /// nothing to show": the item keeps *declaring* the control (greppable,
    /// auditable), and the row vanishes.
    #[test]
    fn a_toolbar_of_only_hidden_entries_takes_no_space_at_all() {
        let entries = vec![
            ToolbarEntry::button("a", "Not now", verb()).at(ToolbarLocation::Hidden),
            ToolbarEntry::button("b", "Also not now", verb()).at(ToolbarLocation::Hidden),
        ];
        let toolbar = Toolbar::new(&entries);
        assert!(!toolbar.has_something_to_say());
        let (drawn, height) = height_consumed(|ui| toolbar.show(ui, Mode::Light));
        assert_eq!(
            drawn,
            ToolbarDrawn::default(),
            "nothing drawn, nothing armed"
        );
        assert_eq!(
            height, 0.0,
            "an all-hidden toolbar reserved {height}pt of blank band"
        );
    }

    /// An empty declaration is the same answer as an all-hidden one.
    #[test]
    fn a_toolbar_with_no_entries_takes_no_space_either() {
        let toolbar = Toolbar::new(&[]);
        assert!(!toolbar.has_something_to_say());
        let (_, height) = height_consumed(|ui| toolbar.show(ui, Mode::Light));
        assert_eq!(height, 0.0);
    }

    /// One offered control brings the row back — and the hidden sibling stays
    /// declared-but-unpainted, exactly as [`toolbar_row`] treats it.
    #[test]
    fn one_visible_entry_summons_the_row_and_hidden_siblings_stay_unpainted() {
        let entries = vec![
            ToolbarEntry::button("offered", "Clear", verb()),
            ToolbarEntry::button("withheld", "Not now", verb()).at(ToolbarLocation::Hidden),
        ];
        let toolbar = Toolbar::new(&entries);
        assert!(toolbar.has_something_to_say());
        let (drawn, height) = height_consumed(|ui| toolbar.show(ui, Mode::Light));
        assert_eq!(drawn.drawn, vec!["offered"]);
        assert!(
            height > 0.0,
            "an offered control did not bring the row back"
        );
    }

    // -----------------------------------------------------------------------
    // The chrome a module owns
    // -----------------------------------------------------------------------

    /// Run one frame over a fixed pane and hand back both what the body
    /// produced and the triangles that would reach the GPU.
    fn frame_pixels<R>(body: impl FnOnce(&mut egui::Ui) -> R) -> (R, Vec<egui::ClippedPrimitive>) {
        let ctx = egui::Context::default();
        let mut out = None;
        let mut body = Some(body);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(400.0, 300.0),
            )),
            ..Default::default()
        };
        let full = ctx.run_ui(input, |ui| {
            if let Some(body) = body.take() {
                out = Some(body(ui));
            }
        });
        let primitives = ctx.tessellate(full.shapes, full.pixels_per_point);
        (out.expect("the frame body always runs"), primitives)
    }

    /// The triangles of a frame, as comparable text.
    fn triangles(primitives: &[egui::ClippedPrimitive]) -> String {
        let mut out = String::new();
        for primitive in primitives {
            out.push_str(&format!("clip {:?}\n", primitive.clip_rect));
            if let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive {
                for vertex in &mesh.vertices {
                    out.push_str(&format!("  v {vertex:?}\n"));
                }
                out.push_str(&format!("  i {:?}\n", mesh.indices));
            }
        }
        out
    }

    /// Whether any vertex in the frame was painted in exactly `ink`. A clipped
    /// shape contributes no vertices at all, so absence is an assertion.
    fn painted(primitives: &[egui::ClippedPrimitive], ink: egui::Color32) -> bool {
        primitives.iter().any(|p| match &p.primitive {
            egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.iter().any(|v| v.color == ink),
            egui::epaint::Primitive::Callback(_) => false,
        })
    }

    /// A marker no chrome paints, so its position in the tessellated output is
    /// unambiguous.
    const MARKER: egui::Color32 = egui::Color32::from_rgb(7, 11, 13);

    fn paint_marker(ui: &egui::Ui) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(30.0, 10.0)),
            0.0,
            MARKER,
        );
    }

    /// The rule that makes [`module_frame`] an extension of [`pane_frame`]
    /// rather than a fork of it: a module which declares no chrome draws into
    /// exactly the rect an item with no module chrome at all draws into.
    ///
    /// Asserted on the triangles rather than on the rect, because a rect that
    /// matched while the clip did not would still move pixels.
    #[test]
    fn a_module_that_declares_no_chrome_draws_where_a_plain_item_does() {
        let (_, plain) = frame_pixels(|ui| {
            let subject = Subject::new("Rows", Icon("list"), BindingContext::Workspace);
            let body = pane_frame(ui, &subject, true, Mode::Light);
            paint_marker(&body);
        });

        let (drawn, module) = frame_pixels(|ui| {
            let subject = Subject::new("Rows", Icon("list"), BindingContext::Workspace);
            let mut body = pane_frame(ui, &subject, true, Mode::Light);
            let (inner, drawn) = module_frame(&mut body, &[], Mode::Light);
            paint_marker(&inner);
            drawn
        });

        assert_eq!(
            drawn,
            ToolbarDrawn::default(),
            "nothing drawn, nothing armed"
        );
        assert!(
            triangles(&plain).contains(&format!("{MARKER:?}")),
            "the marker never reached the frame, so the comparison proves nothing"
        );
        assert_eq!(
            triangles(&plain),
            triangles(&module),
            "a module with no declared chrome moved the pixels of the pane it \
             sits in"
        );
    }

    /// A declared control takes its row out of the **module's** rect: the
    /// module's body starts below the strip, by the row the toolbar itself
    /// measures plus the gap this file reserves.
    #[test]
    fn a_declared_control_takes_a_row_out_of_the_modules_own_rect() {
        let entries = vec![ToolbarEntry::button("log", "Log", verb())];
        // What the row costs, measured by the toolbar rather than typed here.
        let (_, row) = height_consumed(|ui| Toolbar::new(&entries).show(ui, Mode::Light));
        assert!(
            row > 0.0,
            "the row drew nothing, so there is nothing to place"
        );

        let ((top_before, top_after, drawn), _) = frame_pixels(|ui| {
            let before = ui.max_rect().top();
            let (body, drawn) = module_frame(ui, &entries, Mode::Light);
            (before, body.max_rect().top(), drawn)
        });

        assert_eq!(drawn.drawn, vec!["log"], "the control drew");
        let expected = row + spacing::SPACE_2;
        assert!(
            (top_after - top_before - expected).abs() < 0.01,
            "the module's body starts {}pt below its rect; the strip and its \
             gap come to {expected}pt",
            top_after - top_before
        );
    }

    /// The clip half of the strip rule: a module that reaches for
    /// `ui.painter()` and paints over its own control strip is clipped away.
    ///
    /// [`module_frame`] reserves the strip out of the module's rect, but
    /// `Ui::new_child` clones the parent's painter — clip rect included — so
    /// `max_rect` alone constrains layout and nothing else. Delete
    /// `shrink_clip_rect` in [`module_frame`] and this goes red; the same rule
    /// on [`pane_frame`] is pinned the same way, by
    /// `a_pane_that_paints_its_own_header_through_its_ui_is_clipped_away` in
    /// `crates/brightfield-workbench/tests/chrome_rules.rs`.
    ///
    /// What it does **not** claim: the clip does not reach `egui::Area` or
    /// `ctx.layer_painter`, which take a fresh layer from the `Context`.
    /// Against those the rule is a review rule, as it is for a pane.
    #[test]
    fn a_module_that_paints_over_its_own_control_strip_is_clipped_away() {
        // Two colours nothing else in the frame uses, so presence and absence
        // are both unambiguous.
        const STRIP_INTRUDER: egui::Color32 = egui::Color32::from_rgb(255, 0, 255);
        const HONEST_BODY: egui::Color32 = egui::Color32::from_rgb(0, 255, 0);

        let entries = vec![ToolbarEntry::button("log", "Log", verb())];
        let ((strip_top, body_top), primitives) = frame_pixels(|ui| {
            let outer = ui.max_rect();
            let (body, drawn) = module_frame(ui, &entries, Mode::Light);
            assert_eq!(drawn.drawn, vec!["log"], "no strip drew, so none to cover");
            let rect = body.max_rect();
            // Over the strip the module just drew, through the module's own Ui.
            body.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(outer.left() + 4.0, outer.top()),
                    egui::pos2(outer.left() + 60.0, outer.top() + 4.0),
                ),
                0.0,
                STRIP_INTRUDER,
            );
            // …and something the module is entitled to draw, so a frame that
            // painted nothing — or a clip that swallowed everything — cannot
            // pass this by accident.
            body.painter().rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(30.0, 10.0)),
                0.0,
                HONEST_BODY,
            );
            (outer.top(), rect.top())
        });

        assert!(
            body_top >= strip_top + 4.0,
            "the body starts {}pt below the module's rect, so the intruder \
             above is inside the body and this test proves nothing",
            body_top - strip_top
        );
        assert!(
            painted(&primitives, HONEST_BODY),
            "the positive control never reached the frame, so the negative \
             below proves nothing"
        );
        assert!(
            !painted(&primitives, STRIP_INTRUDER),
            "a module painted over its own control strip through its own Ui"
        );
    }

    /// A control the kind withholds does not summon a strip, exactly as a
    /// withheld pane control does not summon a toolbar row — the existence
    /// rule reaches the module chrome because the module chrome is built on
    /// [`Toolbar`] rather than beside it.
    #[test]
    fn a_module_whose_controls_are_all_withheld_gets_no_strip() {
        let entries =
            vec![ToolbarEntry::button("later", "Log", verb()).at(ToolbarLocation::Hidden)];
        let ((top_before, top_after, drawn), _) = frame_pixels(|ui| {
            let before = ui.max_rect().top();
            let (body, drawn) = module_frame(ui, &entries, Mode::Light);
            (before, body.max_rect().top(), drawn)
        });
        assert_eq!(drawn, ToolbarDrawn::default());
        assert!(
            (top_after - top_before).abs() < f32::EPSILON,
            "a withheld control reserved {}pt",
            top_after - top_before
        );
    }

    /// Overflow does not summon the row: [`toolbar_row`] draws overflow
    /// entries nowhere until the affordance lands, so a row summoned for them
    /// alone would be a blank band — the exact thing the rule removes. This
    /// test is the tripwire for that landing: when the affordance arrives,
    /// overflow entries become something to say, and this flips.
    #[test]
    fn overflow_alone_does_not_summon_a_row_nothing_would_draw_into() {
        let entries =
            vec![ToolbarEntry::button("later", "More", verb()).at(ToolbarLocation::Overflow)];
        let toolbar = Toolbar::new(&entries);
        assert!(!toolbar.has_something_to_say());
        let (drawn, height) = height_consumed(|ui| toolbar.show(ui, Mode::Light));
        assert_eq!(drawn, ToolbarDrawn::default());
        assert_eq!(height, 0.0);
    }

    // -----------------------------------------------------------------------
    // The sheet's corner at a site no shipped baseline reaches
    // -----------------------------------------------------------------------

    /// [`orphan_pane`] draws at the sheet's corner and has no pixel baseline
    /// behind it: a shipped layout resolves each pane it names, so no
    /// snapshot test renders a missing one. This pins it a level down from
    /// pixels instead of skipping it.
    ///
    /// A rounded rect's tessellation places no vertex at the rect's exact
    /// geometric corner: the curve starts short of it, the radius in along
    /// each edge. A square fill's nearest vertex to the corner is its feather
    /// diagonal away, about 0.7 px. At [`radius::PANEL`] the arc's nearest
    /// vertex is `r(sqrt 2 - 1)`, about 1.2 px, further in again by the
    /// feather. So a fill vertex within 1 px of a corner says the fill drew
    /// square, and one within the radius and its feather says the fill
    /// reached the corner at all.
    #[test]
    fn an_orphan_panes_fill_is_rounded_at_each_corner_as_a_sheet_is() {
        let key = PaneKey::new(crate::item::ItemId::new("test-orphan-pane"));
        let (_, primitives) = frame_pixels(|ui| orphan_pane(ui, key, Mode::Light));

        let sem = semantic(Mode::Light.is_dark());
        let fill = colour(sem.surfaces.sunken);
        let outer = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 300.0));
        let corners = [
            outer.left_top(),
            outer.right_top(),
            outer.left_bottom(),
            outer.right_bottom(),
        ];

        const SQUARE: f32 = 1.0;
        let reach = SHEET_RADIUS + 1.0;

        for corner in corners {
            let nearest = primitives
                .iter()
                .filter_map(|p| match &p.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => Some(mesh),
                    egui::epaint::Primitive::Callback(_) => None,
                })
                .flat_map(|mesh| mesh.vertices.iter())
                .filter(|v| v.color == fill)
                .map(|v| (v.pos.to_vec2() - corner.to_vec2()).length())
                .fold(f32::INFINITY, f32::min);
            assert!(
                nearest < reach,
                "no fill vertex within {reach}px of {corner:?}: the fill never \
                 reached this corner, so its shape proves nothing"
            );
            assert!(
                nearest > SQUARE,
                "a fill vertex {nearest}px from {corner:?}: orphan_pane's fill \
                 is square, where a sheet is rounded"
            );
        }
    }
}

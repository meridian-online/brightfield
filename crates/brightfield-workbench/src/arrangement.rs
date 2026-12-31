//! The window's arrangement: which regions it lays out, what fills each one,
//! and how much of its own axis each one takes.
//!
//! # Why this exists
//!
//! The extents a window lays itself out with were literals in the shell's draw
//! path, and the same numbers were literals a second time in the arithmetic
//! that sizes the window before any frame exists. Two spellings of one measure
//! is the drift [`crate::registry`] was written to end for panes; this ends it
//! for the regions those panes sit in. The rule is the one
//! `protocol_registry()` already follows in the shell: one declaration, read by
//! whatever needs it, with no second copy held elsewhere.
//!
//! `the_drawn_regions_match_the_declared_arrangement` in the shell's
//! `tests/arrangement.rs` is what makes that true rather than aspirational: it
//! lays a real frame out, reads back the rect each region was drawn at, and
//! compares it with the extent declared here. A draw path holding its own
//! number reddens it.
//!
//! # The shape of an arrangement
//!
//! A [`Region`] is a name, an [`Edge`], an [`Extent`], an [`Occupant`] and a
//! [`RegionFrame`]. An [`Arrangement`] is an ordered list of them: the order
//! is the order the shell adds the panels in, which is what decides whether a
//! rail spans past a band or stops short of it.
//!
//! The frame is the region's *style* — its fill, its inner margin and its
//! border — and it is a name here rather than an `egui::Frame` because an
//! arrangement is a `static` and a fill has to be resolved against a live
//! `Ui`. [`crate::chrome`] carries one function per kind, and
//! [`crate::chrome::region_frame`] is the dispatcher the draw path calls.
//! Naming it is what makes "does every region have a style?" a question with
//! an answer: before this field existed the bands took whatever frame egui
//! defaults a panel to, and nothing in the workspace could say so.
//!
//! Three extents, and the difference between them is a decision rather than a
//! detail:
//!
//! - [`Extent::Band`] is fixed and not resizable. A band carries one row of
//!   chrome; letting the user drag it would be offering a choice with no
//!   content behind it.
//! - [`Extent::Rail`] carries a default and a floor, and is resizable between
//!   them. The floor is the width past which the rail's content stops being
//!   readable rather than merely tight.
//! - [`Extent::Remainder`] is the canvas: whatever the bands and rails leave.
//!
//! [`Extent::Overlay`] is the fourth, and it floats rather than taking room
//! from a sibling — see its own docs. No shipped region floats today;
//! `no_shipped_region_floats` holds that invariant.
//!
//! # Collapsing is a second question, so it is a second field
//!
//! [`Collapse`] says whether the user may take a region's axis back, and how
//! much of that axis stays behind when they do. It sits beside [`Extent`] on
//! [`Region`] rather than becoming a fifth case of it, and the two questions
//! really are independent: a rail that collapses still opens at its default,
//! still refuses to narrow past its floor, and is still resizable, so what
//! [`Extent`] answers is unchanged when a region gains a collapsed state.
//!
//! A fifth variant would change the answer for the four readers that match on
//! [`Extent`] today — `band_extent`, `rail_default` and `rail_min` in the
//! shell's draw path, and [`audit_arrangement`] here. The first three panic on
//! an extent they do not recognise, so a collapsible rail spelled as its own
//! variant would stop being a rail to the draw path, to the arithmetic that
//! sizes the window and to the audit at the same moment, and each of them
//! would need a second spelling of "rail". Two spellings of one measure is the
//! drift this module exists to end.
//!
//! What stays behind is declared per region rather than taken from one
//! constant. The navigator collapses to [`NAVIGATOR_THIN_WIDTH`] — room for
//! its thin column of step marks — while the inspector collapses to
//! [`chrome::rail_selector_height`] as a side stub. The bottom ledger rail
//! goes away whole and names the control that brings it back, the status
//! band's run status ([`Collapse::AwayReopenedBy`]).
//! `the_collapsed_ledger_draws_nothing_and_reopens_from_the_foot` and
//! `the_navigator_rail_collapses_from_its_strip_and_reopens` are the two ends
//! of that, drawn.
//!
//! # More than one arrangement, at the cost of a declaration
//!
//! [`spine_left`] is the arrangement the window ships with. A second one is a
//! second `static` here and a second name, and deliberately not a second draw
//! path: the shell's draw path reads regions by id, so an arrangement that
//! declares the same ids in different places is drawn by the code that is
//! already there.
//!
//! It is not, on its own, a second arrangement on screen. Both of the shell's
//! readers — its draw path and the arithmetic that sizes the window before a
//! frame exists — call [`default_arrangement`], which takes no argument and
//! answers [`spine_left`]. Reaching a second one is that function growing a
//! parameter and those two call sites being given something to pass it; until
//! then a `static` added here is declared and unread.
//!
//! # What each region is for
//!
//! This module says where the regions are and how much room each takes.
//! `docs/chrome.md` says what each one carries and why: the title band, the
//! ribbon's command row, the navigator and inspector rails, the console in
//! the ledger rail, and the status band.

use crate::chrome;
use crate::item::ItemId;

// ---------------------------------------------------------------------------
// The band measures
// ---------------------------------------------------------------------------

/// The title band's height in logical points: the app's identity, the way back
/// to the front door, and the subject.
///
/// The design system's [`spacing::BAND_HEIGHT`](meridian_design::spacing::BAND_HEIGHT)
/// (`36 pt`), which [`chrome::status_rail_height`] also reads for the status
/// band. Declared rather than measured for the reason the module docs give:
/// the window is sized before a frame exists, so a content-sized band has no
/// height to read.
pub const TITLE_BAND_HEIGHT: f32 = meridian_design::spacing::BAND_HEIGHT;

/// How far the title band's first control stands from the window's left edge on macOS, where
/// the window's close, minimise and zoom buttons sit over the band's left end.
///
/// The window draws its content under a hidden title bar there, so those three buttons float over
/// the band rather than above it. On a Mac running macOS 26 and later they end 69 points in, centred
/// 16 points down, which sits 2 points above the 18-point midline of the 36-point title band. This
/// clears them with a control gap to spare. Other platforms draw their window controls outside the
/// window's content and use none of it.
pub const WINDOW_CONTROLS_INSET: f32 = meridian_design::spacing::SPACE_9
    + meridian_design::spacing::SPACE_7
    + meridian_design::spacing::CONTROL_GAP;

/// The ribbon band's height in logical points: the selected tab's commands,
/// under the title band that draws the tabs.
///
/// The title band's rung, which is the design system's [`BAND_HEIGHT`](meridian_design::spacing::BAND_HEIGHT)
/// (`36 pt`): the command row draws its own 36-point band, with 28-point
/// (`CHROME_MD`) buttons in it.
pub const RIBBON_BAND_HEIGHT: f32 = TITLE_BAND_HEIGHT;

// ---------------------------------------------------------------------------
// The rail measures
// ---------------------------------------------------------------------------

/// The navigator rail's thin width, outer, in logical points: one step-mark
/// cell with [`SPACE_2`](meridian_design::spacing::SPACE_2) of breathing room
/// either side.
pub const NAVIGATOR_THIN_WIDTH: f32 =
    meridian_design::control::STEP_MARK_CELL + 2.0 * meridian_design::spacing::SPACE_2;
/// The navigator rail's default width (list width), outer, in logical points:
/// 248 for the sheet its rows are laid out on, and the gaps its frame leaves
/// round that sheet.
///
/// The gaps are added so the sheet keeps the width the rows were fitted to. A
/// step row gives up its trailing words when its name's floor no longer fits
/// beside them, and nine points under 248 a dirty measure step's row drops
/// the word that says it is unsaved.
pub const NAVIGATOR_RAIL_WIDTH: f32 = 248.0 + chrome::side_rail_gaps();
/// The navigator rail's graph width, outer, in logical points: ten rungs of
/// [`SPACE_9`](meridian_design::spacing::SPACE_9) (480 points) for the sheet,
/// so the asset DAG reads comfortably inside the rail, and the gaps round it.
pub const NAVIGATOR_GRAPH_WIDTH: f32 =
    10.0 * meridian_design::spacing::SPACE_9 + chrome::side_rail_gaps();
/// The navigator rail's floor: the width past which `Panel::resizable` refuses
/// to narrow it. 160 for the sheet, and the gaps round it.
///
/// The spine draws a two-line operator row (a kicker over a name) beside a
/// run-state dot and its word. Below this the name and the state word collide.
pub const NAVIGATOR_RAIL_MIN_WIDTH: f32 = 160.0 + chrome::side_rail_gaps();

/// The inspector rail's default width, outer, in logical points: 348 for its
/// sheet, and the gaps round it.
pub const INSPECTOR_RAIL_WIDTH: f32 = 348.0 + chrome::side_rail_gaps();
/// The inspector rail's floor, outer, in logical points: 220 for its sheet,
/// and the gaps round it.
pub const INSPECTOR_RAIL_MIN_WIDTH: f32 = 220.0 + chrome::side_rail_gaps();

/// The ledger rail's default height, outer, in logical points: what it opens
/// at over each of its panes (*Log*, *Quality*, the *Editor* and *Versions*)
/// and what the window's own size budgets for it. 180 for its sheet, and the
/// gap above and below it.
pub const LEDGER_RAIL_HEIGHT: f32 = 180.0 + chrome::bottom_rail_gaps();
/// The ledger rail's floor, outer, in logical points: 120 for its sheet, and
/// the gap above and below it.
pub const LEDGER_RAIL_MIN_HEIGHT: f32 = 120.0 + chrome::bottom_rail_gaps();
/// The control that brings the ledger rail back while it is away: the status
/// band's entry of this id, which says how the last run went and opens the
/// rail when it is clicked.
pub const LEDGER_REOPENER: &str = "run-status";

// ---------------------------------------------------------------------------
// The vocabulary
// ---------------------------------------------------------------------------

/// A region's name — the id the shell records its drawn rect under, and the id
/// a test asks for that rect by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegionId(&'static str);

impl RegionId {
    /// A region id.
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }

    /// The id's string form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Display for RegionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// The title band — app identity, the way home, and the subject.
pub const TITLE_BAND: RegionId = RegionId::new("title-band");
/// The ribbon band — the commands of the ribbon tab the title band selects.
pub const RIBBON_BAND: RegionId = RegionId::new("ribbon-band");
/// The status band — where the window is, what it can teach, and what it is doing.
pub const STATUS_BAND: RegionId = RegionId::new("status-band");
/// The navigator rail — the protocol spine.
pub const NAVIGATOR_RAIL: RegionId = RegionId::new("navigator-rail");
/// The inspector rail — what the selection is.
pub const INSPECTOR_RAIL: RegionId = RegionId::new("inspector-rail");
/// The ledger rail — the record under the work.
pub const LEDGER_RAIL: RegionId = RegionId::new("ledger-rail");
/// The canvas — the remainder.
pub const CANVAS: RegionId = RegionId::new("canvas");

/// Which edge of the window a region takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Above everything below it.
    Top,
    /// Below everything above it.
    Bottom,
    /// The left-hand side.
    Left,
    /// The right-hand side.
    Right,
    /// No edge: the region is what is left.
    Centre,
}

/// How much of its own axis a region takes.
///
/// The axis is the one its [`Edge`] runs across: height for a top or bottom
/// region, width for a left or right one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    /// Exactly this many logical points, not resizable.
    Band(f32),
    /// This many by default, resizable, and refusing to go below `min`.
    Rail {
        /// What it opens at.
        default: f32,
        /// What it refuses to narrow past.
        min: f32,
    },
    /// Whatever the bands and rails leave.
    Remainder,
    /// A floating layer over the window's edge: this tall when it has
    /// something to say, and absent — taking no space from any sibling —
    /// when it does not.
    ///
    /// Declared rather than omitted because a region that sometimes draws is
    /// still a region of the arrangement, and a reader asking "what is at the
    /// bottom edge" should find the answer here rather than in the one file
    /// that happens to paint it.
    Overlay(f32),
}

impl Extent {
    /// What this region opens at, in logical points, or `None` for
    /// [`Extent::Remainder`], which has no extent of its own.
    #[must_use]
    pub const fn default_extent(self) -> Option<f32> {
        match self {
            Extent::Band(size) | Extent::Overlay(size) | Extent::Rail { default: size, .. } => {
                Some(size)
            }
            Extent::Remainder => None,
        }
    }

    /// The extent this region refuses to go below, or `None` where the
    /// question does not arise.
    #[must_use]
    pub const fn min_extent(self) -> Option<f32> {
        match self {
            Extent::Band(size) | Extent::Overlay(size) => Some(size),
            Extent::Rail { min, .. } => Some(min),
            Extent::Remainder => None,
        }
    }

    /// Whether the user may drag this region's edge.
    #[must_use]
    pub const fn is_resizable(self) -> bool {
        matches!(self, Extent::Rail { .. })
    }

    /// Whether this region takes space from its siblings.
    ///
    /// `false` for [`Extent::Overlay`], which floats.
    #[must_use]
    pub const fn takes_space(self) -> bool {
        !matches!(self, Extent::Overlay(_))
    }
}

/// Whether the user may take a region's axis back, and what stays on screen
/// when they do.
///
/// A different question from [`Extent`], which is why it is a different field
/// on [`Region`] — the module docs argue that at length, and
/// `the_side_rails_collapse_to_a_strip_the_ledger_and_ribbon_go_away_and_other_bands_stay` is
/// where the shipped answer is pinned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Collapse {
    /// The region stays at its [`Extent`], and the draw path puts no control
    /// on it that would take its axis away.
    Fixed,
    /// The user may collapse the region to this many logical points of its own
    /// axis: what the window goes on drawing there, and what the arithmetic
    /// that sizes the window subtracts while it is collapsed.
    To(f32),
    /// The user may put the region away entirely, leaving nothing of it on
    /// screen. A band's only: the control that brings it back is drawn
    /// elsewhere, as the ribbon's is by its tabs in the title band, whereas a
    /// rail is reopened from its own strip and so keeps one, unless it says
    /// what else reopens it ([`Self::AwayReopenedBy`]).
    Away,
    /// The user may put the rail away entirely, and it names the control,
    /// drawn in another region, that brings it back. The name is the id that
    /// control is drawn under, so a test can ask the frame for it while the
    /// rail is away.
    AwayReopenedBy(&'static str),
}

impl Collapse {
    /// Whether the user may collapse this region.
    #[must_use]
    pub const fn is_collapsible(self) -> bool {
        matches!(self, Self::To(_) | Self::Away | Self::AwayReopenedBy(_))
    }

    /// The extent the region takes while it is collapsed, or `None` for a
    /// region that does not collapse.
    #[must_use]
    pub const fn extent(self) -> Option<f32> {
        match self {
            Self::To(size) => Some(size),
            Self::Away | Self::AwayReopenedBy(_) => Some(0.0),
            Self::Fixed => None,
        }
    }
}

/// Which named function draws a region's box: its fill, its inner margin and
/// its border.
///
/// Declared here as a *name* rather than as an `egui::Frame`, for the reason
/// the other fields on [`Region`] are plain data: an arrangement is a
/// `static`, and a frame's fill has to be resolved against the window's mode.
/// [`crate::chrome::region_frame`] resolves one, and it matches on this enum
/// exhaustively — so a variant added here without a function beside it is a
/// compile error rather than a region that quietly draws in whatever egui
/// defaults a panel to.
///
/// One function per kind, rather than a palette each call site reaches into.
/// That is the shape `re_ui`'s token set uses — `top_panel_frame`,
/// `bottom_panel_frame`, `popup_frame`, `panel_margin` — and the reason to
/// prefer it is that a palette answers *what colour is this* while a function
/// answers *what does a band look like*, which is the question a region
/// actually has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionFrame {
    /// [`crate::chrome::band_frame`]: a row of chrome on the frame tone,
    /// inset by the band margin.
    Band,
    /// [`crate::chrome::rail_frame`]: the frame tone, with the margin a
    /// region leaves round the sheet its content stands on.
    Rail,
    /// [`crate::chrome::canvas_frame`] — as a rail's today, and named apart
    /// from it because the canvas is the one region whose extent is
    /// subtraction: a change to how a rail is boxed should have to be made
    /// again here rather than following silently.
    Canvas,
    /// [`crate::chrome::overlay_frame`] — the floating layer's own fill,
    /// which is deliberately not the frame tone: an overlay has to read as
    /// sitting *over* the window rather than as part of it.
    Overlay,
    /// **No frame declared yet.** The honesty device, and the same one the
    /// shell's gallery uses for a primitive it cannot yet gate: a region
    /// whose style is unfinished is drawn plain and *listed*, rather than
    /// being silently absent from the one surface meant to show every region.
    ///
    /// [`audit_arrangement`] refuses it, so it cannot reach a shipped
    /// arrangement. The two mechanisms answer different questions and both
    /// are wanted: the gallery's is *what is unfinished*, the audit's is
    /// *may this ship*.
    Unstyled,
}

impl RegionFrame {
    /// Whether a frame function has been named for this region.
    #[must_use]
    pub const fn is_declared(self) -> bool {
        !matches!(self, Self::Unstyled)
    }

    /// The name of the function that resolves this frame — for a reader, for
    /// the gallery's region row, and for a failure message.
    #[must_use]
    pub const fn function(self) -> &'static str {
        match self {
            Self::Band => "chrome::band_frame",
            Self::Rail => "chrome::rail_frame",
            Self::Canvas => "chrome::canvas_frame",
            Self::Overlay => "chrome::overlay_frame",
            Self::Unstyled => "none declared",
        }
    }
}

/// What fills a region.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Occupant {
    /// The window's own chrome, said in words rather than named by an item:
    /// the bands carry no pane, and inventing an [`ItemId`] for a row of text
    /// would make the item vocabulary claim something it does not hold.
    Chrome(&'static str),
    /// Panes, in the order the region's own selector strip offers them.
    Panes(&'static [ItemId]),
    /// The canvas, whose occupancy is two questions rather than one: which
    /// projection of a step is showing, and what stands there when the subject
    /// is the protocol rather than one of its steps.
    Canvas {
        /// The step's projections. One entry today, and the shell draws no
        /// toggle for a canvas that has one reading — a second projection
        /// declared here is a control the shell would have to put back
        /// somewhere, which is what
        /// `the_canvas_declares_one_projection_and_draws_no_head_band` counts.
        projections: &'static [Projection],
        /// The asset graph, which stands at canvas size while there is no
        /// chart for the canvas to hold — the canvas's empty state rather
        /// than a second thing it can be showing. A window holding both
        /// documents draws the projection: the protocol is readable, without
        /// a click, in two of its three regions — the inspector rail opens on
        /// the chart's own controls there — and the chart has only this one.
        graph: ItemId,
    },
}

/// One reading of a step's output, and the word a toggle would offer it under.
///
/// The word is declared here rather than taken from the pane's own
/// [`Subject`](crate::Subject) title, and that is a departure from the rule
/// the rest of the chrome follows. The reason is that the two are different
/// claims: a pane's title names the document it is showing — the chart pane's
/// is the dashboard's own name, which changes with the file — while this word
/// names the *reading*, and stays put while the subject under it changes.
///
/// The canvas declares one of these today, so the word is unread and no toggle
/// is drawn —
/// `the_canvas_declares_one_projection_and_draws_no_head_band`. It stays
/// declared because the label belongs beside the item whether or not a second
/// reading is on offer, and a projection added back is a projection with a word
/// already chosen for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Projection {
    /// The pane that draws this reading.
    pub item: ItemId,
    /// The word the toggle offers it under.
    pub label: &'static str,
}

/// One region of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    /// Its name.
    pub id: RegionId,
    /// Which edge it takes.
    pub edge: Edge,
    /// How much of its axis it takes.
    pub extent: Extent,
    /// What fills it.
    pub occupant: Occupant,
    /// Whether the user may take its axis back, and what stays when they do.
    pub collapse: Collapse,
    /// Which named function draws its box.
    pub frame: RegionFrame,
}

impl Region {
    /// What this region opens at — [`Extent::default_extent`].
    #[must_use]
    pub const fn default_extent(&self) -> Option<f32> {
        self.extent.default_extent()
    }

    /// What this region refuses to go below — [`Extent::min_extent`].
    #[must_use]
    pub const fn min_extent(&self) -> Option<f32> {
        self.extent.min_extent()
    }

    /// What this region takes while collapsed — [`Collapse::extent`].
    #[must_use]
    pub const fn collapsed_extent(&self) -> Option<f32> {
        self.collapse.extent()
    }
}

/// One window's arrangement: its regions, in the order they are added.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrangement {
    /// What this arrangement is called, for a reader and for a report.
    pub name: &'static str,
    /// Its regions, in the order the shell adds the panels.
    ///
    /// Order is content, not presentation: a bottom band added before a left
    /// rail spans the full width and the rail stops above it, and the two
    /// added the other way round give the opposite window.
    pub regions: &'static [Region],
}

impl Arrangement {
    /// One region, by name.
    #[must_use]
    pub fn region(&self, id: RegionId) -> Option<&'static Region> {
        self.regions.iter().find(|r| r.id == id)
    }

    /// One region, by name, or a panic naming the arrangement that lacks it.
    ///
    /// The shell's draw path calls this: a region the arrangement does not
    /// declare is a structural mistake, and a `None` swallowed there would
    /// surface as a band that silently stopped being drawn.
    ///
    /// # Panics
    ///
    /// If this arrangement declares no region called `id`.
    #[must_use]
    pub fn expect_region(&self, id: RegionId) -> &'static Region {
        self.region(id)
            .unwrap_or_else(|| panic!("{}: no region called {id}", self.name))
    }
}

// ---------------------------------------------------------------------------
// The arrangements
// ---------------------------------------------------------------------------

/// The navigator rail's panes.
static NAVIGATOR_PANES: &[ItemId] = &[ItemId::new("protocol-outline")];

/// The one inspector: the right rail's only pane.
///
/// It is no document's item. The window draws it as sections, each holding
/// the body of a pane of one of the two documents: the operator's facts, the
/// chart's inspector and the operation panel, whose ids stay in their
/// registries so a layout that names them still loads.
pub const INSPECTOR: ItemId = ItemId::new("inspector");

/// The inspector rail's panes: the one inspector.
static INSPECTOR_PANES: &[ItemId] = &[INSPECTOR];

/// The console's panes: the bottom rail, which this arrangement calls the
/// ledger rail. The run record, the versions kept of the chart, and the
/// document that declares it.
///
/// *Run log*, *Problems*, *Versions*, *Editor*, *Tests*, in that order, so the
/// console opens on the run log: the selector's live index starts at zero and
/// the strip's names are these panes' own `Subject` titles in declaration order.
/// The ids are the ones the panes had before they were the console's, so a
/// layout saved then still names them. The step list is deliberately not here
/// — the navigator spine lists the steps, and a rail repeating that list put
/// the same one step on the screen twice. Nor is the grid: it lives on the
/// canvas, beside the chart, as the split's second pane.
static LEDGER_PANES: &[ItemId] = &[
    ItemId::new("protocol-log"),
    ItemId::new("protocol-quality"),
    ItemId::new("chart-versions"),
    ItemId::new("spec-editor"),
    ItemId::new("protocol-tests"),
];

/// The canvas's projections: the drawn reading of a step's output, one entry,
/// so no toggle is drawn —
/// `the_canvas_declares_one_projection_and_draws_no_head_band`.
///
/// The tabular reading is not a projection of the canvas: a dashboard's rows
/// are a pane of the canvas's own group, drawn through [`crate::chrome::pane_frame`]
/// beside the map, so the numbers and the picture are on screen at once
/// rather than one behind the other.
static PROJECTIONS: &[Projection] = &[Projection {
    item: ItemId::new("chart-canvas"),
    label: "Chart",
}];

/// Arrangement A — spine left.
///
/// The protocol is the navigator rail, as an ordered spine of operators with
/// their run state; the canvas belongs to the step's projection at full size;
/// the inspector is the right rail; the ledger is the bottom rail.
///
/// All three rails open, and each declares a [`Collapse`] the user can take
/// them down to: the navigator onto its thin column of step marks, the
/// inspector onto a stub. The ledger goes away whole and is brought back from
/// the status band's run status ([`LEDGER_REOPENER`]). The ribbon band can be
/// put away whole, and the other bands and the canvas do not collapse:
/// `the_side_rails_collapse_to_a_strip_the_ledger_and_ribbon_go_away_and_other_bands_stay`
/// counts which is which off this list.
static SPINE_LEFT: Arrangement = Arrangement {
    name: "spine left",
    regions: &[
        Region {
            id: TITLE_BAND,
            edge: Edge::Top,
            extent: Extent::Band(TITLE_BAND_HEIGHT),
            occupant: Occupant::Chrome("app identity, the way home, and the subject"),
            collapse: Collapse::Fixed,
            frame: RegionFrame::Band,
        },
        Region {
            id: RIBBON_BAND,
            edge: Edge::Top,
            extent: Extent::Band(RIBBON_BAND_HEIGHT),
            occupant: Occupant::Chrome("the selected tab's commands"),
            collapse: Collapse::Away,
            // The command row draws its own band, rule and insets over the
            // whole of the height declared here. A rail's frame carries the
            // margin a rail leaves round its sheet, so the shell takes that
            // margin off where it draws this band: with it the row would be
            // pushed past the band's foot.
            frame: RegionFrame::Rail,
        },
        Region {
            id: STATUS_BAND,
            edge: Edge::Bottom,
            extent: Extent::Band(chrome::status_rail_height()),
            occupant: Occupant::Chrome("where the window is, what it holds, and engine state"),
            collapse: Collapse::Fixed,
            frame: RegionFrame::Band,
        },
        Region {
            id: LEDGER_RAIL,
            edge: Edge::Bottom,
            extent: Extent::Rail {
                default: LEDGER_RAIL_HEIGHT,
                min: LEDGER_RAIL_MIN_HEIGHT,
            },
            occupant: Occupant::Panes(LEDGER_PANES),
            collapse: Collapse::AwayReopenedBy(LEDGER_REOPENER),
            frame: RegionFrame::Rail,
        },
        Region {
            id: NAVIGATOR_RAIL,
            edge: Edge::Left,
            extent: Extent::Rail {
                default: NAVIGATOR_RAIL_WIDTH,
                min: NAVIGATOR_RAIL_MIN_WIDTH,
            },
            occupant: Occupant::Panes(NAVIGATOR_PANES),
            collapse: Collapse::To(NAVIGATOR_THIN_WIDTH),
            frame: RegionFrame::Rail,
        },
        Region {
            id: INSPECTOR_RAIL,
            edge: Edge::Right,
            extent: Extent::Rail {
                default: INSPECTOR_RAIL_WIDTH,
                min: INSPECTOR_RAIL_MIN_WIDTH,
            },
            occupant: Occupant::Panes(INSPECTOR_PANES),
            collapse: Collapse::To(chrome::rail_selector_height()),
            frame: RegionFrame::Rail,
        },
        Region {
            id: CANVAS,
            edge: Edge::Centre,
            extent: Extent::Remainder,
            occupant: Occupant::Canvas {
                projections: PROJECTIONS,
                graph: ItemId::new("protocol-canvas"),
            },
            collapse: Collapse::Fixed,
            frame: RegionFrame::Canvas,
        },
    ],
};

/// Arrangement A — spine left.
#[must_use]
pub const fn spine_left() -> &'static Arrangement {
    &SPINE_LEFT
}

/// The arrangement the window opens in.
#[must_use]
pub const fn default_arrangement() -> &'static Arrangement {
    spine_left()
}

// ---------------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------------

/// Check an arrangement against the contract, and against the item vocabulary
/// the process has published.
///
/// Called from a contract test after the shell's registries have published
/// their ids, for the reason [`crate::audit`] is: the answers this checks are
/// answers no type can hold. Each finding is one line.
///
/// What it refuses:
///
/// - a region id declared twice, which would make [`Arrangement::region`]
///   answer with whichever came first;
/// - an occupant naming an [`ItemId`] the process does not know, which is how
///   a renamed pane would leave a region with an empty body;
/// - a rail whose floor is above what it opens at, which `Panel::min_size`
///   would silently resolve by ignoring the default;
/// - a non-positive band or rail extent;
/// - a collapsed extent that is not below what its region opens at, which
///   would leave the collapse gesture drawn and giving no room back;
/// - a collapsed extent on a region that is not a rail, since the control that
///   collapses one is drawn in a rail's own strip and nothing would read the
///   declaration;
/// - [`Collapse::Away`] on a region that is not a band
///   (`the_audit_refuses_away_on_anything_but_a_band`), since a rail put away
///   whole would take with it the strip it is reopened from;
/// - [`Collapse::AwayReopenedBy`] on a region that is not a rail, or naming no
///   control (`the_audit_refuses_a_rail_that_goes_away_and_names_no_control`):
///   a rail may go away whole only when it says what brings it back
///   (`the_audit_takes_a_rail_that_goes_away_and_names_its_control`);
/// - a region declaring [`RegionFrame::Unstyled`], which is a region with no
///   style: it draws, and it draws in nothing anybody chose —
///   `an_undeclared_frame_paints_nothing` is what that comes to on screen.
///   The gallery lists such a region under a draft pill so the gap is
///   *visible* while it is being closed; this is what stops it shipping;
/// - a count of [`Extent::Remainder`] regions other than one.
///
/// # Errors
///
/// The findings, one per line, or `Ok(())` when there are none.
pub fn audit_arrangement(arrangement: &Arrangement) -> Result<(), String> {
    let mut findings: Vec<String> = Vec::new();
    let known = ItemId::known();
    let mut seen: Vec<RegionId> = Vec::new();
    let mut remainders = 0_usize;

    for region in arrangement.regions {
        let id = region.id;
        if seen.contains(&id) {
            findings.push(format!("{id}: declared twice"));
        }
        seen.push(id);

        match region.extent {
            Extent::Band(size) | Extent::Overlay(size) => {
                if !size.is_finite() || size <= 0.0 {
                    findings.push(format!("{id}: band extent {size} is not positive"));
                }
            }
            Extent::Rail { default, min } => {
                if !min.is_finite() || min <= 0.0 {
                    findings.push(format!("{id}: rail floor {min} is not positive"));
                }
                if min > default {
                    findings.push(format!(
                        "{id}: rail floor {min} is above its default {default}"
                    ));
                }
            }
            Extent::Remainder => remainders += 1,
        }

        if region.collapse == Collapse::Away && !matches!(region.extent, Extent::Band(_)) {
            findings.push(format!(
                "{id}: goes away whole and is not a band; only a band is brought back from \
                 somewhere else"
            ));
        }
        if let Collapse::AwayReopenedBy(control) = region.collapse {
            if !matches!(region.extent, Extent::Rail { .. }) {
                findings.push(format!(
                    "{id}: names the control that reopens it and is not a rail; a band that \
                     goes away declares `Away`"
                ));
            }
            if control.trim().is_empty() {
                findings.push(format!(
                    "{id}: goes away whole and names no control that brings it back"
                ));
            }
        }
        if let Collapse::To(collapsed) = region.collapse {
            if !collapsed.is_finite() || collapsed <= 0.0 {
                findings.push(format!(
                    "{id}: collapsed extent {collapsed} is not positive"
                ));
            }
            if let Extent::Rail { default, .. } = region.extent {
                if collapsed >= default {
                    findings.push(format!(
                        "{id}: collapsed extent {collapsed} is not below the {default} it opens \
                         at, so collapsing it gives no room back"
                    ));
                }
            } else {
                findings.push(format!(
                    "{id}: declares a collapsed extent and is not a rail; the control that \
                     collapses a region is drawn in a rail's own strip"
                ));
            }
        }

        if !region.frame.is_declared() {
            findings.push(format!(
                "{id}: declares no frame, so it would draw in whatever egui \
                 defaults a panel to; name one in `chrome`"
            ));
        }

        let occupants: Vec<ItemId> = match region.occupant {
            Occupant::Chrome(_) => Vec::new(),
            Occupant::Panes(panes) => panes.to_vec(),
            Occupant::Canvas { projections, graph } => {
                let mut ids: Vec<ItemId> = projections.iter().map(|p| p.item).collect();
                ids.push(graph);
                ids
            }
        };
        for item in occupants {
            if !known.contains(&item) {
                findings.push(format!(
                    "{id}: occupant `{item}` is not in this process's item vocabulary"
                ));
            }
        }
    }

    if remainders != 1 {
        findings.push(format!(
            "{}: {remainders} regions take the remainder; a window has one canvas",
            arrangement.name
        ));
    }

    if findings.is_empty() {
        Ok(())
    } else {
        Err(findings.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_arrangement_declares_one_canvas_and_no_duplicate_region() {
        // The half of `audit_arrangement` that needs no published vocabulary.
        // The occupant half is checked in the shell, where the ids exist —
        // `the_shipped_arrangement_names_only_panes_this_build_has`.
        let arrangement = default_arrangement();
        let mut ids: Vec<RegionId> = arrangement.regions.iter().map(|r| r.id).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "a region id is declared twice");
        let remainders = arrangement
            .regions
            .iter()
            .filter(|r| r.extent == Extent::Remainder)
            .count();
        assert_eq!(remainders, 1, "a window has one canvas");
    }

    #[test]
    fn each_rail_opens_above_its_own_floor() {
        for region in default_arrangement().regions {
            if let Extent::Rail { default, min } = region.extent {
                assert!(
                    min <= default,
                    "{}: floor {min} is above its default {default}",
                    region.id
                );
                assert!(min > 0.0, "{}: floor {min} is not positive", region.id);
            }
        }
    }

    #[test]
    fn the_canvas_declares_one_projection() {
        // The declaration half. One entry means no toggle is drawn, so a
        // second entry here is a control the shell would have to put back
        // somewhere; the shell's own
        // `the_canvas_declares_one_projection_and_draws_no_head_band` is the
        // half that reads a drawn frame.
        let canvas = default_arrangement().expect_region(CANVAS);
        let Occupant::Canvas { projections, .. } = canvas.occupant else {
            panic!("the canvas region is occupied by the canvas");
        };
        assert_eq!(
            projections.len(),
            1,
            "the canvas declares the drawn reading and no second one: \
             {projections:?}"
        );
    }

    /// One region, spelled out, for the audit's own negative cases below.
    ///
    /// The frame is a parameter rather than a fixed value because one case
    /// below is *about* the frame, and a helper that supplied a declared one
    /// unconditionally would make that case unwritable.
    const fn region(
        id: RegionId,
        edge: Edge,
        extent: Extent,
        collapse: Collapse,
        frame: RegionFrame,
    ) -> Region {
        Region {
            id,
            edge,
            extent,
            // An empty pane list rather than `Occupant::Chrome`: the audit
            // checks occupants against the item vocabulary, which a workbench
            // unit test has no registry to publish into, and `Chrome` would
            // itself trip the not-a-rail finding one of these tests is asking
            // about.
            occupant: Occupant::Panes(&[]),
            collapse,
            frame,
        }
    }

    /// The canvas a case below needs, so `audit_arrangement` is answering the
    /// question that case asks rather than the missing-remainder one.
    static ONE_CANVAS: Region = region(
        CANVAS,
        Edge::Centre,
        Extent::Remainder,
        Collapse::Fixed,
        RegionFrame::Canvas,
    );

    #[test]
    fn the_side_rails_collapse_to_a_strip_the_ledger_and_ribbon_go_away_and_other_bands_stay() {
        // A side rail the user can drag is a rail the user can collapse onto
        // its strip. The ledger goes away whole and names the status band's
        // run status as what brings it back. The ribbon band is put away
        // whole, and brought back by its tabs in the title band. Every other
        // band carries one row of chrome with nothing to give back.
        for region in default_arrangement().regions {
            let want = match region.extent {
                Extent::Rail { .. } if region.id == LEDGER_RAIL => {
                    region.collapse == Collapse::AwayReopenedBy(LEDGER_REOPENER)
                }
                Extent::Rail { .. } => matches!(region.collapse, Collapse::To(_)),
                Extent::Band(_) if region.id == RIBBON_BAND => region.collapse == Collapse::Away,
                _ => region.collapse == Collapse::Fixed,
            };
            assert!(
                want,
                "{}: declared {:?} against extent {:?}",
                region.id, region.collapse, region.extent
            );
        }
    }

    #[test]
    fn the_audit_refuses_away_on_anything_but_a_band() {
        static REGIONS: &[Region] = &[
            region(
                NAVIGATOR_RAIL,
                Edge::Left,
                Extent::Rail {
                    default: NAVIGATOR_RAIL_WIDTH,
                    min: NAVIGATOR_RAIL_MIN_WIDTH,
                },
                Collapse::Away,
                RegionFrame::Rail,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a rail that goes away whole",
            regions: REGIONS,
        };
        let findings = audit_arrangement(&ARRANGEMENT)
            .expect_err("a rail put away whole takes its own way back with it");
        assert!(
            findings.contains("is not a band"),
            "the audit said: {findings}"
        );
    }

    /// A rail may go away whole once it names the control that brings it back.
    #[test]
    fn the_audit_takes_a_rail_that_goes_away_and_names_its_control() {
        static REGIONS: &[Region] = &[
            region(
                LEDGER_RAIL,
                Edge::Bottom,
                Extent::Rail {
                    default: LEDGER_RAIL_HEIGHT,
                    min: LEDGER_RAIL_MIN_HEIGHT,
                },
                Collapse::AwayReopenedBy(LEDGER_REOPENER),
                RegionFrame::Rail,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a rail that goes away and says what reopens it",
            regions: REGIONS,
        };
        assert_eq!(audit_arrangement(&ARRANGEMENT), Ok(()));
        assert_eq!(
            Collapse::AwayReopenedBy(LEDGER_REOPENER).extent(),
            Some(0.0)
        );
        assert!(Collapse::AwayReopenedBy(LEDGER_REOPENER).is_collapsible());
    }

    /// The name is the whole of the allowance: with none, the rail is one that
    /// takes its own way back with it.
    #[test]
    fn the_audit_refuses_a_rail_that_goes_away_and_names_no_control() {
        static REGIONS: &[Region] = &[
            region(
                LEDGER_RAIL,
                Edge::Bottom,
                Extent::Rail {
                    default: LEDGER_RAIL_HEIGHT,
                    min: LEDGER_RAIL_MIN_HEIGHT,
                },
                Collapse::AwayReopenedBy(" "),
                RegionFrame::Rail,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a rail that goes away and names nothing",
            regions: REGIONS,
        };
        let findings = audit_arrangement(&ARRANGEMENT)
            .expect_err("a rail that names no control has no way back");
        assert!(
            findings.contains("names no control"),
            "the audit said: {findings}"
        );
    }

    /// A band is brought back from elsewhere already, and says so with `Away`.
    #[test]
    fn the_audit_refuses_a_named_reopener_on_a_band() {
        static REGIONS: &[Region] = &[
            region(
                RIBBON_BAND,
                Edge::Top,
                Extent::Band(RIBBON_BAND_HEIGHT),
                Collapse::AwayReopenedBy(LEDGER_REOPENER),
                RegionFrame::Rail,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a band that names a reopener",
            regions: REGIONS,
        };
        let findings =
            audit_arrangement(&ARRANGEMENT).expect_err("a named reopener is a rail's declaration");
        assert!(
            findings.contains("is not a rail"),
            "the audit said: {findings}"
        );
    }

    #[test]
    fn the_audit_takes_a_band_that_goes_away() {
        static REGIONS: &[Region] = &[
            region(
                RIBBON_BAND,
                Edge::Top,
                Extent::Band(RIBBON_BAND_HEIGHT),
                Collapse::Away,
                RegionFrame::Rail,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a band that goes away",
            regions: REGIONS,
        };
        assert_eq!(audit_arrangement(&ARRANGEMENT), Ok(()));
        assert_eq!(Collapse::Away.extent(), Some(0.0));
    }

    #[test]
    fn the_audit_refuses_a_collapsed_extent_that_gives_no_room_back() {
        static REGIONS: &[Region] = &[
            region(
                LEDGER_RAIL,
                Edge::Bottom,
                Extent::Rail {
                    default: LEDGER_RAIL_HEIGHT,
                    min: LEDGER_RAIL_MIN_HEIGHT,
                },
                Collapse::To(LEDGER_RAIL_HEIGHT),
                RegionFrame::Rail,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "collapses to what it already is",
            regions: REGIONS,
        };
        let findings = audit_arrangement(&ARRANGEMENT)
            .expect_err("a rail that collapses to its own default gives no room back");
        assert!(
            findings.contains("gives no room back"),
            "the audit said: {findings}"
        );
    }

    #[test]
    fn the_audit_refuses_a_collapsed_extent_on_something_that_is_not_a_rail() {
        static REGIONS: &[Region] = &[
            region(
                TITLE_BAND,
                Edge::Top,
                Extent::Band(TITLE_BAND_HEIGHT),
                Collapse::To(chrome::rail_selector_height()),
                RegionFrame::Band,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a band that thinks it collapses",
            regions: REGIONS,
        };
        let findings = audit_arrangement(&ARRANGEMENT)
            .expect_err("a band declaring a collapsed extent declares something nothing reads");
        assert!(
            findings.contains("is not a rail"),
            "the audit said: {findings}"
        );
    }

    #[test]
    fn every_region_of_the_shipped_arrangement_names_a_frame_function() {
        // The half of the frame contract that is about *this* arrangement
        // rather than about the type: `RegionFrame::Unstyled` compiles, and
        // is meant to — it is what lets a region under construction be listed
        // in the gallery instead of vanishing from it. This is the line that
        // says it may not ship.
        for region in default_arrangement().regions {
            assert!(
                region.frame.is_declared(),
                "{}: declares no frame, so it draws in whatever egui defaults \
                 a panel to",
                region.id
            );
            assert!(
                region.frame.function().starts_with("chrome::"),
                "{}: {:?} names {}, which is not a function on the chrome \
                 token set",
                region.id,
                region.frame,
                region.frame.function()
            );
        }
    }

    #[test]
    fn the_audit_refuses_a_region_with_no_frame() {
        static REGIONS: &[Region] = &[
            region(
                STATUS_BAND,
                Edge::Bottom,
                Extent::Band(chrome::status_rail_height()),
                Collapse::Fixed,
                RegionFrame::Unstyled,
            ),
            ONE_CANVAS,
        ];
        static ARRANGEMENT: Arrangement = Arrangement {
            name: "a band nobody styled",
            regions: REGIONS,
        };
        let findings = audit_arrangement(&ARRANGEMENT)
            .expect_err("a region with no frame draws in nothing anybody chose");
        assert!(
            findings.contains("declares no frame"),
            "the audit said: {findings}"
        );
    }

    #[test]
    fn no_shipped_region_floats() {
        for region in default_arrangement().regions {
            assert!(
                region.extent.takes_space(),
                "{} floats; every shipped region takes its own space",
                region.id
            );
        }
    }
}

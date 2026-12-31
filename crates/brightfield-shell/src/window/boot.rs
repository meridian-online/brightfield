//! What the window boots on: the [`Boot`] that says which documents a spec,
//! a data file or a Protocol opens as, what the canvas holds over them
//! ([`CanvasHolds`]), and the size the window asks for around its content
//! and is granted by its display.

use std::path::{Component, PathBuf};

use brightfield_protocol::graph::{AssetId, StepId};
use brightfield_protocol::layout::{Flow, Layout};
use brightfield_sql::ir::SampleRate;
use brightfield_workbench::{arrangement, chrome, WindowGeometry};
use meridian_design::spacing;

use crate::design::Mode;
use crate::pipeline::Composed;
use crate::protocol::{
    load_protocol_offline, NodeView, ProtocolInputs, ProtocolModel, SpineRole, SpineRow,
};
use crate::protocol_panels::{OpenProblem, ProtocolPanels};

use super::{
    agent_protocol_inputs, band_extent, panel_tiles_of, rail_collapsed, rail_default,
    remembered_id, MadeRead, MeridianApp, OneSourceRead, Overlay,
};

/// The natural window size in logical points for a composed dashboard: exactly
/// big enough that the chart pane's content box fits the dashboard's raster,
/// with every term of the chrome budget derived from the thing that consumes it.
///
/// Reading outwards from the raster, in each axis:
///
/// - the pane's content box is its tile inset by
///   [`chrome::pane_content_inset`] on all four sides, and, vertically, below a
///   [`chrome::header_band_height`] header band;
/// - the chart's tile is the whole of the dock — the inspector no longer
///   shares the dock's width with it, it is a [`Panel::right`](egui::containers::Panel::right)
///   beside the dock, at its own declared [`super::INSPECTOR_RAIL_WIDTH`];
/// - the dock is the window inset by [`super::DOCK_INSET`], below the top bar, less
///   the rail's width.
///
/// The charts view draws no hint bar, so the window gives up one
/// [`super::BAR_HEIGHT`] rather than two. That is held to rather than remembered:
/// `the_window_it_asks_for_fits_the_raster_it_presents` lays a real frame out at
/// this size and reads the box the dock gave the chart pane, so a hint bar
/// appearing on this view would take its height out of that box and redden.
///
/// Every one of those is read from the component that draws it. The pair of
/// hand-tuned spacing constants this replaces (`SPACE_8` across, `SPACE_9 +
/// SPACE_8` down) were 5.6pt short across and 17pt short down, which is why the
/// presented raster overflowed the pane's clip rect and the last seventeen rows
/// of the chart never reached the window.
///
/// Rounded **up** to whole logical points: the share is an `f32` division, and a
/// window a quarter of a point short would clip a row of the raster just as
/// surely as one seventeen points short.
///
/// # Who still reads this, now that a saved layout outranks it
///
/// Not a decoy, and worth naming the readers rather than leaving that to be
/// rediscovered. A boot whose dashboard the generator laid out as a hero and
/// a column is sized by [`generated_window_size`] instead, which is this
/// arithmetic with the grid pane beside the hero added across. What reaches
/// here is the rest: a live window booting some other document with no
/// restored layout to outrank it, `capture::capture_png` and the
/// `brightfield-shot` binary behind it, which need a deterministic
/// content-derived size for the PNG tier, and the tests that hold this
/// arithmetic to a real laid-out frame rather than to a second copy of itself.
/// Deleting it deletes those gates, and they exist because this window was
/// once caught clipping the bottom seventeen rows of its own chart.
#[must_use]
pub fn chart_window_size(composed: &Composed) -> (f32, f32) {
    window_around(composed, 0.0, composed.height as f32)
}

/// The natural window for a dashboard the generator laid out as **a hero and
/// a column**: the hero, with room across for the grid's pane that Split opens
/// beside it.
///
/// The page composes its hero alone, so the page is as wide as the hero. The
/// chart opens at the canvas's full width over a few of its rows, so until
/// Split is opened the hero has the grid pane's room too. That pane takes the
/// share the generator declares for the column it stood in for,
/// [`crate::dashboard::COLUMN_TILE_WIDTH`], and the
/// [`crate::dashboard::HERO_GUTTER`] between the two, so the window is
/// [`chart_window_size`]'s arithmetic with those two added across. Split
/// divides the canvas at that ratio, which is the room the hero was declared
/// at.
///
/// The height is the page's, capped at [`crate::dashboard::HERO_HEIGHT`], so a
/// table that earns more tiles does not open taller: the tiles are not drawn.
/// `the_window_a_data_file_opens_at_does_not_grow_with_the_tile_count` reads
/// one size back from two tables whose tile counts differ.
#[must_use]
pub fn generated_window_size(composed: &Composed) -> (f32, f32) {
    let beside = crate::dashboard::HERO_GUTTER + crate::dashboard::COLUMN_TILE_WIDTH;
    let hero = f32::from(u16::try_from(crate::dashboard::HERO_HEIGHT).unwrap_or(u16::MAX));
    // The gutter was derived with a hairline between the two panes. The
    // window stands them a whole gap apart, as two sheets, so what the gap
    // takes beyond that hairline is added here and the hero keeps its width.
    let split_gap = super::CANVAS_PANE_GAP - brightfield_workbench::behavior::TILE_GAP;
    window_around(
        composed,
        f32::from(u16::try_from(beside).unwrap_or(u16::MAX)) + split_gap,
        (composed.height as f32).min(hero),
    )
}

/// [`chart_window_size`]'s arithmetic over a page `beside` points wider and
/// `page_h` tall, so it and [`generated_window_size`] differ in those two
/// terms and no other.
fn window_around(composed: &Composed, beside: f32, page_h: f32) -> (f32, f32) {
    let inset = chrome::pane_content_inset();
    // Every band and rail the window lays out before the canvas gets what is
    // left, read out of the arrangement rather than restated here.
    let (across, down) = chrome_budget(Surface::Chart);

    // A legend is no term here: at a plot's right it stands in a band the
    // plot gave up out of its own box, and under a plot in one the layout
    // carved from its column, so the window a page asks for is the one it asks
    // for with no legend.
    let pane_w = composed.width as f32 + beside + 2.0 * inset;
    let w = (pane_w + across).ceil();

    let pane_h = page_h + chart_toolbar_band(composed) + 2.0 * inset;
    let h = (pane_h + down).ceil();

    (w, h)
}

/// What the window's own regions take out of each axis before the canvas gets
/// what is left, in logical points: `(across, down)`.
///
/// Read out of [`brightfield_workbench::arrangement`], which is what makes the
/// window the shell *asks* for follow the window it *draws*. Before the
/// arrangement existed these were literals here and literals again in the draw
/// path, and the pair that got out of step clipped the bottom seventeen rows
/// of the chart. `the_window_it_asks_for_fits_the_raster_it_presents` lays a
/// real frame out at this size and reads the box the canvas pane was handed.
///
/// The canvas's own term is [`chrome::region_gap`] on each axis: the canvas
/// insets its sheet by half the gap at each side inside its own rectangle, so
/// that much of what the bands and rails leave is ground and not pane. A
/// rail's gap is inside the extent it declares and adds nothing here.
///
/// `surface` is which occupant the window is being sized for, and it decides
/// the **canvas head band**, at [`chrome::rail_selector_height`], because that
/// is the split the graph canvas is drawn with — one measure, read from the
/// function that performs the split rather than restated as a second number.
/// The chart canvas is drawn with no split and carries no such term: each pane
/// of its group has its own header band, which names its node.
pub(super) fn chrome_budget(surface: Surface) -> (f32, f32) {
    let plan = arrangement::default_arrangement();
    let across = rail_default(plan.expect_region(arrangement::NAVIGATOR_RAIL))
        + rail_default(plan.expect_region(arrangement::INSPECTOR_RAIL))
        + chrome::region_gap();
    // The ribbon starts collapsed by default, so it consumes no height in the
    // boot window's budget.
    let mut down = band_extent(plan.expect_region(arrangement::TITLE_BAND))
        + band_extent(plan.expect_region(arrangement::STATUS_BAND))
        + rail_default(plan.expect_region(arrangement::LEDGER_RAIL))
        + chrome::region_gap();
    if surface == Surface::Graph {
        down += chrome::rail_selector_height();
    }
    (across, down)
}

/// The cell body each of `count` panel tiles is composed into before the
/// window has drawn a frame: their cells on the canvas a first launch's window
/// leaves once its bands and rails are laid out. The first frame composes
/// them again only if the canvas it draws differs.
pub(super) fn boot_tile_body(count: usize) -> egui::Vec2 {
    let [w, h] = WindowGeometry::default().size;
    // The rails are shut while the tiles hold the canvas
    // (`MeridianApp::apply_rail_defaults`), and the ribbon starts collapsed, so
    // each rail takes its collapsed extent and the collapsed ribbon is omitted
    // from the height budget. The canvas leaves half the gap round its tiles
    // at each side, which comes off both axes.
    let plan = arrangement::default_arrangement();
    let across = rail_collapsed(plan.expect_region(arrangement::NAVIGATOR_RAIL))
        + rail_collapsed(plan.expect_region(arrangement::INSPECTOR_RAIL))
        + chrome::region_gap();
    let down = band_extent(plan.expect_region(arrangement::TITLE_BAND))
        + band_extent(plan.expect_region(arrangement::STATUS_BAND))
        + rail_collapsed(plan.expect_region(arrangement::LEDGER_RAIL))
        + chrome::region_gap();
    crate::panel_tiles::body_for_canvas(egui::vec2(w - across, h - down), count)
}

/// Which occupant a window is being sized for. [`chrome_budget`] is its one
/// reader.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Surface {
    /// The canvas holds the chart: no head band of its own above the panes.
    Chart,
    /// The canvas holds the asset graph: a head band above the graph.
    Graph,
}

/// The height the chart pane's toolbar row consumes above the raster, in
/// logical points — `0.0` for a dashboard with no gesture-bindable plot,
/// where the collapsing `Toolbar` draws no row at all.
///
/// A term read from the components that produce it: the
/// row is the toolbar button's real height — the binding's control height,
/// floored by the meridian style's `interact_size.y` (`control::HEIGHT_MD`),
/// which egui applies to every button — and the style's vertical item spacing
/// separates it from the raster. Keyed on the composition (not on liveness)
/// for the reason the pane's own declaration is — the window is sized before
/// a session could exist.
#[must_use]
pub fn chart_toolbar_band(composed: &Composed) -> f32 {
    use meridian_design::control;
    if composed.plots.iter().any(|p| !p.gestures.is_empty()) {
        control::binding(spacing::ROW_GRID)
            .control
            .max(control::HEIGHT_MD)
            + spacing::SPACE_2
    } else {
        0.0
    }
}

/// The natural window size in logical points for a laid-out asset graph, read
/// outwards from the DAG exactly as [`chart_window_size`] is read outwards from
/// the dashboard.
///
/// One difference from the chart's, and it is a property of this surface
/// rather than an adjustment: the graph canvas draws a head band naming what is
/// on it, which the chart canvas does not. That is the `Surface` term
/// `chrome_budget` takes; the status band (which now carries the graph's key
/// line) is shared by both surfaces.
///
/// Every other term is shared, because both windows are laid out by the same
/// arrangement: the bands and rails come out of the axes first and the canvas
/// takes what is left.
///
/// What this replaces was a different kind of number altogether: `l.height +
/// 130.0`, floored at `1100.0` across and clamped to `680.0..=1600.0` down.
/// Nothing derived the 130, no test could see it, and the canvas pane scrolls
/// rather than clips, so a budget several points short opened the graph
/// part-scrolled in silence. The clamps are gone with it: a window that lies
/// about fitting is this crate's defect.
///
/// This still answers only what the *content* wants. A display too small to
/// show it is a separate question with a separate answer —
/// [`window_size_on_display`] — because leaving it to the compositor was itself
/// the defect: what the compositor grants is silent, and a canvas pane that
/// scrolls looks exactly the same whether it was sized or clamped.
///
/// **No caller today**, and the note that used to sit here claimed otherwise —
/// that this was read by the same tiers as [`chart_window_size`]. That stopped
/// being true when the boot moved to [`protocol_window_size_for`] over an
/// envelope, because a single [`Layout`] is no longer what the window is sized
/// against. Kept because it is the one-graph spelling of the same arithmetic
/// and the capture tiers are its obvious next caller — but kept honestly, as a
/// convenience with no consumer rather than as load-bearing API.
#[must_use]
pub fn protocol_window_size(layout: &Layout) -> (f32, f32) {
    protocol_window_size_for(layout.width as f32, layout.height as f32)
}

/// [`protocol_window_size`] over a canvas extent that is not any one laid-out
/// graph's.
///
/// The arithmetic is identical and lives here once; the two entry points differ
/// only in what they are asked to fit. A single [`Layout`] is what the capture
/// tiers have — they photograph one picture, and it is the picture their script
/// produced. The live window has to fit something no `Layout` describes: the
/// componentwise envelope of the states it is sized for, because a window is
/// sized once at boot and the graph opens at full size. A state larger than
/// that scrolls until the reader fits it to the pane
/// ([`fit-graph`](crate::protocol::FIT_GRAPH)). See
/// [`ProtocolModel::boot_extent`](crate::protocol::ProtocolModel::boot_extent),
/// which defines that envelope over the resting folded graph and its
/// CTE-expanded twin while leaving an unfolded graph to scroll.
#[must_use]
pub fn protocol_window_size_for(dag_w: f32, dag_h: f32) -> (f32, f32) {
    let inset = chrome::pane_content_inset();
    let (across, down) = chrome_budget(Surface::Graph);

    let w = (dag_w + 2.0 * inset + across).ceil();
    let h = (dag_h + 2.0 * inset + down).ceil();

    (w, h)
}

// ---------------------------------------------------------------------------
// What the display will actually grant.
// ---------------------------------------------------------------------------

/// `natural` capped, in each axis independently, at what `display` can show.
///
/// [`chart_window_size`] and [`protocol_window_size`] answer what the *content*
/// wants, and until this existed nothing anywhere in the boot path had a term
/// for the screen — the window size bore no relationship to the display at all.
/// That was not theoretical. The protocol view's own envelope asks for 1948
/// points across on the shipped crosswalk, and 3972 in the horizontal flow,
/// against a laptop panel 1512 points wide: the request was routinely larger
/// than the monitor, and what arrived was whatever the compositor chose to
/// grant. A window larger than the monitor is not a bigger window. It is a
/// window with its right-hand edge off the screen.
///
/// Capping is the whole of it, and the direction is the point: a display
/// smaller than the content degrades to **scrolling** — `CanvasPane` wraps the
/// raster in a `ScrollArea`, so every node is still reachable — rather than to
/// a window that cannot be brought onto the screen. A display larger than the
/// content changes nothing; this never grows a window.
///
/// # `display` is the monitor, not its work area
///
/// Said rather than implied, because the two differ by the OS's own bands — a
/// menu bar, a dock, a taskbar — and nothing reachable from here can see that
/// difference. winit 0.30, which eframe 0.35 is built on, exposes a monitor's
/// resolution, position and scale factor and **no work area, on any platform**,
/// so a work-area figure could only be a constant invented here. A window
/// capped at the monitor may therefore still overlap those bands by however
/// tall they are, and the platform resolves that as it always has: macOS
/// constrains a window's height to the visible frame itself, which is the axis
/// the menu bar and the dock take from. The axis it does *not* constrain is the
/// width — and the width is what was off the screen.
///
/// A non-positive extent is "unknown" and leaves its axis alone: a headless
/// context reports no monitor at all, and a caller that answered `0.0` would
/// otherwise ask for a window with no width.
#[must_use]
pub fn window_size_on_display(natural: (f32, f32), display: (f32, f32)) -> (f32, f32) {
    let cap = |want: f32, have: f32| if have > 0.0 { want.min(have) } else { want };
    (cap(natural.0, display.0), cap(natural.1, display.1))
}

/// What one frame's attempt to fit the window to its display found.
///
/// Three outcomes rather than a `bool`, because the caller has to be able to
/// tell "this display is bigger than the window, we are done" from "no monitor
/// has been reported yet, ask again next frame". Collapsing those two retires
/// the check on the first frame of a window that has not yet been mapped —
/// which is the frame most likely to report nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DisplayFit {
    /// No monitor was reported this frame, so nothing was decided. Ask again.
    MonitorUnknown,
    /// The window already fits the monitor it opened on, in both axes.
    Fits,
    /// The window was larger than the monitor, and this smaller size was asked
    /// for instead.
    Shrunk(egui::Vec2),
}

/// Ask the OS to shrink this window to the monitor it opened on, when the size
/// it was created at does not fit.
///
/// **The live window's, and only the live window's.** Deliberately not part of
/// [`MeridianApp::draw`], which is the one frame source every tier shares: the
/// headless capture path and the pixel tier are sized from their content, or by
/// a size the caller names, on purpose — a baseline that changed with the reviewer's monitor would be no
/// baseline — and they have no viewport to command anyway.
///
/// # Why this is a frame and not a `ViewportBuilder`
///
/// Because the monitor cannot be reached before the window exists. eframe 0.35
/// offers two pre-creation hooks and neither carries one:
/// `NativeOptions::event_loop_builder` is handed a `winit::EventLoopBuilder`,
/// which has no monitor methods, and `NativeOptions::window_builder` is handed
/// an `egui::ViewportBuilder`, which has none either. winit's monitor list
/// hangs off a *built* `EventLoop`, and winit refuses to build a second one for
/// the life of the process (`EventLoopError::RecreationAttempt`), so a
/// throwaway query loop ahead of `run_native` would cost the real one. The
/// first frame is the earliest point a real monitor is readable, and a measured
/// cap one frame late is worth more than a constant that was never measured.
///
/// # eframe's own clamp is not this one
///
/// It applies `ViewportBuilder::clamp_size_to_monitor_size` at creation and
/// defaults it on, so a request is already capped — at the size of the
/// **largest monitor attached**. A laptop with an ultrawide plugged in
/// therefore has its request checked against the ultrawide, and opens on the
/// laptop panel a window the laptop panel cannot show. That case is the reason
/// this exists, and it is why the cap here is against
/// `ViewportInfo::monitor_size`, which is the monitor this window is actually
/// on.
pub fn fit_window_to_display(ctx: &egui::Context, natural: (f32, f32)) -> DisplayFit {
    let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) else {
        return DisplayFit::MonitorUnknown;
    };
    let fitted = window_size_on_display(natural, (monitor.x, monitor.y));
    if fitted == natural {
        return DisplayFit::Fits;
    }
    let size = egui::vec2(fitted.0, fitted.1);
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    DisplayFit::Shrunk(size)
}

// ---------------------------------------------------------------------------
// Boot — which document the spec describes, and which view opens on it.
// ---------------------------------------------------------------------------

/// Whether `chosen` names a file this build opens as **data** rather than
/// reads as a document: a folder, or a file by its extension.
///
/// By whether it is a folder and otherwise by extension alone, and
/// deliberately: this decides which loader gets the path, and it has to
/// decide before any has touched the file. [`Boot::open_sampled`] then sends
/// a single flat file to [`crate::data_file::open`] and a folder, workbook or
/// database file to the front door's own open on the window's first frame.
/// Everything that could make a plausible-looking path unopenable — a URL
/// scheme, glob syntax in the name, a control character, a file that is not
/// there — is [`crate::data_file::accept`]'s to refuse, with a sentence naming
/// what it refused. A classifier that pre-empted any of those would hand a
/// `.csv` to the spec parser and get *unknown spec format* back, which is the
/// answer this route exists to stop giving.
///
/// The set is [`crate::data_file::OPENABLE_EXTENSIONS`], lowercased the way
/// `accept` lowercases it, so the two cannot disagree about what is openable —
/// `the_classifier_and_the_opener_agree_on_what_is_data` in
/// `tests/scripted_open.rs` walks the list and holds them to it.
#[must_use]
pub fn names_a_data_file(chosen: &str) -> bool {
    std::path::Path::new(chosen).is_dir()
        || std::path::Path::new(chosen)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                crate::data_file::OPENABLE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
            })
}

/// Whether the canvas region holds the **asset graph** rather than a chart
/// projection, given what each document has in it.
///
/// The window's one derived answer to *which document the canvas belongs to*,
/// and the reason it is a free function taking two bools rather than a method:
/// two callers need it at different moments and must not be able to disagree.
/// [`MeridianApp::draw`] asks it once per frame from the live documents, and
/// [`Boot::window_size`] asks it before a window exists, from documents that
/// have been loaded and not yet handed over. When those two disagreed, the
/// window was sized for one surface and drew the other.
///
/// The asymmetry — chart wins a tie — is the arrangement's, not a preference.
/// The protocol has three regions of its own (the spine in the navigator rail,
/// the steps in the ledger rail, an operator in the inspector rail), so it is
/// readable without the canvas. The chart has the canvas and nothing else, so
/// a window that gives the canvas away has put the chart nowhere.
///
/// `(false, false)` — nothing loaded — answers `false`, which is the front
/// door's case and costs nothing either way: the door replaces the regions
/// entirely.
#[must_use]
pub const fn graph_takes_the_canvas(has_graph: bool, has_chart: bool) -> bool {
    has_graph && !has_chart
}

/// Whether `generated` carries any user-recorded step beyond the bundled
/// boundary backdrop steps (`countries`, `country_names`) added automatically
/// for a coordinate table.
pub(super) fn has_recorded_work(generated: &crate::generated::GeneratedProtocol) -> bool {
    generated.steps.iter().any(|step| {
        let is_bundled_backdrop = step.reads.is_empty()
            && (step.name.eq_ignore_ascii_case(crate::boundaries::COUNTRIES)
                || step
                    .name
                    .eq_ignore_ascii_case(crate::boundaries::COUNTRY_NAMES));
        !is_bundled_backdrop
    })
}

/// What the canvas opens on over a Protocol that holds `table`: the table's
/// dashboard, when the graph has one, else the table's grid.
///
/// The dashboard is the page a data file opens as, so it is the canvas's first
/// occupant and the one it falls back to. The grid is the fallback for a
/// document whose graph lost the dashboard — [`ProtocolInputs::hold_table`]
/// adds it, so that is a document built some other way — because the held
/// table is viewable and a latch naming a dashboard the graph lacks would name
/// a node that is not there.
pub(super) fn opening_canvas(dashboard: Option<AssetId>, table: AssetId) -> CanvasHolds {
    match dashboard {
        Some(node) => CanvasHolds::Dashboard { node, table },
        None => CanvasHolds::View {
            node: table,
            view: NodeView::Grid,
        },
    }
}

/// **What the canvas holds** — latched by the window, and the one answer the
/// navigator rail marks a row against.
///
/// [`graph_takes_the_canvas`] is derived and answers a coarser question: it
/// says *which document* the canvas belongs to, from what each document has in
/// it, and it has to stay derived because two callers ask it at two different
/// moments (see its own note). What it cannot say is which of a node's views is
/// on the canvas, because nothing in either document's contents decides that —
/// a reader does, by clicking a view row.
///
/// So this is latched: the window's private `reconcile_canvas_holds` initialises
/// it from `graph_takes_the_canvas` and reconciles it against the documents at
/// the head of each frame, and a click on a view row moves it between frames.
/// The latch and the derived answer agree about the graph —
/// `a_windows_latched_canvas_agrees_with_the_derived_answer` reads both off one
/// frame and holds them to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanvasHolds {
    /// The asset graph — a Protocol read from a manifest, with no chart to give
    /// the canvas away to.
    Graph,
    /// A dashboard node, drawn as the page it is: the dashboard's own dotted
    /// asset id, and the table it reads.
    ///
    /// **A variant of its own rather than a view**, because a dashboard is a
    /// node of the Protocol graph with a mosaic spec of its own, not a way of
    /// looking at the table. What the canvas draws for it is the pane group a
    /// generated dashboard composes to; the spine marks the dashboard's asset
    /// row for it, and the pane header names it as the node.
    ///
    /// The table is carried because the canvas draws that table's rows and the
    /// inspector and the `y` fallback describe it — see [`CanvasHolds::node`].
    Dashboard {
        /// The dashboard's own node.
        node: AssetId,
        /// The table it reads.
        table: AssetId,
    },
    /// **A draft chart over a table or view**: a chart no file holds yet,
    /// which the chart document draws, and the node whose table it reads.
    ///
    /// A variant of its own because a draft is no node of the graph a spine
    /// row could name: until it is saved it is the chart document's alone,
    /// held as [`crate::draft::ChartDraft`] beside it.
    Draft {
        /// The node whose table the draft reads.
        table: AssetId,
    },
    /// One view of one node: the node's dotted asset id and which view.
    View {
        /// The node the view belongs to.
        node: AssetId,
        /// Which of that node's views.
        view: NodeView,
    },
    /// A composed chart that is nobody's view — a spec opened on its own, with
    /// no Protocol behind it naming the table it draws.
    ///
    /// A third variant rather than a `View` over an empty id, because an empty
    /// asset id is a sentinel a reader of this enum has to know about and is
    /// not told about by the type.
    ///
    /// **Kept distinct from `Graph`, not collapsed, though no method on this
    /// type currently branches on the two separately** — `node`, `view` and
    /// `shows` each read the pair as one `Graph | Chart` arm. The variant
    /// still says something `Graph` cannot: this canvas holds no asset
    /// graph, as opposed to holding one and showing it. A caller asking "is
    /// this the DAG raster" would otherwise have to re-derive
    /// `graph_takes_the_canvas` itself rather than read the latch that
    /// already answered it — the same re-derivation this whole latch exists
    /// to avoid for `View`.
    Chart,
    /// A bound Markdown report preview rendered on a background worker.
    Report {
        /// The report node in the Protocol's graph.
        node: AssetId,
    },
    /// A single Protocol step picked from the spine for inspection and editing.
    Step {
        /// The manifest step name.
        step: StepId,
    },
}

impl CanvasHolds {
    /// Whether `row` is the row whose content the canvas holds — the one row of
    /// the **list** that draws the on-canvas bar.
    ///
    /// The node's own asset row for a view (its grid) or a dashboard or report,
    /// the step's own row for a step, and no other: the graph and a bare chart
    /// are not listed in the spine, so neither can be a row this answers `true`
    /// for. The graph is still marked, one row up: the spine's head row draws
    /// the bar while the canvas holds the graph, because the head names the
    /// whole Protocol and the graph is the whole Protocol. That decision is
    /// `crate::protocol`'s `spine_head_row`'s and is made from this enum's
    /// `Graph` arm directly, not through here: a head row is a caption and has
    /// no [`SpineRow`] to pass in.
    #[must_use]
    pub fn shows(&self, row: &SpineRow) -> bool {
        match self {
            Self::View { node, .. } | Self::Dashboard { node, .. } | Self::Report { node } => {
                row.role == SpineRole::Asset && row.id.as_ref() == Some(node)
            }
            Self::Step { step } => row.step_id() == Some(step.as_str()),
            // A draft is no node of the graph, so no row of the spine is its.
            Self::Draft { .. } | Self::Graph | Self::Chart => false,
        }
    }

    /// Which view is on the canvas, when one is.
    #[must_use]
    pub const fn view(&self) -> Option<NodeView> {
        match self {
            Self::View { view, .. } => Some(*view),
            Self::Dashboard { .. }
            | Self::Draft { .. }
            | Self::Graph
            | Self::Chart
            | Self::Report { .. }
            | Self::Step { .. } => None,
        }
    }

    /// The Protocol node the canvas holds, when one is active: the node a
    /// view is of, the table a dashboard or a draft reads, or the bound Report
    /// node in the Protocol's graph.
    ///
    /// The fallback subject for a verb that needs one and finds no explicit
    /// selection — `y` is the first: a fresh data-file open selects no asset
    /// (the boot cursor is deliberately unwashed, see `ProtocolModel::new`,
    /// held by
    /// `a_fresh_open_holds_the_dashboard_and_marks_the_row_that_says_so`),
    /// but the canvas already shows the table's dashboard, and yanking the
    /// address of what is on screen is the reading a reader gives that
    /// keystroke with no row highlighted. `None` on `Graph`, `Chart`, and
    /// `Step`: the graph names no one node, a bare chart has no Protocol asset
    /// behind it to name, and a step is not an asset address.
    ///
    /// **The table, on a dashboard, and not the dashboard's own id**: the
    /// dashboard is drawn from that table's rows, and its address is the one a
    /// reader has a use for — the dashboard's is an id nothing can query.
    #[must_use]
    pub const fn node(&self) -> Option<&AssetId> {
        match self {
            Self::View { node, .. }
            | Self::Dashboard { table: node, .. }
            | Self::Draft { table: node }
            | Self::Report { node } => Some(node),
            Self::Graph | Self::Chart | Self::Step { .. } => None,
        }
    }
}

/// Which opening surface and resting chrome defaults a [`Boot`] asks for.
///
/// Raw single-file drops open onto the compact Data Grid beside a thin
/// Protocol spine, collapsed console, and open right rail, while authored and
/// saved Protocols keep their dashboard with calm chrome and a list spine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpeningSurface {
    /// Standard Protocol, bare chart, or front-door open.
    #[default]
    Default,
    /// Raw single data file opened without an authored or saved chart.
    RawSingleFile,
    /// Authored or saved Protocol carrying a dashboard, chart, or panels.
    AuthoredDashboard,
}

/// What a window opens with: both documents' contents.
///
/// One value rather than two entry points, because the window holds both
/// documents whichever spec was named. The one the spec did not describe is
/// empty, and that is a state the product has to render correctly anyway — it
/// is what a first run over a spec that declares nothing looks like.
///
/// **It carries no opinion about what to look at.** There is one arrangement
/// and no switcher, and which document the canvas holds is derived from these
/// contents by [`graph_takes_the_canvas`] — so a boot that loaded a graph is
/// looking at a graph because that is what it loaded, not because it said so.
pub struct Boot {
    /// The chart document's dashboard.
    pub composed: Composed,
    /// The live, session-holding dashboard behind `composed`, when this boot
    /// loaded one — what arms brushes, clicks and param sliders to re-query.
    /// `None` on the capture tiers' one-shot boots, whose stillness is the
    /// point.
    pub live: Option<crate::pipeline::LiveDashboard>,
    /// The chart spec file `composed` was composed from, when a named file
    /// composed it — what the spec editor opens. `None` for the shipped
    /// starts (embedded fixtures, no file to edit) and for [`Boot::empty`].
    pub spec_path: Option<std::path::PathBuf>,
    /// Table-row bindings for a saved chart or dashboard read from `charts/`
    /// or `dashboards/`, when this boot auto-opened one on an agent-authored
    /// Protocol. Carried into `ChartDoc::drawn_over` so external edits re-read
    /// and Save writes back to the chart's own file.
    pub drawn_over: Option<crate::dashboard_file::DrawnOver>,
    /// Temporary folder holding Parquet copies of tables from a hand-written
    /// Protocol's last run, when this boot auto-opened a chart or dashboard
    /// over them. Carried into `MeridianApp::run_table_copy` so the copies
    /// live for as long as the document holds them.
    pub run_table_copy: Option<super::RunTableCopy>,
    /// How this document's picture was chosen, when one chart kind chose the
    /// whole of it — see [`crate::app::Authored`].
    ///
    /// Set by [`Boot::data_file`] and by nothing else: a chart kind chooses a
    /// picture only on the route that opens a table with no spec, and only
    /// where the walk produced a single tile. It rides on the boot rather than
    /// being re-derived by each constructor because the *other* route into an
    /// opened file — [`MeridianApp::open_data_file`], reached from the front
    /// door's picker — builds its document from a `Boot` too. One record, one
    /// place it is made, so the two entry points cannot hand the chart pane
    /// different documents for one file.
    pub authored: Option<crate::app::Authored>,
    /// How many tiles stand in the column beside the hero, when this boot's
    /// dashboard is one the generator laid out as a hero and a column.
    /// `None` for a document that is one picture — see
    /// [`crate::app::ChartDoc::set_stacked_tiles`].
    ///
    /// Set on the open-a-data-file route, for the reason [`Self::authored`]
    /// is: the layout is decided by the generator, and both
    /// routes into an opened file build their document from a `Boot`.
    pub stacked_tiles: Option<usize>,
    /// The protocol document's graph and steps.
    pub protocol: ProtocolInputs,
    /// The files a remote start's sources were fetched into — see
    /// [`crate::starts::OpenedChart::fetched`], whose lifetime this carries
    /// through the boot into [`MeridianApp`]'s own `remote_files`.
    ///
    /// `None` on a boot with no fetch behind it. It rides here rather than
    /// being dropped at the end of the load because the engine binds a view
    /// over the fetched path: a boot that let it fall would delete the Parquet
    /// before the first frame queried it.
    pub fetched: Option<crate::remote::Fetched>,
    /// The protocol document's reading axis.
    pub flow: Flow,
    /// A dotted asset id to select before the first frame, for a scripted
    /// capture that needs a cursor to act on. The graph's, and nothing else's.
    pub focus: Option<String>,
    /// **The id this document's grid view is recorded under**, when the
    /// route that built this boot knows one — the same string
    /// [`SavedLayout::grid_sort_of`](brightfield_workbench::persist::SavedLayout::grid_sort_of)
    /// and [`SavedLayout::remember`](brightfield_workbench::persist::SavedLayout::remember)
    /// key their row by, and the one [`MeridianApp::open_protocol_path`] reads
    /// from `path` because that is the argument it was called with.
    ///
    /// `None` for a boot that opens on no document, or that was built off a
    /// shipped fixture rather than a named path — [`Boot::charts`] and
    /// [`Boot::protocol`] set it `None`, and a constructor that took an id
    /// or a path fills it in: [`Boot::start`] with the start's own id,
    /// [`Boot::open_sampled`] with the string it was asked to open. **Not**
    /// set by the private constructor the picker route shares with the args
    /// route's own data-file branch — that route ([`MeridianApp::open_data_file`])
    /// writes no per-document row; see its own docs. So a document reached
    /// through the picker carries `None` here even when it opens the same
    /// kind of file [`Boot::data_file`] does from the args route, where this
    /// field is set one call up.
    ///
    /// Read once, while the window is assembled, to seed the grid's sort
    /// (`MeridianApp`'s `grid_sort`) from whatever the layout remembers for
    /// this id before the first frame draws it — the same lookup
    /// `open_protocol_path` already made for the front door's row, moved
    /// somewhere both routes reach.
    pub opened_id: Option<String>,
    /// **An arc Protocol's own panels**, loaded for the canvas to draw as
    /// tiles, when this boot opened a Protocol whose `panels/` holds a panel
    /// Brightfield did not write — see [`Boot::agent_protocol`]. Both
    /// documents are empty beside it: the tiles are the window's content.
    pub panels: Option<ProtocolPanels>,
    /// A Protocol that took the agent-panels route and did not open for its
    /// panels, with why: one that has not run, whose tiles offer a Run, and
    /// one whose database a run holds, which opens when the run ends.
    pub panels_problem: Option<(PathBuf, OpenProblem)>,
    /// The panel of [`Self::panels`] to open beside its grid once the window
    /// holds the tiles, as a click on a shipped Protocol start does: set by
    /// the boot of such a start, so a relaunch that remembers it, and the
    /// card thumbnail drawn through it, show the screen the click lands on.
    pub open_panel: Option<usize>,
    /// A path the window opens on its first frame, through the front door's own open
    /// ([`MeridianApp::open_path`]'s), because that open needs the window: a folder, a
    /// workbook, a database file, a Protocol manifest (`arcform.yaml`), or an own-files Protocol
    /// named on the command line, which go through the window's trust, edition and grant checks
    /// and may open as a model of their tables, restricted, or onto the grid. Set with the boot
    /// otherwise empty, so the first frame draws the door and the open replaces it.
    pub open_later: Option<String>,
    /// Which opening surface and chrome defaults this boot asks for.
    pub opening: OpeningSurface,
}

/// Optional parameters bundled for [`Boot::open_inner`] and
/// [`Boot::open_agent_chart_or_graph_with`].
struct OpenBootOptions<'a> {
    sample: Option<SampleRate>,
    prefer_richest_dashboard: bool,
    mode: Mode,
    cancel: Option<&'a crate::own_files::OpenCancel>,
    step_parquets: &'a [(String, std::path::PathBuf)],
}

impl Boot {
    /// Open on `composed`, with an empty protocol.
    #[must_use]
    pub fn charts(composed: Composed) -> Self {
        Self {
            composed,
            live: None,
            spec_path: None,
            drawn_over: None,
            run_table_copy: None,
            authored: None,
            stacked_tiles: None,
            protocol: ProtocolInputs::empty(),
            fetched: None,
            flow: Flow::Vertical,
            focus: None,
            opened_id: None,
            panels: None,
            panels_problem: None,
            open_panel: None,
            open_later: None,
            opening: OpeningSurface::Default,
        }
    }

    /// Open on `inputs`, with an empty dashboard.
    #[must_use]
    pub fn protocol(inputs: ProtocolInputs, flow: Flow, focus: Option<String>) -> Self {
        Self {
            composed: Composed::empty(),
            live: None,
            spec_path: None,
            drawn_over: None,
            run_table_copy: None,
            authored: None,
            stacked_tiles: None,
            protocol: inputs,
            fetched: None,
            flow,
            focus,
            opened_id: None,
            panels: None,
            panels_problem: None,
            open_panel: None,
            open_later: None,
            opening: OpeningSurface::Default,
        }
    }

    /// Open an arc Protocol's own panels as tiles, with both documents
    /// empty: the route [`Boot::open`] takes for a Protocol whose `panels/`
    /// holds a panel Brightfield did not write.
    #[must_use]
    pub fn agent_protocol(panels: ProtocolPanels, flow: Flow) -> Self {
        Self {
            panels: Some(panels),
            flow,
            opening: OpeningSurface::AuthoredDashboard,
            ..Self::empty()
        }
    }

    /// Open on nothing: both documents empty.
    ///
    /// **The no-argument launch.** What stood here was a hardcoded
    /// `examples/dashboard.yaml`, which from the repo root silently opened a
    /// dashboard nobody asked for and from anywhere else exited with a read
    /// error before a window existed. Neither is a first run of a product.
    ///
    /// A pane answers an empty document with a real empty state — that is the
    /// workbench contract, held by `every_chart_pane_passes_the_contract_audit`
    /// and `every_protocol_pane_passes_the_contract_audit` through
    /// [`audit`](brightfield_workbench::audit) rather than remembered — so this
    /// is not a blank window. It is the front door,
    /// and the panes that can be filled by something the binary ships offer it
    /// (see [`crate::starts`]).
    #[must_use]
    pub fn empty() -> Self {
        Self {
            composed: Composed::empty(),
            live: None,
            spec_path: None,
            drawn_over: None,
            run_table_copy: None,
            authored: None,
            stacked_tiles: None,
            protocol: ProtocolInputs::empty(),
            fetched: None,
            flow: Flow::Vertical,
            focus: None,
            opened_id: None,
            panels: None,
            panels_problem: None,
            open_panel: None,
            open_later: None,
            opening: OpeningSurface::Default,
        }
    }

    /// Open on whatever [`crate::starts`] calls `id`.
    ///
    /// `opened_id` is `id` itself: this is the same string a landed start is
    /// remembered under, so a start reopened by
    /// [`SavedLayout::opened`](brightfield_workbench::persist::SavedLayout::opened)
    /// — a launch with no spec named — restores the grid sort that id's
    /// row carries, the same way a launch naming a path does.
    ///
    /// # Errors
    ///
    /// If `id` is not a start this build ships, or the embedded fixture fails
    /// to load.
    ///
    /// A [`crate::starts::Start::protocol`] start whose folder has not run is
    /// refused here, because this hands a run to no runner. The
    /// process this is called in may be a test harness, which reads `run` as a
    /// test-name filter (see [`crate::run::Runner`]), so this never starts the
    /// process as a runner
    /// (`a_boot_with_no_runner_refuses_a_protocol_that_has_not_run`). Startup
    /// reopens a remembered Protocol start once its folder has run, and a
    /// caller with a runner to give boots through [`Boot::start_running`].
    pub fn start(id: &str, flow: Flow) -> Result<Self, String> {
        Self::start_running_in_mode(id, flow, None, Mode::Light)
    }

    /// [`Boot::start`], composing the start's first chart scene directly in `mode`.
    ///
    /// # Errors
    ///
    /// As [`Boot::start`].
    pub fn start_in_mode(id: &str, flow: Flow, mode: Mode) -> Result<Self, String> {
        Self::start_running_in_mode(id, flow, None, mode)
    }

    /// [`Boot::start`] with the runner a Protocol start that has not run is
    /// handed to. With `None`, such a start is refused.
    ///
    /// # Errors
    ///
    /// As [`Boot::start`], plus a Protocol start whose run fails, carrying
    /// the words its banner would.
    pub fn start_running(
        id: &str,
        flow: Flow,
        runner: Option<&crate::run::Runner>,
    ) -> Result<Self, String> {
        Self::start_running_in_mode(id, flow, runner, Mode::Light)
    }

    /// [`Boot::start_running`], composing the first chart scene directly in `mode`.
    ///
    /// # Errors
    ///
    /// As [`Boot::start_running`].
    pub fn start_running_in_mode(
        id: &str,
        flow: Flow,
        runner: Option<&crate::run::Runner>,
        mode: Mode,
    ) -> Result<Self, String> {
        Self::from_start(
            id,
            crate::starts::load_in_mode(id, mode)?,
            flow,
            runner,
            mode,
        )
    }

    /// [`Boot::start`] over `protocol` in place of the start's own: its folder
    /// written, run to completion by `runner` when it has not run, and opened
    /// on its panels. For a test that boots a variant of a Protocol start,
    /// such as one whose `http_fetch` steps are replaced by committed copies
    /// of what they fetch, so it draws with no network.
    ///
    /// # Errors
    ///
    /// The folder will not write, the run fails, or the panels do not open.
    pub fn shipped_protocol(
        id: &str,
        protocol: &crate::starts::ShippedProtocol,
        flow: Flow,
        runner: Option<&crate::run::Runner>,
    ) -> Result<Self, String> {
        Self::shipped_protocol_in_mode(id, protocol, flow, runner, Mode::Light)
    }

    /// [`Boot::shipped_protocol`], composing the panels directly in `mode`.
    ///
    /// # Errors
    ///
    /// As [`Boot::shipped_protocol`].
    pub fn shipped_protocol_in_mode(
        id: &str,
        protocol: &crate::starts::ShippedProtocol,
        flow: Flow,
        runner: Option<&crate::run::Runner>,
        mode: Mode,
    ) -> Result<Self, String> {
        let dir = crate::starts::write_protocol(protocol)?;
        Self::from_start(id, crate::starts::Opened::Panels(dir), flow, runner, mode)
    }

    /// [`Boot::start`] over sources already on disk: the chart start `id`,
    /// composed with `fetched` standing in for what its spec reads over the
    /// network. See [`crate::starts::load_with`], which is what it opens.
    ///
    /// # Errors
    ///
    /// As [`crate::starts::load_with`].
    pub fn start_with(
        id: &str,
        fetched: crate::remote::Fetched,
        flow: Flow,
    ) -> Result<Self, String> {
        Self::start_with_in_mode(id, fetched, flow, Mode::Light)
    }

    /// [`Boot::start_with`], composing the first chart scene directly in `mode`.
    ///
    /// # Errors
    ///
    /// As [`Boot::start_with`].
    pub fn start_with_in_mode(
        id: &str,
        fetched: crate::remote::Fetched,
        flow: Flow,
        mode: Mode,
    ) -> Result<Self, String> {
        Self::from_start(
            id,
            crate::starts::load_with_in_mode(id, fetched, mode)?,
            flow,
            None,
            mode,
        )
    }

    /// The boot over what a start opened, remembered under `id`.
    fn from_start(
        id: &str,
        opened: crate::starts::Opened,
        flow: Flow,
        runner: Option<&crate::run::Runner>,
        mode: Mode,
    ) -> Result<Self, String> {
        let boot = match opened {
            // The session comes with it, so the pane can re-composite into the
            // box the dock gives it. See [`crate::starts::OpenedChart`].
            crate::starts::Opened::Charts(chart) => Self {
                live: Some(chart.live),
                fetched: chart.fetched,
                ..Self::charts(chart.composed)
            },
            crate::starts::Opened::Protocol(inputs) => Self::protocol(*inputs, flow, None),
            // The start wrote its bundled file and named where it put it, and
            // this is the same call a launch naming that path on the command
            // line makes. See [`crate::starts::Opened::File`] for why the
            // route is shared rather than duplicated.
            crate::starts::Opened::File(path) => {
                Self::data_file_in_mode(&path.to_string_lossy(), mode)?
            }
            // A Protocol folder is run to completion before it composes, so a
            // boot of a start that has not run draws its panels rather than
            // the not-run state; a run that fails is this boot's error.
            crate::starts::Opened::Panels(dir) => Self::ran_panels(&dir, flow, runner, mode)?,
        };
        Ok(Self {
            opened_id: Some(id.to_string()),
            ..boot
        })
    }

    /// The shipped Protocol folder `dir`, run by `runner` first when it has
    /// not run, opened on its panels.
    fn ran_panels(
        dir: &std::path::Path,
        flow: Flow,
        runner: Option<&crate::run::Runner>,
        mode: Mode,
    ) -> Result<Self, String> {
        if crate::starts::needs_run(dir) {
            let Some(runner) = runner else {
                return Err(format!(
                    "{} has not run yet, and Brightfield cannot run Protocols in this window.",
                    dir.display()
                ));
            };
            let finished =
                crate::run::Run::begin_first(runner, dir, std::collections::BTreeMap::new(), || {})
                    .wait();
            crate::starts::settle_run(dir, &finished)?;
        }
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        let boot = Self::open_in_mode(&manifest.to_string_lossy(), flow, None, mode)?;
        if boot.panels.is_none() {
            return Err(match &boot.panels_problem {
                Some((_, problem)) => problem.message(),
                None => format!("{} did not open for its panels", dir.display()),
            });
        }
        Ok(Self {
            open_panel: Some(0),
            ..boot
        })
    }

    /// Whether the canvas of a window over these documents holds the asset
    /// graph — [`graph_takes_the_canvas`] over what this boot loaded.
    ///
    /// The size, the title and the summary line are all answered for the
    /// surface this names, and they are asked before a window exists. It used
    /// to be a field the caller had to resolve against the saved layout, and
    /// the resolution had a default in it: a restored crosswalk answered
    /// "Brightfield" and "composed 0x0 dashboard" for a 34-node graph, and
    /// since the window title is set once from that string the wrong one
    /// survived the whole session. Derived from the documents, there is
    /// nothing left to default.
    #[must_use]
    pub fn graph_on_canvas(&self) -> bool {
        // A Protocol's panel tiles hold the canvas, whatever its graph holds.
        !self.opens_agent_panels()
            && graph_takes_the_canvas(!self.protocol.graph_full.nodes.is_empty(), self.has_chart())
    }

    /// Whether the chart document this boot loaded has a picture in it.
    ///
    /// The same question [`ChartDoc::is_empty`](crate::app::ChartDoc::is_empty)
    /// answers once the document exists, asked of the composition before it
    /// does.
    #[must_use]
    pub const fn has_chart(&self) -> bool {
        self.composed.width != 0 || self.composed.height != 0
    }

    /// Whether this boot opened a table with no chart
    /// ([`crate::app::ChartDoc::has_no_charts`]).
    #[must_use]
    pub fn has_no_charts(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| crate::pipeline::page_has_no_charts(live.spec()))
    }

    /// Whether this boot loaded no document at all.
    ///
    /// The window arithmetic needs this: [`chart_window_size`] read outwards
    /// from a 0x0 dashboard asks for a window a few tens of points wide, which
    /// is a correct answer to the wrong question. A boot with nothing in it
    /// has no content to derive a window from, so it takes the saved geometry
    /// — or, on a first run, [`WindowGeometry`]'s default.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.composed.width == 0
            && self.composed.height == 0
            && self.protocol.graph_full.nodes.is_empty()
            && self.panels.is_none()
            && self.panels_problem.is_none()
    }

    /// Whether this boot opened an arc Protocol's own panels, or one that took
    /// that route and did not open for them.
    #[must_use]
    pub const fn opens_agent_panels(&self) -> bool {
        self.panels.is_some() || self.panels_problem.is_some()
    }

    /// Open the data file at `chosen` as the dashboard generated for it.
    ///
    /// **The scripted twin of the front door's picker.** Both routes call
    /// [`crate::data_file::open`] and both hand the result to
    /// the private `Boot::of_opened_file`; the only difference is where the
    /// path came from — a command line, or an operating-system modal. That is
    /// what makes the generated dashboard something a script, a capture or a
    /// demo can reach, rather than something only a finger can.
    ///
    /// # Errors
    ///
    /// Whatever [`crate::data_file::open`] refuses: a URL rather than a local
    /// path, an extension this build does not read, a path the reader would
    /// resolve as a glob, a file DuckDB will not read, or a table with no
    /// columns. Each carries the path and the reason.
    pub fn data_file(chosen: &str) -> Result<Self, String> {
        Self::data_file_in_mode(chosen, Mode::Light)
    }

    /// [`Boot::data_file`], composing the first chart scene directly in `mode`
    /// so a dark-mode launch does not compose once in light and again in dark.
    ///
    /// # Errors
    ///
    /// As [`Boot::data_file`].
    pub fn data_file_in_mode(chosen: &str, mode: Mode) -> Result<Self, String> {
        Ok(Self::of_opened_file(crate::data_file::open_in_mode(
            chosen, mode,
        )?))
    }

    /// [`Boot::data_file`], with the open's options named rather than taken
    /// from [`crate::data_file::OpenOptions::default`].
    ///
    /// The reason this exists is
    /// [`OpenOptions::type_source`](crate::data_file::OpenOptions::type_source):
    /// a packaged build finds its FineType bundle beside its own executable,
    /// and a test binary has none there to find — so without a way to name one
    /// the labelled branch of the grid's header band is reachable by a shipped
    /// binary and out of reach of a suite.
    ///
    /// # Errors
    ///
    /// As [`Boot::data_file`].
    pub fn data_file_with(
        chosen: &str,
        options: &crate::data_file::OpenOptions,
    ) -> Result<Self, String> {
        Ok(Self::of_opened_file(
            crate::data_file::open_traced(chosen, options)?.0,
        ))
    }

    /// [`Boot::data_file`] for the data file a **saved Protocol** names, drawing
    /// the chart Save wrote beside the Protocol when there is one.
    ///
    /// The file is opened as a data file first, because that is what gives the
    /// window its rails, its Protocol source (Save needs it to write again) and
    /// the facts of each tile. The chart file is then looked for where Save
    /// writes it — [`OneStepProtocol::chart_file`](crate::one_step::OneStepProtocol::chart_file),
    /// the file [`crate::app::ChartDoc::save_chart_at`] is given — and, when it is there,
    /// it replaces the generated dashboard: the live session, the composition
    /// and the spec path the editor pane opens and the watch follows. A folder
    /// with no chart file opens as a data file does, with a generated
    /// dashboard.
    ///
    /// The chart is loaded as a chart spec named by its path is: a file that
    /// does not parse is refused with the message that route gives, and one the
    /// engine will not load is refused with the engine's. Neither falls back to
    /// a generated dashboard, which would draw a picture the analyst did not
    /// save over the file they did; and neither writes, so the chart file's
    /// bytes are as they were.
    ///
    /// # Errors
    ///
    /// As [`Boot::data_file`], plus a chart file that will not parse or load.
    fn saved_protocol(
        chosen: &str,
        mode: Mode,
        cancel: Option<&crate::own_files::OpenCancel>,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<(Self, Option<String>), String> {
        if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        let opened = crate::data_file::open_in_mode(chosen, mode)?;
        if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        Self::with_saved_chart_bound(opened, mode, step_parquets)
    }

    /// `opened`, with the chart Save wrote under its Protocol's `dashboards/` (or, saved before
    /// that, `panels/`) drawn in place of the generated dashboard when that file is there.
    ///
    /// # Errors
    ///
    /// A chart file that will not parse or load.
    fn with_saved_chart(
        opened: crate::data_file::OpenedFile,
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Self, String> {
        Self::with_saved_chart_bound(opened, mode, step_parquets).map(|(boot, _)| boot)
    }

    fn with_saved_chart_bound(
        mut opened: crate::data_file::OpenedFile,
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<(Self, Option<String>), String> {
        let saved_spec = Self::read_saved_chart_tried_with_fallbacks_and_steps(
            &mut opened,
            &[],
            mode,
            step_parquets,
        )
        .map_err(|(_, refusal)| refusal)?;
        let mut boot = Self::of_opened_file(opened);
        if saved_spec.is_some() {
            boot.opening = OpeningSurface::AuthoredDashboard;
        }
        Ok((boot, saved_spec))
    }

    /// The document of the own-files Protocol `protocol` of one source, `opened` being its
    /// table's grid copy opened: [`Self::with_saved_chart`], with the Protocol and its source
    /// file carried beside it for the window to take.
    ///
    /// # Errors
    ///
    /// A chart file that will not parse or load.
    pub(super) fn of_one_source(
        opened: crate::data_file::OpenedFile,
        protocol: crate::own_files::OwnProtocol,
        refused: Option<PathBuf>,
        mode: Mode,
    ) -> Result<Box<OneSourceRead>, String> {
        Self::of_one_source_with_step_parquets(opened, protocol, refused, mode, &[])
    }

    fn of_one_source_with_step_parquets(
        opened: crate::data_file::OpenedFile,
        protocol: crate::own_files::OwnProtocol,
        refused: Option<PathBuf>,
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Box<OneSourceRead>, String> {
        // Report the explorer's original source file (not the internal `.grid/*.parquet` copy).
        let source_path = protocol
            .sources
            .tables
            .first()
            .map(|t| t.file.clone())
            .unwrap_or_else(|| opened.protocol.data.clone());
        Ok(Box::new(OneSourceRead {
            boot: Self::with_saved_chart(opened, mode, step_parquets)?,
            protocol,
            source_path,
            refused,
        }))
    }

    /// A new Protocol made in the Protocols folder of `paths`, what one gesture handed over, as
    /// far as it goes without a window ([`crate::data_file::open_all`]): one table's document
    /// with its dashboard drawn, or the Protocol of several for the model pane. A worker's open
    /// runs it whole.
    ///
    /// # Errors
    ///
    /// As [`crate::data_file::open_all`], and a chart file that will not parse or load.
    pub(super) fn make_protocol_of(
        paths: &[PathBuf],
        runner: &crate::run::Runner,
        mode: Mode,
    ) -> Result<MadeRead, String> {
        Self::make_protocol_of_inner(paths, runner, mode, None)
    }

    pub(super) fn make_protocol_of_cancellable(
        paths: &[PathBuf],
        runner: &crate::run::Runner,
        mode: Mode,
        cancel: &crate::own_files::OpenCancel,
    ) -> Result<MadeRead, String> {
        Self::make_protocol_of_inner(paths, runner, mode, Some(cancel))
    }

    fn make_protocol_of_inner(
        paths: &[PathBuf],
        runner: &crate::run::Runner,
        mode: Mode,
        cancel: Option<&crate::own_files::OpenCancel>,
    ) -> Result<MadeRead, String> {
        Ok(
            match crate::data_file::open_all_in_mode_cancellable(paths, runner, mode, cancel)? {
                crate::data_file::Opened::OneTable(opened, protocol) => {
                    if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
                        return Err(crate::own_files::OPEN_CANCELLED.to_string());
                    }
                    let skipped = crate::model_pane::skipped_line_of(&protocol.sources.skipped);
                    MadeRead::OneTable(Self::of_one_source(opened, protocol, None, mode)?, skipped)
                }
                crate::data_file::Opened::Model(protocol) => MadeRead::Model(protocol),
            },
        )
    }

    /// A new Protocol made from files explicitly chosen in the sources browser
    /// (with `.json` allowed, accepted joins recorded as decided by the
    /// analyst, and named after `name_as` when given).
    ///
    /// # Errors
    ///
    /// As [`crate::data_file::open_all`], and a chart file that will not parse or load.
    pub(super) fn make_protocol_of_selected(
        paths: &[PathBuf],
        joins: &[crate::own_files::AcceptedJoin],
        name_as: Option<&std::path::Path>,
        runner: &crate::run::Runner,
        mode: Mode,
    ) -> Result<MadeRead, String> {
        Self::make_protocol_of_selected_inner(paths, joins, name_as, runner, mode, None)
    }

    pub(super) fn make_protocol_of_selected_cancellable(
        paths: &[PathBuf],
        joins: &[crate::own_files::AcceptedJoin],
        name_as: Option<&std::path::Path>,
        runner: &crate::run::Runner,
        mode: Mode,
        cancel: &crate::own_files::OpenCancel,
    ) -> Result<MadeRead, String> {
        Self::make_protocol_of_selected_inner(paths, joins, name_as, runner, mode, Some(cancel))
    }

    fn make_protocol_of_selected_inner(
        paths: &[PathBuf],
        joins: &[crate::own_files::AcceptedJoin],
        name_as: Option<&std::path::Path>,
        runner: &crate::run::Runner,
        mode: Mode,
        cancel: Option<&crate::own_files::OpenCancel>,
    ) -> Result<MadeRead, String> {
        Ok(
            match crate::data_file::open_selected_in_mode_cancellable(
                paths, joins, name_as, runner, mode, cancel,
            )? {
                crate::data_file::Opened::OneTable(opened, protocol) => {
                    if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
                        return Err(crate::own_files::OPEN_CANCELLED.to_string());
                    }
                    let skipped = crate::model_pane::skipped_line_of(&protocol.sources.skipped);
                    MadeRead::OneTable(Self::of_one_source(opened, protocol, None, mode)?, skipped)
                }
                crate::data_file::Opened::Model(protocol) => MadeRead::Model(protocol),
            },
        )
    }

    /// The own-files Protocol of one source in `dir` opened again where it is, as far as it goes
    /// without a window: its Protocol run, which rereads the source file where it changed, its
    /// table's grid copy written afresh and opened, and its saved chart drawn. A worker's open
    /// runs it whole.
    ///
    /// # Errors
    ///
    /// The run, the grid copy or the saved chart failing, each with its reason.
    pub(super) fn reopen_one_source(
        dir: &std::path::Path,
        runner: &crate::run::Runner,
        mode: Mode,
    ) -> Result<Box<OneSourceRead>, String> {
        Self::reopen_one_source_with_step_parquets(dir, runner, mode, &[])
    }

    pub(super) fn reopen_one_source_with_step_parquets(
        dir: &std::path::Path,
        runner: &crate::run::Runner,
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Box<OneSourceRead>, String> {
        let _reopening = crate::own_files::reopen_lock(dir);
        let reopened = crate::own_files::reopen_one_source(dir, runner)?;
        let opened = crate::data_file::open_one_table_in_mode(&reopened.protocol, mode)?;
        Self::of_one_source_with_step_parquets(
            opened,
            reopened.protocol,
            reopened.refused,
            mode,
            step_parquets,
        )
    }

    /// [`Self::reopen_one_source_with_step_parquets`], stopping between stages
    /// and cancelling any in-flight `arc` preview or DuckDB profile query when
    /// `cancel` is signalled on window teardown.
    pub(super) fn reopen_one_source_cancellable_with_step_parquets(
        dir: &std::path::Path,
        runner: &crate::run::Runner,
        mode: Mode,
        cancel: &crate::own_files::OpenCancel,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Box<OneSourceRead>, String> {
        if cancel.is_cancelled() {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        let _reopening = crate::own_files::reopen_lock(dir);
        if cancel.is_cancelled() {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        let reopened = crate::own_files::reopen_one_source_cancellable(dir, runner, cancel)?;
        if cancel.is_cancelled() {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        let opened = crate::data_file::open_one_table_in_mode(&reopened.protocol, mode)?;
        if cancel.is_cancelled() {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        Self::of_one_source_with_step_parquets(
            opened,
            reopened.protocol,
            reopened.refused,
            mode,
            step_parquets,
        )
    }

    /// Read a saved chart beside an opened data file, resolving any extra
    /// Protocol tables from the last run or `step_parquets` fallback snapshots.
    pub(super) fn read_saved_chart_tried_with_step_parquets(
        opened: &mut crate::data_file::OpenedFile,
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<bool, (std::path::PathBuf, String)> {
        Self::read_saved_chart_tried_with_fallbacks_and_steps(opened, &[], mode, step_parquets)
            .map(|bound| bound.is_some())
    }

    pub(super) fn read_saved_chart_tried_with_fallbacks(
        opened: &mut crate::data_file::OpenedFile,
        fallbacks: &[std::path::PathBuf],
        mode: Mode,
    ) -> Result<bool, (std::path::PathBuf, String)> {
        Self::read_saved_chart_tried_with_fallbacks_bound(opened, fallbacks, mode)
            .map(|bound| bound.is_some())
    }

    fn read_saved_chart_tried_with_fallbacks_bound(
        opened: &mut crate::data_file::OpenedFile,
        fallbacks: &[std::path::PathBuf],
        mode: Mode,
    ) -> Result<Option<String>, (std::path::PathBuf, String)> {
        Self::read_saved_chart_tried_with_fallbacks_and_steps(opened, fallbacks, mode, &[])
    }

    fn read_saved_chart_tried_with_fallbacks_and_steps(
        opened: &mut crate::data_file::OpenedFile,
        fallbacks: &[std::path::PathBuf],
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Option<String>, (std::path::PathBuf, String)> {
        // Where Save writes, then where a Protocol saved before it did kept the chart,
        // then any caller-supplied legacy fallbacks (such as `dashboards/joins/<rel>.yaml`).
        let chart = [
            opened.protocol.chart_file(),
            opened.protocol.older_chart_file(),
        ]
        .into_iter()
        .chain(fallbacks.iter().cloned())
        .find(|path| path.is_file());
        if let Some(chart) = chart {
            // Absolute, as Save names the file it wrote: the chart document's
            // spec path then equals what a later Save compares it to, and the
            // watch stays on the file rather than being re-pointed at it.
            let chart = std::path::absolute(&chart).unwrap_or(chart);
            let charts = opened
                .protocol
                .dir
                .join(brightfield_model::panel_capture::CHARTS_DIR);
            let (live, composed, bound_text) =
                load_saved_chart(&chart, &opened.protocol.data, &charts, mode, step_parquets)
                    .map_err(|refusal| (chart.clone(), refusal))?;
            opened.live = live;
            opened.composed = composed;
            opened.spec_file = Some(chart);
            return Ok(Some(bound_text));
        }
        Ok(None)
    }

    /// What an opened data file becomes, for **both** routes that open one.
    ///
    /// The document, the session behind it, the generated spec the editor pane
    /// opens, and the [`crate::app::Authored`] record — assembled once, here.
    /// [`MeridianApp::open_data_file`] takes the same `Boot` into a window that
    /// already exists; [`MeridianApp::with_layout`] takes it into a window
    /// being built. Two callers, one assembly, so the two entry points cannot
    /// drift into two documents for one file — which
    /// `the_two_routes_into_a_data_file_produce_one_document` in
    /// `tests/scripted_open.rs` holds by comparing what each leaves behind.
    pub(super) fn of_opened_file(opened: crate::data_file::OpenedFile) -> Self {
        let crate::data_file::OpenedFile {
            mut live,
            composed,
            dashboard,
            spec_file,
            protocol,
        } = opened;
        // The other document. A spec this module wrote and the loader refused
        // is a build-time defect, not a user's circumstance, so it is said out
        // loud and the file still opens — with the rails reporting that nothing
        // exists, which is loud enough for a reader to notice.
        // Through the last run recorded beside the spec, so a file that has been
        // run opens reading that run — the same call a run taken in the window
        // lands through (`MeridianApp::run_protocol`).
        let inputs = protocol.inputs_with_last_run().unwrap_or_else(|e| {
            eprintln!("the Protocol for this file could not be built: {e}");
            ProtocolInputs::empty()
        });
        // The open profiled the table and knows how each column's axis prints
        // it, which the names of a plot's dense regions are read through.
        live.set_region_columns(
            protocol
                .profiles
                .iter()
                .map(|profile| crate::regions::KnownColumn {
                    profile: profile.clone(),
                    representation: dashboard.representation(&profile.name),
                })
                .collect(),
        );
        // Only for a dashboard of ONE tile: that is the case where a tile's
        // picture is the document's picture, so the chart pane can host it
        // through that kind's module. A dashboard of several tiles is one
        // picture no single kind built — see [`crate::app::Authored`].
        let authored = dashboard.sole_tile().map(|tile| crate::app::Authored {
            kind: tile.kind(),
            fields: vec![tile.field().clone()],
            block: tile.block().to_string(),
        });
        let has_recorded_steps = inputs.generated.as_ref().is_some_and(has_recorded_work);
        let opening = if protocol.model_grid.is_none() && !has_recorded_steps {
            OpeningSurface::RawSingleFile
        } else {
            OpeningSurface::Default
        };
        Self {
            live: Some(live),
            spec_path: spec_file,
            authored,
            // The generator decided the layout; the canvas reads it back to
            // know whether the region is one pane or a pane group.
            stacked_tiles: dashboard
                .hero_index()
                .map(|_| dashboard.column_tiles().len()),
            protocol: inputs,
            opening,
            ..Self::charts(composed)
        }
    }

    /// Read `spec` and load whichever document it describes.
    ///
    /// **The one place a document named on the command line is classified.** It
    /// used to be two — the live binary and the shot binary each sniffed the
    /// file and each branched into its own shell — and the two branches then
    /// had to agree about an environment gate, a window size and a summary line
    /// that neither shared.
    ///
    /// Four outcomes, in the order they are decided, after an own-files
    /// Protocol, which opens into the model pane on the window's first frame.
    /// A **data file** goes first, as a folder or by extension alone - see
    /// [`names_a_data_file`] - because the other three are classified by
    /// reading the file as text and a Parquet is not text. A single flat file
    /// opens here; a folder, workbook or database file opens on the window's
    /// first frame, as the door's Open… opens it. Then a **one-step
    /// Protocol** or a **generated-steps Protocol**, which resolves to its
    /// local data file and takes the data-file route (see
    /// [`crate::one_step::data_file_named_by`] and
    /// [`crate::generated::generated_protocol_in`]). Then any other **Protocol
    /// manifest** named `arcform.yaml`, read through arc's own reading
    /// ([`crate::protocol::load_protocol_through_arc`]), or through
    /// [`load_protocol_offline`] when [`crate::protocol::OFFLINE_VAR`] is set
    /// for screenshot tools. Then a **chart spec**.
    ///
    /// # Errors
    /// A message if the file cannot be read; if a hand-written Protocol
    /// manifest is not named `arcform.yaml` (without [`crate::protocol::OFFLINE_VAR`])
    /// or arc refuses it; or if the pipeline rejects a chart spec. A data file,
    /// and a one-step Protocol resolved to one, refuse through [`Boot::data_file`].
    pub fn open(spec: &str, flow: Flow, focus: Option<String>) -> Result<Self, String> {
        Self::open_sampled_in_mode(spec, flow, focus, None, Mode::Light)
    }

    /// [`Boot::open`], composing the first chart scene directly in `mode`.
    ///
    /// # Errors
    ///
    /// As [`Boot::open`].
    pub fn open_in_mode(
        spec: &str,
        flow: Flow,
        focus: Option<String>,
        mode: Mode,
    ) -> Result<Self, String> {
        Self::open_sampled_in_mode(spec, flow, focus, None, mode)
    }

    /// [`Self::open_in_mode`], binding `step_parquets` for freshly recorded
    /// steps that have not yet run.
    pub(super) fn open_in_mode_with_step_parquets(
        spec: &str,
        flow: Flow,
        focus: Option<String>,
        mode: Mode,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Self, String> {
        Self::open_inner(
            spec,
            flow,
            focus,
            OpenBootOptions {
                sample: None,
                prefer_richest_dashboard: false,
                mode,
                cancel: None,
                step_parquets,
            },
        )
        .map(|(boot, _)| boot)
    }

    /// [`Self::open_in_mode_with_step_parquets`], propagating teardown
    /// cancellation into panel-tile DuckDB loading and between saved-Protocol
    /// open stages.
    pub(super) fn open_in_mode_cancellable_with_step_parquets(
        spec: &str,
        flow: Flow,
        focus: Option<String>,
        mode: Mode,
        cancel: &crate::own_files::OpenCancel,
        step_parquets: &[(String, std::path::PathBuf)],
    ) -> Result<Self, String> {
        Self::open_inner(
            spec,
            flow,
            focus,
            OpenBootOptions {
                sample: None,
                prefer_richest_dashboard: false,
                mode,
                cancel: Some(cancel),
                step_parquets,
            },
        )
        .map(|(boot, _)| boot)
    }

    /// [`Boot::open`] at an explicit pushed-down sample rate.
    ///
    /// `None` is [`Boot::open`] exactly — no clause, no extra query, the same
    /// bytes. `Some(rate)` opens the same document drawing one row in
    /// `rate.modulus()`, with the notice in the plot's own ink.
    ///
    /// A **data file** is refused a rate rather than quietly opened without
    /// one. The rate is pushed into a plot's own query, and a generated
    /// dashboard has no authored plot to push it into — so honouring the flag
    /// is not possible here and ignoring it would draw the complete table under
    /// a command line that asked for a sample of it.
    ///
    /// # Errors
    ///
    /// As [`Boot::open`], plus a data file named alongside a sample rate.
    pub fn open_sampled(
        spec: &str,
        flow: Flow,
        focus: Option<String>,
        sample: Option<SampleRate>,
    ) -> Result<Self, String> {
        Self::open_sampled_in_mode(spec, flow, focus, sample, Mode::Light)
    }

    /// [`Boot::open_sampled`], composing the first chart scene directly in
    /// `mode` so a dark-mode launch does not compose once in light and again
    /// on the first frame.
    ///
    /// # Errors
    ///
    /// As [`Boot::open_sampled`].
    pub fn open_sampled_in_mode(
        spec: &str,
        flow: Flow,
        focus: Option<String>,
        sample: Option<SampleRate>,
        mode: Mode,
    ) -> Result<Self, String> {
        Self::open_inner(
            spec,
            flow,
            focus,
            OpenBootOptions {
                sample,
                prefer_richest_dashboard: false,
                mode,
                cancel: None,
                step_parquets: &[],
            },
        )
        .map(|(boot, _)| boot)
    }

    /// Open a Protocol manifest through the app's own [`Boot::open`] dispatch
    /// for `brightfield-bench`, preferring the richest brushable multi-plot
    /// dashboard under `dashboards/` when a Protocol holds more than one and
    /// carrying the exact bound YAML text loaded on the saved-protocol route.
    ///
    /// # Errors
    ///
    /// As [`Boot::open`].
    #[cfg(feature = "bench-hooks")]
    pub fn open_for_bench(spec: &str) -> Result<BenchProtocolBoot, String> {
        let (boot, saved_spec_text) = Self::open_inner(
            spec,
            Flow::default(),
            None,
            OpenBootOptions {
                sample: None,
                prefer_richest_dashboard: true,
                mode: Mode::Light,
                cancel: None,
                step_parquets: &[],
            },
        )?;
        Ok(BenchProtocolBoot {
            boot,
            saved_spec_text,
        })
    }

    fn open_inner(
        spec: &str,
        flow: Flow,
        focus: Option<String>,
        opts: OpenBootOptions<'_>,
    ) -> Result<(Self, Option<String>), String> {
        let OpenBootOptions {
            sample,
            prefer_richest_dashboard,
            mode,
            cancel,
            step_parquets,
        } = opts;
        if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
            return Err(crate::own_files::OPEN_CANCELLED.to_string());
        }
        // An own-files Protocol, or a folder, workbook or database file, opens through the front
        // door's own open once the window exists: it runs its Protocol with the window's runner,
        // and may land in the model pane, which only a window holds.
        let own = crate::own_files::own_protocol_dir(std::path::Path::new(spec));
        let path = std::path::Path::new(spec);
        let not_flat = path.is_dir() || !crate::data_file::is_flat_name(path);
        if own.is_some() || (names_a_data_file(spec) && not_flat) {
            if sample.is_some() {
                return Err(format!(
                    "{spec}: a sample rate is pushed into a plot's own query, and a folder, \
                     workbook or database opens as tables with no authored plot to push it into. \
                     Open it without the flag."
                ));
            }
            return Ok((
                Self {
                    open_later: Some(
                        own.map_or_else(|| spec.to_string(), |d| d.to_string_lossy().into_owned()),
                    ),
                    flow,
                    ..Self::empty()
                },
                None,
            ));
        }
        if names_a_data_file(spec) {
            if sample.is_some() {
                return Err(format!(
                    "{spec}: a sample rate is pushed into a plot's own query, and the dashboard \
                     generated for a data file has no authored plot to push it into. Open it \
                     without the flag."
                ));
            }
            return Self::data_file_in_mode(spec, mode).map(|boot| {
                (
                    Self {
                        opened_id: Some(remembered_id(spec)),
                        ..boot
                    },
                    None,
                )
            });
        }
        let text =
            std::fs::read_to_string(spec).map_err(|e| format!("Could not read {spec}: {e}"))?;
        // A Protocol whose single step is a local read of a data file this
        // build opens is opened AS that data file — the file is profiled, the
        // dashboard is generated over it and the spec is re-derived, exactly as
        // if the file had been named directly. That is what makes a saved
        // Protocol reopenable, and it is why the run-less-manifest gate below
        // does not stand in front of it: nothing here renders the declaration.
        // The manifest is read to find the file and then discarded; the graph
        // the rails draw is the one derived from the profile. The chart Save
        // wrote beside it is not discarded: [`Boot::saved_protocol`] draws it
        // in place of the generated dashboard when it is there.
        //
        // The shape is the whole predicate — see
        // `crate::one_step::data_file_named_by` for why it is a shape and not
        // a marker brightfield writes into its own specs.
        let dir = std::path::Path::new(spec)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();
        // **A Protocol an agent drew panels for opens as those panels**, ahead
        // of the three shapes below and whatever its steps' shape: its
        // `panels/` holds a panel other than the one chart file Brightfield
        // writes for it (`protocol_panels::agent_panels_in`), so the panels are
        // the picture its author made, and a dashboard generated over its data
        // file would draw over them. A one-step or generated Protocol whose
        // `panels/` holds only Brightfield's own file is not one, and opens as
        // it always has. The tables the panels read are the run's, so nothing
        // here reads the data file or renders the declaration.
        if brightfield_protocol::is_protocol_manifest(&text)
            && crate::protocol_panels::agent_panels_in(&dir)
        {
            if sample.is_some() {
                return Err(format!(
                    "{spec}: a sample rate is pushed into a plot's own query, and a Protocol's \
                     panels are drawn from its run's tables as written. Open it without the flag."
                ));
            }
            let body = boot_tile_body(crate::protocol_panels::panel_count(&dir));
            let inputs = agent_protocol_inputs(&dir);
            let reload = crate::protocol_panels::ReloadCancel::default();
            let _cancel_guard = cancel.map(|c| c.attach_reload(reload.clone()));
            let boot = match crate::protocol_panels::load_in(
                &dir,
                crate::panel_tiles::viewport(body),
                mode,
                &reload,
            ) {
                Ok(panels) => {
                    for tile in &panels.tiles {
                        if let Err(problems) = &tile.outcome {
                            for problem in problems {
                                eprintln!("{}: {}", tile.file.display(), problem.message());
                            }
                        }
                    }
                    Self {
                        protocol: inputs,
                        ..Self::agent_protocol(panels, flow)
                    }
                }
                Err(problem) => {
                    if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
                        return Err(crate::own_files::OPEN_CANCELLED.to_string());
                    }
                    eprintln!("{spec}: {}", problem.message());
                    Self {
                        panels_problem: Some((dir, problem)),
                        protocol: inputs,
                        flow,
                        ..Self::empty()
                    }
                }
            };
            return Ok((
                Self {
                    opened_id: Some(remembered_id(spec)),
                    ..boot
                },
                None,
            ));
        }
        if let Some(data) = crate::one_step::data_file_named_by(&text, &dir) {
            if sample.is_some() {
                return Err(format!(
                    "{spec}: a sample rate is pushed into a plot's own query, and the dashboard \
                     generated for a data file has no authored plot to push it into. Open it \
                     without the flag."
                ));
            }
            // The id is `spec` — the manifest's own path — and not `data`,
            // the file it resolved to: `spec` is what a saved Protocol was
            // remembered under, and what a front-door row for it would be
            // reopened with, so the lookup below has to key on the same
            // string or the two routes would restore two different layouts
            // for one document. Made absolute, as Save remembers it: see
            // `remembered_id`.
            return Self::saved_protocol(&data.to_string_lossy(), mode, cancel, step_parquets).map(
                |(boot, saved_spec)| {
                    (
                        Self {
                            opened_id: Some(remembered_id(spec)),
                            ..boot
                        },
                        saved_spec,
                    )
                },
            );
        }
        // A folder holding a data-file load and then steps arc generated opens
        // the same way, through the data file, and its steps are laid out from
        // the manifest by `OneStepProtocol::inputs_with_last_run`. Nothing is
        // run: each generated step reads as not run until a run's record says
        // otherwise, and its grid shows a preview labelled as one. A folder of
        // that shape whose generated model was edited away from arc's template
        // is refused here, naming the step, rather than opened or rendered. A
        // load that is not brightfield's own, or that reads a file in another
        // folder, is not that shape, and falls through to the manifest route.
        if let Some(generated) = crate::generated::generated_protocol_in(&text, &dir)? {
            if sample.is_some() {
                return Err(format!(
                    "{spec}: a sample rate is pushed into a plot's own query, and the dashboard \
                     generated for a data file has no authored plot to push it into. Open it \
                     without the flag."
                ));
            }
            return Self::saved_protocol(
                &generated.data.to_string_lossy(),
                mode,
                cancel,
                step_parquets,
            )
            .map(|(boot, saved_spec)| {
                (
                    Self {
                        opened_id: Some(remembered_id(spec)),
                        ..boot
                    },
                    saved_spec,
                )
            });
        }
        if brightfield_protocol::is_protocol_manifest(&text) {
            let is_standard_manifest = std::path::Path::new(spec)
                .file_name()
                .is_some_and(|name| name == arc::spec::MANIFEST_FILENAME);
            let inputs = if crate::protocol::offline_optin() {
                load_protocol_offline(spec)?
            } else if is_standard_manifest {
                let duckdb = crate::run::reading_duckdb();
                crate::protocol::load_protocol_through_arc(&dir, duckdb.as_deref())?
            } else {
                return Err(format!(
                    "A Protocol file must be named {} to open. Rename {spec} and open it again.",
                    arc::spec::MANIFEST_FILENAME
                ));
            };
            // The protocol half of the chart path's diagnostics loop below, and
            // it is here for the same reason: a headless capture draws no
            // banner, so a run with nobody watching has nothing but this. It
            // needs its own emission rather than sharing one because a degraded
            // protocol is the harder case — the chart diagnostic reports a mark
            // that is missing from a picture somebody is looking at, and this
            // reports a render that looks finished and is not.
            //
            // The PNG is still written. The degrade is deliberate (draw what
            // you can); what was missing was any way to know it happened. A
            // refused model read also makes `brightfield-shot` exit 3, which
            // it decides from `ProtocolInputs::refusals` once it has written
            // the PNG.
            for line in inputs.degrade_report() {
                eprintln!("{spec}: {line}");
            }
            if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
                return Err(crate::own_files::OPEN_CANCELLED.to_string());
            }
            let boot = if !crate::protocol::offline_optin() && focus.is_none() && sample.is_none() {
                Self::open_agent_chart_or_graph_with(
                    &dir,
                    inputs,
                    flow,
                    OpenBootOptions {
                        sample,
                        prefer_richest_dashboard,
                        mode,
                        cancel,
                        step_parquets,
                    },
                )
            } else {
                Self::protocol(inputs, flow, focus)
            };
            if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
                return Err(crate::own_files::OPEN_CANCELLED.to_string());
            }
            return Ok((
                Self {
                    opened_id: Some(remembered_id(spec)),
                    ..boot
                },
                None,
            ));
        }
        // A chart spec named on the command line boots **live**: the session
        // is held behind the document, so a brush, a click or a param slider
        // resolves to a pushed predicate and a re-query rather than a still
        // frame. The capture tiers build their boots through [`Boot::charts`]
        // and stay one-shot, which is what keeps a baseline a baseline.
        let (live, composed) = crate::pipeline::live_spec_sampled_in_mode(spec, sample, mode)?;
        // The command-line surface for the same diagnostics the window raises
        // as banners. Both, not either: a headless capture never draws a
        // banner, and `brightfield-shot` rendering a chart with a mark
        // silently missing and saying nothing is the same defect one tier
        // down.
        for line in composed.diagnostics.lines() {
            eprintln!("{spec}: {line}");
        }
        let mut boot = Self::charts(composed);
        boot.live = Some(live);
        // The file the dashboard was composed from rides along, so the spec
        // editor opens on it. Only this constructor sets it: it is the one
        // place a chart document comes from a *file* rather than an embedded
        // start or a test's in-memory compose.
        boot.spec_path = Some(std::path::PathBuf::from(spec));
        // Set for the same reason the other three branches are: the id a
        // document was opened under is a property of the route, not of
        // which of the four shapes `spec` turned out to be.
        boot.opened_id = Some(remembered_id(spec));
        Ok((boot, None))
    }

    /// The window this boot asks for, in logical points — the natural size of
    /// whatever the canvas will hold.
    ///
    /// One window means one size, and the graph and a dashboard want very
    /// different ones. The canvas occupant decides it because the canvas is
    /// the region that cannot reflow away its content: the rails carry lists
    /// and scroll, and sizing to the larger of the two would open a window
    /// mostly full of an empty state nobody asked for. Nothing resizes
    /// afterwards — the user's window is theirs once it exists.
    ///
    /// Answered here rather than on [`MeridianApp`] because a window has to be
    /// sized before it can be created, and the app cannot be built until eframe
    /// has handed over a device. [`Boot::graph_on_canvas`] is what keeps that
    /// answer the same as the one the first frame draws.
    ///
    /// **A saved layout outranks this.** The live binary consults it only when
    /// nothing was restored, and never for a [`Boot::empty`] — see
    /// [`Boot::is_empty`]. The headless capture path and the pixel tier have
    /// no saved layout and no user to have arranged one, so this is their
    /// answer unless the caller names a size.
    ///
    /// **And the display outranks the answer.** *Natural* is the operative
    /// word: this is what the content wants, in a vacuum, and for the graph it
    /// is routinely wider than a laptop panel. The live binary caps it at the
    /// monitor the window opened on — [`window_size_on_display`] — and the
    /// capture tiers, which have no monitor and must not acquire one, do not.
    #[must_use]
    pub fn window_size(&self) -> (f32, f32) {
        if self.opens_agent_panels() || self.has_no_charts() {
            // The tiles reflow to whatever canvas they are given, and so does
            // the grid of a table with no chart, so there is no natural size
            // to read off either: the window a first launch opens at, which is
            // the size they are held readable at.
            let [w, h] = WindowGeometry::default().size;
            (w, h)
        } else if self.graph_on_canvas() {
            // The ENVELOPE, not the boot canvas. Sizing to the boot canvas
            // fitted the graph the window opens on and nothing else: every
            // state one keystroke away overflowed and stayed overflowed,
            // because a window is sized once and never resized. See
            // `ProtocolModel::boot_extent`: it sizes for the resting folded
            // graph and its CTE-expanded twin, leaving an unfolded graph to
            // scroll.
            let (w, h) = ProtocolModel::boot_extent(&self.protocol, self.flow);
            let filter_h = crate::protocol::graph_filter_header_boot_height(&self.protocol);
            protocol_window_size_for(w as f32, h as f32 + filter_h)
        } else if self.stacked_tiles.is_some() && self.drawn_over.is_none() {
            // A generated hero-and-column dashboard: the hero's pane and the
            // grid's beside it. See `generated_window_size`.
            generated_window_size(&self.composed)
        } else {
            chart_window_size(&self.composed)
        }
    }

    /// Auto-open the first dashboard under `dashboards/` (or, if none opens,
    /// the first chart under `charts/`) of a hand-written / agent-authored
    /// Protocol whose target table has rows in the last run. When
    /// `prefer_richest` is set (benchmark runs), rank candidates by descending
    /// `(is_dashboard, has_crossfilter_sibling, plot_count)` first so a
    /// multi-plot brushed dashboard is picked ahead of a single-plot page.
    ///
    /// Falls back cleanly to [`Self::protocol`] on the Protocol Graph when no
    /// charts exist, the Protocol has not run yet, or loading fails. Never runs
    /// the Protocol and never writes into `dir`.
    fn open_agent_chart_or_graph_with(
        dir: &std::path::Path,
        mut inputs: ProtocolInputs,
        flow: Flow,
        opts: OpenBootOptions<'_>,
    ) -> Self {
        let OpenBootOptions {
            prefer_richest_dashboard: prefer_richest,
            mode,
            cancel,
            step_parquets,
            ..
        } = opts;
        use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
        use brightfield_protocol::graph::AssetKind;

        let graph = &inputs.graph_full;
        let mut candidates: Vec<(AssetId, AssetKind, String, AssetId, String)> =
            [AssetKind::Dashboard, AssetKind::Chart]
                .into_iter()
                .flat_map(|wanted_kind| {
                    graph.nodes.iter().filter_map(move |(id, node)| {
                        if node.kind != wanted_kind {
                            return None;
                        }
                        let table_id = crate::protocol::tables_read_by_in(graph, id)
                            .into_iter()
                            .next()?;
                        let table_label = graph
                            .nodes
                            .get(table_id)
                            .map(|n| n.label.clone())
                            .unwrap_or_else(|| table_id.clone());
                        Some((
                            id.clone(),
                            node.kind,
                            node.label.clone(),
                            table_id.clone(),
                            table_label,
                        ))
                    })
                })
                .collect();
        if candidates.is_empty() {
            return Self::protocol(inputs, flow, None);
        }
        if prefer_richest && candidates.len() > 1 {
            let scores: Vec<(bool, bool, usize)> = candidates
                .iter()
                .map(|(_, kind, label, _, _)| {
                    let (has_crossfilter, plots) = candidate_richness(dir, *kind, label);
                    (*kind == AssetKind::Dashboard, has_crossfilter, plots)
                })
                .collect();
            let mut order: Vec<usize> = (0..candidates.len()).collect();
            order.sort_by(|&a, &b| scores[b].cmp(&scores[a]));
            let mut reordered = Vec::with_capacity(candidates.len());
            let mut slots: Vec<Option<_>> = candidates.into_iter().map(Some).collect();
            for idx in order {
                if let Some(item) = slots[idx].take() {
                    reordered.push(item);
                }
            }
            candidates = reordered;
        }

        let known_tables: Vec<String> = graph
            .nodes
            .values()
            .filter(|n| n.kind.is_tabular())
            .map(|n| n.label.clone())
            .collect();

        for (chart_id, kind, chart_label, table_id, table_label) in candidates {
            if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
                return Self::protocol(inputs, flow, None);
            }
            let folder = match kind {
                AssetKind::Chart => CHARTS_DIR,
                AssetKind::Dashboard => DASHBOARDS_DIR,
                _ => continue,
            };
            let file = dir.join(folder).join(format!("{chart_label}.yaml"));
            if !file.is_file() {
                continue;
            }
            let file = std::path::absolute(&file).unwrap_or(file);
            let Ok(copy) = super::RunTableCopy::new() else {
                continue;
            };
            let rows_file = match crate::node_rows::rows_from_run(
                dir,
                std::slice::from_ref(&table_label),
                copy.path(),
                false,
            ) {
                Ok(crate::node_rows::NodeRows::Ready { tables, .. }) => {
                    match tables.into_iter().next() {
                        Some((_, path)) => path,
                        None => continue,
                    }
                }
                Ok(crate::node_rows::NodeRows::NotReached { .. }) => {
                    match step_parquets
                        .iter()
                        .find(|(s, p)| s.eq_ignore_ascii_case(&table_label) && p.is_file())
                    {
                        Some((_, cached)) => cached.clone(),
                        None => continue,
                    }
                }
                Err(_) => continue,
            };
            let Ok(mut opened) = crate::data_file::open_in_mode(&rows_file.to_string_lossy(), mode)
            else {
                continue;
            };
            if !opened.protocol.name.eq_ignore_ascii_case(&table_label) {
                opened.protocol.name = table_label.clone();
            }
            opened.protocol.dir = dir.to_path_buf();
            opened.protocol.through_arc = true;

            let built = super::chart_choice::compose_chart_file(
                dir,
                file.clone(),
                &super::chart_choice::HeldTableContext {
                    label: &table_label,
                    rows: &rows_file,
                    profiles: &opened.protocol.profiles,
                    known_tables: &known_tables,
                },
                mode,
                |others| {
                    if others.is_empty() {
                        return Ok(Vec::new());
                    }
                    let chart_rows_dir = copy.path().join("chart-rows");
                    std::fs::create_dir_all(&chart_rows_dir).map_err(|e| {
                        format!("could not create {}: {e}", chart_rows_dir.display())
                    })?;
                    match crate::node_rows::rows_from_run_verbatim(
                        dir,
                        others,
                        &chart_rows_dir,
                        false,
                    )? {
                        crate::node_rows::NodeRows::Ready { tables, .. } => Ok(tables),
                        crate::node_rows::NodeRows::NotReached { tables, reasons } => {
                            let mut resolved = Vec::new();
                            let mut still_missing = Vec::new();
                            for name in others {
                                if !tables.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                                    let path = chart_rows_dir.join(
                                        crate::protocol_panels::parquet_name(&name.to_lowercase()),
                                    );
                                    if path.is_file() {
                                        resolved.push((name.clone(), path));
                                        continue;
                                    }
                                }
                                if let Some((_, cached)) = step_parquets
                                    .iter()
                                    .find(|(s, p)| s.eq_ignore_ascii_case(name) && p.is_file())
                                {
                                    resolved.push((name.clone(), cached.clone()));
                                } else {
                                    still_missing.push(name.clone());
                                }
                            }
                            if still_missing.is_empty() {
                                Ok(resolved)
                            } else {
                                Err(reasons.into_values().next().unwrap_or_else(|| {
                                    format!(
                                        "run the Protocol first to create {}",
                                        still_missing.join(" or ")
                                    )
                                }))
                            }
                        }
                    }
                },
            );
            let built = match built {
                Ok(built) => built,
                Err(e) => {
                    eprintln!("{}: {e}", file.display());
                    continue;
                }
            };

            let generated = arc::spec::Manifest::load(dir).ok().and_then(|manifest| {
                crate::generated::generated_protocol_of_hand_written_table(
                    &manifest,
                    dir,
                    &opened.protocol,
                )
            });
            inputs.hold_node(table_id);
            inputs.held_chart = Some(chart_id);
            inputs.columns.clone_from(&opened.protocol.columns);
            inputs.tiles.clone_from(&opened.protocol.tiles);
            inputs.source = Some(opened.protocol);
            inputs.generated = generated;

            return Self {
                composed: built.composed,
                live: Some(built.live),
                spec_path: Some(built.spec_path),
                drawn_over: Some(built.drawn_over),
                run_table_copy: Some(copy),
                authored: None,
                stacked_tiles: Some(0),
                protocol: inputs,
                fetched: None,
                flow,
                focus: None,
                opened_id: None,
                panels: None,
                panels_problem: None,
                open_panel: None,
                open_later: None,
                opening: OpeningSurface::AuthoredDashboard,
            };
        }
        Self::protocol(inputs, flow, None)
    }

    /// The window title: the subject of whatever the canvas will hold.
    ///
    /// The same answer [`MeridianApp::title`] gives once the window exists,
    /// because both read [`graph_takes_the_canvas`] over the same documents.
    /// On frame 1 (and whenever the title changes), `MeridianApp::draw` sends
    /// `ViewportCommand::Title` from `MeridianApp::title` so the OS window
    /// title matches this value while `eframe::run_native` keeps the stable
    /// application name `"Brightfield"` for the macOS application menu.
    #[must_use]
    pub fn title(&self) -> String {
        if let Some(panels) = &self.panels {
            format!("Protocol · {}", panels.name)
        } else if self.graph_on_canvas() {
            format!("Protocol · {}", self.protocol.protocol)
        } else {
            self.composed
                .title
                .clone()
                .unwrap_or_else(|| "Brightfield".to_string())
        }
    }

    /// One line describing what this boot loaded, for the binaries' stderr.
    ///
    /// **The protocol form carries a degrade count when there is one to
    /// carry**, because the other three numbers on that line — collapsed nodes,
    /// full nodes, steps — do not report whether the render is complete. A
    /// complete render prints no such clause. Measured through this method in
    /// `crates/brightfield-shell/tests/protocol_degrade_channel.rs`, over the
    /// three-step manifest that suite builds: with its two-statement model,
    /// readable / absent / refused each produce the same
    /// `5 collapsed / 5 full nodes, 3 steps` behind three different pictures.
    /// Widen the model to four statements and readable moves to
    /// `7 collapsed / 7 full nodes` while both faults stay at 5/5, the step
    /// count 3 throughout. So neither a match nor a mismatch settles anything
    /// for a caller holding a single render: nothing in that render says which
    /// model it should have had. The count is stated rather than inferred.
    #[must_use]
    pub fn describe(&self) -> String {
        if self.is_empty() {
            return "nothing open".to_string();
        }
        if let Some(panels) = &self.panels {
            let drew = panels.tiles.iter().filter(|t| t.outcome.is_ok()).count();
            return format!(
                "protocol {} panels ({} of {} drawn)",
                panels.name,
                drew,
                panels.tiles.len()
            );
        }
        if let Some((dir, _)) = &self.panels_problem {
            return format!("protocol panels at {} (not opened)", dir.display());
        }
        if self.graph_on_canvas() {
            let folded = self.protocol.resting_folded_graph();
            format!(
                "protocol {} ({} collapsed / {} full nodes, {} steps, {:?} flow{})",
                self.protocol.protocol,
                folded.graph.nodes.len(),
                self.protocol.graph_full.nodes.len(),
                self.protocol.sheet_rows.len(),
                self.flow,
                match self.protocol.degrade_report().len() {
                    0 => String::new(),
                    n => format!(", {n} degraded"),
                },
            )
        } else {
            format!(
                "composed {}x{} dashboard",
                self.composed.width, self.composed.height
            )
        }
    }
}

/// Result of [`Boot::open_for_bench`]: the [`Boot`] plus the bound YAML spec
/// text produced by the saved-protocol (`one_step` / `generated`) route when
/// `Boot::drawn_over` is `None`.
#[cfg(feature = "bench-hooks")]
pub struct BenchProtocolBoot {
    /// The booted window state, kept alive so temporary Parquet snapshots
    /// (`ProtocolPanels::tables` or `Boot::run_table_copy`) remain on disk.
    pub boot: Boot,
    /// Bound, chart-resolved YAML spec text with relative `file:` entries
    /// resolved against `saved_chart_base`, set when a saved dashboard opened
    /// through the one-step or generated Protocol route.
    pub saved_spec_text: Option<String>,
}

/// Score a `dashboards/` or `charts/` candidate by `(has_crossfilter_sibling,
/// plot_count)` from its resolved YAML without snapshotting database tables.
fn candidate_richness(
    dir: &std::path::Path,
    kind: brightfield_protocol::graph::AssetKind,
    chart_label: &str,
) -> (bool, usize) {
    use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
    use brightfield_protocol::graph::AssetKind;
    use brightfield_spec::analysis::{build_brushable_bindings, BrushKind};
    use brightfield_spec::ast::MarkData;

    let folder = match kind {
        AssetKind::Chart => CHARTS_DIR,
        AssetKind::Dashboard => DASHBOARDS_DIR,
        _ => return (false, 0),
    };
    let file = dir.join(folder).join(format!("{chart_label}.yaml"));
    let Ok(raw) = std::fs::read_to_string(&file) else {
        return (false, 0);
    };
    let charts_dir = dir.join(CHARTS_DIR);
    let Ok(resolved) = crate::dashboard_file::resolve(&raw, &charts_dir) else {
        return (false, 0);
    };
    let Ok(parsed) = brightfield_spec::parse_spec(&resolved.text, brightfield_spec::Format::Yaml)
    else {
        return (false, 0);
    };
    let spec = &parsed.spec;
    let groups = brightfield_sql::collect_plot_groups(spec);
    let plot_count = groups.len();
    let marks = brightfield_sql::collect_marks(spec);
    let bindings = build_brushable_bindings(spec);
    let has_crossfilter_sibling = bindings.iter().any(|b| {
        let field = match b.kind {
            BrushKind::IntervalY | BrushKind::PointY => {
                b.channels.y.as_ref().or(b.channels.x.as_ref())
            }
            _ => b.channels.x.as_ref().or(b.channels.y.as_ref()),
        };
        if field.and_then(|f| f.column()).is_none() {
            return false;
        }
        groups.iter().any(|g| {
            g.plot_path != b.parent_plot.0
                && g.mark_indices.iter().any(|&mi| {
                    marks
                        .get(mi)
                        .and_then(|m| m.data.as_ref())
                        .is_some_and(|d| {
                            matches!(
                                d,
                                MarkData::From {
                                    filter_by: Some(fb),
                                    ..
                                } if fb.0 == b.selection
                            )
                        })
                })
        })
    });
    (has_crossfilter_sibling, plot_count)
}

/// Resolve any relative `data.<table_name>.file` paths in YAML `text` against
/// `base` so a self-contained copy written elsewhere resolves the exact same
/// files as [`load_saved_chart`].
fn resolve_relative_data_files(text: &str, base: &std::path::Path) -> String {
    let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(text) else {
        return text.to_string();
    };
    let mut changed = false;
    if let Some(data) = doc
        .as_mapping_mut()
        .and_then(|top| top.get_mut("data"))
        .and_then(serde_yaml::Value::as_mapping_mut)
    {
        for entry in data.values_mut() {
            if let Some(file_val) = entry.as_mapping_mut().and_then(|m| m.get_mut("file")) {
                if let Some(file_str) = file_val.as_str() {
                    let p = std::path::Path::new(file_str);
                    if p.is_relative() {
                        let resolved = base.join(p);
                        let abs = std::path::absolute(&resolved).unwrap_or(resolved);
                        *file_val = serde_yaml::Value::String(abs.to_string_lossy().into_owned());
                        changed = true;
                    }
                }
            }
        }
    }
    if changed {
        serde_yaml::to_string(&doc).unwrap_or_else(|_| text.to_string())
    } else {
        text.to_string()
    }
}

/// Load the chart Save wrote at `chart`, drawing over `data`, the data file its
/// Protocol names — [`Boot::saved_protocol`]'s half that reads the file.
///
/// The same steps a chart spec opened by name takes
/// ([`crate::pipeline::live_spec_sampled`]), with one difference: the base a
/// relative `file:` resolves against is [`saved_chart_base`]'s and not the
/// chart's own folder, which is `panels/`, one below the data file.
fn load_saved_chart(
    chart: &std::path::Path,
    data: &std::path::Path,
    charts: &std::path::Path,
    mode: Mode,
    step_parquets: &[(String, std::path::PathBuf)],
) -> Result<(crate::pipeline::LiveDashboard, Composed, String), String> {
    // The file is read as `parse_spec_path` reads it, but a layout entry that
    // names a chart is replaced by that chart first, so the parser sees one
    // dashboard. The file on disk is not touched.
    let text = std::fs::read_to_string(chart).map_err(|e| format!("Parse error: {e}"))?;
    // A file that is not YAML is refused with the parser's own words, the same as when the chart
    // is opened by name, so the refusal does not depend on which route reached it.
    let resolved = match crate::dashboard_file::resolve(&text, charts) {
        Ok(resolved) => resolved,
        Err(refusal) => {
            brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
                .map_err(|e| format!("Parse error: {e}"))?;
            return Err(format!("Parse error: {refusal}"));
        }
    };
    let mut parsed = brightfield_spec::parse_spec(&resolved.text, brightfield_spec::Format::Yaml)
        .map_err(|e| format!("Parse error: {e}"))?;
    let mut bound_text = resolved.text.clone();
    // A saved dashboard that layers marks from another table of the Protocol
    // reads that table by name without a `data:` path on disk; bind any such
    // table from the Protocol's last run so reopening draws every layer.
    let extra_tables: Vec<String> = crate::protocol_panels::protocol_tables(&resolved.text)
        .into_iter()
        .filter(|name| {
            !parsed
                .spec
                .data
                .keys()
                .any(|k| k.eq_ignore_ascii_case(name))
        })
        .collect();
    if !extra_tables.is_empty() {
        if let Some(proto_dir) = charts.parent() {
            let into = proto_dir
                .join(crate::model_inspector::GRID_DIR)
                .join("chart-rows");
            if std::fs::create_dir_all(&into).is_ok() {
                let bound_tables: Vec<(String, std::path::PathBuf)> =
                    match crate::node_rows::rows_from_run_verbatim(
                        proto_dir,
                        &extra_tables,
                        &into,
                        false,
                    ) {
                        Ok(crate::node_rows::NodeRows::Ready { tables, .. }) => tables,
                        Ok(crate::node_rows::NodeRows::NotReached {
                            tables: missing, ..
                        }) if !step_parquets.is_empty() => {
                            let mut resolved = Vec::new();
                            for name in &extra_tables {
                                if !missing.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                                    let path = into.join(crate::protocol_panels::parquet_name(
                                        &name.to_lowercase(),
                                    ));
                                    if path.is_file() {
                                        resolved.push((name.clone(), path));
                                        continue;
                                    }
                                }
                                if let Some((_, cached)) = step_parquets
                                    .iter()
                                    .find(|(s, p)| s.eq_ignore_ascii_case(name) && p.is_file())
                                {
                                    resolved.push((name.clone(), cached.clone()));
                                }
                            }
                            resolved
                        }
                        _ => Vec::new(),
                    };
                for (name, path) in bound_tables {
                    if let Ok(updated) = crate::draft::with_node_rows(&bound_text, &name, &path) {
                        bound_text = updated;
                    }
                    parsed.spec.data.insert(
                        name,
                        brightfield_spec::ast::DataSource {
                            kind: brightfield_spec::ast::DataSourceKind::File(
                                path.to_string_lossy().into_owned(),
                            ),
                            extras: Default::default(),
                        },
                    );
                }
            }
        }
    }
    parsed.base_dir = chart.parent().map(std::path::Path::to_path_buf);
    let base = saved_chart_base(&parsed.spec, data);
    if let Some(base_dir) = base.as_deref() {
        bound_text = resolve_relative_data_files(&bound_text, base_dir);
    }
    let name = chart.file_name().map_or_else(
        || chart.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    // A chart's marks each query its sources, and so does each frame's row count once it is
    // drawn. Over a view on the file each of those statements reads and parses the file
    // again, so a small file is read once into the session before the first mark runs, as the
    // generated dashboard's is (`crate::data_file`'s module header has the measurement). A copy
    // DuckDB refuses leaves the view, and the chart draws off the file as it did. The count
    // that decides whether a row-level mark is drawn from a sample is a statement per such mark
    // too, so the chart is loaded unsampled and its sample decided once the copies are made.
    let mut loaded =
        crate::pipeline::LiveDashboard::load_parsed_unsampled(parsed, Some(name), base.as_deref())?;
    for (source, e) in loaded.materialise_small_files() {
        eprintln!(
            "warning: {}: drawing from the file directly, because {source} could not be \
             read into memory: {e}",
            chart.display()
        );
    }
    let mut live = loaded.sampled();
    live.set_named_chart_paths(resolved.named_chart_paths);
    let _ = live.set_mode(mode);
    let composed = live.present()?;
    // The command line's copy of the diagnostics the window raises as banners,
    // as the chart route prints them.
    for line in composed.diagnostics.lines() {
        eprintln!("{}: {line}", chart.display());
    }
    Ok((live, composed, bound_text))
}

/// The directory a saved chart's relative `file:` sources resolve against, so
/// the chart draws over the data file its Protocol names — `None` for the
/// working directory.
///
/// Save spells `file:` as the caller spelled the data file: relative to the
/// working directory of that launch, which is neither this launch's nor the
/// chart's own folder. The Protocol is spelled against its own folder
/// (`./name`) and so does not have the problem. The two spellings name one
/// file, so the base is recovered from them: the chart's `file:` is some
/// leading `..` components and then a trailing run of `data`'s own path, and
/// what comes before that run is the directory the chart was written from.
///
/// A leading `..` has to resolve on disk, so the base cannot be the directory
/// the chart was written from — the window that wrote it may have gone, and
/// the path the engine is handed has to pass through directories that exist.
/// It descends instead through the run's own directories, which are the
/// Protocol's ancestors: `../data/x.csv` opened from a sibling of `data` is
/// resolved against `<parent>/data`, whose `..` is `<parent>`.
///
/// `None` is what an absolute `file:` gets — it needs no base — and what a
/// `file:` that is not such a run of `data` gets: a different file altogether,
/// a `..` after a name, or more `..` than the run has directories to descend
/// through. It resolves against the working directory, as it did in the window
/// that wrote it, and a path that does not resolve there is the engine's
/// refusal, reported rather than repaired.
fn saved_chart_base(spec: &brightfield_spec::Spec, data: &std::path::Path) -> Option<PathBuf> {
    use brightfield_spec::ast::DataSourceKind;
    let held: Vec<Component> = data
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    spec.data.values().find_map(|source| {
        let DataSourceKind::File(file) = &source.kind else {
            return None;
        };
        let spelled: Vec<Component> = std::path::Path::new(file)
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect();
        let ups = spelled
            .iter()
            .take_while(|c| matches!(c, Component::ParentDir))
            .count();
        let run = &spelled[ups..];
        if run.is_empty() || !run.iter().all(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
        // The run's last component is the file; the ones before it are the
        // directories a leading `..` can be resolved through.
        if ups > run.len() - 1 {
            return None;
        }
        let before = held.len().checked_sub(run.len())?;
        if held[before..] != *run {
            return None;
        }
        let base: PathBuf = held[..before].iter().chain(&run[..ups]).collect();
        (!base.as_os_str().is_empty()).then_some(base)
    })
}

impl MeridianApp {
    /// Take `boot` — both its documents — into a window that already exists.
    ///
    /// The counterpart of what [`MeridianApp::with_layout`] does while building
    /// one, in the same order and with the same fields — a boot is a document
    /// plus what travels with it, and which of the two constructors receives it
    /// is not the document's business. Keeping the sequence in one place is
    /// what stops a field being added to a boot and wired into only the
    /// constructor whose test happened to be written.
    ///
    /// [`MeridianApp::open_chart`] leads, because it is the different-document
    /// entry: it clears the session, the spec path, the authored record and
    /// everything else that belonged to the outgoing document, so each of them
    /// has to be put back **after** it rather than before.
    pub(super) fn adopt_boot(&mut self, boot: Boot) {
        self.adopt_boot_inner(boot, false);
    }

    /// [`Self::adopt_boot`] for an in-place reload of the open document:
    /// preserves the reader's canvas view (when still viewable), navigator
    /// spine width, and rail collapse state instead of snapping back to
    /// fresh-open defaults.
    pub(super) fn adopt_boot_reloading(&mut self, boot: Boot) {
        self.adopt_boot_inner(boot, true);
    }

    fn adopt_boot_inner(&mut self, mut boot: Boot, preserve_chrome: bool) {
        self.landing = None;
        self.landing_reload = None;
        // What arrives is not the restricted Protocol; `open_restricted` marks it again after.
        self.restricted = None;
        if let Some(id) = boot.opened_id.clone() {
            self.restore_grid_view(&id);
        } else {
            self.reset_grid_view();
        }
        let open_panel = boot.open_panel;
        self.queue_open_later(boot.open_later.take());
        self.own_protocol = None;
        self.empty_protocol = None;
        self.browser_requested = false;
        // The rows copied for a table of the document that is going, replaced
        // by any copies carried by the arriving boot.
        self.run_table_copy = boot.run_table_copy;
        // The sources browser adds to the Protocol it was opened over, which is going: an add
        // that gave an empty Protocol its first source, or an open of another, closes it.
        if matches!(
            self.overlay,
            Some(Overlay::SourcesBrowser(_) | Overlay::OrganiseJoins(_))
        ) {
            self.overlay = None;
        }
        self.tiles = panel_tiles_of(boot.panels, boot.panels_problem);
        self.panel_before_grid = None;
        self.opening_surface = boot.opening;
        if !preserve_chrome
            && (self.opening_surface == OpeningSurface::AuthoredDashboard || self.tiles.is_some())
        {
            self.graph_reached_from = None;
            self.canvas_holds = CanvasHolds::Chart;
        }
        // The model pane belongs to the own-files Protocol it was opened for, and a different
        // document is arriving. `open_model_pane` and `open_model_in_grid` put it back after.
        self.model = None;
        self.open_chart(boot.composed);
        if let Some(live) = boot.live {
            self.charts.doc.attach_live(live);
        }
        // Where the editor pane opens the document — for a generated dashboard,
        // the scratch file holding the bytes that composed it. The same field a
        // dashboard composed from a spec someone wrote carries, so the pane
        // needs no arm of its own for a dashboard nobody wrote.
        self.charts.doc.spec_path = boot.spec_path;
        self.charts.doc.drawn_over = boot.drawn_over;
        self.charts.doc.wire_watch();
        if let Some(authored) = boot.authored {
            self.charts.doc.set_authored(authored);
        }
        self.charts.doc.set_stacked_tiles(boot.stacked_tiles);
        // …and the other document, which is what fills the navigator, Steps
        // and inspector rails. It goes with the chart half rather than
        // separately: they are two readings of one file, and a window holding
        // one file's chart beside another file's Protocol is a state nothing
        // downstream is written for.
        if preserve_chrome {
            self.protocol.doc.open_for_reload(boot.protocol, false);
        } else {
            self.protocol.doc.open(boot.protocol);
        }
        // Drop cached preview Parquets belonging to any previous Protocol
        // folder while keeping snapshots for the folder being reloaded (and
        // attaching their temp-folder handles and profiles to the new chart).
        let arriving_dir = self.held_protocol_dir();
        self.recorded_step_parquets.retain(|entry| {
            arriving_dir
                .as_deref()
                .is_some_and(|dir| super::node_move::same_protocol_dir(&entry.dir, dir))
        });
        if let Some(dir) = arriving_dir.as_deref() {
            self.attach_recorded_step_parquets(dir);
        }
        if !preserve_chrome {
            self.casual_file_drop = self.opening_surface == OpeningSurface::RawSingleFile
                && self.protocol.doc.model.source().is_some_and(|source| {
                    !crate::one_step::OneStepProtocol::manifest_path_in(&source.dir).is_file()
                });
        }
        // …and the files its remote sources were fetched into, for the life of
        // the document that reads them — see [`Boot::fetched`].
        self.remote_files = boot.fetched;
        // `documents_changed` reads the Protocol's sheet and the chart
        // document's composed size for the rails' default — both are set
        // above — so it runs before `wire_columns` rather than after: a
        // later default that read a wired column would want the order
        // reversed, and that is the cost if this placement turns out wrong.
        if preserve_chrome {
            self.documents_changed_reloading();
        } else {
            self.documents_changed();
        }
        self.wire_chart_columns();
        if let Some(index) = open_panel {
            self.open_panel_with_grid_sync(index);
            if !preserve_chrome {
                self.apply_rail_defaults();
            }
        }
    }
}

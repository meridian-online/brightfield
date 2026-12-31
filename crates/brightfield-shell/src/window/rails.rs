//! The navigator rail, the inspector rail and the console: their widths and
//! collapse, what a rail's strip drew and where, the inspector's sections
//! and what its Operation and Step sections are handed, and the extents the
//! arrangement declares for a rail.

use std::path::PathBuf;

use brightfield_workbench::arrangement::{Occupant, Region, RegionId};
use brightfield_workbench::{arrangement, chrome, ItemId, PaneChrome, PaneKey};
use egui::containers::Panel;
use meridian_design::spacing;

use crate::app::CONTROLS;
use crate::protocol::{INSPECTOR as PROTOCOL_INSPECTOR, OUTLINE};

use super::canvas_panes::{PaneChromeContext, PaneContext};
use super::{panel_id, ChartView, MeridianApp, ProtocolView, INSPECTOR_TOGGLE, TOGGLE_CONSOLE};

/// How [`MeridianApp::apply_rail_defaults_inner`] updates rails and spine width.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RailDefaultsMode {
    /// Fresh document open: reset spine width and apply all rail defaults.
    FreshDocument,
    /// Protocol gained a step (Save or kept typed SQL): keep the reader's
    /// spine width, and open the ledger only when the user did not close it.
    ProtocolGrowth,
    /// View switch within the same document (such as panel gallery <-> tile or
    /// panel <-> Grid): keep the reader's spine width and never auto-reopen a
    /// collapsed console.
    WithinDocument,
}

/// Last observed stat of the open Protocol's `arcform.yaml`, used to notice
/// external edits on disk and bump `step_values_revision`.
#[derive(PartialEq, Eq)]
pub(super) struct ManifestMark {
    path: PathBuf,
    stat: Option<(Option<std::time::SystemTime>, u64)>,
}

impl ManifestMark {
    pub(super) fn of(path: &std::path::Path) -> Self {
        let stat = std::fs::metadata(path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        Self {
            path: path.to_path_buf(),
            stat,
        }
    }
}

/// How the right rail stood before an ask opened it: an operation's field or
/// form on the Operation section, or Retype's picker on the Column section.
/// Written by the first ask alone, so an ask begun during another puts the
/// rail back as the reader left it, not as the first ask did.
#[derive(Clone, Debug)]
pub(super) struct RailBeforeAsk {
    /// Whether it was collapsed.
    collapsed: bool,
    /// Which of its tabs it showed.
    tab: super::RightRailTab,
    /// Each section an ask opened, and whether the reader had set it open or
    /// closed, or left it at its default.
    sections: Vec<(crate::inspector::Section, Option<bool>)>,
    /// The document the ask was made on, by [`MeridianApp::ask_document`]:
    /// another document drops the record.
    document: AskDocument,
}

/// Which document an ask was made on: the folder its Protocol was read
/// from, the data file it loads, and the Protocol's name, each where it has
/// one. Two copies of a Protocol differ by their folders, and two Protocols
/// of one name with no data file do too. The same document adopted again, as
/// rows opened again after a retype are, keeps the key.
pub(super) type AskDocument = (
    Option<std::path::PathBuf>,
    Option<std::path::PathBuf>,
    String,
);

/// The pane of the console a tab's verb opens it on, for each of the console's
/// tabs that has a verb. The Editor has none: it is the chart's, opened where
/// the chart is.
pub(super) fn console_tab_of(verb: &str) -> Option<ItemId> {
    match verb {
        "open-run-log" => Some(crate::protocol::LOG),
        "open-run-quality" => Some(crate::protocol::QUALITY),
        "open-chart-versions" => Some(crate::versions::VERSIONS),
        "open-protocol-tests" => Some(crate::protocol::TESTS),
        _ => None,
    }
}

/// Build the left `Panel` for the navigator rail at `width`, with a distinct
/// panel id per width so `List` and `Graph` each keep their dragged extent.
pub(super) fn navigator_panel(navigator: &Region, width: crate::spine::SpineWidth) -> Panel {
    navigator_panel_sized(navigator, width).show_separator_line(false)
}

/// The navigator rail's panel on the front door. At list width it has an id
/// and a default of its own ([`super::front_door::DOOR_NAVIGATOR_WIDTH`]): the
/// door's rail gives width to the door's row of cards, and a width dragged
/// over a document is not narrowed by a visit to the door.
pub(super) fn door_navigator_panel(navigator: &Region, width: crate::spine::SpineWidth) -> Panel {
    match width {
        crate::spine::SpineWidth::List => Panel::left(panel_id(navigator, "door"))
            .default_size(super::front_door::DOOR_NAVIGATOR_WIDTH.max(rail_min(navigator)))
            .min_size(rail_min(navigator))
            .resizable(true)
            .show_separator_line(false),
        crate::spine::SpineWidth::Thin | crate::spine::SpineWidth::Graph => {
            navigator_panel(navigator, width)
        }
    }
}

/// [`navigator_panel`]'s panel, by its id and size alone.
fn navigator_panel_sized(navigator: &Region, width: crate::spine::SpineWidth) -> Panel {
    match width {
        crate::spine::SpineWidth::Thin => Panel::left(panel_id(navigator, width.panel_state()))
            .resizable(false)
            .exact_size(rail_collapsed(navigator)),
        crate::spine::SpineWidth::List => Panel::left(panel_id(navigator, width.panel_state()))
            .default_size(rail_default(navigator))
            .min_size(rail_min(navigator))
            .resizable(true),
        crate::spine::SpineWidth::Graph => Panel::left(panel_id(navigator, width.panel_state()))
            .default_size(arrangement::NAVIGATOR_GRAPH_WIDTH)
            .min_size(rail_min(navigator))
            .resizable(true),
    }
}

/// The frame a rail's panel is drawn in.
///
/// Open, it is the region's declared frame with the margin its sheet leaves:
/// half the gap towards a neighbour, and the whole gap on a side `at` names as
/// the window's own edge. Collapsed, a side rail is its stub or its thin
/// column of step marks, drawn straight on the window's frame, so it takes the
/// frame tone with no margin.
pub(super) fn rail_frame_at(
    region: &Region,
    collapsed: bool,
    at: chrome::WindowSides,
    mode: crate::design::Mode,
) -> egui::Frame {
    if collapsed {
        chrome::ground_frame(mode)
    } else {
        chrome::region_frame(region.frame, mode).inner_margin(chrome::sheet_margin(at))
    }
}

/// What a rail opens at.
///
/// # Panics
///
/// If the region is not a rail — as [`super::band_extent`].
pub(super) fn rail_default(region: &Region) -> f32 {
    match region.extent {
        arrangement::Extent::Rail { default, .. } => default,
        other => panic!("{} is drawn as a rail but declared {other:?}", region.id),
    }
}

/// What a rail refuses to narrow past.
///
/// # Panics
///
/// If the region is not a rail — as [`super::band_extent`].
pub(super) fn rail_min(region: &Region) -> f32 {
    match region.extent {
        arrangement::Extent::Rail { min, .. } => min,
        other => panic!("{} is drawn as a rail but declared {other:?}", region.id),
    }
}

/// What a rail takes while it is collapsed.
///
/// # Panics
///
/// If the region declares no collapsed extent — as [`super::band_extent`]. The draw
/// path reaches this for a region the arrangement says can collapse, so a
/// `None` here is the declaration and the draw path disagreeing about which
/// regions those are.
pub(super) fn rail_collapsed(region: &Region) -> f32 {
    region.collapsed_extent().unwrap_or_else(|| {
        panic!(
            "{} is drawn collapsed but declares no collapsed extent",
            region.id
        )
    })
}

/// A rail's collapse control as its strip draws it: the caret
/// [`collapse_caret`] points, and the words [`collapse_hint`] offers on hover.
pub(super) fn rail_collapse(
    region: &arrangement::Region,
    collapsed: bool,
) -> chrome::Collapse<'static> {
    chrome::Collapse::caret(
        collapse_caret(region.edge, collapsed),
        collapse_hint(region.id, collapsed),
    )
}

/// What hovering each collapsible rail's caret says, open and collapsed — the
/// verb the click takes, and the rail it takes it on.
///
/// The caret draws no words, so these are the whole of the control's name,
/// and the rail's own id is the key rather than its edge: two rails on one
/// edge would otherwise say the same thing.
const COLLAPSE_HINTS: [(arrangement::RegionId, &str, &str); 3] = [
    (
        arrangement::NAVIGATOR_RAIL,
        "Hide the navigator",
        "Show the navigator",
    ),
    (
        arrangement::INSPECTOR_RAIL,
        "Hide the inspector",
        "Show the inspector",
    ),
    (
        arrangement::LEDGER_RAIL,
        super::status::CLOSE_CONSOLE_CONTROL_NAME,
        super::status::OPEN_CONSOLE_CONTROL_NAME,
    ),
];

/// [`COLLAPSE_HINTS`]' words for `rail` in its `collapsed` state — empty for
/// a rail the table does not name, which the named-controls test reads as a
/// control with no name rather than this function guessing one.
fn collapse_hint(rail: arrangement::RegionId, collapsed: bool) -> &'static str {
    COLLAPSE_HINTS
        .iter()
        .find(|(id, _, _)| *id == rail)
        .map_or("", |(_, open, shut)| if collapsed { shut } else { open })
}

/// Which way a rail's collapse control points: the direction the rail moves
/// when it is clicked, so an open rail's caret points at the edge it folds
/// into and a collapsed one's points back at the room it would take.
///
/// # Panics
///
/// If the region takes no edge. A region that is the remainder has no
/// direction to fold in, and the arrangement's audit refuses a collapsed
/// extent on one — `the_audit_refuses_a_collapsed_extent_on_something_that_is_not_a_rail`.
const fn collapse_caret(edge: arrangement::Edge, collapsed: bool) -> chrome::Caret {
    match (edge, collapsed) {
        (arrangement::Edge::Left, false) | (arrangement::Edge::Right, true) => chrome::Caret::Left,
        (arrangement::Edge::Left, true) | (arrangement::Edge::Right, false) => chrome::Caret::Right,
        (arrangement::Edge::Top, false) | (arrangement::Edge::Bottom, true) => chrome::Caret::Up,
        (arrangement::Edge::Top, true) | (arrangement::Edge::Bottom, false) => chrome::Caret::Down,
        (arrangement::Edge::Centre, _) => {
            panic!("a region with no edge has no direction to fold in")
        }
    }
}

/// The panes a rail was declared to hold.
///
/// # Panics
///
/// If the region holds something other than panes — as [`super::band_extent`].
pub(super) fn region_panes(region: &Region) -> &'static [ItemId] {
    match region.occupant {
        Occupant::Panes(panes) => panes,
        other => panic!("{} is drawn as a rail but declared {other:?}", region.id),
    }
}

/// The two documents the inspector's sections draw from.
pub(super) struct InspectorDocs<'a> {
    pub(super) protocol: &'a mut ProtocolView,
    pub(super) charts: &'a mut ChartView,
}

/// Draw the one inspector into `body`: each of `sections`, stacked, with the
/// design system's section header over the body of the pane that describes
/// it.
///
/// A section's body is the pane that drew it when the rail held three panes,
/// drawn without its frame: Operation is the operation panel, Column, Reads
/// and Parameters the chart's inspector, told which it draws through
/// [`crate::inspector::SectionHandle`], and Step the operator's facts. Each open
/// body scrolls within the room the headers below it leave, so those headers
/// stay in the rail where a click can reach them.
pub(super) fn draw_inspector_sections(
    ui: &mut egui::Ui,
    body: egui::Rect,
    sections: &[(crate::inspector::Section, bool)],
    docs: InspectorDocs<'_>,
    context: PaneChromeContext<'_>,
) -> SectionsAnswer {
    use crate::inspector::Section;
    let InspectorDocs { protocol, charts } = docs;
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
    // One pane's frame round the whole stack, with no header band: the rail's
    // strip names it, and the frame is the raised surface every pane stands
    // on, as the spine's does across the window.
    let mut outer = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    outer.shrink_clip_rect(body);
    let subject = brightfield_workbench::Subject::new(
        super::explorer_rail::DETAILS_TAB,
        brightfield_workbench::Icon("info-panel"),
        brightfield_keys::BindingContext::Workspace,
    );
    let mut column = chrome::pane_frame(&mut outer, &subject, false, mode);
    let body = column.max_rect();
    let mut toggled = None;
    let mut param_edit = None;
    // What one closed section below takes: its header and the gap the column
    // leaves before it. An open one also keeps its body's inset above and
    // below, however little room its body is left.
    let header_step = meridian_design::control::CHROME_MD + column.spacing().item_spacing.y;
    let body_inset = spacing::SPACE_2 + spacing::SPACE_5;
    charts.inspector_sections.begin();
    for (index, (section, open)) in sections.iter().enumerate() {
        let headers_below: f32 = sections[index + 1..]
            .iter()
            .map(|(_, open)| header_step + if *open { body_inset } else { 0.0 })
            .sum();
        let header = meridian_egui::Section::new(section.title(), *open);
        charts.inspector_sections.drawing(Some(*section));
        let drawn = meridian_egui::section(&mut column, header, |ui| {
            // The body scrolls within the room the headers below leave
            // it, so a tall body cannot push them out of the rail.
            let mut room =
                (body.bottom() - headers_below - spacing::SPACE_5 - ui.cursor().min.y).max(0.0);
            // A long list of parameters leaves half the room to an open Step.
            if *section == Section::RunParameters
                && sections[index + 1..].iter().any(|(_, open)| *open)
            {
                room /= 2.0;
            }
            // A click on a chart also picks the column it draws, so what the
            // chart could become leaves half the room to that column.
            if *section == Section::Change
                && sections[index + 1..].contains(&(Section::Column, true))
            {
                room /= 2.0;
            }
            // The Change section keeps its search box above its own scroll.
            if *section == Section::Change {
                if let Some(change) = charts.change.as_mut() {
                    change.show(ui, room, mode, charts.doc.canvas_host());
                }
                return;
            }
            // While the body scrolls its bar keeps its own strip, so it never
            // covers the right-hand ends of a row; the body's own widgets keep
            // the window's floating bars.
            let content_scroll = ui.spacing().scroll;
            ui.spacing_mut().scroll = section_scroll_style(content_scroll);
            egui::ScrollArea::vertical()
                .id_salt(("inspector-section", *section))
                .max_height(room)
                // egui keeps a scroll area at least 64 tall by default,
                // which a body given less room would push the headers
                // below it out of the rail with.
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().scroll = content_scroll;
                    if *section == Section::RunParameters {
                        param_edit = crate::run_params::draw(ui, &protocol.doc.run_params, mode);
                        return;
                    }
                    let item = match section {
                        Section::Operation => crate::operation_panel::OPERATION,
                        Section::Step => PROTOCOL_INSPECTOR,
                        _ => CONTROLS,
                    };
                    let key = PaneKey::new(item);
                    let Some(tile) = ws.tile_of(key) else {
                        return;
                    };
                    if *section == Section::Step {
                        PaneChrome::new(
                            &mut protocol.doc,
                            &mut protocol.items,
                            mode,
                            focused,
                            headed,
                            requests,
                            affordances,
                        )
                        .body_ui(ui, tile, key);
                    } else {
                        PaneChrome::new(
                            &mut charts.doc,
                            &mut charts.items,
                            mode,
                            focused,
                            headed,
                            requests,
                            affordances,
                        )
                        .body_ui(ui, tile, key);
                    }
                });
            ui.spacing_mut().scroll = content_scroll;
        });
        if drawn.response.rect.is_positive() {
            charts.doc.controls.push(chrome::NamedControl::labelled(
                drawn.response.rect,
                section.title(),
            ));
        }
        if drawn.toggled {
            toggled = Some(*section);
        }
    }
    charts.inspector_sections.drawing(None);
    SectionsAnswer {
        toggled,
        param_edit,
    }
}

/// What a reader did in the inspector's sections this frame.
#[derive(Default)]
pub(super) struct SectionsAnswer {
    /// The section whose header was clicked, for the caller to flip.
    pub(super) toggled: Option<crate::inspector::Section>,
    /// The Run parameters field that was typed in.
    pub(super) param_edit: Option<crate::run_params::ParamEdit>,
}

/// The scroll style an inspector section's body scrolls with: `content`'s
/// bar, which still fades in over the body's right edge, but which takes the
/// width of its widest, hovered bar and the gap inside it from the body while
/// the body scrolls. With egui's floating bar taking no width, a body that
/// overflowed a narrow rail drew its rows' right-hand ends under the bar.
fn section_scroll_style(content: egui::style::ScrollStyle) -> egui::style::ScrollStyle {
    egui::style::ScrollStyle {
        floating_allocated_width: content.bar_width + content.bar_inner_margin,
        ..content
    }
}

/// The words a rail's selector strip offers its panes under — each pane's own
/// [`brightfield_workbench::Subject`] title, so the strip and the pane cannot say different things
/// about the same pane.
pub(super) fn pane_labels(labels: &[String]) -> Vec<&str> {
    labels.iter().map(String::as_str).collect()
}

impl MeridianApp {
    /// Whether this window's ledger rail **opens put away**.
    ///
    /// A Protocol of one step, which is what a data file opens as: the rail's
    /// declared 180 points would hold a list of one row, so the rail reads as
    /// ceremony under the data rather than as the spine. Put away, it draws
    /// nothing, and the status band's run status is the way back in one
    /// click.
    ///
    /// A property of the document, so it is re-derived when a document is
    /// adopted rather than decided once at construction: opening a Protocol of
    /// several steps into this window gives that Protocol its rail back.
    pub(super) fn ledger_opens_collapsed(&self) -> bool {
        self.protocol.doc.model.sheet().len() == 1
    }

    /// Whether this window opened a raw single data file with no saved or
    /// authored chart and no user-recorded transformation steps, which starts
    /// on the calm two-surface Grid layout.
    pub(super) fn opens_as_raw_single_file(&self) -> bool {
        let has_recorded_steps = self
            .protocol
            .doc
            .model
            .generated()
            .is_some_and(super::boot::has_recorded_work);
        let multi_step_protocol = self.protocol.doc.model.generated().is_none()
            && self.protocol.doc.model.sheet().len() > 1;
        self.opening_surface == super::OpeningSurface::RawSingleFile
            && !has_recorded_steps
            && !multi_step_protocol
    }

    /// Whether this window holds an authored or saved Protocol dashboard,
    /// chart, or open panel tile.
    pub(super) fn opens_as_authored_dashboard(&self) -> bool {
        self.opening_surface == super::OpeningSurface::AuthoredDashboard
            || self.charts.doc.drawn_over.is_some()
            || self
                .tiles
                .as_ref()
                .is_some_and(|tiles| tiles.selected().is_some())
    }

    /// Whether the document this window holds opens with the canvas split open
    /// by default.
    ///
    /// Standalone charts, bundled gallery starts, open panel tiles, authored
    /// dashboards (`dashboards/*.yaml`), and saved charts (`charts/*.yaml`)
    /// open full-width (`false`) so visual artefacts claim the full centre
    /// canvas until Split (`⌘\`) is asked for. Raw single-file drops keep
    /// `true` so switching to the generated auto-chart pairs it with rows.
    pub(super) fn default_split_open(&self) -> bool {
        !self.is_standalone_chart() && !self.opens_as_authored_dashboard()
    }

    /// Put the navigator, ledger, and inspector rails at the defaults for the
    /// document this window is now holding, and reset the inspector's sections.
    pub(super) fn apply_rail_defaults(&mut self) {
        self.apply_rail_defaults_inner(RailDefaultsMode::FreshDocument);
    }

    /// Re-apply ledger and inspector rail defaults after the current Protocol
    /// gains a step (Save or kept typed SQL), leaving the navigator spine at
    /// whatever width the reader currently has open and never reopening a
    /// `Run log` drawer the user explicitly closed.
    pub(super) fn apply_rail_defaults_for_growth(&mut self) {
        self.apply_rail_defaults_inner(RailDefaultsMode::ProtocolGrowth);
    }

    /// Re-apply inspector defaults for a view switch within the already-open
    /// document (such as panel gallery <-> tile or panel <-> Grid), keeping
    /// the navigator spine width and never auto-reopening a collapsed
    /// `Run log` drawer.
    pub(super) fn apply_rail_defaults_within(&mut self) {
        self.apply_rail_defaults_inner(RailDefaultsMode::WithinDocument);
    }

    fn apply_rail_defaults_inner(&mut self, mode: RailDefaultsMode) {
        let reset_spine = mode == RailDefaultsMode::FreshDocument;
        let within_doc = mode == RailDefaultsMode::WithinDocument;
        let never_reopen_ledger = within_doc || self.ledger_closed_by_user;
        self.inspector_open.clear();
        // **A Protocol's panel tiles overview takes the window's width.** The
        // ledger and inspector have nothing to say about the tile gallery, and
        // the navigator starts thin so two tiles stand side by side at the
        // default window size.
        if self
            .tiles
            .as_ref()
            .is_some_and(|tiles| tiles.selected().is_none())
        {
            self.collapsed.insert(arrangement::LEDGER_RAIL);
            self.collapsed.insert(arrangement::INSPECTOR_RAIL);
            if reset_spine {
                self.set_spine_width(crate::spine::SpineWidth::Thin);
                self.rails_shut_for_tiles = true;
            }
            return;
        }
        // **Raw single-file drop:** calm two-surface Screen 1 with thin spine,
        // collapsed console, and open right rail beside the compact Data Grid.
        if self.opens_as_raw_single_file() {
            if !within_doc {
                self.collapsed.insert(arrangement::LEDGER_RAIL);
            }
            self.collapsed.remove(&arrangement::INSPECTOR_RAIL);
            if reset_spine {
                self.set_spine_width(crate::spine::SpineWidth::Thin);
                self.rails_shut_for_tiles = true;
            }
            return;
        }
        // **Authored or saved Protocol dashboard/panel:** keep the authored
        // workflow visible in the List spine with calm chrome (collapsed
        // console, and collapsed right rail on pure dashboards).
        if self.opens_as_authored_dashboard() {
            if !within_doc {
                self.collapsed.insert(arrangement::LEDGER_RAIL);
            }
            if matches!(
                self.canvas_holds,
                super::CanvasHolds::View {
                    view: crate::protocol::NodeView::Grid,
                    ..
                }
            ) {
                self.collapsed.remove(&arrangement::INSPECTOR_RAIL);
            } else {
                self.collapsed.insert(arrangement::INSPECTOR_RAIL);
            }
            if reset_spine && self.rails_shut_for_tiles {
                self.set_spine_width(self.spine_open_width);
                self.rails_shut_for_tiles = false;
            }
            return;
        }
        if self.ledger_opens_collapsed() {
            if !within_doc {
                self.collapsed.insert(arrangement::LEDGER_RAIL);
            }
            self.collapsed.insert(arrangement::INSPECTOR_RAIL);
        } else {
            if !never_reopen_ledger {
                self.collapsed.remove(&arrangement::LEDGER_RAIL);
            }
            self.collapsed.remove(&arrangement::INSPECTOR_RAIL);
        }
        if reset_spine && self.rails_shut_for_tiles {
            self.set_spine_width(self.spine_open_width);
            self.rails_shut_for_tiles = false;
        }
    }

    /// Whether rail `id` is put away right now — drawing its strip rather than
    /// the room its [`Extent::Rail`] default names.
    ///
    /// **Asked rather than assumed**, which is what this exists for. A rail's
    /// state used to be the arrangement's default until something moved it, so
    /// a freshly booted window was a window with every rail open and a test
    /// could compare a drawn extent against the declaration and stop there.
    /// `apply_rail_defaults` ended that: the ledger and inspector rails open
    /// closed on a Protocol of one step, which is what a data file opens as,
    /// so *the default* is now a property of the document. The first window in
    /// the corpus with one step failed `every_regions_drawn_extent_is_the_one_it_declares`
    /// at 56pt against 180pt — a correct rail, measured against the wrong one
    /// of its two declared extents.
    ///
    /// [`Extent::Rail`]: brightfield_workbench::arrangement::Extent::Rail
    #[must_use]
    pub fn rail_is_collapsed(&self, id: RegionId) -> bool {
        self.collapsed.contains(&id)
    }

    /// The navigator spine's current width: Thin, List, or Graph.
    #[must_use]
    pub fn spine_width(&self) -> crate::spine::SpineWidth {
        self.spine_width
    }

    /// The step marks drawn in the navigator's Thin width on the last frame.
    #[must_use]
    pub fn thin_marks(&self) -> &[crate::protocol::ThinMarkDrawn] {
        &self.protocol.doc.thin_marks
    }

    /// The node cards drawn in the navigator's Graph width on the last frame.
    #[must_use]
    pub fn rail_graph_nodes(&self) -> &[crate::protocol::RailGraphNodeDrawn] {
        &self.protocol.doc.rail_graph_nodes
    }

    /// The collapsed plumbing drawer footer strips drawn in the navigator's
    /// Graph width on the last frame.
    #[must_use]
    pub fn rail_graph_drawers(&self) -> &[crate::protocol::CanvasDrawerDrawn] {
        &self.protocol.doc.rail_graph_drawers
    }

    /// Where the rail DAG image landed on screen on the last frame.
    #[must_use]
    pub fn rail_graph_rect(&self) -> Option<egui::Rect> {
        self.protocol.doc.rail_graph_rect
    }

    /// Drawn rect and summary text of the pending-draft strip beneath the rail
    /// DAG in Graph width on the last frame, if any.
    #[must_use]
    pub fn graph_pending_strip(&self) -> Option<&(egui::Rect, String)> {
        self.protocol.doc.graph_pending_strip.as_ref()
    }

    /// The texture id presented into the rail DAG's canvas slot, if any.
    #[must_use]
    pub fn rail_graph_texture(&self) -> Option<egui::TextureId> {
        self.protocol.doc.rail_graph_texture()
    }

    /// Put the navigator rail at `width`, keeping `self.collapsed` and the
    /// rail DAG cache in sync.
    pub(super) fn set_spine_width(&mut self, width: crate::spine::SpineWidth) {
        if self.spine_width == crate::spine::SpineWidth::Graph
            && width != crate::spine::SpineWidth::Graph
        {
            self.protocol.doc.invalidate_rail_graph();
        }
        self.spine_width = width;
        match width {
            crate::spine::SpineWidth::Thin => {
                self.collapsed.insert(arrangement::NAVIGATOR_RAIL);
            }
            crate::spine::SpineWidth::List | crate::spine::SpineWidth::Graph => {
                self.spine_open_width = width;
                self.collapsed.remove(&arrangement::NAVIGATOR_RAIL);
            }
        }
    }

    /// Toggle a rail's collapsed state, keeping the navigator's `SpineWidth` in
    /// sync when the rail is the navigator.
    pub(super) fn toggle_rail_collapsed(&mut self, id: RegionId) {
        if id == arrangement::NAVIGATOR_RAIL {
            self.rails_shut_for_tiles = false;
            if self.spine_width == crate::spine::SpineWidth::Thin {
                self.set_spine_width(self.spine_open_width);
            } else {
                self.set_spine_width(crate::spine::SpineWidth::Thin);
            }
        } else if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
            if id == arrangement::LEDGER_RAIL {
                self.ledger_closed_by_user = true;
                self.ledger_opened_by_user = false;
            }
        } else if id == arrangement::LEDGER_RAIL {
            self.ledger_closed_by_user = false;
            self.ledger_opened_by_user = true;
        }
    }

    /// Cycle the navigator spine through `Thin -> List -> Graph -> Thin`.
    pub(super) fn cycle_spine_width(&mut self, ctx: &egui::Context) {
        self.rails_shut_for_tiles = false;
        let next = self.spine_width.next();
        self.set_spine_width(next);
        ctx.request_repaint();
    }

    /// Where the collapse control of rail `id` drew in the last frame this
    /// window drew, or `None` on a frame that rail did not draw one.
    ///
    /// The gesture that puts a rail away and brings it back, at the place a
    /// pointer would find it — recorded and read back for the reason
    /// [`MeridianApp::home_rect`] is.
    #[must_use]
    pub fn rail_collapse_rect(&self, id: RegionId) -> Option<egui::Rect> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.control)
    }

    /// Where the trailing summary of rail `id`'s strip drew in the last frame
    /// this window drew, or `None` on a frame that strip was given no summary.
    ///
    /// Recorded and read back for the reason [`Self::rail_collapse_rect`] is:
    /// whether a line of chrome reached the screen, and where, is a fact about
    /// a frame, and a test that read it off the document the line is derived
    /// from would be asserting the derivation against itself.
    #[must_use]
    pub fn rail_summary_rect(&self, id: RegionId) -> Option<egui::Rect> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.summary)
    }

    /// Where the keycap of rail `id`'s strip drew in the last frame this
    /// window drew, or `None` on a frame that strip was given no keycap. No
    /// rail's strip is given one: the console's key is named on the hover of
    /// the control that closes it.
    #[must_use]
    pub fn rail_keycap_rect(&self, id: RegionId) -> Option<egui::Rect> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.keycap)
    }

    /// Where the trailing action of rail `id`'s strip drew in the last frame
    /// this window drew, or `None` on a frame that strip was given no action. The
    /// ledger's strip has none since Run moved to the title band
    /// (`the_housing_file_offers_run_in_the_title_band`).
    ///
    /// Recorded and read back for the reason [`Self::rail_summary_rect`] is.
    #[must_use]
    pub fn rail_action_rect(&self, id: RegionId) -> Option<egui::Rect> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.action)
    }

    /// Where the `index`-th name in rail `id`'s strip drew in the last frame,
    /// or `None` where that rail drew no such name.
    #[must_use]
    pub fn rail_name_rect(&self, id: RegionId, index: usize) -> Option<egui::Rect> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.names.get(index).copied())
    }

    /// The `Subject` title of the pane rail `id` is **showing** — the item at
    /// the rail's live index, named by its own document.
    ///
    /// The test hook for *which pane did the rail open on*, which the frame's
    /// galleys cannot answer on their own: a rail draws every one of its
    /// panes' names in its strip, and the pane's own header band is suppressed
    /// under that strip, so the words on the screen say which panes the rail
    /// HAS and not which one is under them. Read through the same private
    /// `pane_title_of` the strip reads, so a pane renamed in its registry
    /// moves this and the strip together.
    ///
    /// `None` for a region that is not a rail of panes.
    #[must_use]
    pub fn rail_pane_title(&self, id: RegionId) -> Option<String> {
        let region = arrangement::default_arrangement().region(id)?;
        let Occupant::Panes(items) = region.occupant else {
            return None;
        };
        if id == arrangement::INSPECTOR_RAIL && self.explorer.tab == super::RightRailTab::Columns {
            return Some(super::COLUMNS_TAB.to_owned());
        }
        let index = match id {
            arrangement::LEDGER_RAIL => self.ledger_panel,
            _ => 0,
        };
        items
            .get(index.min(items.len().saturating_sub(1)))
            .map(|item| self.pane_title_of(*item))
    }

    /// Where a collapsed rail `id`'s stub drew its rotated label in the last
    /// frame, or `None` on a frame that stub drew no label.
    ///
    /// The **visual** bounding rect, read straight off
    /// [`chrome::StripDrawn::stub_label`] — see its own doc for why a reader
    /// of a rotated galley wants this rather than `region_rect` or
    /// `rail_collapse_rect`.
    #[must_use]
    pub fn rail_stub_label_rect(&self, id: RegionId) -> Option<egui::Rect> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.stub_label)
    }

    /// Where a collapsed rail `id`'s stub drew its selection dot in the last
    /// frame, or `None` on a stub whose frame drew no dot.
    #[must_use]
    pub fn rail_stub_dot(&self, id: RegionId) -> Option<egui::Pos2> {
        self.strips
            .iter()
            .find(|(r, _)| *r == id)
            .and_then(|(_, strip)| strip.stub_dot)
    }

    /// Put the console away once a run has finished well, where it stands on the Run log only
    /// because the document opened with it: what the run changed is on the canvas, and the log is
    /// a click away on the run status. A console the user opened, or one on another tab, stays.
    pub(super) fn put_the_log_away(&mut self) {
        let on_the_log = region_panes(
            arrangement::default_arrangement().expect_region(arrangement::LEDGER_RAIL),
        )
        .get(self.ledger_panel)
            == Some(&crate::protocol::LOG);
        if on_the_log && !self.ledger_opened_by_user {
            self.collapsed.insert(arrangement::LEDGER_RAIL);
        }
    }

    /// Open the ledger rail on `pane`, one of the panes the arrangement declares in it.
    pub(super) fn open_ledger_on(&mut self, pane: ItemId) {
        if let Some(index) =
            region_panes(arrangement::default_arrangement().expect_region(arrangement::LEDGER_RAIL))
                .iter()
                .position(|item| *item == pane)
        {
            self.ledger_panel = index;
            self.collapsed.remove(&arrangement::LEDGER_RAIL);
            self.ledger_closed_by_user = false;
            self.ledger_opened_by_user = true;
        }
    }

    /// **Open the Inspector rail on its Operation section**, remembering how
    /// the rail stood so Esc, or keeping or dropping the operation, can put it
    /// back. The section is drawn at the top of the rail's Inspector tab while
    /// an operation is in hand.
    pub(super) fn open_operation_section(&mut self) {
        self.open_rail_for_ask(crate::inspector::Section::Operation);
    }

    /// Open the rail on its Inspector tab with `section` open, for an ask,
    /// remembering how it stood unless an earlier ask already has.
    pub(super) fn open_rail_for_ask(&mut self, section: crate::inspector::Section) {
        let collapsed = self.collapsed.remove(&arrangement::INSPECTOR_RAIL);
        let tab = std::mem::replace(&mut self.explorer.tab, super::RightRailTab::Inspector);
        let was = self.inspector_open.insert(section, true);
        let document = self.ask_document();
        let held = self.rail_before_ask.get_or_insert_with(|| RailBeforeAsk {
            collapsed,
            tab,
            sections: Vec::new(),
            document,
        });
        if !held.sections.iter().any(|(s, _)| *s == section) {
            held.sections.push((section, was));
        }
    }

    /// The document an ask is made on now, as [`RailBeforeAsk`] keys it.
    pub(super) fn ask_document(&self) -> AskDocument {
        let model = &self.protocol.doc.model;
        (
            model.manifest_dir().map(std::path::Path::to_path_buf),
            model.source().map(|source| source.data.clone()),
            model.protocol.clone(),
        )
    }

    /// Drop the record of how the rail stood before an ask when the window
    /// now holds another document, so that document's first frame does not
    /// put back a rail its reader never set.
    pub(super) fn forget_ask_of_another_document(&mut self) {
        let now = self.ask_document();
        if self
            .rail_before_ask
            .as_ref()
            .is_some_and(|before| before.document != now)
        {
            self.rail_before_ask = None;
        }
    }

    /// Whether anything still holds the rail an ask opened: a field asking at
    /// the grid's foot, an operation's form, the check form, the command form,
    /// the by-example form, an operator's form, a step's settings, Retype's
    /// picker, or the Change section.
    fn rail_still_asked(&self) -> bool {
        self.charts.doc.foot_asking().is_some()
            || self.charts.doc.making().is_some_and(|making| {
                making.form().is_some() && making.spec.long_name != "join-tables"
            })
            || self.charts.doc.making_check().is_some()
            || self.charts.doc.making_command().is_some()
            || self.charts.doc.making_by_example().is_some()
            || self.charts.doc.making_operator().is_some()
            || self.charts.doc.making_settings().is_some()
            || self.charts.inspector_retype.picker().is_some()
            || self.charts.change.is_some()
    }

    /// **Open the Inspector rail on its Operation section**, for a key that
    /// has just asked a field at the grid's foot.
    ///
    /// Only when there is an operation in hand to explain: a grid with no
    /// table in view asks with nothing for the section to say, and the rail is
    /// left as it is.
    pub(super) fn open_rail_on_operation(&mut self) {
        if self.charts.doc.operation_in_hand().is_none() {
            return;
        }
        self.open_operation_section();
    }

    /// The reader picked `tab` in the rail's strip: if an ask holds the rail,
    /// its record takes that tab and the rail as open, so the ask's end
    /// leaves the rail where the reader put it.
    pub(super) fn reader_picked_tab_during_ask(&mut self, tab: super::RightRailTab) {
        if let Some(before) = self.rail_before_ask.as_mut() {
            before.tab = tab;
            before.collapsed = false;
        }
    }

    /// **Close the Operation section and put the Inspector rail back** as it
    /// stood before the key opened it, for Esc from the field: the section at
    /// whatever the reader had set, the tab it showed, and the rail collapsed,
    /// if it was.
    ///
    /// Every way an ask ends comes here, and the rail goes back only once
    /// nothing still asks: an ask that ends under another leaves the record
    /// for the last one's end.
    pub(super) fn restore_rail_after_ask(&mut self) {
        if self.rail_still_asked() {
            return;
        }
        let Some(before) = self.rail_before_ask.take() else {
            return;
        };
        self.explorer.tab = before.tab;
        for (section, was) in before.sections {
            match was {
                Some(open) => {
                    self.inspector_open.insert(section, open);
                }
                None => {
                    self.inspector_open.remove(&section);
                }
            }
        }
        if before.collapsed {
            self.collapsed.insert(arrangement::INSPECTOR_RAIL);
        }
    }

    /// Whether the reader, or an ask, has set `section` open or closed:
    /// `None` while it is at its default.
    #[must_use]
    pub fn inspector_section_set(&self, section: crate::inspector::Section) -> Option<bool> {
        self.inspector_open.get(&section).copied()
    }

    /// Open or close one of the inspector's sections, as a click or Enter on
    /// its header does, against the sections the last frame drew.
    pub fn toggle_inspector_section(&mut self, section: crate::inspector::Section) {
        crate::inspector::toggle_section(section, &self.inspector_drawn, &mut self.inspector_open);
    }

    /// What the Step section holds of arc's answer for the inspected operator
    /// step's values: `None` when the section shows no operator step.
    #[must_use]
    pub fn step_values_view(&self) -> Option<&crate::protocol::StepValuesView> {
        self.protocol.doc.step_values.as_ref()
    }

    /// The inspector's sections as the last frame drew them, top to bottom,
    /// each with whether it was open. Empty while the rail is collapsed.
    #[must_use]
    pub fn inspector_sections(&self) -> &[(crate::inspector::Section, bool)] {
        &self.inspector_drawn
    }

    /// The line the inspector's Reads section drew on the last frame.
    #[must_use]
    pub fn inspector_reads(&self) -> Option<String> {
        self.charts.inspector_sections.reads()
    }

    /// Hand the operation panel the state of arc's description of the
    /// operation in hand, asking for it on the first frame that has one in
    /// hand. A window with no runner has none to ask, and the panel says so.
    pub(super) fn sync_operation(&mut self, ctx: &egui::Context) {
        use crate::operation::{DescriptionState, Descriptions};
        use crate::operation_panel::Described;
        // Keep any open operator form's non-secret credential metadata aligned
        // with the Credentials vault before the Inspector draws (zero Keychain
        // value reads).
        let vault = &self.credentials_vault;
        let databases = &self.saved_databases;
        if let Some(making) = self.charts.doc.making_operator_mut() {
            let dir = making.protocol_dir.clone();
            making.sync_vault_with_databases(vault, databases, dir.as_deref());
        }
        let Some(hand) = self.charts.doc.operation_in_hand() else {
            // No operation is in hand, however the asking ended (Esc, Enter
            // applying a field, Keep or Cancel), so the rail goes back as it
            // stood once nothing else still asks; a later Esc from a field
            // opened some other way moves no rail.
            self.restore_rail_after_ask();
            self.charts.doc.set_described(Described::Nothing);
            return;
        };
        // A description the cache holds does not change for the session, so
        // one already handed over is not copied again each frame.
        if matches!(self.charts.doc.described(), Described::Ready(d) if d.long_name == hand.long_name)
        {
            return;
        }
        let described = match &self.runner {
            None => Described::Missing(
                "Brightfield's engine is not available in this window.".to_owned(),
            ),
            Some(runner) => {
                let descriptions = self.descriptions.get_or_insert_with(|| {
                    let ctx = ctx.clone();
                    Descriptions::with_wake(move || ctx.request_repaint())
                });
                match descriptions.get(runner, hand.long_name) {
                    DescriptionState::Pending => Described::Reading,
                    DescriptionState::Ready(d) => Described::Ready(d.clone()),
                    DescriptionState::Failed(why) => Described::Missing(why.to_owned()),
                }
            }
        };
        self.charts.doc.set_described(described);
    }

    /// Invalidate cached and in-flight operator step values after a document
    /// switch, manifest reload, or finished run.
    pub(super) fn bump_step_values_revision(&mut self) {
        self.step_values_revision = self.step_values_revision.wrapping_add(1);
        self.step_values_manifest_mark = None;
        self.step_values_mirrored = None;
        self.manifest_facts = None;
    }

    /// Hand the Step section arc's answer for the selected operator step's
    /// values, asking on a worker when the Step section is open over a node
    /// produced by an operator step.
    pub(super) fn sync_step_values(&mut self, ctx: &egui::Context, visible: bool) {
        use crate::operation::{DescriptionState, StepDescriptions};
        use crate::protocol::StepValuesView;

        if !visible {
            self.protocol.doc.step_values = None;
            self.step_values_mirrored = None;
            return;
        }
        let canvas_node = self.protocol.doc.canvas_holds.node().cloned();
        let Some(step) = self
            .protocol
            .doc
            .model
            .inspected_operator_step(canvas_node.as_ref())
            .map(str::to_owned)
        else {
            self.protocol.doc.step_values = None;
            self.step_values_mirrored = None;
            return;
        };
        // A kept step is in no file yet, so arc would answer that the Protocol
        // has no step of that name: it is not asked, and the pane draws the
        // step the window holds
        // (`a_kept_operator_step_opens_as_its_values_with_no_sql_to_edit`).
        if self.protocol.doc.model.is_typed(&step) {
            self.protocol.doc.step_values = None;
            self.step_values_mirrored = None;
            return;
        }
        let Some(dir) = self.step_values_dir() else {
            self.protocol.doc.step_values = None;
            self.step_values_mirrored = None;
            return;
        };
        let Some(runner) = self.runner.as_ref() else {
            self.protocol.doc.step_values = None;
            self.step_values_mirrored = None;
            return;
        };

        // Notice external edits to `arcform.yaml` on disk so a new ask runs.
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        let mark = ManifestMark::of(&manifest);
        if let Some(prev) = &self.step_values_manifest_mark {
            if prev.path == mark.path && prev.stat != mark.stat {
                self.step_values_revision = self.step_values_revision.wrapping_add(1);
                self.step_values_mirrored = None;
            }
        }
        self.step_values_manifest_mark = Some(mark);
        ctx.request_repaint_after(crate::watch::WATCH_POLL);

        let key = (dir.clone(), step.clone(), self.step_values_revision);
        if self.step_values_mirrored.as_ref() == Some(&key)
            && !matches!(
                self.protocol.doc.step_values,
                None | Some(StepValuesView::Pending)
            )
        {
            return;
        }

        let cache = self.step_descriptions.get_or_insert_with(|| {
            let ctx = ctx.clone();
            StepDescriptions::with_wake(move || ctx.request_repaint())
        });
        let view = match cache.get(runner, &dir, &step, self.step_values_revision) {
            DescriptionState::Pending => StepValuesView::Pending,
            DescriptionState::Ready(values) => StepValuesView::Ready(values.clone()),
            DescriptionState::Failed(sentence) => StepValuesView::Failed(sentence.to_owned()),
        };
        self.step_values_mirrored = (!matches!(view, StepValuesView::Pending)).then_some(key);
        self.protocol.doc.step_values = Some(view);
    }

    /// Open the console, or put it away, where its verb is available, over an
    /// open Protocol. Answers whether the console moved.
    pub(super) fn toggle_console(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(
            self.availability_of(TOGGLE_CONSOLE),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        if !self.collapsed.remove(&arrangement::LEDGER_RAIL) {
            self.collapsed.insert(arrangement::LEDGER_RAIL);
            self.ledger_closed_by_user = true;
            self.ledger_opened_by_user = false;
        } else {
            self.ledger_closed_by_user = false;
            self.ledger_opened_by_user = true;
        }
        ctx.request_repaint();
        true
    }

    /// Open the console on the pane `verb` names, one of its tabs' verbs,
    /// where the verb is available. Answers whether it was opened.
    pub(super) fn open_console_tab(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        let Some(pane) = console_tab_of(verb) else {
            return false;
        };
        if !matches!(
            self.availability_of(verb),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        self.open_ledger_on(pane);
        ctx.request_repaint();
        true
    }

    /// Collapse the inspector rail, or open it, where its verb is available,
    /// over an open Protocol. Answers whether the rail moved.
    pub(super) fn toggle_inspector_rail(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(
            self.availability_of(INSPECTOR_TOGGLE),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        if !self.collapsed.remove(&arrangement::INSPECTOR_RAIL) {
            self.collapsed.insert(arrangement::INSPECTOR_RAIL);
        }
        ctx.request_repaint();
        true
    }

    /// The navigator rail's round trip: the same verb reaches the protocol
    /// spine and returns focus to where it came from.
    ///
    /// The round trip is the whole of the semantics, and it is what a dock
    /// toggle has that a view switch does not: a glance at the protocol costs
    /// one key each way and never leaves the cursor parked in a rail. Held by
    /// `pressing_the_navigator_toggle_twice_returns_focus`, which breaks if
    /// the second press is treated as a second move rather than as a return.
    ///
    /// "Where it came from" includes **nowhere**: a window nobody has clicked
    /// in has no focused pane, and putting focus back there is a state the
    /// window can be in rather than a missing answer.
    pub(super) fn toggle_navigator_focus(&mut self, ctx: &egui::Context) {
        let rail = PaneKey::new(OUTLINE);
        if self.ws().focus() == Some(rail) {
            let back = self.focus_return.take();
            self.ws_mut().clear_focus();
            if let Some(key) = back {
                self.ws_mut().set_focus(key);
            }
        } else {
            self.focus_return = self.focused_pane();
            // One record for the window, so moving it is a move rather than a
            // move plus a tidy-up: both documents' panes are drawn in the same
            // frame, and two live records would mean two panes wearing the
            // focus ring.
            self.ws_mut().set_focus(rail);
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::section_scroll_style;

    /// A section body that overflows lays its rows out short of the strip its
    /// scroll bar takes at its widest, so the bar never draws over a row's
    /// right-hand end; one that fits keeps the full width.
    #[test]
    fn a_scrolling_section_body_keeps_clear_of_its_bar() {
        let ctx = egui::Context::default();
        let width = 200.0;
        let body_width = |tall: f32| {
            let mut seen = 0.0;
            for _ in 0..3 {
                let _ = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let floating = ui.spacing().scroll;
                        ui.spacing_mut().scroll = section_scroll_style(floating);
                        egui::ScrollArea::vertical()
                            .id_salt(("section-bar", tall as u32))
                            .max_height(100.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                seen = ui.available_width();
                                ui.allocate_space(egui::vec2(10.0, tall));
                            });
                    },
                );
            }
            seen
        };
        let floating = egui::style::ScrollStyle::default();
        let bar = floating.bar_width + floating.bar_inner_margin;
        let fits = body_width(50.0);
        let scrolls = body_width(400.0);
        assert!(bar > floating.bar_width, "a gap is kept inside the bar");
        assert!(
            (fits - scrolls - bar).abs() < 0.5,
            "a scrolling body gives up {bar} to its bar: {fits} against {scrolls}"
        );
    }
}

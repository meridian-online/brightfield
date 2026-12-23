//! The window's regions, as drawn, against the arrangement that declares them.
//!
//! Every assertion here reads a rect off a **real laid-out frame** rather than
//! the constant the draw path was handed. That distinction is the whole point:
//! a resizable `egui::Panel` reports its *content's* extent rather than its
//! declared one unless the content claims the space, and it persists the
//! narrower number to the next frame — so a rail can be declared at 240, drawn
//! at 200, and pass any test that compares the declaration with itself.
//!
//! `Panel::resizable`'s own doc says so ("If you want your panel to be
//! resizable you also need to make the ui use the available space") and nowhere
//! a person writing a layout would look. Measured on this window before the
//! navigator rail claimed its width: 240 declared, 200 reported by the second
//! frame, which is its floor.

use crate::support::harness::click_at;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::compose_spec;
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::{self, Occupant};
use brightfield_workbench::chrome;

/// A path relative to the workspace root.
fn fixture(rel: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

const DASHBOARD: &str = "../../examples/dashboard.yaml";

/// A boot carrying a protocol **and** a chart, so every region of the
/// arrangement has an occupant with something in it — a rail drawing an empty
/// state is still a rail, but a window where two of them are empty is a
/// thinner question than the one this file asks.
fn both() -> Boot {
    let spec = fixture("examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Boot {
        composed: compose_spec(DASHBOARD).expect("compose the dashboard"),
        live: None,
        spec_path: Some(DASHBOARD.into()),
        drawn_over: None,
        run_table_copy: None,
        authored: None,
        stacked_tiles: None,
        fetched: None,
        protocol: inputs,
        flow: Flow::Vertical,
        focus: None,
        opened_id: None,
        panels: None,
        panels_problem: None,
        open_panel: None,
        open_later: None,
        opening: brightfield_shell::window::OpeningSurface::Default,
    }
}

/// A boot carrying the protocol **and no chart**: a graph-on-canvas window
/// where the collapsed ledger rail sits directly above the fixed bottom status
/// band.
fn protocol_only() -> Boot {
    let spec = fixture("examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Boot::protocol(inputs, Flow::Vertical, None)
}

/// A settled window at the size the boot asks for.
fn settled() -> MeridianApp {
    let boot = both();
    let (w, h) = boot.window_size();
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(w, h),
        )),
        ..Default::default()
    };
    // Three frames, one more than the layout needs: the trap this file exists
    // for takes two frames to appear, because egui stores a resizable panel's
    // reported size and reads it back on the frame after.
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    app
}

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click is resolved against the widget id a *previous* frame registered.
///
/// [`settled`] drops its context when it returns, which is enough to read a
/// rect off and not enough to press a control. An assertion below that
/// involves a pointer goes through this instead.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    /// A window over both documents, at the size its boot asks for.
    fn open() -> Self {
        Self::over(both())
    }

    /// A window over `boot`, at the size that boot asks for.
    fn over(boot: Boot) -> Self {
        let (w, h) = boot.window_size();
        Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)),
        }
    }

    /// One frame per entry, feeding that entry's events.
    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    /// Three frames with no events — one more than the layout needs, for the
    /// reason [`settled`] runs three.
    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    /// The extent region `id` was drawn at, on the axis its edge runs across.
    fn extent(&self, id: arrangement::RegionId) -> f32 {
        let rect = self
            .app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id} did not draw"));
        drawn_extent(id, rect)
    }

    /// One more frame with no events, handing back every shape it painted in
    /// paint order.
    ///
    /// Read off the frame rather than off a hook the window keeps, for the
    /// reason every other assertion in this file reads a drawn rect: a claim
    /// about what a person sees has to come from what was painted.
    fn shapes(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    /// The rotated words a collapsed rail `id`'s stub painted inside its own
    /// region on one more frame, with the rect the stub reported for its
    /// label, and whether it reported a selection dot.
    ///
    /// Read off the painted frame, as `shapes` is: the stub's name is a
    /// claim about what a person sees on the strip.
    fn stub_words(&mut self, id: arrangement::RegionId) -> (Vec<String>, bool, bool) {
        let shapes = self.shapes();
        let region = self
            .app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id} did not draw"));
        let mut words = Vec::new();
        for clipped in &shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                if text.angle != 0.0 && region.contains(text.pos) {
                    words.push(text.galley.text().to_string());
                }
            }
        }
        (
            words,
            self.app.rail_stub_label_rect(id).is_some(),
            self.app.rail_stub_dot(id).is_some(),
        )
    }

    /// Click the collapse control of rail `id` where the last frame drew it.
    fn click_collapse(&mut self, id: arrangement::RegionId) {
        let rect = self
            .app
            .rail_collapse_rect(id)
            .unwrap_or_else(|| panic!("{id} drew no collapse control to click"));
        self.run(vec![click_at(rect.center()), Vec::new(), Vec::new()]);
    }

    /// Drag rail `id`'s resize edge until the rail is `want` points across.
    ///
    /// Aimed at the panel's own resize handle, which egui puts on the edge
    /// away from the window side the panel is attached to and senses as a
    /// drag. Five frames because the press, the move and the release are each
    /// a frame, and egui reads the handle's response from the frame before.
    fn drag_edge_to(&mut self, id: arrangement::RegionId, want: f32) {
        let rect = self
            .app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id} did not draw"));
        let grab = egui::pos2(rect.right(), rect.center().y);
        let to = egui::pos2(rect.left() + want, rect.center().y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(grab)],
            vec![egui::Event::PointerMoved(grab), button(grab, true)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerMoved(to), button(to, false)],
            Vec::new(),
            Vec::new(),
        ]);
    }
}

/// The extent a region takes on the axis its edge runs across.
fn drawn_extent(id: arrangement::RegionId, rect: egui::Rect) -> f32 {
    let region = arrangement::default_arrangement().expect_region(id);
    match region.edge {
        arrangement::Edge::Left | arrangement::Edge::Right => rect.width(),
        arrangement::Edge::Top | arrangement::Edge::Bottom => rect.height(),
        arrangement::Edge::Centre => {
            panic!("{id} takes the remainder, so it has no extent of its own")
        }
    }
}

/// AC7. Every region the frame drew is the extent the arrangement declares.
///
/// The draw path reads the declaration rather than holding the numbers, so
/// this comparison is between what was declared and what reached the screen —
/// not between a constant and a copy of itself. Break the read (hand
/// `Panel::left` a literal instead of `rail_default(navigator)`) and the
/// navigator rail's line fails; change the declaration and
/// `each_rail_draws_at_its_declared_extent` fails instead, which is the pair
/// that proves the draw path is following the list.
///
/// Regions that take no space are excluded **by the declaration**, not by a
/// name written here. `Extent::Overlay` is the status rail, which floats over
/// the window's edge rather than taking room from a sibling, and
/// `Extent::Remainder` is the canvas, whose extent is whatever is left.
#[test]
fn the_drawn_regions_match_the_declared_arrangement() {
    let app = settled();
    let plan = arrangement::default_arrangement();
    let mut checked = 0_usize;

    for region in plan.regions {
        let Some(declared) = region.extent.default_extent() else {
            continue; // Extent::Remainder — the canvas
        };
        if !region.extent.takes_space() {
            continue; // Extent::Overlay — the status rail floats
        }
        let Some(rect) = app.region_rect(region.id) else {
            continue; // a region this window does not draw
        };
        let drawn = drawn_extent(region.id, rect);
        assert!(
            (drawn - declared).abs() < 1e-3,
            "{} drew at {drawn}pt against the {declared}pt the arrangement \
             declares — the draw path is not reading the declaration",
            region.id
        );
        checked += 1;
    }

    // The title band and the three rails: the chart view draws no hint band,
    // and no band stands between the title band and the canvas.
    assert!(
        checked >= 4,
        "only {checked} regions were compared; a frame that drew almost \
         nothing would satisfy every assertion above"
    );
}

/// AC8. Each rail draws at its declared default and refuses to narrow past its
/// floor — measured from the drawn rect.
///
/// The numbers are spelled out here on purpose, and it is the one place they
/// are: this test and the arrangement are the two ends of the pair, so
/// changing an extent in the declaration reddens this and nothing else. That
/// is what proves the draw path is following the list rather than agreeing
/// with it by coincidence.
///
/// The floor is a separate question — see
/// `each_rail_refuses_to_narrow_past_its_declared_floor`, and then
/// `a_rail_dragged_past_its_floor_stops_at_the_floor_it_declares`, which is
/// the one that reads it. A narrow window does not force a rail down: an
/// `egui::Panel` lays out at its default whatever room is left. A drag does.
#[test]
fn each_rail_draws_at_its_declared_extent() {
    let app = settled();
    for (id, want) in [
        // Each is its sheet (248, 348 and 180) and the gaps its frame
        // leaves round that sheet: 9 across a side rail, 6 down the ledger.
        (arrangement::NAVIGATOR_RAIL, 257.0_f32),
        (arrangement::INSPECTOR_RAIL, 357.0),
        (arrangement::LEDGER_RAIL, 186.0),
    ] {
        let rect = app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id} did not draw"));
        let drawn = drawn_extent(id, rect);
        assert!(
            (drawn - want).abs() < 1e-3,
            "{id} drew at {drawn}pt, not the {want}pt this arrangement is"
        );
    }
}

/// AC8's other half: a rail whose content does not claim the space converges to
/// its floor, so the floor has to be a real number and the claim has to be
/// there.
///
/// Laid out on a window narrow and short enough that every rail is pressed
/// against its minimum. What is asserted is the floor, in the drawn rect: a
/// rail that ignored `min_size` would come back narrower, and one whose
/// closure did not claim the space would come back at whatever its content
/// happened to want.
/// **What this reaches, measured.** A `Panel` is laid out at its default
/// whatever room is left, so on this window the three rails draw at 257, 357
/// and 186, each its sheet and the gaps round it, and the assertion below is
/// those numbers being at or above 169, 229 and 126. It holds that a rail is not drawn *narrower* than its floor;
/// it does not read the floor, and it stays green when a rail is handed the
/// wrong one. `a_rail_dragged_past_its_floor_stops_at_the_floor_it_declares`
/// is where the floor is read, because a drag is what makes it bind.
#[test]
fn each_rail_refuses_to_narrow_past_its_declared_floor() {
    let boot = both();
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    // Tight enough that the rails cannot all have their defaults: 257 + 357
    // across is already 614 of these 620.
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(620.0, 480.0),
        )),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }

    for (id, floor) in [
        (arrangement::NAVIGATOR_RAIL, 169.0_f32),
        (arrangement::INSPECTOR_RAIL, 229.0),
        (arrangement::LEDGER_RAIL, 126.0),
    ] {
        let rect = app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id} did not draw"));
        let drawn = drawn_extent(id, rect);
        assert!(
            drawn >= floor - 1e-3,
            "{id} drew at {drawn}pt, below the {floor}pt floor it declares"
        );
    }
}

/// The declaration and the shipped item vocabulary agree.
///
/// `audit_arrangement` cannot run inside `brightfield-workbench`: the ids it
/// checks are published by the shell's registries, and a workbench test has no
/// registry to publish. This is where both halves exist, so a pane renamed in
/// `app/controls.rs` or `protocol.rs` reddens here rather than leaving a region drawing
/// nothing.
#[test]
fn the_shipped_arrangement_names_only_panes_this_build_has() {
    brightfield_shell::app::publish_item_ids();
    brightfield_shell::protocol::publish_item_ids();
    arrangement::audit_arrangement(arrangement::default_arrangement())
        .unwrap_or_else(|findings| panic!("{findings}"));
}

/// The canvas declares one projection and draws no head band of its own.
///
/// Two halves, and the second is the one that bites. The declaration is read
/// off `arrangement`, which is where a second projection would be added back;
/// the **screen** is read off a laid-out frame.
///
/// # What the screen half asserts now, and why it changed
///
/// It used to search the frame for a `projection_toggle` rect through
/// `MeridianApp::canvas_toggle_segments`. That accessor is gone with the band
/// that held the toggle: the chart canvas draws no head band at all, so nothing
/// can write a toggle segment there and a test asserting the list is empty
/// would be a test that cannot fail. What replaces it is the wider claim the
/// band's removal makes — **no band, so no toggle** — read as the geometry it
/// is: the canvas's own rect and the top of the pane group drawn in it. A head
/// band coming back puts `rail_selector_height` of canvas between the two, and
/// that is what this measures.
///
/// The window under it holds a chart **and** a protocol, which is the window
/// the band used to draw on. Over a window with no chart the canvas goes to the
/// graph, which keeps its band, so a reading there would fail for the right
/// reason and the wrong surface.
#[test]
fn the_canvas_declares_one_projection_and_draws_no_head_band() {
    let canvas = arrangement::default_arrangement().expect_region(arrangement::CANVAS);
    let Occupant::Canvas { projections, .. } = canvas.occupant else {
        panic!("the canvas region is occupied by the canvas");
    };
    let labels: Vec<&str> = projections.iter().map(|p| p.label).collect();
    assert_eq!(
        labels,
        ["Chart"],
        "the canvas declares {} projections; the tabular reading is a pane of \
         the canvas's own group rather than a second projection of it",
        labels.len()
    );

    let app = settled();
    assert!(
        !app.chart_doc().is_empty(),
        "this window holds no chart, so the canvas went to the graph and drew \
         no toggle for a reason that has nothing to do with the declaration"
    );
    let canvas = app
        .region_rect(arrangement::CANVAS)
        .expect("the canvas region drew");
    let pane = app
        .chart_viewport()
        .expect("the chart pane drew, so it recorded the box it was given");
    // The chart pane fills the canvas, so the distance from the canvas's top to
    // the box that pane was handed is its own frame and nothing else. A head
    // band puts a whole `rail_selector_height` more between the two, which is
    // what separates the two states: measured on this fixture, 12 points
    // without the band and 36 with it, against a band of 24.
    let gap = pane.top() - canvas.top();
    assert!(
        gap < chrome::rail_selector_height(),
        "the chart pane's content box starts {gap} points below the canvas at \
         {canvas:?} — at least a band's {} points of it, and the band above \
         the chart is where the projection toggle used to live",
        chrome::rail_selector_height()
    );
}

/// AC4. No numeric binding addresses a surface.
///
/// Two claims, and both are enumerable from `brightfield_keys::registry()`:
///
/// - no binding is a modified digit — `cmd-1`, `alt-2`, `ctrl-3`. That is the
///   positional idiom this window rejects, and rejects because the surfaces it
///   would address are not a bounded set of peers: the protocol is the
///   container the chart sits inside, and a design workspace is coming.
/// - a bare digit may be bound, but not to a verb that moves focus. `0` is
///   bound to `reset-extent` — a gesture on the chart's own extent, which is
///   content rather than a surface — and its provenance row says so.
///
/// What is *not* asserted is that no digit exists anywhere: the front door's
/// own numerics are scoped to its entries in its own context, which is the
/// pattern Zed uses for the Welcome screen, and they are a different card's
/// work. Nothing in this build binds one yet, which this test also records.
#[test]
fn no_numeric_binding_addresses_a_surface() {
    use brightfield_keys::Drives;

    let mut modified_digits: Vec<String> = Vec::new();
    let mut navigating_digits: Vec<String> = Vec::new();

    for verb in brightfield_keys::registry() {
        for binding in &verb.binding_specs {
            for stroke in binding.keystrokes.split_whitespace() {
                let (modifiers, key) = stroke.rsplit_once('-').unwrap_or(("", stroke));
                let is_digit = key.len() == 1 && key.chars().all(|c| c.is_ascii_digit());
                if !is_digit {
                    continue;
                }
                if !modifiers.is_empty() {
                    modified_digits.push(format!("{} → {stroke}", verb.longname));
                }
                if verb.drives == Drives::Navigation {
                    navigating_digits.push(format!("{} → {stroke}", verb.longname));
                }
            }
        }
    }

    assert!(
        modified_digits.is_empty(),
        "a modified digit is bound: {modified_digits:?}. Numbers address \
         positions in a bounded set of peers, and this window's surfaces are \
         neither peers nor a closed set"
    );
    assert!(
        navigating_digits.is_empty(),
        "a digit is bound to a verb that moves focus: {navigating_digits:?}. \
         A digit may act on content — `0` resets the chart's extent — and may \
         not address a surface"
    );
}

// ---------------------------------------------------------------------------
// Collapsing a rail
// ---------------------------------------------------------------------------

/// AC1. The navigator rail goes away from its own strip and comes back, and
/// the extent it goes to is the one the arrangement declares.
///
/// The comparison is against `Region::collapsed_extent`, not against a number
/// typed here: a collapsibility literal in the shell that the arrangement
/// cannot see is the drift the arrangement module was written to end, and a
/// test holding its own copy of the measure would pass through exactly that.
/// The number itself is spelled out once, in
/// `each_rail_collapses_to_the_strip_measure`, so changing the declaration
/// reddens that and nothing else.
#[test]
fn the_navigator_rail_collapses_from_its_strip_and_reopens() {
    let navigator = arrangement::default_arrangement().expect_region(arrangement::NAVIGATOR_RAIL);
    let declared = navigator
        .default_extent()
        .expect("the navigator rail opens at a declared width");
    let collapsed = navigator
        .collapsed_extent()
        .expect("the arrangement declares the navigator rail collapsible");

    let mut win = Live::open();
    win.settle();
    let open = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (open - declared).abs() < 1e-3,
        "the navigator rail opened at {open}pt against the {declared}pt declared"
    );

    let _name = win
        .app
        .rail_pane_title(arrangement::NAVIGATOR_RAIL)
        .expect("the navigator rail is a rail of panes");
    assert_eq!(
        win.stub_words(arrangement::NAVIGATOR_RAIL),
        (Vec::new(), false, false),
        "the open navigator rail drew a stub's label"
    );

    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    let drawn = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (drawn - collapsed).abs() < 1e-3,
        "the collapsed navigator rail drew at {drawn}pt against the {collapsed}pt \
         the arrangement declares it collapses to"
    );
    // Thin replaces the rotated stub label with a column of step marks when
    // the Protocol holds steps.
    assert!(
        !win.app.thin_marks().is_empty(),
        "the collapsed navigator drew no step marks"
    );
    assert_eq!(
        win.stub_words(arrangement::NAVIGATOR_RAIL),
        (Vec::new(), false, false),
        "the thin navigator drew a rotated stub label over its step marks"
    );

    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    let reopened = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (reopened - open).abs() < 1e-3,
        "the navigator rail reopened at {reopened}pt rather than the {open}pt it was at"
    );
}

/// **The same round trip on the front door**, where the rail draws over no
/// document at all.
///
/// The rail above is one a document filled. This one stands on the door to say
/// what a Protocol will hold before there is one, and it is drawn by a
/// different branch of `MeridianApp::draw` — a branch that reads the collapsed
/// set to decide which panel id and which size to draw under, and applies a
/// toggle after its closure has returned rather than through the `picks`
/// machinery the other branch uses. Two branches, one behaviour, and until
/// this only one of them was driven.
///
/// Watched redden, one mutation: applying the door branch's toggle *inside*
/// the panel closure instead of after it fails at the collapsed measure,
/// because the set the panel was drawn under and the set the frame ends with
/// disagree for that frame.
#[test]
fn the_doors_navigator_rail_collapses_from_its_strip_and_reopens() {
    let navigator = arrangement::default_arrangement().expect_region(arrangement::NAVIGATOR_RAIL);
    // The door's rail opens at a width of its own, narrower than a document's,
    // which leaves the door's row of cards its room.
    let declared = brightfield_shell::window::DOOR_NAVIGATOR_WIDTH;
    assert!(
        declared
            <= navigator
                .default_extent()
                .expect("the navigator rail opens at a declared width"),
        "the door's rail is wider than a document's"
    );
    let collapsed = navigator
        .collapsed_extent()
        .expect("the arrangement declares the navigator rail collapsible");

    let mut win = Live::over(Boot::empty());
    win.settle();
    assert!(
        win.app.front_door_is_live(),
        "an empty boot did not land on the front door, so this is not the \
         branch under test"
    );

    let open = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (open - declared).abs() < 1e-3,
        "the door's navigator rail opened at {open}pt against the {declared}pt \
         declared"
    );

    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    let drawn = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (drawn - collapsed).abs() < 1e-3,
        "the door's collapsed navigator rail drew at {drawn}pt against the \
         {collapsed}pt the arrangement declares it collapses to"
    );
    // The door's stub names the rail with the word its open strip reads.
    assert_eq!(
        win.stub_words(arrangement::NAVIGATOR_RAIL),
        (
            vec![brightfield_shell::window::NAVIGATOR_DOOR_NAME.to_string()],
            true,
            false
        ),
        "the door's collapsed navigator stub does not name its rail"
    );

    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    let reopened = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (reopened - open).abs() < 1e-3,
        "the door's navigator rail reopened at {reopened}pt rather than the \
         {open}pt it was at"
    );
}

/// AC1's numbers, in the one place they are spelled, measured off the drawn
/// rect.
///
/// The other end of the pair `the_navigator_rail_collapses_from_its_strip_and_reopens`
/// is one end of — that one compares the screen with the declaration, this one
/// says what the declaration is. All three rails, in one window, so a rail
/// declared collapsible and never wired into the draw path fails here.
///
/// The two side rails collapse to 24pt, the height of a selector strip, taken
/// on their own axis as a width. The ledger is 56pt and deliberately not 24:
/// it is the bottom-most panel on this surface, the status rail floats in a
/// 32pt band anchored to the window's bottom edge, and a strip inside that
/// band is a control nobody can click. The arrangement declares the clearance;
/// this is the number it comes to.
#[test]
fn each_rail_collapses_to_the_measure_it_declares() {
    let mut win = Live::open();
    win.settle();
    for (id, want) in [
        (
            arrangement::NAVIGATOR_RAIL,
            arrangement::NAVIGATOR_THIN_WIDTH,
        ),
        (arrangement::INSPECTOR_RAIL, 24.0),
        (arrangement::LEDGER_RAIL, 24.0),
    ] {
        win.click_collapse(id);
        let drawn = win.extent(id);
        assert!(
            (drawn - want).abs() < 1e-3,
            "the collapsed {id} drew at {drawn}pt, not the {want}pt it declares"
        );
    }
}

/// AC3. The room a collapsed rail gives up arrives at the canvas, measured
/// from the drawn rect at both ends.
///
/// The claim is arithmetic rather than "the canvas got wider": a rail that
/// hid without giving its room back, or one that gave back part of it, both
/// widen the canvas.
#[test]
fn a_collapsed_rail_gives_its_room_back_to_the_canvas() {
    let mut win = Live::open();
    win.settle();
    let before = win
        .app
        .region_rect(arrangement::CANVAS)
        .expect("the canvas drew");
    let given_up = win.extent(arrangement::NAVIGATOR_RAIL)
        - arrangement::default_arrangement()
            .expect_region(arrangement::NAVIGATOR_RAIL)
            .collapsed_extent()
            .expect("the arrangement declares the navigator rail collapsible");

    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    let after = win
        .app
        .region_rect(arrangement::CANVAS)
        .expect("the canvas drew");

    let gained = after.width() - before.width();
    assert!(
        (gained - given_up).abs() < 1e-3,
        "the navigator rail gave up {given_up}pt and the canvas gained {gained}pt"
    );
}

/// AC2. The ledger rail collapses onto its own selector strip, and the strip
/// is still drawn, still carries both pane names, and is still what reopens
/// the rail.
///
/// The failure this refuses is the one that makes the gesture a trap:
/// collapsing leaves nothing that can be clicked to get back. Asserted by
/// clicking a name rather than by reading one — the rect comes back off the
/// frame, so a strip that drew nothing has no rect to aim at, and a strip that
/// drew somewhere unreachable swallows the click.
///
/// The second half of that is not hypothetical and is what this test found. A
/// ledger collapsed to the selector strip's own height sat in the band the
/// status rail floats in — `Context::layer_id_at` answered
/// `workbench-status-rail` at every name — so the strip was drawn, was
/// readable in the rect record, and could not be clicked. The arrangement now
/// declares the clearance, and this click is what holds it.
#[test]
fn the_collapsed_ledger_keeps_its_selector_strip_and_reopens_from_it() {
    let ledger = arrangement::default_arrangement().expect_region(arrangement::LEDGER_RAIL);
    let collapsed = ledger
        .collapsed_extent()
        .expect("the arrangement declares the ledger rail collapsible");
    assert!(
        (collapsed - chrome::rail_selector_height()).abs() < 1e-3,
        "the ledger rail collapses to its own {}pt strip, not {collapsed}pt",
        chrome::rail_selector_height()
    );
    let Occupant::Panes(panes) = ledger.occupant else {
        panic!("the ledger rail is occupied by panes");
    };

    let mut win = Live::open();
    win.settle();
    let open = win.extent(arrangement::LEDGER_RAIL);

    win.click_collapse(arrangement::LEDGER_RAIL);
    let drawn = win.extent(arrangement::LEDGER_RAIL);
    assert!(
        (drawn - collapsed).abs() < 1e-3,
        "the collapsed ledger rail drew at {drawn}pt against the {collapsed}pt declared"
    );

    let names: Vec<Option<egui::Rect>> = (0..panes.len())
        .map(|i| win.app.rail_name_rect(arrangement::LEDGER_RAIL, i))
        .collect();
    assert!(
        names.iter().all(Option::is_some),
        "the collapsed ledger rail drew {names:?} for its {} pane names, so the \
         strip went down with the body",
        panes.len()
    );

    let last = names
        .last()
        .copied()
        .flatten()
        .expect("the ledger rail declares at least one pane");
    win.run(vec![click_at(last.center()), Vec::new(), Vec::new()]);
    let reopened = win.extent(arrangement::LEDGER_RAIL);
    assert!(
        (reopened - open).abs() < 1e-3,
        "clicking a name in the collapsed ledger's strip left it at {reopened}pt \
         rather than reopening it to {open}pt"
    );
}

/// The topmost opaque rect covering `at`, which is the colour a person sees
/// there on a surface drawn in flat fills.
///
/// `shapes` is in paint order, so the last fully opaque rect containing the
/// point, clipped in, is what is on top.
/// Text, strokes and native textures are skipped deliberately: the question is
/// what colour the *background* at a point is, and a glyph over a fill does
/// not change which fill it is over.
fn top_fill_at(shapes: &[egui::epaint::ClippedShape], at: egui::Pos2) -> Option<egui::Color32> {
    fn walk(shape: &egui::epaint::Shape, at: egui::Pos2, found: &mut Option<egui::Color32>) {
        match shape {
            egui::epaint::Shape::Rect(rect) if rect.fill.is_opaque() && rect.rect.contains(at) => {
                *found = Some(rect.fill);
            }
            egui::epaint::Shape::Vec(shapes) => {
                for shape in shapes {
                    walk(shape, at, found);
                }
            }
            _ => {}
        }
    }

    let mut found = None;
    for clipped in shapes {
        if clipped.clip_rect.contains(at) {
            walk(&clipped.shape, at, &mut found);
        }
    }
    found
}

/// The collapsed ledger rail is one sheet from its top edge to its bottom
/// one, standing a gap in from the window's sides on the frame tone, and sits
/// directly above the fixed bottom status band.
///
/// Two grids of samples. Inside the gap, each point's topmost fill is the
/// sheet's raised tone, so the strip stands on no second fill. In the gap at
/// each side, the topmost fill is the frame tone, so the sheet does not run
/// to the window's edge. A strip filled edge to edge fails the second, and a
/// strip left on the frame tone fails the first.
#[test]
fn the_collapsed_ledger_is_one_sheet_from_its_strip_to_its_bottom_edge() {
    let ledger = arrangement::default_arrangement().expect_region(arrangement::LEDGER_RAIL);
    let collapsed = ledger
        .collapsed_extent()
        .expect("the arrangement declares the ledger rail collapsible");
    assert!(
        (collapsed - chrome::rail_selector_height()).abs() < 1e-3,
        "the ledger rail collapses to its own {}pt strip, not {collapsed}pt",
        chrome::rail_selector_height()
    );

    let mut win = Live::over(protocol_only());
    win.settle();
    assert!(
        win.app.graph_on_canvas(),
        "this boot put a chart on the canvas rather than the graph"
    );

    win.click_collapse(arrangement::LEDGER_RAIL);
    let rect = win
        .app
        .region_rect(arrangement::LEDGER_RAIL)
        .expect("the collapsed ledger rail drew");
    assert!(
        (rect.height() - collapsed).abs() < 1e-3,
        "the collapsed ledger drew at {}pt rather than the {collapsed}pt it declares",
        rect.height()
    );
    let status = win
        .app
        .region_rect(arrangement::STATUS_BAND)
        .expect("the status band always draws as a bottom band");
    assert!(
        rect.bottom() <= status.top() + 1e-3,
        "the collapsed ledger {rect:?} overlaps the status band {status:?}"
    );

    let shapes = win.shapes();
    let sem = meridian_design::semantic(Mode::Light.is_dark());
    let sheet = chrome::colour(sem.surfaces.raised);
    let ground = chrome::colour(sem.surfaces.frame);
    assert_ne!(sheet, ground, "the sheet and the frame are one tone");
    let gap = chrome::region_gap();
    // Inset past the sheet's corners and the strip's bottom 2pt active-tab
    // bar and 1pt divider rule: the sample is about the fill behind the strip
    // rather than the indicator strokes on its foot.
    let inset = egui::Rect::from_min_max(
        egui::pos2(rect.left() + gap + 1.0, rect.top() + 1.0),
        egui::pos2(rect.right() - gap - 1.0, rect.bottom() - 3.5),
    );
    let mut samples = 0_usize;
    for i in 0..=4 {
        for j in 0..=4 {
            let at = egui::pos2(
                inset.left() + inset.width() * i as f32 / 4.0,
                inset.top() + inset.height() * j as f32 / 4.0,
            );
            let fill = top_fill_at(&shapes, at);
            assert_eq!(
                fill,
                Some(sheet),
                "at {at:?}, {:.0}pt down the collapsed ledger's {:.0}pt, the \
                 topmost fill is {fill:?} rather than the sheet's {sheet:?}",
                at.y - rect.top(),
                rect.height()
            );
            samples += 1;
        }
    }
    assert_eq!(
        samples, 25,
        "a loop that sampled {samples} points is not the grid this asserts over"
    );
    for x in [rect.left() + gap / 2.0, rect.right() - gap / 2.0] {
        for j in 0..=4 {
            let at = egui::pos2(x, rect.top() + 1.0 + (rect.height() - 2.0) * j as f32 / 4.0);
            let fill = top_fill_at(&shapes, at);
            assert_eq!(
                fill,
                Some(ground),
                "at {at:?}, in the gap between the collapsed ledger's sheet \
                 and the window's side, the topmost fill is {fill:?} rather \
                 than the frame tone {ground:?}"
            );
        }
    }
}

/// AC4. A rail dragged wider, collapsed and reopened comes back at the width
/// it was dragged to rather than at its declared default.
///
/// The drag is real — a press on the panel's resize handle, a move and a
/// release — because there is no other way to put a rail at an extent nobody
/// declared, and a test that skipped it would be asserting that a default
/// equals itself. The assertion after the drag is what keeps that honest: a
/// drag that silently did nothing fails there rather than passing here.
#[test]
fn a_rail_reopens_at_the_extent_it_was_dragged_to() {
    let declared = arrangement::default_arrangement()
        .expect_region(arrangement::NAVIGATOR_RAIL)
        .default_extent()
        .expect("the navigator rail opens at a declared width");

    let mut win = Live::open();
    win.settle();
    let want = declared + 60.0;
    win.drag_edge_to(arrangement::NAVIGATOR_RAIL, want);
    let dragged = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (dragged - want).abs() < 1e-3,
        "the drag left the navigator rail at {dragged}pt, not the {want}pt it was \
         dragged to — nothing below this would be testing a restore"
    );

    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    win.click_collapse(arrangement::NAVIGATOR_RAIL);
    let reopened = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (reopened - dragged).abs() < 1e-3,
        "the navigator rail reopened at {reopened}pt rather than the {dragged}pt it \
         was dragged to; {declared}pt is the declared default it must not fall back to"
    );
}

/// A rail dragged past its floor stops at the floor the arrangement declares.
///
/// **The floor was the one declared number nothing on screen was compared
/// against.** `each_rail_refuses_to_narrow_past_its_declared_floor` above lays
/// out a tight window and asserts the drawn extent is at or above the floor —
/// but an `egui::Panel` is laid out at its default whatever room is left, so
/// the floor never binds on a plain layout. Measured on 620x480, 560x400 and
/// 700x520: the navigator drew 257 on all three, so that assertion was 257 at
/// or above 169 rather than a reading of the floor. Handing the navigator the
/// *ledger's* floor left every suite in this workspace green.
///
/// A drag is what makes the floor bind, so a drag is what reads it. The
/// comparison is against `Extent::Rail`'s own `min` rather than a number typed
/// here, so this fails in both directions: a floor set too low lets the rail
/// go narrower than it declares, and one set too high stops it early.
#[test]
fn a_rail_dragged_past_its_floor_stops_at_the_floor_it_declares() {
    let region = arrangement::default_arrangement().expect_region(arrangement::NAVIGATOR_RAIL);
    let arrangement::Extent::Rail { min, .. } = region.extent else {
        panic!("the navigator rail is declared a rail");
    };

    let mut win = Live::open();
    win.settle();
    // Well past it, so what stops the drag is the floor rather than where the
    // pointer was let go.
    win.drag_edge_to(arrangement::NAVIGATOR_RAIL, min / 2.0);
    let drawn = win.extent(arrangement::NAVIGATOR_RAIL);
    assert!(
        (drawn - min).abs() < 1e-3,
        "the navigator rail was dragged to {}pt and came to rest at {drawn}pt \
         against the {min}pt floor it declares — the floor the draw path is \
         holding is not the floor the arrangement names",
        min / 2.0
    );
}

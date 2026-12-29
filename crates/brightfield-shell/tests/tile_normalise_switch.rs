//! **A grouped histogram carries a normalise control; a tile with no colour
//! group carries none**, and throwing it writes one key into the canonical
//! spec.
//!
//! The sibling of `tests/tile_scale_switch.rs`, reading the same way: the
//! control's geometry comes off [`ChartDoc::normalise_switches`], which the
//! chart pane writes as it draws, and the plot boxes it is held inside come off
//! [`MeridianApp::composed_plot_rects`] — two surfaces, so a control drawn
//! somewhere the plot is not fails here rather than needing an eye on a
//! screenshot.
//!
//! # What is covered and what is not
//!
//! Covered: which plots offer the control and which do not, where it sits
//! relative to the scale switch's own place, what it says on hover, what a
//! click writes into the spec, what the page then draws, that a brush swept
//! on a sibling plot afterwards leaves the choice standing, and that a press
//! on the control leaves the selected tile and brush state alone.
//!
//! Not covered here: the heights. `tests/grouped_histogram_shares.rs` is that
//! half — it reads the stack tops off the raster.

use crate::support::harness::housing;
use brightfield_protocol::layout::Flow;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::layout::{StackOffset, STACK_OFFSET_KEY};

/// The authored grouped fixture, opened as a document: the shape these tests'
/// claim is about, and the one no generated dashboard has. The generator
/// gives each tile a single column, so no tile it composes carries a colour
/// group.
fn grouped_fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/rect-bin-count-grouped-shares.yaml")
}

/// The housing sample without its coordinate pair, in a folder `TempDir`
/// holds: its hero is a histogram, which carries a scale switch.
fn no_coord_housing_boot() -> (tempfile::TempDir, Boot) {
    let dir = tempfile::tempdir().expect("tempdir for the no-coordinate sample");
    let raw = std::fs::read_to_string(housing()).expect("the sample reads");
    let mut lines = raw.lines();
    let header: Vec<&str> = lines.next().expect("a header").split(',').collect();
    let keep: Vec<usize> = (0..header.len())
        .filter(|&i| header[i] != "longitude" && header[i] != "latitude")
        .collect();
    let pick = |cells: Vec<&str>| keep.iter().map(|&i| cells[i]).collect::<Vec<_>>().join(",");
    let mut out = pick(header.clone());
    out.push('\n');
    for line in lines {
        out.push_str(&pick(line.split(',').collect()));
        out.push('\n');
    }
    let path = dir.path().join("housing_no_coordinates.csv");
    std::fs::write(&path, out).expect("the sample writes");
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens");
    (dir, boot)
}

fn grouped_boot() -> Boot {
    let path = grouped_fixture();
    let spec = path.to_str().expect("utf-8 example path");
    Boot::open(spec, Flow::Vertical, None).expect("the example opens")
}

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click is resolved against the widget id a *previous* frame registered —
/// `tests/tile_scale_switch.rs`'s harness, over this file's own assertions.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn open(boot: Boot) -> Self {
        let size = boot.window_size();
        let ctx = egui::Context::default();
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx,
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1)),
        };
        live.settle();
        if live.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            live.app.open_queue().ask_verb("show-chart");
            live.settle();
        }
        live
    }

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
    /// reason `tests/arrangement.rs` runs three.
    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    fn doc(&self) -> &ChartDoc {
        self.app.chart_doc()
    }

    /// The normalise control the page drew for its grouped plot, panicking with
    /// what was drawn instead — a dropped control fails with a sentence.
    fn control(&self) -> brightfield_shell::app::NormaliseSwitchDrawn {
        let drawn = self.doc().normalise_switches.clone();
        drawn.first().cloned().unwrap_or_else(|| {
            panic!(
                "no normalise control; the page drew {} plots and {} scale switches",
                self.doc().composed.plots.len(),
                self.doc().scale_switches.len()
            )
        })
    }

    /// Press and release the primary button over `pos`, as five frames: egui
    /// resolves a click against the widget id the previous frame registered,
    /// and the canvas reads its own press edge across frames.
    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![egui::Event::PointerMoved(pos), button(false)],
            Vec::new(),
            Vec::new(),
        ]);
    }

    /// A point `fraction` of the way across plot `plot`'s box, at its middle
    /// height — clear of the controls at its head, which sit in the top corner.
    fn at(&self, plot: usize, fraction: f32) -> egui::Pos2 {
        let rect = self.app.composed_plot_rects()[plot];
        egui::pos2(rect.left() + rect.width() * fraction, rect.center().y)
    }

    /// Sweep a brush across plot `plot` and release — the press, the move and
    /// the release are each a frame, because the canvas reads its own press
    /// edge across frames.
    fn brush(&mut self, plot: usize, from: f32, to: f32) {
        let start = self.at(plot, from);
        let end = self.at(plot, to);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerMoved(start), button(start, true)],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerMoved(end), button(end, false)],
            Vec::new(),
            Vec::new(),
        ]);
    }

    /// Throw the control to `state` and let the page settle.
    fn switch_to(&mut self, state: StackOffset) {
        let at = self
            .control()
            .states
            .iter()
            .find(|(s, _)| *s == state)
            .unwrap_or_else(|| panic!("the control offers no {state:?}"))
            .1
            .center();
        self.click(at);
    }

    /// The plot attribute the live spec now carries on the plot at `path`.
    fn attribute(&self, path: &str, key: &str) -> Option<brightfield_spec::ast::SpecValue> {
        let spec = self
            .doc()
            .live_dashboard()
            .expect("a live session")
            .spec()
            .clone();
        brightfield_spec::layout::collect_plot_nodes(&spec)
            .into_iter()
            .find(|(p, _)| p == path)
            .and_then(|(_, node)| node.attributes.get(key).cloned())
    }
}

/// Every text the frame painted, with its box — `tests/tile_scale_switch.rs`'s
/// reader, narrowed to what this file asks of it.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                text.galley.text().to_string(),
                egui::Rect::from_min_size(text.pos, text.galley.size()),
            )),
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

// ---------------------------------------------------------------------------
// Where it is offered: on a grouped plot, in its box, at the switch's own place; and
// nowhere on a page whose tiles carry no group.
// ---------------------------------------------------------------------------

/// **The grouped plot carries the control, inside its own box.**
///
/// Containment is the assertion: the control's rect comes off the chart pane's
/// own record and the plot's off [`MeridianApp::composed_plot_rects`], which
/// resolves a plot's two possible origins independently.
#[test]
fn a_grouped_histogram_carries_a_normalise_control_inside_its_own_box() {
    let mut live = Live::open(grouped_boot());
    live.settle();

    let control = live.control();
    assert_eq!(
        live.doc().normalise_switches.len(),
        1,
        "the fixture has one grouped plot and one control, not {:?}",
        live.doc().normalise_switches
    );
    assert_eq!(control.group, "site", "it names the column it splits by");

    let box_of = live.app.composed_plot_rects()[control.plot];
    assert!(
        box_of.contains_rect(control.rect),
        "the control at {:?} is outside its plot's box {box_of:?}",
        control.rect
    );

    // The scatter beside it carries no stack, so it is offered nothing.
    assert!(
        live.doc()
            .normalise_switches
            .iter()
            .all(|c| c.plot == control.plot),
        "a plot with no group was offered a control"
    );
}

/// **It stands where the scale switch stands** — the same inset from the head
/// of its own plot's box, so the two are one row of chrome rather than two.
///
/// This is the only reading of *beside the scale switch* a document can give
/// today: a plot carries a scale switch when the generator named it a tile, and
/// the generator gives each tile one column, so no plot has both at once. The
/// offset from the plot's own top-right corner is what the two share, and it is
/// read here off two different documents.
#[test]
fn the_normalise_control_sits_at_the_scale_switch_s_own_inset() {
    let mut grouped = Live::open(grouped_boot());
    grouped.settle();
    let control = grouped.control();
    let grouped_box = grouped.app.composed_plot_rects()[control.plot];

    let (_hold, boot) = no_coord_housing_boot();
    let mut housing = Live::open(boot);
    housing.settle();
    let switch = housing
        .doc()
        .scale_switches
        .first()
        .cloned()
        .expect("the histogram hero draws a scale switch");
    let switch_box = housing.app.composed_plot_rects()[switch.plot];

    assert!(
        (control.rect.top() - grouped_box.top() - (switch.rect.top() - switch_box.top())).abs()
            < 0.5,
        "the control's inset from its plot's head is {} and the switch's is {}",
        control.rect.top() - grouped_box.top(),
        switch.rect.top() - switch_box.top()
    );
    assert!(
        (control.rect.height() - switch.rect.height()).abs() < 0.5,
        "the two controls are one height: {} and {}",
        control.rect.height(),
        switch.rect.height()
    );
    assert!(
        (grouped_box.right() - control.rect.right() - (switch_box.right() - switch.rect.right()))
            .abs()
            < 0.5,
        "with no switch beside it the control takes the switch's own trailing \
         inset: {} against {}",
        grouped_box.right() - control.rect.right(),
        switch_box.right() - switch.rect.right()
    );
}

/// **It says what it is and whose it is**, in words the frame actually painted.
#[test]
fn the_control_offers_its_two_readings_and_names_its_column() {
    let mut live = Live::open(grouped_boot());
    live.settle();
    let control = live.control();

    assert_eq!(
        control.hover, "normalise: site",
        "the hover names the control and the column the bins are split by"
    );
    assert_eq!(
        control.states.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
        vec![StackOffset::None, StackOffset::Normalize],
        "two readings, counts first"
    );

    let painted = texts(&{
        let raw = egui::RawInput {
            screen_rect: Some(live.screen),
            ..Default::default()
        };
        live.ctx.run_ui(raw, |ui| live.app.draw(ui)).shapes
    });
    for word in ["count", "share"] {
        assert!(
            painted
                .iter()
                .any(|(t, r)| t == word && control.rect.expand(1.0).contains_rect(*r)),
            "the control's box holds no {word:?}; it painted {:?}",
            painted
                .iter()
                .filter(|(_, r)| control.rect.expand(1.0).contains_rect(*r))
                .map(|(t, _)| t.as_str())
                .collect::<Vec<_>>()
        );
    }
}

/// **A histogram hero with no colour group draws no normalise control.** The
/// housing sample without its coordinate pair opens on a histogram hero of
/// one column, so there is no stack to re-measure. The hero's scale switch is
/// what says the page drew its chrome at all, and it is drawn on the same
/// plot a normalise control would be, rather than this passing over a page
/// that drew nothing or over a map that carries neither.
#[test]
fn a_histogram_hero_with_no_colour_group_draws_no_normalise_control() {
    let (_hold, boot) = no_coord_housing_boot();
    let mut live = Live::open(boot);
    live.settle();
    let hero = &live.doc().composed.plots[0];
    assert!(
        hero.marks
            .contains(&brightfield_spec::vocab::MarkKind::RectY),
        "fixture check: the hero is not a histogram: {:?}",
        hero.marks
    );
    assert!(
        hero.group_column.is_none(),
        "fixture check: the hero carries a colour group"
    );
    assert!(
        live.doc().scale_switches.iter().any(|s| s.plot == 0),
        "fixture check: the histogram hero drew no scale switch, so the page drew no chrome"
    );
    assert!(
        live.doc().normalise_switches.is_empty(),
        "it drew {:?}",
        live.doc().normalise_switches
    );
}

// ---------------------------------------------------------------------------
// What a click does: it writes the plot's own spec, and the choice survives a brush.
// ---------------------------------------------------------------------------

/// **A click writes one key onto the clicked plot and leaves the rest alone.**
#[test]
fn a_click_writes_the_stack_offset_into_the_canonical_spec() {
    use brightfield_spec::ast::SpecValue;
    use brightfield_spec::layout::collect_plot_nodes;

    let mut live = Live::open(grouped_boot());
    live.settle();
    let control = live.control();
    let target = live.doc().composed.plots[control.plot].path.clone();

    // The fixture is authored WITH the offset, so the reading on screen is
    // shares and the click under test turns it off. The drawn record says so
    // before the click and the other way after it, which is the readback that
    // would not survive a control that reported the spec instead of the page.
    assert_eq!(control.active, StackOffset::Normalize);
    assert_eq!(
        live.attribute(&target, STACK_OFFSET_KEY),
        Some(SpecValue::String("normalize".to_string()))
    );

    let before = live
        .doc()
        .live_dashboard()
        .expect("a live session")
        .spec()
        .clone();
    live.switch_to(StackOffset::None);

    let after = live
        .doc()
        .live_dashboard()
        .expect("a live session")
        .spec()
        .clone();
    let was = collect_plot_nodes(&before);
    let now = collect_plot_nodes(&after);
    assert_eq!(was.len(), now.len(), "the edit is count-stable");

    let mut touched = Vec::new();
    for ((path_a, plot_a), (path_b, plot_b)) in was.iter().zip(now.iter()) {
        assert_eq!(path_a, path_b, "the plot order moved");
        assert_eq!(plot_a.items, plot_b.items, "{path_a}'s marks moved");
        if plot_a.attributes == plot_b.attributes {
            continue;
        }
        touched.push(path_a.clone());
        assert_eq!(
            path_a, &target,
            "the edit landed on {path_a} and not on the plot that was clicked"
        );
        assert_eq!(
            plot_b.attributes.len(),
            plot_a.attributes.len(),
            "the key was already there, so it was replaced and not added: \
             {:?} -> {:?}",
            plot_a.attributes,
            plot_b.attributes
        );
    }
    assert_eq!(
        touched,
        vec![target.clone()],
        "exactly one plot node changed"
    );
    assert_eq!(
        live.attribute(&target, STACK_OFFSET_KEY),
        Some(SpecValue::String("none".to_string())),
        "the plot's own spec carries the choice"
    );
    assert_eq!(
        live.control().active,
        StackOffset::None,
        "and the page redrew against it"
    );
}

/// **The choice survives a brush on a sibling plot.**
///
/// A brush rebuilds the page from the live spec, which is exactly where a
/// choice held in a view-local field rather than in the spec would be lost —
/// and it would be lost silently, because the control would still draw and
/// would simply read the other way.
#[test]
fn the_choice_survives_a_brush_on_a_sibling_plot() {
    use brightfield_spec::ast::SpecValue;

    let mut live = Live::open(grouped_boot());
    live.settle();
    let control = live.control();
    let target = live.doc().composed.plots[control.plot].path.clone();
    live.switch_to(StackOffset::None);
    assert_eq!(live.control().active, StackOffset::None);

    // The scatter is plot 0 and carries the interval brush. Sweep its middle.
    let scatter = live
        .doc()
        .composed
        .plots
        .iter()
        .position(|p| !p.gestures.is_empty())
        .expect("the fixture has a brushable sibling");
    assert_ne!(scatter, control.plot, "the brush is on the OTHER plot");
    live.brush(scatter, 0.2, 0.6);

    assert!(
        live.doc().composed.plots[scatter].committed_rect.is_some(),
        "fixture check: the sweep committed a selection on the sibling"
    );
    assert_eq!(
        live.attribute(&target, STACK_OFFSET_KEY),
        Some(SpecValue::String("none".to_string())),
        "the brush did not rewrite the plot's own key"
    );
    assert_eq!(
        live.control().active,
        StackOffset::None,
        "and the control still reads what was chosen"
    );
}

/// Minimal `ColumnFacts` for the first plot of a two-plot spec, so a press
/// the canvas heard, which selects the plot under it, has a column to move
/// off. One entry only: the page composes its first plot as a hero and every
/// plot past the list, so the grouped histogram is still drawn.
fn tile_facts(column: &str) -> brightfield_shell::one_step::ColumnFacts {
    brightfield_shell::one_step::ColumnFacts {
        column: column.to_string(),
        label: None,
        leaf: "INTEGER".to_string(),
        storage: "INTEGER".to_string(),
        tile: None,
        because: String::new(),
        paired: None,
        coordinate: false,
        rows: 29,
        nulls: 0,
        invalid: 0,
        min: None,
        max: None,
        moments: None,
        distinct: 0,
        distinct_approximate: false,
        top_values: Vec::new(),
        temporal: None,
        title: None,
        icon: None,
        representation: brightfield_shell::representation::Representation::default(),

        struct_path: Vec::new(),
    }
}

/// A two-plot spec whose grouped histogram carries both a normalise control
/// and an `intervalX` brush binding, so a press on the control would start a
/// brush and move the selected tile if `on_chrome` in `chart_item.rs` omitted
/// `doc.normalise_switches`.
fn brushable_grouped_boot() -> (tempfile::TempDir, Boot) {
    let dir = tempfile::tempdir().expect("tempdir for brushable grouped spec");
    let path = dir.path().join("grouped_brushable.yaml");
    let yaml = r#"params:
  brush: { select: crossfilter }
data:
  readings:
    - { hour: 1,  depth: 2,  site: harbour }
    - { hour: 2,  depth: 4,  site: harbour }
    - { hour: 3,  depth: 6,  site: harbour }
    - { hour: 4,  depth: 8,  site: harbour }
    - { hour: 5,  depth: 3,  site: quarry }
    - { hour: 6,  depth: 7,  site: quarry }
    - { hour: 7,  depth: 5,  site: ridge }
    - { hour: 8,  depth: 12, site: harbour }
    - { hour: 9,  depth: 11, site: quarry }
    - { hour: 10, depth: 13, site: quarry }
    - { hour: 11, depth: 15, site: quarry }
    - { hour: 12, depth: 17, site: quarry }
    - { hour: 13, depth: 19, site: quarry }
    - { hour: 14, depth: 14, site: ridge }
    - { hour: 15, depth: 16, site: ridge }
    - { hour: 16, depth: 22, site: harbour }
    - { hour: 17, depth: 24, site: harbour }
    - { hour: 18, depth: 26, site: quarry }
    - { hour: 19, depth: 21, site: ridge }
    - { hour: 20, depth: 23, site: ridge }
    - { hour: 21, depth: 25, site: ridge }
    - { hour: 22, depth: 32, site: harbour }
    - { hour: 23, depth: 34, site: quarry }
    - { hour: 24, depth: 36, site: ridge }
    - { hour: 25, depth: 42, site: harbour }
    - { hour: 26, depth: 44, site: harbour }
    - { hour: 27, depth: 46, site: harbour }
    - { hour: 28, depth: 52, site: ridge }
    - { hour: 29, depth: 54, site: ridge }
hconcat:
  - plot:
      - mark: dot
        data: { from: readings, filterBy: $brush }
        x: hour
        y: depth
    width: 320
    height: 320
  - plot:
      - mark: rectY
        data: { from: readings }
        x: { bin: depth }
        y: { count: }
        fill: site
      - mark: rectY
        data: { from: readings, filterBy: $brush }
        x: { bin: depth }
        y: { count: }
        fill: site
      - select: intervalX
        as: $brush
      - legend: color
    stackOffset: normalize
    width: 320
    height: 320
"#;
    std::fs::write(&path, yaml).expect("write brushable grouped spec");
    let spec = path.to_str().expect("utf-8 spec path");
    let boot = Boot::open(spec, Flow::Vertical, None).expect("brushable grouped spec opens");
    (dir, boot)
}

/// **A press that lands on the normalise control is not a press on the canvas.**
///
/// The sibling of `a_press_on_the_switch_is_not_a_press_on_the_canvas` in
/// `tests/tile_scale_switch.rs`. Without `doc.normalise_switches` in the
/// `on_chrome` gate of `drive_gestures`, pressing the control on a brushable
/// grouped plot starts a brush drag under the control, and a press between
/// its segments clears the plot's committed brush.
#[test]
fn a_press_on_the_normalise_control_is_not_a_press_on_the_canvas() {
    let (_hold, boot) = brushable_grouped_boot();
    let mut live = Live::open(boot);
    live.settle();

    let control = live.control();
    assert_eq!(control.plot, 1, "the grouped histogram is plot 1");
    assert_eq!(control.active, StackOffset::Normalize);
    // The first plot's column selected first, so a press the canvas heard,
    // which selects the plot under it and so drops a selection by name, shows
    // as the selection moving. Selected by name, with no tile columns, so
    // the authored page still composes both its plots.
    live.app
        .chart_doc_mut()
        .set_column_facts(&[tile_facts("hour")]);
    live.settle();
    assert_eq!(
        live.control().plot,
        1,
        "fixture check: the grouped plot is still drawn"
    );
    live.app.chart_doc_mut().select_column("hour");
    assert_eq!(
        live.doc().selected_column_name(),
        Some("hour"),
        "fixture check: no column is selected, so the press below could select none and pass"
    );
    assert!(
        !live.doc().composed.plots[control.plot].gestures.is_empty(),
        "fixture check: the grouped plot carries a live brush binding"
    );

    // Press the `count` segment of plot 1's normalise control and inspect the
    // press frame before releasing: the brush state may not move.
    let count_pos = control
        .states
        .iter()
        .find(|(s, _)| *s == StackOffset::None)
        .expect("the control offers count")
        .1
        .center();
    let button = |pressed| egui::Event::PointerButton {
        pos: count_pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    live.run(vec![
        vec![egui::Event::PointerMoved(count_pos)],
        vec![egui::Event::PointerMoved(count_pos), button(true)],
    ]);
    assert_eq!(
        live.doc().selected_column_name(),
        Some("hour"),
        "the press on the normalise control selected the plot under it"
    );
    assert!(
        live.doc().gesture_ink.is_none(),
        "the press on the normalise control started a brush: {:?}",
        live.doc().gesture_ink
    );

    // Release and settle: the control threw to counts, while the brush state
    // remains unchanged.
    live.run(vec![
        vec![egui::Event::PointerMoved(count_pos), button(false)],
        Vec::new(),
        Vec::new(),
    ]);
    assert_eq!(
        live.control().active,
        StackOffset::None,
        "the click still threw the normalise control"
    );
    assert!(
        live.doc().selection_sql().is_none(),
        "throwing the normalise control committed {:?}",
        live.doc().selection_sql()
    );
    assert!(
        live.doc().composed.plots[control.plot]
            .committed_rect
            .is_none(),
        "throwing the normalise control committed a brush rectangle"
    );

    // With a brush already committed on the grouped plot, a press on the
    // normalise control must not clear the committed brush.
    live.brush(control.plot, 0.2, 0.6);
    let committed_sql = live.doc().selection_sql();
    assert!(
        committed_sql.is_some(),
        "fixture check: the sweep on the grouped plot committed a brush"
    );
    assert!(
        live.doc().composed.plots[control.plot]
            .committed_rect
            .is_some(),
        "fixture check: the grouped plot holds a committed brush rectangle"
    );

    // Click the control's centre (between the two segments, inside `rect`),
    // which does not throw the switch and therefore would clear plot 1's brush
    // through `resolve_gesture` if `on_chrome` missed `normalise_switches`.
    let mid = live.control().rect.center();
    live.click(mid);
    assert_eq!(
        live.doc().selection_sql(),
        committed_sql,
        "a press on the normalise control changed the committed brush"
    );
    assert!(
        live.doc().composed.plots[control.plot]
            .committed_rect
            .is_some(),
        "a press on the normalise control cleared the committed brush rectangle"
    );
}

/// **A long or wrapped plot title never collides with the normalise control**:
/// when the title reaches into the head corner where `count · share` would
/// otherwise sit, the control drops below the title's measured ink box while
/// staying above the plot frame and clickable.
#[test]
fn a_long_titled_grouped_histogram_places_normalise_control_below_its_title() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("tile_normalise_switch")
        .join("long_title");
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let spec_path = dir.join("grouped_long_title.yaml");
    let spec = "\
data:
  orders:
    - { month: 0, customer: returning }
    - { month: 0, customer: new }
    - { month: 1, customer: returning }
    - { month: 2, customer: returning }
    - { month: 2, customer: new }
    - { month: 3, customer: returning }
plot:
  - mark: rectY
    data: { from: orders }
    x: { bin: month, steps: 4 }
    y: { count: }
    fill: customer
  - legend: color
title: \"The regulars carry this shop: in every full month of 2011, returning customers placed 77% to 87% of orders, November's peak included. Data: Chen (2012), UCI Machine Learning Repository, CC BY 4.0\"
width: 680
height: 400
";
    std::fs::write(&spec_path, spec).expect("write grouped spec");
    let boot = Boot::open(spec_path.to_str().expect("utf-8"), Flow::Vertical, None)
        .expect("long-titled grouped spec opens");

    let mut live = Live::open(boot);
    live.settle();

    let control = live.control();
    let plot_box = live.app.composed_plot_rects()[control.plot];
    let (plot_path, title_box, frame_top) = {
        let plot_handle = &live.doc().composed.plots[control.plot];
        (
            plot_handle.path.clone(),
            plot_handle
                .title_box
                .expect("a titled plot records its heading box"),
            plot_box.top() + plot_handle.layout.plot_y_start() as f32,
        )
    };

    assert!(
        plot_box.contains_rect(control.rect),
        "control {:?} must remain inside plot box {plot_box:?}",
        control.rect
    );
    let title_bottom = plot_box.top() + title_box.y1 as f32;
    assert!(
        control.rect.top() > title_bottom,
        "control top {} must sit strictly below the wrapped title bottom {title_bottom}",
        control.rect.top()
    );
    assert!(
        control.rect.bottom() <= frame_top,
        "control bottom {} must stay above the plot frame top {frame_top}",
        control.rect.bottom()
    );

    // Clicking the dropped control still toggles `stackOffset: normalize`.
    live.switch_to(StackOffset::Normalize);
    assert_eq!(
        live.control().active,
        StackOffset::Normalize,
        "clicking the dropped normalise control switches to share"
    );
    assert_eq!(
        live.attribute(&plot_path, STACK_OFFSET_KEY),
        Some(brightfield_spec::ast::SpecValue::String(
            "normalize".to_string()
        ))
    );

    // When a plot with a long title declares `marginTop: 0`, there is no clear
    // margin between the heading and the plot frame, so the control is omitted
    // rather than overlapping either the heading or the data area.
    let tight_path = dir.join("grouped_long_title_tight_margin.yaml");
    std::fs::write(&tight_path, format!("{spec}marginTop: 0\n")).expect("write tight-margin spec");
    let tight_boot = Boot::open(tight_path.to_str().expect("utf-8"), Flow::Vertical, None)
        .expect("tight-margin grouped spec opens");
    let mut tight = Live::open(tight_boot);
    tight.settle();
    assert!(
        tight.doc().normalise_switches.is_empty(),
        "tight top margin should omit the dropped normalise control rather than overlap the frame: {:?}",
        tight.doc().normalise_switches
    );
}

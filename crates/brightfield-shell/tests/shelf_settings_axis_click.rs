//! **A click on a part of an axis opens the Inspector's Change section on that
//! axis, with what the part could become at the top.**
//!
//! The title leads with rewording it, the tick labels with their formats and the
//! axis line with where it starts and ends. The parts are the rects the render
//! crate reports from the axes it drew, carried on the plot's handle; these
//! tests click the middle of each in a headless window over the housing sample
//! and read the section the window then holds.
//!
//! Three things keep a click off the axes. A press where a mark is under the
//! pointer is the mark's, even inside the axis line's reach into the data area.
//! A window that draws no shelf band has no axes that are targets. And a press
//! on no axis part is not heard by them at all.

use crate::support::harness::{button, housing, key_down};
use brightfield_render::channel::Channel;
use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::outcomes::Part;
use brightfield_shell::pipeline::{live_spec, AxisPart, PlotHandle};
use brightfield_shell::shelf::{ColumnList, ListTab, FORMAT_ROW, RANGE_ROW, TITLE_ROW};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

/// The crossfilter example, whose hero is a dot plot with an x-range brush. A
/// window over it holds a chart and no data grid, so it carves no shelf band.
fn crossfilter_boot(live_dashboard: bool) -> Boot {
    let path = crossfilter_path();
    let (live, composed) = crossfilter_live();
    let mut boot = Boot::charts(composed);
    if live_dashboard {
        boot.live = Some(live);
        boot.spec_path = Some(path);
    }
    boot
}

fn crossfilter_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/crossfilter.yaml")
}

/// The crossfilter example loaded live: the session behind it and the composed
/// page.
fn crossfilter_live() -> (
    brightfield_shell::pipeline::LiveDashboard,
    brightfield_shell::pipeline::Composed,
) {
    live_spec(crossfilter_path().to_str().expect("utf-8 path")).expect("the example loads live")
}

/// One headless window over the housing sample, the hero's pane focused, and the
/// hero turned to a plot with axes by keeping `median_income` on x.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn open() -> Self {
        let boot =
            Boot::data_file(housing().to_str().expect("utf-8 path")).expect("the sample opens");
        let mut win = Self::over(boot);
        win.keep_income_on_x();
        win
    }

    /// One headless window over `boot`, settled, the hero's pane focused.
    fn over(boot: Boot) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
        };
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            win.app.open_queue().ask_verb("cycle-spine-width");
            win.settle();
        }
        assert!(
            win.app.focus_pane(PaneKey::new(CHART)),
            "the pane takes focus"
        );
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui))
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn type_letter(&mut self, key: egui::Key, text: &str) {
        self.run(vec![key_down(key), egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_down(key)]);
        self.run(Vec::new());
    }

    /// The pointer moved to `at` and the frames after it settled.
    fn point(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.settle();
    }

    /// A click at `at`: the pointer moved there, pressed, released, and the
    /// frames after it settled.
    fn click(&mut self, at: egui::Pos2) {
        self.point(at);
        self.run(vec![button(at, true)]);
        self.run(vec![button(at, false)]);
        self.settle();
    }

    /// `e`, `x`, up to `median_income`, `Enter`: a plot with axes to click on.
    fn keep_income_on_x(&mut self) {
        self.type_letter(egui::Key::E, "e");
        self.type_letter(egui::Key::X, "x");
        for _ in 0..12 {
            if self
                .list()
                .is_some_and(|l| l.cursor() == Some("median_income"))
            {
                break;
            }
            self.type_letter(egui::Key::K, "k");
        }
        self.press(egui::Key::Enter);
        self.settle();
        assert!(self.list().is_none(), "keeping a column closes the list");
    }

    fn list(&self) -> Option<&ColumnList> {
        self.app.protocol_model().column_list()
    }

    fn hero(&self) -> &PlotHandle {
        &self.app.chart_doc().composed.plots[0]
    }

    /// The hero's placed tile in window space: its top-left corner, to which
    /// the tile-local rects the render crate reports are added.
    fn tile_origin(&self) -> egui::Pos2 {
        self.app
            .composed_plot_rects()
            .first()
            .expect("the hero drew")
            .min
    }

    /// A point in window space from one in the hero's tile.
    fn at(&self, local: kurbo::Point) -> egui::Pos2 {
        self.tile_origin() + egui::vec2(local.x as f32, local.y as f32)
    }

    /// The point to click for `part` of `channel`'s axis: the middle of the
    /// part's rect, except the axis line's, which is taken outside the data
    /// area, on the tick marks' side, where no mark can be under the pointer.
    fn part(&self, channel: Channel, part: AxisPart) -> egui::Pos2 {
        let axes = self.hero().axes;
        let axis = match channel {
            Channel::X => axes.x,
            _ => axes.y,
        }
        .expect("the hero drew that axis");
        let rect = match part {
            AxisPart::Title => axis.title.expect("the axis is titled"),
            AxisPart::Labels => axis.labels.expect("the axis is labelled"),
            AxisPart::Line => axis.line,
        };
        let mut at = rect.center();
        if part == AxisPart::Line {
            // x's line strip runs from 8 px inside the data area to 5 px below
            // it, and y's from 8 px left of it to 8 px right.
            match channel {
                Channel::X => at.y = rect.y1 - 2.0,
                _ => at.x = rect.x0 + 3.0,
            }
        }
        self.at(at)
    }

    /// The part the Change section is open on.
    fn changing(&self) -> Option<Part> {
        self.app.change_section().map(|c| c.part())
    }

    /// The id of the outcome the open section lists first.
    fn leads_with(&self) -> String {
        self.app
            .change_section()
            .and_then(|c| c.shown().next())
            .map(|o| o.id.clone())
            .expect("the section lists an outcome")
    }

    /// Two points three pixels inside the data area along x's line, found by
    /// resting the pointer along it: one where the hover reads a dot, and one
    /// where it reads none.
    fn dot_and_gap_on_x_line(&mut self) -> (egui::Pos2, egui::Pos2) {
        let axis = self.hero().axes.x.expect("x drew an axis");
        let y = axis.line.y1 - 5.0 - 3.0;
        let mut on_mark = None;
        let mut off_mark = None;
        let mut x = axis.line.x0 + 2.0;
        while x < axis.line.x1 && (on_mark.is_none() || off_mark.is_none()) {
            let at = self.at(kurbo::Point::new(x, y));
            self.point(at);
            let read = self.app.chart_doc().hover_readout.is_some();
            match (read, on_mark.is_some(), off_mark.is_some()) {
                (true, false, _) => on_mark = Some(at),
                (false, _, false) => off_mark = Some(at),
                _ => {}
            }
            x += 6.0;
        }
        (
            on_mark.expect("fixture check: a dot lies 3 px inside the data area at the x line"),
            off_mark.expect("fixture check: some of that strip has no dot under it"),
        )
    }

    /// A press at `press` and a drag into the plot, the button left down: the
    /// point dragged to, and the ink the canvas's brush records for the sweep,
    /// which is `None` when the press did not reach the canvas.
    fn sweep_from(&mut self, press: egui::Pos2) -> (egui::Pos2, Option<egui::Rect>) {
        let area = self.hero().data_area();
        let tile = self.hero().rect;
        let to = self.tile_origin()
            + egui::vec2(
                (area.x - tile.x + area.width * 0.75) as f32,
                (area.y - tile.y + area.height * 0.5) as f32,
            );
        let midway = press + (to - press) * 0.5;
        self.run(vec![egui::Event::PointerMoved(press)]);
        self.run(vec![button(press, true)]);
        self.run(vec![egui::Event::PointerMoved(midway)]);
        self.run(vec![egui::Event::PointerMoved(to)]);
        // Read with the button still down: the ink is an uncommitted sweep's.
        (to, self.app.chart_doc().gesture_ink)
    }
}

/// Whether `id` is an outcome of `part` of the axis named `axis`.
fn is_of(axis: &str, part: AxisPart, id: &str) -> bool {
    let Some(name) = id.strip_prefix(axis).and_then(|r| r.strip_prefix('-')) else {
        return false;
    };
    match part {
        AxisPart::Title => name == "title",
        AxisPart::Labels => name.starts_with("format-") || name.starts_with("ticks-"),
        AxisPart::Line => ["zero", "fit", "ends", "log", "linear", "reverse"].contains(&name),
    }
}

/// A click on each part of x opens the Change section on x, that part's
/// outcomes first, and leaves the shelf's list shut.
#[test]
fn a_click_on_each_part_of_x_opens_what_it_could_become() {
    for part in [AxisPart::Labels, AxisPart::Title, AxisPart::Line] {
        let mut win = Window::open();
        let at = win.part(Channel::X, part);
        win.click(at);
        assert_eq!(win.changing(), Some(Part::X), "x's {part:?} at {at:?}");
        let first = win.leads_with();
        assert!(is_of("x", part, &first), "x's {part:?} led with {first}");
        assert!(win.list().is_none(), "the shelf's list opened as well");
    }
}

/// The same for y, whose parts are laid out the other way round: its title is
/// rotated, its labels are right-aligned and its line's strip reaches right.
#[test]
fn a_click_on_each_part_of_y_opens_what_it_could_become() {
    for part in [AxisPart::Labels, AxisPart::Title, AxisPart::Line] {
        let mut win = Window::open();
        let at = win.part(Channel::Y, part);
        win.click(at);
        assert_eq!(win.changing(), Some(Part::Y), "y's {part:?} at {at:?}");
        let first = win.leads_with();
        assert!(is_of("y", part, &first), "y's {part:?} led with {first}");
    }
}

/// With the inspector rail shut, a click on an axis opens it for the section,
/// and Esc shuts it again.
#[test]
fn a_shut_rail_opens_for_the_section_and_shuts_after_it() {
    let mut win = Window::open();
    if !win.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL) {
        let collapse = win
            .app
            .rail_collapse_rect(arrangement::INSPECTOR_RAIL)
            .expect("the inspector rail drew a collapse control")
            .center();
        win.click(collapse);
        win.settle();
    }
    assert!(
        win.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL),
        "fixture check: the rail is shut"
    );

    let at = win.part(Channel::X, AxisPart::Labels);
    win.click(at);
    assert_eq!(win.changing(), Some(Part::X));
    assert!(!win.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL));

    win.press(egui::Key::Escape);
    win.settle();
    assert_eq!(win.changing(), None);
    assert!(win.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL));
}

/// Where the axis line's strip reaches into the data area, a mark under the
/// pointer takes the click: it opens what the marks could become, while the same
/// strip where no mark is opens the axis's.
#[test]
fn a_mark_in_the_axis_lines_reach_takes_the_click() {
    let mut win = Window::open();
    let (on_mark, off_mark) = win.dot_and_gap_on_x_line();

    win.click(on_mark);
    assert_eq!(
        win.changing(),
        Some(Part::Marks),
        "a click on a dot 3 px inside the data area at {on_mark:?}"
    );
    win.click(off_mark);
    assert_eq!(
        win.changing(),
        Some(Part::X),
        "the control: the same strip with no dot under the pointer at {off_mark:?}"
    );
}

/// The other half of the same rule: a press on that dot is the canvas's, so the
/// canvas hears it. A drag from the dot records the canvas's brush ink, which an
/// axis press never does, and then the same drag from the strip where no dot is
/// records none.
#[test]
fn a_press_on_a_mark_in_the_axis_lines_reach_starts_the_canvas_brush() {
    let mut win = Window::open();
    let (on_mark, off_mark) = win.dot_and_gap_on_x_line();

    let (to, ink) = win.sweep_from(off_mark);
    assert_eq!(
        ink, None,
        "the control: a press on the strip where no dot is at {off_mark:?} is an axis press, which starts no brush"
    );
    win.run(vec![button(to, false)]);
    win.settle();

    let (to, ink) = win.sweep_from(on_mark);
    let ink = ink.expect("a press on a dot 3 px inside the data area started the canvas's brush");
    assert!(
        ink.width() > 1.0,
        "the drag from {on_mark:?} to {to:?} recorded {ink:?}, which does not follow the pointer"
    );
    win.run(vec![button(to, false)]);
}

/// A window that draws no shelf band has no axes that are targets, and a click
/// where the axis line's strip is opens nothing; draw the band and the same click
/// opens the axis's section.
#[test]
fn with_no_band_drawn_the_axes_are_not_targets() {
    let mut win = Window::open();
    let at = win.part(Channel::X, AxisPart::Line);

    win.app.set_shelf_band_drawn(false);
    win.settle();
    assert!(!win.app.chart_doc().axis_targets_live);
    win.click(at);
    assert_eq!(win.changing(), None, "a click opened it with no band");

    win.app.set_shelf_band_drawn(true);
    win.settle();
    assert!(win.app.chart_doc().axis_targets_live);
    win.click(at);
    assert_eq!(
        win.changing(),
        Some(Part::X),
        "the control: the same click with the band drawn"
    );
}

/// A document with no live dashboard behind it, a picture shown as published,
/// has no band and no axes that are targets: a click on x's tick labels opens
/// nothing. The handle reports a part at the point clicked, so the click is aimed
/// at a real part and the absence of a band is what keeps it the canvas's.
#[test]
fn a_document_with_no_live_dashboard_has_no_axis_targets() {
    let mut win = Window::over(crossfilter_boot(false));
    assert!(
        win.app.chart_doc().live_dashboard().is_none(),
        "fixture check: nothing is live behind this document"
    );

    let hero = win.hero();
    let labels = hero.axes.x.and_then(|x| x.labels).expect("x drew labels");
    let page = kurbo::Point::new(
        hero.rect.x + labels.center().x,
        hero.rect.y + labels.center().y,
    );
    assert_eq!(
        hero.axis_part_at(page).map(|hit| (hit.channel, hit.part)),
        Some((Channel::X, AxisPart::Labels)),
        "fixture check: the point clicked is on x's labels"
    );

    let at = win.part(Channel::X, AxisPart::Labels);
    win.click(at);
    assert_eq!(win.changing(), None, "a click opened it at {at:?}");
    assert!(
        !win.app.chart_doc().axis_targets_live,
        "the axes are targets where a band is drawn, and none is drawn here"
    );
}

/// With no band drawn, a press on an axis part is the canvas's as it is today: a
/// press on x's tick labels and a drag into the plot sweeps the plot's x-range
/// brush. Were the axes targets without a band, the press would be an axis press,
/// which starts no brush, and the drag would record no ink.
#[test]
fn with_no_band_drawn_a_press_on_an_axis_part_starts_the_canvas_brush() {
    let mut win = Window::over(crossfilter_boot(true));
    win.app.set_shelf_band_drawn(false);
    win.settle();
    assert!(
        win.app.chart_doc().live_dashboard().is_some(),
        "fixture check: a live dashboard, so a press can start a brush"
    );
    assert!(!win.app.chart_doc().axis_targets_live);

    let press = win.part(Channel::X, AxisPart::Labels);
    let (to, ink) = win.sweep_from(press);
    let ink = ink.expect("a press on x's labels started the canvas's brush");
    assert!(
        ink.width() > 1.0,
        "the drag from {press:?} to {to:?} recorded {ink:?}, which does not follow the pointer"
    );
    win.run(vec![button(to, false)]);
    win.settle();
    assert_eq!(
        win.changing(),
        None,
        "a sweep from an axis part opened the section"
    );
}

/// A window that drew the band and then takes a picture that draws none hands
/// the picture's axes back to the canvas. The band is carved by the pane-group
/// layouts only, so a frame of one picture never reaches the code that sets the
/// flag, and a flag left standing from the banded frame would have a press on
/// x's tick labels taken as an axis press the canvas never hears: no brush.
/// The document is swapped in the two calls a start opening makes.
#[test]
fn a_bandless_picture_opened_in_a_banded_window_keeps_the_canvas_brush() {
    let mut win = Window::open();
    assert!(
        win.app.chart_doc().axis_targets_live && win.app.shelf_drawn().is_some(),
        "fixture check: the window drew the band, so the axes were targets"
    );

    let (live, composed) = crossfilter_live();
    win.app.open_chart(composed);
    win.app.chart_doc_mut().attach_live(live);
    win.settle();
    assert!(
        win.app.shelf_drawn().is_none() && win.app.chart_doc().stacked_tiles().is_none(),
        "fixture check: the swapped-in picture is one pane and draws no band"
    );
    assert!(
        !win.app.chart_doc().axis_targets_live,
        "the axes were targets with no band drawn after the swap"
    );

    let press = win.part(Channel::X, AxisPart::Labels);
    let (to, ink) = win.sweep_from(press);
    let ink = ink.expect("a press on x's labels started the canvas's brush after the swap");
    assert!(
        ink.width() > 1.0,
        "the drag from {press:?} to {to:?} recorded {ink:?}, which does not follow the pointer"
    );
    win.run(vec![button(to, false)]);
    win.settle();
    assert_eq!(
        win.changing(),
        None,
        "a sweep from an axis part opened the section"
    );
}

/// A click that lands on no axis part, in the middle of the plot's data area
/// where no part reaches, is not an axis's.
#[test]
fn a_click_on_no_axis_part_is_not_an_axiss() {
    let mut win = Window::open();
    let area = win.hero().data_area();
    let centre = win.tile_origin()
        + egui::vec2(
            (area.x - win.hero().rect.x + area.width / 2.0) as f32,
            (area.y - win.hero().rect.y + area.height / 2.0) as f32,
        );
    win.click(centre);
    assert!(
        matches!(win.changing(), Some(Part::Marks | Part::Space)),
        "the middle of the plot opened {:?}",
        win.changing()
    );
}

/// The hit test on the handle: the parts are tried x's title, labels and line,
/// then y's, and a point on none answers none.
#[test]
fn the_handle_names_the_part_under_a_point() {
    let win = Window::open();
    let hero = win.hero();
    let origin = kurbo::Point::new(hero.rect.x, hero.rect.y);
    let axes = hero.axes;
    let x = axes.x.expect("x drew an axis");
    let y = axes.y.expect("y drew an axis");
    let page = |p: kurbo::Point| kurbo::Point::new(origin.x + p.x, origin.y + p.y);

    let hit = |p: kurbo::Point| hero.axis_part_at(page(p));
    let labels = hit(x.labels.expect("labels").center()).expect("a hit on x's labels");
    assert_eq!(
        (labels.channel, labels.part),
        (Channel::X, AxisPart::Labels)
    );
    assert!(!labels.in_data_area);
    let title = hit(x.title.expect("title").center()).expect("a hit on x's title");
    assert_eq!((title.channel, title.part), (Channel::X, AxisPart::Title));
    let top = hit(kurbo::Point::new(x.line.center().x, x.line.y0 + 1.0)).expect("x's reach");
    assert_eq!((top.channel, top.part), (Channel::X, AxisPart::Line));
    assert!(top.in_data_area, "the line's reach is inside the data area");
    let left = hit(y.labels.expect("labels").center()).expect("a hit on y's labels");
    assert_eq!((left.channel, left.part), (Channel::Y, AxisPart::Labels));
    let corner = hit(kurbo::Point::new(x.line.x0 + 1.0, x.line.y0 + 1.0)).expect("the corner");
    assert_eq!(
        (corner.channel, corner.part),
        (Channel::X, AxisPart::Line),
        "where the two lines' reaches overlap, x has it"
    );
    assert_eq!(hit(kurbo::Point::new(-5.0, -5.0)), None);
}

/// The hero's data area in window-space logical points.
fn hero_data_rect(win: &Window) -> egui::Rect {
    let raster = win.app.chart_doc().raster_rect.expect("the hero rastered");
    let area = win.hero().data_area();
    egui::Rect::from_min_size(
        raster.min + egui::vec2(area.x as f32, area.y as f32),
        egui::vec2(area.width as f32, area.height as f32),
    )
}

/// Whether two rectangles overlap in their interior (touching edges count as
/// disjoint, since the axis bar and line tint meet the axis line from outside).
fn overlaps_interior(a: egui::Rect, b: egui::Rect) -> bool {
    let inter = a.intersect(b);
    inter.width() > 0.01 && inter.height() > 0.01
}

/// Hovering each of the six axis parts (x and y title, tick labels and line)
/// draws a tint over that part, a 2 px channel-hue bar along the axis line, and
/// an action tooltip naming the row, its resolved value and its keys — all
/// strictly outside the plot's data area, and clearing once the pointer leaves.
#[test]
fn hovering_each_part_of_x_and_y_draws_tint_bar_and_tooltip_outside_data_area() {
    let mut win = Window::open();
    // Leave the shelf band so the canvas holds focus at rest.
    win.press(egui::Key::Escape);
    win.settle();
    assert!(!win.app.chart_doc().shelf_holds_keys);
    let data = hero_data_rect(&win);

    for (channel, expected_keys) in [(Channel::X, "e x Tab"), (Channel::Y, "e y Tab")] {
        for (part, expected_row) in [
            (AxisPart::Title, TITLE_ROW),
            (AxisPart::Labels, FORMAT_ROW),
            (AxisPart::Line, RANGE_ROW),
        ] {
            let at = win.part(channel, part);
            win.point(at);
            let hovered = win
                .app
                .chart_doc()
                .axis_chrome
                .hovered
                .clone()
                .unwrap_or_else(|| {
                    panic!("hovering {channel:?} {part:?} at {at:?} drew no axis hover chrome")
                });
            assert_eq!((hovered.channel, hovered.part), (channel, part));
            assert_eq!(hovered.keys.as_deref(), Some(expected_keys));
            assert!(
                hovered.action == expected_row
                    || hovered
                        .action
                        .starts_with(&format!("{expected_row} \u{00b7} ")),
                "{channel:?} {part:?}: unexpected tooltip action {:?}",
                hovered.action
            );
            assert!(
                !overlaps_interior(hovered.tint, data),
                "{channel:?} {part:?}: tint {:?} entered data area {data:?}",
                hovered.tint
            );
            assert!(
                !overlaps_interior(hovered.bar, data),
                "{channel:?} {part:?}: bar {:?} entered data area {data:?}",
                hovered.bar
            );
            assert!(
                !overlaps_interior(hovered.tooltip, data),
                "{channel:?} {part:?}: tooltip {:?} entered data area {data:?}",
                hovered.tooltip
            );
            match channel {
                Channel::X => {
                    assert!(
                        (hovered.bar.height() - brightfield_shell::chart_item::AXIS_BAR_WIDTH)
                            .abs()
                            < 0.01,
                        "x bar height {:?}",
                        hovered.bar
                    );
                    assert!((hovered.bar.top() - data.bottom()).abs() < 0.5);
                }
                _ => {
                    assert!(
                        (hovered.bar.width() - brightfield_shell::chart_item::AXIS_BAR_WIDTH).abs()
                            < 0.01,
                        "y bar width {:?}",
                        hovered.bar
                    );
                    assert!((hovered.bar.right() - data.left()).abs() < 0.5);
                }
            }
            assert!(
                win.app.chart_doc().hover_readout.is_none(),
                "{channel:?} {part:?}: data hover readout stacked with axis tooltip"
            );
        }
    }

    // Collapsing the navigator rail narrows the left margin; hovering y still
    // keeps its tooltip outside the data area.
    let collapse = win
        .app
        .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
        .expect("navigator rail collapse control")
        .center();
    win.click(collapse);
    win.settle();
    let collapsed_data = hero_data_rect(&win);
    let y_title = win.part(Channel::Y, AxisPart::Title);
    win.point(y_title);
    let hovered = win
        .app
        .chart_doc()
        .axis_chrome
        .hovered
        .clone()
        .expect("hovering y title with rail shut drew axis chrome");
    assert!(
        !overlaps_interior(hovered.tooltip, collapsed_data),
        "collapsed rail y tooltip {:?} entered data area {collapsed_data:?}",
        hovered.tooltip
    );

    // Moving into the empty middle of the plot clears axis hover chrome.
    win.point(collapsed_data.center());
    assert!(
        win.app.chart_doc().axis_chrome.hovered.is_none(),
        "axis hover chrome stayed up off the axis"
    );
}

/// Inside the axis line's 8 px reach into the data area, hovering a mark yields
/// to the mark (data readout, no axis chrome), while hovering an empty gap
/// shows the axis line's tint, bar and tooltip — all drawn strictly outside the
/// data area.
#[test]
fn hovering_the_axis_lines_reach_respects_marks_and_draws_nothing_inside_data() {
    let mut win = Window::open();
    let data = hero_data_rect(&win);
    let (on_mark, off_mark) = win.dot_and_gap_on_x_line();

    win.point(on_mark);
    assert!(
        win.app.chart_doc().hover_readout.is_some(),
        "fixture check: dot at {on_mark:?} raises data readout"
    );
    assert!(
        win.app.chart_doc().axis_chrome.hovered.is_none(),
        "a mark in the line's reach must suppress axis hover chrome"
    );

    win.point(off_mark);
    assert!(win.app.chart_doc().hover_readout.is_none());
    let hovered = win
        .app
        .chart_doc()
        .axis_chrome
        .hovered
        .clone()
        .expect("an empty gap in x line's reach shows line hover chrome");
    assert_eq!(
        (hovered.channel, hovered.part),
        (Channel::X, AxisPart::Line)
    );
    assert!(
        !overlaps_interior(hovered.tint, data)
            && !overlaps_interior(hovered.bar, data)
            && !overlaps_interior(hovered.tooltip, data),
        "line reach hover drew inside data area {data:?}: {hovered:?}"
    );
}

/// Opening x's or y's shelf list draws the 2 px channel-hue marker along that
/// axis line's outer edge across every tab (columns, settings and set), moves
/// to the other axis when switched, hides for colour (which rings the legend),
/// and clears on Esc.
#[test]
fn opening_an_axis_list_draws_the_axis_marker_and_clears_on_close() {
    let mut win = Window::open();
    let data = hero_data_rect(&win);
    assert!(win.app.chart_doc().axis_chrome.open_marker.is_none());

    // Open x's list on columns, then step through settings and set.
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    win.settle();
    for tab in [ListTab::Columns, ListTab::Settings, ListTab::Set] {
        assert_eq!(win.list().map(|l| l.tab()), Some(tab));
        let (ch, bar) = win
            .app
            .chart_doc()
            .axis_chrome
            .open_marker
            .unwrap_or_else(|| panic!("x marker missing on {tab:?}"));
        assert_eq!(ch, Channel::X);
        assert!(!overlaps_interior(bar, data));
        assert!((bar.height() - brightfield_shell::chart_item::AXIS_BAR_WIDTH).abs() < 0.01);
        assert!((bar.top() - data.bottom()).abs() < 0.5);
        if tab != ListTab::Set {
            win.press(egui::Key::Tab);
            win.settle();
        }
    }

    // Opening y's list moves the marker to y's outer edge.
    win.press(egui::Key::Escape);
    win.type_letter(egui::Key::Y, "y");
    win.settle();
    let (ch, bar) = win
        .app
        .chart_doc()
        .axis_chrome
        .open_marker
        .expect("y marker after opening y's list");
    assert_eq!(ch, Channel::Y);
    assert!(!overlaps_interior(bar, data));
    assert!((bar.width() - brightfield_shell::chart_item::AXIS_BAR_WIDTH).abs() < 0.01);
    assert!((bar.right() - data.left()).abs() < 0.5);

    // Closing the list clears the axis marker.
    for _ in 0..3 {
        win.press(egui::Key::Escape);
    }
    win.settle();
    assert!(win.list().is_none());
    assert!(win.app.chart_doc().axis_chrome.open_marker.is_none());
}

/// Without a shelf band (presentation / captures) or on a non-live published
/// dashboard, no axis hover tint, bar, tooltip or open-list marker is drawn.
#[test]
fn no_axis_chrome_is_drawn_without_the_shelf_band_or_in_a_published_dashboard() {
    let mut win = Window::open();
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    win.settle();
    assert!(win.app.chart_doc().axis_chrome.open_marker.is_some());

    win.app.set_shelf_band_drawn(false);
    win.settle();
    let x_labels = win.part(Channel::X, AxisPart::Labels);
    let tile = win.tile_origin();
    let hero_rect = win.hero().rect;
    let page_pt = kurbo::Point::new(
        hero_rect.x + f64::from(x_labels.x - tile.x),
        hero_rect.y + f64::from(x_labels.y - tile.y),
    );
    assert_eq!(
        win.hero()
            .axis_part_at(page_pt)
            .map(|h| (h.channel, h.part)),
        Some((Channel::X, AxisPart::Labels)),
        "fixture check: recomputed point lands on x's tick labels after band removal"
    );
    win.point(x_labels);
    assert!(
        win.app.chart_doc().axis_chrome.hovered.is_none(),
        "hover chrome drew with shelf band off"
    );
    assert!(
        win.app.chart_doc().axis_chrome.open_marker.is_none(),
        "open marker drew with shelf band off"
    );

    let mut published = Window::over(crossfilter_boot(false));
    let at = published.part(Channel::X, AxisPart::Labels);
    let pub_tile = published.tile_origin();
    let pub_rect = published.hero().rect;
    let pub_page = kurbo::Point::new(
        pub_rect.x + f64::from(at.x - pub_tile.x),
        pub_rect.y + f64::from(at.y - pub_tile.y),
    );
    assert_eq!(
        published
            .hero()
            .axis_part_at(pub_page)
            .map(|h| (h.channel, h.part)),
        Some((Channel::X, AxisPart::Labels)),
        "fixture check: point lands on x's tick labels on published dashboard"
    );
    published.point(at);
    assert!(
        published.app.chart_doc().axis_chrome.hovered.is_none(),
        "hover chrome drew on a published/non-live dashboard"
    );
    assert!(
        published.app.chart_doc().axis_chrome.open_marker.is_none(),
        "open marker drew on a published/non-live dashboard"
    );
}

fn collect_rects(shape: &egui::Shape, out: &mut Vec<egui::epaint::RectShape>) {
    match shape {
        egui::Shape::Rect(r) => out.push(r.clone()),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_rects(s, out)),
        _ => {}
    }
}

/// Inspects the actual painted `egui` shapes on a frame where x's list is open
/// and the pointer hovers y's title: x's teal open-list bar, y's violet hover
/// bar and y's violet tint are all painted in their exact channel colours at
/// the recorded rects, and none of them enter the plot's data area.
#[test]
fn painted_shapes_carry_both_open_marker_and_hover_chrome_in_channel_hues() {
    use brightfield_workbench::channel::{hue, tint};
    use brightfield_workbench::chrome;

    let mut win = Window::open();
    let data = hero_data_rect(&win);

    // Open x's list so x carries its teal open-list marker.
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    win.settle();

    // Hover y's title while x's list stays open.
    let y_title = win.part(Channel::Y, AxisPart::Title);
    win.point(y_title);
    let out = win.run(Vec::new());

    let mut rects = Vec::new();
    for clipped in &out.shapes {
        collect_rects(&clipped.shape, &mut rects);
    }

    let (open_ch, open_bar) = win
        .app
        .chart_doc()
        .axis_chrome
        .open_marker
        .expect("x open marker recorded");
    assert_eq!(open_ch, Channel::X);
    let hovered = win
        .app
        .chart_doc()
        .axis_chrome
        .hovered
        .clone()
        .expect("y hover recorded");
    assert_eq!(
        (hovered.channel, hovered.part),
        (Channel::Y, AxisPart::Title)
    );

    let x_hue = chrome::colour(hue(ShelfChannel::X, Mode::Light));
    let y_hue = chrome::colour(hue(ShelfChannel::Y, Mode::Light));
    let y_tint = chrome::colour(tint(ShelfChannel::Y, Mode::Light));

    assert!(
        rects.iter().any(|r| r.fill == x_hue
            && (r.rect.min - open_bar.min).length() < 0.5
            && (r.rect.max - open_bar.max).length() < 0.5),
        "painted shapes missing x open-list bar in x's hue at {open_bar:?}"
    );
    assert!(
        rects.iter().any(|r| r.fill == y_hue
            && (r.rect.min - hovered.bar.min).length() < 0.5
            && (r.rect.max - hovered.bar.max).length() < 0.5),
        "painted shapes missing y hover bar in y's hue at {:?}",
        hovered.bar
    );
    assert!(
        rects.iter().any(|r| r.fill == y_tint
            && (r.rect.min - hovered.tint.min).length() < 0.5
            && (r.rect.max - hovered.tint.max).length() < 0.5),
        "painted shapes missing y hover tint at {:?}",
        hovered.tint
    );
    for painted in [open_bar, hovered.bar, hovered.tint, hovered.tooltip] {
        assert!(
            !overlaps_interior(painted, data),
            "painted axis chrome {painted:?} entered data area {data:?}"
        );
    }
}

/// When the navigator rail is shut and a floating shelf card covers part of the
/// y axis, hovering on the card over that part of the axis does not bleed
/// through to show axis hover chrome.
#[test]
fn a_floating_shelf_card_occludes_axis_hover_behind_it() {
    let mut win = Window::open();
    let collapse = win
        .app
        .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
        .expect("navigator rail collapse control")
        .center();
    win.click(collapse);
    win.settle();

    // Open mark's card (the leftmost cell, hanging directly over the y axis).
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::M, "m");
    win.settle();
    let card = win
        .app
        .shelf_card_drawn()
        .expect("hung shelf card drew")
        .rect;

    // Pick a point on y's line strip (outside the data area) covered by the card.
    let y_axis = win.hero().axes.y.expect("y drew an axis");
    let tile = win.tile_origin();
    let y_line_outer = egui::Rect::from_min_max(
        tile + egui::vec2(y_axis.line.x0 as f32, y_axis.line.y0 as f32),
        egui::pos2(hero_data_rect(&win).left(), tile.y + y_axis.line.y1 as f32),
    );
    let overlap = card.intersect(y_line_outer);
    assert!(
        overlap.is_positive(),
        "fixture check: hung card {card:?} must overlap y line {y_line_outer:?}"
    );
    let covered = overlap.center();
    win.point(covered);
    assert!(
        win.app.chart_doc().axis_chrome.hovered.is_none(),
        "axis hover bled through hung shelf card at {covered:?}"
    );
}

/// Following the key sequence printed on an axis tooltip reaches that axis's
/// settings tab across focus and list states: from the canvas (`e x Tab` /
/// `e y Tab`, leaving `axis_lock` untouched), from the shelf band (`x Tab`),
/// from an open axis settings list hovering the other axis (`y`) or the same
/// axis (no chip), and from the Set tab (`Tab Tab` / `y Tab Tab`).
#[test]
fn pressing_the_axis_tooltips_keys_opens_that_axiss_settings() {
    let send_keys = |win: &mut Window, keys: &str| {
        for token in keys.split_whitespace() {
            match token {
                "e" => win.type_letter(egui::Key::E, "e"),
                "x" => win.type_letter(egui::Key::X, "x"),
                "y" => win.type_letter(egui::Key::Y, "y"),
                "Tab" => win.press(egui::Key::Tab),
                other => panic!("unexpected key token {other:?} in axis tooltip {keys:?}"),
            }
        }
        win.settle();
    };

    // 1. Canvas focused (shelf unfocused): `e x Tab` / `e y Tab`.
    for (channel, shelf_ch) in [(Channel::X, ShelfChannel::X), (Channel::Y, ShelfChannel::Y)] {
        let mut win = Window::open();
        win.press(egui::Key::Escape);
        win.settle();
        assert!(!win.app.chart_doc().shelf_holds_keys);
        let lock_before = win.app.chart_doc().axis_lock;
        let at = win.part(channel, AxisPart::Labels);
        win.point(at);
        let keys = win
            .app
            .chart_doc()
            .axis_chrome
            .hovered
            .as_ref()
            .expect("hovering labels drew tooltip")
            .keys
            .clone()
            .expect("tooltip carries keys from canvas focus");
        assert_eq!(
            keys,
            if channel == Channel::X {
                "e x Tab"
            } else {
                "e y Tab"
            }
        );
        send_keys(&mut win, &keys);
        assert_eq!(
            win.app.chart_doc().axis_lock,
            lock_before,
            "following {keys:?} for {channel:?} changed axis_lock"
        );
        let list = win.list().expect("following tooltip keys opened the list");
        assert_eq!(list.channel(), shelf_ch);
        assert_eq!(list.tab(), ListTab::Settings);
    }

    // 2. Shelf band focused with no list open (`e`): `x Tab`.
    let mut win = Window::open();
    win.press(egui::Key::Escape);
    win.settle();
    win.type_letter(egui::Key::E, "e");
    win.settle();
    assert!(win.app.chart_doc().shelf_holds_keys);
    let x_labels = win.part(Channel::X, AxisPart::Labels);
    win.point(x_labels);
    let keys = win
        .app
        .chart_doc()
        .axis_chrome
        .hovered
        .as_ref()
        .expect("hovering x labels with shelf focused drew tooltip")
        .keys
        .clone()
        .expect("tooltip carries keys from shelf band");
    assert_eq!(keys, "x Tab");
    send_keys(&mut win, &keys);
    let list = win.list().expect("following x Tab opened x's list");
    assert_eq!(list.channel(), ShelfChannel::X);
    assert_eq!(list.tab(), ListTab::Settings);

    // 3. Open x's Settings tab by its keys: hovering x shows no
    // key chip (already on x's Settings), and hovering y shows `y`, which
    // switches straight to y's Settings tab.
    let mut win = Window::open();
    win.press(egui::Key::Escape);
    win.settle();
    send_keys(&mut win, "e x Tab");
    assert_eq!(
        win.list().map(|l| (l.channel(), l.tab())),
        Some((ShelfChannel::X, ListTab::Settings))
    );
    let x_labels = win.part(Channel::X, AxisPart::Labels);
    win.point(x_labels);
    assert_eq!(
        win.app
            .chart_doc()
            .axis_chrome
            .hovered
            .as_ref()
            .expect("hovering x labels while x settings open")
            .keys,
        None,
        "no key chip when the hovered axis is already open on Settings"
    );
    let y_labels = win.part(Channel::Y, AxisPart::Labels);
    win.point(y_labels);
    let keys = win
        .app
        .chart_doc()
        .axis_chrome
        .hovered
        .as_ref()
        .expect("hovering y labels while x settings open")
        .keys
        .clone()
        .expect("switching from x Settings to y Settings takes y");
    assert_eq!(keys, "y");
    send_keys(&mut win, &keys);
    assert_eq!(
        win.list().map(|l| (l.channel(), l.tab())),
        Some((ShelfChannel::Y, ListTab::Settings))
    );

    // 4. On y's Set tab, hovering x shows `x Tab Tab` and following it lands
    // on x's Settings tab.
    win.press(egui::Key::Tab);
    win.settle();
    assert_eq!(
        win.list().map(|l| (l.channel(), l.tab())),
        Some((ShelfChannel::Y, ListTab::Set))
    );
    win.point(x_labels);
    let keys = win
        .app
        .chart_doc()
        .axis_chrome
        .hovered
        .as_ref()
        .expect("hovering x labels while y Set tab open")
        .keys
        .clone()
        .expect("switching from y Set to x Settings takes x Tab Tab");
    assert_eq!(keys, "x Tab Tab");
    send_keys(&mut win, &keys);
    assert_eq!(
        win.list().map(|l| (l.channel(), l.tab())),
        Some((ShelfChannel::X, ListTab::Settings))
    );
}

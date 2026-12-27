//! **`e` gives the hero pane's keys to a band carved under its header.**
//!
//! With the dashboard's hero pane focused, `e` hands the keys to the shelf
//! band; the band's own keys open a cell, a cell opens the Outline's list of
//! that channel's columns, and the list's keys move its cursor. `Esc` steps
//! back one level a press. With the pane holding the keys `x` is still the axis
//! lock's.
//!
//! The band is 44 high and the pane's width, directly under the pane's header,
//! and the hero's plot gives up that height while the grid pane is laid out as
//! before. Every assertion reads a frame the window drew — the band's drawn
//! record, the panes' rects, the model the Outline reads its list from — and
//! not a field a key wrote.

use crate::support::harness::{button, housing, key_down};
use brightfield_shell::app::CHART;
use brightfield_shell::capture::{capture_png_prepared, WindowCapture};
use brightfield_shell::data_grid::DATA;
use brightfield_shell::design::Mode;
use brightfield_shell::navigation::AxisLock;
use brightfield_shell::shelf::LAYER_STRIP_HEIGHT;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, CanvasPane, MeridianApp};
use brightfield_workbench::channel::{ShelfChannel, BAND_HEIGHT};
use brightfield_workbench::PaneKey;

/// A letter as a keyboard brings it: the key press, then the text it makes.
fn letter(key: egui::Key, text: &str) -> Vec<egui::Event> {
    vec![key_down(key), egui::Event::Text(text.to_owned())]
}

/// One headless window over the housing sample.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    /// A window with the hero pane focused, the band drawn or switched off.
    fn open(band: bool) -> Self {
        Self::open_at(band, 900.0)
    }

    /// [`Self::open`] in a window `height` points high.
    fn open_at(band: bool, height: f32) -> Self {
        let path = housing();
        let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens");
        Self::settled_in(boot, default_layout(), band, height)
    }

    fn settled_in(
        boot: Boot,
        layout: brightfield_workbench::SavedLayout,
        band: bool,
        height: f32,
    ) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, layout, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, height)),
        };
        if !band {
            win.app.set_shelf_band_drawn(false);
        }
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        assert!(
            win.app.focus_pane(PaneKey::new(CHART)),
            "the dashboard's pane takes focus"
        );
        win.settle();
        win
    }

    fn housing() -> Self {
        Self::open(true)
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Press a letter, and let the frame after it run.
    fn type_letter(&mut self, key: egui::Key, text: &str) {
        self.run(letter(key, text));
        self.run(Vec::new());
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_down(key)]);
        self.run(Vec::new());
    }

    fn active(&self) -> Option<ShelfChannel> {
        self.app.shelf_band().and_then(|b| b.active())
    }

    /// The channel the Outline's list is open on, if one is open.
    fn list_channel(&self) -> Option<ShelfChannel> {
        self.app.protocol_model().column_list().map(|l| l.channel())
    }

    /// The hero's plot as the frame drew it, in window space.
    fn hero_plot(&self) -> egui::Rect {
        *self
            .app
            .composed_plot_rects()
            .first()
            .expect("the dashboard drew its hero's plot")
    }

    fn map_pane(&self) -> CanvasPane {
        *self
            .app
            .canvas_panes()
            .pane("map")
            .expect("the canvas drew the hero pane")
    }
}

/// **`e` is the registry's key for the verb that hands over the keys**, which
/// the window reads off the registry rather than spelling itself. A key moved
/// there that the window does not map opens nothing, so this reddens first.
#[test]
fn e_is_the_registrys_key_for_set_channel() {
    let key = brightfield_keys::registry()
        .iter()
        .find(|v| v.longname == "set-channel")
        .and_then(brightfield_keys::VerbEntry::primary_key);
    assert_eq!(key, Some("e"));
}

#[test]
fn the_dashboard_draws_the_band_and_a_pane_holds_the_keys_to_begin_with() {
    let win = Window::housing();
    assert!(
        win.app.shelf_drawn().is_some(),
        "a generated dashboard's hero pane draws a band"
    );
    assert!(!win.app.shelf_holds_keys());
    assert_eq!(win.active(), None);
    assert_eq!(win.list_channel(), None);
}

/// `e`, then `x`: the band holds the keys, the x cell is the active
/// one, x's list is open in the Outline, and the list's keys move its cursor.
/// The axis lock is not cycled by the `x`.
#[test]
fn e_gives_the_band_the_keys_and_x_then_opens_the_x_list_whose_keys_move_its_cursor() {
    let mut win = Window::housing();
    let lock = win.app.chart_doc().axis_lock;

    win.type_letter(egui::Key::E, "e");
    assert!(win.app.shelf_holds_keys(), "`e` gives the band the keys");
    assert_eq!(
        win.active(),
        None,
        "no cell is open until a channel is named"
    );
    assert_eq!(win.list_channel(), None);

    win.type_letter(egui::Key::X, "x");
    assert_eq!(win.active(), Some(ShelfChannel::X), "`x` opens the x cell");
    assert_eq!(
        win.list_channel(),
        Some(ShelfChannel::X),
        "and opens x's list in the Outline"
    );
    assert_eq!(
        win.app.chart_doc().axis_lock,
        lock,
        "an `x` the band took does not cycle the axis lock"
    );

    let list = win.app.protocol_model().column_list().expect("list open");
    assert!(list.display().len() > 1, "the housing sample has columns");
    let before = list.cursor().map(str::to_owned);
    win.type_letter(egui::Key::J, "j");
    let after = win
        .app
        .protocol_model()
        .column_list()
        .expect("the list stays open")
        .cursor()
        .map(str::to_owned);
    assert_ne!(before, after, "`j` moves the list's cursor");
    assert_eq!(
        win.app.chart_doc().axis_lock,
        lock,
        "and the keys the list took moved nothing else"
    );
}

/// With the band not holding the keys `x` is the
/// axis lock's, as it was; and once the keys have been handed back it is
/// again.
#[test]
fn with_the_band_not_holding_the_keys_x_still_cycles_the_axis_lock() {
    let mut win = Window::housing();
    let start = win.app.chart_doc().axis_lock;
    assert_eq!(start, AxisLock::default());

    win.type_letter(egui::Key::X, "x");
    let cycled = win.app.chart_doc().axis_lock;
    assert_ne!(cycled, start, "`x` cycles the axis lock");
    assert_eq!(win.active(), None, "and opens no cell");
    assert_eq!(win.list_channel(), None);

    win.type_letter(egui::Key::E, "e");
    win.press(egui::Key::Escape);
    assert!(!win.app.shelf_holds_keys(), "`Esc` hands the keys back");
    win.type_letter(egui::Key::X, "x");
    assert_ne!(
        win.app.chart_doc().axis_lock,
        cycled,
        "with the keys handed back `x` is the axis lock's again"
    );
}

/// `Esc` steps back through the list and the band to the pane, one
/// level a press: the query, the list with its cell, the band.
#[test]
fn esc_steps_back_through_the_list_and_the_band_to_the_pane_one_level_a_press() {
    let mut win = Window::housing();
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    assert_eq!(win.list_channel(), Some(ShelfChannel::X));

    // Level one: the query. `/` gives it the keys, and what is typed is text.
    win.type_letter(egui::Key::Slash, "/");
    assert!(win
        .app
        .protocol_model()
        .column_list()
        .expect("list open")
        .querying());
    win.run(vec![egui::Event::Text("lat".to_owned())]);
    win.run(Vec::new());
    assert_eq!(
        win.app
            .protocol_model()
            .column_list()
            .expect("open")
            .query(),
        "lat"
    );
    win.press(egui::Key::Escape);
    let list = win.app.protocol_model().column_list().expect("still open");
    assert_eq!(list.query(), "", "the first `Esc` clears the query");
    assert!(win.app.shelf_holds_keys());

    // Level two: the list, and the cell it was opened from.
    win.press(egui::Key::Escape);
    assert_eq!(win.list_channel(), None, "the next `Esc` closes the list");
    assert_eq!(win.active(), None, "and leaves the cell");
    assert!(
        win.app.shelf_holds_keys(),
        "but the band still holds the keys"
    );

    // Level three: the band, back to the pane.
    win.press(egui::Key::Escape);
    assert!(
        !win.app.shelf_holds_keys(),
        "the last `Esc` gives the pane the keys"
    );
    assert_eq!(win.active(), None);
}

/// **A click on a cell is the same way in as the key.** The cell opens, the
/// band holds the keys and the list opens on that channel.
#[test]
fn a_click_on_a_cell_opens_it_and_its_list() {
    let mut win = Window::housing();
    let drawn = win.app.shelf_drawn().expect("the band drew").clone();
    let at = drawn.cells[ShelfChannel::Y.index()].center();

    win.run(vec![egui::Event::PointerMoved(at)]);
    win.run(vec![button(at, true)]);
    win.run(vec![button(at, false)]);
    win.settle();

    assert_eq!(win.active(), Some(ShelfChannel::Y));
    assert!(
        win.app.shelf_holds_keys(),
        "the click gave the band the keys"
    );
    assert_eq!(win.list_channel(), Some(ShelfChannel::Y));
}

/// **The shelf lets go where the pane does.** Another pane taking focus closes
/// the list and hands the keys back.
#[test]
fn another_pane_taking_focus_gives_the_keys_back() {
    let mut win = Window::housing();
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    assert_eq!(win.list_channel(), Some(ShelfChannel::X));

    assert!(
        win.app.focus_pane(PaneKey::new(DATA)),
        "the grid takes focus"
    );
    win.settle();
    assert!(!win.app.shelf_holds_keys());
    assert_eq!(win.list_channel(), None);
    assert_eq!(win.active(), None);
}

/// The band is 44 high and the pane's width, directly under the layer strip at
/// the hero's header, and the hero gives up both heights. The pane's frame and
/// header, and the grid pane, are as they are with no band.
#[test]
fn the_band_is_44_high_under_the_layer_strip_and_the_hero_gives_up_both_heights() {
    let with = Window::open(true);
    let without = Window::open(false);
    assert!(without.app.shelf_drawn().is_none());
    let band = with.app.shelf_drawn().expect("the band drew").rect;
    let strip = with.app.shelf_layer_strip_drawn().expect("the strip").rect;
    let (a, b) = (with.map_pane(), without.map_pane());

    assert_eq!(strip.min, b.body.min, "directly under the pane's header");
    assert_eq!(strip.height(), 26.0, "the strip is 26 high");
    assert!((BAND_HEIGHT - 44.0).abs() < f32::EPSILON);
    assert_eq!(band.height(), 44.0, "the band is 44 high");
    assert_eq!(band.width(), b.body.width(), "and the pane's content width");
    assert_eq!(band.min, strip.left_bottom(), "directly under the strip");
    assert!(band.top() >= a.header.bottom(), "and under it, not in it");

    assert_eq!(a.rect, b.rect, "the pane's frame is the same");
    assert_eq!(a.header, b.header, "and its header is not taller");
    assert_eq!(
        a.body.top(),
        b.body.top() + 70.0,
        "the body starts below the band"
    );
    assert_eq!(a.body.bottom(), b.body.bottom());
    assert_eq!(
        a.body.height(),
        b.body.height() - 70.0,
        "the plot gives up 70"
    );

    let hero = with.app.chart_doc().hero_pane.expect("the hero pane's box");
    assert_eq!(hero, a.body, "the page is composed in what is left");

    let (ga, gb) = (
        with.app.canvas_panes().pane("grid").expect("grid pane"),
        without.app.canvas_panes().pane("grid").expect("grid pane"),
    );
    assert_eq!(ga, gb, "the grid pane is laid out as before");
    assert_the_hero_gives_up_the_band_once("900", &with, &without);
}

/// Every filled rect a frame painted, flattened in paint order, with its fill.
fn collect_fills(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
    match shape {
        egui::Shape::Rect(rect) if rect.fill.a() > 0 => out.push((rect.rect, rect.fill)),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_fills(shape, out);
            }
        }
        _ => {}
    }
}

/// `over` laid on `ground`, as the painter composites a premultiplied fill.
fn composite(over: egui::Color32, ground: egui::Color32) -> [u8; 3] {
    let keep = 1.0 - f32::from(over.a()) / 255.0;
    let mix = |o: u8, g: u8| {
        (f32::from(o) + f32::from(g) * keep)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        mix(over.r(), ground.r()),
        mix(over.g(), ground.g()),
        mix(over.b(), ground.b()),
    ]
}

/// **The ground each of the band's cells is painted on** in a live window of
/// `size`, and the rectangle the shelf band occupies over the hero pane, read
/// off the shapes a headless frame handed the painter.
fn cell_grounds(size: (f32, f32)) -> (Vec<[u8; 3]>, egui::Rect) {
    let path = housing();
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    app.open_queue().ask_verb("show-chart");
    let ctx = egui::Context::default();
    let raw = |events| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size.0, size.1),
        )),
        events,
        ..Default::default()
    };
    let mut shapes = Vec::new();
    for _ in 0..4 {
        let out = ctx.run_ui(raw(Vec::new()), |ui| app.draw(ui));
        shapes = out.shapes.into_iter().map(|c| c.shape).collect();
    }
    let drawn = app.shelf_drawn().expect("the live window draws the band");
    let mut fills = Vec::new();
    shapes.iter().for_each(|s| collect_fills(s, &mut fills));
    let at = |rect: egui::Rect| {
        fills
            .iter()
            .rev()
            .find(|(r, _)| *r == rect)
            .map(|(_, fill)| *fill)
            .expect("the band painted a fill over that rect")
    };
    let ground = at(drawn.rect);
    let grounds = ShelfChannel::STANDING
        .iter()
        .map(|c| composite(at(drawn.cells[c.index()]), ground))
        .collect();
    (grounds, drawn.rect)
}

/// How many pixels inside `rect` of `image` are within `slack` of `colour` on
/// each channel.
fn pixels_of_in_rect(
    image: &image::RgbaImage,
    rect: egui::Rect,
    colour: [u8; 3],
    slack: u8,
) -> usize {
    let x0 = (rect.min.x.max(0.0).floor() as u32).min(image.width());
    let y0 = (rect.min.y.max(0.0).floor() as u32).min(image.height());
    let x1 = (rect.max.x.max(0.0).ceil() as u32).min(image.width());
    let y1 = (rect.max.y.max(0.0).ceil() as u32).min(image.height());
    let mut count = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            if (0..3).all(|i| p.0[i].abs_diff(colour[i]) <= slack) {
                count += 1;
            }
        }
    }
    count
}

/// A headless render of the dashboard, as `brightfield-shot` makes it,
/// draws no band: no ground a live window gives the mark, x and y cells appears
/// inside the shelf-band strip at the top of the map pane. A live band puts
/// thousands of pixels of each ground in that strip; checking the strip itself
/// avoids false positives from incidental anti-aliased pixels elsewhere in the
/// window chrome. The colour cell is left out of the count: its ground is the
/// warm off-white other surfaces of the window share.
#[test]
fn a_headless_capture_of_the_dashboard_draws_no_band() {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let path = housing();
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens");
    let size = boot.window_size();
    let (grounds, band_rect) = cell_grounds(size);
    let out =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("shelf_band_window.capture.png");
    capture_png_prepared(
        WindowCapture {
            boot,
            layout: default_layout(),
            mode: Mode::Light,
            scale: 1.0,
            size,
            out: &out,
            script: Vec::new(),
        },
        |app| {
            app.open_queue().ask_verb("show-chart");
        },
    )
    .expect("the capture ran");
    let image = image::open(&out)
        .expect("the capture reads back")
        .to_rgba8();

    for channel in [ShelfChannel::Mark, ShelfChannel::X, ShelfChannel::Y] {
        let ground = grounds[channel.index()];
        let matched = pixels_of_in_rect(&image, band_rect, ground, 2);
        assert!(
            matched < 200,
            "{} pixels in the shelf-band strip {band_rect:?} are the {} cell's ground {ground:?}: \
             the capture drew a band",
            matched,
            channel.word()
        );
    }
}

/// **The hero's plot as a frame drew it, against the pane's body**: the band
/// took its height off the plot once, and the plot still reaches the foot of
/// the body it was composed in.
///
/// The control is the window with no band, whose plot also stands flush with
/// its body's foot, so a plot short of the foot with the band is the band's
/// height taken a second time and not a plot that never reached it. The pane's
/// own view is not what is read: a room taken twice leaves the view whole and
/// the plot short.
fn assert_the_hero_gives_up_the_band_once(label: &str, with: &Window, without: &Window) {
    let (a, b) = (with.hero_plot(), without.hero_plot());
    let (a_body, b_body) = (with.map_pane().body, without.map_pane().body);
    assert!(
        (b.bottom() - b_body.bottom()).abs() < 0.5,
        "{label}: with no band the hero's plot {b:?} stands off the foot of its body {b_body:?}"
    );
    assert!(
        (a.bottom() - a_body.bottom()).abs() < 0.5,
        "{label}: with the band the hero's plot {a:?} ends {} points short of the foot of its \
         body {a_body:?}",
        a_body.bottom() - a.bottom()
    );
    assert!(
        (b.height() - a.height() - BAND_HEIGHT - LAYER_STRIP_HEIGHT).abs() < 0.5,
        "{label}: the hero's plot is {} high with the band and {} without, so it gave up {} \
         where the band is {BAND_HEIGHT} and the strip over it {LAYER_STRIP_HEIGHT}",
        a.height(),
        b.height(),
        b.height() - a.height()
    );
}

#[test]
fn option_typed_into_the_shelf_query_shows_no_key_tips_and_opens_no_tab() {
    let mut win = Window::housing();
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    win.type_letter(egui::Key::Slash, "/");
    let before = win.app.ribbon();
    // ⌥C on macOS types ç.
    let raw = egui::RawInput {
        screen_rect: Some(win.screen),
        modifiers: egui::Modifiers::ALT,
        events: vec![
            egui::Event::Key {
                key: egui::Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::ALT,
            },
            egui::Event::Text("ç".to_owned()),
        ],
        ..Default::default()
    };
    let _ = win.ctx.run_ui(raw, |ui| win.app.draw(ui));
    assert!(
        !win.app.key_tips(),
        "a key tip showed over the shelf's query"
    );
    win.settle();
    assert_eq!(win.app.ribbon(), before, "⌥C moved the ribbon");
    assert_eq!(
        win.app
            .protocol_model()
            .column_list()
            .expect("the list is open")
            .query(),
        "ç"
    );
}

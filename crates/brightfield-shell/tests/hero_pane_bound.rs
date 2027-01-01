//! **The hero pane bounds where the page is, and a gesture keeps its page past
//! the pane's edge.**
//!
//! A generated dashboard's page is laid out at the hero, the gutter and the
//! column of tiles, so the hero fills its pane, and composed with its hero
//! alone, so the page painted is the hero and no wider than the pane. These
//! tests drive real pointer events through the window:
//!
//! - the page and every plot composed lie inside the pane, and a press and a
//!   drag in the grid pane select and commit nothing;
//! - a sweep that starts on the hero and ends in the grid pane commits what
//!   its ink covers (its bounds cut outward to a pixel's digits), which stops
//!   at the hero's data edge, zoomed in or not;
//! - a pan that crosses into the grid pane moves the hero by the hand's whole
//!   travel, as the same pan made inside the pane does.

use brightfield_engine::SqlPredicate;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_sql::ir::ScalarValue;
use brightfield_workbench::arrangement;

use std::path::PathBuf;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv")
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    raw: egui::RawInput,
}

impl Window {
    /// The housing sample's dashboard, split, at the window it opens at, with
    /// the inspector rail shut so the hero and the grid pane split the canvas.
    fn open() -> Self {
        let path = fixture();
        let chosen = path.to_str().expect("utf-8 fixture path");
        let boot = Boot::data_file(chosen).expect("the fixture opens");
        let (w, h) = boot.window_size();
        let mut win = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            raw: egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(w, h),
                )),
                ..Default::default()
            },
        };
        win.idle(3);
        win.app.open_queue().ask_verb("show-chart");
        win.app.open_queue().ask_verb("split-canvas");
        if !win.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL) {
            win.app.open_queue().ask_verb("toggle-inspector-rail");
        }
        win.idle(3);
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let mut input = self.raw.clone();
        input.events = events;
        let _ = self.ctx.run_ui(input, |ui| self.app.draw(ui));
    }

    fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.frame(Vec::new());
        }
    }

    fn hero_pane(&self) -> egui::Rect {
        self.app
            .chart_doc()
            .hero_pane
            .expect("the dashboard drew its hero pane")
    }

    fn grid_pane(&self) -> egui::Rect {
        self.app
            .canvas_panes()
            .pane("grid")
            .expect("the grid pane drew beside the hero")
            .body
    }

    /// A point of the hero's data area, at `fx` and `fy` of its width and
    /// height.
    fn hero_point(&self, fx: f64, fy: f64) -> egui::Pos2 {
        let drawn = self.app.composed_plot_rects()[0];
        let l = &self.app.chart_doc().composed.plots[0].layout;
        egui::pos2(
            drawn.left() + (l.plot_x_start() + (l.plot_x_end() - l.plot_x_start()) * fx) as f32,
            drawn.top() + (l.plot_y_start() + (l.plot_y_end() - l.plot_y_start()) * fy) as f32,
        )
    }

    /// Press `with` at `from`, move through `via` a frame each, release at
    /// the last point, and let the window settle.
    fn gesture(&mut self, with: egui::PointerButton, from: egui::Pos2, via: &[egui::Pos2]) {
        let press = |at, pressed| egui::Event::PointerButton {
            pos: at,
            button: with,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(from), press(from, true)]);
        for &at in via {
            self.frame(vec![egui::Event::PointerMoved(at)]);
        }
        let to = via.last().copied().unwrap_or(from);
        self.frame(vec![press(to, false)]);
        self.idle(2);
    }

    /// The dashboard's crossfilter selection, if one is held.
    fn held(&self) -> Option<SqlPredicate> {
        self.app
            .chart_doc()
            .live_dashboard()?
            .selection_clauses()
            .into_iter()
            .find(|(name, _)| name == "sel")
            .map(|(_, p)| p)
    }

    /// The hero's x scale's domain.
    fn x_domain(&self) -> (f64, f64) {
        let scale = self.app.chart_doc().composed.plots[0]
            .scales
            .get(brightfield_render::channel::Channel::X)
            .expect("the hero has an x scale");
        match scale {
            brightfield_render::scale::Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => (*domain_min, *domain_max),
            other => panic!("the hero's x scale is not linear: {other:?}"),
        }
    }
}

/// `(column, lo, hi)` of each interval `p` holds.
fn intervals(p: &SqlPredicate) -> Vec<(String, f64, f64)> {
    match p {
        SqlPredicate::And(parts) => {
            let mut all: Vec<_> = parts.iter().flat_map(intervals).collect();
            all.sort_by(|a, b| a.0.cmp(&b.0));
            all
        }
        SqlPredicate::Interval { column, lo, hi, .. } => {
            let f = |v: &ScalarValue| match v {
                ScalarValue::Float(v) => *v,
                other => panic!("expected a float bound, got {other:?}"),
            };
            vec![(column.clone(), f(lo), f(hi))]
        }
        other => panic!("expected an interval, got {other:?}"),
    }
}

/// **No page is wider than its pane, and a press and a drag in the grid pane
/// select and commit nothing on the chart.** The first half is what keeps a
/// press in the grid pane off the page: the page painted, and every plot
/// composed on it, lie inside the hero pane, the skipped tiles at no size.
/// The second half drives the press and the drag.
#[test]
fn a_press_and_a_drag_in_the_grid_pane_select_and_commit_nothing() {
    let mut win = Window::open();
    let hero = win.hero_pane();
    let grid = win.grid_pane();
    assert!(
        grid.left() >= hero.right(),
        "the grid pane is not beside the hero: {grid:?} beside {hero:?}"
    );
    let page = win
        .app
        .chart_doc()
        .raster_rect
        .expect("the page was painted");
    assert!(
        hero.expand(0.5).contains_rect(page),
        "the page {page:?} runs past the hero pane {hero:?}"
    );
    for (i, rect) in win.app.composed_plot_rects().iter().enumerate() {
        if rect.width() > 0.0 && rect.height() > 0.0 {
            assert!(
                hero.expand(0.5).contains_rect(*rect),
                "plot {i} is composed at {rect:?}, past the hero pane {hero:?}"
            );
        }
    }

    // A committed brush on the hero, so a stray press that reached the page
    // would show as a change to it.
    let (from, to) = (win.hero_point(0.3, 0.3), win.hero_point(0.6, 0.6));
    win.gesture(egui::PointerButton::Primary, from, &[to]);
    let kept = win.held().expect("the sweep on the hero committed a brush");
    let selected = win
        .app
        .chart_doc()
        .selected_column_name()
        .map(str::to_owned);

    let over = |fx: f32, fy: f32| {
        egui::pos2(
            grid.left() + grid.width() * fx,
            grid.top() + grid.height() * fy,
        )
    };
    let press = over(0.2, 0.4);
    win.gesture(egui::PointerButton::Primary, press, &[]);
    win.gesture(
        egui::PointerButton::Primary,
        press,
        &[over(0.4, 0.5), over(0.6, 0.7)],
    );
    assert_eq!(
        win.held().map(|p| intervals(&p)),
        Some(intervals(&kept)),
        "a press or a drag in the grid pane changed the hero's brush"
    );
    assert_eq!(
        win.app
            .chart_doc()
            .selected_column_name()
            .map(str::to_owned),
        selected,
        "a press in the grid pane selected a column on the chart"
    );
}

/// The data value under screen point `at` on the hero, on `axis`: the
/// plot-local pixel inverted through the hero's scale, and through its
/// projection when it has one, as a sweep's clause is.
fn hero_value(win: &Window, axis: brightfield_render::channel::Channel, at: f32) -> f64 {
    use brightfield_render::channel::Channel;
    let plot = &win.app.chart_doc().composed.plots[0];
    let drawn = win.app.composed_plot_rects()[0];
    let local = match axis {
        Channel::Y => f64::from(at - drawn.top()),
        _ => f64::from(at - drawn.left()),
    };
    let scale = plot.scales.get(axis).expect("the hero has the axis");
    let v = scale.inverse_f64(local).expect("the scale inverts");
    match (plot.scales.projection(), axis) {
        (None, _) => v,
        (Some(p), Channel::Y) => p.invert_lat(v).expect("a latitude"),
        (Some(p), _) => p.invert_lon(v).expect("a longitude"),
    }
}

/// `(column, lo, hi)` the brush's ink covers on the hero, in data terms.
fn ink_intervals(win: &Window, ink: egui::Rect) -> Vec<(String, f64, f64)> {
    use brightfield_render::channel::Channel;
    let span = |a: f64, b: f64| if a <= b { (a, b) } else { (b, a) };
    let (x0, x1) = span(
        hero_value(win, Channel::X, ink.left()),
        hero_value(win, Channel::X, ink.right()),
    );
    let (y0, y1) = span(
        hero_value(win, Channel::Y, ink.top()),
        hero_value(win, Channel::Y, ink.bottom()),
    );
    vec![
        ("\"latitude\"".to_owned(), y0, y1),
        ("\"longitude\"".to_owned(), x0, x1),
    ]
}

/// Press at `from`, move through `via` a frame each, and return the ink the
/// last frame drew, then release at the last point and settle.
fn sweep_reading_ink(win: &mut Window, from: egui::Pos2, via: &[egui::Pos2]) -> egui::Rect {
    win.frame(vec![
        egui::Event::PointerMoved(from),
        crate::support::harness::button(from, true),
    ]);
    for &at in via {
        win.frame(vec![egui::Event::PointerMoved(at)]);
    }
    let ink = win
        .app
        .chart_doc()
        .gesture_ink
        .expect("the sweep drew no ink");
    let to = via.last().copied().unwrap_or(from);
    win.frame(vec![crate::support::harness::button(to, false)]);
    win.idle(2);
    ink
}

/// Each committed bound equals the same bound of `want`, give or take float
/// noise inward and the brush's outward cut to a pixel's digits outward: the
/// low bound may sit below `want`'s and the high bound above it, by less than
/// a twentieth of the interval, and neither may sit inside it.
fn assert_same_intervals(got: &[(String, f64, f64)], want: &[(String, f64, f64)], what: &str) {
    assert_eq!(
        got.iter().map(|c| &c.0).collect::<Vec<_>>(),
        want.iter().map(|c| &c.0).collect::<Vec<_>>(),
        "{what}: a different set of columns"
    );
    for ((column, lo_a, hi_a), (_, lo_b, hi_b)) in got.iter().zip(want) {
        let span = (hi_b - lo_b).abs().max(1e-9);
        let (noise, cut) = (span * 2e-3, span * 5e-2);
        assert!(
            lo_a - lo_b <= noise
                && lo_b - lo_a <= cut
                && hi_b - hi_a <= noise
                && hi_a - hi_b <= cut,
            "{what}: {column} is [{lo_a}, {hi_a}], expected [{lo_b}, {hi_b}]"
        );
    }
}

/// **A sweep from the hero into the grid pane commits what its ink covers.**
/// While the hand is in the grid pane the ink reaches the hand's height and
/// stops at the hero's data edge. The committed bounds are the ink's edges in
/// data terms, and a sweep released at the hero's edge and one released well
/// past it commit the same interval: no row the reader cannot see under the
/// ink is taken.
#[test]
fn a_sweep_past_the_heros_edge_commits_what_its_ink_covers() {
    let mut at_edge = Window::open();
    let from = at_edge.hero_point(0.4, 0.3);
    let edge = at_edge.hero_point(1.0, 0.75);
    sweep_reading_ink(&mut at_edge, from, &[edge]);
    let at_edge_held = intervals(&at_edge.held().expect("the sweep to the edge committed"));

    let mut past = Window::open();
    let grid = past.grid_pane();
    let far = egui::pos2(grid.left() + 120.0, edge.y);
    assert!(
        grid.contains(far),
        "the sweep's far end is not in the grid pane"
    );
    let near = past.hero_point(0.95, 0.5);
    let ink = sweep_reading_ink(&mut past, from, &[near, far]);
    assert!(
        (ink.bottom() - far.y).abs() < 1.0,
        "the ink stops at {} with the hand at {}",
        ink.bottom(),
        far.y
    );
    assert!(
        (ink.right() - edge.x).abs() < 1.0,
        "the ink runs to {} rather than the hero's edge at {}",
        ink.right(),
        edge.x
    );
    let got = intervals(
        &past
            .held()
            .expect("the sweep into the grid pane committed nothing"),
    );
    assert_same_intervals(
        &got,
        &ink_intervals(&past, ink),
        "the sweep past the edge against its ink",
    );
    assert_same_intervals(
        &got,
        &at_edge_held,
        "the sweep past the edge against the one released at it",
    );
}

/// **On a zoomed-in hero, a sweep past its edge commits only what is in view.**
/// The wheel narrows the hero's domain, so the data past the pane's edge is
/// rows the reader cannot see; the sweep's committed bounds are its ink's.
#[test]
fn a_sweep_past_a_zoomed_heros_edge_commits_only_what_is_in_view() {
    let mut win = Window::open();
    let before = win.x_domain();
    let centre = win.hero_point(0.5, 0.5);
    for _ in 0..6 {
        win.frame(vec![
            egui::Event::PointerMoved(centre),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 40.0),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            },
        ]);
    }
    win.idle(6);
    let zoomed = win.x_domain();
    assert!(
        zoomed.1 - zoomed.0 < (before.1 - before.0) * 0.8,
        "fixture check: the wheel did not zoom the hero in: {before:?} to {zoomed:?}"
    );
    let grid = win.grid_pane();
    let from = win.hero_point(0.3, 0.3);
    let far = egui::pos2(grid.left() + 120.0, win.hero_point(1.0, 0.7).y);
    let near = win.hero_point(0.9, 0.5);
    let ink = sweep_reading_ink(&mut win, from, &[near, far]);
    let got = intervals(&win.held().expect("the sweep committed nothing"));
    assert_same_intervals(
        &got,
        &ink_intervals(&win, ink),
        "the zoomed sweep against its ink",
    );
}

/// **A pan that crosses into the grid pane moves the hero by the hand's whole
/// travel**: the domain it leaves is the one the same travel made inside the
/// pane leaves.
#[test]
fn a_pan_across_the_panes_edge_moves_by_the_hands_distance() {
    let mut across = Window::open();
    let hero = across.hero_pane();
    let start = across.hero_point(0.85, 0.5);
    let travel = (hero.right() - start.x) + 60.0;
    let end = start + egui::vec2(travel, 0.0);
    assert!(
        across.grid_pane().contains(end),
        "the pan does not end in the grid pane"
    );
    let before = across.x_domain();
    across.gesture(
        egui::PointerButton::Secondary,
        start,
        &[start + egui::vec2(travel / 2.0, 0.0), end],
    );
    let crossed = across.x_domain();
    assert!(
        (crossed.0 - before.0).abs() > 1e-9,
        "the pan moved nothing, so the comparison says nothing"
    );

    let mut inside = Window::open();
    let start = inside.hero_point(0.05, 0.5);
    let end = start + egui::vec2(travel, 0.0);
    assert!(
        inside.hero_pane().contains(end),
        "the comparison pan leaves the pane"
    );
    inside.gesture(
        egui::PointerButton::Secondary,
        start,
        &[start + egui::vec2(travel / 2.0, 0.0), end],
    );
    let within = inside.x_domain();
    assert!(
        (crossed.0 - within.0).abs() < 1e-6 && (crossed.1 - within.1).abs() < 1e-6,
        "the pan across the pane's edge left {crossed:?}, the same travel inside it {within:?}"
    );
}

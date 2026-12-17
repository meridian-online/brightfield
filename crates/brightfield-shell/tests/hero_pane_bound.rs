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
//!   the hand swept, its far corner following the hand there;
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
    /// The housing sample's dashboard, at the window it opens at, with the
    /// inspector rail shut so the hero and the grid pane split the canvas.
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
        #[allow(clippy::cast_possible_truncation)]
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

/// **A sweep from the hero into the grid pane commits what it swept, and its
/// ink follows the hand.** While the hand is in the grid pane the brush's ink
/// reaches the hand's height and runs to the hero's far edge. On release the
/// `y` interval is the one a sweep inside the pane to the same height commits,
/// and the `x` interval runs on past the one a sweep to the hero's edge
/// commits, since the hand went further.
#[test]
fn a_sweep_from_the_chart_into_the_grid_pane_commits_what_it_swept() {
    let mut inside = Window::open();
    let from = inside.hero_point(0.4, 0.3);
    let within = inside.hero_point(1.0, 0.75);
    inside.gesture(egui::PointerButton::Primary, from, &[within]);
    let expected = intervals(&inside.held().expect("the sweep inside the pane committed"));

    let mut across = Window::open();
    let grid = across.grid_pane();
    let edge = across.hero_point(0.95, 0.5);
    let past = egui::pos2(grid.left() + 80.0, across.hero_point(1.0, 0.75).y);
    assert!(
        grid.contains(past),
        "the sweep's far end is not in the grid pane"
    );
    across.frame(vec![
        egui::Event::PointerMoved(from),
        crate::support::harness::button(from, true),
    ]);
    across.frame(vec![egui::Event::PointerMoved(edge)]);
    across.frame(vec![egui::Event::PointerMoved(past)]);
    let ink = across
        .app
        .chart_doc()
        .gesture_ink
        .expect("the sweep drew no ink while the hand was in the grid pane");
    assert!(
        (ink.bottom() - past.y).abs() < 1.0,
        "the ink stops at {} with the hand at {}",
        ink.bottom(),
        past.y
    );
    assert!(
        (ink.right() - within.x).abs() < 1.0,
        "the ink runs to {} rather than the hero's edge at {}",
        ink.right(),
        within.x
    );
    across.frame(vec![crate::support::harness::button(past, false)]);
    across.idle(2);
    let got = intervals(
        &across
            .held()
            .expect("the sweep into the grid pane committed nothing"),
    );
    let names = |v: &[(String, f64, f64)]| v.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&got), names(&expected));
    for ((column, lo_a, hi_a), (_, lo_b, hi_b)) in got.iter().zip(&expected) {
        assert!(
            (lo_a - lo_b).abs() < 1e-6,
            "{column}: the sweep into the grid pane starts at {lo_a}, inside at {lo_b}"
        );
        if column.contains("longitude") {
            assert!(
                hi_a > hi_b,
                "longitude: the sweep into the grid pane stops at {hi_a}, no further than \
                 the hero's edge at {hi_b}"
            );
        } else {
            assert!(
                (hi_a - hi_b).abs() < 1e-6,
                "{column}: the sweep into the grid pane ends at {hi_a}, inside at {hi_b}"
            );
        }
    }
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

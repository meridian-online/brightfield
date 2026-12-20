//! **A committed brush rectangle can be dragged to a new place.** A press
//! inside it moves it with the pointer and commits the moved interval on
//! release; a press outside it draws a new one, as a press there always has.
//!
//! Every gesture below is a real pointer sweep through the whole window —
//! press, move, release — the standing the sibling gesture tiers already
//! give: `tests/committed_selection_ink.rs`'s module doc.
//!
//! # What "equal to a fresh draw" means in floating point
//!
//! The moved interval is held to equal the interval a fresh draw of the
//! moved rectangle commits. The two are not produced by the same arithmetic:
//! a moved rectangle's pixel corners are the *committed* selection's data-space
//! bounds mapped forward through the plot's displayed scale
//! (`Scale::map_f64`) and then, on release, inverted back
//! (`Scale::inverse_f64`) — a round trip that is exact algebraically but not
//! bit-exact in IEEE floating point, while a fresh sweep inverts its raw
//! pixels once. Both are then cut to the digits a pixel tells apart, a fresh
//! sweep outward (low down, high up) and a move to the nearest digit, so a
//! moved brush keeps its width. The two committed values therefore agree to
//! one place of those digits, which is under a pixel, rather than to the bit.

use brightfield_engine::SqlPredicate;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_sql::ir::ScalarValue;

use crate::support::harness::button;
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Fixture and frame driving
// ---------------------------------------------------------------------------

/// California Housing, sampled — the same fixture
/// `tests/canvas_pane_group.rs` and `tests/equal_aspect_resize.rs` open: nine
/// numeric columns and a longitude/latitude pair the generator draws as the
/// point-map hero (`intervalXY`).
fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv")
}

/// A settled window over the fixture, opened as a data file — three frames,
/// the settle count `tests/canvas_pane_group.rs` and `tests/region_gate.rs`
/// both use for a resizable panel's reported size to be read back.
fn window(screen: egui::Rect) -> (MeridianApp, egui::Context, egui::RawInput) {
    window_over(&fixture(), screen)
}

/// [`window`] over the data file at `path`.
fn window_over(
    path: &std::path::Path,
    screen: egui::Rect,
) -> (MeridianApp, egui::Context, egui::RawInput) {
    let path = path.to_path_buf();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    if app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        app.open_queue().ask_verb("show-chart");
        for _ in 0..3 {
            let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
        }
    }
    (app, ctx, raw)
}

/// The window the dashboard baseline is photographed in — derived from the
/// composition, exactly as `capture_png` derives it and as
/// `tests/canvas_pane_group.rs`'s own `baseline_screen` does.
fn baseline_screen() -> egui::Rect {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let (w, h) = boot.window_size();
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))
}

fn frame(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    events: Vec<egui::Event>,
) {
    let mut input = raw.clone();
    input.events = events;
    let _ = ctx.run_ui(input, |ui| app.draw(ui));
}

/// A plain sweep: press at `from`, move to `to`, release: the draw path a
/// press outside a committed rectangle takes, used both to seed a committed
/// rectangle and to draw the independent "fresh" comparison rectangle.
fn sweep(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    frame(
        app,
        ctx,
        raw,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    frame(app, ctx, raw, vec![egui::Event::PointerMoved(to)]);
    frame(app, ctx, raw, vec![button(to, false)]);
    frame(app, ctx, raw, Vec::new());
    frame(app, ctx, raw, Vec::new());
}

/// Press inside `rect` at its centre, drag by `delta`, release — the move
/// gesture end to end.
fn drag_move(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    rect: egui::Rect,
    delta: egui::Vec2,
) {
    let press = rect.center();
    let to = press + delta;
    frame(
        app,
        ctx,
        raw,
        vec![egui::Event::PointerMoved(press), button(press, true)],
    );
    frame(app, ctx, raw, vec![egui::Event::PointerMoved(to)]);
    frame(app, ctx, raw, vec![button(to, false)]);
    frame(app, ctx, raw, Vec::new());
    frame(app, ctx, raw, Vec::new());
}

/// A press and release at the same point — no movement, held one frame the
/// way `tests/canvas_pane_group.rs`'s `a_held_click_on_a_scrolled_tile_clears_the_selection`
/// holds a click, so a phantom travel between press and release would show up
/// here too.
fn click_at(app: &mut MeridianApp, ctx: &egui::Context, raw: &egui::RawInput, at: egui::Pos2) {
    frame(
        app,
        ctx,
        raw,
        vec![egui::Event::PointerMoved(at), button(at, true)],
    );
    frame(app, ctx, raw, Vec::new());
    frame(app, ctx, raw, vec![button(at, false)]);
    frame(app, ctx, raw, Vec::new());
    frame(app, ctx, raw, Vec::new());
}

// ---------------------------------------------------------------------------
// Reading the committed rectangle and the predicate it means
// ---------------------------------------------------------------------------

/// `plot`'s own committed selection, in WINDOW space: the pixel box
/// `PlotHandle::committed_rect` carries is raster-local, the frame `plot.rect`
/// is in, so it is translated by the offset `composed_plot_rects` resolved
/// for `plot.rect`.
fn committed_window_rect(app: &MeridianApp, plot: usize) -> egui::Rect {
    let drawn = app.composed_plot_rects()[plot];
    let handle = &app.chart_doc().composed.plots[plot];
    let cr = handle
        .committed_rect
        .unwrap_or_else(|| panic!("plot {plot} holds no committed selection to move"));
    #[allow(clippy::cast_possible_truncation)]
    let (ox, oy) = (
        drawn.left() - handle.rect.x as f32,
        drawn.top() - handle.rect.y as f32,
    );
    #[allow(clippy::cast_possible_truncation)]
    egui::Rect::from_min_size(
        egui::pos2(ox + cr.x as f32, oy + cr.y as f32),
        egui::vec2(cr.width as f32, cr.height as f32),
    )
}

/// The dashboard's one crossfilter selection, structured — the same
/// `Predicate` `LiveDashboard::selection_sql` renders, read here unrendered
/// so the comparisons below are over the numeric bounds rather than over a
/// formatted string. `"sel"` is the name this fixture's generators write:
/// `chart_kinds::point_map` for the hero, `dashboard`'s column-tile builder
/// for a tile.
fn held(app: &MeridianApp) -> Option<SqlPredicate> {
    app.chart_doc()
        .live_dashboard()?
        .selection_clauses()
        .into_iter()
        .find(|(name, _)| name == "sel")
        .map(|(_, p)| p)
}

/// `(column, lo, hi)` for the interval clauses `p` holds, walking `And` the
/// way `chart_item::gather_selected` does. Panics on a shape this file's
/// gestures do not produce (`Or`, `Point`) — a wrong shape here is a fixture
/// bug, not a case to tolerate quietly.
fn intervals(p: &SqlPredicate) -> Vec<(String, f64, f64)> {
    match p {
        SqlPredicate::And(parts) => parts.iter().flat_map(intervals).collect(),
        SqlPredicate::Interval { column, lo, hi, .. } => {
            let as_f64 = |v: &ScalarValue| match v {
                ScalarValue::Float(v) => *v,
                other => panic!("expected a float bound, got {other:?}"),
            };
            vec![(column.clone(), as_f64(lo), as_f64(hi))]
        }
        other => panic!("expected an interval-shaped predicate, got {other:?}"),
    }
}

/// Two predicates hold the same clauses to one place of the digits their
/// bounds are cut to, which is under a pixel — see the module doc for why a
/// tolerance and not `assert_eq!`.
fn assert_same_interval(a: &SqlPredicate, b: &SqlPredicate, where_: &str) {
    let mut xa = intervals(a);
    let mut xb = intervals(b);
    xa.sort_by(|p, q| p.0.cmp(&q.0));
    xb.sort_by(|p, q| p.0.cmp(&q.0));
    assert_eq!(
        xa.len(),
        xb.len(),
        "{where_}: different clause shape: {xa:?} vs {xb:?}"
    );
    // One place of the finer of the two bounds' printed digits.
    let place = |a: f64, b: f64| {
        let decimals = |v: f64| {
            v.to_string()
                .split_once('.')
                .map_or(0, |(_, d)| d.len() as i32)
        };
        10f64.powi(-decimals(a).max(decimals(b))) + 1e-9
    };
    for ((ca, lo_a, hi_a), (cb, lo_b, hi_b)) in xa.iter().zip(xb.iter()) {
        assert_eq!(ca, cb, "{where_}: different column ({xa:?} vs {xb:?})");
        assert!(
            (lo_a - lo_b).abs() <= place(*lo_a, *lo_b),
            "{where_}: {ca}'s low bound is {lo_a} vs {lo_b}"
        );
        assert!(
            (hi_a - hi_b).abs() <= place(*hi_a, *hi_b),
            "{where_}: {ca}'s high bound is {hi_a} vs {hi_b}"
        );
    }
}

// ---------------------------------------------------------------------------
// The hero map, at the dashboard baseline's window
// ---------------------------------------------------------------------------

/// A point of the hero's own data area, at `fx`/`fy` of its width/height,
/// resolved against the frame the hero was drawn in.
fn hero_point(app: &MeridianApp, fx: f64, fy: f64) -> egui::Pos2 {
    let drawn = app.composed_plot_rects()[0];
    let l = &app.chart_doc().composed.plots[0].layout;
    egui::pos2(
        drawn.left() + (l.plot_x_start() + (l.plot_x_end() - l.plot_x_start()) * fx) as f32,
        drawn.top() + (l.plot_y_start() + (l.plot_y_end() - l.plot_y_start()) * fy) as f32,
    )
}

/// **The whole hero-map claim in one pass**: a press inside the committed
/// rectangle moves it and commits the shifted interval equal to a fresh draw
/// of the moved rectangle; a press inside with no movement leaves the
/// selection as it was, and a press outside draws a new one.
#[test]
fn a_press_inside_the_heros_committed_rectangle_moves_it_and_outside_it_draws_a_new_one() {
    let screen = baseline_screen();
    let (mut app, ctx, raw) = window(screen);

    // Draw the rectangle to be moved.
    let a = hero_point(&app, 0.20, 0.20);
    let b = hero_point(&app, 0.55, 0.55);
    sweep(&mut app, &ctx, &raw, a, b);
    held(&app).expect("fixture check: the sweep committed a selection");

    // A move: press inside, drag, release.
    let rect = committed_window_rect(&app, 0);
    assert!(
        rect.width() > 8.0 && rect.height() > 8.0,
        "fixture check: the committed rectangle {rect:?} has room to press inside of"
    );
    let delta = egui::vec2(40.0, -30.0);
    drag_move(&mut app, &ctx, &raw, rect, delta);
    let moved = held(&app).expect("the move committed a shifted selection");

    // The independent comparison: a fresh sweep drawn directly at the moved
    // rectangle's corners, in a second window that never saw a move.
    let (mut fresh, fctx, fraw) = window(screen);
    sweep(&mut fresh, &fctx, &fraw, rect.min + delta, rect.max + delta);
    let fresh_predicate = held(&fresh).expect("the fresh sweep committed a selection");
    assert_same_interval(
        &moved,
        &fresh_predicate,
        "the moved rectangle's predicate vs a fresh draw of it",
    );

    // A press inside with no movement leaves the selection as it was.
    let rect_now = committed_window_rect(&app, 0);
    click_at(&mut app, &ctx, &raw, rect_now.center());
    let unmoved = held(&app).expect("fixture check: a click inside left a selection standing");
    assert_same_interval(
        &unmoved,
        &moved,
        "a press inside with no movement changed the selection",
    );

    // A press outside draws a new brush.
    let outside_a = hero_point(&app, 0.05, 0.92);
    let outside_b = hero_point(&app, 0.16, 0.99);
    assert!(
        !rect_now.contains(outside_a) && !rect_now.contains(outside_b),
        "fixture check: the outside sweep {outside_a:?}..{outside_b:?} must not touch the \
         committed rectangle {rect_now:?}"
    );
    sweep(&mut app, &ctx, &raw, outside_a, outside_b);
    let redrawn = held(&app).expect("the outside sweep committed a new selection");
    let (mut fresh2, fctx2, fraw2) = window(screen);
    sweep(&mut fresh2, &fctx2, &fraw2, outside_a, outside_b);
    let fresh_outside = held(&fresh2).expect("the fresh outside sweep committed a selection");
    assert_same_interval(
        &redrawn,
        &fresh_outside,
        "a press outside the rectangle did not draw a plain new brush there",
    );
}

/// [`fixture`] without its coordinate pair, so the generator draws no map and
/// the hero is a histogram, brushed along `x` alone (`intervalX`).
fn no_coordinates() -> PathBuf {
    let raw = std::fs::read_to_string(fixture()).expect("the fixture reads");
    let mut lines = raw.lines();
    let header: Vec<&str> = lines.next().expect("a header").split(',').collect();
    let keep: Vec<usize> = (0..header.len())
        .filter(|&i| !matches!(header[i].trim(), "longitude" | "latitude"))
        .collect();
    let pick = |cells: Vec<&str>| {
        keep.iter()
            .map(|&i| cells[i].trim())
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut text = pick(header.clone());
    text.push('\n');
    for line in lines {
        text.push_str(&pick(line.split(',').collect()));
        text.push('\n');
    }
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "committed-brush-move-{}",
        std::thread::current()
            .name()
            .unwrap_or("main")
            .replace("::", "-")
    ));
    std::fs::create_dir_all(&dir).expect("the folder makes");
    let path = dir.join("housing_without_coordinates.csv");
    std::fs::write(&path, text).expect("the file writes");
    path
}

/// **A committed one-axis brush on a histogram hero moves**: a press inside
/// it slides it along `x` and commits the interval a fresh sweep of the
/// moved rectangle commits, and a press inside with no movement leaves it.
#[test]
fn a_committed_one_axis_brush_on_a_histogram_hero_moves() {
    let path = no_coordinates();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let (mut app, ctx, raw) = window_over(&path, screen);
    let hero = &app.chart_doc().composed.plots[0];
    assert!(
        hero.marks
            .contains(&brightfield_spec::vocab::MarkKind::RectY),
        "fixture check: the hero is not a histogram: {:?}",
        hero.marks
    );

    let a = hero_point(&app, 0.20, 0.5);
    let b = hero_point(&app, 0.55, 0.5);
    sweep(&mut app, &ctx, &raw, a, b);
    let first = held(&app).expect("fixture check: the sweep committed a selection");
    assert_eq!(
        intervals(&first).len(),
        1,
        "the histogram's brush is one axis: {first:?}"
    );

    let rect = committed_window_rect(&app, 0);
    assert!(
        rect.width() > 8.0,
        "fixture check: the committed rectangle {rect:?} has room to press inside of"
    );
    let delta = egui::vec2(30.0, 0.0);
    drag_move(&mut app, &ctx, &raw, rect, delta);
    let moved = held(&app).expect("the move committed a shifted selection");
    let shifted = intervals(&moved)[0].1 - intervals(&first)[0].1;
    assert!(
        shifted.abs() > 1e-9,
        "the move left the interval where it was"
    );

    let (mut fresh, fctx, fraw) = window_over(&path, screen);
    sweep(&mut fresh, &fctx, &fraw, rect.min + delta, rect.max + delta);
    let fresh_predicate = held(&fresh).expect("the fresh sweep committed a selection");
    assert_same_interval(
        &moved,
        &fresh_predicate,
        "the moved one-axis rectangle vs a fresh draw of it",
    );

    let rect_now = committed_window_rect(&app, 0);
    click_at(&mut app, &ctx, &raw, rect_now.center());
    let unmoved = held(&app).expect("a click inside left no selection standing");
    assert_same_interval(
        &unmoved,
        &moved,
        "a press inside with no movement changed the selection",
    );
}

/// A point in the hero's left margin, between its allocation's edge and its
/// data area's, at `fy` of the data area's height.
fn left_margin_point(app: &MeridianApp, fy: f64) -> egui::Pos2 {
    let drawn = app.composed_plot_rects()[0];
    let l = &app.chart_doc().composed.plots[0].layout;
    assert!(
        l.plot_x_start() > 8.0,
        "fixture check: the hero has no left margin to sweep in: {}",
        l.plot_x_start()
    );
    egui::pos2(
        drawn.left() + (l.plot_x_start() * 0.5) as f32,
        drawn.top() + (l.plot_y_start() + (l.plot_y_end() - l.plot_y_start()) * fy) as f32,
    )
}

/// The window over `path`, its hero holding a brush swept from `a` to `b`
/// (fractions of its data area), and that brush's clause.
fn brushed(
    path: &std::path::Path,
    screen: egui::Rect,
    a: (f64, f64),
    b: (f64, f64),
) -> (MeridianApp, egui::Context, egui::RawInput, SqlPredicate) {
    let (mut app, ctx, raw) = window_over(path, screen);
    let (from, to) = (hero_point(&app, a.0, a.1), hero_point(&app, b.0, b.1));
    sweep(&mut app, &ctx, &raw, from, to);
    let standing = held(&app).expect("fixture check: the sweep committed a selection");
    (app, ctx, raw, standing)
}

/// **A sweep made wholly in the hero's margin, and a committed brush moved
/// wholly past its data edge, leave the brush as it stood**, on a one-axis
/// histogram hero and a two-axis map hero alike. Either gesture's ink is
/// clamped to the data edge and has no width there, so it covers no row; a
/// commit of `[edge, edge]` would keep almost none and leave a rectangle one
/// pixel wide that cannot be grabbed.
#[test]
fn a_gesture_wholly_past_the_heros_data_edge_leaves_the_brush_as_it_stood() {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let histogram = no_coordinates();
    for (name, path, a, b) in [
        ("histogram", histogram.as_path(), (0.30, 0.5), (0.50, 0.5)),
        ("map", fixture().as_path(), (0.30, 0.30), (0.50, 0.50)),
    ] {
        // A sweep in the left margin, from top to bottom of the data area.
        // The control first: the same press carried into the data commits a
        // new brush, so a press there starts the canvas's brush rather than
        // landing on an axis part that would leave any brush alone.
        let (mut control, cctx, craw, standing) = brushed(path, screen, a, b);
        let top = left_margin_point(&control, 0.2);
        let into = hero_point(&control, 0.8, 0.8);
        sweep(&mut control, &cctx, &craw, top, into);
        let swept = held(&control).unwrap_or_else(|| {
            panic!("{name}: control: the sweep from the margin committed nothing")
        });
        let moved_bound = intervals(&swept)
            .iter()
            .zip(intervals(&standing).iter())
            .any(|(s, t)| (s.1 - t.1).abs() > 1e-6 || (s.2 - t.2).abs() > 1e-6);
        assert!(
            moved_bound,
            "{name}: control: the sweep from the margin into the data left the brush as it stood, \
             so the press did not start the canvas's brush"
        );

        let (mut app, ctx, raw, standing) = brushed(path, screen, a, b);
        let (top, foot) = (left_margin_point(&app, 0.2), left_margin_point(&app, 0.8));
        sweep(&mut app, &ctx, &raw, top, foot);
        let after = held(&app).unwrap_or_else(|| {
            panic!("{name}: the sweep in the margin cleared the standing brush")
        });
        assert_same_interval(
            &after,
            &standing,
            &format!("{name}: a sweep wholly in the margin"),
        );

        // The committed brush moved by more than the data area's width.
        let (mut app, ctx, raw, standing) = brushed(path, screen, a, b);
        let rect = committed_window_rect(&app, 0);
        let width = app.composed_plot_rects()[0].width();
        drag_move(&mut app, &ctx, &raw, rect, egui::vec2(width, 0.0));
        let after = held(&app)
            .unwrap_or_else(|| panic!("{name}: the move past the edge cleared the brush"));
        assert_same_interval(
            &after,
            &standing,
            &format!("{name}: a move wholly past the data edge"),
        );
        let rect_after = committed_window_rect(&app, 0);
        assert!(
            (rect_after.width() - rect.width()).abs() < 1.0,
            "{name}: the brush is {} wide after the move, {} before",
            rect_after.width(),
            rect.width()
        );
    }
}

/// **A one-axis sweep past the hero's data edge commits what its ink
/// covers**: released well past the edge it commits the interval a sweep
/// released at the edge commits, so no row past the edge is taken.
#[test]
fn a_one_axis_sweep_past_the_heros_edge_commits_what_its_ink_covers() {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let path = no_coordinates();

    let (mut at_edge, ctx, raw) = window_over(&path, screen);
    let from = hero_point(&at_edge, 0.4, 0.5);
    let edge = hero_point(&at_edge, 1.0, 0.5);
    sweep(&mut at_edge, &ctx, &raw, from, edge);
    let at_edge_held = held(&at_edge).expect("the sweep to the edge committed");

    let (mut past, pctx, praw) = window_over(&path, screen);
    let far = edge + egui::vec2(80.0, 0.0);
    assert!(
        !past.composed_plot_rects()[0].contains(far),
        "fixture check: the sweep's far end {far:?} is still on the hero"
    );
    sweep(&mut past, &pctx, &praw, from, far);
    let past_held = held(&past).expect("the sweep past the edge committed nothing");
    assert_eq!(
        intervals(&past_held).len(),
        1,
        "the histogram's brush is one axis: {past_held:?}"
    );
    assert_same_interval(
        &past_held,
        &at_edge_held,
        "a one-axis sweep past the edge against one released at it",
    );
}

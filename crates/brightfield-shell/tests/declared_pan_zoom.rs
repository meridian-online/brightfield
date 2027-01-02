//! Declared pan and zoom interactors: `pan`, `panX`, `panY`, `panZoom`,
//! `panZoomX`, `panZoomY`, with `x`, `y`, `xfield`, `yfield`, linked plots,
//! coexistence with a brush, and Reset view.

use brightfield_render::channel::Channel;

use crate::support::picks::{On, Stage, PLAIN};

fn domain(stage: &Stage, plot: usize, channel: Channel) -> (f64, f64) {
    let scale = stage.app.chart_doc().composed.plots[plot]
        .scales
        .get(channel)
        .expect("axis scale drawn");
    (
        scale.domain_min().expect("continuous min"),
        scale.domain_max().expect("continuous max"),
    )
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
}

fn secondary_drag(stage: &mut Stage, from: egui::Pos2, to: egui::Pos2) {
    stage.frame(vec![
        egui::Event::PointerMoved(from),
        egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: PLAIN,
        },
    ]);
    stage.frame(vec![egui::Event::PointerMoved(to)]);
    stage.frame(vec![egui::Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: PLAIN,
    }]);
    stage.frame(Vec::new());
}

fn executes(stage: &mut Stage) -> usize {
    stage
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session()
        .duckdb_execute_count()
}

fn single_plot_spec(interactor: &str) -> String {
    format!(
        "data:\n  t:\n  \
         - {{ a: 0, b: 0 }}\n  \
         - {{ a: 2, b: 2 }}\n  \
         - {{ a: 5, b: 5 }}\n  \
         - {{ a: 8, b: 8 }}\n  \
         - {{ a: 10, b: 10 }}\n\
         width: 400\nheight: 300\n\
         plot:\n  \
         - {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n  \
         - {interactor}\n"
    )
}

#[test]
fn all_six_pan_and_zoom_kinds_honour_exact_axes_and_gestures() {
    let cases = [
        ("{ select: pan, x: $xs, y: $ys }", true, true, false, false),
        ("{ select: panX, x: $xs }", true, false, false, false),
        ("{ select: panY, y: $ys }", false, true, false, false),
        (
            "{ select: panZoom, x: $xs, y: $ys }",
            true,
            true,
            true,
            true,
        ),
        ("{ select: panZoomX, x: $xs }", true, false, true, false),
        ("{ select: panZoomY, y: $ys }", false, true, false, true),
    ];

    for (interactor, pans_x, pans_y, zooms_x, zooms_y) in cases {
        let spec = single_plot_spec(interactor);

        // 1. Plain (primary) diagonal drag pans only the declared axes.
        let mut stage = Stage::open(&spec);
        let x0 = domain(&stage, 0, Channel::X);
        let y0 = domain(&stage, 0, Channel::Y);
        let from = stage.at(0, On::Number(5.0), On::Number(5.0));
        let to = stage.at(0, On::Number(7.0), On::Number(7.0));
        stage.drag(from, to);

        let x1 = domain(&stage, 0, Channel::X);
        let y1 = domain(&stage, 0, Channel::Y);
        assert_eq!(
            !close(x0, x1),
            pans_x,
            "{interactor}: x pan mismatch ({x0:?} -> {x1:?})"
        );
        assert_eq!(
            !close(y0, y1),
            pans_y,
            "{interactor}: y pan mismatch ({y0:?} -> {y1:?})"
        );
        assert_eq!(
            !stage.held("xs").is_empty(),
            pans_x,
            "{interactor}: $xs publish mismatch"
        );
        assert_eq!(
            !stage.held("ys").is_empty(),
            pans_y,
            "{interactor}: $ys publish mismatch"
        );
        // Pan/zoom never draws a brush rectangle over the plot.
        assert!(
            stage.app.chart_doc().composed.plots[0]
                .committed_rect
                .is_none(),
            "{interactor}: pan/zoom must not draw a committed brush band"
        );

        // 2. Reset view restores full extent and clears published clauses.
        assert!(stage.app.chart_doc().navigated(), "{interactor}: navigated");
        assert!(
            stage.app.chart_doc_mut().reset_navigation(),
            "{interactor}: reset"
        );
        assert!(
            !stage.app.chart_doc().navigated(),
            "{interactor}: cleared navigated"
        );
        assert!(
            stage.held("xs").is_empty() && stage.held("ys").is_empty(),
            "{interactor}: reset must clear clauses"
        );
        assert!(
            close(domain(&stage, 0, Channel::X), x0) && close(domain(&stage, 0, Channel::Y), y0),
            "{interactor}: reset did not restore full axes"
        );

        // 3. Wheel zoom moves only when zoom is declared, and only on its axes.
        let aim = stage.at(0, On::Number(5.0), On::Number(5.0));
        stage.zoom(aim, 120.0);
        let xz = domain(&stage, 0, Channel::X);
        let yz = domain(&stage, 0, Channel::Y);
        assert_eq!(
            !close(x0, xz),
            zooms_x,
            "{interactor}: x zoom mismatch ({x0:?} -> {xz:?})"
        );
        assert_eq!(
            !close(y0, yz),
            zooms_y,
            "{interactor}: y zoom mismatch ({y0:?} -> {yz:?})"
        );
        assert_eq!(
            !stage.held("xs").is_empty(),
            zooms_x,
            "{interactor}: $xs wheel publish mismatch"
        );
        assert_eq!(
            !stage.held("ys").is_empty(),
            zooms_y,
            "{interactor}: $ys wheel publish mismatch"
        );
    }
}

#[test]
fn xfield_and_yfield_override_the_published_column_and_filter_linked_views() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0, c: 0, d: 0 }
    - { a: 2, b: 2, c: 2, d: 2 }
    - { a: 5, b: 5, c: 5, d: 5 }
    - { a: 8, b: 8, c: 8, d: 8 }
    - { a: 10, b: 10, c: 10, d: 10 }
hconcat:
  - width: 320
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoom, x: $xs, y: $ys, xfield: c, yfield: d }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $xs }, x: c, y: d }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $ys }, x: c, y: d }
";
    let mut stage = Stage::open(SPEC);
    assert_eq!(stage.rows(1), 5);
    assert_eq!(stage.rows(2), 5);

    let centre = stage.at(0, On::Number(5.0), On::Number(5.0));
    stage.zoom(centre, 240.0);

    let xs = stage.held("xs");
    let ys = stage.held("ys");
    assert!(
        xs.len() == 1 && xs[0].contains("\"c\""),
        "xfield override expected in $xs: {xs:?}"
    );
    assert!(
        ys.len() == 1 && ys[0].contains("\"d\""),
        "yfield override expected in $ys: {ys:?}"
    );
    assert!(
        stage.rows(1) < 5,
        "plot filtered by $xs should narrow: {}",
        stage.rows(1)
    );
    assert!(
        stage.rows(2) < 5,
        "plot filtered by $ys should narrow: {}",
        stage.rows(2)
    );

    assert!(stage.app.chart_doc_mut().reset_navigation());
    assert!(stage.held("xs").is_empty() && stage.held("ys").is_empty());
    assert_eq!(stage.rows(1), 5);
    assert_eq!(stage.rows(2), 5);
}

/// A computed axis pans as a column does: the clause compares its expression,
/// so it filters a chart that draws only the source's columns, and the plot's
/// own query is narrowed to the column the axis is returned in.
#[test]
fn a_computed_axis_pans_and_filters_linked_views() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 2, b: 2 }
    - { a: 5, b: 5 }
    - { a: 8, b: 8 }
    - { a: 10, b: 10 }
hconcat:
  - width: 320
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: { sql: a * 2 }, y: b }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $xs }, x: a, y: b }
";
    let mut stage = Stage::open(SPEC);
    assert_eq!(stage.rows(1), 5);
    let centre = stage.at(0, On::Number(10.0), On::Number(5.0));
    stage.zoom(centre, 240.0);

    let xs = stage.held("xs");
    assert!(xs.len() == 1 && xs[0].contains("a * 2"), "{xs:?}");
    assert!(stage.rows(1) < 5, "the linked chart kept every row");
    let nav = stage
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session()
        .navigation_extents()
        .clone();
    let x = nav["root/hconcat[0]"].x.as_ref().expect("x is navigated");
    assert_eq!(x.column, "__bf_ch_x");
}

#[test]
fn linked_plots_follow_shared_selections_on_settle_and_replace_stale_clauses() {
    const SPEC: &str = "\
data:
  t:
    - { x1: 0, y1: 0, x2: 0, y2: 0 }
    - { x1: 2, y1: 2, x2: 2, y2: 2 }
    - { x1: 5, y1: 5, x2: 5, y2: 5 }
    - { x1: 8, y1: 8, x2: 8, y2: 8 }
    - { x1: 10, y1: 10, x2: 10, y2: 10 }
hconcat:
  - vconcat:
      - width: 260
        height: 200
        plot:
          - { mark: dot, data: { from: t }, x: x1, y: y1 }
          - { select: panZoom, x: $xs, y: $ys }
      - width: 260
        height: 200
        plot:
          - { mark: dot, data: { from: t }, x: x1, y: y2 }
          - { select: panZoom, x: $xs, y: $zs }
  - vconcat:
      - width: 260
        height: 200
        plot:
          - { mark: dot, data: { from: t }, x: x2, y: y1 }
          - { select: panZoom, x: $ws, y: $ys }
      - width: 260
        height: 200
        plot:
          - { mark: dot, data: { from: t }, x: x2, y: y2 }
          - { select: panZoom, x: $ws, y: $zs }
";
    let mut stage = Stage::open(SPEC);
    let p0_x0 = domain(&stage, 0, Channel::X);
    let p0_y0 = domain(&stage, 0, Channel::Y);
    let p1_x0 = domain(&stage, 1, Channel::X);
    let p1_y0 = domain(&stage, 1, Channel::Y);
    let p2_x0 = domain(&stage, 2, Channel::X);
    let p2_y0 = domain(&stage, 2, Channel::Y);
    let p3_x0 = domain(&stage, 3, Channel::X);
    let p3_y0 = domain(&stage, 3, Channel::Y);

    let from = stage.at(0, On::Number(5.0), On::Number(5.0));
    let to = stage.at(0, On::Number(7.0), On::Number(6.5));
    let before_execs = executes(&mut stage);

    // Mid-drag: plot 0 moves under the pointer, while linked plots wait for settle.
    stage.frame(vec![
        egui::Event::PointerMoved(from),
        egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: PLAIN,
        },
    ]);
    stage.frame(vec![egui::Event::PointerMoved(to)]);

    assert!(
        !close(domain(&stage, 0, Channel::X), p0_x0),
        "acted plot must move live during drag"
    );
    assert!(
        close(domain(&stage, 1, Channel::X), p1_x0),
        "linked plot 1 must wait until settle"
    );
    assert!(
        close(domain(&stage, 2, Channel::Y), p2_y0),
        "linked plot 2 must wait until settle"
    );
    assert!(
        stage.held("xs").is_empty() && stage.held("ys").is_empty(),
        "no clause published before settle"
    );
    assert_eq!(
        executes(&mut stage),
        before_execs,
        "zero queries while dragging"
    );

    // Release settles the pan: plot 1 follows $xs, plot 2 follows $ys, plot 3 stays put.
    stage.frame(vec![egui::Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: PLAIN,
    }]);
    stage.frame(Vec::new());

    let p0_x1 = domain(&stage, 0, Channel::X);
    let p0_y1 = domain(&stage, 0, Channel::Y);
    assert!(
        close(domain(&stage, 1, Channel::X), p0_x1),
        "plot 1 x should follow $xs: {:?} vs {:?}",
        domain(&stage, 1, Channel::X),
        p0_x1
    );
    assert!(
        close(domain(&stage, 1, Channel::Y), p1_y0),
        "plot 1 y ($zs) must stay unchanged"
    );
    assert!(
        close(domain(&stage, 2, Channel::X), p2_x0),
        "plot 2 x ($ws) must stay unchanged"
    );
    assert!(
        close(domain(&stage, 2, Channel::Y), p0_y1),
        "plot 2 y should follow $ys: {:?} vs {:?}",
        domain(&stage, 2, Channel::Y),
        p0_y1
    );
    assert!(
        close(domain(&stage, 3, Channel::X), p3_x0) && close(domain(&stage, 3, Channel::Y), p3_y0),
        "plot 3 shares neither selection and must not move"
    );

    // Panning plot 1 in the opposite direction replaces plot 0's stale $xs
    // clause rather than intersecting them, and moves plot 0's x while keeping
    // plot 0's y at $ys.
    let p1_from = stage.at(1, On::Number(5.0), On::Number(5.0));
    let p1_to = stage.at(1, On::Number(2.0), On::Number(5.0));
    stage.drag(p1_from, p1_to);

    let xs_after = stage.held("xs");
    assert_eq!(
        xs_after.len(),
        1,
        "plot 1 must replace plot 0's stale $xs clause: {xs_after:?}"
    );
    let p1_x2 = domain(&stage, 1, Channel::X);
    assert!(!close(p1_x2, p0_x1), "plot 1 x moved to a new range");
    assert!(
        close(domain(&stage, 0, Channel::X), p1_x2),
        "plot 0 x followed plot 1's $xs"
    );
    assert!(
        close(domain(&stage, 0, Channel::Y), p0_y1),
        "plot 0 y stayed at $ys"
    );

    // Reset view clears all selections and restores every plot.
    assert!(stage.app.chart_doc_mut().reset_navigation());
    assert!(
        stage.held("xs").is_empty()
            && stage.held("ys").is_empty()
            && stage.held("ws").is_empty()
            && stage.held("zs").is_empty()
    );
    assert!(close(domain(&stage, 0, Channel::X), p0_x0));
    assert!(close(domain(&stage, 0, Channel::Y), p0_y0));
    assert!(close(domain(&stage, 1, Channel::X), p1_x0));
    assert!(close(domain(&stage, 2, Channel::Y), p2_y0));
}

#[test]
fn brush_and_pan_on_one_plot_use_primary_and_secondary_drag() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 2, b: 2 }
    - { a: 5, b: 5 }
    - { a: 8, b: 8 }
    - { a: 10, b: 10 }
hconcat:
  - width: 300
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: intervalX, as: $brush }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $brush }, x: a, y: b }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $xs }
";
    let mut stage = Stage::open(SPEC);
    let p0_x0 = domain(&stage, 0, Channel::X);
    let p2_x0 = domain(&stage, 2, Channel::X);

    // Plain (primary) drag brushes $brush and leaves $xs untouched.
    let from = stage.at(0, On::Number(1.0), On::Number(5.0));
    let to = stage.at(0, On::Number(6.0), On::Number(5.0));
    stage.drag(from, to);

    assert_eq!(stage.held("brush").len(), 1);
    assert_eq!(stage.rows(1), 2, "brush filtered plot 1 to rows 2 and 5");
    assert!(stage.held("xs").is_empty(), "primary drag must not pan");
    assert!(close(domain(&stage, 0, Channel::X), p0_x0));
    assert!(close(domain(&stage, 2, Channel::X), p2_x0));

    // Secondary drag pans $xs (moving plot 0 and linked plot 2) without
    // clearing $brush.
    let pan_from = stage.at(0, On::Number(5.0), On::Number(5.0));
    let pan_to = stage.at(0, On::Number(7.0), On::Number(5.0));
    secondary_drag(&mut stage, pan_from, pan_to);

    assert_eq!(stage.held("xs").len(), 1, "secondary drag published $xs");
    assert_eq!(stage.held("brush").len(), 1, "pan kept $brush standing");
    let p0_x1 = domain(&stage, 0, Channel::X);
    assert!(!close(p0_x1, p0_x0));
    assert!(
        close(domain(&stage, 2, Channel::X), p0_x1),
        "linked plot 2 followed $xs"
    );

    // Clear selection clears $brush and leaves $xs and the panned view intact.
    stage.app.chart_doc_mut().clear_selection();
    assert!(stage.held("brush").is_empty());
    assert_eq!(stage.rows(1), 5);
    assert_eq!(stage.held("xs").len(), 1);
    assert!(close(domain(&stage, 0, Channel::X), p0_x1));
    assert!(close(domain(&stage, 2, Channel::X), p0_x1));

    // Reset view clears $xs and restores plot 0 and plot 2.
    assert!(stage.app.chart_doc_mut().reset_navigation());
    assert!(stage.held("xs").is_empty());
    assert!(close(domain(&stage, 0, Channel::X), p0_x0));
    assert!(close(domain(&stage, 2, Channel::X), p2_x0));
}

#[test]
fn undeclared_plot_remains_navigable_without_publishing() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 5, b: 5 }
    - { a: 10, b: 10 }
width: 400
height: 300
plot:
  - { mark: dot, data: { from: t }, x: a, y: b }
";
    let mut stage = Stage::open(SPEC);
    let x0 = domain(&stage, 0, Channel::X);
    let from = stage.at(0, On::Number(5.0), On::Number(5.0));
    let to = stage.at(0, On::Number(7.0), On::Number(5.0));
    secondary_drag(&mut stage, from, to);

    assert!(
        !close(domain(&stage, 0, Channel::X), x0),
        "undeclared plot still pans on secondary drag"
    );
    assert!(
        stage.app.chart_doc().selection_sql().is_none(),
        "undeclared navigation publishes no selection"
    );
}

#[test]
fn pan_zoom_on_time_axis_publishes_timestamp_bounds_and_filters_linked_view() {
    const SPEC: &str = "\
data:
  t:
    query: SELECT make_timestamp(1704067200000000 + i * 86400000000) AS at, i AS v FROM range(10) r(i)
hconcat:
  - width: 320
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: at, y: v }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $xs }, x: at, y: v }
";
    let mut stage = Stage::open(SPEC);
    assert_eq!(stage.rows(1), 10);

    let mid = 1_704_067_200_000_000_f64 + 4.5 * 86_400_000_000_f64;
    let aim = stage.at(0, On::Number(mid), On::Number(4.5));
    stage.zoom(aim, 240.0);

    let xs = stage.held("xs");
    assert!(
        xs.len() == 1 && xs[0].contains("make_timestamp"),
        "expected timestamp clause on $xs: {xs:?}"
    );
    assert!(
        stage.rows(1) < 10 && stage.rows(1) > 0,
        "linked time plot should narrow: {}",
        stage.rows(1)
    );

    assert!(stage.app.chart_doc_mut().reset_navigation());
    assert!(stage.held("xs").is_empty());
    assert_eq!(stage.rows(1), 10);
}

#[test]
fn pan_zoom_and_toggle_on_one_plot_disambiguate_click_from_drag() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 2, b: 2 }
    - { a: 5, b: 5 }
    - { a: 8, b: 8 }
    - { a: 10, b: 10 }
hconcat:
  - width: 300
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b, r: 6 }
      - { select: toggleX, as: $pick }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $pick }, x: a, y: b }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $xs }
";
    let mut stage = Stage::open(SPEC);
    let p0_x0 = domain(&stage, 0, Channel::X);
    let p2_x0 = domain(&stage, 2, Channel::X);

    // Click within slop chooses the dot and does not pan.
    let dot = stage.at(0, On::Number(5.0), On::Number(5.0));
    stage.click(dot, PLAIN);
    assert_eq!(stage.held("pick").len(), 1, "click toggled $pick");
    assert_eq!(stage.rows(1), 1, "toggle filtered plot 1 to the chosen row");
    assert!(stage.held("xs").is_empty(), "click must not pan");
    assert!(close(domain(&stage, 0, Channel::X), p0_x0));
    assert!(close(domain(&stage, 2, Channel::X), p2_x0));

    // Drag past slop pans $xs and leaves $pick untouched.
    let from = stage.at(0, On::Number(5.0), On::Number(5.0));
    let to = stage.at(0, On::Number(8.0), On::Number(5.0));
    stage.drag(from, to);
    assert_eq!(stage.held("xs").len(), 1, "drag published $xs");
    assert_eq!(stage.held("pick").len(), 1, "drag kept $pick intact");
    assert_eq!(stage.rows(1), 1);
    let p0_x1 = domain(&stage, 0, Channel::X);
    assert!(!close(p0_x1, p0_x0));
    assert!(close(domain(&stage, 2, Channel::X), p0_x1));
}

#[test]
fn pan_zoom_with_unnamed_axis_updates_and_resets_locally() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 2, b: 2 }
    - { a: 5, b: 5 }
    - { a: 8, b: 8 }
    - { a: 10, b: 10 }
hconcat:
  - width: 320
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoom, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $xs }
";
    let mut stage = Stage::open(SPEC);
    let p0_x0 = domain(&stage, 0, Channel::X);
    let p0_y0 = domain(&stage, 0, Channel::Y);
    let p1_x0 = domain(&stage, 1, Channel::X);
    let p1_y0 = domain(&stage, 1, Channel::Y);

    let from = stage.at(0, On::Number(5.0), On::Number(5.0));
    let to = stage.at(0, On::Number(7.0), On::Number(7.0));
    stage.drag(from, to);

    let p0_x1 = domain(&stage, 0, Channel::X);
    let p0_y1 = domain(&stage, 0, Channel::Y);
    assert!(!close(p0_x1, p0_x0), "named x moved");
    assert!(!close(p0_y1, p0_y0), "unnamed local y moved");
    assert_eq!(stage.held("xs").len(), 1);
    assert!(
        close(domain(&stage, 1, Channel::X), p0_x1),
        "plot 1 x followed $xs"
    );
    assert!(
        close(domain(&stage, 1, Channel::Y), p1_y0),
        "plot 1 y stayed at baseline"
    );

    // Reset view clears both the published $xs and the unnamed local y extent.
    assert!(stage.app.chart_doc_mut().reset_navigation());
    assert!(stage.held("xs").is_empty());
    assert!(close(domain(&stage, 0, Channel::X), p0_x0));
    assert!(close(domain(&stage, 0, Channel::Y), p0_y0));
    assert!(close(domain(&stage, 1, Channel::X), p1_x0));
    assert!(close(domain(&stage, 1, Channel::Y), p1_y0));
}

#[test]
fn pan_zoom_clauses_stay_out_of_keep_as_filter_and_route_readout_dismiss_to_reset() {
    use brightfield_shell::chart_item::{ChartItem, PREDICATE_READOUT};
    use brightfield_shell::navigation::verb::RESET_EXTENT;
    use brightfield_workbench::subject::HideAffordance;
    use brightfield_workbench::{Item, Verb};

    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 2, b: 2 }
    - { a: 5, b: 5 }
    - { a: 8, b: 8 }
    - { a: 10, b: 10 }
hconcat:
  - width: 320
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t, filterBy: $xs }, x: a, y: b }
";
    let mut stage = Stage::open(SPEC);
    let from = stage.at(0, On::Number(5.0), On::Number(5.0));
    let to = stage.at(0, On::Number(7.0), On::Number(5.0));
    stage.drag(from, to);

    let doc = stage.app.chart_doc();
    assert!(
        doc.brush_filter_sql().is_none(),
        "pan/zoom clause must not leak into Keep as filter"
    );
    assert!(
        !doc.live_dashboard().expect("live").rows_narrowed(),
        "pan/zoom-only clause must not trigger grid Clear selection"
    );
    let subject = ChartItem::new().subject(doc);
    let entry = subject
        .status
        .iter()
        .find(|e| e.id == PREDICATE_READOUT)
        .expect("predicate readout shown");
    assert_eq!(
        entry.hide,
        HideAffordance::Verb(Verb::new(RESET_EXTENT)),
        "pan/zoom-only readout dismiss must route to reset-extent"
    );
}

#[test]
fn single_axis_pan_zoom_keeps_written_domain_axis_unnavigated_for_grid_marks() {
    const SPEC: &str = "\
data:
  t:
    - { a: 10.5, b: 10.5 }
    - { a: 50.5, b: 10.5 }
    - { a: 50.5, b: 60.5 }
    - { a: 90.5, b: 60.5 }
width: 320
height: 240
xDomain: [0, 100]
yDomain: [0, 100]
plot:
  - { mark: raster, data: { from: t }, x: a, y: b }
  - { select: panZoomX, x: $xs }
";
    let mut stage = Stage::open(SPEC);
    let y0 = domain(&stage, 0, Channel::Y);
    assert!(close(y0, (0.0, 100.0)));

    let aim = stage.at(0, On::Number(50.0), On::Number(50.0));
    stage.zoom(aim, 120.0);

    let scales = &stage.app.chart_doc().composed.plots[0].scales;
    assert!(
        scales.axis_navigated(Channel::X),
        "zoomed x axis should be marked navigated"
    );
    assert!(
        !scales.axis_navigated(Channel::Y),
        "untouched y axis with written yDomain must stay unnavigated so grid cell pitch holds"
    );
    assert!(
        close(domain(&stage, 0, Channel::Y), (0.0, 100.0)),
        "written yDomain must stay at [0, 100]"
    );
}

#[test]
fn zero_delta_pan_along_undeclared_axis_does_not_publish_or_navigate() {
    let spec = single_plot_spec("{ select: panX, x: $xs }");
    let mut stage = Stage::open(&spec);
    let x0 = domain(&stage, 0, Channel::X);

    // Purely vertical drag on a panX plot moves no allowed axis.
    let from = stage.at(0, On::Number(5.0), On::Number(2.0));
    let to = stage.at(0, On::Number(5.0), On::Number(8.0));
    stage.drag(from, to);

    assert!(
        !stage.app.chart_doc().navigated(),
        "vertical-only drag on panX must not mark the view navigated"
    );
    assert!(
        stage.held("xs").is_empty(),
        "vertical-only drag on panX must not publish $xs"
    );
    assert!(close(domain(&stage, 0, Channel::X), x0));

    // Keyboard pan along y only on a panX plot does nothing.
    assert!(
        !stage.app.chart_doc_mut().pan_view(0.0, 0.15),
        "vertical-only pan_view on panX must return false"
    );
    assert!(!stage.app.chart_doc().navigated());
    assert!(stage.held("xs").is_empty());
}

#[test]
fn fixed_domain_axis_keeps_its_scale_when_single_axis_pan_leaves_the_data() {
    const SPEC: &str = "\
data:
  t:
    - { a: 0, b: 0 }
    - { a: 5, b: 5 }
    - { a: 10, b: 10 }
hconcat:
  - width: 300
    height: 240
    yDomain: Fixed
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
";
    let mut stage = Stage::open(SPEC);
    let y0 = domain(&stage, 0, Channel::Y);

    // Pan plot 0 far past its data along x so it enters the empty-under-navigation fallback.
    let from = stage.at(0, On::Number(10.0), On::Number(5.0));
    let to = egui::pos2(from.x - 400.0, from.y);
    stage.drag(from, to);

    let y_scale = stage.app.chart_doc().composed.plots[0]
        .scales
        .get(Channel::Y);
    assert!(
        y_scale.is_some(),
        "yDomain: Fixed axis must retain its scale when panned past all data"
    );
    assert!(
        close(domain(&stage, 0, Channel::Y), y0),
        "yDomain: Fixed axis must keep its initial domain"
    );
}

#[test]
fn fixed_log_axis_keeps_log_scale_and_domain_when_panning_x_on_subset_and_past_data() {
    use brightfield_render::scale::Scale;

    const SPEC: &str = "\
data:
  t:
    - { a: 1, b: 1 }
    - { a: 5, b: 10 }
    - { a: 10, b: 1000 }
hconcat:
  - width: 300
    height: 240
    yScale: log
    yDomain: Fixed
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $xs }
  - width: 240
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
";
    let mut stage = Stage::open(SPEC);
    let y0 = domain(&stage, 0, Channel::Y);
    assert!(matches!(
        stage.app.chart_doc().composed.plots[0]
            .scales
            .get(Channel::Y),
        Some(Scale::Log { .. })
    ));

    // Zoom x onto a strict subset excluding the high y point (a=10, b=1000).
    let low = stage.at(0, On::Number(3.0), On::Number(10.0));
    stage.zoom(low, 240.0);
    assert!(
        matches!(
            stage.app.chart_doc().composed.plots[0]
                .scales
                .get(Channel::Y),
            Some(Scale::Log { .. })
        ),
        "yScale: log with yDomain: Fixed must remain Scale::Log on subset"
    );
    assert!(
        close(domain(&stage, 0, Channel::Y), y0),
        "yDomain: Fixed log axis must hold its initial domain on subset"
    );

    // Pan x far past all data into the empty-under-navigation fallback.
    let from = stage.at(0, On::Number(5.0), On::Number(10.0));
    let to = egui::pos2(from.x - 500.0, from.y);
    stage.drag(from, to);
    assert!(
        matches!(
            stage.app.chart_doc().composed.plots[0]
                .scales
                .get(Channel::Y),
            Some(Scale::Log { .. })
        ),
        "yScale: log with yDomain: Fixed must remain Scale::Log when panned past data"
    );
    assert!(
        close(domain(&stage, 0, Channel::Y), y0),
        "yDomain: Fixed log axis must keep its initial domain when panned past data"
    );
}

#[test]
fn single_selection_shared_by_brush_and_pan_zoom_prunes_evicted_brush() {
    use brightfield_shell::chart_item::{ChartItem, PREDICATE_READOUT};
    use brightfield_shell::navigation::verb::RESET_EXTENT;
    use brightfield_workbench::subject::HideAffordance;
    use brightfield_workbench::{Item, Verb};

    const SPEC: &str = "\
params:
  shared: { select: single }
data:
  t:
    - { a: 0, b: 0 }
    - { a: 2, b: 2 }
    - { a: 5, b: 5 }
    - { a: 8, b: 8 }
    - { a: 10, b: 10 }
hconcat:
  - width: 280
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: intervalX, as: $shared }
  - width: 280
    height: 240
    plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomX, x: $shared }
";
    let mut stage = Stage::open(SPEC);

    // 1. Brush plot 0 on the shared `single` selection.
    let b_from = stage.at(0, On::Number(1.0), On::Number(5.0));
    let b_to = stage.at(0, On::Number(6.0), On::Number(5.0));
    stage.drag(b_from, b_to);
    assert!(stage.app.chart_doc().selection_active());

    // 2. Pan plot 1 on the same `single` selection, evicting the brush.
    let p_from = stage.at(1, On::Number(5.0), On::Number(5.0));
    let p_to = stage.at(1, On::Number(7.0), On::Number(5.0));
    stage.drag(p_from, p_to);

    let p1_x_after_pan = domain(&stage, 1, Channel::X);
    assert!(
        !stage.app.chart_doc().selection_active(),
        "evicted brush must be pruned from active_selections"
    );
    let subject = ChartItem::new().subject(stage.app.chart_doc());
    let entry = subject
        .status
        .iter()
        .find(|e| e.id == PREDICATE_READOUT)
        .expect("predicate readout shown");
    assert_eq!(
        entry.hide,
        HideAffordance::Verb(Verb::new(RESET_EXTENT)),
        "readout dismiss must route to reset-extent once pan/zoom owns $shared"
    );

    // 3. Clear selection must leave the pan/zoom clause and viewport intact.
    stage.app.chart_doc_mut().clear_selection();
    assert_eq!(stage.held("shared").len(), 1);
    assert!(close(domain(&stage, 1, Channel::X), p1_x_after_pan));
}

/// A drag on a log, a power or a clamped axis takes the value under the pointer
/// with it, and what it publishes is the range the axis then shows.
#[test]
fn a_pan_on_a_tuned_axis_keeps_the_value_under_the_pointer() {
    for settings in [
        "xScale: log",
        "xScale: pow\nxExponent: 2",
        "xScale: symlog\nxConstant: 3",
        "xClamp: true",
        "xPercent: true",
    ] {
        let spec = format!(
            "data:\n  t:\n  - {{ a: 4, b: 1 }}\n  - {{ a: 6, b: 2 }}\n  - {{ a: 9, b: 3 }}\n\
             width: 400\nheight: 300\n{settings}\nplot:\n\
             - {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n\
             - {{ select: panX, x: $xs }}\n"
        );
        let mut stage = Stage::open(&spec);
        let before = domain(&stage, 0, Channel::X);
        let from = stage.at(0, On::Number(6.0), On::Number(2.0));
        stage.drag(from, from + egui::vec2(24.0, 0.0));
        let after = domain(&stage, 0, Channel::X);
        assert!(after.0 < before.0, "{settings}: {before:?} to {after:?}");
        let now = stage.at(0, On::Number(6.0), On::Number(2.0));
        assert!(
            (now.x - from.x - 24.0).abs() < 0.1,
            "{settings}: 6 went from {} to {}",
            from.x,
            now.x
        );
        assert_eq!(stage.held("xs").len(), 1, "{settings}");
    }
}

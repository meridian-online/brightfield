//! A region, as `select: region` declares it: a dragged rectangle publishes the
//! values of the marks it touches, stands where it was drawn, and can be moved.

use crate::support::picks::{On, Stage, PLAIN};

const SPEC: &str = "data:\n  t:\n  \
    - { a: 1, b: 1, name: p }\n  \
    - { a: 2, b: 2, name: q }\n  \
    - { a: 8, b: 8, name: r }\n  \
    - { a: 9, b: 9, name: q }\n\
    hconcat:\n- width: 400\n  height: 300\n  plot:\n  \
    - { mark: dot, data: { from: t }, x: a, y: b, z: name }\n  \
    - { select: region, channels: [z], as: $pick }\n\
    - width: 300\n  height: 300\n  plot:\n  \
    - { mark: dot, data: { from: t, filterBy: $pick }, x: a, y: b }\n";

#[test]
fn a_region_publishes_the_values_it_touches_and_a_click_off_it_clears() {
    let mut stage = Stage::open(SPEC);
    let from = stage.at(0, On::Number(1.5), On::Number(2.5));
    let to = stage.at(0, On::Number(2.5), On::Number(1.5));
    stage.drag(from, to);
    // The rows named `q`, one of which lies outside the rectangle.
    assert_eq!(stage.held("pick"), ["\"name\" = 'q'"]);
    assert_eq!(stage.rows(1), 2);

    let ink = stage.app.chart_doc().region_ink.clone();
    assert_eq!(ink.len(), 1);
    assert!((ink[0].min - from).length() < 1.0, "{ink:?} from {from:?}");
    assert!((ink[0].max - to).length() < 1.0, "{ink:?} to {to:?}");

    let off = stage.at(0, On::Number(5.0), On::Number(8.0));
    stage.click(off, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert!(stage.app.chart_doc().region_ink.is_empty());
    assert_eq!(stage.rows(1), 4);
}

#[test]
fn a_region_over_no_mark_keeps_no_row() {
    let mut stage = Stage::open(SPEC);
    let from = stage.at(0, On::Number(4.0), On::Number(6.0));
    let to = stage.at(0, On::Number(6.0), On::Number(4.0));
    stage.drag(from, to);
    assert_eq!(stage.held("pick"), ["FALSE"]);
    assert_eq!(stage.rows(1), 0);
}

/// A press inside a standing region moves it, and what it touches follows. A
/// click inside it leaves it as it is.
#[test]
fn a_region_can_be_moved() {
    let mut stage = Stage::open(SPEC);
    let from = stage.at(0, On::Number(0.6), On::Number(1.4));
    let to = stage.at(0, On::Number(1.4), On::Number(0.6));
    stage.drag(from, to);
    assert_eq!(stage.held("pick"), ["\"name\" = 'p'"]);

    let inside = stage.at(0, On::Number(1.2), On::Number(1.2));
    stage.click(inside, PLAIN);
    assert_eq!(stage.held("pick"), ["\"name\" = 'p'"]);

    let there = stage.at(0, On::Number(8.2), On::Number(8.2));
    stage.drag(inside, there);
    assert_eq!(stage.held("pick"), ["\"name\" = 'r'"]);
    assert_eq!(stage.rows(1), 1);
}

/// The rectangle stays around the marks it chose when the plot is zoomed.
#[test]
fn a_region_follows_its_marks_through_a_zoom() {
    let mut stage = Stage::open(SPEC);
    let from = stage.at(0, On::Number(1.5), On::Number(2.5));
    let to = stage.at(0, On::Number(2.5), On::Number(1.5));
    stage.drag(from, to);
    let before = stage.app.chart_doc().region_ink[0];

    stage.zoom(stage.at(0, On::Number(2.0), On::Number(2.0)), 60.0);
    let after = stage.app.chart_doc().region_ink[0];
    assert!(
        after.width() > before.width() * 1.05,
        "{before:?} {after:?}"
    );
    let corner = stage.at(0, On::Number(1.5), On::Number(2.5));
    assert!(
        (after.min - corner).length() < 1.0,
        "{after:?} at {corner:?}"
    );
    assert_eq!(stage.held("pick"), ["\"name\" = 'q'"]);
}

/// A drag along the tick labels covers none of the plot, so it leaves the
/// standing region and its clause alone.
#[test]
fn a_drag_in_the_margin_leaves_a_region_as_it_was() {
    let mut stage = Stage::open(SPEC);
    let from = stage.at(0, On::Number(1.5), On::Number(2.5));
    let to = stage.at(0, On::Number(2.5), On::Number(1.5));
    stage.drag(from, to);
    let before = stage.app.chart_doc().region_ink.clone();

    let doc = stage.app.chart_doc();
    let area = doc.composed.plots[0].data_area();
    let page = doc.raster_rect.expect("the page was drawn").min;
    let below =
        |x: f64| page + egui::vec2((area.x + x) as f32, (area.y + area.height + 6.0) as f32);
    let (left, right) = (below(20.0), below(120.0));
    stage.drag(left, right);
    assert_eq!(stage.held("pick"), ["\"name\" = 'q'"]);
    assert_eq!(stage.app.chart_doc().region_ink, before);
}

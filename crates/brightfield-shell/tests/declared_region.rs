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

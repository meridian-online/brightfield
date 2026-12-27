//! A brush whose selection the file never declares, as an overview and its
//! detail are often written: the detail follows the brush all the same.

use crate::support::picks::{On, Stage, PLAIN};

const SPEC: &str = "data:\n  t:\n  \
    - { a: 1, b: 1 }\n  \
    - { a: 2, b: 2 }\n  \
    - { a: 3, b: 3 }\n  \
    - { a: 9, b: 9 }\n\
    vconcat:\n- width: 400\n  height: 200\n  plot:\n  \
    - { mark: dot, data: { from: t }, x: a, y: b }\n  \
    - { select: intervalX, as: $brush }\n\
    - width: 400\n  height: 200\n  plot:\n  \
    - { mark: dot, data: { from: t, filterBy: $brush }, x: a, y: b }\n";

#[test]
fn a_detail_follows_a_brush_on_an_undeclared_selection() {
    let mut stage = Stage::open(SPEC);
    assert_eq!(stage.rows(1), 4);

    let from = stage.at(0, On::Number(1.5), On::Number(5.0));
    let to = stage.at(0, On::Number(3.5), On::Number(5.0));
    stage.drag(from, to);
    assert_eq!(stage.held("brush").len(), 1);
    assert_eq!(stage.rows(1), 2);
    assert_eq!(stage.rows(0), 4, "the overview keeps every row");

    let off = stage.at(0, On::Number(7.0), On::Number(5.0));
    stage.click(off, PLAIN);
    assert!(stage.held("brush").is_empty());
    assert_eq!(stage.rows(1), 4);
}

/// A brush over the second of two layers reads that layer's column, and still
/// stands as a rectangle a press can move.
#[test]
fn a_brush_that_reads_a_second_layers_column_keeps_its_rectangle() {
    let mut stage = Stage::open(
        "data:\n  t:\n  - { a: 1, c: 2, b: 1 }\n  - { a: 5, c: 6, b: 5 }\n  \
         - { a: 9, c: 8, b: 9 }\n\
         width: 400\nheight: 300\nplot:\n\
         - { mark: dot, data: { from: t }, x: a, y: b }\n\
         - { mark: dot, data: { from: t }, x: c, y: b }\n\
         - { select: intervalX, as: $brush }\n",
    );
    let from = stage.at(0, On::Number(4.0), On::Number(3.0));
    let to = stage.at(0, On::Number(7.0), On::Number(3.0));
    stage.drag(from, to);
    let held = stage.held("brush");
    assert!(held.len() == 1 && held[0].contains("\"c\""), "{held:?}");
    assert!(stage.app.chart_doc().composed.plots[0]
        .committed_rect
        .is_some());
}

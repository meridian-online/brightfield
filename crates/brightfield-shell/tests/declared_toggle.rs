//! A click on a drawn mark, as `toggle`, `toggleX`, `toggleY`, `toggleZ` and
//! `toggleColor` declare it: what it publishes, what a second view then draws,
//! and what takes it away again.

use crate::support::picks::{On, Stage, PLAIN, SHIFT};

const DATA: &str = "data:\n  t:\n  \
    - { kind: a, year: 2024, n: 4 }\n  \
    - { kind: a, year: 2025, n: 6 }\n  \
    - { kind: b, year: 2024, n: 8 }\n  \
    - { kind: b, year: 2025, n: 2 }\n  \
    - { kind: c, year: 2024, n: 5 }\n";

/// A plot holding `left`'s items beside dots over the same rows, which `$pick`
/// filters. The dots' mark comes last.
fn beside(params: &str, left: &str) -> String {
    format!(
        "{params}{DATA}hconcat:\n- width: 360\n  height: 300\n  plot:\n{left}\
         - width: 300\n  height: 300\n  plot:\n  \
         - {{ mark: dot, data: {{ from: t, filterBy: $pick }}, x: year, y: n }}\n"
    )
}

#[test]
fn a_click_on_a_bar_filters_the_other_view_and_a_second_click_lets_go() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: barX, data: { from: t }, x: { sum: n }, y: kind }\n  \
           - { select: toggleY, as: $pick }\n",
    ));
    let dots = 1;
    assert_eq!(stage.rows(dots), 5);

    let bar = stage.at(0, On::Number(2.0), On::Band("a"));
    stage.click(bar, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'a'"]);
    assert_eq!(stage.rows(dots), 2);

    let other = stage.at(0, On::Number(2.0), On::Band("c"));
    stage.click(other, SHIFT);
    assert_eq!(stage.held("pick"), ["(\"kind\" = 'a' OR \"kind\" = 'c')"]);
    assert_eq!(stage.rows(dots), 3);

    stage.click(other, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'c'"]);
    stage.click(other, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(dots), 5);
}

/// The bar for `c` ends at 5 and the axis runs to 10, so a click at 9 on its row
/// is on no bar.
#[test]
fn a_click_past_the_end_of_a_bar_clears() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: barX, data: { from: t }, x: { sum: n }, y: kind }\n  \
           - { select: toggleY, as: $pick }\n",
    ));
    let bar = stage.at(0, On::Number(2.0), On::Band("c"));
    stage.click(bar, PLAIN);
    assert_eq!(stage.rows(1), 1);
    let past = stage.at(0, On::Number(9.0), On::Band("c"));
    stage.click(past, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(1), 5);
}

#[test]
fn a_toggle_over_two_channels_publishes_the_pair() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: cell, data: { from: t }, x: year, y: kind, fill: n }\n  \
           - { select: toggle, channels: [x, y], as: $pick }\n",
    ));
    let cell = stage.at(0, On::Band("2025"), On::Band("b"));
    stage.click(cell, PLAIN);
    assert_eq!(
        stage.held("pick"),
        ["(\"year\", \"kind\") IN ((2025, 'b'))"]
    );
    assert_eq!(stage.rows(1), 1);
    let next = stage.at(0, On::Band("2024"), On::Band("c"));
    stage.click(next, SHIFT);
    assert_eq!(stage.rows(1), 2);
}

/// The colour is read from `fill`, and `z` from the column of that name, though
/// neither places the dot.
#[test]
fn a_toggle_over_the_colour_or_z_reads_the_clicked_dots_own_value() {
    for select in ["toggleColor", "toggleZ"] {
        let mut stage = Stage::open(&beside(
            "",
            &format!(
                "  - {{ mark: dot, data: {{ from: t }}, x: year, y: n, fill: kind, z: kind, r: 6 }}\n  \
                   - {{ select: {select}, as: $pick }}\n"
            ),
        ));
        let dot = stage.at(0, On::Number(2024.0), On::Number(8.0));
        stage.click(dot, PLAIN);
        assert_eq!(stage.held("pick"), ["\"kind\" = 'b'"], "{select}");
        assert_eq!(stage.rows(1), 2, "{select}");
    }
}

/// Under a crossfilter a toggle spares every mark of its plot, and with
/// `peers: false` its own mark alone.
#[test]
fn peers_false_filters_the_other_marks_of_the_plot() {
    for (peers, behind) in [("true", 5), ("false", 2)] {
        let mut stage = Stage::open(&beside(
            "params:\n  pick: { select: crossfilter }\n",
            &format!(
                "  - {{ mark: dot, data: {{ from: t, filterBy: $pick }}, x: n, y: kind, r: 2 }}\n  \
                   - {{ mark: barX, data: {{ from: t, filterBy: $pick }}, x: {{ sum: n }}, y: kind }}\n  \
                   - {{ select: toggleY, as: $pick, peers: {peers} }}\n"
            ),
        ));
        let bar = stage.at(0, On::Number(1.0), On::Band("a"));
        stage.click(bar, PLAIN);
        assert_eq!(stage.rows(0), behind, "peers: {peers}");
        assert_eq!(stage.rows(1), 3, "a toggle spares its own bars");
        assert_eq!(stage.rows(2), 2);
    }
}

/// One clause stands at a time under `single`, so a click in a second plot
/// replaces the first plot's, and clearing it leaves nothing behind.
#[test]
fn a_single_selection_holds_the_last_click_of_any_plot() {
    let mut stage = Stage::open(&format!(
        "params:\n  pick: {{ select: single }}\n{DATA}hconcat:\n\
         - width: 300\n  height: 300\n  plot:\n  \
         - {{ mark: barX, data: {{ from: t }}, x: {{ sum: n }}, y: kind }}\n  \
         - {{ select: toggleY, as: $pick }}\n\
         - width: 300\n  height: 300\n  plot:\n  \
         - {{ mark: barX, data: {{ from: t }}, x: {{ sum: n }}, y: kind }}\n  \
         - {{ select: toggleY, as: $pick }}\n\
         - width: 200\n  height: 300\n  plot:\n  \
         - {{ mark: dot, data: {{ from: t, filterBy: $pick }}, x: year, y: n }}\n"
    ));
    let first = stage.at(0, On::Number(1.0), On::Band("a"));
    stage.click(first, PLAIN);
    // Shift adds to what stands, though the other plot chose it.
    let second = stage.at(1, On::Number(1.0), On::Band("c"));
    stage.click(second, SHIFT);
    assert_eq!(stage.held("pick"), ["(\"kind\" = 'a' OR \"kind\" = 'c')"]);
    assert_eq!(stage.rows(2), 3);
    stage.click(second, PLAIN);
    stage.click(second, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert!(!stage.app.chart_doc().selection_active());
    assert_eq!(stage.rows(2), 5);
}

/// The filtered bar drawn over a whole one is shorter, and a click on the part
/// of the whole one that shows still chooses its category.
#[test]
fn a_click_on_the_bar_drawn_behind_chooses_its_value() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: barX, data: { from: t }, x: { sum: n }, y: kind, fill: '#cccccc' }\n  \
           - { mark: barX, data: { from: t, filter: 'n < 5' }, x: { sum: n }, y: kind }\n  \
           - { select: toggleY, as: $pick }\n",
    ));
    let behind = stage.at(0, On::Number(8.0), On::Band("b"));
    stage.click(behind, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'b'"]);
}

/// A click chooses from the bar written before it, so pressing a dot written
/// after it clears the choice as empty space does.
#[test]
fn a_click_on_a_mark_written_later_clears() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: barX, data: { from: t, filter: 'n < 5' }, x: { sum: n }, y: kind }\n  \
           - { select: toggleY, as: $pick }\n  \
           - { mark: dot, data: { from: t }, x: n, y: kind, r: 6 }\n",
    ));
    let bar = stage.at(0, On::Number(1.0), On::Band("a"));
    stage.click(bar, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'a'"]);
    let dot = stage.at(0, On::Number(5.0), On::Band("c"));
    stage.click(dot, PLAIN);
    assert!(stage.held("pick").is_empty(), "{:?}", stage.held("pick"));
}

/// A dot chosen by a click stands though the same click lets go of the brush
/// that held the one clause a `single` selection keeps.
#[test]
fn a_click_that_chooses_and_clears_keeps_the_choice() {
    let mut stage = Stage::open(&beside(
        "params:\n  pick: { select: single }\n",
        "  - { mark: dot, data: { from: t }, x: kind, y: n }\n  \
           - { select: toggleX, as: $pick }\n  \
           - { select: intervalY, as: $pick }\n",
    ));
    let from = stage.at(0, On::Band("c"), On::Number(7.5));
    let to = stage.at(0, On::Band("c"), On::Number(6.5));
    stage.drag(from, to);
    assert_eq!(stage.held("pick").len(), 1);

    let dot = stage.at(0, On::Band("a"), On::Number(4.0));
    stage.click(dot, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'a'"]);
}

/// A brush can be moved while a dot of the same plot is chosen.
#[test]
fn a_brush_beside_a_choice_can_be_moved() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: dot, data: { from: t }, x: kind, y: n }\n  \
           - { select: toggleX, as: $pick }\n  \
           - { select: intervalY, as: $level }\n",
    ));
    let dot = stage.at(0, On::Band("a"), On::Number(4.0));
    stage.click(dot, PLAIN);
    let from = stage.at(0, On::Band("c"), On::Number(7.5));
    let to = stage.at(0, On::Band("c"), On::Number(6.5));
    stage.drag(from, to);
    let drawn = stage.held("level");
    assert_eq!(drawn.len(), 1);

    let inside = stage.at(0, On::Band("c"), On::Number(7.0));
    stage.click(inside, PLAIN);
    assert_eq!(stage.held("level"), drawn, "a click inside leaves it");

    let lower = stage.at(0, On::Band("c"), On::Number(4.0));
    stage.drag(inside, lower);
    let moved = stage.app.chart_doc().composed.plots[0]
        .committed_rect
        .expect("the brush still stands");
    let middle = moved.y + moved.height / 2.0;
    let page = stage.app.chart_doc().raster_rect.expect("drawn").min;
    assert!(
        (f64::from(lower.y - page.y) - middle).abs() < 2.0,
        "{moved:?}"
    );
}

/// A click on a mark whose channel is an expression compares the expression
/// itself, and shift adds a second value of it.
#[test]
fn a_toggle_over_an_expression_compares_the_expression() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: barX, data: { from: t }, x: { sum: n }, y: { sql: \"upper(kind)\" } }\n  \
           - { select: toggleY, as: $pick }\n",
    ));
    let bar = stage.at(0, On::Number(2.0), On::Band("A"));
    stage.click(bar, PLAIN);
    assert_eq!(stage.held("pick"), ["(upper(kind)) = 'A'"]);
    assert_eq!(stage.rows(1), 2);
    let other = stage.at(0, On::Number(2.0), On::Band("C"));
    stage.click(other, SHIFT);
    assert_eq!(stage.rows(1), 3);
}

/// The clause keeps the param's name, so the rows chosen follow its value.
#[test]
fn a_toggle_over_a_colour_worked_out_with_a_param_reads_its_value() {
    let mut stage = Stage::open(&beside(
        "params:\n  limit: 5\n",
        "  - { mark: dot, data: { from: t }, x: year, y: n, fill: { sql: \"n > $limit\" }, r: 6 }\n  \
           - { select: toggle, channels: [color, x], as: $pick }\n",
    ));
    let dot = stage.at(0, On::Number(2024.0), On::Number(8.0));
    stage.click(dot, PLAIN);
    assert_eq!(
        stage.held("pick"),
        ["((n > $limit), \"year\") IN ((TRUE, 2024))"]
    );
    assert_eq!(stage.rows(1), 1);
}

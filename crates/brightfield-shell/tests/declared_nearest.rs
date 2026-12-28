//! A resting pointer, as `nearest`, `nearestX` and `nearestY` declare it: the row
//! it picks, what a second view then draws, and when it lets go.

use brightfield_spec::ast::SpecValue;

use crate::support::picks::{On, Stage};

const DATA: &str = "data:\n  t:\n  \
    - { step: 0, level: 5, name: a }\n  \
    - { step: 10, level: 9, name: b }\n  \
    - { step: 20, level: 2, name: c }\n  \
    - { step: 30, level: 7, name: b }\n";

/// A line with `item` after it, beside dots over the same rows.
fn line_with(params: &str, item: &str, dots: &str) -> String {
    format!(
        "{params}{DATA}hconcat:\n- width: 400\n  height: 300\n  plot:\n  \
         - {{ mark: lineY, data: {{ from: t }}, x: step, y: level }}\n  - {item}\n\
         - width: 300\n  height: 300\n  plot:\n  \
         - {{ mark: dot, data: {{ from: t{dots} }}, x: step, y: level }}\n"
    )
}

#[test]
fn a_resting_pointer_picks_the_nearest_row_and_leaving_lets_go() {
    let mut stage = Stage::open(&line_with(
        "",
        "{ select: nearestX, as: $near }",
        ", filterBy: $near",
    ));
    // Nearer 10 than 20 along x, and nearer 20's point along y.
    let between = stage.at(0, On::Number(13.0), On::Number(2.0));

    // A pointer on its way across publishes nothing.
    stage.pass(between);
    assert!(stage.held("near").is_empty());

    stage.rest(between);
    assert_eq!(stage.held("near"), ["\"step\" = 10"]);
    assert_eq!(stage.rows(1), 1);

    let end = stage.at(0, On::Number(29.0), On::Number(2.0));
    stage.rest(end);
    assert_eq!(stage.held("near"), ["\"step\" = 30"]);

    // Over the other plot is off this one.
    let other = stage.at(1, On::Number(10.0), On::Number(5.0));
    stage.rest(other);
    assert!(stage.held("near").is_empty());
    assert_eq!(stage.rows(1), 4);

    stage.rest(end);
    stage.leave();
    assert!(stage.held("near").is_empty());
}

#[test]
fn a_row_out_of_reach_is_not_picked() {
    let mut stage = Stage::open(&line_with(
        "",
        "{ select: nearestX, maxRadius: 5, as: $near }",
        ", filterBy: $near",
    ));
    let on = stage.at(0, On::Number(10.0), On::Number(2.0));
    stage.rest(on);
    assert_eq!(stage.held("near"), ["\"step\" = 10"]);
    let between = stage.at(0, On::Number(15.0), On::Number(2.0));
    stage.rest(between);
    assert!(stage.held("near").is_empty());
}

/// `nearest` measures both axes and publishes both, and `channels:` says which
/// column to publish in their place.
#[test]
fn what_is_published_follows_the_channels() {
    let mut stage = Stage::open(&line_with(
        "",
        "{ select: nearest, as: $near }",
        ", filterBy: $near",
    ));
    let by = stage.at(0, On::Number(19.0), On::Number(2.2));
    stage.rest(by);
    assert_eq!(stage.held("near"), ["(\"step\", \"level\") IN ((20, 2))"]);
    assert_eq!(stage.rows(1), 1);

    let mut stage = Stage::open(
        &line_with(
            "",
            "{ select: nearestX, channels: [z], as: $near }",
            ", filterBy: $near",
        )
        .replace(
            "x: step, y: level }\n  - {",
            "x: step, y: level, z: name }\n  - {",
        ),
    );
    let by = stage.at(0, On::Number(11.0), On::Number(5.0));
    stage.rest(by);
    assert_eq!(stage.held("near"), ["\"name\" = 'b'"]);
    assert_eq!(stage.rows(1), 2);
}

/// Bound to a plain value, a pick sets it, and leaving keeps what was set.
#[test]
fn a_plain_value_is_set_and_kept() {
    let mut stage = Stage::open(&line_with(
        "params:\n  near: 0\n",
        "{ select: nearestX, as: $near }",
        ", filter: { sql: 'step >= $near' }",
    ));
    let by = stage.at(0, On::Number(21.0), On::Number(5.0));
    stage.rest(by);
    assert_eq!(stage.value("near"), Some(SpecValue::Integer(20)));
    stage.leave();
    assert_eq!(stage.value("near"), Some(SpecValue::Integer(20)));
}

/// The mark the pick reads keeps every row, so there is always a row to move to,
/// and another mark of the same plot follows the pick.
#[test]
fn a_nearest_pick_spares_its_own_mark_alone() {
    let mut stage = Stage::open(&format!(
        "params:\n  near: {{ select: crossfilter }}\n{DATA}plot:\n\
         - {{ mark: dot, data: {{ from: t, filterBy: $near }}, x: step, y: level }}\n\
         - {{ mark: lineY, data: {{ from: t, filterBy: $near }}, x: step, y: level }}\n\
         - {{ select: nearestX, as: $near }}\n\
         width: 400\nheight: 300\n"
    ));
    let by = stage.at(0, On::Number(11.0), On::Number(5.0));
    stage.rest(by);
    assert_eq!(stage.rows(0), 1);
    assert_eq!(stage.rows(1), 4);
}

/// The nearest row is found by the value its axis draws, and the clause compares
/// the expression that value was worked out by.
#[test]
fn a_nearest_pick_over_an_expression_compares_the_expression() {
    let mut stage = Stage::open(
        &line_with("", "{ select: nearestX, as: $near }", ", filterBy: $near").replacen(
            "x: step,",
            "x: { sql: \"step * 2\" },",
            1,
        ),
    );
    let by = stage.at(0, On::Number(38.0), On::Number(5.0));
    stage.rest(by);
    assert_eq!(stage.held("near"), ["(step * 2) = 40"]);
    assert_eq!(stage.rows(1), 1);
}

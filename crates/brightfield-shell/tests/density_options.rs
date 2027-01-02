//! What a chart says of a density's options that its rows or its plot leave with
//! nothing to do, and of the values that split it past the number drawn apart.

use crate::support::harness::said;
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::pipeline::{compose_spec_str, Composed};

/// Six hundred rows with a number, two kinds, and as many names as there are
/// rows in `many`.
fn drawn(mark: &str, settings: &str) -> Composed {
    let text = format!(
        "data:\n  t:\n    type: table\n    query: >-\n      SELECT i * 37 % 101 AS x, \
         i * i * 13 % 97 AS y, 'n' || i AS many, i AS number, i % 7 AS v, \
         ('k' || (i % 2))::ENUM ('k0', 'k1') AS kind, \
         TIMESTAMP '2020-01-01' + INTERVAL (i % 2) DAY AS day FROM range(600) AS r(i)\n\
         plot:\n- {{ data: {{ from: t }}, {mark} }}\nwidth: 400\nheight: 300\n{settings}"
    );
    compose_spec_str(&text, None).unwrap_or_else(|e| panic!("{mark}: {e}"))
}

fn notes(mark: &str, settings: &str) -> Vec<String> {
    said(&drawn(mark, settings))
}

#[test]
fn a_density_says_how_many_of_its_values_are_drawn_apart() {
    for (mark, own) in [
        ("mark: heatmap, x: x, y: y, fill: many", 99),
        ("mark: contour, x: x, y: y, stroke: many", 99),
        ("mark: densityY, x: x, fill: many", 99),
        // Nearly five million cells in each grid.
        (
            "mark: raster, x: x, y: y, fill: many, width: 2400, height: 2000",
            5,
        ),
        // No limit but the one on cells, which leaves room for 262 here.
        (
            "mark: rasterTile, x: x, y: y, fill: many, width: 400, height: 320",
            261,
        ),
    ] {
        let mut notes = notes(mark, "");
        // The colours run out long before, which has a note of its own.
        notes.retain(|note| !note.contains("share 8 colours"));
        let said = format!("Only the first {own} of the 600 values that split");
        let [note] = notes.as_slice() else {
            panic!("{mark}: {notes:?}");
        };
        assert!(note.contains(&said), "{note}");
        assert_eq!(note.contains("pixelSize"), own != 99, "{note}");
    }
    for mark in [
        "mark: heatmap, x: x, y: y, fill: v",
        "mark: densityY, x: x, fill: v",
        "mark: rasterTile, x: x, y: y, fill: v",
    ] {
        assert!(notes(mark, "").is_empty(), "{mark}");
    }
}

/// A name cannot be smoothed, and neither it nor a summary is shared among cells.
#[test]
fn a_density_says_which_options_its_cells_leave_idle() {
    let about = |mark: &str, key: &str| {
        notes(mark, "")
            .iter()
            .any(|note| note.contains(&format!("`{key}` setting has no effect")))
    };
    let named = "mark: raster, x: x, y: y, pixelSize: 40, fill: { mode: kind }";
    assert!(about(&format!("{named}, bandwidth: 5"), "bandwidth"));
    assert!(about(
        &format!("{named}, interpolate: nearest"),
        "interpolate"
    ));
    assert!(notes(&format!("{named}, interpolate: none, bandwidth: 0"), "").is_empty());
    // The file alone tells that `linear` does nothing there, so it is said once.
    let linear = notes(&format!("{named}, interpolate: linear"), "");
    assert_eq!(linear.len(), 1, "{linear:?}");
    let summed = "mark: heatmap, x: x, y: y, fill: { sum: v }";
    assert!(about(
        &format!("{summed}, interpolate: linear"),
        "interpolate"
    ));
    assert!(about(
        "mark: densityY, x: x, offset: normalize, fill: v",
        "offset"
    ));
    assert!(about(
        "mark: raster, x: x, y: y, pixelSize: 3, width: 20, height: 20",
        "pixelSize"
    ));
}

/// The plot's colours and ends are a split by names' and not a ramp's.
#[test]
fn a_density_coloured_by_number_says_it_takes_no_colours_from_the_plot() {
    let keys = ["colorRange: [red, blue]\n", "colorDomain: [0, 50]\n"];
    for (key, name) in keys.into_iter().zip(["colorRange", "colorDomain"]) {
        let split = "mark: raster, x: x, y: y, pixelSize: 20, fill";
        for fill in ["v", "density"] {
            let notes = notes(&format!("{split}: {fill}"), key);
            assert!(
                notes
                    .iter()
                    .any(|n| n.contains(name) && n.contains("coloured by number")),
                "{fill}: {notes:?}"
            );
        }
    }
    let kinds = "mark: raster, x: x, y: y, pixelSize: 20, fill: kind";
    assert!(notes(kinds, keys[0]).is_empty());
}

/// A cell summed up by a category of an enum or by a time is coloured by it.
#[test]
fn a_cell_named_by_an_enum_or_a_time_has_a_colour() {
    for column in ["kind", "day"] {
        let drawn = drawn(
            &format!("mark: raster, x: x, y: y, pixelSize: 40, fill: {{ mode: {column} }}"),
            "",
        );
        let scales = &drawn.plots[0].scales;
        let Some(Scale::Colour { categories, .. }) = scales.get(Channel::Fill) else {
            panic!("{column}: {:?}", scales.get(Channel::Fill));
        };
        assert_eq!(categories.len(), 2, "{column}: {categories:?}");
        assert!(said(&drawn).is_empty(), "{column}: {:?}", said(&drawn));
    }
}

/// Two charts on a page that leave the same option idle are each named.
#[test]
fn an_idle_option_says_which_chart_it_is_in() {
    let plot = "  - plot:\n    - { mark: raster, data: { from: t }, x: x, y: y, \
                pixelSize: 40, fill: { mode: kind }, bandwidth: 5 }\n    \
                width: 300\n    height: 200\n";
    let text = format!(
        "data:\n  t:\n    type: table\n    query: SELECT i % 9 AS x, i % 5 AS y, \
         'k' || (i % 2) AS kind FROM range(90) AS r(i)\nvconcat:\n{plot}{plot}"
    );
    let drawn = compose_spec_str(&text, None).expect("the page draws");
    let mut notes = said(&drawn);
    notes.retain(|note| note.contains("`bandwidth` setting has no effect"));
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_ne!(notes[0], notes[1]);
}

/// What a mark is fitted to is what it is drawn from: its grids and its curves
/// are not worked out again for the drawing.
#[test]
fn a_chart_works_out_each_marks_grids_and_curves_once() {
    use brightfield_render::mark::work_done;
    for mark in [
        "mark: raster, x: x, y: y, pixelSize: 20, fill: density",
        "mark: heatmap, x: x, y: y, pixelSize: 20, bandwidth: 30",
        "mark: contour, x: x, y: y, pixelSize: 20, stroke: density",
        "mark: density, x: x, y: y, pixelSize: 20, r: density",
        "mark: rasterTile, x: x, y: y, pixelSize: 20, fill: density",
        "mark: denseLine, x: x, y: y, pixelSize: 20, fill: density",
        "mark: densityY, x: x, bandwidth: 10",
        "mark: densityX, y: y, fill: kind, stack: true",
        "mark: densityY, x: x, fill: v, tip: true",
    ] {
        let before = work_done();
        drawn(mark, "");
        assert_eq!(work_done() - before, 1, "{mark}");
    }
}

/// A density on a log axis is drawn over its rows above zero, and ends the axis
/// refuses are named, as they are under any other mark. Over dates the axis is one
/// of time.
#[test]
fn a_density_on_a_log_axis_is_drawn_and_names_the_ends_it_refuses() {
    for kind in ["raster", "heatmap", "contour", "density"] {
        let mark = format!("mark: {kind}, x: x, y: y, pixelSize: 4");
        let ends = |settings: &str| {
            let chart = drawn(&mark, settings);
            let Some(Scale::Log {
                domain_min,
                domain_max,
                ..
            }) = chart.plots[0].scales.get(Channel::X)
            else {
                panic!("{kind} {settings} has no log axis");
            };
            ((*domain_min, *domain_max), said(&chart))
        };
        let (rows, notes) = ends("xScale: log\n");
        assert!(rows.0 > 0.0 && rows.1 >= 100.0, "{kind}: {rows:?}");
        assert!(notes.is_empty(), "{kind}: {notes:?}");
        let (refused, notes) = ends("xScale: log\nxDomain: [0, 50]\n");
        assert_eq!(refused, rows, "{kind}");
        let [note] = notes.as_slice() else {
            panic!("{kind}: {notes:?}");
        };
        assert!(
            note.contains("`xDomain: [0, 50]`") && note.contains("which a log scale cannot show"),
            "{note}"
        );
        let dates = format!("mark: {kind}, x: day, y: y, pixelSize: 4");
        let chart = drawn(&dates, "xScale: log\n");
        let axis = chart.plots[0].scales.get(Channel::X);
        assert!(matches!(axis, Some(Scale::Time { .. })), "{kind}: {axis:?}");
    }
}

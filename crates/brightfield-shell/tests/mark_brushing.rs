//! **A selection narrows and dims the marks a file alone can ask for.** Each
//! chart here is one such mark over the same rows, with a selection made over
//! them: `filterBy` leaves the other rows out, and `select: highlight` dims them.

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_shell::pipeline::{Composed, LiveDashboard};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;

const ROWS: &str = "params:
  picked: { select: crossfilter }
data:
  towns:
    - { name: Ash, a: 2, b: 3, lo: 1, hi: 5, c: p }
    - { name: Birch, a: 5, b: 7, lo: 4, hi: 9, c: q }
    - { name: Cedar, a: 8, b: 4, lo: 6, hi: 10, c: p }
    - { name: Dogwood, a: 9, b: 8, lo: 7, hi: 12, c: q }
";

/// What the page draws, so two drawings can be compared.
fn drawn(composed: &Composed) -> String {
    let encoding = composed.scene.encoding();
    let glyphs: Vec<_> = encoding.resources.glyphs.iter().map(|g| g.id).collect();
    format!(
        "{:?} {:?} {:?} {glyphs:?}",
        encoding.path_data, encoding.draw_data, encoding.transforms
    )
}

/// The chart of `plot` at rest, and with the town Birch selected.
fn rest_and_selected(plot: &str) -> (String, String) {
    at_rest_and_selected(&format!("{plot}xDomain: [0, 14]\nyDomain: [0, 14]\n"))
}

/// The same of a chart that keeps the axes its rows give it.
fn at_rest_and_selected(plot: &str) -> (String, String) {
    let text = format!("{ROWS}{plot}");
    let mut live = LiveDashboard::load_str(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let rest = drawn(&live.present().expect("the chart composes"));
    let selected = live
        .apply(Interaction::Select {
            name: "picked".to_string(),
            contributor: ComponentPath("root/plot[99]".to_string()),
            predicate: SqlPredicate::Point {
                column: "name".to_string(),
                values: vec![ScalarValue::Text("Birch".to_string())],
                meta: None,
            },
        })
        .expect("the selection applies");
    (rest, drawn(&selected))
}

/// The marks that draw a shape for each row, and their channels.
const BY_ROW: [(&str, &str); 10] = [
    ("dotX", "x: a"),
    ("dotY", "y: b"),
    ("circle", "x: a, y: b"),
    ("textX", "x: a, text: c"),
    ("textY", "y: b, text: c"),
    ("tickX", "x: a"),
    ("tickY", "y: b"),
    ("link", "x1: a, y1: b, x2: lo, y2: hi"),
    ("arrow", "x1: a, y1: b, x2: lo, y2: hi"),
    ("rectY", "x1: lo, x2: hi, y: b"),
];

/// Each is dimmed by row, and in another order it is the same row that is not.
#[test]
fn a_highlight_dims_the_rows_not_selected_in_any_order() {
    for (mark, channels) in BY_ROW {
        let plot = |own: &str, acts: &str| {
            format!(
                "plot:\n  - {{ mark: {mark}, data: {{ from: towns }}, {channels}{own} }}\n{acts}"
            )
        };
        let acts = "  - { select: highlight, by: $picked }\n";
        let (rest, lit) = rest_and_selected(&plot("", acts));
        assert_ne!(rest, lit, "{mark}");
        let (rest, unlit) = rest_and_selected(&plot("", ""));
        assert_eq!(
            rest, unlit,
            "{mark} takes no part in a selection it does not read"
        );

        // Birch is the last but one of four by `b`, and the second by row.
        let (_, sorted) = rest_and_selected(&plot(", sort: b", acts));
        let ordered = "plot:\n  - { mark: MARK, data: { from: ordered }, CHANNELS }\n"
            .replace("MARK", mark)
            .replace("CHANNELS", channels);
        let source = "  ordered: { query: SELECT * FROM towns ORDER BY b }\n";
        let (_, expected) = rest_and_selected(&format!("{source}{ordered}{acts}"));
        assert_eq!(sorted, expected, "{mark} dims by row in the order it draws");
    }
}

/// The rows outside the selection wear what the highlight writes for them, on a
/// bar for each row and on one that counts them or adds them up.
#[test]
fn a_bar_dims_as_its_highlight_says() {
    for channels in [
        "x: name, y: b",
        "x: name, y: { count: }",
        "x: name, y: { sum: b }",
    ] {
        let lit = |style: &str| {
            let plot = format!(
                "plot:\n  - {{ mark: barY, data: {{ from: towns }}, {channels} }}\n  \
                 - {{ select: highlight, by: $picked{style} }}\n"
            );
            at_rest_and_selected(&plot)
        };
        let (rest, usual) = lit("");
        assert_ne!(rest, usual, "{channels}");
        for style in [", opacity: 0.6", ", fill: red"] {
            let (at_rest, own) = lit(style);
            assert_eq!(at_rest, rest, "{channels}{style}");
            assert_ne!(own, usual, "{channels}{style}");
        }
    }
}

#[test]
fn a_selection_narrows_each_mark() {
    let others = [
        ("cellX", "x: c, fill: a"),
        ("cellY", "y: c, fill: a"),
        ("errorbarX", "x: a, y: c"),
        ("errorbarY", "x: c, y: a"),
        ("area", "x1: lo, x2: hi, y: b"),
    ];
    for (mark, channels) in BY_ROW.into_iter().chain(others) {
        let (rest, narrowed) = rest_and_selected(&format!(
            "plot:\n  - {{ mark: {mark}, data: {{ from: towns, filterBy: $picked }}, {channels} }}\n"
        ));
        assert_ne!(rest, narrowed, "{mark}");
    }
}

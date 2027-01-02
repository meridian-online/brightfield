//! `denseLine`, `rasterTile` and `hexagon` with no option written, on a plot with
//! no settings, ask what they asked before written margins sized their cells.

use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::emit_all_queries;

/// Each mark's query as it was, under a line that names it.
const BEFORE: &str = include_str!("data/tiled_marks.sql");

fn query(mark: &str, settings: &str) -> String {
    let text = format!(
        "data:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
         - {{ mark: {mark}, data: {{ from: t }}, x: x, y: y }}\n{settings}"
    );
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    emit_all_queries(&spec, None)
        .remove(0)
        .expect("the mark lowers")
        .sql
}

#[test]
fn a_plot_that_sets_nothing_asks_what_it_always_asked() {
    let mut lines = BEFORE.lines();
    let mut marks = 0;
    while let (Some(name), Some(before)) = (lines.next(), lines.next()) {
        let mark = name.strip_prefix("-- ").expect("a mark's name");
        assert_eq!(query(mark, ""), before, "{mark}");
        marks += 1;
    }
    assert_eq!(marks, 3);
    // The margins are what the cells are sized by, so the pins above would see a
    // change to what a plot starts from.
    for mark in ["denseLine", "rasterTile"] {
        assert_ne!(query(mark, "marginLeft: 90\n"), query(mark, ""), "{mark}");
    }
}

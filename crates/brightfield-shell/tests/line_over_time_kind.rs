//! **The line-over-time kind** — a measure drawn against a date or another
//! measure as a `lineY`, one line per category when a category is bound.
//!
//! Read off the *parsed* block rather than its text, for the reason
//! `scatter_kind.rs` gives: a count of lines in a string would pass on a block
//! that named the wrong column.

use brightfield_engine::{ColumnProfile, SemanticType};
use brightfield_shell::chart_kinds;
use brightfield_spec::{parse_spec, Component, Format, Mark, MarkKind, SpecValue, ValueOrParamRef};
use brightfield_workbench::registry::{ChartKind, Field, FieldType};

fn kind() -> &'static ChartKind<String> {
    chart_kinds::find(chart_kinds::LINE_OVER_TIME).expect("this build ships a line-over-time kind")
}

fn column(name: &str, type_name: &str, distinct: u64) -> ColumnProfile {
    ColumnProfile {
        name: name.to_string(),
        type_name: type_name.to_string(),
        non_null: 100,
        nulls: 0,
        distinct,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        temporal: None,
        top: None,
        example: None,
        moments: None,
        distinct_approximate: false,
        top_values: Vec::new(),
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    }
}

/// The spec the kind builds over `fields`, parsed.
fn built(fields: &[Field]) -> String {
    let kind = kind();
    let binding = kind.bind(fields).expect("the fields fill the kind's slots");
    kind.spec(&binding, &kind.options())
        .expect("the kind builds its spec")
}

/// The block's marks, wherever it nests them.
fn marks(source: &str) -> Vec<Mark> {
    let spec = parse_spec(source, Format::Yaml)
        .unwrap_or_else(|e| panic!("the block must parse: {e}\n{source}"))
        .spec;
    fn walk(c: &Component, out: &mut Vec<Mark>) {
        match c {
            Component::Mark(m) => out.push(m.clone()),
            Component::Plot(p) => p.items.iter().for_each(|i| walk(i, out)),
            Component::HConcat(h) => h.items.iter().for_each(|i| walk(i, out)),
            Component::VConcat(v) => v.items.iter().for_each(|i| walk(i, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(spec.root.as_ref().expect("a root"), &mut out);
    out
}

fn bound(mark: &Mark, channel: &str) -> Option<String> {
    match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::String(name))) => Some(name.clone()),
        _ => None,
    }
}

#[test]
fn builds_a_line_per_category() {
    let source = built(&[
        Field::new("year", FieldType::Temporal),
        Field::new("value", FieldType::Quantitative),
        Field::new("country", FieldType::Categorical),
    ]);
    let marks = marks(&source);
    assert_eq!(marks.len(), 1, "one mark: {source}");
    let line = &marks[0];
    assert_eq!(line.kind, MarkKind::LineY);
    assert_eq!(bound(line, "x").as_deref(), Some("year"));
    assert_eq!(bound(line, "y").as_deref(), Some("value"));
    assert_eq!(bound(line, "stroke").as_deref(), Some("country"));
    assert!(source.contains("legend: color"), "a stroke gets a legend");
}

#[test]
fn without_a_category_it_is_one_unlegended_line() {
    let source = built(&[
        Field::new("year", FieldType::Temporal),
        Field::new("value", FieldType::Quantitative),
    ]);
    let marks = marks(&source);
    assert_eq!(marks.len(), 1);
    assert_eq!(bound(&marks[0], "stroke"), None);
    assert!(!source.contains("legend"), "no stroke, no legend");
}

#[test]
fn a_date_wins_the_x_axis_over_a_measure() {
    // Measures come first in a profiled table's field order, so a first fit
    // would put a measure on x and strand the date.
    let source = built(&[
        Field::new("amount", FieldType::Quantitative),
        Field::new("weight", FieldType::Quantitative),
        Field::new("day", FieldType::Temporal),
    ]);
    let marks = marks(&source);
    assert_eq!(bound(&marks[0], "x").as_deref(), Some("day"));
    assert_eq!(bound(&marks[0], "y").as_deref(), Some("amount"));
}

#[test]
fn it_is_offered_for_a_date_and_a_measure_and_not_for_either_alone() {
    let kind = kind();
    let offered = |cols: &[ColumnProfile]| kind.accepts(&chart_kinds::fields_of(cols));
    assert!(offered(&[
        column("day", "DATE", 30),
        column("amount", "DOUBLE", 900)
    ]));
    assert!(!offered(&[column("day", "DATE", 30)]));
    assert!(!offered(&[column("amount", "DOUBLE", 900)]));
    assert!(!offered(&[
        column("day", "DATE", 30),
        column("region", "VARCHAR", 4)
    ]));
}

#[test]
fn it_sits_after_counts_over_time_and_moves_no_first_look() {
    let ids = chart_kinds::registry().ids();
    let at = |id| ids.iter().position(|k| *k == id).expect("registered");
    assert_eq!(
        at(chart_kinds::LINE_OVER_TIME),
        at(chart_kinds::COUNTS_OVER_TIME) + 1
    );
}

// ---------------------------------------------------------------------------
// The picture: a DATE axis, and a split by category
// ---------------------------------------------------------------------------

/// Three countries over three dates, on a DuckDB table whose x is a `DATE`, y a
/// `DOUBLE` and category a `VARCHAR` (or a `BOOLEAN`), with the rows out of date
/// order.
fn table(category: &str) -> String {
    format!(
        "data:\n  {}:\n    query: \"SELECT * FROM (VALUES \
         (DATE '2024-03-01', 1.0, {c}0), (DATE '2024-01-01', 5.0, {c}0), (DATE '2024-02-01', 2.0, {c}0), \
         (DATE '2024-03-01', 4.0, {c}1), (DATE '2024-01-01', 9.0, {c}1), (DATE '2024-02-01', 6.5, {c}1)) \
         t(day, v, g)\"\n",
        brightfield_shell::data_file::SOURCE,
        c = category
    )
}

/// The paths drawn for the kind's spec over `table`, after `edit` is applied to
/// the built text.
fn paths(table: &str, edit: impl Fn(String) -> String) -> u32 {
    let spec = built(&[
        Field::new("day", FieldType::Temporal),
        Field::new("v", FieldType::Quantitative),
        Field::new("g", FieldType::Categorical),
    ]);
    let source = format!("{table}{}", edit(spec));
    let c = brightfield_shell::pipeline::LiveDashboard::load_str(&source, None)
        .unwrap_or_else(|e| panic!("loads: {e}\n{source}"))
        .present()
        .unwrap_or_else(|e| panic!("composes: {e}\n{source}"));
    assert!(c.mark_faults.is_empty(), "{:?}", c.mark_faults);
    c.scene.encoding().n_paths
}

#[test]
fn a_date_axis_draws_one_series_per_category() {
    let t = table("'k");
    let table = t.replace("'k0", "'a'").replace("'k1", "'b'");
    let no_legend = |s: String| s.replace("  - legend: color\n", "");
    let split = paths(&table, no_legend);
    let one_series = paths(&table, |s| no_legend(s).replace("    stroke: 'g'\n", ""));
    // A series is one path, so two draw one path more than all six rows as one
    // series do. The lines only exist if the DATE axis drew them.
    assert_eq!(split - one_series, 1, "split {split}, single {one_series}");
}

#[test]
fn a_boolean_category_splits_the_line_too() {
    let table = table("")
        .replace(", 0)", ", true)")
        .replace(", 1)", ", false)");
    let no_legend = |s: String| s.replace("  - legend: color\n", "");
    let split = paths(&table, no_legend);
    let one_series = paths(&table, |s| no_legend(s).replace("    stroke: 'g'\n", ""));
    assert_eq!(split - one_series, 1, "split {split}, single {one_series}");
}

#[test]
fn an_integer_category_splits_the_line_too() {
    // `stroke: year`, the one-line-per-year chart: a number column splits the
    // rows as a text one does, rather than joining every year into one line.
    let table = table("");
    let no_legend = |s: String| s.replace("  - legend: color\n", "");
    let split = paths(&table, no_legend);
    let one_series = paths(&table, |s| no_legend(s).replace("    stroke: 'g'\n", ""));
    assert_eq!(split - one_series, 1, "split {split}, single {one_series}");
    // With its legend it still composes without a fault.
    paths(&table, |s| s);
}

// ---------------------------------------------------------------------------
// A DATE axis on a line or area draws on a time scale; bars and cells band
// ---------------------------------------------------------------------------

/// The composed chart for one series over `days` drawn with `mark` (`lineY`,
/// `areaY`, etc.), with `x: day, y: v`.
fn composed_over_days(mark: &str, days: &[&str]) -> brightfield_shell::pipeline::Composed {
    let rows: Vec<String> = days
        .iter()
        .enumerate()
        .map(|(i, d)| format!("(DATE '{d}', {}.0)", i + 1))
        .collect();
    let source = format!(
        "data:\n  {s}:\n    query: \"SELECT * FROM (VALUES {}) t(day, v)\"\n\
         plot:\n  - mark: {mark}\n    data: {{ from: {s} }}\n    x: day\n    y: v\n\
         width: 600\nheight: 300\n",
        rows.join(", "),
        s = brightfield_shell::data_file::SOURCE,
    );
    brightfield_shell::pipeline::LiveDashboard::load_str(&source, None)
        .unwrap_or_else(|e| panic!("loads: {e}\n{source}"))
        .present()
        .unwrap_or_else(|e| panic!("composes: {e}\n{source}"))
}

#[test]
fn a_line_over_unevenly_spaced_days_draws_on_a_time_scale_to_real_intervals() {
    use brightfield_render::channel::Channel;
    use brightfield_render::scale::Scale;

    // Weekdays only: Thu, Fri, Mon, Tue — gaps of 1, 3, 1 days.
    let days = &["2024-01-04", "2024-01-05", "2024-01-08", "2024-01-09"];
    let c = composed_over_days("lineY", days);
    assert!(c.mark_faults.is_empty(), "{:?}", c.mark_faults);
    assert!(
        c.diagnostics.notes().is_empty(),
        "time scale needs no spacing caveat: {:?}",
        c.diagnostics.notes()
    );
    let Some(scale @ Scale::Time { .. }) = c.plots[0].scales.get(Channel::X) else {
        panic!(
            "lineY over DATE must use Scale::Time, got {:?}",
            c.plots[0].scales.get(Channel::X)
        );
    };
    let day_us =
        |iso: &str| brightfield_spec::date_format::iso_date_micros(iso).expect("iso date") as f64;
    let xs: Vec<f64> = days.iter().map(|d| scale.map_f64(day_us(d))).collect();
    let thu_fri = xs[1] - xs[0];
    let fri_mon = xs[2] - xs[1];
    let mon_tue = xs[3] - xs[2];
    assert!(thu_fri > 0.0);
    assert!(
        ((fri_mon / thu_fri) - 3.0).abs() < 1e-6,
        "weekend gap must be 3x a single day: {thu_fri}, {fri_mon}"
    );
    assert!(
        ((mon_tue / thu_fri) - 1.0).abs() < 1e-6,
        "equal 1-day gaps must draw equal: {thu_fri}, {mon_tue}"
    );
}

#[test]
fn an_area_over_a_date_axis_draws_on_a_time_scale() {
    use brightfield_render::channel::Channel;
    use brightfield_render::scale::Scale;

    let days = &["2024-01-04", "2024-01-05", "2024-01-08", "2024-01-09"];
    let c = composed_over_days("areaY", days);
    assert!(c.mark_faults.is_empty(), "{:?}", c.mark_faults);
    assert!(
        c.diagnostics.notes().is_empty(),
        "areaY over DATE draws cleanly: {:?}",
        c.diagnostics.notes()
    );
    assert!(
        matches!(c.plots[0].scales.get(Channel::X), Some(Scale::Time { .. })),
        "areaY over DATE must use Scale::Time, got {:?}",
        c.plots[0].scales.get(Channel::X)
    );
    assert!(c.scene.encoding().n_paths > 0);
}

#[test]
fn an_area_over_a_category_band_says_it_does_not_draw_on_a_band_axis() {
    let source = format!(
        "data:\n  {s}:\n    query: \"SELECT * FROM (VALUES ('a', 1.0), ('b', 2.0), ('c', 3.0)) t(cat, v)\"\n\
         plot:\n  - mark: areaY\n    data: {{ from: {s} }}\n    x: cat\n    y: v\n",
        s = brightfield_shell::data_file::SOURCE
    );
    let c = brightfield_shell::pipeline::LiveDashboard::load_str(&source, None)
        .unwrap_or_else(|e| panic!("loads: {e}\n{source}"))
        .present()
        .unwrap_or_else(|e| panic!("composes: {e}\n{source}"));
    let notes: Vec<&str> = c.diagnostics.notes();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("The `areaY` layer drew nothing")
                && n.contains("an area cannot be drawn across categories")),
        "{notes:?}"
    );
}

#[test]
fn bars_and_cells_over_a_date_column_keep_the_band_scale() {
    use brightfield_render::channel::Channel;
    use brightfield_render::scale::Scale;

    let days = &["2024-01-04", "2024-01-05", "2024-01-08"];
    let bar_y = composed_over_days("barY", days);
    assert!(
        matches!(
            bar_y.plots[0].scales.get(Channel::X),
            Some(Scale::Band { categories, .. }) if categories == days
        ),
        "barY over DATE keeps Scale::Band: {:?}",
        bar_y.plots[0].scales.get(Channel::X)
    );

    let bar_x_source = format!(
        "data:\n  {s}:\n    query: \"SELECT * FROM (VALUES (DATE '2024-01-04', 1.0), \
         (DATE '2024-01-08', 2.0)) t(day, v)\"\n\
         plot:\n  - mark: barX\n    data: {{ from: {s} }}\n    x: v\n    y: day\n",
        s = brightfield_shell::data_file::SOURCE
    );
    let bar_x = brightfield_shell::pipeline::LiveDashboard::load_str(&bar_x_source, None)
        .unwrap()
        .present()
        .unwrap();
    assert!(
        matches!(
            bar_x.plots[0].scales.get(Channel::Y),
            Some(Scale::Band { .. })
        ),
        "barX over DATE keeps Scale::Band: {:?}",
        bar_x.plots[0].scales.get(Channel::Y)
    );

    let cell_source = format!(
        "data:\n  {s}:\n    query: \"SELECT * FROM (VALUES (DATE '2024-01-04', 'a', 1.0), \
         (DATE '2024-01-08', 'b', 2.0)) t(day, g, v)\"\n\
         plot:\n  - mark: cell\n    data: {{ from: {s} }}\n    x: day\n    y: g\n    fill: v\n",
        s = brightfield_shell::data_file::SOURCE
    );
    let cell = brightfield_shell::pipeline::LiveDashboard::load_str(&cell_source, None)
        .unwrap()
        .present()
        .unwrap();
    assert!(
        matches!(
            cell.plots[0].scales.get(Channel::X),
            Some(Scale::Band { .. })
        ),
        "cell over DATE keeps Scale::Band: {:?}",
        cell.plots[0].scales.get(Channel::X)
    );
}

/// The colours a `lineY` split by an integer column draws over [`table`], with
/// `keys` written as plot attributes.
fn stroke_colours(keys: &str) -> std::collections::HashSet<u32> {
    let source = format!(
        "{}plot:\n  - mark: lineY\n    data: {{ from: {} }}\n    x: day\n    y: v\n    stroke: g\n{keys}",
        table(""),
        brightfield_shell::data_file::SOURCE
    );
    let c = brightfield_shell::pipeline::LiveDashboard::load_str(&source, None)
        .unwrap_or_else(|e| panic!("loads: {e}\n{source}"))
        .present()
        .unwrap_or_else(|e| panic!("composes: {e}\n{source}"));
    assert!(c.mark_faults.is_empty(), "{:?}", c.mark_faults);
    c.scene.encoding().draw_data.iter().copied().collect()
}

#[test]
fn a_number_stroke_line_takes_the_plots_colour_keys() {
    // Premultiplied little-endian RGBA8, as the scene encodes a solid colour.
    let (red, blue) = (0xFF00_00FF_u32, 0xFFFF_0000_u32);
    let written = stroke_colours("colorRange: [red, blue]\n");
    assert!(
        written.contains(&red) && written.contains(&blue),
        "the two series wear the written colours"
    );
    let default = stroke_colours("");
    assert!(!default.contains(&red) && !default.contains(&blue));
    assert_ne!(
        stroke_colours("colorScheme: turbo\n"),
        default,
        "a written scheme paints the series along it"
    );
}

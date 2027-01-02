//! **A channel that is calculated reads as what it calculates.** Its column in
//! the rows has a name of Brightfield's own, which no part of a page may show:
//! not an axis title, a tick label, the legend's name or the pointer's readout.
//!
//! The rows each calculation gives are held in `brightfield-engine`, against
//! Mosaic's own SQL. This file holds the page drawn from them, through the real
//! pipeline: spec text, DuckDB, scales, composition.

use brightfield_engine::coordinator::Interaction;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::scale::Scale;
use brightfield_render::title::resolve_titles;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::legend::legend_name;
use brightfield_shell::pipeline::{compose_spec_str, Composed, LiveDashboard};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Component, SpecValue};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::ir::{Predicate, ScalarValue};

fn spec(mark: &str) -> String {
    format!(
        "data:
  t:
    - {{ v: 1, w: 10, g: a }}
    - {{ v: 2, w: 40, g: a }}
    - {{ v: 3, w: 20, g: b }}
    - {{ v: 4, w: 30, g: b }}
plot:
  - {mark}
  - legend: color
width: 420
height: 300
"
    )
}

fn compose(mark: &str) -> Composed {
    compose_spec_str(&spec(mark), None).unwrap_or_else(|e| panic!("the spec must compose: {e}"))
}

/// The titles the axes of `mark`'s plot are drawn with.
fn titles(mark: &str) -> (Option<String>, Option<String>) {
    let parsed = parse_spec(&spec(mark), Format::Yaml)
        .expect("the spec parses")
        .spec;
    let Some(Component::Plot(plot)) = &parsed.root else {
        panic!("one plot");
    };
    let Component::Mark(drawn) = &plot.items[0] else {
        panic!("the plot's first item is its mark");
    };
    let map = ChannelMap::from_mark_in_spec(drawn, Some(plot), &parsed.params);
    let titles = resolve_titles(plot, &[&map], (true, true));
    (titles.x, titles.y)
}

const DOTS: &str = "{ mark: dot, data: { from: t }, x: v, \
     y: { sql: 'w / 10', label: Tens }, fill: { sql: 'upper(g)' } }";

#[test]
fn an_axis_the_legend_and_the_readout_name_the_calculation() {
    let (x, y) = titles(DOTS);
    assert_eq!(x.as_deref(), Some("v"));
    assert_eq!(y.as_deref(), Some("Tens"));

    let composed = compose(DOTS);
    let plot = &composed.plots[0];
    assert_eq!(legend_name(plot), Some("upper(g)"));
    let Some(Scale::Colour { categories, .. }) = plot.scales.get(Channel::Fill) else {
        panic!("an expression over names colours by category");
    };
    assert_eq!(categories, &["A", "B"]);

    let hover = plot.hover.as_ref().expect("the dots can be read");
    let said: Vec<&str> = [Channel::X, Channel::Y, Channel::Fill]
        .into_iter()
        .map(|channel| {
            let column = hover.column(channel).expect("the channel is read");
            hover
                .labels
                .iter()
                .find(|(computed, _)| computed == column)
                .map_or(column, |(_, label)| label.as_str())
        })
        .collect();
    assert_eq!(said, ["v", "Tens", "upper(g)"]);
}

/// A bar's categories stand in bands when they are calculated, as they do when
/// they are a column, and its measure starts at zero.
#[test]
fn a_bar_stands_on_bands_of_a_calculated_category() {
    let composed = compose(
        "{ mark: barX, data: { from: t }, x: { median: w }, y: { sql: 'upper(g)' }, fill: teal }",
    );
    let plot = &composed.plots[0];
    let Some(Scale::Band { categories, .. }) = plot.scales.get(Channel::Y) else {
        panic!(
            "the categories are not in bands: {:?}",
            plot.scales.get(Channel::Y)
        );
    };
    assert_eq!(categories, &["A", "B"]);
    let ticks: Vec<&str> = plot
        .y_tick_label_boxes
        .iter()
        .map(|(label, _)| label.as_str())
        .collect();
    assert_eq!(ticks, ["A", "B"]);
    let Some(Scale::Linear { domain_min, .. }) = plot.scales.get(Channel::X) else {
        panic!("the median is on a number axis");
    };
    assert!(*domain_min <= 0.0, "the bars start at {domain_min}");
}

/// The marks that name an axis or a legend by a route of their own.
#[test]
fn no_part_of_a_page_shows_the_internal_name() {
    for mark in [
        DOTS,
        "{ mark: rectY, data: { from: t }, x: { bin: v, step: 2 }, y: { median: w } }",
        "{ mark: raster, data: { from: t }, x: v, y: w, bins: 2, fill: { argmax: [g, w] } }",
        "{ mark: raster, data: { from: t }, x: v, y: w, bins: 2, fill: { max: v } }",
        "{ mark: hexbin, data: { from: t }, x: v, y: w, fill: { mode: g } }",
        "{ mark: cell, data: { from: t }, x: g, y: { sql: 'v % 2' }, fill: { median: w } }",
    ] {
        let (x, y) = titles(mark);
        let composed = compose(mark);
        let legend = legend_name(&composed.plots[0]).map(str::to_string);
        for name in [x, y, legend].into_iter().flatten() {
            assert!(!name.contains("__bf"), "{mark} is titled {name}");
        }
    }
}

/// An opacity legend over a calculated value is named as the file names that
/// value: by its `label:`, or by what it calculates. A column keeps its own
/// name, and a legend's own `label:` is the name whatever the value is.
#[test]
fn an_opacity_legend_over_a_calculated_value_is_named_as_the_file_names_it() {
    let name = |option: &str, value: &str, legend: &str| {
        let page = format!(
            "data:
  t:
    - {{ v: 1, w: 10 }}
    - {{ v: 2, w: 40 }}
plot:
  - {{ mark: dot, data: {{ from: t }}, x: v, y: w, fill: black, {option}: {value} }}
  - {{ legend: opacity{legend} }}
width: 420
height: 300
"
        );
        let composed =
            compose_spec_str(&page, None).unwrap_or_else(|e| panic!("{page} must compose: {e}"));
        let [legend] = composed.plots[0].legends.others.as_slice() else {
            panic!("{page} draws one opacity legend");
        };
        legend.name.clone()
    };
    for option in ["opacity", "fillOpacity", "strokeOpacity"] {
        assert_eq!(
            name(option, "{ sql: 'w / 40', label: Weight }", "").as_deref(),
            Some("Weight"),
            "{option}"
        );
        let unlabelled = name(option, "{ sql: 'w / 40' }", "").expect("a name");
        assert!(
            unlabelled.contains('w') && !unlabelled.contains("__bf"),
            "{option} is named {unlabelled}"
        );
        assert_eq!(name(option, "w", "").as_deref(), Some("w"), "{option}");
        assert_eq!(
            name(option, "{ sql: 'w / 40' }", ", label: Mine").as_deref(),
            Some("Mine"),
            "{option}"
        );
        assert_eq!(name(option, "{ sql: 'w / 40' }", ", label: null"), None);
    }
}

/// The rows read beneath a page are its first chart's rows. Under a selection
/// written `empty: true` that is none until something is selected, and the
/// chart is drawn once something is.
#[test]
fn an_untouched_empty_selection_reads_no_rows_and_a_gesture_brings_its_chart_back() {
    let page = |written: &str| {
        let page = format!(
            "params:
  picked: {{ select: intersect{written} }}
data:
  t:
    - {{ v: 1, w: 10 }}
    - {{ v: 2, w: 40 }}
hconcat:
  - plot:
      - {{ mark: dot, data: {{ from: t, filterBy: $picked }}, x: v, y: w }}
  - plot:
      - {{ mark: dot, data: {{ from: t }}, x: v, y: w }}
      - {{ select: intervalX, as: $picked }}
"
        );
        LiveDashboard::load_str(&page, None).expect("the page loads")
    };
    let mut plain = page("");
    plain.present().expect("the page draws");
    assert_eq!(plain.rows_selection_sql(&[]), None);

    let mut live = page(", empty: true");
    live.present().expect("the page draws");
    assert_eq!(live.rows_selection_sql(&[]).as_deref(), Some("FALSE"));
    // Nobody has made a selection, so none is reported and there is none to
    // keep as a filter.
    assert_eq!(live.selection_clauses(), []);
    assert_eq!(live.chart_gesture_clauses(), []);
    assert!(!live.rows_narrowed(), "there is no selection to clear");
    assert!(!live.rows_selected_on_a_chart());
    let after = live
        .apply(Interaction::Select {
            name: "picked".to_string(),
            contributor: ComponentPath("root/hconcat[1]".to_string()),
            predicate: Predicate::Interval {
                column: "v".to_string(),
                lo: ScalarValue::Float(0.0),
                hi: ScalarValue::Float(5.0),
                meta: None,
            },
        })
        .expect("the brush draws");
    assert_eq!(after.plots.len(), 2);
    let read = live.rows_selection_sql(&[]).expect("the brush's clause");
    assert_ne!(read, "FALSE");
    assert!(live.rows_narrowed());
    assert!(live.rows_selected_on_a_chart());
}

/// A brush over an expression names its params, so the charts it filters
/// follow them. The text the grid reads and `Keep as filter` keeps runs away
/// from the page, so it holds their present values.
#[test]
fn a_brush_that_leaves_the_page_holds_the_present_value_of_its_params() {
    let page = "params:
  picked: { select: crossfilter }
  k: 10
data:
  t:
    - { v: 1 }
    - { v: 2 }
    - { v: 3 }
hconcat:
  - plot:
      - { mark: dot, data: { from: t, filterBy: $picked }, x: v, y: v }
  - plot:
      - { mark: dot, data: { from: t }, x: { sql: 'v * $k' }, y: v }
      - { select: intervalX, as: $picked }
";
    let mut live = LiveDashboard::load_str(page, None).expect("the page loads");
    let composed = live.present().expect("the page draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    assert!(doc.apply_interaction(Interaction::Select {
        name: "picked".to_string(),
        contributor: ComponentPath("root/hconcat[1]".to_string()),
        predicate: Predicate::Interval {
            column: "(v * $k)".to_string(),
            lo: ScalarValue::Float(15.0),
            hi: ScalarValue::Float(25.0),
            meta: None,
        },
    }));
    let texts = |doc: &ChartDoc| {
        let live = doc.live_dashboard().expect("the page is live");
        [
            doc.brush_filter_sql().expect("the brush can be kept"),
            live.rows_selection_sql(&[]).expect("the rows are narrowed"),
        ]
    };
    for text in texts(&doc) {
        assert!(text.contains("(v * 10)"), "{text}");
        assert!(!text.contains('$'), "{text}");
    }
    assert!(doc.apply_interaction(Interaction::SetParam {
        name: "k".to_string(),
        value: SpecValue::Integer(20),
    }));
    for text in texts(&doc) {
        assert!(text.contains("(v * 20)"), "{text}");
    }
}

/// An expression may call its table `source`, which the grid's rows and a kept
/// filter do not, so the text that leaves the page runs without the name.
#[test]
fn a_brush_that_leaves_the_page_does_not_name_the_table_source() {
    let page = "params:
  picked: { select: crossfilter }
data:
  t:
    - { v: 1 }
    - { v: 2 }
    - { v: 3 }
hconcat:
  - plot:
      - { mark: dot, data: { from: t, filterBy: $picked }, x: v, y: v }
  - plot:
      - { mark: dot, data: { from: t }, x: { sql: 'source.v * 2' }, y: v }
      - { select: intervalX, as: $picked }
";
    let mut live = LiveDashboard::load_str(page, None).expect("the page loads");
    let composed = live.present().expect("the page draws");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    assert!(doc.apply_interaction(Interaction::Select {
        name: "picked".to_string(),
        contributor: ComponentPath("root/hconcat[1]".to_string()),
        predicate: Predicate::Interval {
            column: "(source.v * 2)".to_string(),
            lo: ScalarValue::Float(3.0),
            hi: ScalarValue::Float(5.0),
            meta: None,
        },
    }));
    let live = doc.live_dashboard().expect("the page is live");
    for text in [
        doc.brush_filter_sql().expect("the brush can be kept"),
        live.rows_selection_sql(&[]).expect("the rows are narrowed"),
    ] {
        assert!(text.contains("(v * 2)"), "{text}");
        let db = duckdb::Connection::open_in_memory().expect("open DuckDB");
        let rows: i64 = db
            .query_row(
                &format!("SELECT count(*) FROM (VALUES (1), (2), (3)) AS other(v) WHERE {text}"),
                [],
                |row| row.get(0),
            )
            .expect("it runs over a table of another name");
        assert_eq!(rows, 1, "{text}");
    }
}

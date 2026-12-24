//! **A channel that is calculated reads as what it calculates.** Its column in
//! the rows has a name of Brightfield's own, which no part of a page may show:
//! not an axis title, a tick label, the legend's name or the pointer's readout.
//!
//! The rows each calculation gives are held in `brightfield-engine`, against
//! Mosaic's own SQL. This file holds the page drawn from them, through the real
//! pipeline: spec text, DuckDB, scales, composition.

use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::scale::Scale;
use brightfield_render::title::resolve_titles;
use brightfield_shell::legend::legend_name;
use brightfield_shell::pipeline::{compose_spec_str, Composed};
use brightfield_spec::ast::Component;
use brightfield_spec::{parse_spec, Format};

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
    let titles = resolve_titles(plot, &[&map]);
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

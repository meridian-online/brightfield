//! **A file whose marks name `fx` or `fy` draws a grid of small charts, each
//! holding its own rows, all on the same two scales.**
//!
//! The picture is read back off the raster: a mark is drawn in a colour no
//! chrome uses, and the test asks which third of the plot its pixels are in.
//! The expected places are worked out from the data and the plot's own margins
//! and never from the grid under test.

use std::path::PathBuf;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::capture::capture_vello_only;
use brightfield_shell::navigation::{pan, AxisLock, AxisRefusal};
use brightfield_shell::pipeline::{Composed, LiveDashboard};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;

use crate::support::harness::said;

/// Three groups on the corners and quarters of one 0 to 100 square. `south`
/// has one dot, a quarter of the way up and along, which sits in the middle of
/// a chart that chose its own scales.
const DOTS: &str = r"
data:
  pts:
    - { g: north, a: 0,   b: 0 }
    - { g: north, a: 100, b: 100 }
    - { g: south, a: 25,  b: 25 }
    - { g: west,  a: 100, b: 0 }
plot:
  - mark: dot
    data: { from: pts }
    x: a
    y: b
    fill: red
    r: 6
    SPLIT
ATTRS
width: 660
height: 300
";

fn compose(spec: &str) -> Composed {
    LiveDashboard::load_str(spec, None)
        .expect("the spec loads")
        .present()
        .expect("the spec composes")
}

fn dots(split: &str, attrs: &str) -> Composed {
    compose(&DOTS.replace("SPLIT", split).replace("ATTRS", attrs))
}

/// The plot area and the raster of a one-plot composition.
struct Picture {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    image: image::RgbaImage,
}

impl Picture {
    fn of(composed: Composed, tag: &str) -> Self {
        let layout = composed.plots[0].layout;
        let dir = std::env::temp_dir().join(format!("bf-split-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let png: PathBuf = dir.join("split.png");
        capture_vello_only(composed, 1.0, &png).expect("capture");
        let image = image::open(&png).expect("open png").to_rgba8();
        let _ = std::fs::remove_dir_all(&dir);
        Self {
            left: layout.plot_x_start(),
            top: layout.plot_y_start(),
            width: layout.plot_width(),
            height: layout.plot_height(),
            image,
        }
    }

    /// The pure red pixels of the `at`th of `of` equal slots across the plot,
    /// as places in that slot from 0 to 1, across and up.
    fn red(&self, at: usize, of: usize) -> Vec<(f64, f64)> {
        let slot = self.width / of as f64;
        let from = self.left + slot * at as f64;
        self.image
            .enumerate_pixels()
            .filter(|(_, _, p)| p.0[0] > 200 && p.0[1] < 60 && p.0[2] < 60)
            .map(|(x, y, _)| (f64::from(x) + 0.5, f64::from(y) + 0.5))
            .filter(|(x, _)| *x >= from && *x < from + slot)
            .map(|(x, y)| ((x - from) / slot, 1.0 - (y - self.top) / self.height))
            .collect()
    }
}

/// Whether any of `pixels` is within a tenth of the chart of `(x, y)`.
fn inked(pixels: &[(f64, f64)], x: f64, y: f64) -> bool {
    pixels
        .iter()
        .any(|p| (p.0 - x).abs() < 0.1 && (p.1 - y).abs() < 0.1)
}

#[test]
fn each_small_chart_holds_its_own_rows_on_shared_scales() {
    let picture = Picture::of(dots("fx: g", ""), "own-rows");
    // Sorted by name: north, south, west.
    let [north, south, west] = [0, 1, 2].map(|i| picture.red(i, 3));
    assert!(
        inked(&north, 0.06, 0.06) && inked(&north, 0.88, 0.94),
        "north draws both its corners: {north:?}"
    );
    assert!(!inked(&north, 0.88, 0.06), "west's dot is not in north");
    assert!(
        inked(&south, 0.27, 0.27) && !inked(&south, 0.47, 0.5),
        "south's one dot stands a quarter along the scales the others share: {south:?}"
    );
    assert!(!inked(&south, 0.06, 0.06), "north's dot is not in south");
    assert!(
        inked(&west, 0.88, 0.06) && !inked(&west, 0.06, 0.06),
        "west draws its own corner alone: {west:?}"
    );
}

#[test]
fn a_layer_that_names_no_split_is_drawn_whole_in_every_small_chart() {
    let layered = DOTS
        .replace("fill: red", "fill: blue")
        .replace(
            "ATTRS",
            "  - { mark: dot, data: { from: pts }, x: a, y: b, fill: red, r: 6 }",
        )
        .replace("SPLIT", "fx: g");
    let picture = Picture::of(compose(&layered), "whole-layer");
    for i in 0..3 {
        let red = picture.red(i, 3);
        for (x, y) in [(0.06, 0.06), (0.88, 0.94), (0.27, 0.27), (0.88, 0.06)] {
            assert!(inked(&red, x, y), "chart {i} lacks the dot at ({x}, {y})");
        }
    }
}

const BARS: &str = r"
data:
  loads:
    - { site: Alder, year: 2023, load: 10 }
    - { site: Alder, year: 2023, load: 30 }
    - { site: Birch, year: 2023, load: 20 }
    - { site: Alder, year: 2024, load: 80 }
    - { site: Birch, year: 2024, load: 5 }
    - { site: Cedar, year: 2024, load: 60 }
plot:
  - mark: barY
    data: { from: loads }
    x: site
    y: { sum: load }
    fx: year
    fill: red
    SORT
width: 660
height: 300
";

fn bands(composed: &Composed) -> Vec<String> {
    match composed.plots[0].scales.get(Channel::X) {
        Some(Scale::Band { categories, .. }) => categories.clone(),
        other => panic!("a bar's x is a band, got {other:?}"),
    }
}

/// Alder's total is 40 in one year and 80 in the other. Summed over the split
/// it would be one bar of 120 in both.
#[test]
fn a_split_bar_totals_the_rows_of_its_own_small_chart() {
    let picture = Picture::of(compose(&BARS.replace("SORT", "")), "bars");
    let tallest = |at: usize| {
        picture
            .red(at, 2)
            .into_iter()
            .filter(|(x, _)| *x < 0.3)
            .map(|(_, y)| y)
            .fold(0.0_f64, f64::max)
    };
    let (first, second) = (tallest(0), tallest(1));
    assert!(second > 0.9, "80 is the tallest bar on the scale: {second}");
    assert!(
        (first / second - 0.5).abs() < 0.03,
        "Alder's 40 is half as tall as its 80: {first} and {second}"
    );
}

/// The same bars from their plain rows, which stack: Alder's rows end at 80 in
/// its taller year, and the value axis reaches that and not its 120 over both.
#[test]
fn a_split_bar_over_plain_rows_stacks_them_in_its_own_small_chart() {
    let bars = BARS.replace("{ sum: load }", "load");
    let all = compose(&bars.replace("SORT", ""));
    let top = all.plots[0]
        .scales
        .get(Channel::Y)
        .and_then(Scale::domain_max)
        .expect("a value axis");
    assert!((80.0..100.0).contains(&top), "{top}");
    let kept = compose(&bars.replace("SORT", "sort: { x: -y, limit: 2 }"));
    assert_eq!(bands(&kept), ["Alder", "Cedar"]);
}

/// The two largest sites by their best year are Alder (80) and Cedar (60).
/// Four rows hold their bars, so a limit on rows would keep other bands.
#[test]
fn a_limit_on_a_split_bar_keeps_that_many_bands() {
    let all = compose(&BARS.replace("SORT", ""));
    assert_eq!(bands(&all), ["Alder", "Birch", "Cedar"]);
    let top = compose(&BARS.replace("SORT", "sort: { x: -y, limit: 2 }"));
    assert_eq!(bands(&top), ["Alder", "Cedar"]);
    let red = Picture::of(top, "limit").red(0, 2);
    assert!(
        inked(&red, 0.2, 0.2),
        "Alder keeps its smaller year's bar: {red:?}"
    );
}

/// A pointer position on a split chart would invert through the first small
/// chart's scales, so nothing that reads one is offered, and the two that say
/// something say it.
#[test]
fn a_split_chart_offers_no_gesture_that_would_read_the_wrong_place() {
    let brush = "  - { select: intervalX, as: $brush }\nparams: { brush: { select: crossfilter } }";
    let whole = dots("", brush);
    let plot = &whole.plots[0];
    assert!(!plot.gestures.is_empty() && plot.hover.is_some());
    assert!(pan(&plot.scales, AxisLock::Both, 5.0, 0.0)
        .refused
        .is_empty());
    assert!(said(&whole).is_empty(), "{:?}", said(&whole));

    // The settings that move or reorder the small charts change none of it.
    for settings in [
        "",
        "\nfxReverse: true\nfxPadding: 0.3\nfacetMargin: 50",
        "\nfxDomain: [west, none, north]\nfxRange: [600, 60]\nfxAxis: bottom",
    ] {
        let split = dots("fx: g", &format!("{brush}{settings}"));
        let plot = &split.plots[0];
        assert!(plot.gestures.is_empty() && plot.hover.is_none());
        let refused = pan(&plot.scales, AxisLock::Both, 5.0, 0.0).refused;
        assert_eq!(
            refused,
            [("x", AxisRefusal::Split), ("y", AxisRefusal::Split)]
        );
        let lines = said(&split);
        assert!(
            lines.len() == 1 && lines[0].contains("`intervalX`"),
            "{lines:?}"
        );
    }
}

/// **`fxReverse` draws the small charts from the last value to the first, each
/// with its own rows.**
#[test]
fn reversed_small_charts_keep_their_own_rows() {
    let picture = Picture::of(dots("fx: g", "fxReverse: true"), "reversed");
    let [west, south, north] = [0, 1, 2].map(|i| picture.red(i, 3));
    assert!(inked(&west, 0.88, 0.06) && !inked(&west, 0.06, 0.06));
    assert!(inked(&south, 0.27, 0.27) && !inked(&south, 0.88, 0.94));
    assert!(inked(&north, 0.06, 0.06) && inked(&north, 0.88, 0.94));
}

/// **`fxDomain: Fixed` keeps the small charts of the first draw while another
/// chart's brush empties two of them.** Without it the one left fills the chart.
#[test]
fn a_fixed_set_of_small_charts_outlasts_a_filter() {
    for (attrs, keeps) in [("fxDomain: Fixed", true), ("", false)] {
        let spec = DOTS
            .replace("{ from: pts }", "{ from: pts, filterBy: $brush }")
            .replace("SPLIT", "fx: g")
            .replace("ATTRS", attrs)
            + "params: { brush: { select: crossfilter } }\nxDomain: [0, 100]\nyDomain: [0, 100]\n";
        let mut live = LiveDashboard::load_str(&spec, None).expect("the spec loads");
        live.present().expect("the first draw");
        let filtered = live
            .apply(Interaction::Select {
                name: "brush".to_string(),
                contributor: ComponentPath("elsewhere".to_string()),
                predicate: SqlPredicate::Interval {
                    column: "b".to_string(),
                    lo: ScalarValue::Float(20.0),
                    hi: ScalarValue::Float(30.0),
                    meta: None,
                },
            })
            .expect("the brush draws again");
        assert!(said(&filtered).is_empty(), "{:?}", said(&filtered));
        let picture = Picture::of(filtered, "fixed");
        let [first, middle, last] = [0, 1, 2].map(|i| picture.red(i, 3));
        assert!(last.is_empty(), "south's dot is on the left of its chart");
        if keeps {
            assert!(first.is_empty() && inked(&middle, 0.27, 0.25), "{middle:?}");
        } else {
            assert!(middle.is_empty() && !first.is_empty(), "{first:?}");
        }
    }
}

/// **A `facetAnchor` with no small charts to choose from is named**, and one
/// that has them is not.
#[test]
fn a_facet_anchor_on_a_whole_chart_is_named() {
    let anchored = "facetAnchor: top";
    assert!(said(&dots(&format!("fx: g\n    {anchored}"), "")).is_empty());
    let lines = said(&dots(anchored, ""));
    assert!(
        lines.len() == 1
            && lines[0].contains("`facetAnchor`")
            && lines[0].contains("on a chart with no small charts"),
        "{lines:?}"
    );
}

/// **A setting of a side the chart is not split along, one a mark draws instead,
/// and a title's place with no title are each named; the ones that act are not.**
#[test]
fn a_facet_setting_with_nothing_to_act_on_is_named() {
    for attrs in [
        "fxAxis: bottom\nfxTickRotate: 45\nfxLabel: Region\nfxLabelAnchor: left",
        "facetGrid: true\nfacetMargin: 40\nfxPadding: 0.2\nfxInset: 5\nfxDomain: [south]",
        "fyLabel: null\nfyGrid: false",
        "padding: 0.3\nalign: 0",
        // Panels held on the chart, and as many as fit, are the setting at work.
        "fxInset: -20\nfxPaddingOuter: 1",
        "fxPaddingOuter: 1\nfxAlign: 0\nfxRound: true",
    ] {
        let lines = said(&dots("fx: g", attrs));
        assert!(lines.is_empty(), "`{attrs}`: {lines:?}");
    }
    // The chart's `padding` still has nothing to space where it is whole, and a
    // value a setting does not take is named for that alone.
    assert_eq!(said(&dots("fillOpacity: 0.5", "padding: 0.3")).len(), 1);
    for refused in [
        "fxTickSize: big",
        "fxTicks: big",
        "fyTickFormat: \"~~\"",
        "fxGrid: 3",
        "facetGrid: 3",
        "fyReverse: 3",
        "fxLabel: 42",
        "facetLabel: 42",
    ] {
        let lines = said(&dots("fillOpacity: 0.5", refused));
        assert!(
            lines.len() == 1 && !lines[0].contains("no small charts"),
            "`{refused}`: {lines:?}"
        );
    }
    let names = "\n  - { mark: axisFx }";
    for (marks, attrs, key, because) in [
        (
            "",
            "fyTickSize: 4",
            "fyTickSize",
            "on small charts with no rows",
        ),
        ("", "fxLabelOffset: 9", "fxLabelOffset", "without `fxLabel`"),
        (
            "\n  - { mark: axisX, select: last }",
            "",
            "select",
            "on an axis or grid mark with no `data`",
        ),
        (
            "\n  - { mark: axisX, data: [20, 60], interval: 5 }",
            "",
            "interval",
            "on an axis or grid mark with `data`",
        ),
        (
            names,
            "fxTickSize: 4",
            "fxTickSize",
            "where an `axisFx` mark draws the axis",
        ),
        (
            names,
            "fxTickFormat: '.2f'",
            "fxTickFormat",
            "where an `axisFx` mark draws the axis",
        ),
        (
            names,
            "fxTicks: 2",
            "fxTicks",
            "where an `axisFx` mark draws the axis",
        ),
        (
            names,
            "fxTickSpacing: 300",
            "fxTickSpacing",
            "where an `axisFx` mark draws the axis",
        ),
    ] {
        let lines = said(&dots(&format!("fx: g{marks}"), attrs));
        assert!(
            lines.len() == 1
                && lines[0].contains(&format!("`{key}`"))
                && lines[0].contains(because),
            "`{attrs}`: {lines:?}"
        );
    }
    // The gridlines of `fxGrid` still follow the ticks the mark's names do not.
    for ticks in ["fxTicks: 2", "fxTickSpacing: 300"] {
        let lines = said(&dots(
            &format!("fx: g{names}"),
            &format!("fxGrid: true\n{ticks}"),
        ));
        assert!(lines.is_empty(), "`{ticks}`: {lines:?}");
    }
}

/// **An option of an axis or grid mark that another of its options, its rows or
/// its axis leaves with nothing to do is named**, and one that acts is not.
#[test]
fn an_axis_mark_option_with_nothing_to_act_on_is_named() {
    let over = "data: { from: pts }";
    for (split, mark) in [
        ("fx: g", "axisX, interval: 20".to_string()),
        ("fx: g", "axisX, ticks: 3".to_string()),
        ("fx: g", "axisX, ticks: [20, 60], text: [p, q]".to_string()),
        ("fx: g", format!("axisX, {over}, x: a, text: g")),
        ("fx: a", "axisFx, interval: 25".to_string()),
        // No column of the rows places these ticks.
        ("fx: g", format!("axisX, {over}, x: null, ticks: 3")),
        ("fx: g", format!("axisX, {over}, x: 5, tickSpacing: 90")),
        ("fx: g", "axisX, data: [10, 20], x: 5, ticks: 3".to_string()),
        (
            "fx: g",
            "gridX, data: [10, 20], x: 5, interval: 20".to_string(),
        ),
        (
            "fx: g",
            format!("axisFx, {over}, fx: g, facet: null, ticks: [north]"),
        ),
    ] {
        let lines = said(&dots(&format!("{split}\n  - {{ mark: {mark} }}"), ""));
        assert!(lines.is_empty(), "`{mark}`: {lines:?}");
    }
    let steps = "where the axis has no such steps";
    let rows = "on an axis or grid mark with `data`";
    let listed = "on an axis mark whose `data` is a list of values";
    let days = "data: [{ date: '2024-02-01' }, { date: '2024-04-01' }]";
    for (split, mark, key, because) in [
        (
            "fx: g",
            "axisX, interval: month".to_string(),
            "interval",
            steps,
        ),
        (
            "fx: g",
            "gridX, interval: 0.0001".to_string(),
            "interval",
            steps,
        ),
        (
            "fillOpacity: 0.5",
            "axisY, interval: month".to_string(),
            "interval",
            steps,
        ),
        (
            "fx: g",
            "axisFx, interval: month".to_string(),
            "interval",
            steps,
        ),
        (
            "fx: g",
            "axisX, interval: 5, ticks: [20]".to_string(),
            "interval",
            "beside `ticks`",
        ),
        (
            "fx: g",
            format!("axisX, {over}, x: a, ticks: 3"),
            "ticks",
            rows,
        ),
        (
            "fx: g",
            format!("axisX, {over}, x: a, tickSpacing: 90"),
            "tickSpacing",
            rows,
        ),
        (
            "fx: g",
            format!("axisFx, {over}, fx: g, ticks: [north]"),
            "ticks",
            rows,
        ),
        ("fx: g", format!("axisX, {days}, ticks: 2"), "ticks", rows),
        (
            "fx: g",
            "axisFx, data: [north], ticks: [west]".to_string(),
            "ticks",
            rows,
        ),
        (
            "fx: g",
            "axisX, data: [10, 20], text: g".to_string(),
            "text",
            listed,
        ),
        (
            "fx: g",
            "axisFx, data: [north], text: g".to_string(),
            "text",
            listed,
        ),
        (
            "fx: g",
            format!("axisX, {days}, interval: month"),
            "interval",
            rows,
        ),
        (
            "fx: g",
            format!("axisX, {over}, x: null, text: g"),
            "text",
            "on an axis mark whose rows place no ticks",
        ),
        (
            "fx: g",
            "axisX, text: km".to_string(),
            "text",
            "on an axis mark whose rows place no ticks",
        ),
        (
            "fx: g",
            format!("axisX, {over}, text: g"),
            "text",
            "on an axis mark whose rows place no ticks",
        ),
    ] {
        let lines = said(&dots(&format!("{split}\n  - {{ mark: {mark} }}"), ""));
        assert!(
            lines.len() == 1
                && lines[0].contains(&format!("`{key}`"))
                && lines[0].contains(because),
            "`{mark}`: {lines:?}"
        );
    }
}

/// **A `padding` that a side's own inner padding stands in for is not blamed**
/// for the spacing that does not fit.
#[test]
fn only_the_padding_that_is_used_is_named() {
    for (split, attrs) in [
        ("fx: g", "fxPadding: 0.2\nfxPaddingInner: 1"),
        // The plot's `padding` still spaces the rows.
        ("fx: g\n    fy: g", "padding: 0.2\nfxPaddingInner: 1"),
    ] {
        let lines = said(&dots(split, attrs));
        assert!(
            lines.len() == 1 && lines[0].contains("`fxPaddingInner`"),
            "`{attrs}`: {lines:?}"
        );
    }
}

/// **A spacing, an inset or a range that would leave no room for a small chart is
/// named**, since the chart is drawn without it.
#[test]
fn a_spacing_too_wide_for_the_chart_is_named() {
    for (split, attrs, key) in [
        ("fx: g", "fxPaddingInner: 1", "fxPaddingInner"),
        ("fx: g", "fxPaddingOuter: 100", "fxPaddingOuter"),
        ("fx: g", "fxPadding: 900", "fxPadding"),
        ("fx: g", "padding: 900", "padding"),
        ("fx: g", "fxInset: 5000", "fxInset"),
        ("fx: g", "fxInsetRight: 5000", "fxInsetRight"),
        ("fx: g", "fxRange: [0, 5]", "fxRange"),
        ("fy: g", "fyPaddingInner: 1", "fyPaddingInner"),
        ("fy: g", "fyInsetTop: 5000", "fyInsetTop"),
    ] {
        let lines = said(&dots(split, attrs));
        assert!(
            lines.len() == 1
                && lines[0].contains(&format!("`{key}`"))
                && lines[0].contains("where the small charts would not fit"),
            "`{attrs}`: {lines:?}"
        );
    }
}

/// **Where a padding does not fit, the alignment and the rounding written beside
/// it are not used either, and are named with it.**
#[test]
fn what_is_dropped_with_a_padding_is_named_with_it() {
    for (split, attrs, keys) in [
        (
            "fx: g",
            "fxPaddingInner: 1\nfxAlign: 0\nfxRound: true",
            ["fxPaddingInner", "fxAlign", "fxRound"],
        ),
        (
            "fy: g",
            "fyPadding: 900\nfyAlign: 1\nfyRound: true",
            ["fyPadding", "fyAlign", "fyRound"],
        ),
        (
            "fx: g",
            "padding: 900\nalign: 0\nfxRound: true",
            ["padding", "align", "fxRound"],
        ),
    ] {
        let lines = said(&dots(split, attrs));
        assert_eq!(lines.len(), 3, "`{attrs}`: {lines:?}");
        for key in keys {
            assert!(
                lines.iter().any(|line| line.contains(&format!("`{key}`"))
                    && line.contains("where the small charts would not fit")),
                "`{key}`: {lines:?}"
            );
        }
    }
}

#[test]
fn small_charts_that_do_not_fit_are_counted_in_a_note() {
    let rows: String = (0..60)
        .map(|i| format!("    - {{ g: g{i:02}, a: {i}, b: {i} }}\n"))
        .collect();
    let spec = format!(
        "data:\n  pts:\n{rows}plot:\n  - {{ mark: dot, data: {{ from: pts }}, x: a, y: b, fx: g }}\n\
         width: 660\nheight: 300\n"
    );
    let lines = said(&compose(&spec));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("of 60 small charts fit"), "{lines:?}");

    // A number legend is narrower than the room first left for it, so the plot
    // is laid out again wider, and the count is the second layout's alone. The
    // widths run over the 48 pixels one more small chart takes, so the two
    // layouts fit different counts at some of them.
    let beside = spec.replace("fx: g }", "fx: g, fill: a }\n  - { legend: color }");
    for width in (612..660).step_by(8) {
        let spec = beside.replace("width: 660", &format!("width: {width}"));
        let lines = said(&compose(&spec));
        assert_eq!(lines.len(), 1, "at {width}: {lines:?}");
    }
}

/// Written on a mark or a plot that cannot be split, the keys are named and
/// the chart is drawn whole.
#[test]
fn a_split_that_is_not_drawn_is_named() {
    // A heatmap is one picture with no rows to split, and a contour could be split
    // but is not yet, so the second note names the mark.
    for (mark, words) in [
        ("heatmap", ["`fx`", "not used"]),
        ("contour", ["`fx`", "`contour`"]),
    ] {
        let kde = DOTS
            .replace("mark: dot", &format!("mark: {mark}"))
            .replace("fill: red\n    r: 6\n    SPLIT", "fx: g")
            .replace("ATTRS", "");
        let composed = compose(&kde);
        assert!(!composed.plots[0].scales.is_split());
        let lines = said(&composed);
        assert!(
            lines
                .iter()
                .any(|line| words.iter().all(|word| line.contains(word))),
            "{mark}: {lines:?}"
        );
    }
}

/// A layer split by a column its data lacks draws nothing and is named, both
/// beside a layer that does split and alone. Drawn whole, a misspelt name would
/// read as a layer left out of the split.
#[test]
fn a_split_by_a_column_the_data_lacks_is_named() {
    let beside = DOTS
        .replace("fill: red", "fill: blue")
        .replace(
            "ATTRS",
            "  - { mark: dot, data: { from: pts }, x: a, y: b, fill: red, r: 6, fx: nope }",
        )
        .replace("SPLIT", "fx: g");
    let alone = DOTS.replace("SPLIT", "fy: nope").replace("ATTRS", "");
    for (spec, key, tag) in [(beside, "fx", "lacks-beside"), (alone, "fy", "lacks-alone")] {
        let composed = compose(&spec);
        let lines = said(&composed);
        let reason = format!("its `{key}` uses the column `nope`");
        assert!(
            lines.iter().any(|l| l.contains(&reason)),
            "{tag}: {lines:?}"
        );
        assert!(composed.plots[0].hover.is_none(), "{tag}");
        assert!(Picture::of(composed, tag).red(0, 1).is_empty(), "{tag}");
    }
}

/// Over a layer that does draw, the undrawn one leaves the readout to it.
#[test]
fn a_layer_that_is_not_drawn_leaves_the_hover_to_one_that_is() {
    let composed = compose(&DOTS.replace("SPLIT", "").replace(
        "ATTRS",
        "  - { mark: dot, data: { from: pts }, x: a, y: b, fill: blue, fx: nope }",
    ));
    let hover = composed.plots[0].hover.as_ref().expect("a hover layer");
    assert_eq!(hover.mark, 0);
}

/// Twenty bars in a short plot take what the margins can spare, and the row of
/// names above the small charts is not spare: with it squeezed, the names run
/// off the top or over the heading.
#[test]
fn the_names_keep_their_row_over_a_crowded_bar_chart() {
    let rows: String = (0..40)
        .map(|i| format!("    - {{ g: g{}, a: {i}, b: b{:02} }}\n", i % 2, i / 2))
        .collect();
    let top = |split: &str, title: &str| {
        let spec = format!(
            "data:\n  pts:\n{rows}plot:\n  - {{ mark: barX, data: {{ from: pts }}, x: a, y: b{split} }}\n\
             {title}width: 660\nheight: 300\n"
        );
        compose(&spec).plots[0].layout.margins.top
    };
    let names = 18.0;
    assert!(top("", "") < names, "the plot is crowded enough to squeeze");
    assert!(top(", fx: g", "") >= names);
    let title = "title: Heading\n";
    let (whole, split) = (top("", title), top(", fx: g", title));
    assert!(split >= whole + names, "{split} against {whole}");
}

/// Both small charts hold a dot of 10, and only the second holds one of 1000:
/// scaled a chart at a time, the first chart's 10 would be solid.
#[test]
fn opacity_is_scaled_over_every_small_chart_together() {
    let split = compose(
        "data:\n  pts:\n    - { g: a, x: 0, y: 0, load: 10 }\n    - { g: a, x: 50, y: 50, load: 10 }\n    \
         - { g: b, x: 50, y: 50, load: 10 }\n    - { g: b, x: 100, y: 100, load: 1000 }\n\
         plot:\n  - { mark: dot, data: { from: pts }, x: x, y: y, fx: g, fill: red, r: 6, opacity: load }\n\
         width: 660\nheight: 300\n",
    );
    let picture = Picture::of(split, "opacity");
    assert!(picture.red(0, 2).is_empty(), "a load of 10 is faint");
    assert!(!picture.red(1, 2).is_empty(), "a load of 1000 is solid");
}

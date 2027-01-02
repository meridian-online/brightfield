//! **A plot's own settings for its x and y scales place its marks where
//! Observable Plot places them, and read a pixel back the same way.**
//!
//! `tests/data/plot_reference/scales.json` holds what Plot's scales answered;
//! `generate.mjs` there says how. Each case is a chart file here, run and drawn
//! whole, so a setting is held from the key in the file to the pixel.

use arrow::record_batch::RecordBatch;
use brightfield_engine::Engine;
use brightfield_render::axis::compute_ticks_formatted;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::facet::{FacetGrid, FacetValues, MeasuredFacets};
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::{ChartLayout, Insets};
use brightfield_render::mark::{default_renderers, elements, find_renderer, row_points_for};
use brightfield_render::pick::Outline;
use brightfield_render::scale::{ColourOverride, PinnedDomains, Scale, ScaleSet};
use brightfield_render::scene::{
    axes_of_numbers, draw_plot, shaped_to_aspect, ChartData, PlotOptions, UnsampledDomains,
};
use brightfield_render::title::{resolve_titles, ResolvedTitles};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::Component;
use brightfield_spec::layout::{
    collect_plot_nodes, data_domains_in, read_axes_settings, read_domains_in, resolve_axis_ends_in,
    resolve_axis_reverse_in,
};
use brightfield_spec::{parse_spec, Format};
use kurbo::{Point, Rect, Shape};
use serde_json::Value;

/// What one chart file drew.
struct Drawn {
    scales: ScaleSet,
    ink: String,
    titles: ResolvedTitles,
    /// What the first mark drew for each row, bounded.
    shapes: Vec<Rect>,
    /// Where the first mark's rows are found by a nearest pick.
    points: Vec<Option<Point>>,
    /// The first panel of a split plot.
    panel: Option<Rect>,
}

/// The chart `items` and `settings` write, drawn `size` across and down.
fn draw_at(items: &str, settings: &str, size: (f64, f64)) -> Drawn {
    let text = format!(
        "data:\n  t:\n    - {{ n: 1, k: a, m: 2 }}\n    - {{ n: 4, k: b, m: 9 }}\n    \
         - {{ n: 9, k: c, m: 5 }}\n    - {{ n: 6, k: d, m: 7 }}\n    - {{ n: 2, k: e, m: 3 }}\n\
         plot:\n{items}\nwidth: 300\nheight: 200\n{settings}"
    );
    let parsed = parse_spec(&text, Format::Yaml).unwrap_or_else(|e| panic!("{text}\n{e}"));
    assert!(parsed.warnings.is_empty(), "{text}\n{:?}", parsed.warnings);
    let spec = parsed.spec;
    let analysis = analyse_spec(&spec).expect("the spec is analysed");
    let mut session = Engine::new()
        .load_spec(spec.clone(), analysis, None)
        .expect("the spec loads")
        .session;
    let batches: Vec<RecordBatch> = session
        .execute_all()
        .into_iter()
        .map(|rows| rows.expect("the mark runs").swap_remove(0))
        .collect();
    let plot = collect_plot_nodes(&spec)[0].1;
    let registry = default_renderers();
    let marks: Vec<_> = plot
        .items
        .iter()
        .filter_map(|item| match item {
            Component::Mark(mark) => Some(mark),
            _ => None,
        })
        .collect();
    let maps: Vec<ChannelMap> = marks
        .iter()
        .map(|mark| ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params))
        .collect();
    let layout = ChartLayout::new(size.0, size.1);
    let columns = batches.iter().zip(&maps).map(|(b, map)| (b, map.facets()));
    let grid = FacetValues::of(columns, &MeasuredFacets::default())
        .map(|values| FacetGrid::new(values, layout));
    let panel = grid.as_ref().map(|grid| grid.panel_layout(0, 0));
    let entries: Vec<ChartData> = marks
        .iter()
        .zip(&maps)
        .zip(&batches)
        .map(|((mark, channel_map), batch)| ChartData {
            batch,
            channel_map,
            renderer: find_renderer(&registry, mark.kind).expect("the mark draws"),
            layout: panel.unwrap_or(layout),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        })
        .collect();
    let titles = resolve_titles(
        plot,
        &maps.iter().collect::<Vec<_>>(),
        axes_of_numbers(&entries.iter().collect::<Vec<_>>()),
    );
    let drawn = draw_plot(
        &entries.iter().collect::<Vec<_>>(),
        &PlotOptions {
            draw_inline_legend: false,
            titles: &ResolvedTitles::default(),
            domains: &UnsampledDomains::default(),
            pins: &PinnedDomains::default().with_written_ends(
                &read_domains_in(plot, &spec.params),
                &data_domains_in(plot, &spec.params),
            ),
            axes: &read_axes_settings(plot, &spec.params),
            clip: None,
            axis_ends: resolve_axis_ends_in(plot, &spec.params),
            axis_reverse: resolve_axis_reverse_in(plot, &spec.params),
            colour_override: &ColourOverride::default(),
            colour_reverse: false,
            ink: ChartInk::default(),
            strip_chrome: false,
            facets: grid.as_ref(),
        },
    );
    let encoding = drawn.scene.encoding();
    let glyphs: Vec<_> = encoding
        .resources
        .glyphs
        .iter()
        .map(|g| (g.id, g.x.to_bits(), g.y.to_bits()))
        .collect();
    Drawn {
        ink: format!(
            "{:?} {:?} {glyphs:?}",
            encoding.path_data, encoding.transforms
        ),
        shapes: elements(marks[0].kind, &batches[0], &maps[0], &drawn.scales)
            .into_iter()
            .map(|element| match element.outline {
                Outline::Circle(circle) => circle.bounding_box(),
                Outline::Box(rect) => rect,
                Outline::Stroke { path, .. } | Outline::Filled(path) => path.bounding_box(),
            })
            .collect(),
        points: row_points_for(marks[0].kind, &batches[0], &maps[0], &drawn.scales),
        panel: grid.as_ref().map(|grid| grid.panel_rect(0, 0)),
        scales: drawn.scales,
        titles,
    }
}

fn draw(items: &str, settings: &str) -> Drawn {
    draw_at(items, settings, (300.0, 200.0))
}

const DOTS: &str = "- { mark: dot, data: { from: t }, x: n, y: m }";
const BARS: &str = "- { mark: barY, data: { from: t }, x: k, y: m }";
const BARS_ACROSS: &str = "- { mark: barX, data: { from: t }, x: m, y: k }";
const NAMED_DOTS: &str = "- { mark: dot, data: { from: t }, x: k, y: m }";

fn reference() -> serde_json::Map<String, Value> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/plot_reference/scales.json"
    );
    let text = std::fs::read_to_string(path).expect("the reference is there");
    serde_json::from_str(&text).expect("the reference is an object")
}

fn number(value: &Value) -> f64 {
    value.as_f64().expect("a number")
}

#[test]
fn each_scale_setting_places_values_where_plot_does() {
    let cases = reference();
    assert!(cases.len() > 30, "the reference holds {}", cases.len());
    let mut wrong = Vec::new();
    for (name, case) in &cases {
        let settings: String = case["written"]
            .as_object()
            .expect("the settings")
            .iter()
            .map(|(key, value)| format!("{key}: {value}\n"))
            .collect();
        let across = case["axis"] == "x";
        let items = match (case["kind"].as_str(), across) {
            (Some("number"), _) => DOTS,
            (Some("point"), _) => NAMED_DOTS,
            (_, true) => BARS,
            (_, false) => BARS_ACROSS,
        };
        let drawn = draw(items, &settings);
        let channel = if across { Channel::X } else { Channel::Y };
        let scale = drawn.scales.get(channel).expect("the axis has a scale");
        let mut check = |what: String, ours: Option<f64>, plots: &Value| {
            let near = ours.is_some_and(|ours| (ours - number(plots)).abs() < 1e-6);
            if !near {
                wrong.push(format!("{name}: {what} is {ours:?}, and Plot's is {plots}"));
            }
        };
        for pair in case["positions"].as_array().expect("positions") {
            if pair[1].is_null() {
                continue;
            }
            let ours = match &pair[0] {
                // Brightfield runs the categories of a vertical axis from the
                // bottom and Plot from the top, so the last is where Plot's
                // first is, and the bands themselves stand alike.
                Value::String(name) if !across => {
                    let from_top = b'a' + b'e' - name.as_bytes()[0];
                    scale.map_category(&char::from(from_top).to_string())
                }
                Value::String(name) => scale.map_category(name),
                value => Some(scale.map_f64(number(value))),
            };
            // Plot answers with a band's start, and Brightfield with its middle.
            let start = ours.map(|px| px - number_or(&case["bandwidth"], 0.0) / 2.0);
            check(format!("{}", pair[0]), start, &pair[1]);
        }
        for pair in case["values"].as_array().expect("values") {
            let ours = scale.inverse_f64(number(&pair[0]));
            check(format!("the value at pixel {}", pair[0]), ours, &pair[1]);
        }
        if case["kind"] != "number" {
            let width = scale.band_width().map(f64::abs);
            check("the band's width".into(), width, &case["bandwidth"]);
            check("the band's step".into(), scale.band_step(), &case["step"]);
        }
        let counted = settings.contains("Ticks") || settings.contains("Base");
        if counted {
            let ours: Vec<String> = compute_ticks_formatted(scale, 5, None)
                .into_iter()
                .map(|tick| tick.label)
                .collect();
            let plots: Vec<&str> = case["ticks"]
                .as_array()
                .expect("ticks")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            if ours != plots {
                wrong.push(format!("{name}: ticks {ours:?}, and Plot's are {plots:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn number_or(value: &Value, otherwise: f64) -> f64 {
    value.as_f64().unwrap_or(otherwise)
}

/// Each key moves the picture on the chart it is for, and a chart that writes
/// none of them is drawn as it was: its scales carry no setting.
#[test]
fn each_scale_setting_changes_what_is_drawn() {
    for (items, before, setting) in [
        (DOTS, "", "xRange: [60, 200]"),
        (DOTS, "", "yRange: [150, 60]"),
        (DOTS, "xDomain: [2, 7]", "xClamp: true"),
        (DOTS, "yDomain: [3, 6]", "yClamp: true"),
        (DOTS, "xDomain: [0, 11]", "xRound: true"),
        (DOTS, "yDomain: [0, 11]", "yRound: true"),
        (DOTS, "", "xPercent: true"),
        (DOTS, "", "yPercent: true"),
        (DOTS, "", "xScale: pow\nxExponent: 3"),
        (DOTS, "", "yScale: sqrt"),
        (DOTS, "xScale: pow", "xExponent: 2"),
        (DOTS, "yScale: pow", "yExponent: 2"),
        (DOTS, "xScale: symlog", "xConstant: 20"),
        (DOTS, "yScale: symlog", "yConstant: 20"),
        (DOTS, "xScale: log", "xBase: 2"),
        (DOTS, "yScale: log", "yBase: 2"),
        (BARS, "", "xPadding: 0.5"),
        (BARS, "", "xPaddingInner: 0.5"),
        (BARS, "", "xPaddingOuter: 1"),
        (BARS, "xPaddingOuter: 1", "xAlign: 0"),
        (BARS_ACROSS, "", "yPadding: 0.5"),
        (BARS_ACROSS, "", "yPaddingInner: 0.5"),
        (BARS_ACROSS, "", "yPaddingOuter: 1"),
        (BARS_ACROSS, "yPaddingOuter: 1", "yAlign: 0"),
        (BARS, "", "padding: 0.5"),
        (BARS, "padding: 1", "align: 0"),
    ] {
        let was = draw(items, &format!("{before}\n"));
        let now = draw(items, &format!("{before}\n{setting}\n"));
        assert_ne!(was.ink, now.ink, "`{setting}` changed nothing");
    }
    let plain = draw(DOTS, "");
    for channel in [Channel::X, Channel::Y] {
        let scale = plain.scales.get(channel).expect("a scale");
        assert_eq!(scale.tuning(), Some(Default::default()));
    }
    let bars = draw(BARS, "");
    assert!(matches!(
        bars.scales.get(Channel::X),
        Some(Scale::Band { spacing: None, .. })
    ));
}

/// A plot drawn twice the size it declares keeps the picture its range
/// describes: the pixels are its declared ones.
#[test]
fn a_written_range_grows_with_the_plot() {
    let drawn = draw_at(
        DOTS,
        "xRange: [60, 210]\nxDomain: [0, 10]\n",
        (600.0, 200.0),
    );
    let x = drawn.scales.get(Channel::X).expect("x");
    assert_eq!((x.map_f64(0.0), x.map_f64(10.0)), (120.0, 420.0));
}

/// The dots that give a plot both its axes, under a mark that names one.
const DOTS_UNDER: &str = "\n- { mark: dot, data: { from: t }, x: n, y: m }";

/// A range moves values and not the frame, so a rule across the plot is drawn
/// from one side of it to the other.
#[test]
fn a_rule_spans_the_plot_whatever_range_is_written() {
    let across = format!("- {{ mark: ruleY, data: {{ from: t }}, y: m }}{DOTS_UNDER}");
    let drawn = draw(&across, "xRange: [100, 150]\n");
    assert_eq!(drawn.shapes.len(), 5);
    for rule in &drawn.shapes {
        assert_eq!((rule.x0, rule.x1), (40.0, 280.0));
    }
    let down = format!("- {{ mark: ruleX, data: {{ from: t }}, x: n }}{DOTS_UNDER}");
    let plain = draw(&down, "");
    let drawn = draw(&down, "yRange: [100, 60]\n");
    assert_eq!(drawn.shapes.len(), 5);
    assert!(plain.shapes[0].height() > 100.0);
    assert_eq!(drawn.shapes, plain.shapes);
}

/// The middle of the plot across, where a mark with no x stands whatever range
/// is written for x.
const MIDDLE: f64 = 160.0;

fn under_a_range(mark: &str) -> Drawn {
    let items = format!("- {{ mark: {mark}, data: {{ from: t }}, y: m }}{DOTS_UNDER}");
    draw(&items, "xRange: [50, 90]\n")
}

#[test]
fn an_error_bar_with_no_cross_axis_stands_at_the_middle_of_the_plot() {
    let drawn = under_a_range("errorbarY");
    assert!(!drawn.shapes.is_empty());
    for bar in &drawn.shapes {
        assert_eq!((bar.x0, bar.x1), (MIDDLE, MIDDLE));
    }
}

#[test]
fn a_vector_with_no_x_stands_at_the_middle_of_the_plot() {
    let drawn = under_a_range("vectorY");
    assert_eq!(drawn.shapes.len(), 5);
    for vector in &drawn.shapes {
        assert!((vector.center().x - MIDDLE).abs() < 1e-9, "{vector:?}");
    }
}

/// The point a nearest pick measures a row from.
#[test]
fn a_rule_is_picked_from_the_middle_of_the_plot() {
    let drawn = under_a_range("ruleY");
    assert_eq!(drawn.points.len(), 5);
    for point in &drawn.points {
        assert_eq!(point.expect("the row has a place").x, MIDDLE);
    }
}

/// A split plot's range is in the plot's own pixels and places the first
/// panel, which each of the others repeats, as in Observable Plot. It grows
/// with the whole plot, and a rule still spans its panel.
#[test]
fn a_written_range_on_a_split_plot_places_the_first_panel() {
    let items = "- { mark: ruleY, data: { from: t }, y: m, fx: k }\n\
                 - { mark: dot, data: { from: t }, x: n, y: m, fx: k }";
    let settings = "xDomain: [0, 10]\nxRange: [50, 65]\n";
    for size in [(300.0, 200.0), (600.0, 200.0)] {
        let drawn = draw_at(items, settings, size);
        let grown = size.0 / 300.0;
        let x = drawn.scales.get(Channel::X).expect("x");
        assert_eq!(
            (x.map_f64(0.0), x.map_f64(10.0)),
            (50.0 * grown, 65.0 * grown)
        );
        let panel = drawn.panel.expect("the plot is split");
        assert!(panel.width() < size.0 / 4.0, "{panel:?}");
        for rule in &drawn.shapes {
            assert_eq!((rule.x0, rule.x1), (panel.x0, panel.x1));
        }
    }
}

/// A domain too short to hold two powers of the base has a few round ticks,
/// however large the base is.
#[test]
fn a_large_base_draws_a_few_ticks_at_once() {
    let labels = |drawn: &Drawn| -> Vec<String> {
        let x = drawn.scales.get(Channel::X).expect("x");
        let ticks = compute_ticks_formatted(x, 5, None);
        ticks.into_iter().map(|tick| tick.label).collect()
    };
    for (domain, base) in [
        ("[1, 900]", "1000"),
        ("[1, 9]", "1000000000"),
        ("[500, 520]", "1000"),
        ("[1000000, 1000001]", "1000000000"),
        ("[1, 1.0e+30]", "1.0e+40"),
    ] {
        let began = std::time::Instant::now();
        let drawn = draw(
            DOTS,
            &format!("xScale: log\nxBase: {base}\nxDomain: {domain}\n"),
        );
        let ticks = labels(&drawn);
        assert!(
            (2..=8).contains(&ticks.len()),
            "{domain} at base {base} has {} ticks",
            ticks.len()
        );
        assert!(began.elapsed().as_secs() < 5, "{domain} at base {base}");
    }
    let decades = draw(DOTS, "xScale: log\nxBase: 1000\nxDomain: [1, 900]\n");
    assert_eq!(labels(&decades), ["1", "10", "100"]);
}

/// Two numbers written on an axis of numbers with bands are its categories as
/// the file wrote them. The axis cannot be in percent, so `xPercent` moves
/// neither.
#[test]
fn the_ends_of_a_band_of_numbers_are_not_read_in_percent() {
    let bars = "- { mark: barY, data: { from: t }, x: n, y: m }";
    let plain = draw(bars, "xDomain: [1, 4]\n");
    let percent = draw(bars, "xDomain: [1, 4]\nxPercent: true\n");
    for drawn in [&plain, &percent] {
        let Some(Scale::Band { categories, .. }) = drawn.scales.get(Channel::X) else {
            panic!("the bars stand on bands");
        };
        assert_eq!(categories, &["1", "4"]);
    }
    assert_eq!(plain.ink, percent.ink);
}

/// The bins of a histogram are cut in the space the axis is drawn in, so on a
/// base-two axis every bar is as wide as the next.
#[test]
fn a_histogram_on_a_tuned_axis_has_bars_of_one_width() {
    let bars = "- { mark: rectY, data: { from: t }, x: { bin: n }, y: { count: }, inset: 0 }";
    for settings in [
        "xScale: log\nxBase: 2\n",
        "xScale: pow\nxExponent: 2\n",
        "xScale: symlog\nxConstant: 4\n",
        "xScale: sqrt\n",
        "xScale: symlog\nxPercent: true\n",
        "xScale: symlog\nxConstant: 300\nxPercent: true\n",
        "xScale: pow\nxExponent: 2\nxPercent: true\n",
    ] {
        let spec = format!("{settings}xZero: false\n");
        let drawn = draw(bars, &spec);
        let x = drawn.scales.get(Channel::X).expect("x");
        let (lo, hi) = x.number_domain().expect("numbers");
        assert!(lo < hi, "{settings}");
        // The low and high edges of the bins the engine cut, on this axis.
        let edges = bin_edges(bars, settings);
        let widths: Vec<f64> = edges
            .iter()
            .map(|(a, b)| x.map_f64(*b) - x.map_f64(*a))
            .collect();
        assert!(widths.len() > 1, "{settings}: {edges:?}");
        for width in &widths {
            assert!(
                (width - widths[0]).abs() < 1e-6,
                "{settings}: {widths:?} over {edges:?}"
            );
        }
    }
}

fn bin_edges(items: &str, settings: &str) -> Vec<(f64, f64)> {
    let text = format!(
        "data:\n  t:\n    - {{ n: 1 }}\n    - {{ n: 4 }}\n    - {{ n: 9 }}\n    - {{ n: 6 }}\n    \
         - {{ n: 2 }}\nplot:\n{items}\n{settings}"
    );
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    let analysis = analyse_spec(&spec).expect("analysed");
    let mut session = Engine::new()
        .load_spec(spec, analysis, None)
        .expect("loads")
        .session;
    let batch = session.execute_mark(0).expect("runs").swap_remove(0);
    let column = |name: &str| -> Vec<f64> {
        let i = batch
            .schema()
            .index_of(name)
            .unwrap_or_else(|_| panic!("{name} is in {:?}", batch.schema()));
        batch
            .column(i)
            .as_any()
            .downcast_ref::<arrow::array::Float64Array>()
            .expect("numbers")
            .iter()
            .flatten()
            .collect()
    };
    column("n").into_iter().zip(column("__bf_bin_x2")).collect()
}

#[test]
fn a_percent_axis_says_so_in_its_title() {
    assert_eq!(draw(DOTS, "").titles.x.as_deref(), Some("n"));
    let percent = draw(DOTS, "xPercent: true\nyPercent: true\nyLabel: Share\n");
    assert_eq!(percent.titles.x.as_deref(), Some("n (%)"));
    assert_eq!(percent.titles.y.as_deref(), Some("Share"));
}

/// An axis of names or of dates is not drawn in percent, so its title is the
/// column's name.
#[test]
fn an_axis_of_names_or_dates_is_not_titled_in_percent() {
    let named = draw(NAMED_DOTS, "xPercent: true\nyPercent: true\n");
    assert_eq!(named.titles.x.as_deref(), Some("k"));
    assert_eq!(named.titles.y.as_deref(), Some("m (%)"));
    let dated = draw(
        "- { mark: dot, data: { from: t }, x: { sql: \"DATE '2024-01-01' + CAST(n AS INTEGER)\", label: day }, y: m }",
        "xPercent: true\n",
    );
    assert!(matches!(
        dated.scales.get(Channel::X),
        Some(Scale::Time { .. })
    ));
    assert_eq!(dated.titles.x.as_deref(), Some("day"));
}

/// The powers of a half are the powers of two, so a base below one draws the
/// axis its inverse draws, and cuts the same bins.
#[test]
fn a_base_below_one_draws_as_its_inverse() {
    let half = draw(DOTS, "xScale: log\nxBase: 0.5\n");
    assert_eq!(half.ink, draw(DOTS, "xScale: log\nxBase: 2\n").ink);
    let ticks = compute_ticks_formatted(half.scales.get(Channel::X).expect("x"), 5, None);
    assert!(ticks.len() > 1 && ticks.windows(2).all(|t| t[0].value < t[1].value));

    let bars = "- { mark: rectY, data: { from: t }, x: { bin: n }, y: { count: } }";
    let edges = bin_edges(bars, "xScale: log\nxBase: 0.5\n");
    assert!(edges.iter().all(|(lo, hi)| lo < hi), "{edges:?}");
    let mut two = bin_edges(bars, "xScale: log\nxBase: 2\n");
    let mut edges = edges;
    two.sort_by(|a, b| a.0.total_cmp(&b.0));
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(edges, two);

    let cells = |base: &str| {
        let text = format!(
            "data:\n  t:\n    - {{ n: 1, m: 2 }}\n    - {{ n: 9, m: 5 }}\n    - {{ n: 4, m: 9 }}\n\
             plot:\n- {{ mark: rasterTile, data: {{ from: t }}, x: n, y: m }}\n\
             xScale: log\nxBase: {base}\nwidth: 300\nheight: 200\n"
        );
        let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
        let analysis = analyse_spec(&spec).expect("analysed");
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("loads")
            .session;
        let batches = session.execute_mark(0).expect("runs");
        batches.iter().map(RecordBatch::num_rows).sum::<usize>()
    };
    assert!(cells("2") > 0);
    assert_eq!(cells("0.5"), cells("2"));
}

/// Each tick of a percent axis stands where the axis puts its value, a symlog
/// one with the constant it was written among them.
#[test]
fn a_tick_of_a_percent_axis_stands_at_its_value() {
    for settings in [
        "xDomain: [0, 900]\n",
        "xScale: symlog\nxDomain: [0, 900]\n",
        "xScale: symlog\nxDomain: [0, 900]\nxConstant: 5\n",
        "xScale: symlog\nxDomain: [0, 900]\nxConstant: 300\n",
        "xScale: log\nxDomain: [5, 9000]\n",
        "xScale: log\nxDomain: [5, 9000]\nxBase: 2\n",
        "xScale: pow\nxDomain: [0, 900]\nxExponent: 2\n",
        "xScale: sqrt\nxDomain: [0, 900]\n",
    ] {
        let drawn = draw(DOTS, &format!("{settings}xPercent: true\n"));
        let x = drawn.scales.get(Channel::X).expect("x");
        let ticks = compute_ticks_formatted(x, 5, None);
        assert!(ticks.len() > 2, "{settings}{ticks:?}");
        for tick in &ticks {
            assert!(
                (tick.position - x.map_f64(tick.value)).abs() < 1e-6,
                "{settings}{tick:?} is drawn at {}",
                x.map_f64(tick.value)
            );
        }
    }
}

/// Zero and round ends reach a power axis as they reach a linear one.
#[test]
fn zero_and_nice_reach_a_power_axis() {
    let drawn = draw(
        DOTS,
        "xScale: pow\nxExponent: 2\nxZero: true\nxNice: true\n",
    );
    let x = drawn.scales.get(Channel::X).expect("x");
    assert_eq!(x.number_domain(), Some((0.0, 10.0)));
}

#[test]
fn an_aspect_ratio_gives_a_plot_the_height_plot_gives_it() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/plot_reference/aspects.json"
    );
    let text = std::fs::read_to_string(path).expect("the reference is there");
    let cases: serde_json::Map<String, Value> =
        serde_json::from_str(&text).expect("the reference is an object");
    assert_eq!(cases.len(), 9);
    for (name, case) in &cases {
        let written = case["written"].as_object().expect("the settings");
        let settings: String = written
            .iter()
            .filter(|(key, _)| *key != "inset")
            // Plot's word for the kind of a scale is `type`, and Mosaic's `scale`.
            .map(|(key, value)| format!("{}: {value}\n", key.replace("Type", "Scale")))
            .collect();
        // Brightfield turns an axis by `xReverse` and reads its ends low first.
        let settings = settings.replace("xDomain: [10,0]", "xDomain: [0,10]\nxReverse: true");
        let named = written["xDomain"][0].is_string();
        let items = if named {
            "- { mark: cell, data: { from: t }, x: k, y: k }"
        } else {
            DOTS
        };
        // Plot works a height out over the side margins of a chart with no axis,
        // half a pixel each, so its 300 pixels are 299 between them, with 50
        // above and below. The tile here is taller than any case needs.
        let mut layout = ChartLayout::new(299.0, 900.0);
        layout.width += layout.margins.left + layout.margins.right;
        let inset = written.get("inset").map_or(0.0, number);
        layout.insets = Insets {
            left: inset,
            right: inset,
            top: inset,
            bottom: inset,
        };
        let scales = draw_at(items, &settings, (layout.width, layout.height)).scales;
        let ratio = written["aspectRatio"].as_f64().unwrap_or(1.0);
        let shaped = shaped_to_aspect(&layout, &layout, &scales, ratio).expect(name);
        let plots = number(&case["height"]) - 50.0;
        assert!(
            (shaped.plot_height() - plots).abs() < 1e-6,
            "{name}: {} and Plot's {plots}",
            shaped.plot_height()
        );
        assert!((shaped.plot_width() - 299.0).abs() < 1e-9, "{name}");
    }
}

#[test]
fn a_plot_too_short_for_its_aspect_ratio_is_made_narrower() {
    let settings = "xDomain: [0, 10]\nyDomain: [0, 10]\naspectRatio: 2\n";
    let layout = ChartLayout::new(600.0, 200.0);
    let scales = draw_at(DOTS, settings, (600.0, 200.0)).scales;
    let shaped = shaped_to_aspect(&layout, &layout, &scales, 2.0).expect("two number scales");
    assert!((shaped.height - 200.0).abs() < 1e-9);
    // Ten units each way, a unit of x twice as long as one of y.
    assert!((shaped.plot_width() - 2.0 * shaped.plot_height()).abs() < 1e-6);
    // A symlog scale has no length to compare.
    let symlog = draw_at(DOTS, "xScale: symlog\naspectRatio: 1\n", (600.0, 200.0)).scales;
    assert!(shaped_to_aspect(&layout, &layout, &symlog, 1.0).is_none());
}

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
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::ChartLayout;
use brightfield_render::mark::{default_renderers, find_renderer};
use brightfield_render::scale::{ColourOverride, PinnedDomains, Scale, ScaleSet};
use brightfield_render::scene::{draw_plot, ChartData, PlotOptions, UnsampledDomains};
use brightfield_render::title::{resolve_titles, ResolvedTitles};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::Component;
use brightfield_spec::layout::{
    collect_plot_nodes, data_domains_in, resolve_axis_ends_in, resolve_axis_reverse_in,
    resolve_tick_counts_in, GridLines, TickFormats,
};
use brightfield_spec::{parse_spec, Format};
use serde_json::Value;

/// What one chart file drew.
struct Drawn {
    scales: ScaleSet,
    ink: String,
    titles: ResolvedTitles,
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
    let entries: Vec<ChartData> = marks
        .iter()
        .zip(&maps)
        .zip(&batches)
        .map(|((mark, channel_map), batch)| ChartData {
            batch,
            channel_map,
            renderer: find_renderer(&registry, mark.kind).expect("the mark draws"),
            layout: ChartLayout::new(size.0, size.1),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        })
        .collect();
    let titles = resolve_titles(plot, &maps.iter().collect::<Vec<_>>());
    let drawn = draw_plot(
        &entries.iter().collect::<Vec<_>>(),
        &PlotOptions {
            draw_inline_legend: false,
            titles: &ResolvedTitles::default(),
            domains: &UnsampledDomains::default(),
            pins: &PinnedDomains::default().with_written_ends(&data_domains_in(plot, &spec.params)),
            tick_counts: resolve_tick_counts_in(plot, &spec.params),
            tick_formats: &TickFormats::default(),
            grid: GridLines::default(),
            axis_ends: resolve_axis_ends_in(plot, &spec.params),
            axis_reverse: resolve_axis_reverse_in(plot, &spec.params),
            colour_override: &ColourOverride::default(),
            colour_reverse: false,
            ink: ChartInk::default(),
            strip_chrome: false,
            facets: None,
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

/// A range moves values and not the frame, so a rule across the plot still
/// spans it.
#[test]
fn a_rule_spans_the_plot_whatever_range_is_written() {
    let rule = "- { mark: ruleY, data: { from: t }, y: m }\n- { mark: dot, data: { from: t }, x: n, y: m }";
    let drawn = draw(rule, "xRange: [100, 150]\n");
    assert_eq!(drawn.scales.axis_run(Channel::X), Some((40.0, 280.0)));
    let narrow = draw(rule, "xRange: [100, 151]\n");
    assert_eq!(narrow.scales.axis_run(Channel::X), Some((40.0, 280.0)));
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

//! **A plot's own settings for its colour, opacity and radius scales draw what
//! Observable Plot draws.**
//!
//! `tests/data/plot_reference/ramps.json` holds what Plot's scales answered;
//! `generate.mjs` there says how. Each case is a chart file here, run and drawn
//! whole, so a setting is held from the key in the file to the ink.

use brightfield_engine::Engine;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::ChartLayout;
use brightfield_render::mark::{default_renderers_scaled, elements, find_renderer};
use brightfield_render::opacity::OpacityScale;
use brightfield_render::pick::Outline;
use brightfield_render::scale::{
    ColourOverride, ColourScale, PinnedDomains, Scale, ScaleSet, SequentialScheme,
};
use brightfield_render::scene::{draw_plot, ChartData, PlotOptions, UnsampledDomains};
use brightfield_render::title::ResolvedTitles;
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::{Component, PlotNode};
use brightfield_spec::layout::{
    collect_plot_nodes, read_axes_settings, resolve_colour_reverse, resolve_colour_scheme_name,
    Symbol,
};
use brightfield_spec::{parse_spec, Format, Spec};
use serde_json::Value;

/// The values of the chart's rows, which the reference's scales were read from.
const MEASURES: [f64; 5] = [2.5, 4.0, 7.3, 9.0, 31.0];

/// What one chart file drew.
struct Drawn {
    spec: Spec,
    scales: ScaleSet,
    /// The inks the scene was filled with, in the order they were laid down.
    inks: Vec<[u8; 4]>,
    /// The radius each row's dot was drawn at.
    radii: Vec<f64>,
}

impl Drawn {
    fn plot(&self) -> &PlotNode {
        collect_plot_nodes(&self.spec)[0].1
    }
}

/// The dots `channels` write over the rows, under `settings`.
fn draw(channels: &str, settings: &str) -> Drawn {
    let rows: String = MEASURES
        .iter()
        .zip(["square", "star", "circle", "square", "none"])
        .enumerate()
        .map(|(i, (m, k))| format!("    - {{ i: {i}, m: {m:?}, k: {k} }}\n"))
        .collect();
    let text = format!(
        "data:\n  t:\n{rows}plot:\n- {{ mark: dot, data: {{ from: t }}, x: i, y: i, {channels} }}\n\
         width: 300\nheight: 200\n{settings}"
    );
    let parsed = parse_spec(&text, Format::Yaml).unwrap_or_else(|e| panic!("{text}\n{e}"));
    assert!(parsed.warnings.is_empty(), "{text}\n{:?}", parsed.warnings);
    let spec = parsed.spec;
    let analysis = analyse_spec(&spec).expect("the spec is analysed");
    let mut session = Engine::new()
        .load_spec(spec.clone(), analysis, None)
        .expect("the spec loads")
        .session;
    let batch = session
        .execute_all()
        .swap_remove(0)
        .expect("the mark runs")
        .swap_remove(0);
    let plot = collect_plot_nodes(&spec)[0].1;
    let Component::Mark(mark) = &plot.items[0] else {
        panic!("a mark");
    };
    let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
    let scheme = resolve_colour_scheme_name(plot, &spec.params)
        .and_then(SequentialScheme::from_wire)
        .unwrap_or_default();
    let registry = default_renderers_scaled(scheme, ColourScale::of_plot(plot, &spec.params));
    let entry = ChartData {
        batch: &batch,
        channel_map: &map,
        renderer: find_renderer(&registry, mark.kind).expect("the mark draws"),
        layout: ChartLayout::new(300.0, 200.0),
        view_extent: None,
        highlight: None,
        sample: None,
        beyond_frame: false,
    };
    let drawn = draw_plot(
        &[&entry],
        &PlotOptions {
            draw_inline_legend: false,
            titles: &ResolvedTitles::default(),
            domains: &UnsampledDomains::default(),
            pins: &PinnedDomains::default(),
            axes: &read_axes_settings(plot, &spec.params),
            clip: None,
            axis_ends: Default::default(),
            axis_reverse: Default::default(),
            colour_override: &ColourOverride::of_plot(plot, &spec.params),
            colour_reverse: resolve_colour_reverse(plot, &spec.params),
            ink: ChartInk::default(),
            strip_chrome: true,
            facets: None,
        },
    );
    Drawn {
        inks: drawn
            .scene
            .encoding()
            .draw_data
            .iter()
            // The page's ink, then the two words of the clip the dots are in.
            .skip(3)
            .map(|word| word.to_le_bytes())
            .collect(),
        radii: elements(mark.kind, &batch, &map, &drawn.scales)
            .into_iter()
            .filter_map(|element| match element.outline {
                Outline::Circle(circle) => Some(circle.radius),
                _ => None,
            })
            .collect(),
        scales: drawn.scales,
        spec,
    }
}

fn number(value: &Value) -> f64 {
    value.as_f64().expect("a number")
}

/// The cases whose settings start with `prefix`, each as the chart's keys and
/// the values Plot gave.
fn cases(prefix: &str) -> Vec<(String, Vec<(f64, Value)>)> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/plot_reference/ramps.json"
    );
    let text = std::fs::read_to_string(path).expect("the reference is there");
    let all: serde_json::Map<String, Value> = serde_json::from_str(&text).expect("an object");
    all.values()
        .filter_map(|case| {
            let written = case["written"].as_object().expect("the settings");
            written.keys().all(|key| key.starts_with(prefix)).then(|| {
                let settings = written
                    .iter()
                    .map(|(key, value)| format!("{key}: {value}\n"))
                    .collect();
                let values = case["values"]
                    .as_array()
                    .expect("the values")
                    .iter()
                    .map(|pair| (number(&pair[0]), pair[1].clone()))
                    .collect();
                (settings, values)
            })
        })
        .collect()
}

#[test]
fn each_colour_setting_colours_values_as_plot_does() {
    let cases = cases("color");
    assert!(cases.len() > 40, "the reference holds {}", cases.len());
    let mut wrong = Vec::new();
    for (settings, values) in &cases {
        let drawn = draw("fill: m", settings);
        let scale = drawn.scales.get(Channel::Fill).expect("a colour scale");
        for (value, colour) in values {
            let Some(theirs) = colour.as_array() else {
                continue;
            };
            let ours = scale.map_continuous(*value);
            let row = MEASURES.iter().position(|m| m == value);
            for (k, channel) in theirs.iter().enumerate() {
                let theirs = number(channel);
                let scaled = f64::from(ours[k]) * 255.0;
                let inked = row.map_or(scaled, |row| f64::from(drawn.inks[row][k]));
                if (scaled - theirs).abs() > 1.0 || (inked - theirs).abs() > 1.0 {
                    wrong.push(format!(
                        "{settings}{value} part {k}: Plot {theirs}, here {scaled}, drawn {inked}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn each_opacity_setting_draws_values_as_solid_as_plot_does() {
    let cases = cases("opacity");
    assert!(cases.len() > 12, "the reference holds {}", cases.len());
    let mut wrong = Vec::new();
    for (settings, values) in &cases {
        let drawn = draw("fill: '#000000', fillOpacity: m", settings);
        let written = OpacityScale::of_plot(drawn.plot(), &drawn.spec.params);
        let ends = written
            .domain()
            .unwrap_or((if written.is_log() { 2.5 } else { 0.0 }, 31.0));
        let scale = written.over(ends, [0.0, 0.0, 0.0, 1.0]);
        // A dot with nothing of its ink left is not laid down.
        let mut inks = drawn.inks.iter();
        for (value, opacity) in values {
            let Some(theirs) = opacity.as_f64() else {
                continue;
            };
            let theirs = theirs.clamp(0.0, 1.0);
            let ours = f64::from(scale.map_continuous(*value)[3]);
            let inked = if MEASURES.contains(value) && theirs > 0.0 {
                f64::from(inks.next().expect("the dot is drawn")[3]) / 255.0
            } else {
                ours
            };
            if (ours - theirs).abs() > 1e-6 || (inked - theirs).abs() > 0.5 / 255.0 + 1e-6 {
                wrong.push(format!(
                    "{settings}{value}: Plot {theirs}, here {ours}, drawn {inked}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn each_radius_setting_sizes_dots_as_plot_does() {
    let cases = cases("r");
    assert!(cases.len() > 14, "the reference holds {}", cases.len());
    let mut wrong = Vec::new();
    for (settings, values) in &cases {
        let drawn = draw("r: m", settings);
        let scale = drawn.scales.get(Channel::R).expect("a radius scale");
        for (value, radius) in values {
            let Some(theirs) = radius.as_f64() else {
                continue;
            };
            let ours = scale.map_f64(*value);
            if (ours - theirs).abs() > 0.01 {
                wrong.push(format!("{settings}{value}: Plot {theirs}, here {ours}"));
            }
            // The dots are drawn at the scale's radii, and no others.
            if MEASURES.contains(value)
                && theirs > 0.0
                && !drawn.radii.iter().any(|r| (r - theirs).abs() < 0.01)
            {
                wrong.push(format!("{settings}{value}: no dot of {theirs}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

/// Under `identity` a value is its own radius, as it is with no scale.
#[test]
fn a_radius_scale_named_identity_draws_the_values_as_radii() {
    for settings in ["rScale: identity\n", "rScale: null\n"] {
        let mut radii = draw("r: m", settings).radii;
        radii.sort_by(f64::total_cmp);
        for (ours, theirs) in radii.iter().zip(MEASURES) {
            assert!((ours - theirs).abs() < 1e-9, "{settings}{ours} {theirs}");
        }
    }
}

/// A symbol column that holds the shapes' names is drawn as those shapes under
/// `identity`, and in the order of the names without it.
#[test]
fn a_symbol_scale_named_identity_draws_the_shapes_the_column_names() {
    let shape = |settings: &str, name: &str| {
        let drawn = draw("symbol: k", settings);
        let scale = drawn.scales.get(Channel::Symbol).expect("a symbol scale");
        assert!(matches!(scale, Scale::Symbol { .. }));
        scale.map_symbol(name)
    };
    for (name, symbol) in [
        ("square", Symbol::Square),
        ("star", Symbol::Star),
        ("circle", Symbol::Circle),
    ] {
        assert_eq!(shape("symbolScale: identity\n", name), Some(symbol));
        assert_ne!(shape("symbolScale: ordinal\n", "square"), Some(symbol));
    }
    assert_eq!(shape("symbolScale: identity\n", "none"), None);
}

/// A plot that writes none of these settings keeps the plain ramps.
#[test]
fn a_plot_that_writes_no_setting_keeps_its_plain_scales() {
    let drawn = draw("fill: m, r: m", "colorRange: ['#000000', '#ffffff']\n");
    assert!(matches!(
        drawn.scales.get(Channel::Fill),
        Some(Scale::Sequential { .. })
    ));
    assert!(matches!(
        drawn.scales.get(Channel::R),
        Some(Scale::Sqrt { bent: None, .. })
    ));
}

/// A base below one is its inverse on a ramp as it is on an axis: the same
/// colours and the same powers named.
#[test]
fn a_base_below_one_colours_as_its_inverse() {
    let of = |base: &str| {
        let drawn = draw(
            "fill: m",
            &format!("colorScale: log\ncolorNice: true\ncolorBase: {base}\n"),
        );
        let Some(Scale::Ramp(ramp)) = drawn.scales.get(Channel::Fill).cloned() else {
            panic!("a bent ramp");
        };
        (drawn.inks, ramp.curve.powers())
    };
    let (half, two) = (of("0.5"), of("2"));
    assert!(two.1.len() > 1, "{:?}", two.1);
    assert_eq!(half, two);
}

/// A base close to one has more powers between two values than a legend has
/// room for, so a few of them are named, as on an axis.
#[test]
fn a_small_base_names_a_few_powers_at_once() {
    for base in ["1.0000001", "1.01", "0.9999999"] {
        let drawn = draw("fill: m", &format!("colorScale: log\ncolorBase: {base}\n"));
        let Some(Scale::Ramp(ramp)) = drawn.scales.get(Channel::Fill) else {
            panic!("a bent ramp");
        };
        let powers = ramp.curve.powers();
        assert!((2..=20).contains(&powers.len()), "{base}: {}", powers.len());
        assert!(powers.windows(2).all(|p| p[0] < p[1]), "{powers:?}");
        assert!(powers[0] > ramp.curve.min && powers[powers.len() - 1] < ramp.curve.max);
    }
}

/// Ends the rows gave are the sample's on a sampled plot, and a written domain
/// the logarithm passes over gives none.
#[test]
fn a_radius_domain_a_logarithm_passes_over_leaves_the_rows_ends() {
    for (low, rows) in [(0, true), (1, false)] {
        let drawn = draw(
            "r: m",
            &format!("rScale: log\nrDomain: [{low}, 31]\nrRange: [1, 10]\n"),
        );
        let Some(Scale::Sqrt {
            anchored_to_data, ..
        }) = drawn.scales.get(Channel::R)
        else {
            panic!("a radius scale");
        };
        assert_eq!(*anchored_to_data, rows, "{low}");
    }
}

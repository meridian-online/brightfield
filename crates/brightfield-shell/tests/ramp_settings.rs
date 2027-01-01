//! **A plot's colour, opacity, radius and symbol scale settings move its marks
//! and its legend together, and one that cannot act is named.** That the scales
//! are Observable Plot's own is held against its output in
//! `brightfield-render/tests/ramp_settings.rs`.

use crate::support::harness::said;
use brightfield_render::channel::Channel;
use brightfield_shell::legend::{right_legends_of, LegendSpec, PlotLegend};
use brightfield_shell::pipeline::{compose_spec_str, Composed};
use brightfield_spec::layout::Symbol;
use brightfield_spec::vocab::LegendChannel;

/// A chart of `items` over five rows, under `settings`.
fn chart(items: &str, settings: &str) -> Composed {
    compose_spec_str(
        &format!(
            "data:\n  t:\n    - {{ i: 1, m: 2.5, k: square }}\n    - {{ i: 2, m: 4, k: star }}\n    \
             - {{ i: 3, m: 7.3, k: circle }}\n    - {{ i: 4, m: 9, k: square }}\n    \
             - {{ i: 5, m: 31, k: star }}\nplot:\n{items}width: 500\nheight: 300\n{settings}"
        ),
        None,
    )
    .unwrap_or_else(|e| panic!("{items}{settings}: {e}"))
}

const COLOURED: &str =
    "- { mark: dot, data: { from: t }, x: i, y: i, fill: m }\n- { legend: color }\n";
const FADED: &str = "- { mark: dot, data: { from: t }, x: i, y: i, fill: black, fillOpacity: m }\n\
                     - { legend: opacity }\n";
const SIZED: &str = "- { mark: dot, data: { from: t }, x: i, y: i, r: m }\n";
const SHAPED: &str =
    "- { mark: dot, data: { from: t }, x: i, y: i, symbol: k }\n- { legend: symbol }\n";

/// The inks the chart's dots are filled with.
fn inks(composed: &Composed) -> Vec<u32> {
    composed.scene.encoding().draw_data.clone()
}

fn other(composed: &Composed, channel: LegendChannel) -> &PlotLegend {
    composed.plots[0]
        .legends
        .others
        .iter()
        .find(|legend| legend.channel == channel)
        .expect("the legend is drawn")
}

/// Each setting recolours the dots, and the legend's ramp is the marks' scale:
/// at each value it has the colour the scale gives it.
#[test]
fn a_colour_setting_moves_the_dots_and_their_legend_together() {
    for (without, with) in [
        ("", "colorScale: symlog\n"),
        (
            "colorScale: symlog\n",
            "colorScale: symlog\ncolorConstant: 20\n",
        ),
        ("", "colorScale: sqrt\n"),
        ("colorScale: pow\n", "colorScale: pow\ncolorExponent: 3\n"),
        ("", "colorZero: true\n"),
        ("", "colorNice: true\n"),
        (
            "colorScale: log\ncolorNice: true\n",
            "colorScale: log\ncolorNice: true\ncolorBase: 2\n",
        ),
        (
            "colorScale: diverging\ncolorPivot: 5\n",
            "colorScale: diverging\ncolorPivot: 5\ncolorSymmetric: false\n",
        ),
        (
            "colorDomain: [4, 9]\ncolorRange: ['#333333', '#999999']\n",
            "colorDomain: [4, 9]\ncolorRange: ['#333333', '#999999']\ncolorClamp: false\n",
        ),
        (
            "colorRange: [red, blue]\n",
            "colorRange: [red, blue]\ncolorInterpolate: hcl\n",
        ),
    ] {
        let (before, after) = (chart(COLOURED, without), chart(COLOURED, with));
        assert!(said(&after).is_empty(), "{with}: {:?}", said(&after));
        assert_ne!(
            inks(&before),
            inks(&after),
            "{with}: the dots are recoloured"
        );
        let plot = &after.plots[0];
        let scale = plot.scales.get(Channel::Fill).expect("a colour scale");
        let Some(LegendSpec::Curved { curve, stops }) = LegendSpec::of_plot(plot) else {
            panic!("{with}: {:?}", LegendSpec::of_plot(plot));
        };
        assert_eq!(scale.domain_min(), Some(curve.min), "{with}");
        assert_eq!(scale.domain_max(), Some(curve.max), "{with}");
        for at in [0.1, 0.35, 0.5, 0.8] {
            let value = curve.value_at(at);
            let (ours, theirs) = (
                brightfield_render::scale::ramp_at(&stops, at),
                scale.map_continuous(value),
            );
            for (a, b) in ours.iter().zip(theirs) {
                assert!(
                    (a - b).abs() < 0.02,
                    "{with} at {value}: {ours:?} {theirs:?}"
                );
            }
        }
    }
}

/// `colorPercent` and `colorTickFormat` write the legend's values, and percent
/// reads the plot's own numbers in percent.
#[test]
fn percent_and_a_tick_format_write_the_legends_values() {
    let words = |settings: &str| {
        let composed = chart(COLOURED, settings);
        assert!(
            said(&composed).is_empty(),
            "{settings}: {:?}",
            said(&composed)
        );
        let plot = &composed.plots[0];
        (
            plot.legends.colour_options.words.text(0.25),
            plot.scales.get(Channel::Fill).and_then(|s| s.domain_max()),
        )
    };
    assert_eq!(words("").0, "0.25");
    assert_eq!(words("colorPercent: true\n").0, "25");
    assert_eq!(words("colorTickFormat: '+.1f'\n").0, "+0.3");
    assert_eq!(
        words("colorPercent: true\ncolorDomain: [0, 900]\n").1,
        Some(9.0),
        "the domain is written in percent"
    );
}

/// Each opacity setting fades the dots otherwise and moves the legend with them.
#[test]
fn an_opacity_setting_moves_the_dots_and_their_legend_together() {
    for (without, with) in [
        ("", "opacityScale: symlog\n"),
        (
            "opacityScale: symlog\n",
            "opacityScale: symlog\nopacityConstant: 20\n",
        ),
        (
            "opacityScale: pow\n",
            "opacityScale: pow\nopacityExponent: 3\n",
        ),
        ("", "opacityReverse: true\n"),
        ("", "opacityNice: true\n"),
        (
            "opacityDomain: [2, 31]\n",
            "opacityDomain: [2, 31]\nopacityZero: true\n",
        ),
        (
            "opacityScale: log\nopacityNice: true\n",
            "opacityScale: log\nopacityNice: true\nopacityBase: 2\n",
        ),
        (
            "opacityDomain: [4, 9]\nopacityRange: [0.3, 0.6]\n",
            "opacityDomain: [4, 9]\nopacityRange: [0.3, 0.6]\nopacityClamp: false\n",
        ),
    ] {
        let (before, after) = (chart(FADED, without), chart(FADED, with));
        assert!(said(&after).is_empty(), "{with}: {:?}", said(&after));
        assert_ne!(
            inks(&before),
            inks(&after),
            "{with}: the dots fade otherwise"
        );
        assert_ne!(
            other(&before, LegendChannel::Opacity).spec,
            other(&after, LegendChannel::Opacity).spec,
            "{with}: and the legend with them"
        );
    }
}

/// The opacity legend's own title and values.
#[test]
fn an_opacity_legend_is_named_and_written_as_the_plot_says() {
    let legend = |settings: &str| {
        let composed = chart(FADED, settings);
        assert!(
            said(&composed).is_empty(),
            "{settings}: {:?}",
            said(&composed)
        );
        let legend = other(&composed, LegendChannel::Opacity);
        (legend.name.clone(), legend.options.words.text(0.25))
    };
    assert_eq!(legend(""), (Some("m".into()), "0.25".into()));
    assert_eq!(
        legend("opacityLabel: Certainty\n").0,
        Some("Certainty".into())
    );
    assert_eq!(
        legend("opacityPercent: true\n"),
        (Some("m (%)".into()), "25".into())
    );
    assert_eq!(legend("opacityTickFormat: '.1f'\n").1, "0.3");
}

/// A radius setting resizes the dots.
#[test]
fn a_radius_setting_resizes_the_dots() {
    let paths = |settings: &str| {
        let composed = chart(SIZED, settings);
        assert!(
            said(&composed).is_empty(),
            "{settings}: {:?}",
            said(&composed)
        );
        composed.scene.encoding().path_data.clone()
    };
    for (without, with) in [
        ("", "rScale: linear\n"),
        ("rScale: symlog\n", "rScale: symlog\nrConstant: 20\n"),
        ("rScale: pow\n", "rScale: pow\nrExponent: 3\n"),
        ("rDomain: [2, 31]\n", "rDomain: [2, 31]\nrZero: true\n"),
        ("rDomain: [0, 31]\n", "rDomain: [0, 31]\nrNice: true\n"),
        ("rDomain: [0, 9]\n", "rDomain: [0, 9]\nrClamp: true\n"),
        // Without a range the radii follow the values, whatever the ends.
        (
            "rDomain: [0, 31]\nrRange: [0, 4]\n",
            "rDomain: [0, 31]\nrRange: [0, 4]\nrPercent: true\n",
        ),
        (
            "rScale: log\nrNice: true\n",
            "rScale: log\nrNice: true\nrBase: 2\n",
        ),
    ] {
        assert_ne!(paths(without), paths(with), "{with}");
    }
}

/// `symbolScale: identity` draws the shapes a column names, in the legend as on
/// the chart.
#[test]
fn a_symbol_scale_named_identity_shows_each_name_as_its_shape() {
    let shapes = |settings: &str| {
        let composed = chart(SHAPED, settings);
        assert!(
            said(&composed).is_empty(),
            "{settings}: {:?}",
            said(&composed)
        );
        let LegendSpec::Symbols { entries } = &other(&composed, LegendChannel::Symbol).spec else {
            panic!("a list of shapes");
        };
        entries
            .iter()
            .map(|entry| (entry.label.clone(), entry.symbol))
            .collect::<Vec<_>>()
    };
    let named = shapes("symbolScale: identity\n");
    assert_eq!(named.len(), 3, "{named:?}");
    for (label, symbol) in &named {
        assert_eq!(Symbol::from_wire(label), Some(*symbol), "{label}");
    }
    assert_ne!(shapes(""), named);
    let dots = |settings: &str| {
        let composed = chart(SHAPED, settings);
        composed.scene.encoding().path_data.clone()
    };
    assert_ne!(
        dots(""),
        dots("symbolScale: identity\n"),
        "the dots are drawn as the shapes their rows name"
    );
}

/// A number a diverging or plain logarithm has no place for is passed over by
/// name, and the chart draws as it does without it.
#[test]
fn a_logarithm_names_the_numbers_it_has_no_place_for() {
    let below = "- { mark: dot, data: { from: t }, x: i, y: i, fill: { sql: '-m' } }\n\
                 - { legend: color }\n";
    for (items, without, written, key, because) in [
        (
            COLOURED,
            "colorScale: diverging-log\n",
            "colorPivot: 0\n",
            "colorPivot",
            "at or below zero on a `log` scale",
        ),
        (
            COLOURED,
            "colorScale: diverging-log\ncolorPivot: 5\n",
            "colorDomain: [0, 100]\n",
            "colorDomain",
            "reaching zero or below on a `log` scale",
        ),
        (
            COLOURED,
            "colorScale: log\n",
            "colorDomain: [-1, 100]\n",
            "colorDomain",
            "reaching zero or below on a `log` scale",
        ),
        (
            SIZED,
            "rScale: log\n",
            "rDomain: [0, 31]\n",
            "rDomain",
            "reaching zero or below on a `log` scale",
        ),
        (
            FADED,
            "opacityDomain: [0, 31]\n",
            "opacityScale: log\n",
            "opacityScale",
            "as `log` over a domain reaching zero or below",
        ),
        (
            below,
            "",
            "colorScale: diverging-log\n",
            "colorScale",
            "as a logarithm of a column with no value above zero",
        ),
        (
            below,
            "",
            "colorScale: log\n",
            "colorScale",
            "as a logarithm of a column with no value above zero",
        ),
    ] {
        let (plain, set) = (
            chart(items, without),
            chart(items, &format!("{without}{written}")),
        );
        let lines = said(&set);
        assert!(
            lines.len() == 1
                && lines[0].contains(&format!("`{key}` setting has no effect"))
                && lines[0].contains(because),
            "{without}{written}: {lines:?}"
        );
        if items != below {
            assert!(said(&plain).is_empty(), "{without}: {:?}", said(&plain));
            assert_eq!(inks(&plain), inks(&set), "{without}{written}");
            assert_eq!(
                plain.scene.encoding().path_data,
                set.scene.encoding().path_data,
                "{without}{written}"
            );
        }
    }
    // One the logarithm has a place for is drawn, one a second scale takes acts,
    // and bars that draw no ramp hold values above zero all the same.
    let outlined =
        "- { mark: dot, data: { from: t }, x: i, y: i, fill: m, stroke: m, strokeWidth: 3 }\n";
    let bars = "- { mark: barY, data: { from: t }, x: k, y: i, fill: m }\n";
    for (items, settings) in [
        (COLOURED, "colorScale: diverging-log\ncolorPivot: 5\n"),
        (
            COLOURED,
            "colorScale: diverging-log\ncolorDomain: [1, 100]\n",
        ),
        (outlined, "colorScale: log\ncolorDomain: [0, 100]\n"),
        (
            outlined,
            "colorScale: log\ncolorDomain: [0, 100]\ncolorNice: true\n",
        ),
        (bars, "colorScale: log\n"),
    ] {
        let set = chart(items, settings);
        let lines = said(&set);
        assert!(
            lines.iter().all(|line| !line.contains("no effect")),
            "{items}{settings}: {lines:?}"
        );
    }
}

/// A setting nothing acts on is named, with what stands in its way.
#[test]
fn a_setting_that_cannot_act_is_named() {
    let plain = "- { mark: dot, data: { from: t }, x: i, y: i }\n";
    let named = "- { mark: dot, data: { from: t }, x: i, y: i, fill: k }\n- { legend: color }\n";
    let cells = "- { mark: cell, data: { from: t }, x: i, y: k, fill: m }\n- { legend: color }\n";
    let unkeyed = "- { mark: dot, data: { from: t }, x: i, y: i, fill: m }\n";
    for (items, settings, attribute, because) in [
        (plain, "colorNice: true\n", "colorNice", "no colour scale"),
        (
            named,
            "colorZero: true\n",
            "colorZero",
            "a colour scale of names",
        ),
        (
            cells,
            "colorNice: true\n",
            "colorNice",
            "the marks this chart draws",
        ),
        (COLOURED, "colorBase: 2\n", "colorBase", "not `log`"),
        (
            COLOURED,
            "colorConstant: 2\n",
            "colorConstant",
            "not `symlog`",
        ),
        (COLOURED, "colorExponent: 2\n", "colorExponent", "not `pow`"),
        (
            COLOURED,
            "colorSymmetric: true\n",
            "colorSymmetric",
            "not diverging",
        ),
        (
            COLOURED,
            "colorClamp: false\n",
            "colorClamp",
            "without a `colorRange`",
        ),
        (
            COLOURED,
            "colorInterpolate: lab\n",
            "colorInterpolate",
            "without a `colorRange`",
        ),
        (
            COLOURED,
            "colorScale: quantize\ncolorNice: true\n",
            "colorNice",
            "a colour scale in steps",
        ),
        (
            COLOURED,
            "colorScale: log\ncolorZero: true\n",
            "colorZero",
            "a `log` scale",
        ),
        (
            COLOURED,
            "colorScale: diverging-log\ncolorPivot: 5\ncolorBase: 2\n",
            "colorBase",
            "without a rounding setting",
        ),
        (
            named,
            "colorPercent: true\n",
            "colorPercent",
            "a colour scale of names",
        ),
        (
            unkeyed,
            "colorTickFormat: '.1f'\n",
            "colorTickFormat",
            "no legend",
        ),
        (
            plain,
            "opacityNice: true\n",
            "opacityNice",
            "no opacity column",
        ),
        (FADED, "opacityBase: 2\n", "opacityBase", "not `log`"),
        (
            FADED,
            "opacityClamp: false\n",
            "opacityClamp",
            "without an `opacityRange`",
        ),
        (plain, "rNice: true\n", "rNice", "no `r` column"),
        (SIZED, "rConstant: 2\n", "rConstant", "not `symlog`"),
        (
            SIZED,
            "rScale: identity\nrNice: true\n",
            "rNice",
            "its own radius",
        ),
        (
            plain,
            "symbolScale: identity\n",
            "symbolScale",
            "no `symbol` column",
        ),
        (
            SHAPED,
            "symbolScale: identity\nsymbolRange: [star]\n",
            "symbolRange",
            "names its shapes",
        ),
    ] {
        let lines = said(&chart(items, settings));
        assert!(
            lines.len() == 1
                && lines[0].contains(&format!("`{attribute}` setting has no effect"))
                && lines[0].contains(because),
            "{settings}: {lines:?}"
        );
    }
    let names = chart(named, "colorPercent: true\n");
    let title = &right_legends_of(&names.plots[0])[0].name;
    assert_eq!(
        title.as_deref(),
        Some("k"),
        "a list of names has no percent"
    );
    // An outline of numbers round names reads the domain in percent, and the
    // percent is idle with no number to read.
    let both = "- { mark: dot, data: { from: t }, x: i, y: i, fill: k, stroke: m }\n\
                - { legend: color }\n";
    for (settings, idle) in [
        ("colorPercent: true\ncolorDomain: [0, 900]\n", false),
        ("colorPercent: true\n", true),
        (
            "colorPercent: true\ncolorDomain: [square, star, circle]\n",
            true,
        ),
    ] {
        let lines = said(&chart(both, settings));
        let named = lines.iter().any(|line| line.contains("`colorPercent`"));
        assert_eq!(named, idle, "{settings}: {lines:?}");
    }
    // A value the setting does not take is named once, as refused.
    for settings in ["colorTickFormat: 7\n", "opacityLabel: 42\n"] {
        let lines = said(&chart(unkeyed, settings));
        assert_eq!(lines.len(), 1, "{settings}: {lines:?}");
        assert!(!lines[0].contains("has no effect"), "{lines:?}");
    }
    // What the scale does anyway is nothing to say.
    for settings in [
        "colorNice: false\n",
        "colorClamp: true\n",
        "colorZero: null\n",
    ] {
        let lines = said(&chart(COLOURED, settings));
        assert!(lines.is_empty(), "{settings}: {lines:?}");
    }
}

/// A choropleth keeps its own colours beside a list the plot writes, alone or
/// under labels, and says so of the settings that act on a list.
#[test]
fn a_choropleth_keeps_its_colours_beside_a_written_range() {
    let map = |items: &str, settings: &str| {
        let spec = format!(
            "data:\n  t:\n    - {{ geom: 'POLYGON((0 0, 1 0, 1 1, 0 0))', v: 1, k: a, x: 0.5, y: 0.4 }}\n    \
             - {{ geom: 'POLYGON((2 0, 3 0, 3 1, 2 0))', v: 9, k: b, x: 2.5, y: 0.4 }}\nplot:\n\
             - {{ mark: geo, data: {{ from: t }}, fill: v }}\n{items}\
             colorRange: [red, blue]\n{settings}"
        );
        compose_spec_str(&spec, None).expect("the map composes")
    };
    let labels = "- { mark: text, data: { from: t }, x: x, y: y, text: k }\n";
    for items in ["", labels] {
        let plain = map(items, "");
        for (settings, key) in [
            ("colorInterpolate: lab\n", "`colorInterpolate`"),
            ("colorClamp: false\n", "`colorClamp`"),
        ] {
            let set = map(items, settings);
            assert_eq!(inks(&plain), inks(&set), "{items}{settings}");
            let lines = said(&set);
            let named: Vec<_> = lines.iter().filter(|line| line.contains(key)).collect();
            assert_eq!(named.len(), 1, "{items}{settings}: {lines:?}");
            assert!(
                named[0].contains("the marks this chart draws"),
                "{items}{settings}: {named:?}"
            );
        }
        assert_eq!(said(&plain), said(&map(items, "colorClamp: true\n")));
    }
    // A line coloured by a number over the map takes the list, so the settings act.
    let line = "- { mark: line, data: { from: t }, x: x, y: y, stroke: v }\n";
    let strokes = |settings: &str| {
        let set = map(line, settings);
        let stroke = set.plots[0].scales.get(Channel::Stroke).cloned();
        let named = said(&set)
            .iter()
            .any(|note| note.contains("`colorInterpolate`") || note.contains("`colorClamp`"));
        (format!("{:?}", stroke.expect("a stroke scale")), named)
    };
    for scale in ["", "colorScale: quantile\n"] {
        let plain = strokes(scale);
        for settings in ["colorInterpolate: lab\n", "colorClamp: false\n"] {
            let (stroke, named) = strokes(&format!("{scale}{settings}"));
            assert_ne!(plain.0, stroke, "{scale}{settings}");
            assert!(!named, "{scale}{settings} acts on the line");
        }
    }
    // The map's own outline, coloured by a number, does not take it.
    let outlined = "- { mark: geo, data: { from: t }, fill: v, stroke: v }\n";
    let lines = said(&map(outlined, "colorInterpolate: lab\n"));
    assert!(
        lines.iter().any(|line| line.contains("`colorInterpolate`")
            && line.contains("the marks this chart draws")),
        "{lines:?}"
    );
    let lines = said(&map(outlined, "colorScale: log\ncolorDomain: [0, 100]\n"));
    assert!(
        lines
            .iter()
            .any(|line| line.contains("`colorDomain`") && line.contains("zero or below")),
        "{lines:?}"
    );
    // A list that names no colours is no list.
    let line = "- { mark: line, data: { from: t }, x: i, y: i, stroke: m }\n";
    for items in [COLOURED, line] {
        let lines = said(&chart(items, "colorRange: [1, 2]\ncolorInterpolate: lab\n"));
        assert!(
            lines.iter().any(|line| line.contains("`colorInterpolate`")
                && line.contains("without a `colorRange`")),
            "{items}: {lines:?}"
        );
    }
}

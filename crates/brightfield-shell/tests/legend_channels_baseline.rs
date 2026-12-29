//! **Committed baselines, in both themes, of the legends of the opacity and
//! symbol channels: a plot of dots with a colour legend, an opacity ramp and a
//! row for each shape stacked in the band at its right, and a page of plots
//! that hold no mark, each drawing a legend from the domain it sets.** The
//! structural half is the legend module's own unit tests, which hold what each
//! legend shows and that no block overlaps another; this file is the
//! photograph, and each test states the facts before it takes the picture, so
//! a reader of a red image can tell whether a legend or only the ink moved.
//!
//! Regenerate with: `UPDATE_SNAPSHOTS=1 cargo nextest run -p brightfield-shell
//! --test gpu --test-threads 1 legend_channels_baseline::`.

use crate::support::harness::capture_path as scratch;
use brightfield_shell::capture::capture_png;
use brightfield_shell::design::Mode;
use brightfield_shell::legend::{right_legends_of, LegendSpec};
use brightfield_shell::pipeline::{compose_spec_str_in, Composed};
use brightfield_shell::window::Boot;
use brightfield_spec::layout::Rect;
use brightfield_spec::vocab::LegendChannel;

/// The room left at the top of each page, in logical points, for the notice
/// the window raises over a chart's top right corner: the dots' `symbol` is
/// named and not drawn on the marks, and the window says so.
const CLEAR: u32 = 70;

/// Dots over three groups, the group on colour and on shape and a number on
/// opacity, with a legend for each channel.
fn dots() -> String {
    let mut rows = String::new();
    for (i, group) in ["Adelie", "Chinstrap", "Gentoo"].iter().enumerate() {
        for x in 0..6 {
            let y = (x * (i + 2)) % 7 + i;
            let weight = 10 * (x + i);
            rows.push_str(&format!(
                "    - {{ species: {group}, x: {x}, y: {y}, weight: {weight} }}\n"
            ));
        }
    }
    format!(
        "data:\n  t:\n{rows}vconcat:\n- vspace: {CLEAR}\n- plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    r: 5\n    fill: species\n    opacity: weight\n    symbol: species\n  - legend: color\n  - legend: opacity\n    label: Weight\n  - legend: symbol\n  width: 560\n  height: 420\n"
    )
}

/// Plots that hold a legend and no mark, each setting the domain its legend
/// shows, with a second legend beside each plot and for it.
const DOMAINS: &str = "\
params:
  names: [foo, bar, baz, bop, doh]
plotDefaults:
  margin: 0
  width: 0
  height: 20
vconcat:
- hconcat:
  - plot:
    - legend: color
      label: Color Swatch
    name: swatches
    colorDomain: $names
  - hspace: 35
  - legend: color
    for: swatches
    label: Color Swatch (External)
- hconcat:
  - plot:
    - legend: symbol
      label: Symbol Swatch
    name: shapes
    symbolDomain: $names
  - hspace: 35
  - legend: symbol
    for: shapes
    label: Symbol Swatch (External)
- hconcat:
  - plot:
    - legend: opacity
      label: Opacity Ramp
    name: opacity
    opacityDomain: [0, 100]
  - hspace: 35
  - legend: opacity
    for: opacity
- hconcat:
  - plot:
    - legend: color
      label: Linear Color Ramp
    name: ramp
    colorDomain: [0, 100]
  - hspace: 35
  - legend: color
    for: ramp
    tickSize: 6
    width: 300
- hconcat:
  - plot:
    - legend: color
      label: Quantize Color Ramp
    name: steps
    colorScale: quantize
    colorDomain: [0, 100]
  - hspace: 35
  - legend: color
    for: steps
    label: Quantize Color Ramp (External)
";

fn compose(source: &str, mode: Mode) -> Composed {
    compose_spec_str_in(source, None, Rect::zero(), mode)
        .unwrap_or_else(|e| panic!("the spec must compose: {e}\n{source}"))
}

fn photograph(name: &str, composed: Composed, mode: Mode) {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch(name);
    let (w, h) = capture_png(Boot::charts(composed), mode, 1.0, &out, Vec::new())
        .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, name);
}

fn three_at_the_right(name: &str, mode: Mode) {
    let composed = compose(&dots(), mode);
    // The facts the picture is of, before the picture.
    let legends = right_legends_of(&composed.plots[0]);
    let shown: Vec<(LegendChannel, Option<&str>)> = legends
        .iter()
        .map(|legend| (legend.channel, legend.name.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            (LegendChannel::Color, Some("species")),
            (LegendChannel::Opacity, Some("Weight")),
            (LegendChannel::Symbol, Some("species")),
        ]
    );
    assert!(matches!(legends[0].spec, LegendSpec::Categorical { .. }));
    assert!(matches!(
        legends[1].spec,
        LegendSpec::Sequential { min, max, .. } if min == 0.0 && max == 70.0
    ));
    assert_eq!(legends[2].spec.labels(), ["Adelie", "Chinstrap", "Gentoo"]);
    assert!(
        composed.plots[0].legend_right.is_some(),
        "the plot gave up no band"
    );
    photograph(name, composed, mode);
}

fn domains_alone(name: &str, mode: Mode) {
    let composed = compose(DOMAINS, mode);
    assert!(composed.plots.is_empty(), "a plot with no mark was placed");
    let shown: Vec<LegendChannel> = composed
        .page_legends
        .iter()
        .map(|page| page.legend.channel)
        .collect();
    use LegendChannel::{Color, Opacity, Symbol};
    assert_eq!(
        shown,
        [Color, Color, Symbol, Symbol, Opacity, Opacity, Color, Color, Color, Color]
    );
    assert!(matches!(
        composed.page_legends[8].legend.spec,
        LegendSpec::Steps { .. }
    ));
    photograph(name, composed, mode);
}

/// **A colour legend, an opacity ramp and a symbol legend at one plot's
/// right, in light.**
#[test]
fn three_legends_at_a_plots_right_light_baseline() {
    three_at_the_right("legend_channels_right_light", Mode::Light);
}

/// **The same chart in dark.**
#[test]
fn three_legends_at_a_plots_right_dark_baseline() {
    three_at_the_right("legend_channels_right_dark", Mode::Dark);
}

/// **Legends of plots that hold no mark, each from a domain alone, in light.**
#[test]
fn legends_from_domains_alone_light_baseline() {
    domains_alone("legend_channels_domains_light", Mode::Light);
}

/// **The same page in dark.**
#[test]
fn legends_from_domains_alone_dark_baseline() {
    domains_alone("legend_channels_domains_dark", Mode::Dark);
}

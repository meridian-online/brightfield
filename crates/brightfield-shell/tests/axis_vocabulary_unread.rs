//! **An axis attribute brightfield does not read is named in the warning
//! banner, with the plot that carries it, and the plot still draws.**
//!
//! A plot's attributes are an open bag, so `xTickRotate: 45` was carried and
//! dropped without a word: the analyst saw unrotated ticks and could not tell
//! a typing mistake from a gap in brightfield.
//!
//! Each arm composes a spec through the same load the window runs and reads
//! `Composed::diagnostics`, which is what the banner draws, one line per
//! diagnostic. "Draws" is read off the painted scene: a spec that sets the
//! unread key paints the same points as the spec without it, so the key is
//! neither drawn through nor allowed to stop the draw.

use crate::support::harness::said;
use brightfield_shell::pipeline::{Composed, LiveDashboard};

/// Three points on a 0 to 100 domain. `ATTRS` marks where the plot attributes
/// go; the template's own attributes are all ones brightfield reads or that are
/// no axis attribute, so it says nothing on its own.
const TEMPLATE: &str = r"
data:
  pts:
    - { a: 0,   b: 0 }
    - { a: 30,  b: 70 }
    - { a: 100, b: 100 }
plot:
  - mark: dot
    data: { from: pts }
    x: a
    y: b
name: rotated
width: 600
height: 300
xTicks: 2
ATTRS
";

/// Two plots stacked, so a line naming the wrong one is told apart. `TOP` and
/// `BOTTOM` mark each plot's attributes, `DEFAULTS` the `plotDefaults:` block.
const STACKED: &str = r"
data:
  pts:
    - { a: 0,   b: 0 }
    - { a: 100, b: 100 }
plotDefaults:
  height: 150
DEFAULTS
vconcat:
  - plot:
      - { mark: dot, data: { from: pts }, x: a, y: b }
    width: 600
TOP
  - plot:
      - { mark: dot, data: { from: pts }, x: a, y: b }
    width: 600
BOTTOM
";

fn compose_str(spec: &str) -> Composed {
    LiveDashboard::load_str(spec, None)
        .expect("the spec loads")
        .present()
        .expect("the spec composes")
}

fn compose(attrs: &str) -> Composed {
    compose_str(&TEMPLATE.replace("ATTRS", attrs))
}

fn stacked(defaults: &str, top: &str, bottom: &str) -> Composed {
    compose_str(
        &STACKED
            .replace("DEFAULTS", defaults)
            .replace("TOP", top)
            .replace("BOTTOM", bottom),
    )
}

/// Every coordinate pair the scene's path stream holds, in draw order.
/// `Encoding::path_data` is a flat run of `f32` bits, two words per point.
fn points(composed: &Composed) -> Vec<(f64, f64)> {
    composed
        .scene
        .encoding()
        .path_data
        .chunks_exact(2)
        .map(|pair| {
            (
                f64::from(f32::from_bits(pair[0])),
                f64::from(f32::from_bits(pair[1])),
            )
        })
        .collect()
}

/// **`xTickRotate: 45` turns the tick labels and the banner says nothing, and
/// `fxTickRotate: 45` draws the chart as it was and is named with the plot that
/// carries it, by its `name:`.**
#[test]
fn a_tick_rotation_is_drawn_on_x_and_named_on_a_facet_axis() {
    let unset = compose("");
    assert!(
        said(&unset).is_empty(),
        "the template says nothing; got {:?}",
        said(&unset)
    );
    assert!(!points(&unset).is_empty(), "the template paints");

    let turned = compose("xTickRotate: 45");
    let runs = |composed: &Composed| -> Vec<String> {
        let runs = &composed.scene.encoding().resources.glyph_runs;
        runs.iter().map(|r| format!("{:?}", r.transform)).collect()
    };
    assert_ne!(runs(&turned), runs(&unset), "the labels turn");
    assert!(said(&turned).is_empty(), "{:?}", said(&turned));

    let rotated = compose("fxTickRotate: 45");
    assert_eq!(
        points(&rotated),
        points(&unset),
        "the plot draws as it does without the key"
    );
    let lines = said(&rotated);
    assert_eq!(lines.len(), 1, "one line for one unread key; got {lines:?}");
    assert_eq!(
        lines[0],
        "rotated: The axis setting `fxTickRotate` is not supported yet, so Brightfield drew this \
         chart without it."
    );
}

/// **A facet axis's attribute draws, and the banner names it and its plot: the
/// schema declares `fxLabel` and `fyTickFormat`, and no resolver reads either.
/// A `null` is named as an `x` or `y` name set to `null` is, and a name that
/// starts as a facet axis's does and is not in the schema says nothing.**
#[test]
fn a_facet_axis_attribute_draws_and_the_banner_names_it_and_its_plot() {
    let unset = compose("");
    for attrs in ["fxLabel: Region", "fyTickFormat: '%b'", "fxLabel: null"] {
        let key = attrs.split(':').next().expect("a key");
        let asked = compose(attrs);
        assert_eq!(
            points(&asked),
            points(&unset),
            "`{attrs}`: the plot draws as it does without the key"
        );
        let lines = said(&asked);
        assert_eq!(lines.len(), 1, "one line for `{attrs}`; got {lines:?}");
        assert!(
            lines[0].contains(&format!("`{key}`")) && lines[0].starts_with("rotated: "),
            "the line names the key and the plot; got {:?}",
            lines[0]
        );
    }
    let lines = said(&compose("yAxis: null"));
    assert!(lines.is_empty(), "`yAxis: null` is read; got {lines:?}");
    let lines = said(&compose("fxFlavour: 1\nfxyDomain: Fixed"));
    assert!(
        lines.is_empty(),
        "a name the schema does not declare says nothing; got {lines:?}"
    );
}

/// **A bare axis attribute draws, and the banner names it and its plot: the
/// schema declares `facetGrid` and `facetLabel`, a rule counting a name by an
/// `x` or `y` and a capital letter leaves them out, and the layout resolvers
/// read both as they read an unset plot
/// (`the_read_list_is_what_the_layout_resolvers_read`).** `axis` and
/// `xyDomain: Fixed`, bare names too, are read and say nothing.
#[test]
fn a_bare_axis_attribute_draws_and_the_banner_names_it_and_its_plot() {
    let unset = compose("");
    for attrs in ["axis: both", "axis: null", "xyDomain: Fixed"] {
        let lines = said(&compose(attrs));
        assert!(lines.is_empty(), "`{attrs}` is read; got {lines:?}");
    }
    for attrs in ["facetGrid: true", "facetLabel: Region"] {
        let key = attrs.split(':').next().expect("a key");
        let asked = compose(attrs);
        assert_eq!(
            points(&asked),
            points(&unset),
            "`{attrs}`: the plot draws as it does without the key"
        );
        let lines = said(&asked);
        assert_eq!(lines.len(), 1, "one line for `{attrs}`; got {lines:?}");
        assert!(
            lines[0].contains(&format!("`{key}`"))
                && lines[0].starts_with("rotated: ")
                && lines[0].contains("is not supported yet"),
            "the line names the key and the plot; got {:?}",
            lines[0]
        );
    }
    let lines = said(&compose("xyDomains: Fixed\naxes: both"));
    assert!(
        lines.is_empty(),
        "a name the schema does not declare says nothing; got {lines:?}"
    );
}

/// **The line names the plot that sets the key and not its neighbour.**
#[test]
fn the_banner_names_the_plot_that_carries_it_not_its_neighbour() {
    for (top, bottom, carrier, other) in [
        ("    fxTickRotate: 45", "", "Chart 1: ", "Chart 2"),
        ("", "    fxTickRotate: 45", "Chart 2: ", "Chart 1"),
    ] {
        let lines = said(&stacked("", top, bottom));
        assert!(
            lines.len() == 1 && lines[0].starts_with(carrier) && !lines[0].contains(other),
            "the line names {carrier} and not {other}; got {lines:?}"
        );
    }
}

/// **A key under `plotDefaults:` is named once, there, and not again at each
/// plot that inherits it; a plot that sets it too is named for its own.**
#[test]
fn a_plot_defaults_key_is_named_once_where_it_is_written() {
    let lines = said(&stacked("  fyAxis: right", "", ""));
    assert!(
        lines.len() == 1
            && lines[0].contains("under `plotDefaults:`")
            && lines[0].contains("`fyAxis`"),
        "one line, naming `plotDefaults:` and the key; got {lines:?}"
    );
    assert!(
        !lines[0].contains("vconcat[") && !lines[0].contains("Chart "),
        "no plot is named for an inherited key: {lines:?}"
    );

    let lines = said(&stacked("  fyAxis: right", "", "    fyAxis: left"));
    assert_eq!(
        lines.len(),
        2,
        "the default and the plot's own; got {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("under `plotDefaults:`")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Chart 2: ") && !l.contains("plotDefaults")),
        "{lines:?}"
    );
}

/// **An axis attribute brightfield reads says nothing.**
#[test]
fn an_axis_attribute_brightfield_reads_says_nothing() {
    for asked in [
        "xLabel: Width",
        "yLabel: null",
        "xGrid: false",
        "grid: true",
        "yTicks: 4",
        "xTickFormat: '.1f'",
        "xReverse: true",
        "yZero: true",
        "xNice: false",
        "xDomain: Fixed",
        "yScale: linear",
        "xInset: 4",
        "yInsetTop: 4",
        "yScale: sqrt",
        "yClamp: true",
        "xRange: [60, 300]",
    ] {
        let lines = said(&compose(asked));
        assert!(
            lines.is_empty(),
            "`{asked}` is read and draws in silence; got {lines:?}"
        );
    }
}

/// **A scale brightfield does not draw is named in the banner with its key, its
/// word and the plot that carries it, and the plot draws linear; a scale it
/// draws raises none.**
///
/// `yScale: identity` was read as linear in silence, so an analyst saw a picture
/// that differed from their file and nothing said so. "Draws linear" is read off
/// the painted scene: the plot paints the same points as the plot without the
/// key.
#[test]
fn a_scale_brightfield_does_not_draw_is_named_and_the_plot_draws_linear() {
    let unset = compose("");
    for (attrs, key, word) in [
        ("yScale: identity", "yScale", "identity"),
        ("xScale: utc", "xScale", "utc"),
    ] {
        let asked = compose(attrs);
        assert_eq!(
            points(&asked),
            points(&unset),
            "`{attrs}`: the plot draws linear, as it does without the key"
        );
        let lines = said(&asked);
        assert_eq!(lines.len(), 1, "one line for one scale; got {lines:?}");
        assert!(
            lines[0].contains(&format!("`{key}: {word}`"))
                && lines[0].contains("linear")
                && lines[0].starts_with("rotated: "),
            "the line names the key, the word, linear and the plot; got {:?}",
            lines[0]
        );
    }

    // The y axis alone: the template's `xTicks` already draws its own line on a
    // non-linear x axis, which is no scale's.
    for asked in ["yScale: log", "yScale: symlog", "yScale: linear"] {
        let lines = said(&compose(asked));
        assert!(
            lines.is_empty(),
            "`{asked}` is a scale brightfield draws and raises nothing; got {lines:?}"
        );
    }
}

//! **An axis instruction that changes nothing on the axis it meets is named in
//! the warning banner, with the plot that carries it and the kind of axis, and
//! the plot draws as it does without the key.**
//!
//! These instructions are read and then dropped by the axis they land on:
//!
//! - `xZero`, `xNice`, `yZero`, `yNice` move the ends of a linear axis and no
//!   other: a time, band, log or symlog axis ends where its data and its marks
//!   put it.
//! - `xTicks`, `yTicks` set the count a linear or a time axis steps toward. A
//!   band has a tick per category and a log or symlog axis a tick per decade.
//! - `xReverse`, `yReverse` turn an axis, but not on a plot with a map
//!   projection, whose x and y are the projection's planar units.
//! - `xBase`, `xConstant`, `xExponent`, `xClamp`, `xPercent` and the padding and
//!   align keys each tune one kind of axis and no other.
//! - On that same plot no axis is drawn, so `xTicks`, `xTickFormat` and `xGrid`
//!   have no frame to act on, and `xZero` and `xNice` would move the map's
//!   extent: each is named and the map draws as it does without the key.
//!
//! Which axis a key meets is known once the data has typed it, not at parse time, so each arm
//! composes a spec through the same load the window runs and reads
//! `Composed::diagnostics`, which is what the banner draws. "Draws as it does
//! without the key" is read off the painted scene: the spec that sets the key
//! paints the same paths as the spec without it.

use crate::support::harness::said;
use brightfield_shell::pipeline::{compose_spec, Composed, LiveDashboard};
use brightfield_shell::starts::{self, Opened};

/// What the load said that this card is about: a line that says the instruction
/// changes nothing where it lands.
const INERT: &str = "has no effect";

/// Eleven rows with one column of each kind a positional axis is typed from.
/// `X` and `Y` mark which columns the plot's dots take, `ATTRS` where the plot
/// attributes go.
const TEMPLATE: &str = r#"
data:
  d:
    query: "SELECT i + 1 AS n, TIMESTAMP '2024-03-01 14:00:00' + to_minutes(CAST(i AS INTEGER)) AS at, DATE '2024-03-01' + CAST(i AS INTEGER) AS day, 'g' || CAST(i AS VARCHAR) AS name, CAST(2000 + i AS VARCHAR) AS year, -120.0 + i AS lon, 30.0 + i AS lat FROM range(11) t(i)"
plot:
  - mark: dot
    data: { from: d }
    x: X
    y: Y
name: probe
width: 600
height: 300
ATTRS
"#;

/// Two plots stacked, so a line naming the wrong one is told apart. `TOP` and
/// `BOTTOM` mark each plot's attributes, `DEFAULTS` the `plotDefaults:` block.
const STACKED: &str = r#"
data:
  d:
    query: "SELECT i + 1 AS n, 'g' || CAST(i AS VARCHAR) AS name FROM range(5) t(i)"
plotDefaults:
  height: 150
DEFAULTS
vconcat:
  - plot:
      - { mark: dot, data: { from: d }, x: name, y: n }
    width: 600
TOP
  - plot:
      - { mark: dot, data: { from: d }, x: name, y: n }
    width: 600
BOTTOM
"#;

fn compose_str(spec: &str) -> Composed {
    LiveDashboard::load_str(spec, None)
        .expect("the spec loads")
        .present()
        .expect("the spec composes")
}

fn compose(x: &str, y: &str, attrs: &str) -> Composed {
    compose_str(
        &TEMPLATE
            .replace("    x: X", &format!("    x: {x}"))
            .replace("    y: Y", &format!("    y: {y}"))
            .replace("ATTRS", attrs),
    )
}

fn stacked(defaults: &str, top: &str, bottom: &str) -> Composed {
    compose_str(
        &STACKED
            .replace("DEFAULTS", defaults)
            .replace("TOP", top)
            .replace("BOTTOM", bottom),
    )
}

/// The lines that say an instruction changes nothing where it lands.
fn inert(composed: &Composed) -> Vec<String> {
    said(composed)
        .into_iter()
        .filter(|line| line.contains(INERT))
        .collect()
}

/// Every coordinate pair the scene's path stream holds, in draw order: the dots,
/// the axis lines, the ticks and the gridlines. `Encoding::path_data` is a flat
/// run of `f32` bits, two words per point.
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

/// Compose `x` against `y` under `axes` with and without `key`, and hold what the
/// banner and the scene say: the spec without the key is silent, the spec with it
/// draws as that one does, and one line names the key, the plot and the axis.
fn assert_named(x: &str, y: &str, axes: &str, key: &str, axis: &str) {
    let name = key.split(':').next().expect("a key").trim();
    let unset = compose(x, y, axes);
    assert!(
        said(&unset).is_empty(),
        "x `{x}`, y `{y}`, `{axes}`: the plot without `{name}` says nothing; got {:?}",
        said(&unset)
    );
    assert!(!points(&unset).is_empty(), "the plot paints");

    let asked = compose(x, y, &format!("{axes}{key}\n"));
    assert_eq!(
        points(&asked),
        points(&unset),
        "x `{x}`, y `{y}`, `{axes}`: `{key}` changes what is painted"
    );
    let lines = said(&asked);
    assert_eq!(lines.len(), 1, "`{key}` on {axis}: {lines:?}");
    assert!(
        lines[0].contains(&format!("`{name}`"))
            && lines[0].starts_with("probe: ")
            && lines[0].contains(&format!("a {axis} axis")),
        "the line names the key, the plot and the axis; got {:?}",
        lines[0]
    );
}

/// Compose `x` against `y` under `axes` with `key` set, and hold that the banner
/// says nothing about it.
fn assert_silent(x: &str, y: &str, axes: &str, key: &str) {
    let lines = said(&compose(x, y, &format!("{axes}{key}\n")));
    assert!(
        lines.is_empty(),
        "x `{x}`, y `{y}`, `{axes}`: `{key}` lands where it acts and says nothing; got {lines:?}"
    );
}

// ---------------------------------------------------------------------------
// The ends of an axis that is not linear
// ---------------------------------------------------------------------------

/// **`yNice` and `yZero` on a log, a symlog, a date or a category axis draw as
/// they do without the key, and the banner names the key, the plot and which
/// kind of axis it was. The x keys are the same on the x axis.**
#[test]
fn an_ends_instruction_on_an_axis_that_is_not_linear_is_named_and_the_plot_draws_without_it() {
    for (x, y, axes, key, axis) in [
        ("n", "n", "yScale: log\n", "yNice: true", "log"),
        ("n", "n", "yScale: log\n", "yZero: true", "log"),
        ("n", "n", "yScale: symlog\n", "yZero: true", "symlog"),
        ("n", "n", "xScale: log\n", "xNice: true", "log"),
        ("n", "at", "", "yNice: true", "date"),
        ("n", "at", "", "yZero: true", "date"),
        ("at", "n", "", "xNice: true", "date"),
        ("at", "n", "", "xZero: true", "date"),
        ("n", "day", "", "yZero: true", "date"),
        ("day", "n", "", "xZero: true", "date"),
        ("name", "n", "", "xNice: true", "category"),
        ("n", "name", "", "yZero: true", "category"),
        ("year", "n", "", "xNice: true", "category"),
    ] {
        assert_named(x, y, axes, key, axis);
    }
}

/// **On a linear axis the same keys say nothing, and a key set to `false` says
/// nothing on any axis.**
#[test]
fn an_ends_instruction_on_a_linear_axis_or_set_to_false_says_nothing() {
    for key in ["xNice: true", "xZero: true", "yNice: true", "yZero: true"] {
        assert_silent("n", "n", "", key);
    }
    for (x, y, axes, key) in [
        ("n", "n", "yScale: log\n", "yNice: false"),
        ("n", "n", "yScale: symlog\n", "yZero: false"),
        ("at", "n", "", "xNice: false"),
        ("day", "n", "", "xZero: false"),
        ("name", "n", "", "xNice: false"),
    ] {
        assert_silent(x, y, axes, key);
    }
}

// ---------------------------------------------------------------------------
// A tick count on an axis that takes none
// ---------------------------------------------------------------------------

/// **`xTicks: 4` on a band, log or symlog axis draws as it does without the
/// key, and the banner names it as the ends are named. `yTicks` is the same on
/// the y axis.**
#[test]
fn a_tick_count_on_an_axis_that_takes_none_is_named_and_the_plot_draws_without_it() {
    for (x, y, axes, key, axis) in [
        ("name", "n", "", "xTicks: 4", "category"),
        // Text that spells whole numbers takes a number format, but it is still
        // a band, so a count is named against a category axis.
        ("year", "n", "", "xTicks: 4", "category"),
        ("n", "n", "xScale: log\n", "xTicks: 4", "log"),
        ("n", "n", "xScale: symlog\n", "xTicks: 4", "symlog"),
        ("n", "name", "", "yTicks: 4", "category"),
        ("n", "n", "yScale: log\n", "yTicks: 4", "log"),
    ] {
        assert_named(x, y, axes, key, axis);
    }

    // A bar over a DATE column keeps a band of days, so `xTicks` is inert
    // there and names a date axis.
    let bar_spec = TEMPLATE
        .replace("  - mark: dot\n", "  - mark: barY\n")
        .replace("    x: X", "    x: day")
        .replace("    y: Y", "    y: n");
    let unset = compose_str(&bar_spec.replace("ATTRS", ""));
    assert!(said(&unset).is_empty(), "{:?}", said(&unset));
    let asked = compose_str(&bar_spec.replace("ATTRS", "xTicks: 4\n"));
    assert_eq!(points(&asked), points(&unset));
    let lines = said(&asked);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("`xTicks`")
            && lines[0].starts_with("probe: ")
            && lines[0].contains("a date axis"),
        "{:?}",
        lines[0]
    );
}

/// **On a linear or a time axis the same keys say nothing, and a count that is
/// no count is named for that and not also for landing on the wrong axis.**
#[test]
fn a_tick_count_on_an_axis_that_takes_one_says_nothing() {
    for (x, y, key) in [
        ("n", "n", "xTicks: 4"),
        ("n", "n", "yTicks: 4"),
        ("at", "n", "xTicks: 4"),
        ("n", "at", "yTicks: 4"),
        ("day", "n", "xTicks: 4"),
        ("n", "day", "yTicks: 4"),
    ] {
        assert_silent(x, y, "", key);
    }

    let lines = said(&compose("name", "n", "xTicks: 0\n"));
    assert_eq!(lines.len(), 1, "one line for a count of zero: {lines:?}");
    assert!(
        lines[0].contains("`xTicks`") && !lines[0].contains(INERT),
        "a count of zero is named as no count, not as a count the axis drops: {}",
        lines[0]
    );
}

// ---------------------------------------------------------------------------
// A scale setting on an axis of another kind
// ---------------------------------------------------------------------------

/// **A base off a log axis, a constant off a symlog one, an exponent off a power
/// one, a clamp or a percent on an axis of names, and the spacing of bands on an
/// axis with none draw as the plot does without the key, and are named.**
#[test]
fn a_scale_setting_on_an_axis_of_another_kind_is_named_and_the_plot_draws_without_it() {
    for (x, y, axes, key, axis) in [
        ("n", "n", "", "xBase: 2", "linear"),
        ("n", "n", "yScale: symlog\n", "yBase: 2", "symlog"),
        ("n", "n", "", "yConstant: 5", "linear"),
        ("n", "n", "xScale: log\n", "xConstant: 5", "log"),
        ("n", "n", "", "xExponent: 2", "linear"),
        ("n", "n", "yScale: sqrt\n", "yExponent: 2", "sqrt"),
        ("at", "n", "", "xPercent: true", "date"),
        ("name", "n", "", "xPercent: true", "category"),
        ("name", "n", "", "xClamp: true", "category"),
        ("name", "n", "", "xPaddingInner: 0.5", "point"),
        ("n", "n", "", "xPadding: 0.5", "linear"),
        ("n", "n", "", "yPaddingOuter: 0.5", "linear"),
        ("n", "n", "", "yAlign: 0", "linear"),
        ("n", "n", "", "padding: 0.5", "linear"),
        ("n", "n", "", "align: 0", "linear"),
    ] {
        assert_named(x, y, axes, key, axis);
    }
}

/// **The same settings say nothing on the axis each is for, nor when they ask
/// for nothing.**
#[test]
fn a_scale_setting_on_its_own_axis_says_nothing() {
    for (x, y, axes, key) in [
        ("n", "n", "xScale: log\n", "xBase: 2"),
        ("n", "n", "xScale: symlog\n", "xConstant: 5"),
        ("n", "n", "xScale: pow\n", "xExponent: 2"),
        ("n", "n", "", "xRange: [60, 400]"),
        ("n", "n", "", "yRound: true"),
        ("n", "n", "", "xClamp: true"),
        ("n", "n", "", "xPercent: true"),
        ("name", "n", "", "xPadding: 1"),
        ("name", "n", "", "xRound: true"),
        ("name", "n", "", "padding: 1"),
        ("name", "n", "", "align: 0"),
        ("name", "n", "", "xClamp: false"),
        ("name", "n", "", "xPercent: false"),
    ] {
        assert_silent(x, y, axes, key);
    }
}

/// **A plot's `padding` or `align` on two axes of numbers is named by its own
/// key alone, an axis that writes that key as null or as a word having asked for
/// nothing.**
#[test]
fn an_axis_key_that_asks_for_nothing_is_not_named_for_the_plots() {
    for (whole, own) in [("padding", "xPadding"), ("align", "yAlign")] {
        for value in ["null", "wide"] {
            let attrs = format!("{whole}: 0.4\n{own}: {value}\n");
            let lines = inert(&compose("n", "n", &attrs));
            assert_eq!(lines.len(), 1, "`{attrs}`: {lines:?}");
            assert!(lines[0].contains(&format!("`{whole}`")), "{lines:?}");
        }
        let both = inert(&compose("n", "n", &format!("{whole}: 0.4\n{own}: 0.2\n")));
        assert_eq!(both.len(), 2, "{both:?}");
    }
}

/// **A setting that places a plot's own axis is named where an `axisX` or
/// `axisY` mark draws that axis in its place, and acts where the plot writes a
/// side and so draws its own beside the mark.**
#[test]
fn a_setting_of_an_axis_a_mark_draws_is_named() {
    let marked = |attrs: &str| {
        let spec = TEMPLATE
            .replace("x: X", "x: n")
            .replace("y: Y", "y: lat\n  - mark: axisX\n  - mark: axisY")
            .replace("ATTRS", attrs);
        compose_str(&spec)
    };
    let plain = marked("");
    assert!(inert(&plain).is_empty(), "{:?}", inert(&plain));
    for key in [
        "xTickSize: 20",
        "yTickPadding: 9",
        "xTickRotate: 30",
        "yLine: true",
        "xLabelAnchor: right",
        "yLabelArrow: up",
        "xLabelOffset: 20",
    ] {
        let asked = marked(&format!("{key}\n"));
        let lines = inert(&asked);
        let name = key.split(':').next().expect("a key");
        assert_eq!(lines.len(), 1, "`{key}`: {lines:?}");
        assert!(
            lines[0].contains(&format!("`{name}`"))
                && lines[0].contains(&format!("axis{}", name[..1].to_uppercase())),
            "{lines:?}"
        );
        assert_eq!(points(&asked), points(&plain), "`{key}`");
    }
    let beside = marked("xAxis: top\nxTickSize: 20\n");
    assert!(inert(&beside).is_empty(), "{:?}", inert(&beside));
    assert_ne!(points(&beside), points(&marked("xAxis: top\n")));
}

/// **A setting Brightfield cannot use is named with what it needs, once.**
#[test]
fn a_scale_setting_of_the_wrong_kind_is_named_once() {
    for key in ["xBase: ten", "xRange: [1]", "yClamp: 3", "padding: wide"] {
        let lines = said(&compose("n", "n", &format!("{key}\n")));
        assert_eq!(lines.len(), 1, "`{key}`: {lines:?}");
        assert!(lines[0].contains("needs"), "`{key}`: {lines:?}");
    }
}

// ---------------------------------------------------------------------------
// A reversal on a plot with a map projection
// ---------------------------------------------------------------------------

/// **`xReverse: true` and `yReverse: true` on a plot with a map projection draw
/// as they do without the key, and the banner names each.**
#[test]
fn a_reversal_on_a_plot_with_a_projection_is_named_and_the_plot_draws_without_it() {
    let projected = "projectionType: equirectangular\n";
    let unset = compose("lon", "lat", projected);
    assert!(
        said(&unset).is_empty(),
        "the projected plot says nothing; got {:?}",
        said(&unset)
    );
    assert!(!points(&unset).is_empty(), "the projected plot paints");

    for key in ["xReverse", "yReverse"] {
        let asked = compose("lon", "lat", &format!("{projected}{key}: true\n"));
        assert_eq!(
            points(&asked),
            points(&unset),
            "`{key}` changes what a projected plot paints"
        );
        let lines = said(&asked);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains(&format!("`{key}`"))
                && lines[0].starts_with("probe: ")
                && lines[0].contains("has no effect on a map"),
            "the line names the key and the plot; got {:?}",
            lines[0]
        );
    }

    let both = compose(
        "lon",
        "lat",
        &format!("{projected}xReverse: true\nyReverse: true\n"),
    );
    assert_eq!(said(&both).len(), 2, "{:?}", said(&both));
}

/// **A reversal that lands where it acts says nothing: not on a plot with no
/// projection, and not when set to `false` on one with a projection.**
#[test]
fn a_reversal_that_lands_where_it_acts_says_nothing() {
    assert_silent("n", "n", "", "xReverse: true");
    assert_silent("n", "n", "", "yReverse: true");
    assert_silent(
        "lon",
        "lat",
        "projectionType: equirectangular\n",
        "xReverse: false",
    );
}

// ---------------------------------------------------------------------------
// A plot with a map projection — the keys that act on an axis it does not draw
// ---------------------------------------------------------------------------

/// The plot attribute that gives a plot a projection.
const PROJECTED: &str = "projectionType: equirectangular\n";

/// Each x and y axis key, beyond the reversal, with a value that asks for
/// something: a request to zero or round the ends, a count, a format, and a
/// switch that draws gridlines.
const PROJECTED_KEYS: [&str; 11] = [
    "xZero: true",
    "yZero: true",
    "xNice: true",
    "yNice: true",
    "xTicks: 4",
    "yTicks: 4",
    "xTickFormat: \",d\"",
    "yTickFormat: \".2s\"",
    "xGrid: true",
    "yGrid: true",
    "grid: true",
];

/// The settings of a plot's x and y scales, each asking for something.
const PROJECTED_SCALE_KEYS: [&str; 10] = [
    "xRange: [60, 400]",
    "yClamp: true",
    "xRound: true",
    "yPercent: true",
    "xBase: 2",
    "yConstant: 5",
    "xExponent: 2",
    "yPaddingInner: 0.5",
    "padding: 0.5",
    "align: 0",
];

/// **On a plot with a map projection a tick count, a number tick format, a
/// gridline switch and a request to zero or round the ends draw as the plot
/// draws without the key, and the banner names each as changing nothing there.**
///
/// A projected plot draws no axis, so the count, the format and the switch have
/// no frame to act on; `xZero` and `xNice` would have moved the map's extent,
/// and the painted path stream holds that the map stays where it is.
#[test]
fn a_projected_plots_axis_keys_are_named_and_the_map_draws_without_them() {
    let unset = compose("lon", "lat", PROJECTED);
    assert!(
        said(&unset).is_empty(),
        "the projected plot says nothing; got {:?}",
        said(&unset)
    );
    assert!(!points(&unset).is_empty(), "the projected plot paints");

    let keys = [&PROJECTED_KEYS[..], &PROJECTED_SCALE_KEYS].concat();
    for key in &keys {
        let name = key.split(':').next().expect("a key").trim();
        let asked = compose("lon", "lat", &format!("{PROJECTED}{key}\n"));
        assert_eq!(
            points(&asked),
            points(&unset),
            "`{key}` changes what a projected plot paints"
        );
        let lines = said(&asked);
        assert_eq!(lines.len(), 1, "`{key}`: {lines:?}");
        assert!(
            lines[0].contains(&format!("`{name}`"))
                && lines[0].starts_with("probe: ")
                && lines[0].contains("has no effect on a map"),
            "the line names the key and the plot; got {:?}",
            lines[0]
        );
    }

    let all = compose("lon", "lat", &format!("{PROJECTED}{}\n", keys.join("\n")));
    assert_eq!(
        points(&all),
        points(&unset),
        "every key at once changes what a projected plot paints"
    );
    assert_eq!(
        said(&all).len(),
        keys.len(),
        "one line for each key: {:?}",
        said(&all)
    );
}

/// **A date format on a plot with a map projection is named once, as changing
/// nothing there, and not also as a date format on a number axis.**
#[test]
fn a_date_format_on_a_projected_plot_is_named_once_and_as_no_axis_at_all() {
    let lines = said(&compose(
        "lon",
        "lat",
        &format!("{PROJECTED}xTickFormat: \"%Y\"\n"),
    ));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("`xTickFormat`")
            && lines[0].contains("has no effect on a map")
            && !lines[0].contains("number axis"),
        "the line says the key changes nothing on the map: {}",
        lines[0]
    );
}

/// **A switch set to `false` asks for nothing, so it says nothing on a plot with
/// a map projection, as `xReverse: false` does.**
#[test]
fn a_projected_plots_axis_switch_set_to_false_says_nothing() {
    for key in [
        "xZero: false",
        "yNice: false",
        "xGrid: false",
        "yGrid: false",
        "grid: false",
    ] {
        assert_silent("lon", "lat", PROJECTED, key);
    }
}

/// **The same keys on a plot with no projection draw as they do today: the
/// banner says nothing of them on a linear axis, and a request to zero or round
/// the ends still moves the axis.**
#[test]
fn the_same_keys_on_an_unprojected_plot_still_act() {
    for key in PROJECTED_KEYS {
        assert_silent("n", "n", "", key);
    }
    let unset = compose("n", "n", "");
    for key in ["xZero: true", "xNice: true", "yZero: true", "yNice: true"] {
        let asked = compose("n", "n", &format!("{key}\n"));
        assert_ne!(
            points(&asked),
            points(&unset),
            "`{key}` moves the ends of a plot with no projection"
        );
    }
}

// ---------------------------------------------------------------------------
// Which plot, and once
// ---------------------------------------------------------------------------

/// **The line names the plot that sets the key and not its neighbour.**
#[test]
fn the_banner_names_the_plot_that_carries_it_not_its_neighbour() {
    for (top, bottom, carrier, other) in [
        ("    xTicks: 4", "", "Chart 1: ", "Chart 2"),
        ("", "    xTicks: 4", "Chart 2: ", "Chart 1"),
    ] {
        let lines = inert(&stacked("", top, bottom));
        assert!(
            lines.len() == 1 && lines[0].starts_with(carrier) && !lines[0].contains(other),
            "the line names {carrier} and not {other}; got {lines:?}"
        );
    }
}

/// **A key under `plotDefaults:` reaches each plot that inherits it, and each
/// such plot is named for it.**
#[test]
fn a_plot_defaults_key_is_named_at_each_plot_that_inherits_it() {
    let lines = inert(&stacked("  xTicks: 4", "", ""));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines.iter().any(|l| l.starts_with("Chart 1: ")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("Chart 2: ")),
        "{lines:?}"
    );
}

/// A re-present rebuilds the composition, and the line must be said once, on
/// the first paint and on every repaint after it.
#[test]
fn a_repaint_says_it_once() {
    let spec = TEMPLATE
        .replace("    x: X", "    x: name")
        .replace("    y: Y", "    y: n")
        .replace("ATTRS", "xTicks: 4");
    let mut live = LiveDashboard::load_str(&spec, None).expect("the spec loads");
    let first = live.present().expect("composes");
    let second = live.present().expect("composes again");
    assert_eq!(inert(&first).len(), 1, "{:?}", said(&first));
    assert_eq!(said(&second), said(&first));
}

// ---------------------------------------------------------------------------
// What the starts and the examples say
// ---------------------------------------------------------------------------

/// **Each shipped start that opens without a network, and each example, raises
/// none of these warnings: none sets a key where it does nothing.** What a
/// start or an example says about anything else is another test's.
#[test]
fn the_shipped_starts_and_the_examples_raise_no_inert_instruction() {
    let mut composed = 0usize;
    for start in starts::STARTS
        .iter()
        .filter(|s| !s.remote && s.spec.is_some())
    {
        let Ok(Opened::Charts(opened)) = starts::load(start.id) else {
            continue;
        };
        composed += 1;
        let lines = inert(&opened.composed);
        assert!(
            lines.is_empty(),
            "the start `{}` raises {lines:?}",
            start.id
        );
    }
    assert!(
        composed > 0,
        "at least one start composes without a network"
    );

    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut examples = 0usize;
    for entry in std::fs::read_dir(&dir).expect("examples/ exists").flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "yaml") {
            continue;
        }
        let Ok(composed) = compose_spec(path.to_str().expect("utf-8 path")) else {
            continue;
        };
        examples += 1;
        let lines = inert(&composed);
        assert!(
            lines.is_empty(),
            "{} raises {lines:?}",
            path.file_name().unwrap().to_string_lossy()
        );
    }
    assert!(examples >= 15, "only {examples} examples composed");
}

/// **A dashboard generated from a data file raises none of these warnings.**
#[test]
fn a_generated_dashboard_raises_no_inert_instruction() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    let opened = brightfield_shell::data_file::open(path.to_str().expect("utf-8 path"))
        .expect("the file opens");
    let lines = inert(&opened.composed);
    assert!(lines.is_empty(), "{lines:?}");
    assert!(!points(&opened.composed).is_empty(), "the dashboard paints");
}

/// **Every setting that places an axis is named once on a map, which draws none,
/// and the map draws without it.**
#[test]
fn a_projected_plots_axis_placement_is_named_and_the_map_draws_without_it() {
    let map = compose("lon", "lat", PROJECTED);
    for key in [
        "xAxis: top",
        "axis: both",
        "yTickSize: 9",
        "xTickPadding: 9",
        "xTickRotate: 30",
        "yTickSpacing: 40",
        "xLine: true",
        "yLabelAnchor: top",
        "xLabelArrow: right",
        "xLabelOffset: 20",
        "xTicks: [-118, -112]",
    ] {
        let asked = compose("lon", "lat", &format!("{PROJECTED}{key}\n"));
        let lines = inert(&asked);
        let name = key.split(':').next().expect("a key");
        assert_eq!(lines.len(), 1, "`{key}`: {lines:?}");
        assert!(
            lines[0].contains(&format!("`{name}`")) && lines[0].contains("map"),
            "{lines:?}"
        );
        assert_eq!(points(&asked), points(&map), "`{key}`");
    }
    let hidden = compose(
        "lon",
        "lat",
        &format!("{PROJECTED}xAxis: null\naxis: null\n"),
    );
    assert!(inert(&hidden).is_empty(), "a map draws no axis already");
}

/// **A tick spacing is named on an axis of names and drawn on a number axis.**
#[test]
fn a_tick_spacing_is_named_where_the_ticks_follow_no_count() {
    assert_named("name", "n", "", "xTickSpacing: 40", "category");
    assert_silent("n", "n", "", "xTickSpacing: 200");
}

/// **An `aspectRatio` shapes a plot that writes no height, whole or split into
/// small charts, and is named where the plot writes one or its scales have no
/// lengths to compare.**
#[test]
fn an_aspect_ratio_shapes_the_frame_or_is_named() {
    // `n` runs from 1 to 11 and `lat` from 30 to 40.
    let free = |x: &str, attrs: &str| {
        let spec = TEMPLATE
            .replace("x: X", &format!("x: {x}"))
            .replace("y: Y", "y: lat")
            .replace("height: 300\n", "")
            .replace("ATTRS", attrs);
        compose_str(&spec)
    };
    let units = |composed: &Composed| {
        use brightfield_render::channel::Channel;
        let scales = &composed.plots[0].scales;
        let unit = |channel| {
            let scale = scales.get(channel).expect("a scale");
            (scale.map_f64(35.0) - scale.map_f64(34.0)).abs()
        };
        unit(Channel::X) / unit(Channel::Y)
    };
    let plain = free("n", "");
    for ratio in [0.5, 1.0, 3.0] {
        let shaped = free("n", &format!("aspectRatio: {ratio}\n"));
        assert!((units(&shaped) - ratio).abs() < 1e-6, "{}", units(&shaped));
        assert!(inert(&shaped).is_empty(), "{:?}", inert(&shaped));
        let (was, is) = (&plain.plots[0].layout, &shaped.plots[0].layout);
        assert!(is.width <= was.width && is.height <= was.height);
    }
    let split = TEMPLATE
        .replace("x: X", "x: n")
        .replace("y: Y", "y: lat\n    fx: { sql: \"n % 2\" }")
        .replace("height: 300\n", "")
        .replace("ATTRS", "aspectRatio: 2\n");
    assert!((units(&compose_str(&split)) - 2.0).abs() < 1e-6);

    let tall = compose("n", "lat", "aspectRatio: 1\n");
    assert_eq!(points(&tall), points(&compose("n", "lat", "")));
    assert!(inert(&tall)[0].contains("a chart that sets its height"));
    let symlog = free("n", "xScale: symlog\naspectRatio: 1\n");
    assert!(inert(&symlog)[0].contains("the scales this chart draws"));
    let sphere = compose("n", "lat", "clip: sphere\n");
    assert!(inert(&sphere)[0].contains("`clip`"), "{:?}", inert(&sphere));
}

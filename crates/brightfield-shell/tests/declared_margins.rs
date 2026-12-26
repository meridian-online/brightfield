//! **A spec's declared margins reach the layout its plot is drawn in.**
//!
//! `marginTop`, `marginRight`, `marginBottom`, `marginLeft` and the `margin`
//! shorthand were parsed and then dropped: the pipeline built a plot's margins
//! from `Margins::default()` grown by its titles, so a plot declaring
//! `marginLeft: 0` drew its data area where a plot declaring no margin drew it,
//! at the default left margin.
//!
//! Driven through [`compose_spec_str`], the real composition, and read off
//! [`PlotHandle::layout`] — the layout the plot's scales, axes and gesture
//! hit-testing are computed in. The plots suppress their axis titles
//! (`xLabel: null`, `yLabel: null`) wherever the question is where the
//! **declared** value lands, because a derived title grows the margin by a
//! band and this file would otherwise be asserting the band's size at the same
//! time; the one test that wants the growth asks for it by name.

use brightfield_render::title::{PLOT_TITLE_BAND, TITLE_BAND};
use brightfield_shell::data_file;
use brightfield_shell::pipeline::{compose_spec, compose_spec_str, Composed};
use brightfield_spec::MarkKind;

/// Observable Plot's defaults, which `Margins::default` is and which a plot
/// that declares no margin keeps.
const DEFAULT_TOP: f64 = 20.0;
const DEFAULT_RIGHT: f64 = 20.0;
const DEFAULT_BOTTOM: f64 = 30.0;
const DEFAULT_LEFT: f64 = 40.0;

/// One dot plot's YAML list item, with `attrs` as the plot's own attributes —
/// siblings of `plot:`, at the key's indent.
fn plot(attrs: &[&str]) -> String {
    let mut out = String::from(
        "  - plot:\n    - mark: dot\n      data: { from: t }\n      x: x\n      y: y\n    \
         width: 400\n    height: 300\n",
    );
    for attr in attrs {
        out.push_str("    ");
        out.push_str(attr);
        out.push('\n');
    }
    out
}

/// A spec of `plots` side by side over three inline rows.
fn spec(plots: &[String]) -> String {
    let mut out = String::from(
        "data:\n  t:\n    - { x: 1, y: 2 }\n    - { x: 2, y: 4 }\n    - { x: 3, y: 3 }\nhconcat:\n",
    );
    for p in plots {
        out.push_str(p);
    }
    out
}

/// The composition of `plots`, insisting every one of them was placed.
fn compose(plots: &[String]) -> Composed {
    let source = spec(plots);
    let composed = compose_spec_str(&source, None)
        .unwrap_or_else(|e| panic!("the spec composes: {e}\n{source}"));
    assert_eq!(
        composed.plots.len(),
        plots.len(),
        "every plot the spec declares is placed, or a test below is reading the wrong one"
    );
    composed
}

/// One plot's four margins, as `(top, right, bottom, left)`.
fn margins_of(composed: &Composed, index: usize) -> (f64, f64, f64, f64) {
    let m = composed.plots[index].layout.margins();
    (m.top, m.right, m.bottom, m.left)
}

/// The two title-suppressing attributes, so a margin is read without a title
/// band on top of it.
const NO_TITLES: [&str; 2] = ["xLabel: null", "yLabel: null"];

fn with_no_titles(extra: &[&str]) -> String {
    let mut attrs: Vec<&str> = NO_TITLES.to_vec();
    attrs.extend_from_slice(extra);
    plot(&attrs)
}

/// **The claim.** A spec declaring `marginLeft: 0` draws its data area at the
/// left edge of the plot, not at the default 40 px; the other three sides,
/// which it did not declare, keep their defaults.
///
/// The control is the same plot declaring nothing: it must land at the default,
/// or the first assertion is measuring a harness that draws at 0 whatever the
/// spec says.
#[test]
fn a_declared_margin_left_of_zero_starts_the_data_area_at_the_edge() {
    let declared = compose(&[with_no_titles(&["marginLeft: 0"])]);
    let control = compose(&[with_no_titles(&[])]);

    assert!(
        (declared.plots[0].layout.plot_x_start() - 0.0).abs() < f64::EPSILON,
        "marginLeft: 0 puts the data area at x = 0, and it starts at {}",
        declared.plots[0].layout.plot_x_start()
    );
    assert_eq!(
        margins_of(&declared, 0),
        (DEFAULT_TOP, DEFAULT_RIGHT, DEFAULT_BOTTOM, 0.0),
        "only the declared side moves"
    );
    assert!(
        (control.plots[0].layout.plot_x_start() - DEFAULT_LEFT).abs() < f64::EPSILON,
        "the plot declaring nothing starts at the default {DEFAULT_LEFT}, and it starts at {}",
        control.plots[0].layout.plot_x_start()
    );
}

/// Each key lands on its own side. Four different values, so a pair of sides
/// swapped on the way through cannot pass.
#[test]
fn each_declared_side_lands_on_its_own_edge() {
    let composed = compose(&[with_no_titles(&[
        "marginTop: 3",
        "marginRight: 5",
        "marginBottom: 7",
        "marginLeft: 9",
    ])]);
    assert_eq!(margins_of(&composed, 0), (3.0, 5.0, 7.0, 9.0));

    // The data area is what is left inside them.
    let l = composed.plots[0].layout;
    assert!((l.plot_x_start() - 9.0).abs() < f64::EPSILON);
    assert!((l.plot_x_end() - (l.width - 5.0)).abs() < f64::EPSILON);
    assert!((l.plot_y_start() - 3.0).abs() < f64::EPSILON);
    assert!((l.plot_y_end() - (l.height - 7.0)).abs() < f64::EPSILON);
}

/// The `margin` shorthand sets all four sides, and a side key beats it.
#[test]
fn the_margin_shorthand_sets_every_side_and_a_side_key_beats_it() {
    let composed = compose(&[with_no_titles(&["margin: 0", "marginBottom: 12"])]);
    assert_eq!(margins_of(&composed, 0), (0.0, 0.0, 12.0, 0.0));
}

/// **A declared margin is a floor, not a replacement.** An axis title still
/// needs its room, so each present title grows the declared side by one band:
/// the y title the left, the x title the bottom, the plot title the top. The
/// right margin has no title and does not grow.
#[test]
fn titles_grow_the_declared_margins_and_do_not_replace_them() {
    let composed = compose(&[plot(&[
        "xLabel: Depth",
        "yLabel: Reading",
        "title: A plot",
        "marginTop: 4",
        "marginRight: 6",
        "marginBottom: 8",
        "marginLeft: 10",
    ])]);
    assert_eq!(
        margins_of(&composed, 0),
        (
            4.0 + PLOT_TITLE_BAND,
            6.0,
            8.0 + TITLE_BAND,
            10.0 + TITLE_BAND
        )
    );
}

/// The reading is per plot: each plot takes the margins **it** declared, and a
/// plot that declares none keeps the defaults beside one that does.
#[test]
fn each_plot_takes_its_own_declared_margins() {
    let composed = compose(&[
        with_no_titles(&["marginLeft: 0"]),
        with_no_titles(&["marginLeft: 60"]),
        with_no_titles(&[]),
    ]);
    assert_eq!(margins_of(&composed, 0).3, 0.0);
    assert_eq!(margins_of(&composed, 1).3, 60.0);
    assert_eq!(margins_of(&composed, 2).3, DEFAULT_LEFT);
}

/// **The registry's one declared margin reaches its tile.** The ranked
/// category bars kind writes `marginLeft: 90` into the plot it emits, because
/// category names run along the y axis and the default margin is sized for tick
/// numbers (`ranked_bars.rs`). The dashboard generated over the four-shapes
/// fixture holds one such tile, and composed it is laid out at that margin grown by its
/// y title's band, where it used to be laid out at the default grown by the same
/// band and its category names had 50 px less room.
///
/// The tile beside it, a column histogram, declares no margin and is the
/// control: it stays at the default plus its band.
#[test]
fn the_ranked_bars_tile_is_laid_out_at_the_margin_its_kind_declares() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/dashboard_baseline.csv");
    let chosen = path.to_str().expect("utf-8 fixture path");
    let opened = data_file::open(chosen).unwrap_or_else(|e| panic!("open {chosen}: {e}"));
    // The window composes a generated dashboard's hero alone, so the tiles are
    // read off the spec it generated, composed whole as an authored one is.
    let spec = opened.spec_file.expect("the generated spec was written");
    let composed = compose_spec(spec.to_str().expect("utf-8 spec path"))
        .unwrap_or_else(|e| panic!("compose {}: {e}", spec.display()));
    let plots = &composed.plots;

    let bars: Vec<_> = plots
        .iter()
        .filter(|p| p.marks.contains(&MarkKind::BarX))
        .collect();
    assert_eq!(
        bars.len(),
        1,
        "the fixture's one categorical column draws one ranked-bars tile"
    );
    assert_eq!(
        bars[0].layout.margins().left,
        90.0 + TITLE_BAND,
        "the kind's declared marginLeft, grown by its y title"
    );

    let control: Vec<_> = plots
        .iter()
        .filter(|p| p.marks.contains(&MarkKind::BarY))
        .collect();
    assert!(
        !control.is_empty(),
        "a column tile beside the ranked bars to compare with"
    );
    for plot in control {
        assert_eq!(plot.layout.margins().left, DEFAULT_LEFT + TITLE_BAND);
    }
}

/// **Reflowing a multi-tile dashboard or an inset plot into a narrow viewport
/// keeps every tile's plot span, scale range, and x-axis ticks ordered and
/// inside the tile.**
#[test]
fn narrow_reflowed_tiles_keep_non_inverted_ranges_and_ticks_inside_their_tile() {
    use brightfield_render::axis::compute_ticks;
    use brightfield_render::channel::Channel;
    use brightfield_shell::pipeline::LiveDashboard;
    use brightfield_spec::layout::Rect;

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/site_readings_sample.csv");
    let chosen = path.to_str().expect("utf-8 fixture path");
    let opened = data_file::open(chosen).unwrap_or_else(|e| panic!("open {chosen}: {e}"));
    let spec_path = opened.spec_file.expect("the generated spec was written");
    let yaml = std::fs::read_to_string(&spec_path).expect("read generated spec");
    let parsed_spec =
        brightfield_spec::parse::parse_spec(&yaml, brightfield_spec::parse::Format::Yaml)
            .expect("generated spec parses")
            .spec;
    let mut live =
        LiveDashboard::load(parsed_spec, spec_path.parent()).expect("generated spec loads");

    for vw in [754.0, 704.0, 160.0, 120.0, 80.0, 45.0] {
        live.set_viewport(Rect::new(0.0, 0.0, vw, 400.0));
        let composed = live.present().expect("reflowed dashboard composes");
        assert!(
            !composed.plots.is_empty(),
            "viewport {vw}: expected composed plots"
        );
        for plot in &composed.plots {
            let l = plot.layout;
            assert!(
                l.width > 0.0,
                "viewport {vw} plot {}: expected positive tile width, got {}",
                plot.path,
                l.width
            );
            let (px0, px1) = (l.plot_x_start(), l.plot_x_end());
            let (rx0, rx1) = l.x_range();
            assert!(
                0.0 <= px0 && px0 < px1 && px1 <= l.width,
                "viewport {vw} plot {}: plot_x=({px0}, {px1}) outside [0, {}]",
                plot.path,
                l.width
            );
            assert!(
                px0 <= rx0 && rx0 < rx1 && rx1 <= px1,
                "viewport {vw} plot {}: x_range=({rx0}, {rx1}) inverted or outside plot_x=({px0}, {px1})",
                plot.path
            );
            if let Some(scale) = plot.scales.get(Channel::X) {
                for tick in compute_ticks(scale, 5) {
                    assert!(
                        0.0 <= tick.position && tick.position <= l.width,
                        "viewport {vw} plot {}: x tick {:?} at {} fell outside [0, {}]",
                        plot.path,
                        tick.label,
                        tick.position,
                        l.width
                    );
                }
            }
        }
    }

    // An authored plot with explicit xInset: 20 reflowed into an 80pt viewport
    // (where 20 + 20 = 40 exceeds the 36pt fitted plot width) keeps a positive,
    // non-inverted x_range inside its tile.
    let inset_spec = brightfield_spec::parse::parse_spec(
        &spec(&[plot(&["xInset: 20"])]),
        brightfield_spec::parse::Format::Yaml,
    )
    .expect("inset spec parses")
    .spec;
    let mut inset_live = LiveDashboard::load(inset_spec, None).expect("inset spec loads");
    inset_live.set_viewport(Rect::new(0.0, 0.0, 80.0, 200.0));
    let composed = inset_live.present().expect("inset spec composes");
    assert_eq!(composed.plots.len(), 1);
    let l = composed.plots[0].layout;
    let (rx0, rx1) = l.x_range();
    assert!(
        l.plot_x_start() <= rx0 && rx0 < rx1 && rx1 <= l.plot_x_end(),
        "narrow inset plot x_range=({rx0}, {rx1}) inverted or outside ({}, {})",
        l.plot_x_start(),
        l.plot_x_end()
    );
}

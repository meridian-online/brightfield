//! **A legend over a fill the transform produced names it by the transform.** A
//! hexbin's `fill: { count: }` and a raster with no fill colour by a count of
//! the points in each bin, and a heatmap by that count smoothed into a density;
//! no column of the author's holds either number, so the legend has no column to
//! name. It carries the word vgplot gives the same quantity instead: `count` for
//! a counting aggregate (`exprLabel` in `plot-renderer.js` strips `count(*)` to
//! `count`), and `density` for the grid a raster or a heatmap bins into
//! (`DENSITY` in `Grid2DMark.js`).
//!
//! A fill that is a column still names the column, which the average below holds
//! in place: an aggregate over a named column is that column's name, so a rule
//! that named every hexbin `count` goes red here.
//!
//! The legend is drawn through `legend::draw_right` (at the plot's right) and
//! `legend::draw_below` (under it) over a composed page, into a headless egui
//! context, and read back as the text it painted. The look of it, in both themes,
//! is `legend_transform_baseline.rs`.
//!
//! The specs carry their data inline, so the run needs no file beside it.

use crate::support::harness::compose;
use brightfield_shell::design::Mode;
use brightfield_shell::legend::{draw_below, draw_right, LegendSpec};
use brightfield_shell::pipeline::Composed;

/// The band's left edge in the headless context, and the raster's top.
const BAND_LEFT: f32 = 400.0;
const RASTER_TOP: f32 = 20.0;

/// Sixty rows in seven clusters, so some bins hold several points and the counts
/// differ from bin to bin, with a `z` column an aggregate can average.
fn data() -> String {
    let rows: String = (0..60)
        .map(|i| {
            let cluster = (i % 7) as f64;
            let x = cluster * 1.5 + ((i * 13) % 10) as f64 / 40.0;
            let y = (cluster * 2.0) % 9.0 + ((i * 7) % 10) as f64 / 40.0;
            format!("    - {{ x: {x}, y: {y}, z: {i} }}\n")
        })
        .collect();
    format!("data:\n  t:\n{rows}")
}

/// The mark `block` draws over the table `t`, indented `indent` spaces.
fn mark(block: &str, indent: usize) -> String {
    let pad = " ".repeat(indent);
    format!(
        "{pad}- mark: {block}\n{pad}  data: {{ from: t }}\n{pad}  x: x\n{pad}  y: y\n",
        block = block.replace('\n', &format!("\n{pad}  "))
    )
}

/// A page whose one plot draws `block`, with its colour legend at the right.
fn at_right(block: &str) -> String {
    format!(
        "{}plot:\n{}  - legend: color\nwidth: 420\nheight: 300\n",
        data(),
        mark(block, 2)
    )
}

/// A `vconcat` of a plot named `chart` drawing `block` and a colour legend `for`
/// it, which the layout puts under it.
fn below(block: &str) -> String {
    format!(
        "{}vconcat:\n  - plot:\n{}    name: chart\n    width: 420\n    height: 300\n  - legend: color\n    for: chart\n",
        data(),
        mark(block, 6)
    )
}

/// The text `paint` draws for `composed`, in paint order.
fn painted(composed: &Composed, paint: impl Fn(&mut egui::Ui, &Composed)) -> Vec<String> {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 700.0),
        )),
        ..Default::default()
    };
    let out = ctx.run_ui(raw, |ui| paint(ui, composed));
    out.shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            // The glyphs laid out, not `Galley::text`, which is the whole text
            // before any of it is cut short.
            egui::Shape::Text(t) => Some(t.galley.rows.iter().map(|r| r.row.text()).collect()),
            _ => None,
        })
        .collect()
}

/// The text of the legend at the plot's right, in paint order.
fn band_text(composed: &Composed) -> Vec<String> {
    painted(composed, |ui, composed| {
        let r = composed.plots[0]
            .legend_right
            .expect("the plot gave up a band for its legend");
        let origin = egui::pos2(BAND_LEFT - r.x as f32, RASTER_TOP - r.y as f32);
        draw_right(ui, origin, composed);
    })
}

/// The text of the legend under the plot, in paint order.
fn below_text(composed: &Composed) -> Vec<String> {
    painted(composed, |ui, composed| {
        draw_below(ui, egui::pos2(20.0, 20.0), composed, Mode::Light);
    })
}

/// The name a legend carries: the first text it paints, which is drawn over the
/// ramp. A legend that names nothing paints a number first.
fn name_of(text: &[String]) -> &str {
    text.first().map(String::as_str).unwrap_or_default()
}

/// A sequential legend is the one a count or a density is drawn with.
fn assert_ramp(composed: &Composed) {
    assert!(
        matches!(
            LegendSpec::of_plot(&composed.plots[0]),
            Some(LegendSpec::Sequential { .. })
        ),
        "the plot draws a sequential legend: {:?}",
        LegendSpec::of_plot(&composed.plots[0])
    );
}

const HEXBIN: &str = "hexbin\nfill: { count: }";
const RASTER: &str = "raster\nbins: 20";
const HEATMAP: &str = "heatmap\nbins: 20";

/// A hexbin coloured by its count names its legend `count`.
#[test]
fn a_hexbin_filled_by_its_count_names_its_legend_count() {
    let composed = compose(&at_right(HEXBIN));
    assert_ramp(&composed);
    assert_eq!(name_of(&band_text(&composed)), "count");
}

/// A raster with no fill colours by the count in each bin, and says so.
#[test]
fn a_raster_with_no_fill_names_its_legend_count() {
    let composed = compose(&at_right(RASTER));
    assert_ramp(&composed);
    assert_eq!(name_of(&band_text(&composed)), "count");
}

/// A heatmap's legend carries the word for a density, not a count.
#[test]
fn a_heatmap_names_its_legend_density() {
    let composed = compose(&at_right(HEATMAP));
    assert_ramp(&composed);
    assert_eq!(name_of(&band_text(&composed)), "density");
}

/// **Under the plot.** The legend that sits under its plot reads the same
/// name through its own drawing function, so it is held on its own.
#[test]
fn a_legend_under_the_plot_names_the_transform_too() {
    for (block, word) in [(HEXBIN, "count"), (RASTER, "count"), (HEATMAP, "density")] {
        let composed = compose(&below(block));
        assert_ramp(&composed);
        assert_eq!(
            name_of(&below_text(&composed)),
            word,
            "the legend under a {block:?} plot"
        );
    }
}

/// A fill that is a column keeps the column's name: a hexbin filled by
/// the average of `z` is named `z`, not `count` and not nothing.
#[test]
fn a_hexbin_filled_by_a_column_aggregate_still_names_the_column() {
    let composed = compose(&at_right("hexbin\nfill: { avg: z }"));
    assert_eq!(composed.plots[0].fill_column.as_deref(), Some("z"));
    assert_ramp(&composed);
    assert_eq!(name_of(&band_text(&composed)), "z");
}

/// A hexbin tile and a raster tile whose bin counts run from 4 to 10 (never
/// reaching zero) produce the exact same `LegendSpec::Sequential` ends and
/// stops as a dot tile over `[4, 7, 10]`, and a hexbin averaged over `[40, 65,
/// 90]` agrees with a dot over `[40, 65, 90]`.
#[test]
fn hexbin_and_raster_legends_start_at_the_lowest_drawn_value_like_a_dot() {
    // Three well-separated clusters holding 4, 7, and 10 points (and z values
    // 40, 65, and 90), so each cluster occupies its own bin in both hexbin and
    // raster.
    let mut rows = String::new();
    for (x, y, count, z) in [
        (0.0, 0.0, 4usize, 40.0),
        (50.0, 50.0, 7, 65.0),
        (100.0, 100.0, 10, 90.0),
    ] {
        for _ in 0..count {
            rows.push_str(&format!("    - {{ x: {x}, y: {y}, z: {z} }}\n"));
        }
    }
    let clustered = format!("data:\n  t:\n{rows}");

    let dot_counts = compose(
        "data:\n  t:\n    - { x: 0, y: 0, v: 4 }\n    - { x: 50, y: 50, v: 7 }\n    - { x: 100, y: 100, v: 10 }\n\
         plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: v\n  - legend: color\n\
         width: 420\nheight: 300\n",
    );
    let hex_counts = compose(&format!(
        "{clustered}plot:\n  - mark: hexbin\n    data: {{ from: t }}\n    x: x\n    y: y\n    fill: {{ count: }}\n    binWidth: 14\n  - legend: color\n\
         width: 420\nheight: 300\n"
    ));
    let raster_counts = compose(&format!(
        "{clustered}plot:\n  - mark: raster\n    data: {{ from: t }}\n    x: x\n    y: y\n    bins: 20\n  - legend: color\n\
         width: 420\nheight: 300\n"
    ));

    let dot_legend = LegendSpec::of_plot(&dot_counts.plots[0]).expect("dot legend");
    match &dot_legend {
        LegendSpec::Sequential { min, max, .. } => {
            assert_eq!((*min, *max), (4.0, 10.0), "dot legend runs [4, 10]");
        }
        other => panic!("expected sequential dot legend, got {other:?}"),
    }
    assert_eq!(
        LegendSpec::of_plot(&hex_counts.plots[0]),
        Some(dot_legend.clone()),
        "hexbin count legend must match dot legend over [4, 10]"
    );
    assert_eq!(
        LegendSpec::of_plot(&raster_counts.plots[0]),
        Some(dot_legend),
        "raster count legend must match dot legend over [4, 10]"
    );

    let dot_avg = compose(
        "data:\n  t:\n    - { x: 0, y: 0, z: 40 }\n    - { x: 50, y: 50, z: 65 }\n    - { x: 100, y: 100, z: 90 }\n\
         plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: z\n  - legend: color\n\
         width: 420\nheight: 300\n",
    );
    let hex_avg = compose(&format!(
        "{clustered}plot:\n  - mark: hexbin\n    data: {{ from: t }}\n    x: x\n    y: y\n    fill: {{ avg: z }}\n    binWidth: 14\n  - legend: color\n\
         width: 420\nheight: 300\n"
    ));
    let dot_avg_legend = LegendSpec::of_plot(&dot_avg.plots[0]).expect("dot avg legend");
    assert_eq!(
        LegendSpec::of_plot(&hex_avg.plots[0]),
        Some(dot_avg_legend),
        "hexbin avg legend must match dot legend over [40, 90]"
    );
}

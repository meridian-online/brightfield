//! Colour legend rendering — draws colour-to-value mapping swatches
//! with labels when a mark encodes a data column as fill colour.

use std::collections::BTreeSet;

use kurbo::{Affine, Rect};
use peniko::{Color, Fill};
use vello::Scene;

use crate::axis::format_number;
use crate::ink::ChartInk;
use crate::layout::ChartLayout;
use crate::scale::Scale;
use crate::text::{draw_text, measure_width, TextAnchor, LABEL_SIZE};

/// The legend panel's translucency — the historical 0.85, kept so the panel
/// stays legible over marks and grid.
///
/// The alpha stays here, with its reasoning; the surface it tints is the mode's
/// and lives on [`ChartInk::legend_panel`].
pub(crate) const PANEL_ALPHA: f32 = 0.85;

/// Swatch size in pixels.
const SWATCH_SIZE: f64 = 12.0;

/// Vertical spacing between legend entries.
const ENTRY_SPACING: f64 = 18.0;

/// Inset of the legend panel from the plot-area corner.
const LEGEND_INSET: f64 = 8.0;

/// Padding inside the legend panel.
const LEGEND_PADDING: f64 = 6.0;

/// Gap between a swatch and its label.
const LEGEND_LABEL_GAP: f64 = 4.0;

/// Gradient bar width in pixels (continuous legend).
const BAR_WIDTH: f64 = 14.0;

/// Gradient bar height in pixels (continuous legend).
const BAR_HEIGHT: f64 = 96.0;

/// Number of stacked quads sampling the ramp down the bar. Enough to read as a
/// smooth gradient without a gradient-brush dependency.
const BAR_SAMPLES: usize = 48;

/// The pixel size `(width, height)` a colour legend panel needs for the given
/// scale, or `None` for a non-colour / empty scale. Dispatches on the scale
/// kind: a categorical [`Scale::Colour`] sizes a swatch column, a continuous
/// [`Scale::Sequential`] sizes a gradient bar.
#[must_use]
pub fn colour_legend_size(colour_scale: &Scale) -> Option<(f64, f64)> {
    match colour_scale {
        Scale::Colour { .. } => swatch_legend_size(colour_scale),
        Scale::Sequential { .. }
        | Scale::Diverging { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_) => sequential_legend_size(colour_scale),
        Scale::Quantile { .. } => steps_legend_size(colour_scale),
        _ => None,
    }
}

/// The pixel size of the swatch column for a categorical [`Scale::Colour`].
fn swatch_legend_size(colour_scale: &Scale) -> Option<(f64, f64)> {
    let entries = colour_scale.colour_entries();
    if entries.is_empty() {
        return None;
    }
    let max_label = entries
        .iter()
        .map(|(label, _)| measure_width(label, LABEL_SIZE))
        .fold(0.0_f64, f64::max);
    let n = entries.len() as f64;
    let width = LEGEND_PADDING * 2.0 + SWATCH_SIZE + LEGEND_LABEL_GAP + max_label;
    let height = LEGEND_PADDING * 2.0 + (n - 1.0) * ENTRY_SPACING + SWATCH_SIZE;
    Some((width, height))
}

/// The clickable entry rects of a categorical swatch legend whose panel
/// top-left is at `(box_x, box_y)` — one rect per legend row, in the scale's
/// order ([`Scale::colour_entries`]). A row is not a category: past Harbour's
/// seventh hue one "Other" row stands for the rest. Row `i` sits at
/// `LEGEND_PADDING + i * ENTRY_SPACING` below the panel top, is `SWATCH_SIZE` tall, and spans the swatch plus the gap and
/// the label's measured extent, so clicking the category text also hits.
///
/// Pure geometry mirroring `render_swatch_legend_at`'s layout from the
/// same private constants, so the hit-boxes cannot drift from the drawing.
/// Empty for a non-`Colour` (or empty) scale.
#[must_use]
pub fn swatch_entry_rects(box_x: f64, box_y: f64, colour_scale: &Scale) -> Vec<Rect> {
    let legend_x = box_x + LEGEND_PADDING;
    let legend_y_start = box_y + LEGEND_PADDING;
    colour_scale
        .colour_entries()
        .into_iter()
        .enumerate()
        .map(|(i, (cat, _))| {
            let y = legend_y_start + i as f64 * ENTRY_SPACING;
            let label_w = measure_width(&cat, LABEL_SIZE);
            Rect::new(
                legend_x,
                y,
                legend_x + SWATCH_SIZE + LEGEND_LABEL_GAP + label_w,
                y + SWATCH_SIZE,
            )
        })
        .collect()
}

/// The pixel size `(width, height)` of the gradient bar for a continuous
/// [`Scale::Sequential`], sized to hold the bar plus its min/mid/max tick labels;
/// `None` for any other scale.
#[must_use]
pub fn sequential_legend_size(scale: &Scale) -> Option<(f64, f64)> {
    let (dmin, dmax) = match scale {
        Scale::Sequential {
            domain_min,
            domain_max,
            ..
        }
        | Scale::Diverging {
            domain_min,
            domain_max,
            ..
        }
        | Scale::LogSequential {
            domain_min,
            domain_max,
            ..
        } => (*domain_min, *domain_max),
        Scale::Ramp(ramp) => (ramp.curve.min, ramp.curve.max),
        _ => return None,
    };
    let max_label = ramp_labels(scale, dmin, dmax)
        .iter()
        .map(|(_, v)| measure_width(&format_number(*v), LABEL_SIZE))
        .fold(0.0_f64, f64::max);
    let width = LEGEND_PADDING * 2.0 + BAR_WIDTH + LEGEND_LABEL_GAP + max_label;
    let height = LEGEND_PADDING * 2.0 + BAR_HEIGHT;
    Some((width, height))
}

/// The labels beside a gradient bar, as `(fraction up the bar from its foot,
/// value)`, low first. A linear ramp names its two ends and its middle. A
/// logarithmic one names its two ends and each power of ten between them that
/// stands clear of both, since its middle value is not the middle of its bar. One
/// the plot's settings bend names what its curve does
/// ([`crate::scale::RampCurve::named`]), clear of its ends in the same way.
fn ramp_labels(scale: &Scale, dmin: f64, dmax: f64) -> Vec<(f64, f64)> {
    let between: Vec<(f64, f64)> = match scale {
        Scale::Ramp(ramp) => ramp.curve.named_between(),
        Scale::LogSequential { .. } => scale
            .log_decades()
            .into_iter()
            .filter_map(|v| scale.log_fraction(v).map(|t| (t, v)))
            .collect(),
        _ => vec![(0.5, (dmin + dmax) / 2.0)],
    };
    let clear = (f64::from(LABEL_SIZE) + 2.0) / BAR_HEIGHT;
    let mut labels = vec![(0.0, dmin)];
    labels.extend(
        between
            .into_iter()
            .filter(|(t, _)| *t >= clear && *t <= 1.0 - clear),
    );
    labels.push((1.0, dmax));
    labels
}

/// The value a gradient bar's slice stands for at `t` of the way up the bar. A
/// log ramp is linear in the logarithm, so its slice at `t` is the value that
/// far along that.
fn bar_value_at(scale: &Scale, dmin: f64, dmax: f64, t: f64) -> f64 {
    if let Scale::Ramp(ramp) = scale {
        ramp.curve.value_at(t)
    } else if matches!(scale, Scale::LogSequential { .. }) && dmin > 0.0 {
        (dmin.ln() + t * (dmax.ln() - dmin.ln())).exp()
    } else {
        dmin + t * (dmax - dmin)
    }
}

/// The colour of each block of a quantile legend, top to bottom: the highest
/// step first.
fn step_blocks_top_down(colours: &[[f32; 4]]) -> Vec<[f32; 4]> {
    colours.iter().rev().copied().collect()
}

/// The pixel size of the stack of blocks a [`Scale::Quantile`] draws: wide enough
/// for its widest edge label, as tall as a gradient bar.
fn steps_legend_size(scale: &Scale) -> Option<(f64, f64)> {
    let edges = scale.step_edges()?;
    let max_label = edges
        .iter()
        .map(|v| measure_width(&format_number(*v), LABEL_SIZE))
        .fold(0.0_f64, f64::max);
    Some((
        LEGEND_PADDING * 2.0 + BAR_WIDTH + LEGEND_LABEL_GAP + max_label,
        LEGEND_PADDING * 2.0 + BAR_HEIGHT,
    ))
}

/// Render a colour legend for a mark's fill encoding, anchored inside the plot
/// area's top-right corner (the right margin is too narrow to hold the legend,
/// and an inside panel reads as intentional). This is the plot's *inline*
/// legend; a standalone `legend:` node uses [`render_colour_legend_at`].
pub fn render_colour_legend(
    scene: &mut Scene,
    layout: &ChartLayout,
    colour_scale: &Scale,
    ink: ChartInk,
) {
    let Some((box_width, _)) = colour_legend_size(colour_scale) else {
        return;
    };
    let box_x = layout.plot_x_end() - box_width - LEGEND_INSET;
    let box_y = layout.plot_y_start() + LEGEND_INSET;
    render_colour_legend_at(scene, box_x, box_y, colour_scale, ink);
}

/// Render a colour legend at `(box_x, box_y)`, dispatching on the scale kind: a
/// categorical [`Scale::Colour`] draws swatches, a continuous
/// [`Scale::Sequential`] draws a gradient bar. No-op for any other scale.
///
/// This is the single entry point both the inline and standalone paths call so
/// the swatch/bar choice lives in one place. Delegates to
/// [`render_colour_legend_at_selected`] with no active selection, so its output
/// is byte-identical to the pre-selected-state renderer.
pub fn render_colour_legend_at(
    scene: &mut Scene,
    box_x: f64,
    box_y: f64,
    colour_scale: &Scale,
    ink: ChartInk,
) {
    render_colour_legend_at_selected(
        scene,
        box_x,
        box_y,
        colour_scale,
        &BTreeSet::new(),
        None,
        ink,
    );
}

/// Alpha multiplier applied to every legend entry that is NOT the selected one,
/// when a selection is active — dims the others so the active category reads as
/// highlighted. Applies to the swatch AND its label only;
/// the panel, border, entry rects, and sizes are untouched.
const UNSELECTED_ENTRY_ALPHA: f32 = 0.35;

/// Fraction by which a HOVERED legend entry is lightened toward white — the
/// pre-click hover affordance for a bound legend. Distinct from
/// both full strength and the [`UNSELECTED_ENTRY_ALPHA`] dim, and colour-only,
/// so the panel/entry geometry (and the path_data invariant) is
/// untouched.
const HOVER_LIGHTEN: f32 = 0.4;

/// Lighten a legend entry colour toward white by [`HOVER_LIGHTEN`] for the
/// hover hot-state, preserving alpha. Colour/alpha only — no new geometry.
fn hover_emphasis(colour: Color) -> Color {
    let [r, g, b, a] = colour.components;
    Color::new([
        r + (1.0 - r) * HOVER_LIGHTEN,
        g + (1.0 - g) * HOVER_LIGHTEN,
        b + (1.0 - b) * HOVER_LIGHTEN,
        a,
    ])
}

/// Render a colour legend at `(box_x, box_y)` with an optional selected entry
/// (selected-state). `selected` is the index of the categorical entry
/// drawn at full strength while every OTHER swatch and label dims to
/// the private `UNSELECTED_ENTRY_ALPHA`; `None` draws every entry at full
/// strength — byte-identical to the pre-selection output, since the `None`
/// path multiplies no alpha. Panel geometry, entry rects, and sizes are
/// untouched (selected state is colour/alpha only). Sequential (gradient)
/// legends have no discrete entries and ignore `selected`.
///
/// `selected` and `hovered` index legend rows ([`Scale::colour_entries`]),
/// not categories: past Harbour's seventh hue one "Other" row stands for the
/// categories after it.
pub fn render_colour_legend_at_selected(
    scene: &mut Scene,
    box_x: f64,
    box_y: f64,
    colour_scale: &Scale,
    selected: &BTreeSet<usize>,
    hovered: Option<usize>,
    ink: ChartInk,
) {
    match colour_scale {
        Scale::Colour { .. } => {
            render_swatch_legend_at(scene, box_x, box_y, colour_scale, selected, hovered, ink)
        }
        Scale::Sequential { .. }
        | Scale::Diverging { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_) => render_sequential_legend_at(scene, box_x, box_y, colour_scale, ink),
        Scale::Quantile { .. } => render_steps_legend_at(scene, box_x, box_y, colour_scale, ink),
        _ => {}
    }
}

/// Render a categorical swatch legend with its panel's top-left corner at
/// `(box_x, box_y)`. Each entry is a coloured swatch and its category label.
/// No-op for a non-colour or empty scale. When `selected` is `Some(i)`, entry
/// `i` draws at full strength and every other swatch and label dims to
/// [`UNSELECTED_ENTRY_ALPHA`]; `None` draws every entry at full strength (no
/// alpha arithmetic, so the output matches the pre-selected-state renderer).
fn render_swatch_legend_at(
    scene: &mut Scene,
    box_x: f64,
    box_y: f64,
    colour_scale: &Scale,
    selected: &BTreeSet<usize>,
    hovered: Option<usize>,
    ink: ChartInk,
) {
    let entries = colour_scale.colour_entries();
    if entries.is_empty() {
        return;
    }

    let Some((box_width, box_height)) = swatch_legend_size(colour_scale) else {
        return;
    };

    // Translucent background panel + thin border for legibility over marks/grid.
    let panel = Rect::new(box_x, box_y, box_x + box_width, box_y + box_height);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ink.legend_panel,
        None,
        &panel,
    );
    scene.stroke(
        &kurbo::Stroke::new(0.5),
        Affine::IDENTITY,
        ink.legend_border,
        None,
        &panel,
    );

    let legend_x = box_x + LEGEND_PADDING;
    let legend_y_start = box_y + LEGEND_PADDING;

    for (i, (cat, colour)) in entries.into_iter().enumerate() {
        let y = legend_y_start + i as f64 * ENTRY_SPACING;

        // Emphasis precedence, colour/alpha only (no geometry change): the
        // HOVERED entry brightens toward white (the pre-click
        // affordance); otherwise, when a selection is active, every NON-member
        // dims to UNSELECTED_ENTRY_ALPHA; otherwise full strength. With no hover
        // and an empty selection nothing changes — byte-identical to the plain
        // renderer.
        let dim = !selected.is_empty() && !selected.contains(&i);
        let hot = hovered == Some(i);
        let swatch_colour = if hot {
            hover_emphasis(Color::new(colour))
        } else if dim {
            Color::new(colour).multiply_alpha(UNSELECTED_ENTRY_ALPHA)
        } else {
            Color::new(colour)
        };
        let label_colour = if hot {
            hover_emphasis(ink.label)
        } else if dim {
            ink.label.multiply_alpha(UNSELECTED_ENTRY_ALPHA)
        } else {
            ink.label
        };

        // Colour swatch.
        let swatch = Rect::new(legend_x, y, legend_x + SWATCH_SIZE, y + SWATCH_SIZE);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            swatch_colour,
            None,
            &swatch,
        );

        // Entry label, vertically centred on the swatch.
        draw_text(
            scene,
            &cat,
            legend_x + SWATCH_SIZE + LEGEND_LABEL_GAP,
            y + SWATCH_SIZE * 0.5 + f64::from(LABEL_SIZE) / 3.0,
            LABEL_SIZE,
            label_colour,
            TextAnchor::Start,
        );
    }
}

/// Render a continuous gradient-bar legend for a [`Scale::Sequential`] or a
/// [`Scale::Diverging`] (whose domain is even about its pivot, so the mid tick
/// label reads the pivot), panel
/// top-left at `(box_x, box_y)`. The bar is a vertical ramp — high value at the
/// top — drawn as `BAR_SAMPLES` stacked sampled quads (no gradient-brush
/// dependency), with min / mid / max numeric tick labels beside it read from the
/// scale's domain extent. No-op for any other scale.
pub fn render_sequential_legend_at(
    scene: &mut Scene,
    box_x: f64,
    box_y: f64,
    scale: &Scale,
    ink: ChartInk,
) {
    let (dmin, dmax) = match scale {
        Scale::Sequential {
            domain_min,
            domain_max,
            ..
        }
        | Scale::Diverging {
            domain_min,
            domain_max,
            ..
        }
        | Scale::LogSequential {
            domain_min,
            domain_max,
            ..
        } => (*domain_min, *domain_max),
        Scale::Ramp(ramp) => (ramp.curve.min, ramp.curve.max),
        _ => return,
    };
    let Some((box_width, box_height)) = sequential_legend_size(scale) else {
        return;
    };

    // Translucent background panel + thin border, matching the swatch legend.
    let panel = Rect::new(box_x, box_y, box_x + box_width, box_y + box_height);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ink.legend_panel,
        None,
        &panel,
    );
    scene.stroke(
        &kurbo::Stroke::new(0.5),
        Affine::IDENTITY,
        ink.legend_border,
        None,
        &panel,
    );

    let bar_x = box_x + LEGEND_PADDING;
    let bar_top = box_y + LEGEND_PADDING;
    let slice_h = BAR_HEIGHT / BAR_SAMPLES as f64;

    // Stack sampled quads top (max) → bottom (min). Each slice samples the ramp
    // at its centre; the top slice reads the ramp's high end.
    for s in 0..BAR_SAMPLES {
        let y = bar_top + s as f64 * slice_h;
        let t = 1.0 - (s as f64 + 0.5) / BAR_SAMPLES as f64;
        // A log ramp is linear in the logarithm, so its slice at `t` is the
        // value that far along that.
        let value = bar_value_at(scale, dmin, dmax, t);
        let quad = Rect::new(bar_x, y, bar_x + BAR_WIDTH, y + slice_h + 0.5);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::new(scale.map_continuous(value)),
            None,
            &quad,
        );
    }

    // Thin border around the bar so a light-anchored ramp reads against the panel.
    let bar = Rect::new(bar_x, bar_top, bar_x + BAR_WIDTH, bar_top + BAR_HEIGHT);
    scene.stroke(
        &kurbo::Stroke::new(0.5),
        Affine::IDENTITY,
        ink.legend_bar_border,
        None,
        &bar,
    );

    // Min / mid / max tick labels beside the bar (max at top, min at bottom).
    let label_x = bar_x + BAR_WIDTH + LEGEND_LABEL_GAP;
    let baseline_nudge = f64::from(LABEL_SIZE) / 3.0;
    for (up, value) in ramp_labels(scale, dmin, dmax) {
        draw_text(
            scene,
            &format_number(value),
            label_x,
            bar_top + (1.0 - up) * BAR_HEIGHT + baseline_nudge,
            LABEL_SIZE,
            ink.label,
            TextAnchor::Start,
        );
    }
}

/// Render a [`Scale::Quantile`]'s legend with its panel's top-left corner at
/// `(box_x, box_y)`: one flat block for each step, the highest at the top, with
/// the value each step begins at beside it. A label that would stand within a
/// label's height of the one above is left out; the two at the ends are always
/// drawn. No-op for any other scale.
pub fn render_steps_legend_at(
    scene: &mut Scene,
    box_x: f64,
    box_y: f64,
    scale: &Scale,
    ink: ChartInk,
) {
    let (Scale::Quantile { colours, .. }, Some(edges)) = (scale, scale.step_edges()) else {
        return;
    };
    let Some((box_width, box_height)) = steps_legend_size(scale) else {
        return;
    };
    let panel = Rect::new(box_x, box_y, box_x + box_width, box_y + box_height);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ink.legend_panel,
        None,
        &panel,
    );
    scene.stroke(
        &kurbo::Stroke::new(0.5),
        Affine::IDENTITY,
        ink.legend_border,
        None,
        &panel,
    );
    let bar_x = box_x + LEGEND_PADDING;
    let bar_top = box_y + LEGEND_PADDING;
    let steps = colours.len();
    let block_h = BAR_HEIGHT / steps as f64;
    for (i, colour) in step_blocks_top_down(colours).iter().enumerate() {
        let y = bar_top + i as f64 * block_h;
        let quad = Rect::new(bar_x, y, bar_x + BAR_WIDTH, y + block_h + 0.5);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::new(*colour),
            None,
            &quad,
        );
    }
    let bar = Rect::new(bar_x, bar_top, bar_x + BAR_WIDTH, bar_top + BAR_HEIGHT);
    scene.stroke(
        &kurbo::Stroke::new(0.5),
        Affine::IDENTITY,
        ink.legend_bar_border,
        None,
        &bar,
    );
    let label_x = bar_x + BAR_WIDTH + LEGEND_LABEL_GAP;
    let nudge = f64::from(LABEL_SIZE) / 3.0;
    let clear = f64::from(LABEL_SIZE) + 2.0;
    // Edge `k` from the top is `k` blocks down the stack; the last is the foot.
    let mut last_y = f64::NEG_INFINITY;
    for (k, value) in edges.iter().rev().enumerate() {
        let y = bar_top + k as f64 * block_h;
        let is_end = k == 0 || k == steps;
        let room_below = bar_top + BAR_HEIGHT - y >= clear;
        if is_end || (y - last_y >= clear && room_below) {
            draw_text(
                scene,
                &format_number(*value),
                label_x,
                y + nudge,
                LABEL_SIZE,
                ink.label,
                TextAnchor::Start,
            );
            last_y = y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::ChartLayout;
    use crate::scale::Scale;

    #[test]
    fn colour_legend_4_categories() {
        let layout = ChartLayout::new(800.0, 480.0);
        let colour_scale = Scale::Colour {
            categories: vec![
                "cat_a".to_string(),
                "cat_b".to_string(),
                "cat_c".to_string(),
                "cat_d".to_string(),
            ],
            palette: vec![
                [0.306, 0.475, 0.655, 1.0],
                [0.949, 0.557, 0.169, 1.0],
                [0.882, 0.341, 0.349, 1.0],
                [0.463, 0.718, 0.698, 1.0],
            ],
        };

        let mut scene = Scene::new();
        render_colour_legend(&mut scene, &layout, &colour_scale, ChartInk::LIGHT);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "legend should produce scene content for 4 categories"
        );
    }

    #[test]
    fn legend_skips_non_colour_scale() {
        let layout = ChartLayout::new(800.0, 480.0);
        let linear_scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };

        let mut scene = Scene::new();
        render_colour_legend(&mut scene, &layout, &linear_scale, ChartInk::LIGHT);

        let encoding = scene.encoding();
        assert_eq!(
            encoding.path_tags.len(),
            0,
            "legend should not render for non-colour scale"
        );
    }

    fn colour_scale_3() -> Scale {
        Scale::Colour {
            categories: vec!["a".to_string(), "bb".to_string(), "ccc".to_string()],
            palette: vec![
                [0.3, 0.4, 0.6, 1.0],
                [0.9, 0.5, 0.1, 1.0],
                [0.8, 0.3, 0.3, 1.0],
            ],
        }
    }

    // Standalone-legend hosting: the positioned variant draws content at an
    // arbitrary origin (its layout rect), independent of any plot.
    #[test]
    fn standalone_legend_at_origin_draws_content() {
        let mut scene = Scene::new();
        render_colour_legend_at(&mut scene, 640.0, 40.0, &colour_scale_3(), ChartInk::LIGHT);
        assert!(
            !scene.encoding().path_tags.is_empty(),
            "positioned legend should draw swatches + panel at its origin"
        );
    }

    #[test]
    fn standalone_legend_at_skips_non_colour_scale() {
        let mut scene = Scene::new();
        let linear = Scale::Linear {
            domain_min: 0.0,
            domain_max: 1.0,
            range_start: 0.0,
            range_end: 1.0,
            tuning: Default::default(),
        };
        render_colour_legend_at(&mut scene, 10.0, 10.0, &linear, ChartInk::LIGHT);
        assert_eq!(
            scene.encoding().path_tags.len(),
            0,
            "no content for a non-colour scale"
        );
    }

    #[test]
    fn colour_legend_size_scales_with_entries() {
        let (w, h) = colour_legend_size(&colour_scale_3()).expect("colour scale has a size");
        assert!(w > 0.0 && h > 0.0);
        // Height grows with entry count; 3 entries taller than 1.
        let one = Scale::Colour {
            categories: vec!["a".to_string()],
            palette: vec![[0.3, 0.4, 0.6, 1.0]],
        };
        let (_, h1) = colour_legend_size(&one).unwrap();
        assert!(h > h1, "3-entry legend is taller than 1-entry");
        assert!(colour_legend_size(&one).is_some());
    }

    // --- continuous gradient-bar legend ---

    fn sequential_scale() -> Scale {
        Scale::Sequential {
            domain_min: 0.0,
            domain_max: 42.0,
            stops: vec![
                [0.0, 0.0, 0.0, 1.0],
                [0.5, 0.5, 0.5, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            ],
        }
    }

    #[test]
    fn sequential_legend_draws_bar_and_dispatches() {
        // The bar (sampled quads + border) produces scene content.
        let mut scene = Scene::new();
        render_sequential_legend_at(&mut scene, 40.0, 40.0, &sequential_scale(), ChartInk::LIGHT);
        assert!(
            !scene.encoding().path_tags.is_empty(),
            "gradient bar should draw sampled quads at its origin"
        );

        // It is a no-op for a non-Sequential scale.
        let mut scene2 = Scene::new();
        let linear = Scale::Linear {
            domain_min: 0.0,
            domain_max: 1.0,
            range_start: 0.0,
            range_end: 1.0,
            tuning: Default::default(),
        };
        render_sequential_legend_at(&mut scene2, 10.0, 10.0, &linear, ChartInk::LIGHT);
        assert_eq!(
            scene2.encoding().path_tags.len(),
            0,
            "no bar for a linear scale"
        );

        // sequential_legend_size is Some for Sequential, None for Band.
        assert!(sequential_legend_size(&sequential_scale()).is_some());
        let band = Scale::Band {
            categories: vec!["a".into()],
            range_start: 0.0,
            range_end: 10.0,
            padding: 0.1,
            spacing: None,
        };
        assert!(sequential_legend_size(&band).is_none());

        // colour_legend_size dispatches a Sequential to the bar size.
        assert_eq!(
            colour_legend_size(&sequential_scale()),
            sequential_legend_size(&sequential_scale()),
            "colour_legend_size routes Sequential to the gradient-bar size"
        );

        // The shared entry point routes a Sequential to the bar (draws content).
        let mut scene3 = Scene::new();
        render_colour_legend_at(
            &mut scene3,
            40.0,
            40.0,
            &sequential_scale(),
            ChartInk::LIGHT,
        );
        assert!(
            !scene3.encoding().path_tags.is_empty(),
            "dispatch draws the bar"
        );
    }

    // --- swatch entry hit-geometry ---

    /// `swatch_entry_rects` yields one rect per category at exactly
    /// the positions the layout constants place the drawn swatches — row i at
    /// padding + i*ENTRY_SPACING, SWATCH_SIZE tall, spanning swatch + gap +
    /// label extent — and is empty for Sequential/Band scales.
    #[test]
    fn swatch_entry_rects_match_rendered_layout() {
        let scale = colour_scale_3(); // categories "a", "bb", "ccc"
        let (box_x, box_y) = (640.0, 40.0);
        let rects = swatch_entry_rects(box_x, box_y, &scale);
        assert_eq!(rects.len(), 3, "one rect per category");

        for (i, (rect, cat)) in rects.iter().zip(["a", "bb", "ccc"]).enumerate() {
            // Same arithmetic as render_swatch_legend_at: the row origin.
            let x0 = box_x + LEGEND_PADDING;
            let y0 = box_y + LEGEND_PADDING + i as f64 * ENTRY_SPACING;
            assert_eq!((rect.x0, rect.y0), (x0, y0), "entry {i} origin");
            assert_eq!(rect.height(), SWATCH_SIZE, "entry {i} is swatch-height");
            assert_eq!(
                rect.width(),
                SWATCH_SIZE + LEGEND_LABEL_GAP + measure_width(cat, LABEL_SIZE),
                "entry {i} spans swatch + gap + label extent"
            );
        }
        // Wider label → wider clickable rect (the label extent is included).
        assert!(
            rects[2].width() > rects[0].width(),
            "\"ccc\" entry wider than \"a\""
        );

        // Rows are ENTRY_SPACING apart, so consecutive rects never overlap
        // (SWATCH_SIZE < ENTRY_SPACING) — a click resolves to at most one entry.
        assert!(rects[0].y1 < rects[1].y0, "rows are disjoint");

        // Non-Colour scales have no discrete entries: empty.
        assert!(swatch_entry_rects(0.0, 0.0, &sequential_scale()).is_empty());
        let band = Scale::Band {
            categories: vec!["a".into()],
            range_start: 0.0,
            range_end: 10.0,
            padding: 0.1,
            spacing: None,
        };
        assert!(swatch_entry_rects(0.0, 0.0, &band).is_empty());
    }

    // --- selected-state rendering ---

    /// a bound categorical legend with an active selection draws the
    /// selected entry at full strength and dims every other swatch and label —
    /// changing the encoded COLOURS but not the geometry. The `None` path is
    /// checked against independently-computed packed colours (not against the
    /// delegating `render_colour_legend_at`, which would be circular).
    #[test]
    fn selected_state_dims_others_without_moving_geometry() {
        let scale = colour_scale_3(); // "a", "bb", "ccc"

        let mut none = Scene::new();
        render_colour_legend_at_selected(
            &mut none,
            40.0,
            40.0,
            &scale,
            &BTreeSet::new(),
            None,
            ChartInk::LIGHT,
        );
        let mut selected = Scene::new();
        let sel_set = BTreeSet::from([1usize]);
        render_colour_legend_at_selected(
            &mut selected,
            40.0,
            40.0,
            &scale,
            &sel_set,
            None,
            ChartInk::LIGHT,
        );
        // --- Non-delegating oracle (F5) ---
        // `render_colour_legend_at`'s `None` path merely forwards here, so
        // comparing the two would be circular and prove nothing. Instead compute
        // the packed colours vello encodes into `draw_data` independently and
        // assert their presence / absence, so a regression in the dim arithmetic
        // (or a stray dim leaking onto the `None` path) is actually caught.
        let pack = |c: Color| c.premultiply().to_rgba8().to_u32();
        let palette = match &scale {
            Scale::Colour { palette, .. } => palette.clone(),
            _ => unreachable!("colour_scale_3 is a Colour scale"),
        };
        let none_data = &none.encoding().draw_data;

        // No selection: every swatch and the shared label colour appear at FULL
        // strength, and no 0.35-dimmed variant is anywhere in the buffer.
        for c in &palette {
            assert!(
                none_data.contains(&pack(Color::new(*c))),
                "None draws swatch {c:?} at full strength"
            );
            assert!(
                !none_data.contains(&pack(Color::new(*c).multiply_alpha(UNSELECTED_ENTRY_ALPHA))),
                "None never encodes a dimmed swatch"
            );
        }
        assert!(
            none_data.contains(&pack(ChartInk::LIGHT.label)),
            "None draws labels at full strength"
        );
        assert!(
            !none_data.contains(&pack(
                ChartInk::LIGHT.label.multiply_alpha(UNSELECTED_ENTRY_ALPHA)
            )),
            "None never encodes a dimmed label"
        );

        // Selecting entry 1 ("bb"): it stays full while entries 0 and 2 dim to
        // 0.35, and the dimmed label colour now appears (it never did with None).
        let sel_data = &selected.encoding().draw_data;
        assert!(
            sel_data.contains(&pack(Color::new(palette[1]))),
            "the selected swatch keeps full strength"
        );
        for i in [0usize, 2] {
            assert!(
                sel_data.contains(&pack(
                    Color::new(palette[i]).multiply_alpha(UNSELECTED_ENTRY_ALPHA)
                )),
                "non-selected swatch {i} dims to {UNSELECTED_ENTRY_ALPHA}"
            );
        }
        assert!(
            sel_data.contains(&pack(
                ChartInk::LIGHT.label.multiply_alpha(UNSELECTED_ENTRY_ALPHA)
            )),
            "non-selected labels dim to {UNSELECTED_ENTRY_ALPHA}"
        );

        // Dimming changes colour only — the geometry is untouched: same shape
        // count, same coordinates, so panel size and entry rects hold still.
        assert_ne!(
            *none_data, *sel_data,
            "an active selection changes the entry colours (dimmed swatches + labels)"
        );
        assert_eq!(
            none.encoding().n_paths,
            selected.encoding().n_paths,
            "dimming changes colour only, not the number of drawn shapes"
        );
        assert_eq!(
            none.encoding().path_data,
            selected.encoding().path_data,
            "panel / swatch / entry-rect geometry is unchanged under selection"
        );

        // Hover hot-state: hovering entry 0 with NO selection active
        // encodes a NEW emphasis colour — in neither the full-strength nor the
        // 0.35-dim sets — and changes colour only, not geometry.
        let mut hover = Scene::new();
        render_colour_legend_at_selected(
            &mut hover,
            40.0,
            40.0,
            &scale,
            &BTreeSet::new(),
            Some(0),
            ChartInk::LIGHT,
        );
        let hover_data = &hover.encoding().draw_data;
        let emphasis0 = pack(hover_emphasis(Color::new(palette[0])));
        assert!(
            hover_data.contains(&emphasis0),
            "the hovered swatch encodes the lightened emphasis colour"
        );
        assert!(
            !none_data.contains(&emphasis0),
            "the emphasis colour never appears without hover"
        );
        assert!(
            !hover_data.contains(&pack(
                Color::new(palette[0]).multiply_alpha(UNSELECTED_ENTRY_ALPHA)
            )),
            "hover emphasis is distinct from the 0.35 dim"
        );
        assert_eq!(
            none.encoding().path_data,
            hover.encoding().path_data,
            "hover changes colour only, not geometry"
        );

        // A Sequential legend has no discrete entries — `selected` is inert and
        // its output matches the plain gradient bar.
        let mut seq_none = Scene::new();
        render_colour_legend_at_selected(
            &mut seq_none,
            40.0,
            40.0,
            &sequential_scale(),
            &BTreeSet::new(),
            None,
            ChartInk::LIGHT,
        );
        let mut seq_sel = Scene::new();
        render_colour_legend_at_selected(
            &mut seq_sel,
            40.0,
            40.0,
            &sequential_scale(),
            &BTreeSet::from([0usize]),
            None,
            ChartInk::LIGHT,
        );
        assert_eq!(
            seq_none.encoding().draw_data,
            seq_sel.encoding().draw_data,
            "a gradient legend ignores selection"
        );
    }

    fn two_stops() -> Vec<[f32; 4]> {
        vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]]
    }

    #[test]
    fn a_log_legend_labels_the_ends_and_the_powers_of_ten_between() {
        let scale = Scale::log_sequential(&[1.0, 1000.0], two_stops()).expect("a log scale");
        let labels = ramp_labels(&scale, 1.0, 1000.0);
        let values: Vec<f64> = labels.iter().map(|(_, v)| *v).collect();
        assert_eq!(values, vec![1.0, 10.0, 100.0, 1000.0]);
        // Each power of ten stands where the logarithm puts it, a third of the
        // way up for 10, not at the bar's middle.
        assert!((labels[1].0 - 1.0 / 3.0).abs() < 1e-9);
        let mut scene = Scene::new();
        render_colour_legend_at(&mut scene, 0.0, 0.0, &scale, ChartInk::LIGHT);
        assert!(!scene.encoding().path_tags.is_empty());
        assert!(colour_legend_size(&scale).is_some());
        // The bar's top slice is the high end's value and its colour, the foot
        // the low end's, and the middle slice stands at the geometric mean.
        let top = bar_value_at(&scale, 1.0, 1000.0, 1.0);
        let foot = bar_value_at(&scale, 1.0, 1000.0, 0.0);
        let middle = bar_value_at(&scale, 1.0, 1000.0, 0.5);
        assert!((top - 1000.0).abs() < 1e-6 && (foot - 1.0).abs() < 1e-9);
        assert!((middle - 1000f64.sqrt()).abs() < 1e-6);
        assert_eq!(scale.map_continuous(top), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(scale.map_continuous(foot), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_quantile_legend_draws_a_block_for_each_step() {
        let values: Vec<f64> = (1..=40).map(f64::from).collect();
        let scale = Scale::quantile(&values, &two_stops(), 4).expect("a quantile scale");
        assert!(colour_legend_size(&scale).is_some());
        let mut scene = Scene::new();
        render_colour_legend_at(&mut scene, 0.0, 0.0, &scale, ChartInk::LIGHT);
        // Panel, four blocks, and the bar's border, at least.
        assert!(scene.encoding().path_tags.len() >= 6);
        // The blocks run highest step first, each in its step's colour, which
        // is the colour a value in that step wears on the marks.
        let Scale::Quantile { colours, .. } = &scale else {
            panic!("a quantile scale");
        };
        let top_down = step_blocks_top_down(colours);
        assert_eq!(top_down.len(), 4);
        for (block, step) in top_down.iter().zip((0..4).rev()) {
            assert_eq!(*block, colours[step]);
        }
        assert_eq!(top_down[0], scale.map_continuous(40.0));
        assert_eq!(top_down[3], scale.map_continuous(1.0));
        assert_ne!(top_down[0], top_down[3]);
    }
}

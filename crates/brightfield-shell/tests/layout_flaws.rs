//! End-to-end checks for four chart layout behaviours:
//! 1. Fine linear tick steps below `0.1` keep distinct tick labels.
//! 2. Wrapped categorical legend entries advance vertically without overlap.
//! 3. An `hconcat` panel's `title:` reserves its heading band and renders ink.
//! 4. A colour legend's `label:` overrides or suppresses the legend heading.

use std::collections::HashSet;

use brightfield_render::axis::{compute_ticks, HEADING_LINE_HEIGHT};
use brightfield_render::channel::Channel;
use brightfield_shell::design::Mode;
use brightfield_shell::legend::{
    draw_below, draw_right, legend_name, right_band_width_of, LegendSpec,
};
use brightfield_shell::pipeline::{compose_spec_str, compose_spec_str_at, Composed};
use brightfield_spec::layout::{Rect, PLOT_TITLE_BAND};

fn paint_right_legend_texts(composed: &Composed) -> Vec<(String, egui::Rect)> {
    let ctx = egui::Context::default();
    brightfield_shell::design::install_fonts(&ctx);
    let out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(
                    composed.width as f32 + 200.0,
                    composed.height as f32 + 200.0,
                ),
            )),
            ..Default::default()
        },
        |ui| {
            draw_right(ui, egui::Pos2::ZERO, composed);
        },
    );
    out.shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
            _ => None,
        })
        .collect()
}

fn paint_below_legend_texts(composed: &Composed) -> Vec<(String, egui::Rect)> {
    let ctx = egui::Context::default();
    brightfield_shell::design::install_fonts(&ctx);
    let out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(
                    composed.width as f32 + 200.0,
                    composed.height as f32 + 200.0,
                ),
            )),
            ..Default::default()
        },
        |ui| {
            draw_below(ui, egui::Pos2::ZERO, composed, Mode::Light);
        },
    );
    out.shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
            _ => None,
        })
        .collect()
}

#[test]
fn fine_tick_step_below_one_tenth_does_not_repeat_labels() {
    let spec = "\
data:
  t:
    - { year: 2010, margin_c: 0.0 }
    - { year: 2015, margin_c: 0.05 }
    - { year: 2020, margin_c: 0.14 }
    - { year: 2024, margin_c: 0.23 }
plot:
  - mark: dot
    data: { from: t }
    x: year
    y: margin_c
width: 500
height: 320
";
    let composed = compose_spec_str(spec, None).expect("compose fine-scale dot chart");
    let y_scale = composed.plots[0].scales.get(Channel::Y).expect("y scale");
    let ticks = compute_ticks(y_scale, 5);
    assert!(ticks.len() >= 4, "expected fine ticks: {ticks:?}");
    let labels: Vec<&str> = ticks.iter().map(|t| t.label.as_str()).collect();
    let unique: HashSet<&str> = labels.iter().copied().collect();
    assert_eq!(
        unique.len(),
        labels.len(),
        "fine ticks must not repeat labels: {labels:?}"
    );
    assert!(
        labels.iter().any(|l| l.contains("0.05")),
        "expected hundredths precision in labels: {labels:?}"
    );
}

#[test]
fn wrapped_legend_entries_do_not_overlap_vertically() {
    let spec = "\
data:
  t:
    - { x: 1, y: 10, depth_band: 'Shallow (under 70 km)' }
    - { x: 2, y: 20, depth_band: 'Intermediate (70 to 300 km)' }
    - { x: 3, y: 30, depth_band: 'Deep (300 km and below)' }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
    fill: depth_band
  - legend: color
width: 600
height: 360
";
    let composed = compose_spec_str(spec, None).expect("compose wrapped-legend chart");
    let texts = paint_right_legend_texts(&composed);
    // Heading plus three wrapped entries.
    assert_eq!(texts.len(), 4, "expected heading + 3 entries: {texts:?}");
    for pair in texts.windows(2) {
        assert!(
            pair[0].1.bottom() < pair[1].1.top(),
            "{:?} ({:?}) overlaps {:?} ({:?})",
            pair[0].0,
            pair[0].1,
            pair[1].0,
            pair[1].1
        );
    }
}

#[test]
fn hconcat_panel_title_reserves_room_and_draws_ink() {
    let body = "\
data:
  t:
    - { g: A, v1: 10, v2: 20 }
    - { g: B, v1: 30, v2: 15 }
hconcat:
  - title: First metric
    plot:
      - mark: barX
        data: { from: t }
        x: v1
        y: g
    width: 300
    height: 220
  - title: Second metric
    plot:
      - mark: barX
        data: { from: t }
        x: v2
        y: g
    width: 300
    height: 220
";
    let untitled = compose_spec_str(body, None).expect("compose untitled hconcat");
    let titled_spec = format!("title: Overall comparison across metrics\n{body}");
    let titled = compose_spec_str(&titled_spec, None).expect("compose titled hconcat");

    assert_eq!(untitled.plots[0].rect.y, 0.0);
    assert_eq!(titled.plots[0].rect.y, PLOT_TITLE_BAND);
    assert_eq!(titled.plots[1].rect.y, PLOT_TITLE_BAND);
    assert_eq!(
        titled.height,
        untitled.height + PLOT_TITLE_BAND as u32,
        "hconcat title band grows composed height"
    );
    assert!(
        titled.scene.encoding().draw_tags.len() > untitled.scene.encoding().draw_tags.len(),
        "hconcat title adds glyph ink to the composed scene"
    );

    // A very long title over a narrow hconcat wraps onto two lines and pushes
    // the child plots down by the second line's height.
    let wrapped_spec = format!(
        "title: A considerably longer heading that must wrap onto a second line above a narrow row of two panels\n{}",
        body.replace("width: 300", "width: 180")
    );
    let wrapped = compose_spec_str(&wrapped_spec, None).expect("compose wrapped titled hconcat");
    assert!(
        wrapped.plots[0].rect.y >= PLOT_TITLE_BAND + HEADING_LINE_HEIGHT - 1e-6,
        "wrapped hconcat title must push child plots below its second line: y = {}",
        wrapped.plots[0].rect.y
    );

    // A narrow titled concat above a wider hconcat inside a vconcat shifts the
    // ENTIRE lower row together (both left and right plots keep the same y),
    // and a constrained viewport keeps every plot inside its offered height.
    let stacked = "\
data:
  t:
    - { g: A, v1: 10, v2: 20 }
    - { g: B, v1: 30, v2: 15 }
vconcat:
  - title: A long heading that wraps above the narrow upper panel
    hconcat:
      - plot:
          - mark: barX
            data: { from: t }
            x: v1
            y: g
        width: 160
        height: 140
  - title: Wider lower row
    hconcat:
      - plot:
          - mark: barX
            data: { from: t }
            x: v1
            y: g
        width: 160
        height: 140
      - plot:
          - mark: barX
            data: { from: t }
            x: v2
            y: g
        width: 160
        height: 140
";
    let stacked_unconstrained =
        compose_spec_str(stacked, None).expect("compose stacked wrapped concat");
    assert_eq!(
        stacked_unconstrained.plots[1].rect.y, stacked_unconstrained.plots[2].rect.y,
        "both plots in the wider lower row must stay aligned below a wrapped narrow concat"
    );
    assert!(
        stacked_unconstrained.plots[0].rect.y >= PLOT_TITLE_BAND + HEADING_LINE_HEIGHT - 1e-6,
        "upper wrapped title reserves two-line height"
    );
    let constrained = compose_spec_str_at(stacked, None, Rect::new(0.0, 0.0, 320.0, 360.0))
        .expect("compose constrained stacked wrapped concat");
    for plot in &constrained.plots {
        assert!(
            plot.rect.y + plot.rect.height <= 360.0 + 1e-6,
            "constrained viewport keeps plot within offered height: {:?}",
            plot.rect
        );
    }
}

#[test]
fn legend_label_overrides_or_suppresses_column_name() {
    // 1. Inline legend with explicit label overrides column name and sizes band.
    let inline = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
    fill: v
  - legend: color
    label: dollars
width: 500
height: 300
";
    let composed = compose_spec_str(inline, None).expect("compose inline legend label");
    assert_eq!(legend_name(&composed.plots[0]), Some("dollars"));
    let texts = paint_right_legend_texts(&composed);
    assert_eq!(texts[0].0, "dollars", "right legend draws explicit label");
    let legend = LegendSpec::of_plot(&composed.plots[0]).expect("legend");
    let expected_band = f64::from(right_band_width_of(&legend, Some("dollars")));
    assert!(
        (composed.plots[0].rect.width + expected_band - 500.0).abs() < 1e-3,
        "right band sized for explicit label: plot width = {}, expected band = {expected_band}",
        composed.plots[0].rect.width
    );

    // 2. Standalone legend below a plot carries its explicit label.
    let below = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
vconcat:
  - name: chart
    plot:
      - mark: dot
        data: { from: t }
        x: x
        y: y
        fill: v
    width: 500
    height: 300
  - legend: color
    for: chart
    label: minutes
";
    let composed = compose_spec_str(below, None).expect("compose below legend label");
    assert_eq!(legend_name(&composed.plots[0]), Some("minutes"));
    let texts = paint_below_legend_texts(&composed);
    assert_eq!(texts[0].0, "minutes", "below legend draws explicit label");

    // 3. Standalone legend with no `for:` beside the sole coloured plot.
    let no_for = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
hconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: x
        y: y
        fill: v
    width: 500
    height: 300
  - legend: color
    label: percent
";
    let composed = compose_spec_str(no_for, None).expect("compose standalone no-for legend label");
    assert_eq!(legend_name(&composed.plots[0]), Some("percent"));
    let texts = paint_right_legend_texts(&composed);
    assert_eq!(
        texts[0].0, "percent",
        "no-for standalone legend draws explicit label"
    );

    // 4. `label: null` and `label: ""` suppress the legend heading.
    for suppressed in ["label: null", "label: \"\""] {
        let spec = format!(
            "\
data:
  t:
    - {{ x: 1, y: 1, v: 10.0 }}
    - {{ x: 2, y: 2, v: 90.0 }}
plot:
  - mark: dot
    data: {{ from: t }}
    x: x
    y: y
    fill: v
  - legend: color
    {suppressed}
width: 500
height: 300
"
        );
        let composed = compose_spec_str(&spec, None).expect("compose suppressed legend label");
        assert_eq!(
            legend_name(&composed.plots[0]),
            None,
            "{suppressed} suppresses legend heading"
        );
        let texts = paint_right_legend_texts(&composed);
        assert!(
            texts.iter().all(|(text, _)| text != "v"),
            "{suppressed} must not draw column name: {texts:?}"
        );
    }
}

#[test]
fn color_label_draws_on_right_and_below_legends_and_respects_precedence() {
    // 1. Plot-level `colorLabel` overrides a hexbin count legend's derived
    //    `count` heading and sizes the right band for it.
    let hex_right = "\
data:
  t:
    - { x: 0, y: 0 }
    - { x: 25, y: 25 }
    - { x: 25, y: 25 }
plot:
  - mark: hexbin
    data: { from: t }
    x: x
    y: y
    fill: { count: }
    binWidth: 14
  - legend: color
colorLabel: quakes / hex
width: 500
height: 300
";
    let composed = compose_spec_str(hex_right, None).expect("compose hexbin colorLabel");
    assert_eq!(legend_name(&composed.plots[0]), Some("quakes / hex"));
    let texts = paint_right_legend_texts(&composed);
    assert_eq!(
        texts[0].0, "quakes / hex",
        "right legend draws plot colorLabel instead of derived `count`"
    );
    let legend = LegendSpec::of_plot(&composed.plots[0]).expect("legend");
    let expected_band = f64::from(right_band_width_of(&legend, Some("quakes / hex")));
    assert!(
        (composed.plots[0].rect.width + expected_band - 500.0).abs() < 1e-3,
        "right band sized for colorLabel: plot width = {}, expected band = {expected_band}",
        composed.plots[0].rect.width
    );

    // 2. Plot-level `colorLabel` flows to a standalone legend placed below the
    //    plot via `for:`.
    let below = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
vconcat:
  - name: chart
    plot:
      - mark: dot
        data: { from: t }
        x: x
        y: y
        fill: v
    colorLabel: shot value
    width: 500
    height: 300
  - legend: color
    for: chart
";
    let composed = compose_spec_str(below, None).expect("compose below colorLabel");
    assert_eq!(legend_name(&composed.plots[0]), Some("shot value"));
    let texts = paint_below_legend_texts(&composed);
    assert_eq!(
        texts[0].0, "shot value",
        "below legend draws plot colorLabel"
    );

    // 3. `colorLabel: null` and `colorLabel: ""` suppress the legend heading.
    for suppressed in ["colorLabel: null", "colorLabel: \"\""] {
        let spec = format!(
            "\
data:
  t:
    - {{ x: 1, y: 1, v: 10.0 }}
    - {{ x: 2, y: 2, v: 90.0 }}
plot:
  - mark: dot
    data: {{ from: t }}
    x: x
    y: y
    fill: v
  - legend: color
{suppressed}
width: 500
height: 300
"
        );
        let composed = compose_spec_str(&spec, None).expect("compose suppressed colorLabel");
        assert_eq!(
            legend_name(&composed.plots[0]),
            None,
            "{suppressed} suppresses legend heading"
        );
        let texts = paint_right_legend_texts(&composed);
        assert!(
            texts.iter().all(|(text, _)| text != "v"),
            "{suppressed} must not draw derived column name: {texts:?}"
        );
    }

    // 4. Explicit `label:` on `legend: color` takes precedence over
    //    plot-level `colorLabel` — both string override and `null` suppression.
    let override_precedence = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
    fill: v
  - legend: color
    label: from legend
colorLabel: from plot
width: 500
height: 300
";
    let composed = compose_spec_str(override_precedence, None).expect("compose precedence");
    assert_eq!(legend_name(&composed.plots[0]), Some("from legend"));
    assert_eq!(paint_right_legend_texts(&composed)[0].0, "from legend");

    let suppress_precedence = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
    fill: v
  - legend: color
    label: null
colorLabel: from plot
width: 500
height: 300
";
    let composed =
        compose_spec_str(suppress_precedence, None).expect("compose suppress precedence");
    assert_eq!(legend_name(&composed.plots[0]), None);
    let texts = paint_right_legend_texts(&composed);
    assert!(
        texts
            .iter()
            .all(|(text, _)| text != "from plot" && text != "v"),
        "legend label: null suppresses plot colorLabel: {texts:?}"
    );

    // 5. `plotDefaults.colorLabel` reaches plots that omit `colorLabel`.
    let defaults = "\
data:
  t:
    - { x: 1, y: 1, v: 10.0 }
    - { x: 2, y: 2, v: 90.0 }
plotDefaults:
  colorLabel: shared cap
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
    fill: v
  - legend: color
width: 500
height: 300
";
    let composed = compose_spec_str(defaults, None).expect("compose plotDefaults colorLabel");
    assert_eq!(legend_name(&composed.plots[0]), Some("shared cap"));
    assert_eq!(paint_right_legend_texts(&composed)[0].0, "shared cap");
}

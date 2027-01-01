//! Scene-level verification of the mark options:
//! - `dx`, `dy`, and `fontSize` on `text`
//! - `inset` on `barY`, `barX`, `rect`, `rectY`, and `cell`
//! - `opacity` (constant and data column) across marks and with `HighlightState`
//! - `r` on `dot` (constant pixel radius, non-positive skip, and column-driven
//!   square-root scale with descending draw order and `rRange`/`rDomain`)

use std::sync::Arc;

use arrow::array::{Float64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, PathEl, Shape};
use vello::Scene;

use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::mark::{
    elements, AreaAxis, AreaRenderer, BarAxis, BarRenderer, CellRenderer, DotRenderer,
    HighlightState, HighlightStyle, LineAxis, LineRenderer, MarkRenderer, RectKind, RectRenderer,
    RuleAxis, RuleRenderer, TextRenderer,
};
use brightfield_render::pick::Outline;
use brightfield_render::scale::{infer_scales, Scale};
use brightfield_render::scene::{unrestorable_under_sampling, Unrestorable, UnsampledDomains};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, Component, Format};

const X_RANGE: (f64, f64) = (40.0, 440.0);
const Y_RANGE: (f64, f64) = (340.0, 40.0);

/// Pixel bounding box of every vertex in a Vello scene's path data.
fn scene_pixel_bounds(scene: &Scene) -> (f64, f64, f64, f64) {
    scene
        .encoding()
        .path_data
        .chunks_exact(2)
        .map(|pair| {
            (
                f64::from(f32::from_bits(pair[0])),
                f64::from(f32::from_bits(pair[1])),
            )
        })
        .fold(
            (
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ),
            |(x0, x1, y0, y1), (x, y)| (x0.min(x), x1.max(x), y0.min(y), y1.max(y)),
        )
}

/// Extract alpha bytes (`0..=255`) from encoded `draw_data` words (little-endian RGBA8).
fn draw_alphas(scene: &Scene) -> Vec<u8> {
    scene
        .encoding()
        .draw_data
        .iter()
        .map(|word| ((word >> 24) & 0xff) as u8)
        .collect()
}

/// Extract the first mark's `ChannelMap` from a one-plot YAML spec.
fn parse_first_mark_cm(yaml: &str) -> ChannelMap {
    let parsed = parse_spec(yaml, Format::Yaml).expect("spec parses");
    assert!(
        parsed.warnings.is_empty(),
        "expected no parse warnings, got: {:?}",
        parsed.warnings
    );
    let Some(Component::Plot(plot)) = &parsed.spec.root else {
        panic!("expected plot root");
    };
    let Component::Mark(mark) = &plot.items[0] else {
        panic!("expected mark item");
    };
    ChannelMap::from_mark_in_spec(mark, Some(plot), &parsed.spec.params)
}

#[test]
fn text_dx_dy_and_font_size_move_and_scale_glyph_runs() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("label", DataType::Utf8, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![0.0, 10.0])),
            Arc::new(Float64Array::from(vec![0.0, 10.0])),
            Arc::new(StringArray::from(vec!["A", "B"])),
        ],
    )
    .unwrap();

    let base_cm = parse_first_mark_cm(
        "plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: label\n",
    );
    let shifted_cm = parse_first_mark_cm(
        "plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: label\n    \
         dx: 14\n    dy: -8\n    fontSize: 18\n",
    );
    let em_cm = parse_first_mark_cm(
        "plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: label\n    \
         fontSize: 1.5em\n",
    );

    let scales = infer_scales(&batch, &base_cm, X_RANGE, Y_RANGE);

    let mut base_scene = Scene::new();
    TextRenderer.render(&mut base_scene, &batch, &base_cm, &scales, None);

    let mut shifted_scene = Scene::new();
    TextRenderer.render(&mut shifted_scene, &batch, &shifted_cm, &scales, None);

    let mut em_scene = Scene::new();
    TextRenderer.render(&mut em_scene, &batch, &em_cm, &scales, None);

    let base_runs = &base_scene.encoding().resources.glyph_runs;
    let shifted_runs = &shifted_scene.encoding().resources.glyph_runs;
    let em_runs = &em_scene.encoding().resources.glyph_runs;

    assert_eq!(base_runs.len(), 2);
    assert_eq!(shifted_runs.len(), 2);
    assert_eq!(em_runs.len(), 2);

    // Font sizes reflect explicit pixel and `em` values.
    assert!((base_runs[0].font_size - 11.0).abs() < 0.01);
    assert!((shifted_runs[0].font_size - 18.0).abs() < 0.01);
    assert!((em_runs[0].font_size - 16.5).abs() < 0.01);

    // Check glyph x/y positions shifted by (dx = +14, dy = -8) when fontSize is unchanged.
    let offset_only_cm = parse_first_mark_cm(
        "plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: label\n    \
         dx: 14\n    dy: -8\n",
    );
    let mut offset_scene = Scene::new();
    TextRenderer.render(&mut offset_scene, &batch, &offset_only_cm, &scales, None);

    let offset_runs = &offset_scene.encoding().resources.glyph_runs;
    assert_eq!(base_runs.len(), offset_runs.len());
    for (r0, r1) in base_runs.iter().zip(offset_runs.iter()) {
        assert!(
            ((r1.transform.translation[0] - r0.transform.translation[0]) - 14.0).abs() < 0.05,
            "expected dx = +14, got {} -> {}",
            r0.transform.translation[0],
            r1.transform.translation[0]
        );
        assert!(
            ((r1.transform.translation[1] - r0.transform.translation[1]) - (-8.0)).abs() < 0.05,
            "expected dy = -8, got {} -> {}",
            r0.transform.translation[1],
            r1.transform.translation[1]
        );
    }
}

#[test]
fn bar_rect_and_cell_inset_shrinks_every_side_and_drops_collapsed_rects() {
    // 1. barY
    let bar_schema = Arc::new(Schema::new(vec![
        Field::new("cat", DataType::Utf8, false),
        Field::new("v", DataType::Float64, false),
    ]));
    let bar_batch = RecordBatch::try_new(
        bar_schema,
        vec![
            Arc::new(StringArray::from(vec!["A"])),
            Arc::new(Float64Array::from(vec![100.0])),
        ],
    )
    .unwrap();

    let base_bar_y =
        parse_first_mark_cm("plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: v\n");
    let inset_bar_y = parse_first_mark_cm(
        "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: v\n    inset: 4\n",
    );
    let collapsed_bar_y = parse_first_mark_cm(
        "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: v\n    inset: 500\n",
    );
    let mut bar_y_scales = infer_scales(&bar_batch, &base_bar_y, X_RANGE, Y_RANGE);
    bar_y_scales.insert(
        Channel::Y,
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: Y_RANGE.0,
            range_end: Y_RANGE.1,
            tuning: Default::default(),
        },
    );

    let mut s_base = Scene::new();
    BarRenderer { axis: BarAxis::Y }.render(
        &mut s_base,
        &bar_batch,
        &base_bar_y,
        &bar_y_scales,
        None,
    );
    let mut s_inset = Scene::new();
    BarRenderer { axis: BarAxis::Y }.render(
        &mut s_inset,
        &bar_batch,
        &inset_bar_y,
        &bar_y_scales,
        None,
    );
    let mut s_collapsed = Scene::new();
    BarRenderer { axis: BarAxis::Y }.render(
        &mut s_collapsed,
        &bar_batch,
        &collapsed_bar_y,
        &bar_y_scales,
        None,
    );

    let (bx0, bx1, by0, by1) = scene_pixel_bounds(&s_base);
    let (ix0, ix1, iy0, iy1) = scene_pixel_bounds(&s_inset);
    assert!(
        ((ix0 - bx0) - 4.0).abs() < 0.05,
        "barY left inset: {bx0} -> {ix0}"
    );
    assert!(
        ((bx1 - ix1) - 4.0).abs() < 0.05,
        "barY right inset: {bx1} -> {ix1}"
    );
    assert!(
        ((iy0 - by0) - 4.0).abs() < 0.05,
        "barY top inset: {by0} -> {iy0}"
    );
    assert!(
        ((by1 - iy1) - 4.0).abs() < 0.05,
        "barY bottom inset: {by1} -> {iy1}"
    );
    assert_eq!(
        s_collapsed.encoding().n_paths,
        0,
        "collapsed barY must not draw"
    );

    // 2. barX (inverted y band!)
    let base_bar_x =
        parse_first_mark_cm("plot:\n  - mark: barX\n    data: { from: t }\n    x: v\n    y: cat\n");
    let inset_bar_x = parse_first_mark_cm(
        "plot:\n  - mark: barX\n    data: { from: t }\n    x: v\n    y: cat\n    inset: 5\n",
    );
    let mut bar_x_scales = infer_scales(&bar_batch, &base_bar_x, X_RANGE, Y_RANGE);
    bar_x_scales.insert(
        Channel::X,
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: X_RANGE.0,
            range_end: X_RANGE.1,
            tuning: Default::default(),
        },
    );

    let mut sx_base = Scene::new();
    BarRenderer { axis: BarAxis::X }.render(
        &mut sx_base,
        &bar_batch,
        &base_bar_x,
        &bar_x_scales,
        None,
    );
    let mut sx_inset = Scene::new();
    BarRenderer { axis: BarAxis::X }.render(
        &mut sx_inset,
        &bar_batch,
        &inset_bar_x,
        &bar_x_scales,
        None,
    );
    let (bx0, bx1, by0, by1) = scene_pixel_bounds(&sx_base);
    let (ix0, ix1, iy0, iy1) = scene_pixel_bounds(&sx_inset);
    assert!(
        ((ix0 - bx0) - 5.0).abs() < 0.05,
        "barX left inset: {bx0} -> {ix0}"
    );
    assert!(
        ((bx1 - ix1) - 5.0).abs() < 0.05,
        "barX right inset: {bx1} -> {ix1}"
    );
    assert!(
        ((iy0 - by0) - 5.0).abs() < 0.05,
        "barX top inset: {by0} -> {iy0}"
    );
    assert!(
        ((by1 - iy1) - 5.0).abs() < 0.05,
        "barX bottom inset: {by1} -> {iy1}"
    );

    // 3. rectY
    let rect_schema = Arc::new(Schema::new(vec![
        Field::new("x1", DataType::Float64, false),
        Field::new("x2", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
    ]));
    let rect_batch = RecordBatch::try_new(
        rect_schema,
        vec![
            Arc::new(Float64Array::from(vec![0.0])),
            Arc::new(Float64Array::from(vec![10.0])),
            Arc::new(Float64Array::from(vec![50.0])),
        ],
    )
    .unwrap();
    let base_rect = parse_first_mark_cm(
        "plot:\n  - mark: rectY\n    data: { from: t }\n    x1: x1\n    x2: x2\n    y: y\n",
    );
    let inset_rect = parse_first_mark_cm(
        "plot:\n  - mark: rectY\n    data: { from: t }\n    x1: x1\n    x2: x2\n    y: y\n    \
         inset: 3\n",
    );
    let mut rect_scales = infer_scales(&rect_batch, &base_rect, X_RANGE, Y_RANGE);
    RectRenderer { kind: RectKind::Y }.augment_scales(
        &mut rect_scales,
        &rect_batch,
        &base_rect,
        X_RANGE,
        Y_RANGE,
    );
    rect_scales.insert(
        Channel::Y,
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 50.0,
            range_start: Y_RANGE.0,
            range_end: Y_RANGE.1,
            tuning: Default::default(),
        },
    );

    let mut sr_base = Scene::new();
    RectRenderer { kind: RectKind::Y }.render(
        &mut sr_base,
        &rect_batch,
        &base_rect,
        &rect_scales,
        None,
    );
    let mut sr_inset = Scene::new();
    RectRenderer { kind: RectKind::Y }.render(
        &mut sr_inset,
        &rect_batch,
        &inset_rect,
        &rect_scales,
        None,
    );
    let (bx0, bx1, by0, by1) = scene_pixel_bounds(&sr_base);
    let (ix0, ix1, iy0, iy1) = scene_pixel_bounds(&sr_inset);
    assert!(((ix0 - bx0) - 3.0).abs() < 0.05);
    assert!(((bx1 - ix1) - 3.0).abs() < 0.05);
    assert!(((iy0 - by0) - 3.0).abs() < 0.05);
    assert!(((by1 - iy1) - 3.0).abs() < 0.05);

    // 4. cell (both axes are bands, y band is inverted!)
    let cell_schema = Arc::new(Schema::new(vec![
        Field::new("cx", DataType::Utf8, false),
        Field::new("cy", DataType::Utf8, false),
        Field::new("v", DataType::Float64, false),
    ]));
    let cell_batch = RecordBatch::try_new(
        cell_schema,
        vec![
            Arc::new(StringArray::from(vec!["A"])),
            Arc::new(StringArray::from(vec!["X"])),
            Arc::new(Float64Array::from(vec![10.0])),
        ],
    )
    .unwrap();
    let base_cell = parse_first_mark_cm(
        "plot:\n  - mark: cell\n    data: { from: t }\n    x: cx\n    y: cy\n    fill: v\n",
    );
    let inset_cell = parse_first_mark_cm(
        "plot:\n  - mark: cell\n    data: { from: t }\n    x: cx\n    y: cy\n    fill: v\n    \
         inset: 6\n",
    );
    let mut cell_scales = infer_scales(&cell_batch, &base_cell, X_RANGE, Y_RANGE);
    CellRenderer::default().augment_scales(
        &mut cell_scales,
        &cell_batch,
        &base_cell,
        X_RANGE,
        Y_RANGE,
    );

    let mut sc_base = Scene::new();
    CellRenderer::default().render(&mut sc_base, &cell_batch, &base_cell, &cell_scales, None);
    let mut sc_inset = Scene::new();
    CellRenderer::default().render(&mut sc_inset, &cell_batch, &inset_cell, &cell_scales, None);
    let (bx0, bx1, by0, by1) = scene_pixel_bounds(&sc_base);
    let (ix0, ix1, iy0, iy1) = scene_pixel_bounds(&sc_inset);
    assert!(((ix0 - bx0) - 6.0).abs() < 0.05);
    assert!(((bx1 - ix1) - 6.0).abs() < 0.05);
    assert!(((iy0 - by0) - 6.0).abs() < 0.05);
    assert!(((by1 - iy1) - 6.0).abs() < 0.05);
}

/// A plot's `opacityDomain`, `opacityRange` and `opacityScale` are read by
/// its marks, through each of the three options that set how solid a mark is:
/// a dot is as solid as the plot's one opacity scale makes its value on
/// `opacity`, on `fillOpacity` and on `strokeOpacity`, which is also what
/// [`brightfield_render::mark::opacity_alphas`] reports.
#[test]
fn a_plots_opacity_scale_sets_how_solid_its_dots_are() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("w", DataType::Float64, false),
    ]));
    let weights = [1.0, 10.0, 25.0, 100.0];
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0])),
            Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0, 40.0])),
            Arc::new(Float64Array::from(weights.to_vec())),
        ],
    )
    .unwrap();
    for paint in [
        "fill: black\n    opacity: w",
        "fill: black\n    fillOpacity: w",
        "stroke: black\n    strokeOpacity: w",
    ] {
        let drawn = |keys: &str| {
            let yaml = format!(
                "plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    {paint}\n{keys}"
            );
            let parsed = parse_spec(&yaml, Format::Yaml).expect("spec parses");
            let Some(Component::Plot(plot)) = &parsed.spec.root else {
                panic!("expected plot root");
            };
            let Component::Mark(mark) = &plot.items[0] else {
                panic!("expected mark item");
            };
            let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &parsed.spec.params);
            let scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
            let mut scene = Scene::new();
            DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
            let alphas = draw_alphas(&scene);
            let reported: Vec<f32> = brightfield_render::mark::opacity_alphas(&cm, &batch)
                .unwrap_or_else(|| panic!("{paint}: an opacity column"))
                .into_iter()
                .map(|alpha| alpha.expect("a number"))
                .collect();
            assert_eq!(alphas.len(), reported.len(), "{paint} {keys}");
            for (byte, alpha) in alphas.iter().zip(&reported) {
                assert!(
                    (f32::from(*byte) - alpha * 255.0).abs() <= 1.5,
                    "{paint} {keys}: drawn {alphas:?}, reported {reported:?}"
                );
            }
            reported
        };
        let close = |got: &[f32], want: [f32; 4]| {
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-4, "{got:?} is not {want:?}");
            }
        };
        // No keys: 0 to the largest value, as before.
        close(&drawn(""), [0.01, 0.1, 0.25, 1.0]);
        // The domain the plot writes, and a value past it held at the end.
        close(&drawn("opacityDomain: [0, 25]\n"), [0.04, 0.4, 1.0, 1.0]);
        // The opacities the plot writes for the two ends.
        close(
            &drawn("opacityDomain: [0, 100]\nopacityRange: [0.25, 0.75]\n"),
            [0.255, 0.3, 0.375, 0.75],
        );
        // Along the logarithm.
        close(
            &drawn("opacityDomain: [0.1, 100]\nopacityScale: log\n"),
            [1.0 / 3.0, 2.0 / 3.0, 0.799_31, 1.0],
        );
        // Along the logarithm with no domain written: from the smallest value
        // above zero to the largest.
        close(
            &drawn("opacityRange: [0.2, 1]\nopacityScale: log\n"),
            [0.2, 0.6, 0.759_18, 1.0],
        );
        // In five steps between the two opacities written.
        close(
            &drawn("opacityDomain: [0, 100]\nopacityRange: [0.2, 1]\nopacityScale: quantize\n"),
            [0.2, 0.2, 0.4, 1.0],
        );
    }
}

#[test]
fn opacity_scales_alpha_across_marks_and_composes_with_highlight() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("cat", DataType::Utf8, false),
        Field::new("op_unit", DataType::Float64, false),
        Field::new("op_raw", DataType::Float64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0])),
            Arc::new(Float64Array::from(vec![10.0, 20.0])),
            Arc::new(StringArray::from(vec!["A", "B"])),
            Arc::new(Float64Array::from(vec![0.25, 0.75])),
            Arc::new(Float64Array::from(vec![50.0, 100.0])),
        ],
    )
    .unwrap();

    // Constant opacity: 0.5 on dot -> alpha ≈ 128; with highlight deemphasis (0.2) on row 1 -> alpha ≈ 26.
    let dot_cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    opacity: 0.5\n",
    );
    let scales = infer_scales(&batch, &dot_cm, X_RANGE, Y_RANGE);
    let hl = HighlightState {
        predicate: Box::new(|row| row == 0),
        otherwise: HighlightStyle {
            opacity: Some(0.2),
            ..Default::default()
        },
    };
    let mut dot_scene = Scene::new();
    DotRenderer::default().render(&mut dot_scene, &batch, &dot_cm, &scales, Some(&hl));
    let alphas = draw_alphas(&dot_scene);
    assert_eq!(alphas.len(), 2);
    assert!(
        (alphas[0] as i16 - 128).abs() <= 2,
        "row 0 alpha: {alphas:?}"
    );
    assert!(
        (alphas[1] as i16 - 26).abs() <= 2,
        "row 1 dimmed alpha: {alphas:?}"
    );

    // Column opacity in [0, 1] is interpreted literally.
    let col_unit_cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    opacity: op_unit\n",
    );
    let mut col_unit_scene = Scene::new();
    DotRenderer::default().render(&mut col_unit_scene, &batch, &col_unit_cm, &scales, None);
    let alphas = draw_alphas(&col_unit_scene);
    assert!(
        (alphas[0] as i16 - 64).abs() <= 2,
        "0.25 -> ~64: {alphas:?}"
    );
    assert!(
        (alphas[1] as i16 - 191).abs() <= 2,
        "0.75 -> ~191: {alphas:?}"
    );

    // Column opacity outside [0, 1] normalises linearly against [0, max].
    let col_raw_cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    opacity: op_raw\n",
    );
    let mut col_raw_scene = Scene::new();
    DotRenderer::default().render(&mut col_raw_scene, &batch, &col_raw_cm, &scales, None);
    let alphas = draw_alphas(&col_raw_scene);
    assert!(
        (alphas[0] as i16 - 128).abs() <= 2,
        "50/100 -> ~128: {alphas:?}"
    );
    assert!(
        (alphas[1] as i16 - 255).abs() <= 2,
        "100/100 -> 255: {alphas:?}"
    );

    // Constant opacity on barY, lineY, areaY, ruleY, text.
    let bar_cm = parse_first_mark_cm(
        "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: y\n    opacity: 0.4\n",
    );
    let bar_scales = infer_scales(&batch, &bar_cm, X_RANGE, Y_RANGE);
    let mut bar_scene = Scene::new();
    BarRenderer { axis: BarAxis::Y }.render(&mut bar_scene, &batch, &bar_cm, &bar_scales, None);
    assert!(draw_alphas(&bar_scene)
        .iter()
        .all(|&a| (a as i16 - 102).abs() <= 2));

    let line_cm = parse_first_mark_cm(
        "plot:\n  - mark: lineY\n    data: { from: t }\n    x: x\n    y: y\n    opacity: 0.4\n",
    );
    let mut line_scene = Scene::new();
    LineRenderer {
        axis: LineAxis::Y,
        scheme: Default::default(),
    }
    .render(&mut line_scene, &batch, &line_cm, &scales, None);
    assert!(!draw_alphas(&line_scene).is_empty());
    assert!(draw_alphas(&line_scene)
        .iter()
        .all(|&a| (a as i16 - 102).abs() <= 2));

    // AreaRenderer composes opacity with AREA_FILL_ALPHA (0.75 * 0.4 = 0.30 -> ~77).
    let area_cm = parse_first_mark_cm(
        "plot:\n  - mark: areaY\n    data: { from: t }\n    x: x\n    y: y\n    opacity: 0.4\n",
    );
    let mut area_scene = Scene::new();
    AreaRenderer { axis: AreaAxis::Y }.render(&mut area_scene, &batch, &area_cm, &scales, None);
    assert!(!draw_alphas(&area_scene).is_empty());
    assert!(draw_alphas(&area_scene)
        .iter()
        .all(|&a| (a as i16 - 77).abs() <= 2));

    let rule_cm = parse_first_mark_cm(
        "plot:\n  - mark: ruleY\n    data: { from: t }\n    y: 15\n    opacity: 0.4\n",
    );
    let mut rule_scene = Scene::new();
    RuleRenderer { axis: RuleAxis::Y }.render(&mut rule_scene, &batch, &rule_cm, &scales, None);
    assert!(!draw_alphas(&rule_scene).is_empty());
    assert!(draw_alphas(&rule_scene)
        .iter()
        .all(|&a| (a as i16 - 102).abs() <= 2));

    let text_cm = parse_first_mark_cm(
        "plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: cat\n    \
         opacity: 0.4\n",
    );
    let mut text_scene = Scene::new();
    TextRenderer.render(&mut text_scene, &batch, &text_cm, &scales, None);
    assert!(!draw_alphas(&text_scene).is_empty());
    assert!(draw_alphas(&text_scene)
        .iter()
        .all(|&a| (a as i16 - 102).abs() <= 2));
}

#[test]
fn dot_constant_r_sets_circle_radius_and_skips_nonpositive() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![5.0])),
            Arc::new(Float64Array::from(vec![5.0])),
        ],
    )
    .unwrap();

    let cm_big = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: 12.5\n",
    );
    let cm_zero = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: 0\n",
    );
    let cm_neg = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: -3\n",
    );

    let scales = infer_scales(&batch, &cm_big, X_RANGE, Y_RANGE);

    let mut s_big = Scene::new();
    DotRenderer::default().render(&mut s_big, &batch, &cm_big, &scales, None);
    let (x0, x1, y0, y1) = scene_pixel_bounds(&s_big);
    assert!(
        ((x1 - x0) - 25.0).abs() < 0.2 && ((y1 - y0) - 25.0).abs() < 0.2,
        "expected 25px diameter circle for r=12.5, got w={} h={}",
        x1 - x0,
        y1 - y0
    );

    let mut s_zero = Scene::new();
    DotRenderer::default().render(&mut s_zero, &batch, &cm_zero, &scales, None);
    assert_eq!(s_zero.encoding().n_paths, 0, "r=0 must draw no dot");

    let mut s_neg = Scene::new();
    DotRenderer::default().render(&mut s_neg, &batch, &cm_neg, &scales, None);
    assert_eq!(s_neg.encoding().n_paths, 0, "r<0 must draw no dot");
}

#[test]
fn dot_column_r_uses_sqrt_scale_skips_null_or_nonpositive_and_sorts_largest_first() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("pop", DataType::Float64, true),
        Field::new("fill", DataType::Utf8, false),
    ]));
    // Positive values: 10, 40, 160 -> q25 of [0, -5, 10, 40, 160]?
    // Include one NULL, one 0, one negative, and 3 positive values with 4x ratios.
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0])),
            Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0])),
            Arc::new(Float64Array::from(vec![
                Some(10.0),
                Some(160.0),
                Some(40.0),
                Some(0.0),
                Some(-5.0),
                None,
            ])),
            Arc::new(StringArray::from(vec!["a", "b", "c", "d", "e", "f"])),
        ],
    )
    .unwrap();

    // Default Observable Plot sqrt scale (no rRange/rDomain).
    let cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n    \
         fill: fill\n",
    );
    let scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
    let r_scale = scales.get(Channel::R).expect("Channel::R scale inferred");
    assert!(
        matches!(r_scale, Scale::Sqrt { .. }),
        "expected Scale::Sqrt for r, got {r_scale:?}"
    );
    // Area proportional to value: r(40) == 2 * r(10), r(160) == 4 * r(10).
    let r10 = r_scale.map_f64(10.0);
    let r40 = r_scale.map_f64(40.0);
    let r160 = r_scale.map_f64(160.0);
    assert!(r10 > 0.0);
    assert!((r40 / r10 - 2.0).abs() < 1e-6, "r40={r40} r10={r10}");
    assert!((r160 / r10 - 4.0).abs() < 1e-6, "r160={r160} r10={r10}");

    // Render: only the 3 positive rows draw (0, -5, NULL skipped), ordered
    // descending by radius: row 1 (160, "b"), row 2 (40, "c"), row 0 (10, "a").
    let mut scene = Scene::new();
    DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
    assert_eq!(
        scene.encoding().n_paths,
        3,
        "only positive finite non-null r rows draw"
    );

    // Verify draw order via the categorical fill colours encoded into draw_data:
    // row 1 ("b") is drawn first, then row 2 ("c"), then row 0 ("a").
    let fill_scale = scales.get(Channel::Fill).expect("fill scale");
    let to_word = |cat: &str| {
        let [r, g, b, a] = fill_scale.map_colour(cat).unwrap();
        let rb = (r * 255.0).round() as u32;
        let gb = (g * 255.0).round() as u32;
        let bb = (b * 255.0).round() as u32;
        let ab = (a * 255.0).round() as u32;
        rb | (gb << 8) | (bb << 16) | (ab << 24)
    };
    assert_eq!(
        scene.encoding().draw_data,
        vec![to_word("b"), to_word("c"), to_word("a")],
        "largest bubble draws first so smaller bubbles render on top"
    );

    // An order the mark writes stands over it, and the rows come in that order.
    for order in ["sort: x", "sort: null", "reverse: true"] {
        let cm = parse_first_mark_cm(&format!(
            "plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    r: pop\n    \
             fill: fill\n    {order}\n"
        ));
        let mut scene = Scene::new();
        DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            scene.encoding().draw_data,
            vec![to_word("a"), to_word("b"), to_word("c")],
            "{order}"
        );
    }

    // Explicit rRange: [2, 10] anchors 0 -> 2 and max (160) -> 10.
    let cm_ranged = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n\
         rRange: [2, 10]\n",
    );
    let ranged_scales = infer_scales(&batch, &cm_ranged, X_RANGE, Y_RANGE);
    let rr = ranged_scales.get(Channel::R).expect("ranged r scale");
    assert!((rr.map_f64(0.0) - 2.0).abs() < 1e-6);
    assert!((rr.map_f64(160.0) - 10.0).abs() < 1e-6);
    assert!((rr.map_f64(40.0) - 6.0).abs() < 1e-6);

    // Explicit rDomain: [0, 100] + rRange: [0, 20]: 25 -> 10, 100 -> 20.
    let cm_domained = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n\
         rDomain: [0, 100]\nrRange: [0, 20]\n",
    );
    let dom_scales = infer_scales(&batch, &cm_domained, X_RANGE, Y_RANGE);
    let dr = dom_scales.get(Channel::R).expect("domained r scale");
    assert!((dr.map_f64(25.0) - 10.0).abs() < 1e-6);
    assert!((dr.map_f64(100.0) - 20.0).abs() < 1e-6);

    // Explicit rDomain without rRange derives range from positive-only h25 (25.0 -> 3 px),
    // so 100 maps to 3 * sqrt(100 / 25) = 6 px rather than clamping to 3 px.
    let cm_domain_only = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n\
         rDomain: [0, 100]\n",
    );
    let dom_only_scales = infer_scales(&batch, &cm_domain_only, X_RANGE, Y_RANGE);
    let dor = dom_only_scales
        .get(Channel::R)
        .expect("domain-only r scale");
    assert!(
        (dor.map_f64(25.0) - 3.0).abs() < 1e-6,
        "h25=25 maps to 3px: {}",
        dor.map_f64(25.0)
    );
    assert!(
        (dor.map_f64(100.0) - 6.0).abs() < 1e-6,
        "100 maps to 6px: {}",
        dor.map_f64(100.0)
    );
}

#[test]
fn dot_column_r_caps_skewed_default_radius_at_30px_and_uses_positive_q25() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("pop", DataType::Float64, false),
    ]));
    // Include zeros/negatives beside skewed positives (h25 = 1, max = 10_000).
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0])),
            Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0])),
            Arc::new(Float64Array::from(vec![
                -10.0, 0.0, 1.0, 1.0, 1.0, 2500.0, 10_000.0,
            ])),
        ],
    )
    .unwrap();

    let cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n",
    );
    let scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
    let r_scale = scales.get(Channel::R).expect("Channel::R scale inferred");
    // Uncapped 3 * sqrt(10_000 / 1) = 300 > 30, so Plot scales the range down to [0, 30].
    assert!(
        (r_scale.map_f64(10_000.0) - 30.0).abs() < 1e-6,
        "largest skewed bubble must cap at 30px, got {}",
        r_scale.map_f64(10_000.0)
    );
    assert!(
        (r_scale.map_f64(2_500.0) - 15.0).abs() < 1e-6,
        "quarter of max value must have half the radius (15px), got {}",
        r_scale.map_f64(2_500.0)
    );
}

#[test]
fn dot_unresolved_r_falls_back_to_default_radius_and_params_and_units_parse() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("name", DataType::Utf8, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0])),
            Arc::new(Float64Array::from(vec![3.0, 4.0])),
            Arc::new(StringArray::from(vec!["alpha", "beta"])),
        ],
    )
    .unwrap();

    // A text column, a missing column, and a count whose column is not in the
    // batch must still draw dots at DOT_RADIUS rather than blanking the layer.
    for spec in [
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: name\n",
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: no_such_col\n",
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: { count: }\n",
    ] {
        let parsed = parse_spec(spec, Format::Yaml).expect("spec parses");
        assert!(parsed.warnings.is_empty(), "{spec}: {:?}", parsed.warnings);
        let Some(Component::Plot(plot)) = &parsed.spec.root else {
            panic!("expected plot root");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("expected mark");
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &parsed.spec.params);
        let scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
        let mut scene = Scene::new();
        DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            scene.encoding().n_paths,
            2,
            "unresolved r must fall back to DOT_RADIUS instead of hiding dots: {spec}"
        );
    }

    // `pt` fontSize, numeric-string opacity, and `$param`-bound options resolve.
    let param_cm = parse_first_mark_cm(
        "params:\n  shift: 9\n  sz: 12pt\n  op: '0.5'\n\
         plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: name\n    \
         dx: $shift\n    dy: $shift\n    fontSize: $sz\n    opacity: $op\n",
    );
    assert_eq!(param_cm.dx(), Some(9.0));
    assert_eq!(param_cm.dy(), Some(9.0));
    assert!((param_cm.font_size().unwrap() - 16.0).abs() < 0.01);
    assert_eq!(param_cm.opacity(), Some(0.5));

    // `$param`-bound `r` resolves to a constant radius and draws the expected circle diameter.
    let dot_param_cm = parse_first_mark_cm(
        "params:\n  rad: 6\n\
         plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: $rad\n",
    );
    assert_eq!(dot_param_cm.literal(Channel::R), Some(6.0));
    let single_batch = RecordBatch::try_new(
        batch.schema(),
        vec![
            Arc::new(Float64Array::from(vec![1.0])),
            Arc::new(Float64Array::from(vec![3.0])),
            Arc::new(StringArray::from(vec!["alpha"])),
        ],
    )
    .unwrap();
    let dot_scales = infer_scales(&single_batch, &dot_param_cm, X_RANGE, Y_RANGE);
    let mut dot_scene = Scene::new();
    DotRenderer::default().render(
        &mut dot_scene,
        &single_batch,
        &dot_param_cm,
        &dot_scales,
        None,
    );
    let (x0, x1, y0, y1) = scene_pixel_bounds(&dot_scene);
    assert!(
        ((x1 - x0) - 12.0).abs() < 0.2 && ((y1 - y0) - 12.0).abs() < 0.2,
        "expected 12px diameter for r: $rad (6), got w={} h={}",
        x1 - x0,
        y1 - y0
    );
}

#[test]
fn sqrt_radius_scale_is_refused_under_sampling() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("pop", DataType::Float64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0])),
            Arc::new(Float64Array::from(vec![3.0, 4.0])),
            Arc::new(Float64Array::from(vec![10.0, 40.0])),
        ],
    )
    .unwrap();
    let cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n",
    );
    let scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
    assert_eq!(
        unrestorable_under_sampling(&scales, &UnsampledDomains::default()),
        vec![(Channel::R, Unrestorable::RadialAnchor)],
        "a sampled bubble plot with data-driven r must be refused rather than silently resized"
    );

    // When both rDomain and rRange are written explicitly, the radius scale
    // does not depend on the sample and stays allowed.
    let fixed_cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    r: pop\n\
         rDomain: [0, 100]\nrRange: [2, 16]\n",
    );
    let fixed_scales = infer_scales(&batch, &fixed_cm, X_RANGE, Y_RANGE);
    assert!(
        unrestorable_under_sampling(&fixed_scales, &UnsampledDomains::default()).is_empty(),
        "a bubble plot with both rDomain and rRange fixed must stay sampleable"
    );
}

#[test]
fn symbol_scale_is_refused_under_sampling_unless_domain_is_written() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("species", DataType::Utf8, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![1.0, 2.0])),
            Arc::new(Float64Array::from(vec![3.0, 4.0])),
            Arc::new(StringArray::from(vec!["adelie", "gentoo"])),
        ],
    )
    .unwrap();
    let inferred_cm = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    symbol: species\n",
    );
    let inferred_scales = infer_scales(&batch, &inferred_cm, X_RANGE, Y_RANGE);
    assert_eq!(
        unrestorable_under_sampling(&inferred_scales, &UnsampledDomains::default()),
        vec![(Channel::Symbol, Unrestorable::SymbolAnchor)],
        "a sampled dot plot with inferred symbol categories must be refused"
    );

    let explicit_cm = parse_first_mark_cm(
        "symbolDomain: [adelie, chinstrap, gentoo]\n\
         plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    symbol: species\n",
    );
    let explicit_scales = infer_scales(&batch, &explicit_cm, X_RANGE, Y_RANGE);
    assert!(
        unrestorable_under_sampling(&explicit_scales, &UnsampledDomains::default()).is_empty(),
        "a dot plot with explicit symbolDomain stays sampleable"
    );
}

/// The outline of each row `kind` draws, which is what it paints.
fn shapes(kind: MarkKind, batch: &RecordBatch, cm: &ChannelMap) -> Vec<BezPath> {
    let scales = infer_scales(batch, cm, X_RANGE, Y_RANGE);
    elements(kind, batch, cm, &scales)
        .into_iter()
        .map(|element| match element.outline {
            Outline::Filled(path) | Outline::Stroke { path, .. } => path,
            _ => panic!("{kind} draws paths"),
        })
        .collect()
}

/// A hexagon turned by a column turns row by row, and a row whose column is
/// empty is not drawn, as Plot leaves one out.
#[test]
fn a_hexagon_is_turned_by_a_column_and_by_a_number() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("turn", DataType::Float64, true),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![0.0, 5.0, 10.0])),
            Arc::new(Float64Array::from(vec![0.0, 5.0, 10.0])),
            Arc::new(Float64Array::from(vec![Some(0.0), Some(90.0), None])),
        ],
    )
    .unwrap();
    let sines = |rotate: &str| -> Vec<f64> {
        let cm = parse_first_mark_cm(&format!(
            "plot:\n  - mark: hexagon\n    data: {{ from: t }}\n    x: x\n    y: y\n    \
             rotate: {rotate}\n"
        ));
        // Its first corner is straight down from its middle until it is turned.
        shapes(MarkKind::Hexagon, &batch, &cm)
            .iter()
            .map(|path| {
                let middle = path.bounding_box().center();
                let Some(PathEl::MoveTo(corner)) = path.elements().first() else {
                    panic!("a hexagon starts at a corner");
                };
                let reach = *corner - middle;
                -reach.x / reach.hypot()
            })
            .collect()
    };
    let near = |got: Vec<f64>, want: &[f64]| {
        assert_eq!(got.len(), want.len(), "{got:?}");
        assert!(
            got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5),
            "{got:?}"
        );
    };
    near(sines("turn"), &[0.0, 1.0]);
    near(sines("90")[..1].to_vec(), &[1.0]);
}

/// `lengthScale: identity` draws a `length` column's numbers as pixels, where
/// the default scale makes the middle one twelve.
#[test]
fn a_vectors_length_is_in_pixels_when_the_plot_says_so() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
        Field::new("len", DataType::Float64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float64Array::from(vec![0.0, 5.0, 10.0])),
            Arc::new(Float64Array::from(vec![0.0, 5.0, 10.0])),
            Arc::new(Float64Array::from(vec![30.0, 30.0, 30.0])),
        ],
    )
    .unwrap();
    // The path of an unturned vector is as tall as it is long.
    let tall = |scale: &str| {
        let cm = parse_first_mark_cm(&format!(
            "plot:\n  - mark: vector\n    data: {{ from: t }}\n    x: x\n    y: y\n    \
             length: len\n{scale}"
        ));
        shapes(MarkKind::Vector, &batch, &cm)[0]
            .bounding_box()
            .height()
    };
    assert!((tall("") - 12.0).abs() < 0.1, "{}", tall(""));
    let pixels = tall("lengthScale: identity\n");
    assert!((pixels - 30.0).abs() < 0.1, "{pixels}");
}

#[test]
fn errorbar_x_sql_matches_reference_sql_and_athletes_fixture() {
    use brightfield_engine::{concat_batches, Engine};
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_sql::{collect_marks, plot_of_each_mark};

    let parquet = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../brightfield-conformance/vendor/mosaic-data/athletes.parquet"
    );
    let yaml = format!(
        "params:\n  ci: 0.95\n\
data:\n  athletesBatched:\n    file: '{parquet}'\n    select:\n      - '*'\n      - '10 * CEIL(ROW_NUMBER() OVER (PARTITION BY sport ORDER BY id) / 10) AS batch'\n    where: 'height IS NOT NULL'\n\
plot:\n  - mark: errorbarX\n    data: {{ from: athletesBatched, filter: 'batch <= 20' }}\n    ci: $ci\n    x: height\n    y: sport\n    stroke: sex\n    strokeWidth: 1\n    marker: tick\n    sort: {{ y: -x }}\n"
    );
    let parsed = parse_spec(&yaml, Format::Yaml).expect("parses");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let analysis = analyse_spec(&parsed.spec).expect("analyses");
    let mut session = Engine::new()
        .load_spec(parsed.spec.clone(), analysis, None)
        .expect("loads")
        .session;
    let batch = concat_batches(session.execute_all().remove(0).expect("exec")).expect("batch");
    let schema = batch.schema();
    assert!(schema.index_of("__avg__").is_ok(), "{schema:?}");
    assert!(schema.index_of("__se__").is_ok(), "{schema:?}");
    assert!(schema.index_of("sport").is_ok(), "{schema:?}");
    assert!(schema.index_of("sex").is_ok(), "{schema:?}");
    assert_eq!(batch.num_rows(), 56);

    // Compare against running the reference ErrorBar SQL directly in the same DuckDB session.
    let ref_batches = session
        .execute_uncached(
            "SELECT sport, sex, AVG(height) AS __avg__, \
             STDDEV_SAMP(height) / SQRT(COUNT(height)) AS __se__ \
             FROM athletesBatched WHERE height IS NOT NULL AND (batch <= 20) \
             GROUP BY sport, sex ORDER BY __avg__ DESC, sport ASC, sex ASC",
        )
        .expect("query ref sql");
    let ref_batch = concat_batches(ref_batches).expect("ref batch");
    assert_eq!(ref_batch.num_rows(), batch.num_rows());

    let got_avg = batch
        .column_by_name("__avg__")
        .unwrap()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let ref_avg = ref_batch
        .column_by_name("__avg__")
        .unwrap()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let got_se = batch
        .column_by_name("__se__")
        .unwrap()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let ref_se = ref_batch
        .column_by_name("__se__")
        .unwrap()
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let got_sport = batch
        .column_by_name("sport")
        .unwrap()
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    let ref_sport = ref_batch
        .column_by_name("sport")
        .unwrap()
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();

    for i in 0..batch.num_rows() {
        assert_eq!(got_sport.value(i), ref_sport.value(i), "row {i} sport");
        assert!(
            (got_avg.value(i) - ref_avg.value(i)).abs() < 1e-12,
            "row {i} avg"
        );
        assert!(
            (got_se.value(i) - ref_se.value(i)).abs() < 1e-12,
            "row {i} se"
        );
    }

    // Check against vendored athlete-height.json sport count and value range.
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../brightfield-conformance/vendor/mosaic-output/athlete-height.json"
    ))
    .expect("json");
    let expected_rows = fixture["plots"][0]["marks"][0]["data"]["rows"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(batch.num_rows(), expected_rows);
    let marks = collect_marks(&parsed.spec);
    let plots = plot_of_each_mark(&parsed.spec);
    let cm = ChannelMap::from_mark_in_spec(marks[0], plots[0], &parsed.spec.params);
    assert_eq!(cm.get(Channel::X), Some("__avg__"));
    assert_eq!(cm.get(Channel::Y), Some("sport"));
    assert_eq!(cm.get(Channel::Stroke), Some("sex"));
    let registry = brightfield_render::mark::default_renderers();
    let renderer = brightfield_render::mark::find_renderer(&registry, MarkKind::ErrorbarX)
        .expect("errorbarX renderer");
    let mut scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
    renderer.augment_scales(&mut scales, &batch, &cm, X_RANGE, Y_RANGE);
    let Scale::Band { categories, .. } = scales.get(Channel::Y).expect("y band") else {
        panic!("expected band scale on y");
    };
    assert_eq!(categories.len(), 28);
    assert_eq!(categories[0], "basketball");
    // Descending mean x order: first sport's max group mean >= last sport's max group mean.
    assert!(got_avg.value(0) > got_avg.value(batch.num_rows() - 1));
    // Value axis expands beyond mean range to cover [avg - z*se, avg + z*se].
    let x_scale = scales.get(Channel::X).expect("x scale");
    let min_avg = (0..batch.num_rows())
        .map(|i| got_avg.value(i))
        .fold(f64::INFINITY, f64::min);
    let max_avg = (0..batch.num_rows())
        .map(|i| got_avg.value(i))
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(x_scale.domain_min().unwrap() < min_avg);
    assert!(x_scale.domain_max().unwrap() > max_avg);
}

#[test]
fn errorbar_x_and_y_render_ci_param_markers_and_z() {
    use brightfield_engine::{concat_batches, Engine};
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_sql::{collect_marks, plot_of_each_mark};

    let render_width = |mark_name: &str, ci_expr: &str, param_ci: f64, extra: &str| {
        let yaml = format!(
            "params:\n  ci: {param_ci}\n\
data:\n  t:\n    - {{ grp: a, sub: p, val: 10 }}\n    - {{ grp: a, sub: p, val: 12 }}\n    - {{ grp: a, sub: p, val: 14 }}\n    - {{ grp: a, sub: q, val: 20 }}\n    - {{ grp: a, sub: q, val: 24 }}\n    - {{ grp: a, sub: q, val: 28 }}\n    - {{ grp: b, sub: p, val: 30 }}\n\
plot:\n  - mark: {mark_name}\n    data: {{ from: t }}\n    {xy}\n    ci: {ci_expr}\n    {extra}\n",
            xy = if mark_name == "errorbarX" {
                "x: val\n    y: grp"
            } else {
                "x: grp\n    y: val"
            }
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parses");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let analysis = analyse_spec(&parsed.spec).expect("analyses");
        let mut session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("loads")
            .session;
        let batch = concat_batches(session.execute_all().remove(0).expect("exec")).expect("batch");
        let marks = collect_marks(&parsed.spec);
        let plots = plot_of_each_mark(&parsed.spec);
        let cm = ChannelMap::from_mark_in_spec(marks[0], plots[0], &parsed.spec.params);
        let registry = brightfield_render::mark::default_renderers();
        let renderer = brightfield_render::mark::find_renderer(&registry, marks[0].kind)
            .expect("errorbar renderer");
        let mut scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
        renderer.augment_scales(&mut scales, &batch, &cm, X_RANGE, Y_RANGE);
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        let val_ch = if mark_name == "errorbarX" {
            Channel::X
        } else {
            Channel::Y
        };
        let scale = scales.get(val_ch).unwrap();
        let span = scale.domain_max().unwrap() - scale.domain_min().unwrap();
        (
            span,
            scene.encoding().path_data.len(),
            batch.num_rows(),
            elements(marks[0].kind, &batch, &cm, &scales).len(),
        )
    };

    let (span_50, paths_50, rows_50, elems_50) =
        render_width("errorbarX", "0.5", 0.5, "stroke: sub\n    marker: tick");
    let (span_95, paths_95, rows_95, elems_95) =
        render_width("errorbarX", "$ci", 0.95, "stroke: sub\n    marker: tick");
    let (span_99, paths_99, _, _) =
        render_width("errorbarX", "$ci", 0.99, "stroke: sub\n    marker: tick");
    assert_eq!(rows_50, 3); // (a,p), (a,q), (b,p) where (b,p) has count==1
    assert_eq!(rows_95, 3);
    assert_eq!(elems_50, 3);
    assert_eq!(elems_95, 3);
    assert!(
        span_50 < span_95 && span_95 < span_99,
        "{span_50} < {span_95} < {span_99}"
    );
    assert!(paths_50 > 0 && paths_95 > 0 && paths_99 > 0);

    // `z` groups without needing `stroke`.
    let (_, _, rows_z, elems_z) =
        render_width("errorbarY", "0.95", 0.95, "z: sub\n    marker: tick");
    assert_eq!(rows_z, 3);
    assert_eq!(elems_z, 3);
    let (_, _, rows_no_z, elems_no_z) = render_width("errorbarY", "0.95", 0.95, "");
    assert_eq!(rows_no_z, 2); // grp a, grp b
    assert_eq!(elems_no_z, 2);
}

#[test]
fn row_select_picks_expected_rows_per_series_and_facet_and_rejects_nearest() {
    let bad = parse_spec(
        "data:\n  t: [{ x: 1, y: 2 }]\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    select: nearestX\n",
        Format::Yaml,
    )
    .expect("parses");
    assert!(
        bad.warnings
            .iter()
            .any(|w| matches!(w, brightfield_spec::ParseWarning::UnconsumedMarkOption { key, .. } if key == "select")),
        "select: nearestX must still warn: {:?}",
        bad.warnings
    );

    let batch = RecordBatch::try_from_iter([
        (
            "x",
            Arc::new(Float64Array::from(vec![3.0, 1.0, 5.0, 4.0, 2.0, 6.0]))
                as arrow::array::ArrayRef,
        ),
        (
            "y",
            Arc::new(Float64Array::from(vec![20.0, 50.0, 10.0, 40.0, 5.0, 30.0])),
        ),
        (
            "grp",
            Arc::new(StringArray::from(vec!["a", "a", "a", "b", "b", "b"])),
        ),
        (
            "fx",
            Arc::new(StringArray::from(vec!["p", "p", "q", "p", "p", "q"])),
        ),
    ])
    .expect("batch");
    let base_scales = {
        let cm = parse_first_mark_cm(
            "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    z: grp\n",
        );
        infer_scales(&batch, &cm, X_RANGE, Y_RANGE)
    };
    // Groups by z=grp only: a -> [0(3,20), 1(1,50), 2(5,10)], b -> [3(4,40), 4(2,5), 5(6,30)].
    for (word, want) in [
        ("first", vec![0, 3]),
        ("last", vec![2, 5]),
        ("minX", vec![1, 4]),
        ("maxX", vec![2, 5]),
        ("minY", vec![2, 4]),
        ("maxY", vec![1, 3]),
    ] {
        let cm = parse_first_mark_cm(&format!(
            "plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    z: grp\n    select: {word}\n"
        ));
        let got: Vec<usize> = elements(MarkKind::Dot, &batch, &cm, &base_scales)
            .into_iter()
            .map(|e| e.row)
            .collect();
        assert_eq!(got, want, "select: {word}");
        let pts =
            brightfield_render::mark::row_points_for(MarkKind::Dot, &batch, &cm, &base_scales);
        let kept_pts: Vec<usize> = pts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.is_some().then_some(i))
            .collect();
        assert_eq!(kept_pts, want, "row_points_for select: {word}");
    }

    // With facet `fx`, groups are (a,p)=[0,1], (a,q)=[2], (b,p)=[3,4], (b,q)=[5].
    let cm_facet = parse_first_mark_cm(
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    z: grp\n    fx: fx\n    select: maxY\n",
    );
    let mut got: Vec<usize> = elements(MarkKind::Dot, &batch, &cm_facet, &base_scales)
        .into_iter()
        .map(|e| e.row)
        .collect();
    got.sort_unstable();
    assert_eq!(got, vec![1, 2, 3, 5]);
}

#[test]
fn regression_supports_ci_precision_and_z_end_to_end() {
    use brightfield_engine::{concat_batches, Engine};
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_sql::{collect_marks, plot_of_each_mark};

    let run = |extra: &str, ci_param: f64| {
        let yaml = format!(
            "params:\n  ci: {ci_param}\n\
data:\n  pts:\n    - {{ x: 1, y: 2, g: a }}\n    - {{ x: 2, y: 4, g: a }}\n    - {{ x: 3, y: 5, g: a }}\n    - {{ x: 4, y: 8, g: a }}\n    - {{ x: 5, y: 9, g: a }}\n    - {{ x: 1, y: 9, g: b }}\n    - {{ x: 2, y: 7, g: b }}\n    - {{ x: 3, y: 6, g: b }}\n    - {{ x: 4, y: 4, g: b }}\n    - {{ x: 5, y: 3, g: b }}\n\
plot:\n  - mark: regressionY\n    data: {{ from: pts }}\n    x: x\n    y: y\n    {extra}\n"
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parses");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let analysis = analyse_spec(&parsed.spec).expect("analyses");
        let mut session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("loads")
            .session;
        let batch = concat_batches(session.execute_all().remove(0).expect("exec")).expect("batch");
        let marks = collect_marks(&parsed.spec);
        let plots = plot_of_each_mark(&parsed.spec);
        let cm = ChannelMap::from_mark_in_spec(marks[0], plots[0], &parsed.spec.params);
        let registry = brightfield_render::mark::default_renderers();
        let renderer = brightfield_render::mark::find_renderer(&registry, MarkKind::RegressionY)
            .expect("regressionY");
        let mut scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
        renderer.augment_scales(&mut scales, &batch, &cm, X_RANGE, Y_RANGE);
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        (
            batch.num_rows(),
            scene.encoding().path_data.clone(),
            scene.encoding().draw_data.len(),
        )
    };

    let (rows_zero, _, draws_zero) = run("ci: 0", 0.95);
    assert_eq!(rows_zero, 1);
    assert_eq!(draws_zero, 1, "ci: 0 must hide the confidence band");

    let (_, path_50, draws_50) = run("ci: $ci", 0.5);
    let (_, path_95, draws_95) = run("ci: $ci", 0.95);
    assert_eq!(draws_50, 2);
    assert_eq!(draws_95, 2);
    assert_ne!(
        path_50, path_95,
        "different ci params must change band width"
    );

    let (_, path_coarse, _) = run("precision: 40", 0.95);
    let (_, path_fine, _) = run("precision: 2", 0.95);
    assert!(
        path_fine.len() > path_coarse.len(),
        "finer precision must sample more points"
    );

    let (rows_z, _, draws_z) = run("z: g", 0.95);
    assert_eq!(rows_z, 2);
    assert_eq!(draws_z, 4, "two groups draw two lines and two bands");
}

#[test]
fn errorbar_x_ci_zero_literal_and_param_produce_zero_width_intervals() {
    use brightfield_engine::{concat_batches, Engine};
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_sql::{collect_marks, plot_of_each_mark};

    for (ci_expr, param_val) in [("0", "0.95"), ("$ci", "0.0")] {
        let yaml = format!(
            "params:\n  ci: {param_val}\n\
data:\n  t:\n    - {{ grp: a, val: 10 }}\n    - {{ grp: a, val: 14 }}\n    - {{ grp: a, val: 18 }}\n\
plot:\n  - mark: errorbarX\n    data: {{ from: t }}\n    x: val\n    y: grp\n    ci: {ci_expr}\n"
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parses");
        assert!(
            parsed.warnings.is_empty(),
            "ci={ci_expr} param={param_val}: {:?}",
            parsed.warnings
        );
        let analysis = analyse_spec(&parsed.spec).expect("analyses");
        let mut session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("loads")
            .session;
        let batch = concat_batches(session.execute_all().remove(0).expect("exec")).expect("batch");
        let marks = collect_marks(&parsed.spec);
        let plots = plot_of_each_mark(&parsed.spec);
        let cm = ChannelMap::from_mark_in_spec(marks[0], plots[0], &parsed.spec.params);
        let registry = brightfield_render::mark::default_renderers();
        let renderer = brightfield_render::mark::find_renderer(&registry, MarkKind::ErrorbarX)
            .expect("errorbarX renderer");
        let mut scales = infer_scales(&batch, &cm, X_RANGE, Y_RANGE);
        renderer.augment_scales(&mut scales, &batch, &cm, X_RANGE, Y_RANGE);
        let x_scale = scales.get(Channel::X).expect("x scale");
        assert!(
            (x_scale.domain_min().unwrap() - 14.0).abs() < 1e-12
                && (x_scale.domain_max().unwrap() - 14.0).abs() < 1e-12,
            "ci={ci_expr} param={param_val} must yield [14, 14], got [{:?}, {:?}]",
            x_scale.domain_min(),
            x_scale.domain_max()
        );
    }
}

#[test]
fn errorbar_x_filter_by_recomputes_avg_and_se() {
    use brightfield_engine::{concat_batches, Engine};
    use brightfield_spec::analysis::{analyse_spec, ComponentPath};
    use brightfield_sql::ir::Predicate;

    let yaml = "params:\n  sel: { select: single }\n\
data:\n  t:\n    - { grp: a, val: 10 }\n    - { grp: a, val: 20 }\n    - { grp: a, val: 30 }\n    - { grp: a, val: 40 }\n\
plot:\n  - mark: errorbarX\n    data: { from: t, filterBy: $sel }\n    x: val\n    y: grp\n";
    let parsed = parse_spec(yaml, Format::Yaml).expect("parses");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let analysis = analyse_spec(&parsed.spec).expect("analyses");
    let mut session = Engine::new()
        .load_spec(parsed.spec.clone(), analysis, None)
        .expect("loads")
        .session;
    let initial = concat_batches(session.execute_all().remove(0).expect("exec")).expect("batch");
    let avg_of = |b: &RecordBatch| {
        b.column_by_name("__avg__")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap()
            .value(0)
    };
    let se_of = |b: &RecordBatch| {
        b.column_by_name("__se__")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap()
            .value(0)
    };
    assert!((avg_of(&initial) - 25.0).abs() < 1e-12);

    let results = session.propagate_selection(
        "sel",
        ComponentPath("root/input[slider]".to_string()),
        Predicate::Expr("\"val\" >= 20".to_string()),
    );
    assert_eq!(results.len(), 1);
    let filtered = concat_batches(results[0].1.as_ref().expect("filtered").clone()).expect("batch");
    assert!((avg_of(&filtered) - 30.0).abs() < 1e-12);
    // stddev_samp([20, 30, 40]) / sqrt(3) = 10 / sqrt(3).
    assert!((se_of(&filtered) - (10.0 / 3.0_f64.sqrt())).abs() < 1e-12);
}

#[test]
fn binned_histogram_filled_by_its_binned_column_draws_bars() {
    use brightfield_engine::{concat_batches, Engine};
    use brightfield_render::ink::ChartInk;
    use brightfield_render::layout::ChartLayout;
    use brightfield_render::mark::{RectKind, RectRenderer};
    use brightfield_render::scale::{ColourOverride, PinnedDomains};
    use brightfield_render::scene::{draw_plot, ChartData, PlotOptions, UnsampledDomains};
    use brightfield_render::title::ResolvedTitles;
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::layout::{AxesSettings, AxisEnds, AxisReverse};

    for channel in ["fill: rating", "z: rating"] {
        let yaml = format!(
            "data:
  t:
    - {{ rating: 1.0 }}
    - {{ rating: 2.0 }}
    - {{ rating: 2.5 }}
    - {{ rating: 4.0 }}
    - {{ rating: 5.0 }}
plot:
  - mark: rectY
    data: {{ from: t }}
    x: {{ bin: rating }}
    y: {{ count: }}
    {channel}
"
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&parsed.spec).expect("analyses");
        let mut session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("loads")
            .session;
        let batch = concat_batches(session.execute_all().remove(0).expect("exec")).expect("batch");
        assert!(batch.num_rows() > 0, "{channel} produced empty batch");
        assert!(
            batch.column_by_name("__bf_stack_y1").is_some()
                && batch.column_by_name("__bf_stack_y2").is_some(),
            "{channel} must emit stack columns matching bind_stacked_value_axis"
        );

        let Some(Component::Plot(plot)) = &parsed.spec.root else {
            panic!("expected plot");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("expected mark");
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &parsed.spec.params);
        let renderer = RectRenderer { kind: RectKind::Y };
        let entry = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout: ChartLayout::new(400.0, 260.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let opts = PlotOptions {
            draw_inline_legend: false,
            titles: &ResolvedTitles::default(),
            domains: &UnsampledDomains::default(),
            pins: &PinnedDomains::default(),
            axes: &AxesSettings::default(),
            clip: None,
            axis_ends: AxisEnds::default(),
            axis_reverse: AxisReverse::default(),
            colour_override: &ColourOverride::default(),
            colour_reverse: false,
            ink: ChartInk::LIGHT,
            strip_chrome: true,
            facets: None,
        };
        let drawn = draw_plot(&[&entry], &opts);
        assert!(
            drawn.blank.is_empty(),
            "binned rectY with `{channel}` must draw bars, not go blank"
        );
    }
}

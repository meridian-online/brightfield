//! End-to-end tests for explicit axis and grid marks (`axisX`, `axisY`,
//! `axisFx`, `axisFy`, `gridX`, `gridY`, `gridFx`, `gridFy`) and the implicit
//! axis/grid suppression rule.

use brightfield_engine::{concat_batches, Engine, RecordBatch};
use brightfield_render::channel::ChannelMap;
use brightfield_render::facet::{FacetGrid, FacetValues, HeldPanels, MeasuredFacets};
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::ChartLayout;
use brightfield_render::mark::{default_renderers, find_renderer, MarkRenderer};
use brightfield_render::scale::{ColourOverride, PinnedDomain, PinnedDomains};
use brightfield_render::scene::{
    draw_plot, plot_axis_targets, small_charts, ChartData, DrawnPlot, PlotOptions, UnsampledDomains,
};
use brightfield_render::title::{resolve_titles, ResolvedTitles};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::{Component, PlotNode};
use brightfield_spec::layout::{
    read_axes_settings, read_facet_settings, resolve_plot_clip_in, resolve_plot_insets,
    resolve_plot_margins, AxisEnds, DomainReading,
};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, Format, ImplStatus};
use brightfield_sql::{collect_marks, plot_of_each_mark};
use vello::Scene;

fn scene_fingerprint(scene: &Scene) -> (usize, usize, Vec<u32>, Vec<u32>, Vec<String>, Vec<u32>) {
    let enc = scene.encoding();
    (
        enc.path_tags.len(),
        enc.draw_tags.len(),
        enc.path_data.clone(),
        enc.draw_data.clone(),
        enc.resources
            .glyph_runs
            .iter()
            .map(|r| format!("{} {:?}", r.font_size.to_bits(), r.transform))
            .collect::<Vec<_>>(),
        enc.resources
            .glyphs
            .iter()
            .map(|g| g.id)
            .collect::<Vec<_>>(),
    )
}

fn first_plot(spec: &brightfield_spec::Spec) -> Option<&PlotNode> {
    match &spec.root {
        Some(Component::Plot(p)) => Some(p),
        _ => None,
    }
}

fn render_spec(src: &str) -> (DrawnPlot, brightfield_render::axis::PlotAxes, Vec<MarkKind>) {
    render_spec_inner(src, false)
}

fn render_spec_with_titles(
    src: &str,
) -> (DrawnPlot, brightfield_render::axis::PlotAxes, Vec<MarkKind>) {
    render_spec_inner(src, true)
}

fn render_spec_inner(
    src: &str,
    with_titles: bool,
) -> (DrawnPlot, brightfield_render::axis::PlotAxes, Vec<MarkKind>) {
    let parsed = parse_spec(src, Format::Yaml).expect("spec parses");
    let analysis = analyse_spec(&parsed.spec).expect("spec analyses");
    let engine = Engine::new();
    let mut session = engine
        .load_spec(parsed.spec.clone(), analysis, None)
        .expect("spec loads")
        .session;
    let results = session.execute_all();
    assert_eq!(results.len(), collect_marks(&parsed.spec).len());
    let batches: Vec<RecordBatch> = results
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let parts = r.unwrap_or_else(|e| panic!("mark {i} failed to execute: {e}"));
            concat_batches(parts).unwrap_or_else(|| panic!("mark {i} returned empty batch list"))
        })
        .collect();

    let marks = collect_marks(&parsed.spec);
    let plots = plot_of_each_mark(&parsed.spec);
    let kinds: Vec<MarkKind> = marks.iter().map(|m| m.kind).collect();
    let plot = first_plot(&parsed.spec);
    let maps: Vec<ChannelMap> = marks
        .iter()
        .zip(&plots)
        .map(|(m, p)| ChannelMap::from_mark_in_spec(m, *p, &parsed.spec.params))
        .collect();

    let width = plot
        .and_then(|p| p.attributes.get("width"))
        .and_then(|v| match v {
            brightfield_spec::ast::SpecValue::Integer(n) => Some(*n as f64),
            brightfield_spec::ast::SpecValue::Float(f) => Some(*f),
            _ => None,
        })
        .unwrap_or(640.0);
    let height = plot
        .and_then(|p| p.attributes.get("height"))
        .and_then(|v| match v {
            brightfield_spec::ast::SpecValue::Integer(n) => Some(*n as f64),
            brightfield_spec::ast::SpecValue::Float(f) => Some(*f),
            _ => None,
        })
        .unwrap_or(400.0);
    let mut layout = ChartLayout::new(width, height);
    if let Some(p) = plot {
        let declared_margins = resolve_plot_margins(p);
        layout = ChartLayout::with_margins(
            width,
            height,
            layout.margins.with_declared(declared_margins),
        );
        let declared_insets = resolve_plot_insets(p);
        layout.insets = brightfield_render::layout::Insets {
            left: declared_insets.left.unwrap_or(0.0),
            right: declared_insets.right.unwrap_or(0.0),
            top: declared_insets.top.unwrap_or(0.0),
            bottom: declared_insets.bottom.unwrap_or(0.0),
        }
        .fit_in(layout.plot_width(), layout.plot_height());
    }

    let mut pins = PinnedDomains::default();
    if let Some(p) = plot {
        let domains = brightfield_spec::layout::read_domains_in(p, &parsed.spec.params);
        if let DomainReading::Ends { lo, hi, .. } = domains.x {
            pins.x = Some(PinnedDomain::Linear(lo, hi));
            pins.x_written = Some((lo, hi));
        }
        if let DomainReading::Ends { lo, hi, .. } = domains.y {
            pins.y = Some(PinnedDomain::Linear(lo, hi));
            pins.y_written = Some((lo, hi));
        }
    }

    let registry = default_renderers();
    let renderers: Vec<&dyn MarkRenderer> = kinds
        .iter()
        .map(|k| {
            find_renderer(&registry, *k).unwrap_or_else(|| panic!("no renderer for {k}"))
                as &dyn MarkRenderer
        })
        .collect();
    let axes_settings = plot
        .map(|p| read_axes_settings(p, &parsed.spec.params))
        .unwrap_or_default();
    let entries_in = |layout: ChartLayout| -> Vec<ChartData<'_>> {
        batches
            .iter()
            .zip(&maps)
            .zip(&renderers)
            .map(|((batch, channel_map), renderer)| ChartData {
                batch,
                channel_map,
                renderer: *renderer,
                layout,
                view_extent: None,
                highlight: None,
                sample: None,
                beyond_frame: false,
            })
            .collect()
    };
    let facet_values = small_charts(
        &entries_in(layout).iter().collect::<Vec<_>>(),
        &MeasuredFacets::default(),
        plot.map(|p| read_facet_settings(p, &parsed.spec.params))
            .unwrap_or_default(),
        &HeldPanels::default(),
        &axes_settings,
    );
    let facet_grid = facet_values.map(|values| {
        let grown = ChartLayout::with_margins_and_insets(
            layout.width,
            layout.height,
            values.grow_margins(layout.margins, layout.width),
            layout.insets,
        );
        FacetGrid::new(values, grown)
    });
    let panel_layout = facet_grid.as_ref().map_or(layout, |g| g.panel_layout(0, 0));

    let entries = entries_in(panel_layout);
    let refs: Vec<&ChartData<'_>> = entries.iter().collect();

    let axis_reverse = plot
        .map(|p| brightfield_spec::layout::resolve_axis_reverse_in(p, &parsed.spec.params))
        .unwrap_or_default();
    let map_refs: Vec<&ChannelMap> = maps.iter().collect();
    let titles = if with_titles {
        plot.map(|p| resolve_titles(p, &map_refs, (true, true)))
            .unwrap_or_default()
    } else {
        ResolvedTitles::default()
    };
    let opts = PlotOptions {
        draw_inline_legend: false,
        titles: &titles,
        domains: &UnsampledDomains::default(),
        pins: &pins,
        axes: &axes_settings,
        clip: plot.and_then(|p| resolve_plot_clip_in(p, &parsed.spec.params)),
        axis_ends: AxisEnds::default(),
        axis_reverse,
        colour_override: &ColourOverride::default(),
        colour_reverse: false,
        ink: ChartInk::LIGHT,
        strip_chrome: false,
        facets: facet_grid.as_ref(),
    };
    let drawn = draw_plot(&refs, &opts);
    let axes = plot_axis_targets(&refs, &titles, &axes_settings, &drawn.scales);
    (drawn, axes, kinds)
}

#[test]
fn all_eight_axis_and_grid_marks_are_implemented_and_registered() {
    let registry = default_renderers();
    for kind in [
        MarkKind::AxisX,
        MarkKind::AxisY,
        MarkKind::AxisFx,
        MarkKind::AxisFy,
        MarkKind::GridX,
        MarkKind::GridY,
        MarkKind::GridFx,
        MarkKind::GridFy,
    ] {
        assert_eq!(kind.status(), ImplStatus::Implemented, "{kind}");
        assert!(kind.draws_a_summary(), "{kind} must not pick as data rows");
        let renderer =
            find_renderer(&registry, kind).unwrap_or_else(|| panic!("no renderer for {kind}"));
        let is_axis = matches!(
            kind,
            MarkKind::AxisX | MarkKind::AxisY | MarkKind::AxisFx | MarkKind::AxisFy
        );
        assert_eq!(renderer.clips_to_plot(), !is_axis, "{kind} clip contract");
    }
}

#[test]
fn axes_yaml_renders_all_six_marks_with_no_blank_layers() {
    let path = format!(
        "{}/../brightfield-spec/vendor/mosaic-specs/yaml/axes.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let src = std::fs::read_to_string(&path).expect("read axes.yaml");
    let (drawn, axes, kinds) = render_spec(&src);
    assert_eq!(
        kinds,
        vec![
            MarkKind::GridY,
            MarkKind::AxisY,
            MarkKind::AxisY,
            MarkKind::AxisX,
            MarkKind::GridX,
            MarkKind::RuleY,
        ]
    );
    assert!(
        drawn.blank.is_empty(),
        "every mark in axes.yaml must draw visibly, blank indices: {:?}",
        drawn.blank
    );
    assert!(drawn
        .scales
        .get(brightfield_render::channel::Channel::X)
        .is_some());
    assert!(drawn
        .scales
        .get(brightfield_render::channel::Channel::Y)
        .is_some());
    assert!(
        axes.x.is_none(),
        "explicit axisX suppresses implicit x-axis target"
    );
    assert!(
        axes.y.is_none(),
        "explicit axisY suppresses implicit y-axis target"
    );
}

#[test]
fn explicit_axis_x_suppresses_implicit_unless_plot_sets_x_axis() {
    let data = "data:\n  t: [{ x: 1, y: 10 }, { x: 5, y: 50 }, { x: 9, y: 90 }]\n";

    let implicit_only =
        format!("{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n");
    let (drawn_implicit, axes_implicit, _) = render_spec(&implicit_only);
    assert!(axes_implicit.x.is_some());
    assert!(axes_implicit.y.is_some());

    let explicit_suppresses = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, tickSize: 0 }}\n"
    );
    let (drawn_suppressed, axes_suppressed, _) = render_spec(&explicit_suppresses);
    assert!(drawn_suppressed.blank.is_empty());
    assert!(
        axes_suppressed.x.is_none(),
        "explicit axisX must suppress plot's implicit x axis when xAxis is unset"
    );
    assert!(axes_suppressed.y.is_some(), "y axis stays implicit");

    let explicit_both = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, anchor: top, tickSize: 0 }}\nxAxis: bottom\n"
    );
    let (drawn_both, axes_both, _) = render_spec(&explicit_both);
    assert!(drawn_both.blank.is_empty());
    assert!(
        axes_both.x.is_some(),
        "when plot sets xAxis explicitly, both implicit and explicit x axes draw"
    );

    let x_axis_null_alone =
        format!("{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\nxAxis: null\n");
    let (drawn_null_alone, axes_null_alone, _) = render_spec(&x_axis_null_alone);
    assert!(
        axes_null_alone.x.is_none(),
        "xAxis: null takes the plot's own x axis away with no mark to draw one"
    );
    assert!(axes_null_alone.y.is_some(), "and leaves its y axis");
    assert_ne!(
        scene_fingerprint(&drawn_null_alone.scene),
        scene_fingerprint(&drawn_implicit.scene)
    );

    let x_axis_null_with_explicit = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, tickSize: 0 }}\nxAxis: null\n"
    );
    let (drawn_null_with_explicit, axes_null_with_explicit, _) =
        render_spec(&x_axis_null_with_explicit);
    assert!(drawn_null_with_explicit.blank.is_empty());
    assert!(
        axes_null_with_explicit.x.is_none(),
        "xAxis: null with explicit axisX draws no implicit x axis"
    );
    assert_ne!(
        scene_fingerprint(&drawn_both.scene),
        scene_fingerprint(&drawn_suppressed.scene)
    );
}

#[test]
fn explicit_grid_x_suppresses_implicit_unless_plot_sets_x_grid() {
    let data = "data:\n  t: [{ x: 1, y: 10 }, { x: 5, y: 50 }, { x: 9, y: 90 }]\n";
    let with_grid_off = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: gridX, strokeDasharray: '2 2' }}\nxGrid: false\n"
    );
    let with_grid_auto = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: gridX, strokeDasharray: '2 2' }}\n"
    );
    let with_grid_on = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: gridX, strokeDasharray: '2 2' }}\nxGrid: true\n"
    );
    let (off, _, _) = render_spec(&with_grid_off);
    let (auto, _, _) = render_spec(&with_grid_auto);
    let (on, _, _) = render_spec(&with_grid_on);
    assert_eq!(
        scene_fingerprint(&off.scene),
        scene_fingerprint(&auto.scene),
        "explicit gridX with unset xGrid must suppress the implicit x grid"
    );
    assert_ne!(
        scene_fingerprint(&auto.scene),
        scene_fingerprint(&on.scene),
        "explicit xGrid: true draws both implicit and explicit x grids"
    );
}

#[test]
fn faceted_plot_draws_axis_fy_and_grid_fx_and_suppresses_implicit_fy_names() {
    let src = "data:\n  t:\n    - { x: 1, y: 10, col: A, row: R1 }\n    - { x: 2, y: 20, col: B, row: R1 }\n    - { x: 3, y: 30, col: A, row: R2 }\n    - { x: 4, y: 40, col: B, row: R2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y, fx: col, fy: row }\n  - { mark: gridFx, strokeDasharray: '3 2' }\n  - { mark: axisFy, anchor: right, label: Row, labelAnchor: center }\n";
    let (drawn, _, _) = render_spec(src);
    assert!(
        drawn.blank.is_empty(),
        "gridFx and axisFy must draw on faceted plot: {:?}",
        drawn.blank
    );
    assert!(drawn.split_axes.is_some());

    let implicit_only = "data:\n  t:\n    - { x: 1, y: 10, col: A, row: R1 }\n    - { x: 2, y: 20, col: B, row: R1 }\n    - { x: 3, y: 30, col: A, row: R2 }\n    - { x: 4, y: 40, col: B, row: R2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y, fx: col, fy: row }\n";
    let (plain, _, _) = render_spec(implicit_only);
    assert_ne!(
        scene_fingerprint(&drawn.scene),
        scene_fingerprint(&plain.scene)
    );

    let with_explicit_fy_axis = "data:\n  t:\n    - { x: 1, y: 10, col: A, row: R1 }\n    - { x: 2, y: 20, col: B, row: R1 }\n    - { x: 3, y: 30, col: A, row: R2 }\n    - { x: 4, y: 40, col: B, row: R2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y, fx: col, fy: row }\n  - { mark: axisFy, anchor: left, dx: -10 }\nfyAxis: right\n";
    let (both, _, _) = render_spec(with_explicit_fy_axis);
    let with_unset_fy_axis = "data:\n  t:\n    - { x: 1, y: 10, col: A, row: R1 }\n    - { x: 2, y: 20, col: B, row: R1 }\n    - { x: 3, y: 30, col: A, row: R2 }\n    - { x: 4, y: 40, col: B, row: R2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y, fx: col, fy: row }\n  - { mark: axisFy, anchor: left, dx: -10 }\n";
    let (suppressed, _, _) = render_spec(with_unset_fy_axis);
    assert_ne!(
        scene_fingerprint(&both.scene),
        scene_fingerprint(&suppressed.scene),
        "setting fyAxis explicitly keeps implicit fy names alongside explicit axisFy"
    );
}

#[test]
fn axis_mark_options_visibly_change_output() {
    let base = |extra: &str| {
        format!(
            "data:\n  t: [{{ x: 0, y: 0 }}, {{ x: 100, y: 100 }}]\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, {extra} }}\n"
        )
    };
    let (default_drawn, _, _) = render_spec(&base("anchor: bottom"));
    let default_fp = scene_fingerprint(&default_drawn.scene);
    for (name, extra) in [
        ("anchor top", "anchor: top"),
        ("tickSize 0", "anchor: bottom, tickSize: 0"),
        ("tickPadding", "anchor: bottom, tickPadding: 14"),
        ("tickRotate", "anchor: bottom, tickRotate: 45"),
        ("ticks count", "anchor: bottom, ticks: 2"),
        ("ticks array", "anchor: bottom, ticks: [10, 50, 90]"),
        ("tickFormat", "anchor: bottom, tickFormat: '.1f'"),
        ("label", "anchor: bottom, label: Distance"),
        (
            "labelAnchor",
            "anchor: bottom, label: Distance, labelAnchor: right",
        ),
        (
            "labelArrow",
            "anchor: bottom, label: Distance, labelArrow: right",
        ),
        (
            "labelOffset",
            "anchor: bottom, label: Distance, labelOffset: 42",
        ),
        ("dx", "anchor: bottom, dx: 12"),
        ("dy", "anchor: bottom, dy: -8"),
        ("lineAnchor", "anchor: bottom, lineAnchor: bottom"),
        ("strokeDasharray", "anchor: bottom, strokeDasharray: '4 2'"),
    ] {
        let (drawn, _, _) = render_spec(&base(extra));
        assert!(drawn.blank.is_empty(), "{name} drew blank");
        assert_ne!(
            scene_fingerprint(&drawn.scene),
            default_fp,
            "{name} did not change the rendered scene"
        );
    }
    let (with_label, _, _) = render_spec(&base("anchor: bottom, label: Distance"));
    let label_fp = scene_fingerprint(&with_label.scene);
    for (name, extra) in [
        (
            "labelAnchor right vs center",
            "anchor: bottom, label: Distance, labelAnchor: right",
        ),
        (
            "labelArrow right vs none",
            "anchor: bottom, label: Distance, labelArrow: right",
        ),
        (
            "labelOffset 42 vs default",
            "anchor: bottom, label: Distance, labelOffset: 42",
        ),
    ] {
        let (drawn, _, _) = render_spec(&base(extra));
        assert_ne!(
            scene_fingerprint(&drawn.scene),
            label_fp,
            "{name} did not change the rendered label"
        );
    }
}

#[test]
fn walmart_openings_parses_axis_fy_without_mark_cannot_project_warning() {
    let path = format!(
        "{}/../brightfield-spec/vendor/mosaic-specs/yaml/walmart-openings.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let src = std::fs::read_to_string(&path).expect("read walmart-openings.yaml");
    let parsed = parse_spec(&src, Format::Yaml).expect("walmart-openings parses");
    assert!(
        !parsed.warnings.iter().any(|w| matches!(
            w,
            brightfield_spec::ParseWarning::MarkCannotProject { mark, .. }
                | brightfield_spec::ParseWarning::Unimplemented { name: mark, .. }
                if mark == "axisFy"
        )),
        "axisFy must not warn as unimplemented or unprojectable: {:?}",
        parsed.warnings
    );
}

#[test]
fn grid_with_oversized_insets_and_single_bound_does_not_panic() {
    let src = "data:\n  t: [{ x: 1, y: 10 }, { x: 5, y: 50 }, { x: 9, y: 90 }]\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\n  - { mark: gridX, data: { from: t }, y1: y, insetTop: 500, insetBottom: 500 }\n  - { mark: gridY, data: { from: t }, x1: x, insetLeft: 500, insetRight: 500 }\nheight: 200\nwidth: 200\n";
    let (drawn, _, _) = render_spec(src);
    assert!(
        drawn.blank.contains(&1) && drawn.blank.contains(&2),
        "collapsed grid spans should skip drawing without panicking: {:?}",
        drawn.blank
    );
}

#[test]
fn ticks_and_tick_spacing_are_bounded_at_max_tick_count() {
    let huge_ticks = "data:\n  t: [{ x: 0, y: 0 }, { x: 10, y: 10 }]\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\n  - { mark: axisX, ticks: 1000000000 }\n";
    let parsed = parse_spec(huge_ticks, Format::Yaml).expect("parses");
    assert!(
        parsed.warnings.iter().any(|w| matches!(
            w,
            brightfield_spec::ParseWarning::UnconsumedMarkOption { mark, key }
                if mark == "axisX" && key == "ticks"
        )),
        "ticks above MAX_TICK_COUNT must warn: {:?}",
        parsed.warnings
    );
    let plot = first_plot(&parsed.spec);
    let mark = collect_marks(&parsed.spec)[1];
    let cm = ChannelMap::from_mark_in_spec(mark, plot, &parsed.spec.params);
    assert_eq!(
        cm.axis_mark().and_then(|am| am.options.axis.ticks.clone()),
        None,
        "huge ticks count must be rejected in ChannelMap"
    );

    let tiny_spacing = "data:\n  t: [{ x: 0, y: 0 }, { x: 10, y: 10 }]\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\n  - { mark: axisX, tickSpacing: 0.000001 }\n";
    let (drawn, _, _) = render_spec(tiny_spacing);
    assert!(drawn.blank.is_empty());
    assert!(
        drawn.scene.encoding().resources.glyph_runs.len()
            <= brightfield_spec::layout::MAX_TICK_COUNT + 4,
        "tiny tickSpacing must stay capped at MAX_TICK_COUNT"
    );
}

#[test]
fn axis_y_label_arrow_auto_respects_screen_y_and_reverse() {
    let drawn = |mark: &str, plot: &str| {
        let spec = format!(
            "data:\n  t: [{{ x: 0, y: 0 }}, {{ x: 10, y: 10 }}]\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisY, label: Value, {mark} }}\n{plot}"
        );
        scene_fingerprint(&render_spec(&spec).0.scene)
    };
    // A centred title is turned a quarter to the left, so the arrow that points
    // up the page is the one written pointing right.
    let reversed = "yReverse: true\n";
    let auto = drawn("labelArrow: auto", "");
    assert_eq!(
        auto,
        drawn("labelArrow: right", ""),
        "values rise up the page"
    );
    assert_ne!(auto, drawn("labelArrow: left", ""));
    assert_eq!(
        drawn("labelArrow: auto", reversed),
        drawn("labelArrow: left", reversed),
        "values rise down the page"
    );
    // One in a corner is written across, so its arrow points as it reads.
    let corner = drawn("labelAnchor: top, labelArrow: auto", "");
    assert_eq!(corner, drawn("labelAnchor: top, labelArrow: up", ""));
    assert_ne!(corner, drawn("labelAnchor: top, labelArrow: down", ""));
}

#[test]
fn numeric_ticks_on_band_scale_resolve_via_category_names() {
    let mut scales = brightfield_render::scale::ScaleSet::in_ink(ChartInk::LIGHT);
    scales.insert(
        brightfield_render::channel::Channel::X,
        brightfield_render::scale::Scale::Band {
            categories: vec!["2000".into(), "2010".into(), "2020".into()],
            range_start: 40.0,
            range_end: 340.0,
            padding: 0.1,
            spacing: None,
        },
    );
    scales.insert(
        brightfield_render::channel::Channel::Y,
        brightfield_render::scale::Scale::Linear {
            domain_min: 0.0,
            domain_max: 10.0,
            range_start: 200.0,
            range_end: 20.0,
            tuning: Default::default(),
        },
    );
    let parsed = parse_spec(
        "plot:\n  - { mark: axisX, ticks: [2000, 2020, 9999] }\n",
        Format::Yaml,
    )
    .expect("parses");
    let mark = collect_marks(&parsed.spec)[0];
    let cm = ChannelMap::from_mark(mark);
    let batch = RecordBatch::new_empty(std::sync::Arc::new(arrow::datatypes::Schema::empty()));
    let registry = default_renderers();
    let renderer = find_renderer(&registry, MarkKind::AxisX).expect("axisX renderer");
    let mut scene = Scene::new();
    renderer.render(&mut scene, &batch, &cm, &scales, None);
    // Exactly 2 mapped categories (`2000` and `2020`); `9999` is skipped.
    assert_eq!(scene.encoding().resources.glyph_runs.len(), 2);
}

#[test]
fn inline_data_array_on_axis_x_draws_exact_tick_values() {
    let src = "data:\n  t: [{ x: 0, y: 0 }, { x: 100, y: 100 }]\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\n  - { mark: axisX, data: [10, 50, 90] }\n";
    let (drawn, _, _) = render_spec(src);
    assert!(drawn.blank.is_empty());
    let src_no_x = "data:\n  t: [{ x: 0, y: 0 }, { x: 100, y: 100 }]\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\n  - { mark: axisX, ticks: 0 }\n";
    let (no_x, _, _) = render_spec(src_no_x);
    let x_glyph_runs = drawn.scene.encoding().resources.glyph_runs.len()
        - no_x.scene.encoding().resources.glyph_runs.len();
    assert_eq!(
        x_glyph_runs, 3,
        "axisX with data: [10, 50, 90] must draw exactly 3 ticks"
    );
}

#[test]
fn facet_preserves_grid_order_edge_anchors_single_title_and_options() {
    let data = "data:\n  t:\n    - { x: 1, y: 10, col: '2000', row: R1 }\n    - { x: 2, y: 20, col: '2010', row: R1 }\n    - { x: 3, y: 30, col: '2000', row: R2 }\n    - { x: 4, y: 40, col: '2010', row: R2 }\n";
    // `gridFx` before `dot` draws behind dots (its colour appears earlier in `draw_data`).
    let behind = format!(
        "{data}plot:\n  - {{ mark: gridFx, stroke: '#ff0000' }}\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row, fill: '#0000ff' }}\n"
    );
    let front = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row, fill: '#0000ff' }}\n  - {{ mark: gridFx, stroke: '#ff0000' }}\n"
    );
    let (behind_drawn, _, _) = render_spec(&behind);
    let (front_drawn, _, _) = render_spec(&front);
    let red = peniko::Color::from_rgb8(0xff, 0x00, 0x00)
        .premultiply()
        .to_rgba8()
        .to_u32();
    let blue = peniko::Color::from_rgb8(0x00, 0x00, 0xff)
        .premultiply()
        .to_rgba8()
        .to_u32();
    let first_pos = |scene: &Scene, colour: u32| {
        scene
            .encoding()
            .draw_data
            .iter()
            .position(|&c| c == colour)
            .expect("colour drawn")
    };
    assert!(
        first_pos(&behind_drawn.scene, red) < first_pos(&behind_drawn.scene, blue),
        "gridFx listed before dot must paint behind dot"
    );
    assert!(
        first_pos(&front_drawn.scene, blue) < first_pos(&front_drawn.scene, red),
        "gridFx listed after dot must paint in front of dot"
    );

    // Explicit `axisX { anchor: top, label: ColX }` draws on row 0 and draws its title once.
    let top_x = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisX, anchor: top, label: ColX }}\n"
    );
    let top_x_no_label = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisX, anchor: top }}\n"
    );
    let (top_drawn, _, _) = render_spec(&top_x);
    let (top_plain, _, _) = render_spec(&top_x_no_label);
    assert_eq!(
        top_drawn.scene.encoding().resources.glyph_runs.len()
            - top_plain.scene.encoding().resources.glyph_runs.len(),
        1,
        "faceted axisX title must be drawn once across the whole grid"
    );
    let y_of_runs = |scene: &Scene| {
        scene
            .encoding()
            .resources
            .glyph_runs
            .iter()
            .map(|r| r.transform.translation[1])
            .fold(f32::INFINITY, f32::min)
    };
    let bottom_x = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisX, anchor: bottom }}\n"
    );
    let (bottom_drawn, _, _) = render_spec(&bottom_x);
    assert!(
        y_of_runs(&top_plain.scene) < y_of_runs(&bottom_drawn.scene),
        "axisX with anchor: top must sit on row 0 above bottom axisX"
    );

    // Explicit `axisY { anchor: right, label: RowY }` draws on last column with one title.
    let right_y = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisY, anchor: right, label: RowY }}\n"
    );
    let right_y_no_label = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisY, anchor: right }}\n"
    );
    let left_y = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisY, anchor: left }}\n"
    );
    let (right_drawn, _, _) = render_spec(&right_y);
    let (right_plain, _, _) = render_spec(&right_y_no_label);
    let (left_plain, _, _) = render_spec(&left_y);
    assert_eq!(
        right_drawn.scene.encoding().resources.glyph_runs.len()
            - right_plain.scene.encoding().resources.glyph_runs.len(),
        1,
        "faceted axisY title must be drawn once across the whole grid"
    );
    let max_x_of_runs = |scene: &Scene| {
        scene
            .encoding()
            .resources
            .glyph_runs
            .iter()
            .map(|r| r.transform.translation[0])
            .fold(f32::NEG_INFINITY, f32::max)
    };
    assert!(
        max_x_of_runs(&right_plain.scene) > max_x_of_runs(&left_plain.scene),
        "axisY with anchor: right must sit on the right edge of the last column"
    );

    // Facet axis/grid options: `ticks: 0`, `ticks: ['2000']`, `tickFormat: '.1f'`,
    // `tickSpacing` on `gridFx`, and `y1`/`y2` span on `gridFx`.
    let fx_zero = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisFx, ticks: 0 }}\n"
    );
    let fx_one = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisFx, ticks: ['2000'] }}\n"
    );
    let fx_fmt = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisFx, tickFormat: '.1f' }}\n"
    );
    let fx_default = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: axisFx }}\n"
    );
    let gfx_zero = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx, ticks: 0 }}\n"
    );
    let gfx_spaced = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx, tickSpacing: 1000 }}\n"
    );
    let gfx_full = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx }}\n"
    );
    let gfx_bounded = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx, data: {{ from: t }}, y1: 20, y2: 30 }}\n"
    );
    let (fx0, _, _) = render_spec(&fx_zero);
    let (fx1, _, _) = render_spec(&fx_one);
    let (fxf, _, _) = render_spec(&fx_fmt);
    let (fxd, _, _) = render_spec(&fx_default);
    let (g0, _, _) = render_spec(&gfx_zero);
    let (gs, _, _) = render_spec(&gfx_spaced);
    let (gf, _, _) = render_spec(&gfx_full);
    let (gb, _, _) = render_spec(&gfx_bounded);
    assert_eq!(
        fx1.scene.encoding().resources.glyph_runs.len()
            - fx0.scene.encoding().resources.glyph_runs.len(),
        1,
        "axisFx ticks: ['2000'] should draw 1 facet header"
    );
    assert_eq!(
        fxd.scene.encoding().resources.glyph_runs.len()
            - fx0.scene.encoding().resources.glyph_runs.len(),
        2,
        "axisFx default should draw 2 facet headers"
    );
    assert_ne!(
        scene_fingerprint(&fxf.scene),
        scene_fingerprint(&fxd.scene),
        "axisFx tickFormat must format numeric facet labels"
    );
    assert_ne!(scene_fingerprint(&g0.scene), scene_fingerprint(&gf.scene));
    assert_ne!(scene_fingerprint(&gs.scene), scene_fingerprint(&gf.scene));
    assert_ne!(scene_fingerprint(&gb.scene), scene_fingerprint(&gf.scene));
}

#[test]
fn axis_x_wide_left_margin_keeps_rightmost_label_on_tick() {
    let src = "data:\n  t: [{ x: 0, y: 0 }, { x: 100, y: 100 }]\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\n  - { mark: axisX, data: [0, 100] }\nwidth: 660\nmarginLeft: 180\nmarginRight: 40\n";
    let (drawn, _, _) = render_spec(src);
    let (fx0, fx1, _, _) = drawn.scales.plot_frame().expect("plot frame set");
    assert_eq!(fx0, 180.0);
    assert_eq!(fx1, 620.0);
    assert_eq!(drawn.scales.tile_width(), Some(660.0));
    let rightmost = drawn
        .scene
        .encoding()
        .resources
        .glyph_runs
        .iter()
        .map(|r| r.transform.translation[0])
        .fold(f32::NEG_INFINITY, f32::max);
    // `glyph_run.transform.translation[0]` is the left edge of the centred `"100"` label
    // sitting at `fx1 = 620` inside `width = 660`.
    assert!(
        rightmost > 600.0 && rightmost <= 625.0,
        "rightmost axisX label x={rightmost} was detached from tick at fx1=620"
    );
}

#[test]
fn facet_grid_fx_inline_data_preserves_numeric_x_scale() {
    let src = "\
data:
  t:
    - { x: 10, y: 1, col: '2000' }
    - { x: 20, y: 2, col: '2010' }
plot:
  - { mark: gridFx, data: ['2000'], stroke: '#ff0000' }
  - { mark: dot, data: { from: t }, x: x, y: y, fx: col }
";
    let equivalent = "\
data:
  t:
    - { x: 10, y: 1, col: '2000' }
    - { x: 20, y: 2, col: '2010' }
plot:
  - { mark: gridFx, ticks: ['2000'], stroke: '#ff0000' }
  - { mark: dot, data: { from: t }, x: x, y: y, fx: col }
";
    let zero = "\
data:
  t:
    - { x: 10, y: 1, col: '2000' }
    - { x: 20, y: 2, col: '2010' }
plot:
  - { mark: gridFx, ticks: 0, stroke: '#ff0000' }
  - { mark: dot, data: { from: t }, x: x, y: y, fx: col }
";
    let (drawn, _, _) = render_spec(src);
    let (equiv, _, _) = render_spec(equivalent);
    let (none, _, _) = render_spec(zero);
    assert!(
        matches!(
            drawn.scales.get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Linear { .. })
        ),
        "inline facet filter on gridFx must not turn panel X scale into a band scale"
    );
    assert_eq!(
        scene_fingerprint(&drawn.scene),
        scene_fingerprint(&equiv.scene),
        "gridFx data: ['2000'] must match gridFx ticks: ['2000']"
    );
    assert_ne!(
        scene_fingerprint(&drawn.scene),
        scene_fingerprint(&none.scene),
        "gridFx data: ['2000'] must draw the matching column gridline"
    );
}

#[test]
fn explicit_axis_x_time_scale_formats_dates_without_tick_format() {
    let src = "\
data:
  t:
    - { dt: { date: '2020-01-01' }, y: 1 }
    - { dt: { date: '2022-01-01' }, y: 2 }
plot:
  - { mark: dot, data: { from: t }, x: dt, y: y }
  - { mark: axisX, data: [{ date: '2020-01-01' }, { date: '2021-01-01' }, { date: '2022-01-01' }] }
";
    let with_fmt = "\
data:
  t:
    - { dt: { date: '2020-01-01' }, y: 1 }
    - { dt: { date: '2022-01-01' }, y: 2 }
plot:
  - { mark: dot, data: { from: t }, x: dt, y: y }
  - { mark: axisX, tickFormat: '%b %Y', data: [{ date: '2020-01-01' }, { date: '2021-01-01' }, { date: '2022-01-01' }] }
";
    let zero = "\
data:
  t:
    - { dt: { date: '2020-01-01' }, y: 1 }
    - { dt: { date: '2022-01-01' }, y: 2 }
plot:
  - { mark: dot, data: { from: t }, x: dt, y: y }
  - { mark: axisX, ticks: 0 }
";
    let (drawn, _, _) = render_spec(src);
    let (formatted, _, _) = render_spec(with_fmt);
    let (none, _, _) = render_spec(zero);
    assert!(
        matches!(
            drawn.scales.get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Time { .. })
        ),
        "expected Scale::Time on date axis"
    );
    assert_eq!(
        drawn.scene.encoding().resources.glyph_runs.len()
            - none.scene.encoding().resources.glyph_runs.len(),
        3,
        "expected 3 explicit date ticks"
    );
    assert_eq!(
        scene_fingerprint(&drawn.scene),
        scene_fingerprint(&formatted.scene),
        "explicit axisX on Scale::Time without tickFormat must match the default date formatter"
    );
}

#[test]
fn facet_grid_fx_with_y_bounds_repeats_in_every_row() {
    let data = "\
data:
  t:
    - { x: 1, y: 0, col: '2000', row: R1 }
    - { x: 2, y: 100, col: '2010', row: R1 }
    - { x: 3, y: 0, col: '2000', row: R2 }
    - { x: 4, y: 100, col: '2010', row: R2 }
";
    let bounded = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx, data: {{ from: t }}, y1: 20, y2: 30, stroke: '#ff0000' }}\n"
    );
    let unbounded = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx, stroke: '#ff0000' }}\n"
    );
    let none = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: col, fy: row }}\n  - {{ mark: gridFx, ticks: 0, stroke: '#ff0000' }}\n"
    );
    let (bounded_drawn, _, _) = render_spec(&bounded);
    let (unbounded_drawn, _, _) = render_spec(&unbounded);
    let (none_drawn, _, _) = render_spec(&none);
    let inserted_points = |scene: &Scene, base: &Scene| -> Vec<(f32, f32)> {
        let a = &scene.encoding().path_data;
        let b = &base.encoding().path_data;
        let prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
        let suffix = a[prefix..]
            .iter()
            .rev()
            .zip(b[prefix..].iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        a[prefix..a.len() - suffix]
            .chunks_exact(2)
            .map(|p| (f32::from_bits(p[0]), f32::from_bits(p[1])))
            .collect()
    };
    let bounded_pts = inserted_points(&bounded_drawn.scene, &none_drawn.scene);
    let unbounded_pts = inserted_points(&unbounded_drawn.scene, &none_drawn.scene);
    assert_eq!(
        bounded_pts.len(),
        unbounded_pts.len() * 2,
        "2x2 gridFx with y1/y2 must emit twice as many vertices as full-height gridFx"
    );
    // Vello encodes each `Line` in `path_data` as 4 points: `(p0, p1)` followed
    // by the internal `(p0, p0 + (p1 - p0)/3)` pair.
    let mut y_spans: Vec<(f32, f32)> = bounded_pts
        .chunks_exact(4)
        .map(|seg| (seg[0].1.min(seg[1].1), seg[0].1.max(seg[1].1)))
        .collect();
    y_spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(
        y_spans.len(),
        4,
        "expected 4 vertical segments (2 cols x 2 rows): {y_spans:?}"
    );
    // Row 0's two segments share one short y-span and row 1's share a lower one.
    assert!(
        (y_spans[0].0 - y_spans[1].0).abs() < 0.5 && (y_spans[2].0 - y_spans[3].0).abs() < 0.5,
        "segments in the same row must share the same y-bounds: {y_spans:?}"
    );
    assert!(
        y_spans[2].0 > y_spans[0].1 + 50.0,
        "row 1 gridFx segments must sit in a distinct row below row 0: {y_spans:?}"
    );
    assert!(
        y_spans[0].1 - y_spans[0].0 < 40.0,
        "y1: 20, y2: 30 must span a fraction of panel height: {y_spans:?}"
    );
}

#[test]
fn explicit_string_date_ticks_place_and_format_on_time_axis_and_grid() {
    let data = "\
data:
  t:
    query: |
      SELECT DATE '2020-01-01' AS dt, 1.0 AS y
      UNION ALL
      SELECT DATE '2022-01-01' AS dt, 2.0 AS y
";
    let with_strings = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: dt, y: y }}\n  - {{ mark: gridX, ticks: ['2020-01-01', '2021-01-01'] }}\n  - {{ mark: axisX, ticks: ['2020-01-01', '2021-01-01'], tickFormat: '%Y-%m' }}\n"
    );
    let with_dates = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: dt, y: y }}\n  - {{ mark: gridX, data: [{{ date: '2020-01-01' }}, {{ date: '2021-01-01' }}] }}\n  - {{ mark: axisX, data: [{{ date: '2020-01-01' }}, {{ date: '2021-01-01' }}], tickFormat: '%Y-%m' }}\n"
    );
    let zero = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: dt, y: y }}\n  - {{ mark: axisX, ticks: 0 }}\n"
    );
    let (strings_drawn, _, _) = render_spec(&with_strings);
    let (dates_drawn, _, _) = render_spec(&with_dates);
    let (none_drawn, _, _) = render_spec(&zero);
    assert!(
        matches!(
            strings_drawn
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Time { .. })
        ),
        "expected Scale::Time on date axis, got {:?}",
        strings_drawn
            .scales
            .get(brightfield_render::channel::Channel::X)
    );
    assert!(
        strings_drawn.blank.is_empty(),
        "explicit string date ticks and gridlines must draw: {:?}",
        strings_drawn.blank
    );
    assert_eq!(
        strings_drawn.scene.encoding().resources.glyph_runs.len()
            - none_drawn.scene.encoding().resources.glyph_runs.len(),
        2,
        "expected 2 explicit date tick labels"
    );
    assert_eq!(
        scene_fingerprint(&strings_drawn.scene),
        scene_fingerprint(&dates_drawn.scene),
        "string date ticks on axisX and gridX must match inline date ticks identically"
    );
}

#[test]
fn explicit_axis_mark_falls_back_to_plot_resolved_title_and_honours_null_and_override() {
    let plain_data = "\
data:
  t:
    - { speed: 10, power: 100 }
    - { speed: 50, power: 400 }
";
    let facet_data = "\
data:
  t:
    - { speed: 10, power: 100, col: A, row: R1 }
    - { speed: 50, power: 400, col: B, row: R2 }
";

    for (label, data, facet_extra) in [
        ("plain", plain_data, ""),
        ("faceted", facet_data, ", fx: col, fy: row"),
    ] {
        // Unspecified `label` falls back to the plot's resolved title (`speed` / `power`).
        let x_default = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5 }}\n"
        );
        let x_label_null = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5, label: null }}\n"
        );
        let x_plot_label = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5 }}\nxLabel: Speed\n"
        );
        let x_plot_label_null = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5 }}\nxLabel: null\n"
        );
        let x_override = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5, label: Custom }}\nxLabel: Speed\n"
        );
        let x_both_implicit_and_explicit = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5 }}\nxAxis: bottom\nxLabel: Speed\n"
        );
        let x_both_with_null = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisX, ticks: 5, label: null }}\nxAxis: bottom\nxLabel: Speed\n"
        );

        let (d_def, _, _) = render_spec_with_titles(&x_default);
        let (d_null, _, _) = render_spec_with_titles(&x_label_null);
        let (d_pl, _, _) = render_spec_with_titles(&x_plot_label);
        let (d_pl_null, _, _) = render_spec_with_titles(&x_plot_label_null);
        let (d_ovr, _, _) = render_spec_with_titles(&x_override);
        let (d_both, _, _) = render_spec_with_titles(&x_both_implicit_and_explicit);
        let (d_both_null, _, _) = render_spec_with_titles(&x_both_with_null);

        assert!(
            d_def.scene.encoding().resources.glyph_runs.len()
                > d_null.scene.encoding().resources.glyph_runs.len(),
            "{label} axisX without label must draw the derived x title"
        );
        assert!(
            d_pl.scene.encoding().resources.glyph_runs.len()
                > d_null.scene.encoding().resources.glyph_runs.len(),
            "{label} axisX without label must draw xLabel"
        );
        assert_eq!(
            scene_fingerprint(&d_pl_null.scene),
            scene_fingerprint(&d_null.scene),
            "{label} xLabel: null must keep axisX untitled"
        );
        assert_ne!(
            scene_fingerprint(&d_ovr.scene),
            scene_fingerprint(&d_pl.scene),
            "{label} explicit axisX label must override xLabel"
        );
        assert_eq!(
            scene_fingerprint(&d_both.scene),
            scene_fingerprint(&d_both_null.scene),
            "{label} explicit xAxis keeps implicit axis and must not print the x title twice"
        );

        // Same fallback/suppression contract for `axisY`.
        let y_default = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisY, ticks: 5 }}\nyLabel: Power\n"
        );
        let y_label_null = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisY, ticks: 5, label: null }}\nyLabel: Power\n"
        );
        let y_plot_label_null = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisY, ticks: 5 }}\nyLabel: null\n"
        );
        let y_both = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisY, ticks: 5 }}\nyAxis: left\nyLabel: Power\n"
        );
        let y_both_null = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: speed, y: power{facet_extra} }}\n  - {{ mark: axisY, ticks: 5, label: null }}\nyAxis: left\nyLabel: Power\n"
        );

        let (dy_def, _, _) = render_spec_with_titles(&y_default);
        let (dy_null, _, _) = render_spec_with_titles(&y_label_null);
        let (dy_pl_null, _, _) = render_spec_with_titles(&y_plot_label_null);
        let (dy_both, _, _) = render_spec_with_titles(&y_both);
        let (dy_both_null, _, _) = render_spec_with_titles(&y_both_null);

        assert!(
            dy_def.scene.encoding().resources.glyph_runs.len()
                > dy_null.scene.encoding().resources.glyph_runs.len(),
            "{label} axisY without label must draw yLabel"
        );
        assert_eq!(
            scene_fingerprint(&dy_pl_null.scene),
            scene_fingerprint(&dy_null.scene),
            "{label} yLabel: null must keep axisY untitled"
        );
        assert_eq!(
            scene_fingerprint(&dy_both.scene),
            scene_fingerprint(&dy_both_null.scene),
            "{label} explicit yAxis keeps implicit axis and must not print the y title twice"
        );
    }
}

#[test]
fn facet_axis_and_grid_marks_draw_nothing_on_unsplit_plots() {
    let data = "\
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
";
    let base_src = format!("{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n");
    let (base, _, _) = render_spec(&base_src);
    let base_fp = scene_fingerprint(&base.scene);

    for mark in ["axisFx", "axisFy", "gridFx", "gridFy"] {
        let with_facet = format!(
            "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: {mark} }}\n"
        );
        let (drawn, _, _) = render_spec(&with_facet);
        assert!(
            drawn.blank.contains(&1),
            "{mark} on an unsplit plot must record as blank: {:?}",
            drawn.blank
        );
        assert_eq!(
            scene_fingerprint(&drawn.scene),
            base_fp,
            "{mark} on an unsplit plot must emit no glyphs or geometry"
        );
    }

    // A projected map with a `geo` backdrop suppresses implicit axes and does
    // not split into facet panels even when a dot carries `fy`, so a companion
    // `axisFy` (as in walmart-openings.yaml) must add no glyphs or geometry.
    let map_base = r#"data:
  outline:
    - { geom: '{"type":"Polygon","coordinates":[[[-125,24],[-66,24],[-66,50],[-125,50],[-125,24]]]}' }
  t:
    - { lon: -98.0, lat: 39.0, decade: 1970 }
    - { lon: -84.0, lat: 34.0, decade: 1980 }
plot:
  - { mark: geo, data: { from: outline }, geometry: geom }
  - { mark: dot, data: { from: t }, x: lon, y: lat, fy: decade }
projectionType: albers-usa
"#;
    let map_with_axis_fy = r#"data:
  outline:
    - { geom: '{"type":"Polygon","coordinates":[[[-125,24],[-66,24],[-66,50],[-125,50],[-125,24]]]}' }
  t:
    - { lon: -98.0, lat: 39.0, decade: 1970 }
    - { lon: -84.0, lat: 34.0, decade: 1980 }
plot:
  - { mark: geo, data: { from: outline }, geometry: geom }
  - { mark: dot, data: { from: t }, x: lon, y: lat, fy: decade }
  - { mark: axisFy, tickFormat: d }
projectionType: albers-usa
"#;
    let (map_base_drawn, _, _) = render_spec(map_base);
    let (map_drawn, _, _) = render_spec(map_with_axis_fy);
    assert!(
        map_drawn.blank.contains(&2),
        "axisFy on a projected map must record as blank: {:?}",
        map_drawn.blank
    );
    assert_eq!(
        scene_fingerprint(&map_drawn.scene),
        scene_fingerprint(&map_base_drawn.scene),
        "axisFy on a projected map must emit no coordinate numbers or geometry"
    );
}

#[test]
fn explicit_band_text_ticks_apply_tick_format() {
    let data = "\
data:
  t:
    - { day: '2024-01-01', v: 10 }
    - { day: '2024-06-01', v: 20 }
    - { day: '2025-01-01', v: 30 }
";
    let raw_src = format!(
        "{data}plot:\n  - {{ mark: barY, data: {{ from: t }}, x: day, y: v }}\n  - {{ mark: axisX, ticks: ['2024-01-01', '2025-01-01'] }}\n"
    );
    let formatted_src = format!(
        "{data}plot:\n  - {{ mark: barY, data: {{ from: t }}, x: day, y: v }}\n  - {{ mark: axisX, ticks: ['2024-01-01', '2025-01-01'], tickFormat: '%Y' }}\n"
    );
    let (raw_drawn, _, _) = render_spec(&raw_src);
    let (fmt_drawn, _, _) = render_spec(&formatted_src);
    assert_ne!(
        scene_fingerprint(&raw_drawn.scene),
        scene_fingerprint(&fmt_drawn.scene),
        "explicit band text ticks must honour tickFormat"
    );
    assert!(
        fmt_drawn.scene.encoding().resources.glyphs.len()
            < raw_drawn.scene.encoding().resources.glyphs.len(),
        "formatting ISO dates as '%Y' should emit fewer glyphs than raw ISO strings"
    );
}

#[test]
fn explicit_continuous_ticks_outside_visible_domain_are_dropped() {
    let data = "\
data:
  t:
    - { x: 40, y: 10 }
    - { x: 50, y: 20 }
    - { x: 60, y: 30 }
";
    let wide_ticks = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, ticks: [0, 40, 50, 60, 100] }}\nxDomain: [40, 60]\n"
    );
    let in_domain_ticks = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, ticks: [40, 50, 60] }}\nxDomain: [40, 60]\n"
    );
    let wide_inline = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, data: [0, 50, 100] }}\nxDomain: [40, 60]\n"
    );
    let in_domain_inline = format!(
        "{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  - {{ mark: axisX, ticks: [50] }}\nxDomain: [40, 60]\n"
    );

    let (d_wide, _, _) = render_spec(&wide_ticks);
    let (d_in, _, _) = render_spec(&in_domain_ticks);
    assert_eq!(
        scene_fingerprint(&d_wide.scene),
        scene_fingerprint(&d_in.scene),
        "out-of-domain ticks [0, 100] must be dropped on xDomain [40, 60]"
    );

    let (d_wide_inline, _, _) = render_spec(&wide_inline);
    let (d_in_inline, _, _) = render_spec(&in_domain_inline);
    assert_eq!(
        scene_fingerprint(&d_wide_inline.scene),
        scene_fingerprint(&d_in_inline.scene),
        "out-of-domain inline data ticks [0, 100] must be dropped on xDomain [40, 60]"
    );
}

/// Three points under `settings`, in a frame from 60 to 260 across and 50 to 150
/// down, a chart of 320 by 200.
fn with_settings(marks: &str, settings: &str) -> String {
    format!(
        "data:\n  t: [{{ a: 0, b: 0, k: p }}, {{ a: 10, b: 50, k: q }}, {{ a: 5, b: 20, k: q }}]\n\
         plot:\n  - {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n{marks}\
         width: 320\nheight: 200\nmarginLeft: 60\nmarginRight: 60\nmarginTop: 50\n\
         marginBottom: 50\n{settings}"
    )
}

/// Each run of text drawn: where, and which glyphs.
fn texts(scene: &Scene) -> Vec<(String, Vec<u32>)> {
    let resources = &scene.encoding().resources;
    let mut texts: Vec<_> = resources
        .glyph_runs
        .iter()
        .map(|run| {
            let glyphs = &resources.glyphs[run.glyphs.clone()];
            let at = glyphs.first().map(|g| (g.x, g.y));
            (
                format!("{:?} {at:?}", run.transform),
                glyphs.iter().map(|g| g.id).collect(),
            )
        })
        .collect();
    texts.sort();
    texts
}

#[test]
fn every_axis_setting_of_a_plot_changes_what_it_draws() {
    let plain = scene_fingerprint(&render_spec_with_titles(&with_settings("", "")).0.scene);
    let settings = [
        "Axis: both",
        "Axis: null",
        "Ticks: [0, 7]",
        "TickSpacing: 90",
        "TickSize: 12",
        "TickPadding: 11",
        "TickRotate: 30",
        "TickSize: 0",
        "LabelArrow: true",
        "LabelOffset: 20",
    ];
    for prefix in ["x", "y"] {
        let own = if prefix == "x" {
            ["Axis: top", "LabelAnchor: right"]
        } else {
            ["Axis: right", "LabelAnchor: top"]
        };
        for setting in settings.iter().chain(&own) {
            let spec = with_settings("", &format!("{prefix}{setting}\n"));
            let drawn = render_spec_with_titles(&spec).0;
            assert_ne!(scene_fingerprint(&drawn.scene), plain, "{prefix}{setting}");
        }
        // The line comes back to an axis without tick marks only when asked for.
        let bare = with_settings("", &format!("{prefix}TickSize: 0\n"));
        let lined = with_settings("", &format!("{prefix}TickSize: 0\n{prefix}Line: true\n"));
        assert_ne!(
            scene_fingerprint(&render_spec(&bare).0.scene),
            scene_fingerprint(&render_spec(&lined).0.scene),
            "{prefix}Line"
        );
    }
}

#[test]
fn an_axis_stands_on_the_side_the_plot_puts_it() {
    let targets = |settings: &str| render_spec_with_titles(&with_settings("", settings)).1;
    let usual = targets("");
    let (x, y) = (usual.x.expect("an x axis"), usual.y.expect("a y axis"));
    assert!(x.line.contains(kurbo::Point::new(160.0, 150.0)));
    assert!(y.line.contains(kurbo::Point::new(60.0, 100.0)));

    let moved = targets("xAxis: top\nyAxis: right\n");
    let (x, y) = (moved.x.expect("an x axis"), moved.y.expect("a y axis"));
    assert!(x.line.contains(kurbo::Point::new(160.0, 50.0)));
    assert!(y.line.contains(kurbo::Point::new(260.0, 100.0)));
    let (x_labels, x_title) = (x.labels.expect("labels"), x.title.expect("a title"));
    // A title's box is as tall as its type size, a little over its capitals.
    assert!(
        x_labels.y1 <= 50.0 && x_title.y1 <= x_labels.y0 && x_title.y0 >= -1.0,
        "{x_labels:?} {x_title:?}"
    );
    let (y_labels, y_title) = (y.labels.expect("labels"), y.title.expect("a title"));
    assert!(y_labels.x0 >= 260.0 && y_title.x0 >= y_labels.x1 && y_title.x1 <= 320.0);

    // `axis` moves the axis that can stand there and leaves the other.
    let top = targets("axis: top\n");
    assert_eq!(top.x, moved.x);
    assert_eq!(top.y, usual.y);
    let none = targets("axis: null\n");
    assert!(none.x.is_none() && none.y.is_none());

    // On both sides the title is drawn once, at the usual one.
    let runs = |settings: &str| {
        let drawn = render_spec_with_titles(&with_settings("", settings)).0;
        drawn.scene.encoding().resources.glyph_runs.len()
    };
    let (one, both) = (runs(""), runs("xAxis: both\n"));
    let labels = runs("") - runs("xAxis: null\n") - 1;
    assert_eq!(both - one, labels, "the labels again and no second title");
    assert_eq!(targets("xAxis: both\n").x, usual.x);
}

/// The plot's own axis and an `axisX` or `axisY` mark given the same settings
/// put the same words in the same places.
#[test]
fn a_plots_own_axis_and_a_mark_read_a_setting_alike() {
    for (kind, prefix, side) in [("axisX", "x", "top"), ("axisY", "y", "right")] {
        let settings = [
            ("TickSize", "9"),
            ("TickPadding", "7"),
            ("TickRotate", "40"),
            ("Ticks", "[0, 4, 10]"),
            ("TickFormat", "\".1f\""),
            ("LabelAnchor", side),
            ("LabelArrow", "true"),
            ("LabelOffset", "33"),
        ];
        let side_word = if prefix == "x" { "right" } else { "bottom" };
        let own: String = settings
            .iter()
            .map(|(key, value)| match *key {
                "LabelAnchor" => format!("{prefix}{key}: {side_word}\n"),
                _ => format!("{prefix}{key}: {value}\n"),
            })
            .collect::<String>()
            + &format!("{prefix}Axis: {side}\n{prefix}Label: Speed\n");
        let mark: String = settings
            .iter()
            .map(|(key, value)| {
                let key = key[..1].to_ascii_lowercase() + &key[1..];
                match key.as_str() {
                    "labelAnchor" => format!(", {key}: {side_word}"),
                    _ => format!(", {key}: {value}"),
                }
            })
            .collect();
        let mark = format!("  - {{ mark: {kind}, anchor: {side}, label: Speed{mark} }}\n");
        let own = render_spec_with_titles(&with_settings("", &own)).0;
        let marked = render_spec_with_titles(&with_settings(&mark, "")).0;
        assert_eq!(texts(&own.scene), texts(&marked.scene), "{kind}");
    }
}

#[test]
fn a_split_plots_axes_and_names_change_sides_together() {
    let split = "  - { mark: dot, data: { from: t }, x: a, y: b, fx: k, fy: k }\n";
    let targets = |settings: &str| {
        let (drawn, _, _) = render_spec_with_titles(&with_settings(split, settings));
        drawn.split_axes.expect("a split plot reports its axes")
    };
    let usual = targets("");
    assert!(usual.x.expect("x").line.y0 > 140.0);
    assert!(usual.y.expect("y").line.x1 < 70.0);
    let moved = targets("xAxis: top\nyAxis: right\n");
    let (x, y) = (moved.x.expect("x"), moved.y.expect("y"));
    assert!(x.line.y1 < 60.0 && x.title.expect("one title").y1 < x.line.y0);
    assert!(y.line.x0 > 250.0 && y.title.expect("one title").x0 > y.line.x1);

    // The names take the side the axis left.
    let batch = arrow::record_batch::RecordBatch::try_from_iter([(
        "k",
        std::sync::Arc::new(arrow::array::StringArray::from(vec!["p", "q"]))
            as arrow::array::ArrayRef,
    )])
    .expect("a batch");
    let facets = brightfield_spec::layout::MarkFacets {
        fx: Some("k".to_string()),
        fy: Some("k".to_string()),
    };
    let margins = |settings: &str| {
        let parsed = parse_spec(&with_settings("", settings), Format::Yaml).expect("parses");
        let axes = read_axes_settings(
            first_plot(&parsed.spec).expect("a plot"),
            &parsed.spec.params,
        );
        let zero = brightfield_render::layout::Margins {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        };
        FacetValues::of([(&batch, &facets)], &MeasuredFacets::default())
            .expect("a split")
            .beside_axes(&axes, (true, true))
            .grow_margins(zero, 320.0)
    };
    let usual = margins("");
    assert!(usual.top > 0.0 && usual.right > 0.0 && usual.bottom == 0.0 && usual.left == 0.0);
    let moved = margins("xAxis: top\nyAxis: right\n");
    assert!(moved.top == 0.0 && moved.right == 0.0 && moved.bottom > 0.0 && moved.left > 0.0);
    let both = margins("xAxis: both\nyAxis: both\n");
    assert!(both.top > usual.top && both.right > usual.right);
}

#[test]
fn a_plots_clip_says_what_its_marks_are_held_inside() {
    let ink = |marks: &str, settings: &str| {
        scene_fingerprint(&render_spec(&with_settings(marks, settings)).0.scene)
    };
    // A dot is held inside the frame already, and let out of it by `false`.
    assert_eq!(ink("", ""), ink("", "clip: frame\n"));
    assert_ne!(ink("", ""), ink("", "clip: false\n"));
    // Text placed from the frame may stand in the margin unless the plot says no.
    let note = "  - { mark: text, data: [{ s: note }], text: s, frameAnchor: top, dy: -20 }\n";
    assert_ne!(ink(note, ""), ink(note, "clip: true\n"));
    // A globe's outline is a clip only where the plot draws a globe.
    assert_eq!(ink("", ""), ink("", "clip: sphere\n"));
    let globe = |clip: &str| {
        let spec = format!(
            "plot:\n  - {{ mark: graticule }}\nprojectionType: orthographic\nwidth: 200\nheight: 200\n{clip}"
        );
        scene_fingerprint(&render_spec(&spec).0.scene)
    };
    assert_ne!(globe("clip: sphere\n"), globe("clip: frame\n"));
}

#[test]
fn a_marks_own_clip_stands_over_its_plots() {
    let ink = |mark: &str, rest: &str| {
        let spec = format!(
            "{ROWS}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y{mark} }}\n{rest}"
        );
        scene_fingerprint(&render_spec(&spec).0.scene)
    };
    let free = ink("", "clip: false\n");
    assert_ne!(ink("", ""), free);
    assert_eq!(ink(", clip: false", ""), free);
    assert_eq!(ink(", clip: null", "clip: true\n"), free);
    assert_eq!(ink(", clip: true", "clip: false\n"), ink("", ""));
    // Split, each panel holds the mark as the whole plot does.
    assert_ne!(ink(", fx: g", ""), ink(", fx: g, clip: false", ""));
    assert_eq!(
        ink(", fx: g", "clip: false\n"),
        ink(", fx: g, clip: false", "")
    );
    // An axis is drawn outside the frame, and nothing is left of one held in it.
    let axis = |own: &str| {
        ink(
            "",
            &format!("  - {{ mark: axisX, color: red{own} }}\n  - {{ mark: axisY }}\n"),
        )
    };
    assert_eq!(axis(""), axis(", clip: false"));
    assert_ne!(axis(""), axis(", clip: true"));
}

/// On a split plot an axis held in the frame that puts no tick there is one that
/// drew nothing, as it is when it is not held.
#[test]
fn an_empty_axis_held_in_the_frame_is_said_to_draw_nothing() {
    let blank = |own: &str| {
        let spec = format!(
            "{ROWS}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: g }}\n  \
             - {{ mark: axisX, data: {{ from: t }}, x: x, label: null{own} }}\nxDomain: [0, 10]\n"
        );
        render_spec(&spec).0.blank
    };
    let none = ", filter: { sql: x > 99 }";
    assert_eq!(blank(none), [1]);
    assert_eq!(blank(&format!("{none}, clip: true")), [1]);
    assert!(blank(", clip: true").is_empty());
}

#[test]
fn a_marks_margin_widens_the_side_its_plot_leaves_alone() {
    let ink = |mark: &str, rest: &str| {
        let spec = format!(
            "{ROWS}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y{mark} }}\n{rest}"
        );
        scene_fingerprint(&render_spec(&spec).0.scene)
    };
    assert_eq!(ink(", marginLeft: 90", ""), ink("", "marginLeft: 90\n"));
    assert_eq!(ink(", margin: 90", ""), ink("", "margin: 90\n"));
    assert_eq!(
        ink(", marginLeft: 90", "marginLeft: 50\n"),
        ink("", "marginLeft: 50\n")
    );
    assert_eq!(ink(", margin: 5", ""), ink("", ""));
}

/// Six rows in two halves, whose labels are not their places.
const ROWS: &str = "data:
  t:
    - { x: 1, y: 2, l: p, g: a, h: u, s: '1' }
    - { x: 3, y: 9, l: q, g: a, h: v, s: '3' }
    - { x: 5, y: 4, l: r, g: b, h: u, s: '5' }
    - { x: 7, y: 1, l: s, g: b, h: v, s: '7' }
    - { x: 9, y: 6, l: t, g: b, h: u, s: '9' }
";

/// The chart of `ROWS` with `mark` over its dots, which `split` may split.
fn over_rows(split: &str, mark: &str) -> Scene {
    render_spec(&format!(
        "{ROWS}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y{split} }}\n  - {mark}\n\
         xDomain: [0, 10]\nyDomain: [0, 10]\nyAxis: null\nxGrid: false\nyGrid: false\n"
    ))
    .0
    .scene
}

/// **An axis or grid mark over a table takes its ticks and their texts from the
/// rows it keeps**: each option draws what a list of the same ticks does.
#[test]
fn an_axis_marks_rows_are_filtered_picked_and_named() {
    for (split, mark, at) in [
        ("", "axisX", "x: x"),
        ("", "gridX", "x: x"),
        (", fx: x", "axisFx", "fx: x"),
        (", fx: x", "gridFx", "fx: x"),
    ] {
        let drawn = |options: &str| {
            let mark = format!("{{ mark: {mark}, data: {{ from: t }}, {at}{options} }}");
            scene_fingerprint(&over_rows(split, &mark))
        };
        let listed = |ticks: &str| {
            let mark = format!("{{ mark: {mark}, ticks: [{ticks}] }}");
            scene_fingerprint(&over_rows(split, &mark))
        };
        assert_eq!(drawn(""), listed("1, 3, 5, 7, 9"), "{mark}");
        for (options, ticks) in [
            (", filter: { sql: x > 4 }", "5, 7, 9"),
            (", select: last", "9"),
            (", select: first", "1"),
            (", select: last, reverse: true", "1"),
            (", select: first, sort: y", "7"),
            (", select: first, sort: '-y'", "3"),
            (", filter: { sql: x < 6 }, select: last", "5"),
        ] {
            // Each value of `fx` is a panel of its own, and a pick is a panel's.
            if split.is_empty() || !options.contains("select") {
                assert_eq!(drawn(options), listed(ticks), "{mark}{options}");
            }
        }
        if split.is_empty() {
            assert_eq!(drawn(", select: last, z: g"), listed("3, 9"), "{mark}");
        }
    }
    for (split, mark, at) in [("", "axisX", "x: x"), (", fx: x", "axisFx", "fx: x")] {
        let labels = |mark: &str| -> Vec<Vec<u32>> {
            let scene = over_rows(split, mark);
            texts(&scene)
                .into_iter()
                .map(|(_, glyphs)| glyphs)
                .collect()
        };
        let over = |options: &str| {
            labels(&format!(
                "{{ mark: {mark}, data: {{ from: t }}, {at}{options} }}"
            ))
        };
        let plain = over("");
        assert_eq!(
            over(", text: s"),
            plain,
            "{mark}: the same text by another name"
        );
        let named = over(", text: l");
        assert_eq!(named.len(), plain.len());
        assert_ne!(named, plain, "{mark}");
        let one = over(", text: l, filter: { sql: x = 7 }");
        let listed = labels(&format!("{{ mark: {mark}, ticks: [7], text: [s] }}"));
        assert_eq!(one, listed, "{mark}: the text of the row that is kept");
        // The rows place the ticks, so nothing else that would is used.
        for count in [
            "ticks: 2",
            "ticks: [1, 5]",
            "tickSpacing: 300",
            "interval: 4",
        ] {
            assert_eq!(over(&format!(", {count}")), plain, "{mark}, {count}");
            assert_eq!(
                over(&format!(", text: l, {count}")),
                named,
                "{mark}, {count}"
            );
        }
        // Rows that place no tick leave none, and no ticks of another kind.
        for gone in [
            "filter: { sql: x < 0 }",
            "filter: { sql: x < 0 }, ticks: 2",
            "filter: { sql: x < 0 }, interval: 4",
        ] {
            assert_eq!(
                over(&format!(", {gone}")).len() + 5,
                plain.len(),
                "{mark}, {gone}"
            );
        }
        if split.is_empty() {
            // A mark that writes its own `x` takes no tick from a list of values.
            for ticks in ["ticks: 2", "ticks: [1, 5]", "interval: 4"] {
                let bare = labels(&format!("{{ mark: {mark}, {ticks} }}"));
                let beside = format!("{{ mark: {mark}, data: [3, 7, 9], x: 5, {ticks} }}");
                assert_eq!(labels(&beside), bare, "{beside}");
            }
            for count in ["", ", ticks: 2", ", tickSpacing: 90", ", interval: 4"] {
                let off = format!("{{ mark: {mark}, data: [{{ x: 50 }}], x: x{count} }}");
                assert_eq!(labels(&off).len() + 5, plain.len(), "{off}");
            }
        }
        // A column's words are for rows that place ticks: other ticks keep theirs.
        for ticks in ["", ", ticks: [1, 5]", ", tickSpacing: 300"] {
            let bare = labels(&format!("{{ mark: {mark}{ticks} }}"));
            let worded = labels(&format!("{{ mark: {mark}, text: km{ticks} }}"));
            assert_eq!(worded, bare, "{mark}{ticks}");
            let over = format!("{{ mark: {mark}, data: {{ from: t }}, text: l{ticks} }}");
            assert_eq!(labels(&over), bare, "{mark}{ticks}, over rows");
        }
        let bare = labels(&format!("{{ mark: {mark}, ticks: [1, 5], text: null }}"));
        assert_eq!(bare.len() + 5, plain.len(), "{mark}: no labels");
        let short = labels(&format!("{{ mark: {mark}, ticks: [1, 5], text: [p] }}"));
        assert_eq!(
            short.len(),
            bare.len() + 1,
            "{mark}: one text for two ticks"
        );
    }
}

/// **`interval` puts a tick at each step along the axis of a mark with no
/// data**, on numbers, dates and names, and gives way to `ticks`.
#[test]
fn an_interval_puts_a_tick_at_each_step() {
    let same = |split: &str, a: &str, b: &str| {
        let [a_, b_] = [a, b].map(|mark| scene_fingerprint(&over_rows(split, mark)));
        assert_eq!(a_, b_, "{a} and {b}");
    };
    for mark in ["axisX", "gridX"] {
        same(
            "",
            &format!("{{ mark: {mark}, interval: 4 }}"),
            &format!("{{ mark: {mark}, ticks: [0, 4, 8] }}"),
        );
        same(
            "",
            &format!("{{ mark: {mark}, interval: 4, ticks: [1] }}"),
            &format!("{{ mark: {mark}, ticks: [1] }}"),
        );
    }
    for mark in ["axisFx", "gridFx"] {
        same(
            ", fx: x",
            &format!("{{ mark: {mark}, interval: 3 }}"),
            &format!("{{ mark: {mark}, ticks: [3, 9] }}"),
        );
    }
    let days = |mark: &str| {
        let spec = format!(
            "data:\n  t:\n    - {{ d: {{ date: '2024-01-15' }}, y: 1 }}\n    \
             - {{ d: {{ date: '2024-04-10' }}, y: 2 }}\nplot:\n  \
             - {{ mark: dot, data: {{ from: t }}, x: d, y: y }}\n  - {mark}\n"
        );
        scene_fingerprint(&render_spec(&spec).0.scene)
    };
    assert_eq!(
        days("{ mark: gridX, interval: month }"),
        days("{ mark: gridX, ticks: ['2024-02-01', '2024-03-01', '2024-04-01'] }")
    );
    // More steps than an axis draws leave it the ticks it has of its own.
    same("", "{ mark: gridX, interval: 0.0001 }", "{ mark: gridX }");
}

/// **A grid mark's lines wear the markers a rule's do**, one at each end.
#[test]
fn a_grid_marks_lines_wear_markers() {
    let shapes = |split: &str, mark: &str| over_rows(split, mark).encoding().draw_tags.len();
    for (split, mark) in [
        ("", "gridX"),
        ("", "gridY"),
        (", fx: g", "gridFx"),
        (", fy: g", "gridFy"),
    ] {
        let ticks = if split.is_empty() {
            "ticks: [2, 6]"
        } else {
            "ticks: [a, b]"
        };
        let plain = shapes(split, &format!("{{ mark: {mark}, {ticks} }}"));
        let one = shapes(
            split,
            &format!("{{ mark: {mark}, {ticks}, markerStart: dot }}"),
        );
        let both = shapes(split, &format!("{{ mark: {mark}, {ticks}, marker: dot }}"));
        assert_eq!((one - plain, both - plain), (2, 4), "{mark}");
    }
}

/// **An axis mark over a table that names `fx` has each panel's own ticks**, and
/// `facet: null` gives every panel all of them.
#[test]
fn an_axis_mark_is_split_by_its_own_rows() {
    let labels = |options: &str| {
        let mark = format!("{{ mark: axisX, data: {{ from: t }}, x: x{options} }}");
        texts(&over_rows(", fx: g", &mark)).len()
    };
    let names = labels(", filter: { sql: x < 0 }");
    assert_eq!(labels(", fx: g") - names, 5);
    assert_eq!(labels("") - names, 10);
    assert_eq!(labels(", fx: g, facet: null") - names, 10);
}

/// **A frame's `fx` names the panel it is drawn in**, and a name no row has is
/// a panel of its own.
#[test]
fn a_frame_is_drawn_in_the_panel_it_names() {
    let strokes = |mark: &str| over_rows(", fx: g, fy: h", mark).encoding().draw_tags.len();
    let none = strokes("{ mark: frame, facetAnchor: empty }");
    let every = strokes("{ mark: frame }") - none;
    assert_eq!(every, 4);
    assert_eq!(strokes("{ mark: frame, fx: a }") - none, 2);
    assert_eq!(strokes("{ mark: frame, fx: a, fy: v }") - none, 1);
    assert_eq!(strokes("{ mark: frame, fx: a, facet: null }") - none, 4);
    let scene = over_rows(", fx: g", "{ mark: frame, fx: other }");
    let plain = over_rows(", fx: g", "{ mark: frame }");
    assert!(
        texts(&scene).len() > texts(&plain).len(),
        "a panel of its own"
    );
}

/// **A regression split by `fx` fits each panel's own rows.**
#[test]
fn a_regression_fits_each_panel() {
    let lines = |options: &str| {
        let mark =
            format!("{{ mark: regressionY, data: {{ from: t }}, x: x, y: y, ci: 0{options} }}");
        scene_fingerprint(&over_rows(", fx: g", &mark))
    };
    let whole = lines("");
    let split = lines(", fx: g");
    assert_ne!(whole.2, split.2);
    // The fit of a panel is the fit of its rows alone.
    let half = |rows: &str| {
        let mark = format!(
            "{{ mark: regressionY, data: {{ from: t, filter: \"{rows}\" }}, x: x, y: y, ci: 0, fx: g }}"
        );
        scene_fingerprint(&over_rows(", fx: g", &mark)).2.len()
    };
    let none = scene_fingerprint(&over_rows(", fx: g", "{ mark: frame, facetAnchor: empty }")).2;
    let one = half("g = 'a'") - none.len();
    assert_eq!(split.2.len() - none.len(), 2 * one);
    assert_eq!(lines(", fx: g, facet: null"), whole);
}

/// **An axis mark's `filter` leaves a panel's rows counted**, as Observable Plot
/// counts them, so no more panels are empty for it. A dot's is the same.
#[test]
fn a_filtered_mark_still_fills_its_panels() {
    let empties = |mark: &str| {
        let ink = |marks: &str| {
            over_rows(", fx: s, fy: h", marks)
                .encoding()
                .draw_tags
                .len()
        };
        let framed = ink(&format!(
            "{mark}\n  - {{ mark: frame, facetAnchor: empty }}"
        ));
        framed - ink(mark)
    };
    let own = empties("{ mark: gridFx, ticks: 0 }");
    assert!(own > 0, "the dots leave some of ten panels empty");
    for kept in ["", ", filter: { sql: x < 0 }", ", select: last"] {
        let axis = format!("{{ mark: axisX, data: {{ from: t }}, x: x, fx: s{kept} }}");
        assert_eq!(empties(&axis), 0, "axisX{kept}");
        let dot = format!("{{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: s{kept} }}");
        if !kept.contains("select") {
            assert_eq!(empties(&dot), 0, "dot{kept}");
        }
    }
}

/// **A frame's `fx` finds its panel by name across text and numbers**, as a
/// value `fxDomain` lists does, and makes no second panel of the same name.
#[test]
fn a_frames_number_and_text_name_one_panel() {
    for split in [", fx: s", ", fx: x"] {
        let drawn = |fx: &str| {
            let mark = format!("{{ mark: frame, fx: {fx}, inset: 3 }}");
            scene_fingerprint(&over_rows(split, &mark))
        };
        assert_eq!(drawn("5"), drawn("'5'"), "{split}");
        assert_ne!(drawn("5"), drawn("'7'"), "{split}");
        // A name no row has is still a panel of its own.
        assert_ne!(drawn("11").1, drawn("5").1, "{split}");
    }
}

//! End-to-end tests for explicit axis and grid marks (`axisX`, `axisY`,
//! `axisFx`, `axisFy`, `gridX`, `gridY`, `gridFx`, `gridFy`) and Plot's
//! implicit axis/grid suppression rule.

use brightfield_engine::{concat_batches, Engine, RecordBatch};
use brightfield_render::channel::ChannelMap;
use brightfield_render::facet::{FacetGrid, FacetValues, MeasuredFacets};
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::ChartLayout;
use brightfield_render::mark::{default_renderers, find_renderer, MarkRenderer};
use brightfield_render::scale::{ColourOverride, PinnedDomain, PinnedDomains};
use brightfield_render::scene::{
    draw_plot, plot_axis_targets, ChartData, DrawnPlot, PlotOptions, UnsampledDomains,
};
use brightfield_render::title::ResolvedTitles;
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::{Component, PlotNode};
use brightfield_spec::layout::{
    resolve_grid_lines_in, resolve_plot_insets, resolve_plot_margins, AxisEnds, AxisReverse,
    DomainReading, TickCounts, TickFormats,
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
            pins.x_written = true;
        }
        if let DomainReading::Ends { lo, hi, .. } = domains.y {
            pins.y = Some(PinnedDomain::Linear(lo, hi));
            pins.y_written = true;
        }
    }

    let facet_values = FacetValues::of(
        batches.iter().zip(&maps).map(|(b, m)| (b, m.facets())),
        &MeasuredFacets::default(),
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

    let registry = default_renderers();
    let renderers: Vec<&dyn MarkRenderer> = kinds
        .iter()
        .map(|k| {
            find_renderer(&registry, *k).unwrap_or_else(|| panic!("no renderer for {k}"))
                as &dyn MarkRenderer
        })
        .collect();
    let entries: Vec<ChartData<'_>> = batches
        .iter()
        .zip(&maps)
        .zip(renderers)
        .map(|((batch, channel_map), renderer)| ChartData {
            batch,
            channel_map,
            renderer,
            layout: panel_layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        })
        .collect();
    let refs: Vec<&ChartData<'_>> = entries.iter().collect();

    let grid = plot
        .map(|p| resolve_grid_lines_in(p, &parsed.spec.params))
        .unwrap_or_default();
    let opts = PlotOptions {
        draw_inline_legend: false,
        titles: &ResolvedTitles::default(),
        domains: &UnsampledDomains::default(),
        pins: &pins,
        tick_counts: TickCounts::default(),
        tick_formats: &TickFormats::default(),
        grid,
        axis_ends: AxisEnds::default(),
        axis_reverse: AxisReverse::default(),
        colour_override: &ColourOverride::default(),
        colour_reverse: false,
        ink: ChartInk::LIGHT,
        strip_chrome: false,
        facets: facet_grid.as_ref(),
    };
    let drawn = draw_plot(&refs, &opts);
    let axes = plot_axis_targets(
        &refs,
        &ResolvedTitles::default(),
        TickCounts::default(),
        &TickFormats::default(),
        &drawn.scales,
    );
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

    let x_axis_null =
        format!("{data}plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\nxAxis: null\n");
    let (drawn_null, axes_null, _) = render_spec(&x_axis_null);
    assert!(
        axes_null.x.is_none(),
        "xAxis: null draws no implicit x axis"
    );
    assert_ne!(
        scene_fingerprint(&drawn_null.scene),
        scene_fingerprint(&drawn_implicit.scene)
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

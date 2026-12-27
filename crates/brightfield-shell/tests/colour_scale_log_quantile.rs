//! **`colorScale: log` and `colorScale: quantile` on a plot's number fill:** the
//! scale each builds from the rows drawn, the legend each draws, and what a value
//! at or below zero wears under the logarithm.

use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::legend::LegendSpec;
use brightfield_shell::pipeline::compose_spec_str;

fn region(name: &str, value: f64, x: i32) -> String {
    format!(
        "    - {{ name: {name}, v: {value}, geom: '{{\"type\":\"Polygon\",\"coordinates\":[[[{x},0],[{x1},0],[{x1},9],[{x},9],[{x},0]]]}}' }}\n",
        x1 = x + 9
    )
}

fn geo_spec(values: &[f64], keys: &str) -> String {
    let rows: String = values
        .iter()
        .enumerate()
        .map(|(i, v)| region(&format!("r{i}"), *v, i as i32 * 10))
        .collect();
    format!(
        "data:\n  t:\n{rows}plot:\n  - mark: geo\n    data: {{ from: t }}\n    fill: v\n  - legend: color\n{keys}"
    )
}

#[test]
fn a_log_choropleth_runs_between_the_smallest_positive_value_and_the_largest() {
    let composed = compose_spec_str(
        &geo_spec(&[0.0, -4.0, 3.0, 30.0, 300.0], "colorScale: log\n"),
        None,
    )
    .expect("composes");
    let plot = &composed.plots[0];
    let scale = plot.scales.get(Channel::Fill).expect("a fill scale");
    let Scale::LogSequential {
        domain_min,
        domain_max,
        stops,
    } = scale
    else {
        panic!("expected a log ramp, got {scale:?}");
    };
    assert_eq!((*domain_min, *domain_max), (3.0, 300.0));
    // Zero and a negative wear the ramp's low end, and no value is NaN.
    for v in [0.0, -4.0] {
        assert_eq!(scale.map_continuous(v), stops[0]);
    }
    match LegendSpec::of_plot(plot) {
        Some(LegendSpec::Log {
            min, max, ticks, ..
        }) => {
            assert_eq!((min, max), (3.0, 300.0));
            assert_eq!(ticks, vec![10.0, 100.0]);
        }
        other => panic!("expected the log legend, got {other:?}"),
    }
}

#[test]
fn a_quantile_choropleth_defaults_to_nine_steps() {
    let values: Vec<f64> = (1..=90).map(f64::from).collect();
    let composed =
        compose_spec_str(&geo_spec(&values, "colorScale: quantile\n"), None).expect("composes");
    let scale = composed.plots[0]
        .scales
        .get(Channel::Fill)
        .expect("a fill scale");
    let Scale::Quantile { colours, .. } = scale else {
        panic!("expected a quantile ramp, got {scale:?}");
    };
    assert_eq!(colours.len(), 9);
    let mut counts = [0usize; 9];
    for v in &values {
        counts[scale.step_of(*v).expect("a step")] += 1;
    }
    assert_eq!(counts, [10; 9]);
}

#[test]
fn a_dot_fill_takes_the_same_scales() {
    let source = |keys: &str| {
        format!(
            "data:\n  t:\n    - {{ x: 1, y: 1, v: 1 }}\n    - {{ x: 2, y: 2, v: 10 }}\n    - {{ x: 3, y: 3, v: 100 }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    fill: v\n{keys}"
        )
    };
    let log = compose_spec_str(&source("colorScale: log\n"), None).expect("composes");
    assert!(matches!(
        log.plots[0].scales.get(Channel::Fill),
        Some(Scale::LogSequential { .. })
    ));
    let quantile =
        compose_spec_str(&source("colorScale: quantile\ncolorN: 3\n"), None).expect("composes");
    assert!(matches!(
        quantile.plots[0].scales.get(Channel::Fill),
        Some(Scale::Quantile { colours, .. }) if colours.len() == 3
    ));
}

#[test]
fn a_choropleth_keeps_linear_under_diverging_and_quantize() {
    for keys in [
        "colorScale: diverging\ncolorPivot: 10\n",
        "colorScale: quantize\ncolorN: 5\n",
    ] {
        let composed =
            compose_spec_str(&geo_spec(&[1.0, 10.0, 100.0], keys), None).expect("composes");
        assert!(
            matches!(
                composed.plots[0].scales.get(Channel::Fill),
                Some(Scale::Sequential { .. })
            ),
            "{keys}: expected linear sequential ramp on geo, got {:?}",
            composed.plots[0].scales.get(Channel::Fill)
        );
    }
}

#[test]
fn a_hexbin_keeps_linear_under_diverging_and_draws_quantize() {
    let source = |keys: &str| {
        format!(
            "data:\n  t:\n    - {{ x: 1, y: 1 }}\n    - {{ x: 1, y: 1 }}\n    - {{ x: 20, y: 20 }}\nplot:\n  - mark: hexbin\n    data: {{ from: t }}\n    x: x\n    y: y\n    fill: {{ count: }}\n{keys}"
        )
    };
    let diverging = compose_spec_str(&source("colorScale: diverging\n"), None).expect("composes");
    assert!(matches!(
        diverging.plots[0].scales.get(Channel::Fill),
        Some(Scale::Sequential { .. })
    ));
    let quantize =
        compose_spec_str(&source("colorScale: quantize\ncolorN: 4\n"), None).expect("composes");
    assert!(matches!(
        quantize.plots[0].scales.get(Channel::Fill),
        Some(Scale::Quantized { colours, .. }) if colours.len() == 4
    ));
}

#[test]
fn a_literal_dot_under_a_geo_or_raster_does_not_quantize_its_fill_ramp() {
    let geo_over_ghost_dot = "\
data:
  pts:
    - { x: 1, y: 1 }
  regions:
    - { name: r0, v: 1, geom: '{\"type\":\"Polygon\",\"coordinates\":[[[0,0],[9,0],[9,9],[0,9],[0,0]]]}' }
    - { name: r1, v: 10, geom: '{\"type\":\"Polygon\",\"coordinates\":[[[10,0],[19,0],[19,9],[10,9],[10,0]]]}' }
plot:
  - mark: dot
    data: { from: pts }
    x: x
    y: y
    fill: '#b7b3ae'
  - mark: geo
    data: { from: regions }
    fill: v
colorScale: quantize
colorN: 4
";
    let composed = compose_spec_str(geo_over_ghost_dot, None).expect("composes");
    assert!(
        matches!(
            composed.plots[0].scales.get(Channel::Fill),
            Some(Scale::Sequential { .. })
        ),
        "geo over literal-ink dot keeps linear sequential ramp, got {:?}",
        composed.plots[0].scales.get(Channel::Fill)
    );

    let raster_over_ghost_dot = "\
data:
  pts:
    - { x: 0, y: 0 }
    - { x: 1, y: 1 }
    - { x: 2, y: 2 }
    - { x: 3, y: 3 }
plot:
  - mark: dot
    data: { from: pts }
    x: x
    y: y
    fill: '#b7b3ae'
  - mark: raster
    data: { from: pts }
    x: x
    y: y
    bins: 4
colorScale: quantize
colorN: 4
";
    let composed = compose_spec_str(raster_over_ghost_dot, None).expect("composes");
    assert!(
        matches!(
            composed.plots[0].scales.get(Channel::Fill),
            Some(Scale::Sequential { .. })
        ),
        "raster over literal-ink dot keeps linear sequential ramp, got {:?}",
        composed.plots[0].scales.get(Channel::Fill)
    );
}

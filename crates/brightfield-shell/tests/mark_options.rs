//! End-to-end checks and golden baseline for mark options that agent charts set:
//! - `dx`, `dy`, and `fontSize` on `text`
//! - `inset` on `barX` / `barY` / `rect` / `cell`
//! - `opacity` across marks
//! - `r` on `dot` (constant radius and data-driven square-root bubble sizes)
//!
//! Regenerate the committed PNG baselines on the reference machine with:
//! `UPDATE_SNAPSHOTS=1 cargo test -p brightfield-shell --test shell mark_options::`

use crate::support::harness::capture_path as scratch;
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::capture::capture_png;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{compose_spec_sampled, compose_spec_str, compose_spec_str_in};
use brightfield_shell::window::Boot;
use brightfield_spec::layout::Rect;
use brightfield_sql::ir::SampleRate;

const SCALE: f32 = 1.0;

const MARK_OPTIONS_SPEC: &str = "\
meta:
  title: Mark options showcase
data:
  bubbles:
    - { x: 10, y: 20, pop: 10, region: North, label: North }
    - { x: 30, y: 45, pop: 40, region: East, label: East }
    - { x: 55, y: 30, pop: 160, region: South, label: South }
    - { x: 80, y: 65, pop: 90, region: West, label: West }
  bars:
    - { item: Alpha, score: 82 }
    - { item: Beta, score: 54 }
    - { item: Gamma, score: 96 }
    - { item: Delta, score: 38 }
  cells:
    - { col: Q1, row: A, val: 10 }
    - { col: Q2, row: A, val: 35 }
    - { col: Q1, row: B, val: 60 }
    - { col: Q2, row: B, val: 95 }
hconcat:
  - plot:
      - mark: dot
        data: { from: bubbles }
        x: x
        y: y
        r: pop
        fill: region
        opacity: 0.65
      - mark: dot
        data: { from: bubbles }
        x: x
        y: y
        r: 2.5
        fill: '#222222'
      - mark: text
        data: { from: bubbles }
        x: x
        y: y
        text: label
        dx: 6
        dy: -12
        fontSize: 13
        opacity: 0.9
    xDomain: [0, 95]
    yDomain: [0, 80]
    rRange: [4, 18]
    width: 340
    height: 260
  - plot:
      - mark: barX
        data: { from: bars }
        x: score
        y: item
        fill: item
        inset: 3
        opacity: 0.85
      - mark: text
        data: { from: bars }
        x: score
        y: item
        text: score
        dx: -14
        dy: 4
        fontSize: 10
        fill: '#ffffff'
    width: 280
    height: 260
  - plot:
      - mark: cell
        data: { from: cells }
        x: col
        y: row
        fill: val
        inset: 3
        opacity: 0.9
      - mark: text
        data: { from: cells }
        x: col
        y: row
        text: val
        dy: 4
        fontSize: 12
        fill: '#ffffff'
    width: 220
    height: 260
";

#[test]
fn mark_options_produce_no_advisory_notes_and_infer_sqrt_radius_scale() {
    let composed = compose_spec_str(MARK_OPTIONS_SPEC, None).expect("spec composes");
    assert!(
        composed.diagnostics.advisory().is_empty(),
        "drawn mark options must emit no advisory diagnostics: {:?}",
        composed.diagnostics.advisory()
    );
    assert!(
        composed.diagnostics.notes().is_empty(),
        "drawn mark options must emit no panel notes: {:?}",
        composed.diagnostics.notes()
    );
    assert_eq!(composed.plots.len(), 3);

    let r_scale = composed.plots[0]
        .scales
        .get(Channel::R)
        .expect("bubble plot infers a radius scale");
    assert!(
        matches!(r_scale, Scale::Sqrt { .. }),
        "expected Scale::Sqrt, got {r_scale:?}"
    );
    // rRange: [4, 18] with max pop = 160 -> 0 maps to 4, 160 maps to 18, 40 maps to 11.
    assert!((r_scale.map_f64(0.0) - 4.0).abs() < 1e-6);
    assert!((r_scale.map_f64(40.0) - 11.0).abs() < 1e-6);
    assert!((r_scale.map_f64(160.0) - 18.0).abs() < 1e-6);
}

#[test]
fn sampling_an_opacity_column_is_refused_unless_the_plot_writes_its_ends() {
    let dir = std::env::temp_dir().join(format!("bf-mark-opts-sample-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let rate = SampleRate::from_modulus(2).expect("power of two");

    let rows: String = (1..=16)
        .map(|i| format!("    - {{ x: {i}, y: {}, w: {} }}\n", i * 2, i * 10))
        .collect();

    for option in ["opacity", "fillOpacity", "strokeOpacity"] {
        let compose = |value: &str, keys: &str| {
            let spec = dir.join(format!("{option}_{value}_{}.yaml", keys.len()));
            std::fs::write(
                &spec,
                format!(
                    "data:\n  t:\n{rows}\
                     plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    \
                     {option}: {value}\n{keys}"
                ),
            )
            .expect("write spec");
            compose_spec_sampled(spec.to_str().unwrap(), Some(rate))
        };
        // The ends are read from the rows drawn, whatever else the plot writes
        // of its opacity scale.
        for keys in ["", "opacityRange: [0.2, 1]\n", "opacityScale: log\n"] {
            let err = compose("w", keys)
                .err()
                .expect("sampling a plot with an opacity column must be refused");
            assert!(
                err.contains("refusing to sample")
                    && err.contains(&format!("Drop {option} from"))
                    && err.contains("unless the plot writes opacityDomain"),
                "expected the {option} column to be refused under {keys:?}, got: {err}"
            );
        }
        compose("0.5", "").unwrap_or_else(|e| {
            panic!("a constant {option} does not depend on the sample and stays allowed: {e}")
        });
        // The plot writes the two ends, so a sample moves no row's opacity.
        compose("w", "opacityDomain: [0, 200]\n").unwrap_or_else(|e| {
            panic!("a {option} column held to the plot's own ends stays allowed: {e}")
        });
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn baseline(name: &str, mode: Mode) {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let composed =
        compose_spec_str_in(MARK_OPTIONS_SPEC, None, Rect::zero(), mode).expect("spec composes");
    let boot = Boot::charts(composed);
    let out = scratch(name);
    let (w, h) = capture_png(boot, mode, SCALE, &out, Vec::new())
        .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    crate::support::gpu_jitter::image_snapshot(&image, name);
}

#[test]
fn mark_options_light_baseline() {
    baseline("mark_options_light", Mode::Light);
}

#[test]
fn mark_options_dark_baseline() {
    baseline("mark_options_dark", Mode::Dark);
}

/// End-to-end verification of the two published Mosaic examples that use a
/// mark's own `filter:` option:
/// - `population-arrows` (`filter: highlight` column): draws only the 8
///   highlighted cities while its axes still cover all 195 rows.
/// - `driving-shifts` (`filter: { sql: year % 5 = 0 }` expression): projects
///   the exact 11 true / 44 false rows and, when given a plain `text: year`
///   label channel, draws only the 11 five-year labels while its axes still
///   cover all 55 years.
#[test]
fn mark_filter_draws_only_matching_labels_on_published_examples() {
    use brightfield_render::channel::ChannelMap;
    use brightfield_render::mark::elements;
    use brightfield_shell::pipeline::LiveDashboard;
    use brightfield_spec::vocab::MarkKind;
    use brightfield_sql::emit::{collect_marks, plot_of_each_mark};
    use std::path::Path;

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let data_dir = repo
        .join("crates/brightfield-conformance/vendor/mosaic-data")
        .canonicalize()
        .expect("mosaic-data dir");
    let specs_dir = repo.join("crates/brightfield-spec/vendor/mosaic-specs/yaml");
    let resolve_data = |yaml: String| yaml.replace(" data/", &format!(" {}/", data_dir.display()));

    // 1. population-arrows.yaml (column filter: `filter: highlight`)
    let arrows_yaml = resolve_data(
        std::fs::read_to_string(specs_dir.join("population-arrows.yaml")).expect("read arrows"),
    );
    let mut arrows_dash =
        LiveDashboard::load_str(&arrows_yaml, None).expect("load population-arrows");
    arrows_dash.set_sample(None);
    let arrows_composed = arrows_dash.present().expect("compose population-arrows");
    assert!(
        !arrows_composed
            .diagnostics
            .advisory()
            .iter()
            .any(|d| d.message.contains("`filter`")),
        "population-arrows must not report `filter` as unread: {:?}",
        arrows_composed.diagnostics.advisory()
    );
    let arrows_marks = collect_marks(arrows_dash.spec());
    let arrows_plots = plot_of_each_mark(arrows_dash.spec());
    let arrows_cm =
        ChannelMap::from_mark_in_spec(arrows_marks[1], arrows_plots[1], &arrows_dash.spec().params);
    assert_eq!(arrows_cm.filter_column(), Some("highlight"));
    let arrows_batches = arrows_dash
        .coordinator()
        .chart_rows(1)
        .expect("population-arrows text rows");
    let total_metros: usize = arrows_batches.iter().map(|b| b.num_rows()).sum();
    assert_eq!(total_metros, 195, "all 195 cities stay in the batch");
    let arrows_scales = &arrows_composed.plots[0].scales;
    // Axes still cover every row of the 195 cities across the arrow and text
    // layers (min POP_1980 is 100900 and min R90_10_1980 is 3.3, whereas the
    // smallest highlighted city is Binghamton at 232022).
    assert!(
        (arrows_scales
            .get(Channel::X)
            .and_then(Scale::domain_min)
            .expect("x min")
            - 100_900.0)
            .abs()
            < 1.0,
        "x axis must cover all 195 rows, not just the 8 highlighted cities"
    );
    assert!(
        (arrows_scales
            .get(Channel::Y)
            .and_then(Scale::domain_min)
            .expect("y min")
            - 3.3)
            .abs()
            < 1e-6,
        "y axis must cover all 195 rows"
    );
    let drawn_cities: usize = arrows_batches
        .iter()
        .map(|b| elements(MarkKind::Text, b, &arrows_cm, arrows_scales).len())
        .sum();
    assert_eq!(
        drawn_cities, 8,
        "population-arrows must draw only the 8 highlighted city labels"
    );

    // 2. driving-shifts (`filter: { sql: year % 5 = 0 }`)
    let driving_yaml = resolve_data(
        std::fs::read_to_string(specs_dir.join("driving-shifts.yaml")).expect("read driving"),
    );
    // Swap `text: { sql: year::VARCHAR }` for `text: year` to verify the exact
    // 11 rendered labels end-to-end against `driving.parquet`.
    let driving_plain_text = driving_yaml.replace("text: { sql: year::VARCHAR }", "text: year");
    let mut driving_dash =
        LiveDashboard::load_str(&driving_plain_text, None).expect("load driving");
    driving_dash.set_sample(None);
    let driving_composed = driving_dash.present().expect("compose driving");
    assert!(
        !driving_composed
            .diagnostics
            .advisory()
            .iter()
            .any(|d| d.message.contains("`filter`")),
        "driving-shifts must not report `filter` as unread: {:?}",
        driving_composed.diagnostics.advisory()
    );
    let driving_marks = collect_marks(driving_dash.spec());
    let driving_plots = plot_of_each_mark(driving_dash.spec());
    let driving_cm = ChannelMap::from_mark_in_spec(
        driving_marks[1],
        driving_plots[1],
        &driving_dash.spec().params,
    );
    assert_eq!(driving_cm.filter_column(), Some("__bf_filter"));
    let driving_batches = driving_dash
        .coordinator()
        .chart_rows(1)
        .expect("driving text rows");
    let total_years: usize = driving_batches.iter().map(|b| b.num_rows()).sum();
    assert_eq!(total_years, 55, "all 55 years stay in the batch");
    let driving_scales = &driving_composed.plots[0].scales;
    assert!(
        (driving_scales
            .get(Channel::X)
            .and_then(Scale::domain_min)
            .expect("x min")
            - 3683.6965)
            .abs()
            < 1e-2,
        "x axis must cover all 55 years"
    );
    assert!(
        (driving_scales
            .get(Channel::Y)
            .and_then(Scale::domain_min)
            .expect("y min")
            - 1.3881)
            .abs()
            < 1e-3,
        "y axis must cover all 55 years"
    );
    let drawn_years: usize = driving_batches
        .iter()
        .map(|b| elements(MarkKind::Text, b, &driving_cm, driving_scales).len())
        .sum();
    assert_eq!(
        drawn_years, 11,
        "driving-shifts must draw only the 11 labels where year % 5 = 0"
    );
}

/// A filtered overlay whose `filter:` matches zero rows (or names a missing
/// column) must not shadow a visible base layer underneath it for hover.
#[test]
fn empty_or_missing_filter_overlay_falls_back_to_visible_hover_layer() {
    for filter_line in ["filter: { sql: 'x > 100' }", "filter: nonexistent_col"] {
        let yaml = format!(
            "data:\n  pts:\n    - {{ x: 1, y: 2, label: A }}\n    - {{ x: 3, y: 4, label: B }}\n\
             plot:\n  - mark: dot\n    data: {{ from: pts }}\n    x: x\n    y: y\n\
             \x20 - mark: text\n    data: {{ from: pts }}\n    x: x\n    y: y\n    text: label\n    {filter_line}\n"
        );
        let composed = compose_spec_str(&yaml, None).expect("spec composes");
        let hover = composed.plots[0]
            .hover
            .as_ref()
            .expect("base dot layer stays hoverable");
        assert_eq!(
            hover.mark, 0,
            "hover must select the visible dot base layer when overlay has `{filter_line}`"
        );
    }
}

/// A raster in a plot with explicit `xDomain` and `yDomain` bins over those
/// bounds and excludes rows outside them, while a sibling `text` mark carrying
/// inline rows (`data: [{ label: ... }]`) and `frameAnchor: top-left` draws
/// without `x`/`y` and without unread-option advisories.
#[test]
fn raster_keeps_to_plot_domains_and_inline_frame_anchored_text_draws() {
    use arrow::array::Float64Array;
    use brightfield_render::channel::ChannelMap;
    use brightfield_render::mark::elements;
    use brightfield_shell::pipeline::LiveDashboard;
    use brightfield_spec::vocab::MarkKind;
    use brightfield_sql::emit::{collect_marks, plot_of_each_mark};

    let yaml = r#"
data:
  pts:
    - { px: 10.0, py: 20.0 }
    - { px: 50.0, py: 50.0 }
    - { px: 90.0, py: 80.0 }
    - { px: 100000.0, py: 50.0 }
    - { px: 50.0, py: -50000.0 }
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
  - mark: text
    data: [{ label: Taxi Pickups }]
    dx: 10
    dy: 10
    text: label
    fill: black
    fontSize: 1.2em
    frameAnchor: top-left
width: 335
height: 550
margin: 0
xDomain: [0, 100]
yDomain: [0, 100]
"#;

    let mut dash = LiveDashboard::load_str(yaml, None).expect("loads");
    dash.set_sample(None);
    let composed = dash.present().expect("composes");
    assert!(
        composed.mark_faults.is_empty(),
        "both raster and inline text must draw cleanly: {:?}",
        composed.mark_faults
    );
    assert!(
        !composed
            .diagnostics
            .advisory()
            .iter()
            .any(|d| d.message.contains("frameAnchor")),
        "frameAnchor on text must not be reported unread: {:?}",
        composed.diagnostics.advisory()
    );

    // Raster counted only the 3 in-domain rows, excluding both outliers, and
    // every bin centre lies strictly inside [0, 100].
    let raster_batches = dash.coordinator().chart_rows(0).expect("raster rows");
    let mut total_count = 0.0_f64;
    for batch in &raster_batches {
        let xs = batch
            .column_by_name("px")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        let ys = batch
            .column_by_name("py")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        let cs = batch
            .column_by_name("__bf_count")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        for i in 0..batch.num_rows() {
            assert!(
                (0.0..=100.0).contains(&xs.value(i)) && (0.0..=100.0).contains(&ys.value(i)),
                "bin centre ({}, {}) outside [0, 100]",
                xs.value(i),
                ys.value(i)
            );
            total_count += cs.value(i);
        }
    }
    assert_eq!(total_count, 3.0, "only the 3 in-domain rows are counted");

    // Inline text mark produced its 1 row and placed 1 drawn label element.
    let text_batches = dash.coordinator().chart_rows(1).expect("text rows");
    let text_rows: usize = text_batches.iter().map(|b| b.num_rows()).sum();
    assert_eq!(text_rows, 1);
    let marks = collect_marks(dash.spec());
    let plots = plot_of_each_mark(dash.spec());
    let cm = ChannelMap::from_mark_in_spec(marks[1], plots[1], &dash.spec().params);
    let drawn: usize = text_batches
        .iter()
        .map(|b| elements(MarkKind::Text, b, &cm, &composed.plots[0].scales).len())
        .sum();
    assert_eq!(drawn, 1, "frame-anchored inline text label must be drawn");
}

/// When a crossfilter selection empties a raster plot that also carries an
/// unfiltered inline `frameAnchor` text mark, the plot still recovers its X/Y
/// scales from the raster's unselected rows instead of dropping its axes.
#[test]
fn emptied_raster_beside_inline_frame_anchored_text_keeps_scales_and_axes() {
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::SqlPredicate;
    use brightfield_shell::pipeline::LiveDashboard;

    let yaml = r#"
data:
  pts:
    - { px: 10.0, py: 20.0, hour: 1.0 }
    - { px: 50.0, py: 50.0, hour: 2.0 }
    - { px: 90.0, py: 80.0, hour: 3.0 }
params:
  filter: { select: crossfilter }
vconcat:
  - plot:
      - mark: raster
        data: { from: pts, filterBy: $filter }
        x: px
        y: py
      - mark: text
        data: [{ label: Taxi Pickups }]
        dx: 10
        dy: 10
        text: label
        frameAnchor: top-left
    width: 335
    height: 300
    xDomain: [0, 100]
    yDomain: [0, 100]
  - plot:
      - mark: rectY
        data: { from: pts }
        x: { bin: hour }
        y: { count: }
      - select: intervalX
        as: $filter
    width: 335
    height: 100
"#;

    let mut dash = LiveDashboard::load_str(yaml, None).expect("loads");
    dash.set_sample(None);
    let initial = dash.present().expect("initial present");
    assert!(initial.plots[0].scales.get(Channel::X).is_some());
    assert!(initial.plots[0].scales.get(Channel::Y).is_some());

    // Brush the hour plot to a range with zero rows, emptying the raster while
    // the inline text mark still returns its 1 literal row.
    dash.apply(Interaction::Select {
        name: "filter".to_string(),
        contributor: brightfield_spec::analysis::ComponentPath(initial.plots[1].path.clone()),
        predicate: SqlPredicate::Expr("\"hour\" >= 100 AND \"hour\" <= 200".to_string()),
    })
    .expect("apply selection");
    let emptied = dash.present().expect("emptied present");
    let raster_rows: usize = dash
        .coordinator()
        .chart_rows(0)
        .expect("raster rows")
        .iter()
        .map(|b| b.num_rows())
        .sum();
    assert_eq!(raster_rows, 0, "selection emptied the raster");
    assert!(
        emptied.plots[0].scales.get(Channel::X).is_some(),
        "emptied raster plot must keep its X scale beside an inline text mark"
    );
    assert!(
        emptied.plots[0].scales.get(Channel::Y).is_some(),
        "emptied raster plot must keep its Y scale beside an inline text mark"
    );
}

/// Panning a raster with written `xDomain`/`yDomain` past its declared domain
/// includes rows in the navigated extent, resetting restores the declared
/// domain, and navigating a plot that also has an inline text mark does not
/// report a declined-navigation warning.
#[test]
fn panning_written_domain_raster_past_bounds_includes_outer_rows_and_inline_text_does_not_decline()
{
    use arrow::array::Float64Array;
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::{AxisExtent, NavigationExtent};
    use brightfield_shell::pipeline::LiveDashboard;

    let yaml = r#"
data:
  pts:
    - { px: 20.0, py: 20.0 }
    - { px: 80.0, py: 80.0 }
    - { px: 130.0, py: 50.0 }
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
  - mark: text
    data: [{ label: Pickups }]
    text: label
    frameAnchor: top-left
width: 300
height: 300
xDomain: [0, 100]
yDomain: [0, 100]
"#;

    let mut dash = LiveDashboard::load_str(yaml, None).expect("loads");
    dash.set_sample(None);
    let initial = dash.present().expect("initial present");
    let count_raster = |dash: &mut LiveDashboard| -> f64 {
        dash.coordinator()
            .chart_rows(0)
            .expect("raster rows")
            .iter()
            .map(|b| {
                let cs = b
                    .column_by_name("__bf_count")
                    .unwrap()
                    .as_any()
                    .downcast_ref::<Float64Array>()
                    .unwrap();
                (0..b.num_rows()).map(|i| cs.value(i)).sum::<f64>()
            })
            .sum()
    };
    assert_eq!(
        count_raster(&mut dash),
        2.0,
        "initially only rows in [0, 100]"
    );

    // Pan x to [50, 150]: row at 20 drops out, row at 130 enters (still 2 rows,
    // including the one past xDomain=100).
    let plot_path = brightfield_spec::analysis::ComponentPath(initial.plots[0].path.clone());
    let _panned = dash
        .apply(Interaction::Navigate {
            plot: plot_path.clone(),
            extent: NavigationExtent {
                x: Some(AxisExtent {
                    column: "px".to_string(),
                    min: 50.0,
                    max: 150.0,
                }),
                y: None,
            },
        })
        .expect("pan presents");
    assert_eq!(
        count_raster(&mut dash),
        2.0,
        "panned [50, 150] counts 80 and 130"
    );
    let xs: Vec<f64> = dash
        .coordinator()
        .chart_rows(0)
        .expect("raster rows")
        .iter()
        .flat_map(|b| {
            let col = b
                .column_by_name("px")
                .unwrap()
                .as_any()
                .downcast_ref::<Float64Array>()
                .unwrap();
            (0..b.num_rows()).map(|i| col.value(i)).collect::<Vec<_>>()
        })
        .collect();
    assert!(
        xs.iter().any(|&x| x > 100.0),
        "panned raster must contain bin centre > 100: {xs:?}"
    );
    let declined = dash.declined_navigation(&plot_path.0);
    assert!(
        declined.is_empty(),
        "inline text mark must not trigger declined_navigation: {declined:?}"
    );

    // Reset navigation: written [0, 100] is restored.
    dash.apply(Interaction::Navigate {
        plot: plot_path,
        extent: NavigationExtent::default(),
    })
    .expect("reset presents");
    let reset_xs: Vec<f64> = dash
        .coordinator()
        .chart_rows(0)
        .expect("raster rows")
        .iter()
        .flat_map(|b| {
            let col = b
                .column_by_name("px")
                .unwrap()
                .as_any()
                .downcast_ref::<Float64Array>()
                .unwrap();
            (0..b.num_rows()).map(|i| col.value(i)).collect::<Vec<_>>()
        })
        .collect();
    assert!(
        reset_xs.iter().all(|&x| (0.0..=100.0).contains(&x)),
        "reset restores written xDomain [0, 100]: {reset_xs:?}"
    );
}

/// Live `SetParam` updating a param-held `xDomain: $ends` re-queries the raster
/// with the new bounds and updates its bin centres and counts.
#[test]
fn set_param_on_raster_domain_requeries_with_new_bounds() {
    use arrow::array::Float64Array;
    use brightfield_engine::coordinator::Interaction;
    use brightfield_shell::pipeline::LiveDashboard;
    use brightfield_spec::ast::SpecValue;

    let yaml = r#"
data:
  pts:
    - { px: 20.0, py: 20.0 }
    - { px: 130.0, py: 50.0 }
    - { px: 140.0, py: 60.0 }
params:
  ends: [0, 100]
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
width: 300
height: 300
xDomain: $ends
yDomain: [0, 100]
"#;

    let mut dash = LiveDashboard::load_str(yaml, None).expect("loads");
    dash.set_sample(None);
    let _ = dash.present().expect("initial present");
    let count_raster = |dash: &mut LiveDashboard| -> f64 {
        dash.coordinator()
            .chart_rows(0)
            .expect("raster rows")
            .iter()
            .map(|b| {
                let cs = b
                    .column_by_name("__bf_count")
                    .unwrap()
                    .as_any()
                    .downcast_ref::<Float64Array>()
                    .unwrap();
                (0..b.num_rows()).map(|i| cs.value(i)).sum::<f64>()
            })
            .sum()
    };
    assert_eq!(count_raster(&mut dash), 1.0, "only px=20 lies in [0, 100]");

    dash.apply(Interaction::SetParam {
        name: "ends".to_string(),
        value: SpecValue::Array(vec![SpecValue::Float(100.0), SpecValue::Float(200.0)]),
    })
    .expect("set param presents");
    assert_eq!(
        count_raster(&mut dash),
        2.0,
        "after SetParam to [100, 200], px=130 and px=140 are counted"
    );
}

/// A standalone raster, raster tile or line density whose rows lie outside its
/// declared `xDomain`/`yDomain` still composes cleanly, keeps its X/Y scales, and
/// does not claim to be empty from navigation.
#[test]
fn standalone_raster_emptied_by_written_domain_keeps_frame_and_scales() {
    use brightfield_shell::pipeline::LiveDashboard;

    for mark in ["raster", "rasterTile", "denseLine"] {
        let yaml = format!(
            r#"
data:
  pts:
    - {{ px: 500.0, py: 500.0 }}
plot:
  - mark: {mark}
    data: {{ from: pts }}
    x: px
    y: py
width: 300
height: 300
xDomain: [0, 100]
yDomain: [0, 100]
"#
        );

        let mut dash = LiveDashboard::load_str(&yaml, None).expect("loads");
        dash.set_sample(None);
        let composed = dash
            .present()
            .expect("empty written-domain raster composes");
        assert_eq!(composed.plots.len(), 1);
        assert!(
            !composed.plots[0].navigated_empty,
            "unnavigated empty written-domain raster must not set navigated_empty"
        );
        assert_eq!(
            composed.plots[0]
                .scales
                .get(Channel::X)
                .and_then(|s| s.domain_min()),
            Some(0.0)
        );
        assert_eq!(
            composed.plots[0]
                .scales
                .get(Channel::X)
                .and_then(|s| s.domain_max()),
            Some(100.0)
        );
        assert_eq!(
            composed.plots[0]
                .scales
                .get(Channel::Y)
                .and_then(|s| s.domain_min()),
            Some(0.0)
        );
        assert_eq!(
            composed.plots[0]
                .scales
                .get(Channel::Y)
                .and_then(|s| s.domain_max()),
            Some(100.0)
        );
    }
}

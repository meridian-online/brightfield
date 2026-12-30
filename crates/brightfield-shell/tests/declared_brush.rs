//! A brush whose selection the file never declares, as an overview and its
//! detail are often written: the detail follows the brush all the same.

use crate::support::picks::{On, Stage, PLAIN};

const SPEC: &str = "data:\n  t:\n  \
    - { a: 1, b: 1 }\n  \
    - { a: 2, b: 2 }\n  \
    - { a: 3, b: 3 }\n  \
    - { a: 9, b: 9 }\n\
    vconcat:\n- width: 400\n  height: 200\n  plot:\n  \
    - { mark: dot, data: { from: t }, x: a, y: b }\n  \
    - { select: intervalX, as: $brush }\n\
    - width: 400\n  height: 200\n  plot:\n  \
    - { mark: dot, data: { from: t, filterBy: $brush }, x: a, y: b }\n";

#[test]
fn a_detail_follows_a_brush_on_an_undeclared_selection() {
    let mut stage = Stage::open(SPEC);
    assert_eq!(stage.rows(1), 4);

    let from = stage.at(0, On::Number(1.5), On::Number(5.0));
    let to = stage.at(0, On::Number(3.5), On::Number(5.0));
    stage.drag(from, to);
    assert_eq!(stage.held("brush").len(), 1);
    assert_eq!(stage.rows(1), 2);
    assert_eq!(stage.rows(0), 4, "the overview keeps every row");

    let off = stage.at(0, On::Number(7.0), On::Number(5.0));
    stage.click(off, PLAIN);
    assert!(stage.held("brush").is_empty());
    assert_eq!(stage.rows(1), 4);
}

/// A brush keeps the rows it is drawn over on an axis of any shape: the ends it
/// publishes are the values its two sides stand on.
#[test]
fn a_brush_on_a_tuned_axis_keeps_the_rows_under_it() {
    for settings in [
        "xScale: pow, xExponent: 2",
        "xScale: sqrt, xReverse: true",
        "xScale: log, xBase: 2",
        "xScale: symlog, xConstant: 5",
        "xRange: [300, 80]",
        "xPercent: true",
        "xRound: true, xClamp: true, xReverse: true",
    ] {
        let keys = settings.replace(", x", "\n  x");
        let mut stage =
            Stage::open(&SPEC.replacen("- width: 400\n", &format!("- width: 400\n  {keys}\n"), 1));
        let from = stage.at(0, On::Number(1.5), On::Number(5.0));
        let to = stage.at(0, On::Number(3.5), On::Number(5.0));
        stage.drag(from, to);
        assert_eq!(stage.held("brush").len(), 1, "{settings}");
        assert_eq!(stage.rows(1), 2, "{settings}: {:?}", stage.held("brush"));
    }
}

/// Where a written range leaves room beside the axis, a brush starts anywhere on
/// the plot. A side past the end of the axis stands on the value the scale gives
/// that pixel, so the brush keeps the rows drawn there. Under `xClamp` it stands
/// on the end of the domain, and the rows past it are left out.
#[test]
fn a_brush_beside_a_narrow_range_reads_past_the_end_of_the_axis() {
    for (clamp, kept) in [("", 3), ("\n  xClamp: true", 1)] {
        let keys = format!("- width: 400\n  xRange: [200, 280]\n  xDomain: [2.5, 9]{clamp}\n");
        let mut stage = Stage::open(&SPEC.replacen("- width: 400\n", &keys, 1));
        let low = stage.at(0, On::Number(2.5), On::Number(5.0));
        let unit = stage.at(0, On::Number(3.5), On::Number(5.0)) - low;
        // Two units left of the axis's low end, where a value of 0.5 would be.
        let from = low - 2.0 * unit;
        stage.drag(from, low + unit);
        let held = stage.held("brush");
        assert_eq!(held.len(), 1, "{clamp}");
        assert_eq!(stage.rows(1), kept, "{clamp}: {held:?}");
    }
}

/// A brush over the second of two layers reads that layer's column, and still
/// stands as a rectangle a press can move.
#[test]
fn a_brush_that_reads_a_second_layers_column_keeps_its_rectangle() {
    let mut stage = Stage::open(
        "data:\n  t:\n  - { a: 1, c: 2, b: 1 }\n  - { a: 5, c: 6, b: 5 }\n  \
         - { a: 9, c: 8, b: 9 }\n\
         width: 400\nheight: 300\nplot:\n\
         - { mark: dot, data: { from: t }, x: a, y: b }\n\
         - { mark: dot, data: { from: t }, x: c, y: b }\n\
         - { select: intervalX, as: $brush }\n",
    );
    let from = stage.at(0, On::Number(4.0), On::Number(3.0));
    let to = stage.at(0, On::Number(7.0), On::Number(3.0));
    stage.drag(from, to);
    let held = stage.held("brush");
    assert!(held.len() == 1 && held[0].contains("\"c\""), "{held:?}");
    assert!(stage.app.chart_doc().composed.plots[0]
        .committed_rect
        .is_some());
}

/// Adding a layer from another table on a chart that already has a brush leaves
/// the brush filtering sibling charts by the original table's column and keeps
/// its committed rectangle drawn.
#[test]
fn adding_a_layer_from_another_table_leaves_an_existing_brush_on_its_original_column() {
    use brightfield_engine::{ColumnProfile, SemanticType};
    use brightfield_shell::shelf_edit::{add_layer, put_column_layer, RuleWritten};
    use brightfield_spec::analysis::ComponentPath;
    use brightfield_spec::layout::PlotAxis;
    use brightfield_spec::{parse_spec, serialise_spec, Format};

    let col = |name: &str| ColumnProfile {
        name: name.to_string(),
        type_name: "DOUBLE".to_string(),
        non_null: 2,
        nulls: 0,
        distinct: 2,
        distinct_approximate: false,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        moments: None,
        temporal: None,
        top: None,
        top_values: Vec::new(),
        example: None,
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    };

    const SPEC: &str = "\
params:
  brush: { select: crossfilter }
data:
  stores:
    - { revenue: 1, margin: 1 }
    - { revenue: 2, margin: 2 }
    - { revenue: 3, margin: 3 }
    - { revenue: 9, margin: 9 }
  benchmarks:
    - { period: 1, goal: 2 }
    - { period: 9, goal: 8 }
vconcat:
  - width: 400
    height: 200
    plot:
      - { mark: dot, data: { from: stores, filterBy: $brush }, x: revenue, y: margin }
      - { select: intervalX, as: $brush }
  - width: 400
    height: 200
    plot:
      - { mark: dot, data: { from: stores, filterBy: $brush }, x: revenue, y: margin }
";
    let mut spec = parse_spec(SPEC, Format::Yaml).expect("parses").spec;
    let plot0 = ComponentPath("root/vconcat[0]".to_string());
    let benchmarks = [col("period"), col("goal")];
    let (_, layer) =
        add_layer(&mut spec, &plot0, "benchmarks", &benchmarks).expect("adds second table layer");
    assert_eq!(layer, 1);
    let kept = RuleWritten::default();
    put_column_layer(
        &mut spec,
        &plot0,
        layer,
        PlotAxis::X,
        "period",
        &benchmarks,
        &kept,
    )
    .expect("binds x on benchmarks layer");
    put_column_layer(
        &mut spec,
        &plot0,
        layer,
        PlotAxis::Y,
        "goal",
        &benchmarks,
        &kept,
    )
    .expect("binds y on benchmarks layer");

    let yaml = serialise_spec(&spec).expect("serialises edited dashboard");
    let mut stage = Stage::open(&yaml);
    assert_eq!(stage.rows(0), 4, "plot 0 stores layer");
    assert_eq!(stage.rows(1), 2, "plot 0 benchmarks layer");
    assert_eq!(stage.rows(2), 4, "plot 1 sibling over stores");

    let from = stage.at(0, On::Number(1.5), On::Number(5.0));
    let to = stage.at(0, On::Number(3.5), On::Number(5.0));
    stage.drag(from, to);

    let held = stage.held("brush");
    assert!(
        held.len() == 1 && held[0].contains("\"revenue\"") && !held[0].contains("\"period\""),
        "brush stayed on stores.revenue: {held:?}"
    );
    assert_eq!(
        stage.rows(2),
        2,
        "sibling chart over stores filtered cleanly"
    );
    assert!(stage.app.chart_doc().composed.plots[0]
        .committed_rect
        .is_some());
}

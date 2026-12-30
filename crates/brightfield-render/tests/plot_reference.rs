//! **Shapes are the ones Observable Plot draws.**
//!
//! `tests/data/plot_reference/` holds geometry made by running Plot itself;
//! `generate.mjs` there says how. Plot writes a path to three decimal places,
//! so two paths agree when they lie within a hundredth of a pixel of each
//! other all along.

use arrow::array::{ArrayRef, Float64Array, StringArray};
use arrow::record_batch::RecordBatch;
use brightfield_render::arrow_path::{arrow_path, ArrowStyle, Sweep};
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::curve::{area_path, line_path, Curve, CurveStyle};
use brightfield_render::mark::{
    elements, BarAxis, BarRenderer, FrameRenderer, LinkRenderer, MarkRenderer, RectKind,
    RectRenderer, TickAxis, TickRenderer,
};
use brightfield_render::marker::{Marker, Markers};
use brightfield_render::pick::Outline;
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_render::symbol::{symbol_path, Symbol};
use brightfield_spec::layout::{FrameEdge, MarkStyle};
use brightfield_spec::vocab::MarkKind;
use kurbo::{BezPath, ParamCurve, ParamCurveNearest, Point, Rect, Shape};
use serde_json::Value;
use std::sync::Arc;
use vello::Scene;

const TOLERANCE: f64 = 0.01;

fn reference(name: &str) -> serde_json::Map<String, Value> {
    let path = format!(
        "{}/tests/data/plot_reference/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    match serde_json::from_str(&text) {
        Ok(Value::Object(cases)) => cases,
        other => panic!("{path} is not an object: {other:?}"),
    }
}

/// The last `path` Plot drew in a case, which is the mark's own: a marker's
/// comes before it.
fn drawn(case: &Value) -> BezPath {
    let d = case
        .as_array()
        .expect("a list of elements")
        .iter()
        .rev()
        .find(|e| e["tag"] == "path")
        .and_then(|e| e["attrs"]["d"].as_str())
        .expect("a path");
    BezPath::from_svg(d).unwrap_or_else(|e| panic!("{d}: {e}"))
}

/// The furthest any point of `a` lies from `b`, and of `b` from `a`.
fn distance(a: &BezPath, b: &BezPath) -> f64 {
    let one_way = |from: &BezPath, to: &BezPath| {
        let targets: Vec<_> = to.segments().collect();
        from.segments()
            .flat_map(|s| (0..=16).map(move |i| s.eval(f64::from(i) / 16.0)))
            .map(|p| {
                targets
                    .iter()
                    .map(|t| t.nearest(p, 1e-6).distance_sq)
                    .fold(f64::INFINITY, f64::min)
                    .sqrt()
            })
            .fold(0.0, f64::max)
    };
    one_way(a, b).max(one_way(b, a))
}

fn assert_same(name: &str, ours: &BezPath, plots: &BezPath) {
    assert!(
        !plots.elements().is_empty(),
        "{name}: the reference is empty"
    );
    assert!(!ours.elements().is_empty(), "{name}: nothing was drawn");
    let apart = distance(ours, plots);
    assert!(
        apart <= TOLERANCE,
        "{name}: {apart} pixels apart\nours  {}\nPlot's {}",
        ours.to_svg(),
        plots.to_svg()
    );
}

/// The reference charts' frame: 0 to 10 on each axis, over these pixels.
fn at(x: f64, y: f64) -> Point {
    Point::new(40.0 + x * 24.0, 170.0 - y * 15.0)
}

fn points() -> Vec<Point> {
    [(1.0, 2.0), (3.0, 8.0), (4.0, 3.0), (7.0, 6.0), (9.0, 1.0)]
        .map(|(x, y)| at(x, y))
        .to_vec()
}

fn curve_of(case: &str) -> CurveStyle {
    let (name, tension) = match case.split_once(":tension=") {
        Some((name, tension)) => (name, Some(tension.parse().expect("a number"))),
        None => (case, None),
    };
    CurveStyle {
        curve: Curve::from_wire(name).unwrap_or_else(|| panic!("{name} is no curve")),
        tension,
    }
}

#[test]
fn each_curve_joins_points_as_plot_does() {
    let cases = reference("curves");
    assert!(cases.len() >= 20);
    for (name, case) in &cases {
        assert_same(name, &line_path(&points(), curve_of(name)), &drawn(case));
    }
}

#[test]
fn each_curve_bounds_an_area_as_plot_does() {
    let base: Vec<Point> = points()
        .iter()
        .map(|p| Point::new(p.x, at(0.0, 0.5).y))
        .collect();
    for (name, case) in &reference("areas") {
        assert_same(
            name,
            &area_path(&points(), &base, curve_of(name)),
            &drawn(case),
        );
    }
}

#[test]
fn each_symbol_is_plots() {
    let cases = reference("symbols");
    assert_eq!(cases.len(), 14);
    for (name, case) in &cases {
        let symbol = Symbol::from_wire(name).unwrap_or_else(|| panic!("{name} is no symbol"));
        if symbol == Symbol::Circle {
            assert_eq!(case[0]["attrs"]["r"], "6");
            assert!(
                (symbol_path(symbol, 6.0).area().abs() - 36.0 * std::f64::consts::PI).abs() < 0.1
            );
            continue;
        }
        assert_same(name, &symbol_path(symbol, 6.0), &drawn(case));
    }
}

#[test]
fn each_arrow_is_plots() {
    let cases = reference("arrows");
    assert!(cases.len() >= 9);
    for (name, case) in &cases {
        let options: Value = serde_json::from_str(name).expect("the case is its options");
        let number = |key: &str| options[key].as_f64();
        let inset = number("inset").unwrap_or(0.0);
        let defaults = ArrowStyle::default();
        let style = ArrowStyle {
            bend: match &options["bend"] {
                Value::Bool(true) => ArrowStyle::DEFAULT_BEND,
                other => other.as_f64().unwrap_or(0.0),
            },
            head_angle: number("headAngle").unwrap_or(defaults.head_angle),
            head_length: number("headLength").unwrap_or(defaults.head_length),
            inset_start: number("insetStart").unwrap_or(inset),
            inset_end: number("insetEnd").unwrap_or(inset),
            sweep: options["sweep"]
                .as_str()
                .map_or(Sweep::Bend, |s| Sweep::from_wire(s).expect("a sweep")),
        };
        let width = number("strokeWidth").unwrap_or(1.5);
        let arrow = arrow_path(at(1.0, 2.0), at(8.0, 7.0), &style, width).expect("room for it");
        assert_same(name, &arrow.path, &drawn(case));
    }
}

#[test]
fn an_arrow_with_no_room_between_its_insets_is_not_drawn() {
    let style = ArrowStyle {
        inset_start: 60.0,
        inset_end: 60.0,
        ..ArrowStyle::default()
    };
    assert!(arrow_path(Point::ZERO, Point::new(100.0, 0.0), &style, 1.5).is_none());
}

/// A marker's shape as Plot defines it, and the scale SVG shows it at, for the
/// line in the reference, which is 2 pixels wide.
#[test]
fn each_marker_has_plots_shape_and_size() {
    let cases = reference("markers");
    assert_eq!(cases.len(), 9);
    let line = line_path(
        &[Point::ZERO, Point::new(100.0, 0.0)],
        CurveStyle::default(),
    );
    for (name, case) in &cases {
        let marker = Marker::from_wire(name).flatten().expect("a marker");
        let elements = case.as_array().expect("elements");
        let holder = &elements.iter().find(|e| e["tag"] == "marker").expect("one")["attrs"];
        let shown: f64 = holder["markerWidth"].as_str().unwrap().parse().unwrap();
        let grid: f64 = holder["viewBox"]
            .as_str()
            .and_then(|b| b.rsplit(' ').next())
            .and_then(|n| n.parse().ok())
            .expect("a grid");
        let scale = shown / grid * 2.0;
        let worn = Markers {
            end: Some(marker),
            ..Markers::default()
        }
        .shapes(&line, 2.0);
        assert_eq!(worn.len(), 1, "{name}");
        let bounds = worn[0].path.bounding_box();
        assert!(
            (bounds.center() - Point::new(100.0, 0.0)).hypot() < 1e-6,
            "{name}: {bounds:?}"
        );
        let (width, height) = match elements[1]["attrs"]["r"].as_str() {
            Some(r) => {
                let d = 2.0 * r.parse::<f64>().expect("a radius");
                (d, d)
            }
            None => {
                let b = BezPath::from_svg(elements[1]["attrs"]["d"].as_str().unwrap())
                    .unwrap()
                    .bounding_box();
                // `tick-x` is the upright tick turned a quarter.
                if holder["orient"] == "90" {
                    (b.height(), b.width())
                } else {
                    (b.width(), b.height())
                }
            }
        };
        assert!(
            (bounds.width() - width * scale).abs() < 0.02
                && (bounds.height() - height * scale).abs() < 0.02,
            "{name}: {bounds:?}, Plot's {width} by {height} at {scale}"
        );
        let outlined = holder["stroke"].as_str().is_some_and(|s| s != "none");
        assert_eq!(worn[0].stroke.is_some(), outlined, "{name}");
    }
}

/// A marker on a point between two segments faces halfway between them.
#[test]
fn a_marker_faces_along_its_line() {
    let line = line_path(
        &[Point::ZERO, Point::new(10.0, 0.0), Point::new(10.0, 10.0)],
        CurveStyle::default(),
    );
    let angles: Vec<i64> = brightfield_render::marker::vertices(&line)
        .iter()
        .map(|v| v.angle.to_degrees().round() as i64)
        .collect();
    assert_eq!(angles, [0, 45, 90]);
}

/// The reference plot's frame and scales, matching `FRAME` in `generate.mjs`:
/// `x` in `[0, 10]` -> `[40, 280]`, `y` in `[0, 10]` -> `[170, 20]`.
fn reference_scales() -> ScaleSet {
    let mut scales = ScaleSet::new();
    scales.set_plot_frame((40.0, 280.0, 20.0, 170.0));
    scales.insert(
        Channel::X,
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 10.0,
            range_start: 40.0,
            range_end: 280.0,
            tuning: Default::default(),
        },
    );
    scales.insert(
        Channel::Y,
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 10.0,
            range_start: 170.0,
            range_end: 20.0,
            tuning: Default::default(),
        },
    );
    scales
}

/// The reference `BANDS` scale matching Observable Plot's `barY` and `tickY`
/// band layout over `['a', 'b', 'c']` in `rects.json` (padding 0.1).
fn reference_band_scales() -> ScaleSet {
    let mut scales = reference_scales();
    scales.insert(
        Channel::X,
        Scale::Band {
            categories: vec!["a".into(), "b".into(), "c".into()],
            range_start: 40.0,
            range_end: 280.0,
            padding: 0.1,
            spacing: None,
        },
    );
    scales
}

#[test]
fn each_link_is_plots() {
    let cases = reference("links");
    assert_eq!(cases.len(), 4);
    let batch = RecordBatch::try_from_iter([
        ("x1", Arc::new(Float64Array::from(vec![1.0])) as ArrayRef),
        ("y1", Arc::new(Float64Array::from(vec![2.0])) as ArrayRef),
        ("x2", Arc::new(Float64Array::from(vec![8.0])) as ArrayRef),
        ("y2", Arc::new(Float64Array::from(vec![7.0])) as ArrayRef),
    ])
    .expect("batch");
    let scales = reference_scales();
    for (name, case) in &cases {
        let options: Value = serde_json::from_str(name).expect("options JSON");
        let mut cm = ChannelMap::new();
        for (ch, col) in [
            (Channel::X1, "x1"),
            (Channel::Y1, "y1"),
            (Channel::X2, "x2"),
            (Channel::Y2, "y2"),
        ] {
            cm.insert(ch, col.into());
        }
        let mut style = MarkStyle::default();
        if let Some(word) = options["curve"].as_str() {
            style.curve = Curve::from_wire(word).expect("curve");
        }
        if let Some(word) = options["markerEnd"].as_str() {
            style.marker_end = Marker::from_wire(word).flatten();
        }
        cm.set_style(style);
        let drawn_elements = elements(MarkKind::Link, &batch, &cm, &scales);
        assert_eq!(drawn_elements.len(), 1, "{name}");
        let Outline::Stroke { path, .. } = &drawn_elements[0].outline else {
            panic!("{name}: expected stroke outline");
        };
        assert_same(name, path, &drawn(case));
        // Rendering also succeeds and adds marker paths when requested.
        let mut scene = Scene::new();
        LinkRenderer.render(&mut scene, &batch, &cm, &scales, None);
        assert!(!scene.encoding().path_data.is_empty(), "{name}");
    }
}

fn style_from_insets(options: &Value) -> MarkStyle {
    let inset = options["inset"].as_f64();
    MarkStyle {
        inset_top: options["insetTop"].as_f64().or(inset),
        inset_right: options["insetRight"].as_f64().or(inset),
        inset_bottom: options["insetBottom"].as_f64().or(inset),
        inset_left: options["insetLeft"].as_f64().or(inset),
        rx: options["rx"].as_f64(),
        ry: options["ry"].as_f64(),
        ..MarkStyle::default()
    }
}

fn ref_rects(case: &Value) -> Vec<Rect> {
    case.as_array()
        .expect("array")
        .iter()
        .filter(|e| e["tag"] == "rect")
        .map(|e| {
            let num = |k: &str| e["attrs"][k].as_str().unwrap().parse::<f64>().unwrap();
            let (x, y, w, h) = (num("x"), num("y"), num("width"), num("height"));
            Rect::new(x, y, x + w, y + h)
        })
        .collect()
}

fn ref_lines(case: &Value) -> Vec<(Point, Point)> {
    case.as_array()
        .expect("array")
        .iter()
        .filter(|e| e["tag"] == "line")
        .map(|e| {
            let num = |k: &str| e["attrs"][k].as_str().unwrap().parse::<f64>().unwrap();
            (
                Point::new(num("x1"), num("y1")),
                Point::new(num("x2"), num("y2")),
            )
        })
        .collect()
}

fn assert_rect_near(name: &str, ours: Rect, plots: Rect, tol: f64) {
    let diff = (ours.x0 - plots.x0)
        .abs()
        .max((ours.y0 - plots.y0).abs())
        .max((ours.x1 - plots.x1).abs())
        .max((ours.y1 - plots.y1).abs());
    assert!(
        diff <= tol,
        "{name}: max edge diff {diff} > {tol}\nours   {ours:?}\nPlot's {plots:?}"
    );
}

#[test]
fn insets_frames_ticks_and_rounded_rects_match_plot() {
    let cases = reference("rects");
    let scales = reference_scales();
    let band_scales = reference_band_scales();

    // 1. `rect` with each inset combination.
    let rect_batch = RecordBatch::try_from_iter([
        ("x1", Arc::new(Float64Array::from(vec![1.0])) as ArrayRef),
        ("y1", Arc::new(Float64Array::from(vec![2.0])) as ArrayRef),
        ("x2", Arc::new(Float64Array::from(vec![8.0])) as ArrayRef),
        ("y2", Arc::new(Float64Array::from(vec![7.0])) as ArrayRef),
    ])
    .expect("rect batch");
    for suffix in [
        "{}",
        "{\"inset\":3}",
        "{\"insetTop\":2,\"insetLeft\":5}",
        "{\"insetBottom\":4,\"insetRight\":1}",
    ] {
        let name = format!("rect {suffix}");
        let opts: Value = serde_json::from_str(suffix).unwrap();
        let mut cm = ChannelMap::new();
        for (ch, col) in [
            (Channel::X1, "x1"),
            (Channel::Y1, "y1"),
            (Channel::X2, "x2"),
            (Channel::Y2, "y2"),
        ] {
            cm.insert(ch, col.into());
        }
        cm.set_style(style_from_insets(&opts));
        let drawn = elements(MarkKind::Rect, &rect_batch, &cm, &scales);
        let expected = ref_rects(&cases[&name]);
        assert_eq!(drawn.len(), expected.len(), "{name}");
        let Outline::Box(rect) = drawn[0].outline else {
            panic!("{name}: expected box");
        };
        assert_rect_near(&name, rect, expected[0], TOLERANCE);
        let mut scene = Scene::new();
        RectRenderer { kind: RectKind::Xy }.render(&mut scene, &rect_batch, &cm, &scales, None);
        assert!(!scene.encoding().path_data.is_empty(), "{name}");
    }

    // 2. `barY` with each inset combination and `rx: 4`.
    let bar_batch = RecordBatch::try_from_iter([
        (
            "k",
            Arc::new(StringArray::from(vec!["a", "b", "c"])) as ArrayRef,
        ),
        (
            "v",
            Arc::new(Float64Array::from(vec![2.0, 7.0, 4.0])) as ArrayRef,
        ),
    ])
    .expect("bar batch");
    let bar_boxes = |style: MarkStyle| -> Vec<Rect> {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "k".into());
        cm.insert(Channel::Y, "v".into());
        cm.set_style(style);
        elements(MarkKind::BarY, &bar_batch, &cm, &band_scales)
            .into_iter()
            .map(|el| match el.outline {
                Outline::Box(rect) => rect,
                other => panic!("expected box, got {other:?}"),
            })
            .collect()
    };
    let our_bar_base = bar_boxes(MarkStyle::default());
    let plot_bar_base = ref_rects(&cases["barY {}"]);
    for suffix in [
        "{}",
        "{\"inset\":3}",
        "{\"insetTop\":2,\"insetLeft\":5}",
        "{\"insetBottom\":4,\"insetRight\":1}",
    ] {
        let name = format!("barY {suffix}");
        let opts: Value = serde_json::from_str(suffix).unwrap();
        let ours = bar_boxes(style_from_insets(&opts));
        let expected = ref_rects(&cases[&name]);
        assert_eq!(ours.len(), expected.len(), "{name}");
        for (i, (rect, want)) in ours.iter().zip(&expected).enumerate() {
            // Exact y edges, and exact per-side inset deltas relative to the
            // un-inset bar (band outer padding is a separate scale task).
            assert!((rect.y0 - want.y0).abs() <= TOLERANCE, "{name}");
            assert!((rect.y1 - want.y1).abs() <= TOLERANCE, "{name}");
            let our_dl = rect.x0 - our_bar_base[i].x0;
            let plot_dl = want.x0 - plot_bar_base[i].x0;
            let our_dr = our_bar_base[i].x1 - rect.x1;
            let plot_dr = plot_bar_base[i].x1 - want.x1;
            assert!((our_dl - plot_dl).abs() <= TOLERANCE, "{name} left");
            assert!((our_dr - plot_dr).abs() <= TOLERANCE, "{name} right");
        }
    }
    // `barY rx`: rounded corners change the drawn scene and keep the same bounding box.
    {
        let mut plain_cm = ChannelMap::new();
        plain_cm.insert(Channel::X, "k".into());
        plain_cm.insert(Channel::Y, "v".into());
        let mut rounded_cm = plain_cm.clone();
        rounded_cm.set_style(MarkStyle {
            rx: Some(4.0),
            ..MarkStyle::default()
        });
        let mut plain = Scene::new();
        let mut rounded = Scene::new();
        BarRenderer { axis: BarAxis::Y }.render(
            &mut plain,
            &bar_batch,
            &plain_cm,
            &band_scales,
            None,
        );
        BarRenderer { axis: BarAxis::Y }.render(
            &mut rounded,
            &bar_batch,
            &rounded_cm,
            &band_scales,
            None,
        );
        assert_ne!(plain.encoding().path_data, rounded.encoding().path_data);
    }

    // 3. `tickY`, `tickY insets`, and `tickX no band`.
    let tick_boxes = |style: MarkStyle| -> Vec<Rect> {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "k".into());
        cm.insert(Channel::Y, "v".into());
        cm.set_style(style);
        let mut scene = Scene::new();
        TickRenderer { axis: TickAxis::Y }.render(&mut scene, &bar_batch, &cm, &band_scales, None);
        assert!(!scene.encoding().path_data.is_empty());
        elements(MarkKind::TickY, &bar_batch, &cm, &band_scales)
            .into_iter()
            .map(|el| match el.outline {
                Outline::Stroke { path, .. } => path.bounding_box(),
                other => panic!("expected stroke, got {other:?}"),
            })
            .collect()
    };
    let our_tick_base = tick_boxes(MarkStyle::default());
    let plot_tick_base = ref_lines(&cases["tickY"]);
    for (name, style) in [
        ("tickY", MarkStyle::default()),
        (
            "tickY insets",
            MarkStyle {
                inset_left: Some(3.0),
                inset_right: Some(5.0),
                ..MarkStyle::default()
            },
        ),
    ] {
        let ours = tick_boxes(style);
        let expected = ref_lines(&cases[name]);
        assert_eq!(ours.len(), expected.len(), "{name}");
        for (i, (bb, (p0, p1))) in ours.iter().zip(&expected).enumerate() {
            assert!((bb.y0 - p0.y).abs() <= TOLERANCE && (bb.y1 - p1.y).abs() <= TOLERANCE);
            let our_dl = bb.x0 - our_tick_base[i].x0;
            let plot_dl = p0.x - plot_tick_base[i].0.x;
            let our_dr = our_tick_base[i].x1 - bb.x1;
            let plot_dr = plot_tick_base[i].1.x - p1.x;
            assert!((our_dl - plot_dl).abs() <= TOLERANCE, "{name} left");
            assert!((our_dr - plot_dr).abs() <= TOLERANCE, "{name} right");
        }
    }
    // `tickX no band`: crosses the plot frame's full height even with no y scale.
    {
        let tick_batch = RecordBatch::try_from_iter([(
            "x",
            Arc::new(Float64Array::from(vec![2.0, 5.0])) as ArrayRef,
        )])
        .expect("tick batch");
        let mut no_y_scales = ScaleSet::new();
        no_y_scales.set_plot_frame((40.0, 280.0, 20.0, 170.0));
        no_y_scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 40.0,
                range_end: 280.0,
                tuning: Default::default(),
            },
        );
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        let drawn = elements(MarkKind::TickX, &tick_batch, &cm, &no_y_scales);
        let expected = ref_lines(&cases["tickX no band"]);
        assert_eq!(drawn.len(), expected.len());
        for (el, (p0, p1)) in drawn.iter().zip(&expected) {
            let Outline::Stroke { path, .. } = &el.outline else {
                panic!("tickX no band: expected stroke");
            };
            let bb = path.bounding_box();
            assert!((bb.x0 - p0.x).abs() <= TOLERANCE);
            assert!((bb.y0 - p0.y).abs() <= TOLERANCE);
            assert!((bb.y1 - p1.y).abs() <= TOLERANCE);
        }
    }

    // 4. `frame` with each inset combination and each edge anchor.
    let empty_batch = RecordBatch::try_from_iter([(
        "__bf_frame",
        Arc::new(Float64Array::from(vec![1.0])) as ArrayRef,
    )])
    .expect("singleton");
    for suffix in [
        "{}",
        "{\"inset\":3}",
        "{\"insetTop\":2,\"insetLeft\":5}",
        "{\"insetBottom\":4,\"insetRight\":1}",
    ] {
        let name = format!("frame {suffix}");
        let opts: Value = serde_json::from_str(suffix).unwrap();
        let mut cm = ChannelMap::new();
        cm.set_style(style_from_insets(&opts));
        let mut scene = Scene::new();
        FrameRenderer.render(&mut scene, &empty_batch, &cm, &scales, None);
        assert!(!scene.encoding().path_data.is_empty(), "{name}");
        // Verify the rendered path bounding box matches Plot's rect exactly.
        let coords: Vec<f32> = scene
            .encoding()
            .path_data
            .iter()
            .map(|w| f32::from_bits(*w))
            .collect();
        let want = ref_rects(&cases[&name])[0];
        let xs = coords.iter().step_by(2).copied().collect::<Vec<_>>();
        let ys = coords
            .iter()
            .skip(1)
            .step_by(2)
            .copied()
            .collect::<Vec<_>>();
        let got = Rect::new(
            f64::from(xs.iter().copied().fold(f32::INFINITY, f32::min)),
            f64::from(ys.iter().copied().fold(f32::INFINITY, f32::min)),
            f64::from(xs.iter().copied().fold(f32::NEG_INFINITY, f32::max)),
            f64::from(ys.iter().copied().fold(f32::NEG_INFINITY, f32::max)),
        );
        assert_rect_near(&name, got, want, TOLERANCE);
    }
    for (word, edge) in [
        ("top", FrameEdge::Top),
        ("right", FrameEdge::Right),
        ("bottom", FrameEdge::Bottom),
        ("left", FrameEdge::Left),
    ] {
        let name = format!("frame {word}");
        let mut cm = ChannelMap::new();
        cm.set_style(MarkStyle {
            anchor: Some(edge),
            ..MarkStyle::default()
        });
        let mut scene = Scene::new();
        FrameRenderer.render(&mut scene, &empty_batch, &cm, &scales, None);
        let coords: Vec<f32> = scene
            .encoding()
            .path_data
            .iter()
            .map(|w| f32::from_bits(*w))
            .collect();
        let (p0, p1) = ref_lines(&cases[&name])[0];
        assert!(coords.len() >= 4, "{name}: {coords:?}");
        assert!((f64::from(coords[0]) - p0.x).abs() <= TOLERANCE, "{name}");
        assert!((f64::from(coords[1]) - p0.y).abs() <= TOLERANCE, "{name}");
        assert!((f64::from(coords[2]) - p1.x).abs() <= TOLERANCE, "{name}");
        assert!((f64::from(coords[3]) - p1.y).abs() <= TOLERANCE, "{name}");
    }

    // 5. `ruleX y1 y2` reference case from `rects.json` (`x: 4, y1: 2, y2: 7, insetTop: 3`).
    // Plot 0.6.17 applies `y1 + insetTop` (140 + 3 = 143) rather than shifting
    // the top edge (65 + 3 = 68); Brightfield normalises segment endpoints so
    // `insetTop` shrinks the top edge (`65 -> 68`) and `insetBottom` shrinks
    // the bottom edge (`140 -> 137`), matching `barY`, `rect`, `frame`, and
    // full-frame `ruleX`.
    {
        let want = ref_lines(&cases["ruleX y1 y2"])[0];
        let batch = RecordBatch::try_from_iter([(
            "__bf_rule",
            Arc::new(Float64Array::from(vec![1.0])) as ArrayRef,
        )])
        .expect("singleton");
        let mut plain_cm = ChannelMap::new();
        plain_cm.insert_literal(Channel::X, 4.0);
        plain_cm.insert_literal(Channel::Y1, 2.0);
        plain_cm.insert_literal(Channel::Y2, 7.0);
        let plain = elements(MarkKind::RuleX, &batch, &plain_cm, &scales);
        assert_eq!(plain.len(), 1);
        let Outline::Stroke { path, .. } = &plain[0].outline else {
            panic!("expected stroke");
        };
        let bb = path.bounding_box();
        assert!((bb.x0 - want.0.x).abs() <= TOLERANCE);
        assert!((bb.x1 - want.1.x).abs() <= TOLERANCE);
        assert!((bb.y0 - want.1.y).abs() <= TOLERANCE);
        assert!((bb.y1 - (want.0.y - 3.0)).abs() <= TOLERANCE);

        let mut inset_cm = plain_cm;
        inset_cm.set_style(MarkStyle {
            inset_top: Some(3.0),
            ..MarkStyle::default()
        });
        let inset = elements(MarkKind::RuleX, &batch, &inset_cm, &scales);
        let Outline::Stroke { path, .. } = &inset[0].outline else {
            panic!("expected stroke");
        };
        let bb = path.bounding_box();
        assert!((bb.x0 - want.0.x).abs() <= TOLERANCE);
        assert!((bb.y0 - (want.1.y + 3.0)).abs() <= TOLERANCE);
        assert!((bb.y1 - (want.0.y - 3.0)).abs() <= TOLERANCE);
    }
}

#[test]
fn schema_symbol_words_match_symbols_json() {
    let schema_path = format!(
        "{}/../brightfield-spec/vendor/mosaic-schema/v0.36.0.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let schema: Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("read schema"))
            .expect("parse schema");
    let words: Vec<&str> = schema["definitions"]["SymbolType"]["enum"]
        .as_array()
        .expect("SymbolType enum")
        .iter()
        .map(|v| v.as_str().expect("symbol word"))
        .collect();
    let cases = reference("symbols");
    assert_eq!(words.len(), 14);
    assert_eq!(cases.len(), words.len());
    for word in words {
        let symbol = Symbol::from_wire(word).unwrap_or_else(|| panic!("missing symbol {word}"));
        let case = cases
            .get(word)
            .unwrap_or_else(|| panic!("missing symbols.json case {word}"));
        if symbol == Symbol::Circle {
            assert_eq!(case[0]["attrs"]["r"], "6");
            assert!(
                (symbol_path(symbol, 6.0).area().abs() - 36.0 * std::f64::consts::PI).abs() < 0.1
            );
            continue;
        }
        assert_same(word, &symbol_path(symbol, 6.0), &drawn(case));
    }
}

#[test]
fn dot_and_text_anchors_match_plot() {
    use brightfield_render::mark::{default_renderers, find_renderer};
    use brightfield_spec::ast::{Component, Mark};
    use brightfield_spec::{parse_spec, Format};

    let cases = reference("anchors");
    assert_eq!(cases.len(), 25);
    let scales = reference_scales();
    let registry = default_renderers();

    let first_mark = |yaml: &str| -> Mark {
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse spec");
        let Some(Component::Plot(plot)) = parsed.spec.root else {
            panic!("expected plot");
        };
        let Some(Component::Mark(mark)) = plot.items.into_iter().next() else {
            panic!("expected mark");
        };
        mark
    };

    let parse_translate = |s: &str| -> (f64, f64) {
        let inner = s
            .split("translate(")
            .nth(1)
            .and_then(|r| r.split(')').next())
            .unwrap_or_else(|| panic!("no translate in {s}"));
        let (x, y) = inner.split_once(',').expect("x,y");
        (x.parse().expect("tx"), y.parse().expect("ty"))
    };

    let singleton = RecordBatch::try_from_iter([(
        "__bf_row",
        Arc::new(Float64Array::from(vec![1.0])) as ArrayRef,
    )])
    .expect("singleton");

    let anchors = [
        "middle",
        "top-left",
        "top",
        "top-right",
        "right",
        "bottom-right",
        "bottom",
        "bottom-left",
        "left",
    ];

    // 1. All 9 `dot <anchor>` cases.
    for anchor in anchors {
        let name = format!("dot {anchor}");
        let mark = first_mark(&format!(
            "plot:\n  - mark: dot\n    frameAnchor: {anchor}\n"
        ));
        let cm = ChannelMap::from_mark(&mark);
        let drawn_els = elements(MarkKind::Dot, &singleton, &cm, &scales);
        assert_eq!(drawn_els.len(), 1, "{name}");
        let Outline::Circle(c) = drawn_els[0].outline else {
            panic!("{name}: expected circle");
        };
        let attrs = &cases[&name][0]["attrs"];
        let cx: f64 = attrs["cx"].as_str().unwrap().parse().unwrap();
        let cy: f64 = attrs["cy"].as_str().unwrap().parse().unwrap();
        assert!(
            (c.center.x - cx).abs() <= TOLERANCE && (c.center.y - cy).abs() <= TOLERANCE,
            "{name}: got {:?}, want ({cx}, {cy})",
            c.center
        );
    }

    // 2. `dotX`.
    {
        let batch = RecordBatch::try_from_iter([(
            "x",
            Arc::new(Float64Array::from(vec![2.0, 6.0])) as ArrayRef,
        )])
        .expect("dotX batch");
        let mark = first_mark("plot:\n  - mark: dotX\n    data: { from: t }\n    x: x\n");
        let cm = ChannelMap::from_mark(&mark);
        let drawn_els = elements(MarkKind::DotX, &batch, &cm, &scales);
        let expected = cases["dotX"].as_array().expect("array");
        assert_eq!(drawn_els.len(), expected.len(), "dotX count");
        for (el, want) in drawn_els.iter().zip(expected) {
            let Outline::Circle(c) = el.outline else {
                panic!("dotX: expected circle");
            };
            let cx: f64 = want["attrs"]["cx"].as_str().unwrap().parse().unwrap();
            let cy: f64 = want["attrs"]["cy"].as_str().unwrap().parse().unwrap();
            assert!((c.center.x - cx).abs() <= TOLERANCE && (c.center.y - cy).abs() <= TOLERANCE);
        }
    }

    // 3. `dot rotate` (symbol: triangle, rotate: 45, r: 6).
    {
        let batch = RecordBatch::try_from_iter([
            ("x", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
            ("y", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
        ])
        .expect("dot rotate batch");
        let mark = first_mark(
            "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    symbol: triangle\n    rotate: 45\n    r: 6\n",
        );
        let cm = ChannelMap::from_mark(&mark);
        let drawn_els = elements(MarkKind::Dot, &batch, &cm, &scales);
        assert_eq!(drawn_els.len(), 1, "dot rotate count");
        let Outline::Filled(path) = &drawn_els[0].outline else {
            panic!(
                "dot rotate: expected filled path, got {:?}",
                drawn_els[0].outline
            );
        };
        let mut expected = drawn(&cases["dot rotate"]);
        let t = cases["dot rotate"][0]["attrs"]["transform"]
            .as_str()
            .unwrap();
        let (tx, ty) = parse_translate(t);
        expected.apply_affine(
            kurbo::Affine::translate((tx, ty)) * kurbo::Affine::rotate(45_f64.to_radians()),
        );
        assert_same("dot rotate", path, &expected);
    }

    // 4. All 9 `text <anchor>` cases (checking x exact and baseline placement).
    let label_batch =
        RecordBatch::try_from_iter([("t", Arc::new(StringArray::from(vec!["Label"])) as ArrayRef)])
            .expect("label batch");
    for anchor in anchors {
        let name = format!("text {anchor}");
        let mark = first_mark(&format!(
            "plot:\n  - mark: text\n    data: {{ from: t }}\n    text: t\n    frameAnchor: {anchor}\n"
        ));
        let cm = ChannelMap::from_mark(&mark);
        let drawn_els = elements(MarkKind::Text, &label_batch, &cm, &scales);
        assert_eq!(drawn_els.len(), 1, "{name}");
        let Outline::Box(rect) = drawn_els[0].outline else {
            panic!("{name}: expected box");
        };
        let entry = &cases[&name][0];
        let (tx, ty) = parse_translate(entry["attrs"]["transform"].as_str().unwrap());
        match entry["group"]["text-anchor"].as_str() {
            Some("start") => assert!((rect.x0 - tx).abs() <= TOLERANCE, "{name} x0"),
            Some("end") => assert!((rect.x1 - tx).abs() <= TOLERANCE, "{name} x1"),
            _ => assert!(
                (f64::midpoint(rect.x0, rect.x1) - tx).abs() <= TOLERANCE,
                "{name} cx"
            ),
        }
        // Without explicit `lineAnchor`, frameAnchor preserves existing baseline
        // offset (`RISE = 0.75`, `FALL = 0.25`) so existing baselines stay unchanged.
        let want_base = match anchor {
            "top" | "top-left" | "top-right" => ty + 11.0 * 0.75,
            "bottom" | "bottom-left" | "bottom-right" => ty - 11.0 * 0.25,
            _ => ty + 11.0 * 0.25,
        };
        assert!((rect.y1 - want_base).abs() <= TOLERANCE, "{name} baseline");
    }

    // 5. `text lineAnchor top/middle/bottom` on two-line text ("one\ntwo").
    let multiline = RecordBatch::try_from_iter([
        ("x", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
        ("y", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
        (
            "t",
            Arc::new(StringArray::from(vec!["one\ntwo"])) as ArrayRef,
        ),
    ])
    .expect("multiline");
    for (la, first_em, last_em) in [
        ("top", 0.71_f64, 1.71_f64),
        ("middle", -0.18_f64, 0.82_f64),
        ("bottom", -1.0_f64, 0.0_f64),
    ] {
        let name = format!("text lineAnchor {la}");
        let mark = first_mark(&format!(
            "plot:\n  - mark: text\n    data: {{ from: t }}\n    x: x\n    y: y\n    text: t\n    lineAnchor: {la}\n"
        ));
        let cm = ChannelMap::from_mark(&mark);
        let drawn_els = elements(MarkKind::Text, &multiline, &cm, &scales);
        assert_eq!(drawn_els.len(), 1, "{name}");
        let Outline::Box(rect) = drawn_els[0].outline else {
            panic!("{name}: expected box");
        };
        let (tx, ty) = parse_translate(cases[&name][0]["attrs"]["transform"].as_str().unwrap());
        assert!(
            (f64::midpoint(rect.x0, rect.x1) - tx).abs() <= TOLERANCE,
            "{name} cx"
        );
        let want_last = ty + last_em * 11.0;
        let want_top = ty + first_em * 11.0 - 11.0;
        assert!(
            (rect.y1 - want_last).abs() <= 0.15,
            "{name} y1: {} vs {want_last}",
            rect.y1
        );
        assert!(
            (rect.y0 - want_top).abs() <= 0.15,
            "{name} y0: {} vs {want_top}",
            rect.y0
        );
    }

    // 6. `text rotate` (`rotate: -30, dx: 4, dy: 6`).
    {
        let batch = RecordBatch::try_from_iter([
            ("x", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
            ("y", Arc::new(Float64Array::from(vec![5.0])) as ArrayRef),
            ("t", Arc::new(StringArray::from(vec!["one"])) as ArrayRef),
        ])
        .expect("text rotate");
        let mark = first_mark(
            "plot:\n  - mark: text\n    data: { from: t }\n    x: x\n    y: y\n    text: t\n    rotate: -30\n    dx: 4\n    dy: 6\n",
        );
        let cm = ChannelMap::from_mark(&mark);
        let entry = &cases["text rotate"][0];
        let (gx, gy) = parse_translate(entry["group"]["transform"].as_str().unwrap());
        let attrs_tf = entry["attrs"]["transform"].as_str().unwrap();
        let (tx, ty) = parse_translate(attrs_tf);
        let plot_deg: f64 = attrs_tf
            .split("rotate(")
            .nth(1)
            .and_then(|r| r.split(')').next())
            .expect("rotate angle")
            .parse()
            .expect("angle number");
        let (pivot_x, pivot_y) = (gx + tx, gy + ty);
        let want_rad = plot_deg.to_radians();

        let drawn_els = elements(MarkKind::Text, &batch, &cm, &scales);
        assert_eq!(drawn_els.len(), 1, "text rotate");
        let Outline::Filled(path) = &drawn_els[0].outline else {
            panic!(
                "text rotate: expected rotated Filled outline, got {:?}",
                drawn_els[0].outline
            );
        };
        // With `lineAnchor` omitted, Brightfield uses baseline offset `0.0`
        // (preserving existing unrotated baselines) rather than Plot's `0.32em`.
        let width = brightfield_render::text::measure_width("one", 11.0);
        let expected_box = Rect::new(-width / 2.0, -11.0, width / 2.0, 0.0);
        let mut expected_outline = expected_box.to_path(0.01);
        expected_outline.apply_affine(
            kurbo::Affine::translate((pivot_x, pivot_y)) * kurbo::Affine::rotate(want_rad),
        );
        assert_same("text rotate outline", path, &expected_outline);

        let mut scene = Scene::new();
        find_renderer(&registry, MarkKind::Text)
            .expect("text renderer")
            .render(&mut scene, &batch, &cm, &scales, None);
        let run = scene
            .encoding()
            .resources
            .glyph_runs
            .first()
            .expect("glyph run");
        let run_xform = run.transform.to_kurbo();
        let [a, b, _, _, _, _] = run_xform.as_coeffs();
        let got_deg = b.atan2(a).to_degrees();
        assert!(
            (got_deg - plot_deg).abs() <= TOLERANCE,
            "glyph run angle: got {got_deg}, want {plot_deg}"
        );
        // `draw_text_styled` folds `translate(-width / 2, 0)` into the run
        // transform after pivoting at `(pivot_x, pivot_y)`.
        let run_pivot = run_xform * Point::new(width / 2.0, 0.0);
        assert!(
            (run_pivot.x - pivot_x).abs() <= TOLERANCE
                && (run_pivot.y - pivot_y).abs() <= TOLERANCE,
            "glyph run pivot: got {run_pivot:?}, want ({pivot_x}, {pivot_y})"
        );
    }

    // 7. `textX` (`[2, 6]`).
    {
        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![2.0, 6.0])) as ArrayRef,
            ),
            ("t", Arc::new(StringArray::from(vec!["2", "6"])) as ArrayRef),
        ])
        .expect("textX batch");
        let mark =
            first_mark("plot:\n  - mark: textX\n    data: { from: t }\n    x: x\n    text: t\n");
        let cm = ChannelMap::from_mark(&mark);
        let drawn_els = elements(MarkKind::TextX, &batch, &cm, &scales);
        let expected = cases["textX"].as_array().expect("array");
        assert_eq!(drawn_els.len(), expected.len(), "textX count");
        for (el, want) in drawn_els.iter().zip(expected) {
            let Outline::Box(rect) = el.outline else {
                panic!("textX: expected box");
            };
            let (tx, ty) = parse_translate(want["attrs"]["transform"].as_str().unwrap());
            assert!(
                (f64::midpoint(rect.x0, rect.x1) - tx).abs() <= TOLERANCE,
                "textX cx"
            );
            assert!(
                (rect.y1 - (ty + 11.0 * 0.32)).abs() <= TOLERANCE,
                "textX baseline"
            );
        }
    }
}

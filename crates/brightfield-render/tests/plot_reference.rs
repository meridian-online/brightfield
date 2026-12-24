//! **Shapes are the ones Observable Plot draws.**
//!
//! `tests/data/plot_reference/` holds geometry made by running Plot itself;
//! `generate.mjs` there says how. Plot writes a path to three decimal places,
//! so two paths agree when they lie within a hundredth of a pixel of each
//! other all along.

use brightfield_render::arrow_path::{arrow_path, ArrowStyle, Sweep};
use brightfield_render::curve::{area_path, line_path, Curve, CurveStyle};
use brightfield_render::marker::{Marker, Markers};
use brightfield_render::symbol::{symbol_path, Symbol};
use kurbo::{BezPath, ParamCurve, ParamCurveNearest, Point, Shape};
use serde_json::Value;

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

//! Brightfield's specialist marks held to the shapes Observable Plot draws for
//! the same inputs, in `data/plot_reference_specialist/reference.json`.

use std::sync::Arc;

use arrow::array::{ArrayRef, Float64Array, RecordBatch, StringArray};
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::delaunay::{Delaunay, Voronoi};
use brightfield_render::mark::{
    default_renderers, find_renderer, hexagon, length_unit, vector_placement, waffle_outline,
    VectorShape, WaffleGrid,
};
use brightfield_render::scale::infer_scales;
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, Component, Format};
use kurbo::{Affine, BezPath, PathEl, Point, Rect};
use serde_json::Value;
use vello::Scene;

/// How far a corner may sit from Plot's, in pixels.
const TOLERANCE: f64 = 0.01;

fn reference() -> Value {
    serde_json::from_str(include_str!(
        "data/plot_reference_specialist/reference.json"
    ))
    .expect("the reference parses")
}

fn number(row: &Value, key: &str) -> f64 {
    row[key].as_f64().expect("a number")
}

fn points(reference: &Value, set: &str) -> Vec<(f64, f64)> {
    reference["sets"][set]
        .as_array()
        .expect("a set of points")
        .iter()
        .map(|p| (number(p, "x"), number(p, "y")))
        .collect()
}

fn frame(reference: &Value) -> Rect {
    let margin = number(reference, "margin");
    Rect::new(
        margin,
        margin,
        number(reference, "width") - margin,
        number(reference, "height") - margin,
    )
}

/// The paths Plot drew for `case`, in order; an empty path where it drew none.
fn plot_paths(reference: &Value, case: &str) -> Vec<BezPath> {
    reference["cases"][case]
        .as_array()
        .unwrap_or_else(|| panic!("no case {case}"))
        .iter()
        .map(|p| {
            p["d"].as_str().map_or_else(BezPath::new, |d| {
                BezPath::from_svg(d).expect("Plot's path parses")
            })
        })
        .collect()
}

/// The runs of a path as lists of corners, a closed run's first corner not
/// repeated and corners in the same place given once.
fn runs(path: &BezPath) -> Vec<Vec<Point>> {
    let mut out: Vec<Vec<Point>> = Vec::new();
    for el in path.elements() {
        match el {
            PathEl::MoveTo(p) => out.push(vec![*p]),
            PathEl::LineTo(p) => out.last_mut().expect("a run").push(*p),
            PathEl::ClosePath => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    for run in &mut out {
        run.dedup_by(|a, b| near(*a, *b));
        while run.len() > 1 && near(run[0], run[run.len() - 1]) {
            run.pop();
        }
    }
    out
}

fn near(a: Point, b: Point) -> bool {
    (a - b).hypot() <= TOLERANCE
}

/// Whether two runs go through the same corners, wherever each starts and
/// whichever way it goes.
fn same_run(a: &[Point], b: &[Point]) -> bool {
    let n = a.len();
    n == b.len()
        && (0..n).any(|s| {
            (0..n).all(|i| near(a[i], b[(s + i) % n]))
                || (0..n).all(|i| near(a[i], b[(s + n - i) % n]))
        })
}

/// Fails unless `ours` and `plots` are made of the same runs, in any order.
fn assert_same(case: &str, ours: &BezPath, plots: &BezPath) {
    let (ours, mut left) = (runs(ours), runs(plots));
    assert_eq!(ours.len(), left.len(), "{case}: the number of runs");
    for run in &ours {
        let at = left
            .iter()
            .position(|other| same_run(run, other))
            .unwrap_or_else(|| panic!("{case}: Plot draws no run {run:?}; left are {left:?}"));
        left.swap_remove(at);
    }
}

const SETS: [&str; 5] = ["scatter", "collinear", "coincident", "pair", "single"];

#[test]
fn voronoi_cells_are_the_ones_plot_draws() {
    let reference = reference();
    for set in SETS {
        let delaunay = Delaunay::new(points(&reference, set));
        let voronoi = Voronoi::new(&delaunay, frame(&reference));
        let cells: Vec<BezPath> = (0..points(&reference, set).len())
            .filter_map(|i| voronoi.cell(i))
            .collect();
        let plots = plot_paths(&reference, &format!("voronoi/{set}"));
        assert_eq!(cells.len(), plots.len(), "{set}: the number of cells");
        for (i, (cell, plot)) in cells.iter().zip(&plots).enumerate() {
            assert_same(&format!("voronoi/{set}[{i}]"), cell, plot);
        }
    }
}

#[test]
fn voronoi_and_delaunay_meshes_and_hulls_are_the_ones_plot_draws() {
    let reference = reference();
    for set in SETS {
        let delaunay = Delaunay::new(points(&reference, set));
        let voronoi = Voronoi::new(&delaunay, frame(&reference));
        for (mark, path) in [
            ("voronoiMesh", voronoi.mesh()),
            ("delaunayMesh", delaunay.mesh()),
            ("hull", delaunay.hull_path()),
        ] {
            let case = format!("{mark}/{set}");
            assert_same(&case, &path, &plot_paths(&reference, &case)[0]);
        }
    }
}

/// Points on one line are moved a little off it to give them cells. Where that
/// moves each of them alike, or by less than a number can hold, they stay on it,
/// and there is no cell to draw or to pick.
#[test]
fn points_that_stay_on_one_line_draw_no_cells() {
    use std::f64::consts::TAU;
    for row in [[40.000_004, 40.000_008, 40.000_012], [0.0, TAU, 2.0 * TAU]] {
        let delaunay = Delaunay::new(row.map(|x| (x, 100.0)).to_vec());
        let voronoi = Voronoi::new(&delaunay, Rect::new(0.0, 0.0, 200.0, 200.0));
        assert!(voronoi.mesh().elements().is_empty(), "{row:?}");
        assert!((0..3).all(|i| voronoi.cell(i).is_none()), "{row:?}");
        assert!(!delaunay.mesh().elements().is_empty(), "the line: {row:?}");
    }
}

#[test]
fn no_points_draw_no_diagram() {
    let delaunay = Delaunay::new(Vec::new());
    let voronoi = Voronoi::new(&delaunay, Rect::new(0.0, 0.0, 10.0, 10.0));
    assert!(voronoi.mesh().elements().is_empty());
    assert!(delaunay.mesh().elements().is_empty());
    assert!(delaunay.links().is_empty());
}

/// The numbers in an SVG transform's `name(...)`, once for each time it comes.
fn transforms<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = Vec<f64>> + 'a {
    text.split(") ")
        .filter_map(move |part| part.strip_prefix(name)?.strip_prefix('('))
        .map(|numbers| {
            numbers
                .trim_end_matches(')')
                .split(',')
                .map(|n| n.trim().parse().expect("a number"))
                .collect()
        })
}

/// The matrix Plot's `translate(..) rotate(..) translate(..)` stands for.
fn plot_transform(text: &str) -> Affine {
    let mut moves = transforms(text, "translate").map(|v| Affine::translate((v[0], v[1])));
    let first = moves.next().expect("a place");
    let turn = transforms(text, "rotate")
        .next()
        .map_or(Affine::IDENTITY, |v| Affine::rotate(v[0].to_radians()));
    first * turn * moves.next().unwrap_or(Affine::IDENTITY)
}

/// Holds one shape for each row of the scatter to the ones Plot drew for `case`.
fn assert_marks(case: &str, mut ours: impl FnMut(&Value) -> (BezPath, Affine)) {
    let reference = reference();
    let rows = reference["scatter"].as_array().expect("the scatter");
    let plots = plot_paths(&reference, case);
    assert_eq!(plots.len(), rows.len(), "{case}: the number of marks");
    for (i, (row, plot)) in rows.iter().zip(&plots).enumerate() {
        let text = reference["cases"][case][i]["transform"]
            .as_str()
            .expect("a transform");
        let (path, at) = ours(row);
        assert_same(
            &format!("{case}[{i}]"),
            &(at * path),
            &(plot_transform(text) * plot.clone()),
        );
    }
}

fn place(row: &Value) -> (f64, f64) {
    (number(row, "x"), number(row, "y"))
}

#[test]
fn vectors_and_spikes_are_the_ones_plot_draws() {
    for (name, shape) in [("arrow", VectorShape::Arrow), ("spike", VectorShape::Spike)] {
        for anchor in ["start", "middle", "end"] {
            assert_marks(&format!("vector/{name}/{anchor}"), |row| {
                (
                    shape.path(20.0, 5.0),
                    vector_placement(place(row), number(row, "r"), anchor, 20.0),
                )
            });
        }
    }
}

#[test]
fn a_length_column_is_scaled_as_plot_scales_it() {
    let reference = reference();
    let lengths: Vec<Option<f64>> = reference["scatter"]
        .as_array()
        .expect("the scatter")
        .iter()
        .map(|row| Some(number(row, "l")))
        .collect();
    let unit = length_unit(&lengths).expect("a scale");
    for (case, shape, anchor) in [
        ("vector/length", VectorShape::Arrow, "middle"),
        ("spike/length", VectorShape::Spike, "start"),
    ] {
        assert_marks(case, |row| {
            let length = number(row, "l") * unit;
            (
                shape.path(length, 3.5),
                vector_placement(place(row), 0.0, anchor, length),
            )
        });
    }
}

#[test]
fn no_length_passes_sixty_pixels() {
    let unit = length_unit(&[Some(1.0), Some(1.0), Some(100.0)]).expect("a scale");
    assert!((unit * 100.0 - 60.0).abs() < 1e-9);
    // Mostly zeros: there is no middle length to scale by.
    let unit = length_unit(&[Some(0.0), Some(0.0), Some(4.0)]).expect("a scale");
    assert!((unit * 4.0 - 60.0).abs() < 1e-9);
    // An infinite length scales nothing.
    let unit = length_unit(&[Some(2.0), Some(f64::INFINITY)]).expect("a scale");
    assert!((unit * 2.0 - 12.0).abs() < 1e-9);
    assert_eq!(length_unit(&[None, Some(f64::NAN)]), None);
    assert_eq!(length_unit(&[Some(0.0)]), None);
}

#[test]
fn hexagons_are_the_ones_plot_draws() {
    assert_marks("hexagon", |row| {
        (hexagon(6.0), Affine::translate(place(row)))
    });
}

/// Each waffle's cells: their size, how many stand across, and the outline of
/// every bar, against the pattern and the paths Plot drew.
#[test]
fn waffles_are_the_ones_plot_draws() {
    let reference = reference();
    let plain: Vec<(f64, f64)> = reference["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(|v| (0.0, v.as_f64().expect("a number")))
        .collect();
    let stacked = vec![
        (0.0, 20.5),
        (0.0, 31.0),
        (0.0, 9.0),
        (20.5, 34.75),
        (31.0, 53.0),
        (9.0, 49.0),
    ];
    // Three bands of the frame, and 120 units along it.
    for (mark, width, scale) in [("waffleY", 52.0, 140.0 / 120.0), ("waffleX", 41.0, 1.5)] {
        for (case, unit, multiple, round, bars) in [
            ("plain", 1.0, None, false, &plain),
            ("unit", 5.0, None, false, &plain),
            ("round", 1.0, None, true, &plain),
            ("multiple", 1.0, Some(4.0), false, &plain),
            ("stacked", 1.0, None, false, &stacked),
        ] {
            let name = format!("{mark}/{case}");
            let drawn = &reference["cases"][&name];
            let grid = WaffleGrid::new(width, unit * scale, multiple);
            for (ours, plots) in [
                (
                    if mark == "waffleY" {
                        grid.across
                    } else {
                        grid.along
                    },
                    0,
                ),
                (
                    if mark == "waffleY" {
                        grid.along
                    } else {
                        grid.across
                    },
                    1,
                ),
            ] {
                let plots = drawn["cell"][plots].as_f64().expect("a size");
                assert!((ours - plots).abs() < TOLERANCE, "{name}: {ours} {plots}");
            }
            let paths = drawn["paths"].as_array().expect("paths");
            assert_eq!(paths.len(), bars.len(), "{name}: the number of bars");
            for (i, ((from, to), plot)) in bars.iter().zip(paths).enumerate() {
                let count = |v: f64| {
                    let cells = v / unit;
                    if round {
                        cells.round()
                    } else {
                        cells
                    }
                };
                let mut ours = BezPath::new();
                for (n, (across, along)) in waffle_outline(count(*from), count(*to), grid.columns)
                    .into_iter()
                    .enumerate()
                {
                    let (across, along) = (across * grid.across, along * grid.along);
                    let corner = if mark == "waffleY" {
                        (across, -along)
                    } else {
                        (along, across)
                    };
                    if n == 0 {
                        ours.move_to(corner);
                    } else {
                        ours.line_to(corner);
                    }
                }
                ours.close_path();
                let plot = BezPath::from_svg(plot["d"].as_str().expect("a path"))
                    .expect("Plot's path parses");
                assert_same(&format!("{name}[{i}]"), &ours, &plot);
            }
        }
    }
}

/// Each projection a plot can name, by the name it writes, with its globe drawn
/// over the plot Plot drew it on.
#[test]
fn the_globe_is_the_one_plot_draws_in_each_projection() {
    use brightfield_render::mark::{globe_frame, graticule_every_ten, sphere_outline, Projection};
    let projections = [
        ("equirectangular", Projection::Equirectangular),
        ("mercator", Projection::Mercator),
        ("transverse-mercator", Projection::TransverseMercator),
        ("orthographic", Projection::Orthographic),
        ("stereographic", Projection::Stereographic),
        ("gnomonic", Projection::Gnomonic),
        ("azimuthal-equal-area", Projection::AzimuthalEqualArea),
        ("azimuthal-equidistant", Projection::AzimuthalEquidistant),
        ("equal-earth", Projection::EqualEarth),
        ("conic-equal-area", Projection::ConicEqualArea),
        ("conic-conformal", Projection::ConicConformal),
        ("conic-equidistant", Projection::ConicEquidistant),
        ("albers", Projection::Albers),
    ];
    let reference = reference();
    let (width, height) = (400.0_f64, 300.0_f64);
    for (name, projection) in projections {
        let plots = &reference["globes"][name];
        let (u0, u1, v0, v1) = globe_frame(projection).expect("a named projection has a frame");
        let k = (width / (u1 - u0)).min(height / (v1 - v0));
        let pixel = |(u, v): &(f64, f64)| {
            Point::new(
                width / 2.0 + (u - (u0 + u1) / 2.0) * k,
                height / 2.0 - (v - (v0 + v1) / 2.0) * k,
            )
        };
        let inside = |p: Point| Point::new(p.x.clamp(0.0, width), p.y.clamp(0.0, height));
        let outline: Vec<Point> = sphere_outline(projection)
            .iter()
            .map(|p| inside(pixel(p)))
            .collect();
        let drawn = [
            outline.iter().map(|p| p.x).fold(f64::INFINITY, f64::min),
            outline.iter().map(|p| p.y).fold(f64::INFINITY, f64::min),
            outline
                .iter()
                .map(|p| p.x)
                .fold(f64::NEG_INFINITY, f64::max),
            outline
                .iter()
                .map(|p| p.y)
                .fold(f64::NEG_INFINITY, f64::max),
        ];
        for (ours, theirs) in drawn
            .iter()
            .zip(plots["outline"].as_array().expect("four sides"))
        {
            let theirs = theirs.as_f64().expect("a number");
            assert!(
                (ours - theirs).abs() < 0.05,
                "{name}: the outline fills {drawn:?} and not {}",
                plots["outline"]
            );
        }
        // The part of each step that is inside the plot, walked finely.
        let mut length = 0.0;
        for line in graticule_every_ten(projection) {
            for step in line.windows(2) {
                let (a, b) = (pixel(&step[0]), pixel(&step[1]));
                let parts = 16;
                let shown = (0..parts)
                    .filter(|i| {
                        let p = a.lerp(b, (f64::from(*i) + 0.5) / f64::from(parts));
                        p == inside(p)
                    })
                    .count();
                #[allow(clippy::cast_precision_loss)]
                let share = shown as f64 / f64::from(parts);
                length += a.distance(b) * share;
            }
        }
        let theirs = plots["graticule"].as_f64().expect("a length");
        assert!(
            (length / theirs - 1.0).abs() < 0.004,
            "{name}: {length:.1} px of graticule and not {theirs:.1}"
        );
    }
    assert!(globe_frame(Projection::Identity).is_none());
    assert!(graticule_every_ten(Projection::ReflectY).is_empty());
}

/// What `kind` draws for two columns of numbers and one of names, on a plot
/// 200 pixels wide and 160 high, `y` running up the page as a plot's does: how
/// many shapes, and how many lines and curves they are made of.
fn drawn(kind: MarkKind, channels: &[(Channel, &str)], y_range: (f64, f64)) -> (u32, u32) {
    let batch = RecordBatch::try_from_iter([
        (
            "n",
            Arc::new(Float64Array::from(vec![30.0, 55.0, 12.0])) as ArrayRef,
        ),
        ("k", Arc::new(StringArray::from(vec!["a", "b", "c"]))),
        ("low", Arc::new(Float64Array::from(vec![10.0, 20.0, 5.0]))),
    ])
    .expect("the rows");
    let mut map = ChannelMap::new();
    for (channel, column) in channels {
        map.insert(*channel, (*column).to_string());
    }
    let registry = default_renderers();
    let renderer = find_renderer(&registry, kind).expect("the mark is drawn");
    let (x_range, mut scene) = ((0.0, 200.0), Scene::new());
    let mut scales = infer_scales(&batch, &map, x_range, y_range);
    renderer.augment_scales(&mut scales, &batch, &map, x_range, y_range);
    renderer.render(&mut scene, &batch, &map, &scales, None);
    let drawn = scene.encoding();
    (drawn.n_paths, drawn.n_path_segments)
}

/// A lying waffle's bands are on the y axis, whose pixels run up the page. Its
/// cells are those of an axis running down it.
#[test]
fn a_lying_waffle_has_the_cells_of_a_standing_one() {
    let channels = [(Channel::X, "n"), (Channel::Y, "k")];
    let up = drawn(MarkKind::WaffleX, &channels, (160.0, 0.0));
    assert_eq!(up, drawn(MarkKind::WaffleX, &channels, (0.0, 160.0)));
    // 97 cells of four sides each at the least, where three stripes have far fewer.
    assert!(up.1 >= 97 * 4, "{up:?}");
}

/// A mark that names a column on one axis is placed by the frame on the other,
/// and a waffle with no bands runs the frame's width.
#[test]
fn a_mark_with_one_axis_is_drawn() {
    for (kind, channel) in [
        (MarkKind::VectorX, Channel::X),
        (MarkKind::VectorY, Channel::Y),
        (MarkKind::Hexagon, Channel::X),
        (MarkKind::WaffleY, Channel::Y),
        (MarkKind::WaffleX, Channel::X),
    ] {
        let (shapes, _) = drawn(kind, &[(channel, "n")], (160.0, 0.0));
        // A waffle's row is its cells, and a clip opened before them and closed
        // after.
        let waffle = matches!(kind, MarkKind::WaffleX | MarkKind::WaffleY);
        assert_eq!(shapes, if waffle { 9 } else { 3 }, "{kind:?}");
    }
}

/// A waffle written with the two ends of each bar, and no length, is drawn.
#[test]
fn a_waffle_between_two_ends_is_drawn() {
    for (kind, band, ends) in [
        (MarkKind::WaffleY, Channel::X, [Channel::Y1, Channel::Y2]),
        (MarkKind::WaffleX, Channel::Y, [Channel::X1, Channel::X2]),
    ] {
        let channels = [(band, "k"), (ends[0], "low"), (ends[1], "n")];
        assert_eq!(drawn(kind, &channels, (160.0, 0.0)).0, 9, "{kind:?}");
    }
}

/// A waffle with no categories is one stack of its rows, so its axis runs to
/// their total. A bar with none draws nothing and its axis is left alone.
#[test]
fn a_waffle_with_no_categories_has_room_for_its_total() {
    let batch = RecordBatch::try_from_iter([(
        "n",
        Arc::new(Float64Array::from(vec![30.0, 55.0, 12.0])) as ArrayRef,
    )])
    .expect("the rows");
    for (mark, end) in [("waffleY", 97.0), ("barY", 55.0)] {
        let spec = format!("plot:\n  - {{ mark: {mark}, data: {{ from: t }}, y: n }}\n");
        let spec = parse_spec(&spec, Format::Yaml).expect("parses").spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        let Component::Mark(node) = &plot.items[0] else {
            panic!("a mark");
        };
        let scales = infer_scales(
            &batch,
            &ChannelMap::from_mark(node),
            (0.0, 200.0),
            (160.0, 0.0),
        );
        let y = scales.get(Channel::Y).expect("a y axis");
        assert_eq!(y.domain_max(), Some(end), "{mark}");
    }
}

/// A waffle blends with what is under it once, and the cells a selection lights
/// are part of that one picture.
#[test]
fn a_waffles_lit_cells_are_blended_with_the_rest_of_it() {
    let column = |values: Vec<f64>| Arc::new(Float64Array::from(values)) as ArrayRef;
    let clips = |blend: &str, selected: bool| {
        let mut columns = vec![
            ("k", Arc::new(StringArray::from(vec!["a", "b"])) as ArrayRef),
            ("n", column(vec![30.0, 55.0])),
        ];
        if selected {
            columns.push(("__bf_selected_count", column(vec![10.0, 20.0])));
        }
        let batch = RecordBatch::try_from_iter(columns).expect("the rows");
        let spec =
            format!("plot:\n  - {{ mark: waffleY, data: {{ from: t }}, x: k, y: n{blend} }}\n");
        let spec = parse_spec(&spec, Format::Yaml).expect("parses").spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        let Component::Mark(node) = &plot.items[0] else {
            panic!("a mark");
        };
        let map = ChannelMap::from_mark(node);
        let registry = default_renderers();
        let renderer = find_renderer(&registry, MarkKind::WaffleY).expect("drawn");
        let scales = infer_scales(&batch, &map, (0.0, 200.0), (160.0, 0.0));
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &map, &scales, None);
        scene.encoding().n_clips
    };
    assert!(
        clips("", true) > clips("", false),
        "the lit cells are drawn"
    );
    for selected in [false, true] {
        let blended = clips(", mixBlendMode: multiply", selected);
        assert_eq!(blended, clips("", selected) + 2, "selected: {selected}");
    }
}

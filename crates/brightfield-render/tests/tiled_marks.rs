//! `denseLine` and `rasterTile` share a grid of cells with the densities, and
//! draw what they drew before those did.

use std::sync::Arc;

use arrow::array::{ArrayRef, Float64Array, RecordBatch, StringArray, TimestampMicrosecondArray};
use brightfield_render::channel::ChannelMap;
use brightfield_render::mark::{default_renderers, find_renderer};
use brightfield_render::scale::infer_scales;
use brightfield_spec::{parse_spec, Component, Format};
use vello::Scene;
use vello_encoding::Patch;

/// The cells of a grid of 12 by 8, a few in each of three groups: what the query
/// of either mark returns. `many` has a name for each row, and `day` a time.
fn cells(sign: f64) -> RecordBatch {
    let rows = 240_u32;
    let number = |value: &dyn Fn(u32) -> f64| -> ArrayRef {
        Arc::new(Float64Array::from_iter_values((0..rows).map(value)))
    };
    let named = |name: &dyn Fn(u32) -> String| -> ArrayRef {
        Arc::new(StringArray::from_iter_values((0..rows).map(name)))
    };
    let day = (0..i64::from(rows)).map(|i| i % 3 * 86_400_000_000);
    RecordBatch::try_from_iter([
        ("kind", named(&|i| format!("k{}", i / 80))),
        ("many", named(&|i| format!("n{i}"))),
        ("number", number(&|i| f64::from(i / 80))),
        (
            "day",
            Arc::new(TimestampMicrosecondArray::from_iter_values(day)) as ArrayRef,
        ),
        ("__bf_grid_x0", number(&|_| 0.0)),
        ("__bf_grid_x1", number(&|_| 24.0)),
        ("__bf_grid_y0", number(&|_| -3.0)),
        ("__bf_grid_y1", number(&|_| 9.0)),
        ("__bf_grid_nx", number(&|_| 12.0)),
        ("__bf_grid_ny", number(&|_| 8.0)),
        ("__bf_grid_i", number(&|i| f64::from(i % 80 % 12))),
        ("__bf_grid_j", number(&|i| f64::from(i % 80 / 12))),
        (
            "__bf_count",
            number(&|i| sign * f64::from(i * 37 % 11 + 1) / 4.0),
        ),
    ])
    .expect("the cells")
}

/// How many pictures the mark draws of `batch`, and a sum of every byte of them
/// and of where they stand.
fn drawn(mark: &str, options: &str, batch: &RecordBatch) -> (usize, u64) {
    // A mark with no split has one row for each cell.
    let split = ["kind", "many", "number", "day"]
        .iter()
        .any(|column| options.contains(&format!("fill: {column}")));
    let batch = &if split {
        batch.clone()
    } else {
        batch.slice(0, 80)
    };
    let text = format!("plot:\n- {{ mark: {mark}, data: {{ from: t }}, x: x, y: y{options} }}\n");
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    let Some(Component::Plot(plot)) = &spec.root else {
        panic!("a plot");
    };
    let Component::Mark(mark) = &plot.items[0] else {
        panic!("a mark");
    };
    let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
    let (across, up) = ((40.0, 620.0), (370.0, 20.0));
    let mut scales = infer_scales(batch, &map, across, up);
    let renderers = default_renderers();
    let renderer = find_renderer(&renderers, mark.kind).expect("a renderer");
    renderer.augment_scales(&mut scales, batch, &map, across, up);
    let mut scene = Scene::new();
    renderer.render(&mut scene, batch, &map, &scales, None);
    let encoding = scene.encoding();
    let mut sum = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |bytes: &[u8]| {
        for byte in bytes {
            sum = (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    let mut pictures = 0;
    for patch in &encoding.resources.patches {
        if let Patch::Image { image, .. } = patch {
            pictures += 1;
            add(image.data.data());
        }
    }
    for placed in &encoding.transforms {
        for part in placed.matrix.iter().chain(&placed.translation) {
            add(&part.to_le_bytes());
        }
    }
    (pictures, sum)
}

const DRAWN: &[(&str, &str, f64, (usize, u64))] = &[
    ("denseLine", "", 1.0, (1, 13455819764551268822)),
    ("denseLine", "", -1.0, (0, 14695981039346656037)),
    (
        "denseLine",
        ", fill: density",
        1.0,
        (1, 9281524014269055157),
    ),
    (
        "denseLine",
        ", fill: density",
        -1.0,
        (0, 14695981039346656037),
    ),
    ("denseLine", ", fill: red", 1.0, (1, 15802519237913488182)),
    ("denseLine", ", fill: red", -1.0, (0, 14695981039346656037)),
    ("denseLine", ", fill: kind", 1.0, (3, 9979562238721220968)),
    ("denseLine", ", fill: kind", -1.0, (0, 14695981039346656037)),
    ("denseLine", ", fill: many", 1.0, (240, 5406366718626374532)),
    ("denseLine", ", fill: many", -1.0, (0, 14695981039346656037)),
    (
        "denseLine",
        ", fill: number",
        1.0,
        (3, 14399671903158303480),
    ),
    (
        "denseLine",
        ", fill: number",
        -1.0,
        (0, 14695981039346656037),
    ),
    ("denseLine", ", fill: day", 1.0, (1, 13311859201375039169)),
    ("denseLine", ", fill: day", -1.0, (0, 14695981039346656037)),
    ("rasterTile", "", 1.0, (1, 13455819764551268822)),
    ("rasterTile", "", -1.0, (0, 14695981039346656037)),
    (
        "rasterTile",
        ", fill: density",
        1.0,
        (1, 9281524014269055157),
    ),
    (
        "rasterTile",
        ", fill: density",
        -1.0,
        (0, 14695981039346656037),
    ),
    ("rasterTile", ", fill: red", 1.0, (1, 15802519237913488182)),
    ("rasterTile", ", fill: red", -1.0, (0, 14695981039346656037)),
    ("rasterTile", ", fill: kind", 1.0, (3, 9979562238721220968)),
    (
        "rasterTile",
        ", fill: kind",
        -1.0,
        (0, 14695981039346656037),
    ),
    (
        "rasterTile",
        ", fill: many",
        1.0,
        (240, 5406366718626374532),
    ),
    (
        "rasterTile",
        ", fill: many",
        -1.0,
        (0, 14695981039346656037),
    ),
    (
        "rasterTile",
        ", fill: number",
        1.0,
        (3, 14399671903158303480),
    ),
    (
        "rasterTile",
        ", fill: number",
        -1.0,
        (0, 14695981039346656037),
    ),
    ("rasterTile", ", fill: day", 1.0, (1, 13311859201375039169)),
    ("rasterTile", ", fill: day", -1.0, (0, 14695981039346656037)),
    // A `bandwidth` of 4,000 is a Gaussian of more than 70 cells each way.
    (
        "denseLine",
        ", fill: kind, bandwidth: 30",
        1.0,
        (3, 11412925267775140393),
    ),
    (
        "denseLine",
        ", fill: density, bandwidth: 200",
        1.0,
        (1, 1562853866722733163),
    ),
    (
        "denseLine",
        ", bandwidth: 4000",
        1.0,
        (1, 5426423668538322455),
    ),
    (
        "rasterTile",
        ", fill: kind, bandwidth: 30",
        1.0,
        (3, 11412925267775140393),
    ),
    (
        "rasterTile",
        ", fill: density, bandwidth: 200",
        1.0,
        (1, 1562853866722733163),
    ),
    (
        "rasterTile",
        ", bandwidth: 4000",
        1.0,
        (1, 5426423668538322455),
    ),
];

/// The sums are of what each chart drew before the densities had a grid of cells
/// sized in pixels. A column of times gives neither mark a picture for each time.
#[test]
fn the_tiled_marks_draw_what_they_always_drew() {
    for &(mark, options, sign, expected) in DRAWN {
        let drawn = drawn(mark, options, &cells(sign));
        assert_eq!(drawn, expected, "{mark}{options}, {sign}");
    }
}

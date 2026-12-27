//! The window's two tones, read off the pixels of a captured window.
//!
//! The frame is one tone and content stands on it as sheets of another, a gap
//! apart, with no line between two regions. Each claim here is counted on a
//! capture of the whole window over a data file, in light and in dark, with
//! the rectangles the same frame recorded for its regions.
//!
//! That the declared regions still tile the window with the gaps inside them
//! is `the_declared_regions_account_for_the_whole_window` in
//! `tests/region_gate.rs`, which reads every window this build can open.

use std::path::PathBuf;

use brightfield_shell::capture::{capture_png_awaiting, WindowCapture};
use brightfield_shell::design::Mode;
use brightfield_shell::window::Boot;
use brightfield_workbench::arrangement::{
    self, RegionId, CANVAS, INSPECTOR_RAIL, STATUS_BAND, TITLE_BAND,
};
use brightfield_workbench::chrome;
use meridian_design::colour::Rgba;
use meridian_design::semantic::semantic;

use crate::support::harness::capture_path as scratch;

/// The window drawn, in logical points, at one device pixel a point.
const SIZE: (f32, f32) = (1200.0, 760.0);

fn own_housing_copy(tag: &str) -> PathBuf {
    let committed =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("two_tones")
        .join(tag);
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let copy = dir.join("california_housing_sample.csv");
    let bytes = std::fs::read(&committed).expect("read housing fixture");
    if std::fs::read(&copy).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&copy, &bytes).expect("write housing fixture copy");
    }
    copy
}

fn rgb(token: Rgba) -> [u8; 3] {
    [
        (token.r * 255.0).round() as u8,
        (token.g * 255.0).round() as u8,
        (token.b * 255.0).round() as u8,
    ]
}

fn distance(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3)
        .map(|i| (i32::from(a[i]) - i32::from(b[i])).abs())
        .sum()
}

/// A captured window and where its regions were drawn.
struct Shot {
    image: image::RgbaImage,
    regions: Vec<(RegionId, egui::Rect)>,
}

impl Shot {
    fn take(tag: &str, mode: Mode) -> Self {
        let path = own_housing_copy(tag);
        std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
        let boot = Boot::data_file_in_mode(path.to_str().expect("utf-8 path"), mode)
            .expect("open the file");
        let out = scratch(&format!("two_tones_{tag}"));
        let mut regions = Vec::new();
        capture_png_awaiting(
            WindowCapture {
                boot,
                layout: brightfield_shell::startup::default_layout(),
                mode,
                scale: 1.0,
                size: SIZE,
                out: &out,
                script: Vec::new(),
            },
            |_| {},
            |app| {
                regions = arrangement::default_arrangement()
                    .regions
                    .iter()
                    .filter_map(|region| Some((region.id, app.region_rect(region.id)?)))
                    .collect();
                true
            },
        )
        .expect("capture the window");
        let image = image::open(&out).expect("read the capture").to_rgba8();
        assert_eq!(
            (image.width(), image.height()),
            (SIZE.0 as u32, SIZE.1 as u32),
            "the capture is not one pixel a point, so a rectangle in points \
             does not name its pixels"
        );
        Self { image, regions }
    }

    fn region(&self, id: RegionId) -> egui::Rect {
        self.regions
            .iter()
            .find(|(drawn, _)| *drawn == id)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("{id} was not drawn"))
    }

    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let p = self.image.get_pixel(x, y).0;
        [p[0], p[1], p[2]]
    }

    /// The pixel whose centre is half a point in from `corner`, towards the
    /// inside of the rectangle the corner belongs to.
    fn inside(&self, corner: egui::Pos2, towards: egui::Vec2, by: f32) -> [u8; 3] {
        let at = corner + towards * (by + 0.5);
        self.at(at.x.floor() as u32, at.y.floor() as u32)
    }

    /// Every pixel of `rect` that is not `tone`, as `(x, y, colour)`.
    fn not_tone(&self, rect: egui::Rect, tone: [u8; 3]) -> Vec<(u32, u32, [u8; 3])> {
        let mut found = Vec::new();
        for y in rect.top().round() as u32..rect.bottom().round() as u32 {
            for x in rect.left().round() as u32..rect.right().round() as u32 {
                let colour = self.at(x, y);
                if colour != tone {
                    found.push((x, y, colour));
                }
            }
        }
        found
    }
}

/// The four strips of `outer` that `inner` does not cover.
fn ring(outer: egui::Rect, inner: egui::Rect) -> [egui::Rect; 4] {
    [
        egui::Rect::from_min_max(outer.min, egui::pos2(outer.right(), inner.top())),
        egui::Rect::from_min_max(egui::pos2(outer.left(), inner.bottom()), outer.max),
        egui::Rect::from_min_max(outer.min, egui::pos2(inner.left(), outer.bottom())),
        egui::Rect::from_min_max(egui::pos2(inner.right(), outer.top()), outer.max),
    ]
}

/// `rect` less `margin` at each side.
fn within(rect: egui::Rect, margin: egui::Margin) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(
            rect.left() + f32::from(margin.left),
            rect.top() + f32::from(margin.top),
        ),
        egui::pos2(
            rect.right() - f32::from(margin.right),
            rect.bottom() - f32::from(margin.bottom),
        ),
    )
}

/// A sheet is rounded at each corner and raised inside it: the pixel in each
/// corner of its rectangle is nearer the frame tone than the sheet's, and the
/// pixel four points in along the diagonal is the sheet's tone exactly.
fn assert_a_sheet(shot: &Shot, name: &str, sheet: egui::Rect, frame: [u8; 3], raised: [u8; 3]) {
    for (corner, towards) in [
        (sheet.left_top(), egui::vec2(1.0, 1.0)),
        (sheet.right_top(), egui::vec2(-1.0, 1.0)),
        (sheet.left_bottom(), egui::vec2(1.0, -1.0)),
        (sheet.right_bottom(), egui::vec2(-1.0, -1.0)),
    ] {
        let at_corner = shot.inside(corner, towards, 0.0);
        assert!(
            distance(at_corner, frame) < distance(at_corner, raised),
            "the pixel in the {name}'s corner at {corner:?} is {at_corner:?}, \
             nearer the sheet's {raised:?} than the frame's {frame:?}: the \
             corner is square"
        );
        let inside = shot.inside(corner, towards, 4.0);
        assert_eq!(
            inside, raised,
            "four points in from the {name}'s corner at {corner:?} the pixel \
             is not the sheet's tone"
        );
    }
}

fn two_tones(tag: &str, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let frame = rgb(sem.surfaces.frame);
    let raised = rgb(sem.surfaces.raised);
    let line = rgb(sem.borders.subtle);
    assert!(
        distance(frame, raised) > 8,
        "the frame {frame:?} and a sheet {raised:?} are too near one tone for \
         a pixel to be told for either"
    );
    assert_ne!(line, frame, "a line in the frame tone could not be found");
    assert_ne!(
        line, raised,
        "a line in the sheet's tone could not be found"
    );

    let shot = Shot::take(tag, mode);

    // ---- The bands are the frame tone. A band's row of chrome is centred on
    // it, so its first row of pixels holds none and is the frame tone from
    // one side of the window to the other, and so is its last.
    for id in [TITLE_BAND, STATUS_BAND] {
        let band = shot.region(id);
        assert!(
            (band.width() - SIZE.0).abs() < 0.5,
            "{id} does not run the window's width: {band:?}"
        );
        let first_row =
            egui::Rect::from_min_max(band.min, egui::pos2(band.right(), band.top() + 1.0));
        let off = shot.not_tone(first_row, frame);
        assert!(
            off.is_empty(),
            "{id}'s first row holds {} pixels off the frame tone {frame:?}, \
             the first at {:?}",
            off.len(),
            off.first()
        );
    }

    // ---- The canvas's ground is the frame tone, and its sheet stands half
    // the gap inside it.
    let canvas = shot.region(CANVAS);
    let canvas_sheet = within(canvas, chrome::sheet_margin(chrome::WindowSides::NONE));
    for strip in ring(canvas, canvas_sheet) {
        assert!(strip.is_positive(), "the canvas leaves no gap at {strip:?}");
        let off = shot.not_tone(strip, frame);
        assert!(
            off.is_empty(),
            "the gap round the canvas's sheet at {strip:?} holds {} pixels off \
             the frame tone {frame:?}, the first at {:?}",
            off.len(),
            off.first()
        );
    }
    assert_a_sheet(&shot, "canvas", canvas_sheet, frame, raised);

    // ---- The right rail is the same: the frame tone round a sheet, with the
    // whole gap at the window's edge.
    let rail = shot.region(INSPECTOR_RAIL);
    let declared = arrangement::default_arrangement()
        .expect_region(INSPECTOR_RAIL)
        .default_extent()
        .expect("the inspector rail declares a width");
    assert!(
        (rail.width() - declared).abs() < 0.5,
        "the right rail is not open at its declared {declared}: {rail:?}"
    );
    assert!(
        (rail.right() - SIZE.0).abs() < 0.5,
        "the right rail is not on the window's edge: {rail:?}"
    );
    let rail_sheet = within(rail, chrome::sheet_margin(chrome::WindowSides::RIGHT));
    assert!(
        (SIZE.0 - rail_sheet.right() - chrome::region_gap()).abs() < 0.01,
        "the rail's sheet stands {} in from the window's edge",
        SIZE.0 - rail_sheet.right()
    );
    for strip in ring(rail, rail_sheet) {
        let off = shot.not_tone(strip, frame);
        assert!(
            off.is_empty(),
            "the gap round the right rail's sheet at {strip:?} holds {} pixels \
             off the frame tone {frame:?}, the first at {:?}",
            off.len(),
            off.first()
        );
    }
    assert_a_sheet(&shot, "right rail", rail_sheet, frame, raised);
    assert!(
        (rail_sheet.left() - canvas_sheet.right() - chrome::region_gap()).abs() < 0.01,
        "the canvas's sheet and the rail's stand {} apart, not the gap of {}",
        rail_sheet.left() - canvas_sheet.right(),
        chrome::region_gap()
    );

    // ---- No line between two regions. For each pair that shares an edge,
    // the two pixels either side of it, along the whole of what they share,
    // hold none in the ink a separator is drawn in.
    let mut edges = 0;
    for (i, (a_id, a)) in shot.regions.iter().enumerate() {
        for (b_id, b) in &shot.regions[i + 1..] {
            for (first, second) in [(a, b), (b, a)] {
                let across = if (first.right() - second.left()).abs() < 0.5 {
                    let top = first.top().max(second.top());
                    let bottom = first.bottom().min(second.bottom());
                    (bottom > top).then(|| {
                        egui::Rect::from_min_max(
                            egui::pos2(first.right() - 1.0, top),
                            egui::pos2(first.right() + 1.0, bottom),
                        )
                    })
                } else if (first.bottom() - second.top()).abs() < 0.5 {
                    let left = first.left().max(second.left());
                    let right = first.right().min(second.right());
                    (right > left).then(|| {
                        egui::Rect::from_min_max(
                            egui::pos2(left, first.bottom() - 1.0),
                            egui::pos2(right, first.bottom() + 1.0),
                        )
                    })
                } else {
                    None
                };
                let Some(across) = across else { continue };
                edges += 1;
                let lined: Vec<_> = shot
                    .not_tone(across, frame)
                    .into_iter()
                    .filter(|(_, _, colour)| *colour == line)
                    .collect();
                assert!(
                    lined.is_empty(),
                    "the edge between {a_id} and {b_id} at {across:?} holds {} \
                     pixels in the separator's ink {line:?}, the first at {:?}",
                    lined.len(),
                    lined.first()
                );
            }
        }
    }
    assert!(
        edges >= 5,
        "{edges} shared edges were read, where the title band, the canvas, \
         two rails and the foot share at least five"
    );
}

#[test]
fn the_window_is_two_tones_with_no_line_between_regions_in_light() {
    two_tones("light", Mode::Light);
}

#[test]
fn the_window_is_two_tones_with_no_line_between_regions_in_dark() {
    two_tones("dark", Mode::Dark);
}

//! **Aggregating bars under `select: highlight` draw their selected part against
//! their own additive measure (`count` or `sum`), and withhold the device with
//! a visible reason on non-additive aggregates (`avg`/`mean`, `min`, `max`).**
//!
//! Verified end-to-end against live DuckDB execution, Vello rasters, and the
//! headless `MeridianApp` diagnostic banner.

use std::path::PathBuf;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_shell::capture::capture_vello_only;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{Composed, LiveDashboard};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;
use image::RgbaImage;

const INK_TOL: i32 = 12;

fn full_bar_ink() -> [i32; 3] {
    let c = meridian_design::viz::MARK_DEFAULT_LIGHT;
    [
        (c.r * 255.0).round() as i32,
        (c.g * 255.0).round() as i32,
        (c.b * 255.0).round() as i32,
    ]
}

fn matches_ink(p: [u8; 4], want: [i32; 3]) -> bool {
    (0..3).all(|c| (i32::from(p[c]) - want[c]).abs() <= INK_TOL)
}

struct Frame {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Frame {
    fn of(composed: &Composed, index: usize) -> Self {
        let plot = &composed.plots[index];
        let (x, y) = (plot.rect.x, plot.rect.y);
        let l = &plot.layout;
        Self {
            x0: (x + l.plot_x_start()).ceil() as u32,
            y0: (y + l.plot_y_start()).ceil() as u32,
            x1: (x + l.plot_x_end()).floor() as u32,
            y1: (y + l.plot_y_end()).floor() as u32,
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-bar-agg-hl-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, contents).expect("write fixture");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn raster(dir: &TempDir, composed: Composed, name: &str) -> RgbaImage {
    let png = dir.0.join(name);
    capture_vello_only(composed, 1.0, &png).expect("export png");
    image::open(&png).expect("open png").to_rgba8()
}

/// Group contiguous rows (or columns) containing at least one full-ink pixel
/// into `(start, end_inclusive)` band spans.
fn contiguous_bands(indices: Vec<u32>) -> Vec<(u32, u32)> {
    let mut bands: Vec<(u32, u32)> = Vec::new();
    for idx in indices {
        match bands.last_mut() {
            Some((_, end)) if idx <= *end + 1 => *end = idx,
            _ => bands.push((idx, idx)),
        }
    }
    bands
}

/// Count full-ink pixels along the horizontal centre line of a horizontal bar
/// band `(y0..=y1)`.
fn horizontal_bar_ink_width(img: &RgbaImage, frame: &Frame, band: (u32, u32)) -> u32 {
    let ink = full_bar_ink();
    let mid_y = (band.0 + band.1) / 2;
    (frame.x0..frame.x1)
        .filter(|&x| matches_ink(img.get_pixel(x, mid_y).0, ink))
        .count() as u32
}

/// Count full-ink pixels along the vertical centre line of a vertical bar band
/// `(x0..=x1)`.
fn vertical_bar_ink_height(img: &RgbaImage, frame: &Frame, band: (u32, u32)) -> u32 {
    let ink = full_bar_ink();
    let mid_x = (band.0 + band.1) / 2;
    (frame.y0..frame.y1)
        .filter(|&y| matches_ink(img.get_pixel(mid_x, y).0, ink))
        .count() as u32
}

/// A `barX` aggregating with `sum` draws a category whose rows are all selected
/// at full bar length (1000 / 1000, not a 2 / 1000 sliver), a partially
/// selected category at its selected sum share (250 / 1000 = 25%), and an
/// unselected category with no full-ink overdraw.
#[test]
fn sum_aggregated_bar_x_draws_selected_sum_not_row_count() {
    let dir = TempDir::new("barx-sum");
    let spec = r#"
params:
  sel: { select: crossfilter }
data:
  sales:
    - { region: north, amount: 400, flag: 1 }
    - { region: north, amount: 600, flag: 1 }
    - { region: south, amount: 250, flag: 1 }
    - { region: south, amount: 750, flag: 0 }
plot:
  - mark: barX
    data: { from: sales }
    x: { sum: amount }
    y: region
  - select: toggleY
    as: $sel
  - select: highlight
    by: $sel
width: 480
height: 240
"#;
    let mut live = LiveDashboard::load_str(spec, None).expect("loads live");
    assert!(
        live.diagnostics().advisory().is_empty(),
        "sum-aggregated bar must not warn: {:?}",
        live.diagnostics().lines()
    );

    let resting = live.present().expect("resting composes");
    let frame = Frame::of(&resting, 0);
    let y_scale = resting.plots[0]
        .scales
        .get(Channel::Y)
        .expect("barX y band scale");
    let north_y = (resting.plots[0].rect.y
        + y_scale.map_category("north").expect("north band position"))
    .round() as u32;
    let south_y = (resting.plots[0].rect.y
        + y_scale.map_category("south").expect("south band position"))
    .round() as u32;
    let before = raster(&dir, resting, "resting.png");

    let ink = full_bar_ink();
    let bar_rows: Vec<u32> = (frame.y0..frame.y1)
        .filter(|&y| (frame.x0..frame.x1).any(|x| matches_ink(before.get_pixel(x, y).0, ink)))
        .collect();
    let bands = contiguous_bands(bar_rows);
    assert_eq!(
        bands.len(),
        2,
        "expected two horizontal bar bands at rest, found {bands:?}"
    );
    let north_band = *bands
        .iter()
        .find(|&&(y0, y1)| (y0..=y1).contains(&north_y))
        .expect("north band matches scale position");
    let south_band = *bands
        .iter()
        .find(|&&(y0, y1)| (y0..=y1).contains(&south_y))
        .expect("south band matches scale position");
    let north_full = horizontal_bar_ink_width(&before, &frame, north_band);
    let south_full = horizontal_bar_ink_width(&before, &frame, south_band);
    assert!(
        north_full > 100 && south_full.abs_diff(north_full) <= 2,
        "fixture check: both bars sum to 1000 and should draw at equal full width \
         (north={north_full}, south={south_full})"
    );

    // Select every row of `north` (2 rows summing to 1000) and none of `south`.
    let selected_north = live
        .apply(Interaction::Select {
            name: "sel".to_string(),
            contributor: ComponentPath("root/plot[99]".to_string()),
            predicate: SqlPredicate::Point {
                column: "region".to_string(),
                values: vec![ScalarValue::Text("north".to_string())],
                meta: None,
            },
        })
        .expect("selection re-composites");
    let after_north = raster(&dir, selected_north, "north.png");

    let north_selected_w = horizontal_bar_ink_width(&after_north, &frame, north_band);
    let south_selected_w = horizontal_bar_ink_width(&after_north, &frame, south_band);
    assert!(
        north_selected_w.abs_diff(north_full) <= 2,
        "when every row of `north` is selected, the drawn part must fill the bar \
         (full={north_full}px, selected={north_selected_w}px)"
    );
    assert_eq!(
        south_selected_w, 0,
        "unselected `south` must have no full-ink overdraw (got {south_selected_w}px)"
    );

    // Cross-filter on a non-grouping column: `flag = 1` keeps all of `north`
    // (1000 / 1000) and 250 / 1000 (25%) of `south`.
    let selected_flag = live
        .apply(Interaction::Select {
            name: "sel".to_string(),
            contributor: ComponentPath("root/plot[99]".to_string()),
            predicate: SqlPredicate::Point {
                column: "flag".to_string(),
                values: vec![ScalarValue::Int(1)],
                meta: None,
            },
        })
        .expect("flag selection re-composites");
    let after_flag = raster(&dir, selected_flag, "flag.png");

    let north_flag_w = horizontal_bar_ink_width(&after_flag, &frame, north_band);
    let south_flag_w = horizontal_bar_ink_width(&after_flag, &frame, south_band);
    assert!(
        north_flag_w.abs_diff(north_full) <= 2,
        "`north` still fills the whole bar under flag=1 (full={north_full}px, got={north_flag_w}px)"
    );
    let expected_quarter = south_full as f64 * 0.25;
    assert!(
        (f64::from(south_flag_w) - expected_quarter).abs() <= 4.0,
        "`south` (250 / 1000) must fill ~25% of its bar (~{expected_quarter:.1}px), \
         got {south_flag_w}px"
    );
}

/// The vertical counterpart: a `barY` aggregating with `sum` fills the full bar
/// height when every row of one category is selected, and 25% when a quarter of
/// the sum is selected.
#[test]
fn sum_aggregated_bar_y_draws_selected_sum_not_row_count() {
    let dir = TempDir::new("bary-sum");
    let spec = r#"
params:
  sel: { select: crossfilter }
data:
  sales:
    - { region: north, amount: 400, flag: 1 }
    - { region: north, amount: 600, flag: 1 }
    - { region: south, amount: 250, flag: 1 }
    - { region: south, amount: 750, flag: 0 }
plot:
  - mark: barY
    data: { from: sales }
    x: region
    y: { sum: amount }
  - select: toggleX
    as: $sel
  - select: highlight
    by: $sel
width: 360
height: 300
"#;
    let mut live = LiveDashboard::load_str(spec, None).expect("loads live");
    assert!(
        live.diagnostics().advisory().is_empty(),
        "sum-aggregated barY must not warn: {:?}",
        live.diagnostics().lines()
    );

    let resting = live.present().expect("resting composes");
    let frame = Frame::of(&resting, 0);
    let x_scale = resting.plots[0]
        .scales
        .get(Channel::X)
        .expect("barY x band scale");
    let north_x = (resting.plots[0].rect.x
        + x_scale.map_category("north").expect("north band position"))
    .round() as u32;
    let south_x = (resting.plots[0].rect.x
        + x_scale.map_category("south").expect("south band position"))
    .round() as u32;
    let before = raster(&dir, resting, "resting.png");

    let ink = full_bar_ink();
    let bar_cols: Vec<u32> = (frame.x0..frame.x1)
        .filter(|&x| (frame.y0..frame.y1).any(|y| matches_ink(before.get_pixel(x, y).0, ink)))
        .collect();
    let bands = contiguous_bands(bar_cols);
    assert_eq!(
        bands.len(),
        2,
        "expected two vertical bar bands at rest, found {bands:?}"
    );
    let north_band = *bands
        .iter()
        .find(|&&(x0, x1)| (x0..=x1).contains(&north_x))
        .expect("north band matches scale position");
    let south_band = *bands
        .iter()
        .find(|&&(x0, x1)| (x0..=x1).contains(&south_x))
        .expect("south band matches scale position");
    let north_full = vertical_bar_ink_height(&before, &frame, north_band);
    let south_full = vertical_bar_ink_height(&before, &frame, south_band);
    assert!(
        north_full > 100 && south_full.abs_diff(north_full) <= 2,
        "fixture check: both vertical bars sum to 1000 (north={north_full}, south={south_full})"
    );

    let selected_flag = live
        .apply(Interaction::Select {
            name: "sel".to_string(),
            contributor: ComponentPath("root/plot[99]".to_string()),
            predicate: SqlPredicate::Point {
                column: "flag".to_string(),
                values: vec![ScalarValue::Int(1)],
                meta: None,
            },
        })
        .expect("flag selection re-composites");
    let after_flag = raster(&dir, selected_flag, "flag.png");

    let north_flag_h = vertical_bar_ink_height(&after_flag, &frame, north_band);
    let south_flag_h = vertical_bar_ink_height(&after_flag, &frame, south_band);
    assert!(
        north_flag_h.abs_diff(north_full) <= 2,
        "vertical `north` must fill the full bar (full={north_full}px, got={north_flag_h}px)"
    );
    let expected_quarter = south_full as f64 * 0.25;
    assert!(
        (f64::from(south_flag_h) - expected_quarter).abs() <= 4.0,
        "vertical `south` (250 / 1000) must fill ~25% of its bar (~{expected_quarter:.1}px), \
         got {south_flag_h}px"
    );
}

/// A bar aggregating with `mean` (or `avg`) withholds the part-of-whole device
/// and reports why in `LoadDiagnostics` and the window's warning banner, while
/// keeping both bars drawn cleanly without a row-count sliver.
#[test]
fn mean_aggregated_bar_withholds_highlight_with_visible_reason() {
    let dir = TempDir::new("barx-mean");
    let spec = r#"
params:
  sel: { select: crossfilter }
data:
  sales:
    - { region: north, amount: 400, flag: 1 }
    - { region: north, amount: 600, flag: 1 }
    - { region: south, amount: 250, flag: 1 }
    - { region: south, amount: 750, flag: 0 }
plot:
  - mark: barX
    data: { from: sales }
    x: { mean: amount }
    y: region
  - select: toggleY
    as: $sel
  - select: highlight
    by: $sel
width: 480
height: 240
"#;
    let spec_path = dir.write("mean-bar.yaml", spec);

    // 1. Headless window raises a visible banner explaining why highlight was
    //    withheld.
    let boot = Boot::open(
        spec_path.to_str().expect("utf-8 path"),
        Flow::Vertical,
        None,
    )
    .expect("spec boots");
    let app = MeridianApp::headless(boot, Mode::Light);
    let diag_lines = app.load_diagnostics().lines();
    assert!(
        diag_lines
            .iter()
            .any(|l| l.contains("barX") && l.contains("`avg`") && l.contains("`count` or `sum`")),
        "expected advisory diagnostic explaining why mean highlight is withheld, got {diag_lines:?}"
    );
    assert!(
        app.notifications().iter().any(|n| n
            .body
            .as_deref()
            .is_some_and(|b| b.contains("`avg`") && b.contains("`count` or `sum`"))),
        "expected visible warning banner explaining why mean highlight is withheld, got {:?}",
        app.notifications()
            .iter()
            .map(|n| (&n.title, &n.body))
            .collect::<Vec<_>>()
    );

    // 2. Under a live selection, no row-count sliver or dimming is drawn on the
    //    mean-aggregated bars.
    let mut live = LiveDashboard::load_str(spec, None).expect("loads live");
    let resting = live.present().expect("resting composes");
    let frame = Frame::of(&resting, 0);
    let before = raster(&dir, resting, "mean-resting.png");

    let ink = full_bar_ink();
    let bar_rows: Vec<u32> = (frame.y0..frame.y1)
        .filter(|&y| (frame.x0..frame.x1).any(|x| matches_ink(before.get_pixel(x, y).0, ink)))
        .collect();
    let bands = contiguous_bands(bar_rows);
    assert_eq!(bands.len(), 2, "expected two bars at rest: {bands:?}");
    let north_before = horizontal_bar_ink_width(&before, &frame, bands[0]);
    let south_before = horizontal_bar_ink_width(&before, &frame, bands[1]);

    let after_sel = live
        .apply(Interaction::Select {
            name: "sel".to_string(),
            contributor: ComponentPath("root/plot[99]".to_string()),
            predicate: SqlPredicate::Point {
                column: "region".to_string(),
                values: vec![ScalarValue::Text("north".to_string())],
                meta: None,
            },
        })
        .expect("selection applies cleanly");
    let after = raster(&dir, after_sel, "mean-selected.png");

    let north_after = horizontal_bar_ink_width(&after, &frame, bands[0]);
    let south_after = horizontal_bar_ink_width(&after, &frame, bands[1]);
    assert_eq!(
        (north_after, south_after),
        (north_before, south_before),
        "withheld highlight must leave both mean bars drawn unchanged at full ink \
         (before=({north_before}, {south_before}), after=({north_after}, {south_after}))"
    );
}

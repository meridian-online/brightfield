//! **On a normalised stacked histogram (`stackOffset: normalize`), a
//! `select: highlight` overdraw covers the selected share of each segment, not
//! the whole segment.**
//!
//! Verified end-to-end against live DuckDB execution and Vello rasters for:
//! - a vertical grouped binned `rectY` under `stackOffset: normalize`;
//! - the same grouped binned `rectY` without `stackOffset: normalize`, pinning
//!   segment-height subtraction on upper segments (`yav > 0`) beside it;
//! - a horizontal grouped binned `rectX` under `stackOffset: normalize`.

use std::path::PathBuf;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_render::channel::Channel;
use brightfield_shell::capture::capture_vello_only;
use brightfield_shell::pipeline::{Composed, LiveDashboard};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;
use image::RgbaImage;

const INK_TOL: i32 = 12;

fn rgb(c: meridian_design::colour::Rgba) -> [i32; 3] {
    [
        (c.r * 255.0).round() as i32,
        (c.g * 255.0).round() as i32,
        (c.b * 255.0).round() as i32,
    ]
}

fn category_inks() -> [[i32; 3]; 2] {
    [
        rgb(meridian_design::viz::CATEGORICAL_LIGHT[0]),
        rgb(meridian_design::viz::CATEGORICAL_LIGHT[1]),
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
            "bf-norm-stack-hl-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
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

/// Vertical pixel span `(count, top_y, bottom_y)` of full-strength `ink` along
/// column `x` inside `frame`.
fn vertical_ink_span(
    img: &RgbaImage,
    frame: &Frame,
    x: u32,
    ink: [i32; 3],
) -> (u32, Option<(u32, u32)>) {
    let mut count = 0u32;
    let mut top: Option<u32> = None;
    let mut bottom: Option<u32> = None;
    for y in frame.y0..frame.y1 {
        if matches_ink(img.get_pixel(x, y).0, ink) {
            count += 1;
            top = Some(top.map_or(y, |t| t.min(y)));
            bottom = Some(bottom.map_or(y, |b| b.max(y)));
        }
    }
    (count, top.zip(bottom))
}

/// Horizontal pixel span `(count, left_x, right_x)` of full-strength `ink`
/// along row `y` inside `frame`.
fn horizontal_ink_span(
    img: &RgbaImage,
    frame: &Frame,
    y: u32,
    ink: [i32; 3],
) -> (u32, Option<(u32, u32)>) {
    let mut count = 0u32;
    let mut left: Option<u32> = None;
    let mut right: Option<u32> = None;
    for x in frame.x0..frame.x1 {
        if matches_ink(img.get_pixel(x, y).0, ink) {
            count += 1;
            left = Some(left.map_or(x, |l| l.min(x)));
            right = Some(right.map_or(x, |r| r.max(x)));
        }
    }
    (count, left.zip(right))
}

/// Shared 12-row dataset split into two bins by `score` (`[0, 5)` and `[5, 10)`
/// at `steps: 2`) and two categories (`alpha`, `beta`):
/// - Bin 1 (8 rows): `alpha` has 1/4 (25%) with `flag = 1`, `beta` has 3/4 (75%).
/// - Bin 2 (4 rows): `alpha` has 2/2 (100%) with `flag = 1`, `beta` has 0/2 (0%).
fn grouped_rect_y_spec(stack_offset: Option<&str>) -> String {
    let offset_line = stack_offset
        .map(|o| format!("stackOffset: {o}\n"))
        .unwrap_or_default();
    format!(
        r#"
params:
  sel: {{ select: crossfilter }}
data:
  readings:
    - {{ score: 1, grp: alpha, flag: 1 }}
    - {{ score: 2, grp: alpha, flag: 0 }}
    - {{ score: 3, grp: alpha, flag: 0 }}
    - {{ score: 4, grp: alpha, flag: 0 }}
    - {{ score: 1, grp: beta,  flag: 1 }}
    - {{ score: 2, grp: beta,  flag: 1 }}
    - {{ score: 3, grp: beta,  flag: 1 }}
    - {{ score: 4, grp: beta,  flag: 0 }}
    - {{ score: 6, grp: alpha, flag: 1 }}
    - {{ score: 7, grp: alpha, flag: 1 }}
    - {{ score: 8, grp: beta,  flag: 0 }}
    - {{ score: 9, grp: beta,  flag: 0 }}
plot:
  - mark: rectY
    data: {{ from: readings }}
    x: {{ bin: score, steps: 2 }}
    y: {{ count: }}
    fill: grp
  - select: intervalX
    as: $sel
  - select: highlight
    by: $sel
{offset_line}width: 480
height: 360
"#
    )
}

fn grouped_rect_x_spec(stack_offset: Option<&str>) -> String {
    let offset_line = stack_offset
        .map(|o| format!("stackOffset: {o}\n"))
        .unwrap_or_default();
    format!(
        r#"
params:
  sel: {{ select: crossfilter }}
data:
  readings:
    - {{ score: 1, grp: alpha, flag: 1 }}
    - {{ score: 2, grp: alpha, flag: 0 }}
    - {{ score: 3, grp: alpha, flag: 0 }}
    - {{ score: 4, grp: alpha, flag: 0 }}
    - {{ score: 1, grp: beta,  flag: 1 }}
    - {{ score: 2, grp: beta,  flag: 1 }}
    - {{ score: 3, grp: beta,  flag: 1 }}
    - {{ score: 4, grp: beta,  flag: 0 }}
    - {{ score: 6, grp: alpha, flag: 1 }}
    - {{ score: 7, grp: alpha, flag: 1 }}
    - {{ score: 8, grp: beta,  flag: 0 }}
    - {{ score: 9, grp: beta,  flag: 0 }}
plot:
  - mark: rectX
    data: {{ from: readings }}
    y: {{ bin: score, steps: 2 }}
    x: {{ count: }}
    fill: grp
  - select: intervalY
    as: $sel
  - select: highlight
    by: $sel
{offset_line}width: 480
height: 360
"#
    )
}

fn select_flag_one(live: &mut LiveDashboard) -> Composed {
    live.apply(Interaction::Select {
        name: "sel".to_string(),
        contributor: ComponentPath("root/plot[99]".to_string()),
        predicate: SqlPredicate::Point {
            column: "flag".to_string(),
            values: vec![ScalarValue::Int(1)],
            meta: None,
        },
    })
    .expect("selection re-composites")
}

/// Under `stackOffset: normalize`, a selection covering 1/4 of bin 1's `alpha`
/// segment and 3/4 of bin 1's `beta` segment overdraws each segment at 25% and
/// 75% of that segment's resting height (never clamping to 100%), while bin 2
/// draws `alpha` at 100% and `beta` at 0%.
#[test]
fn normalised_stacked_rect_y_highlight_overdraws_selected_share_of_each_segment() {
    let dir = TempDir::new("recty-norm");
    let spec = grouped_rect_y_spec(Some("normalize"));
    let mut live = LiveDashboard::load_str(&spec, None).expect("loads live");
    assert!(
        live.diagnostics().advisory().is_empty(),
        "normalised grouped histogram must not warn: {:?}",
        live.diagnostics().lines()
    );

    let resting = live.present().expect("resting composes");
    let frame = Frame::of(&resting, 0);
    let x_scale = resting.plots[0]
        .scales
        .get(Channel::X)
        .expect("rectY x scale");
    let bin1_x = (resting.plots[0].rect.x + x_scale.map_f64(2.5)).round() as u32;
    let bin2_x = (resting.plots[0].rect.x + x_scale.map_f64(7.5)).round() as u32;
    let before = raster(&dir, resting, "resting.png");

    let inks = category_inks();
    let (b1_alpha_full, b1_alpha_span) = vertical_ink_span(&before, &frame, bin1_x, inks[0]);
    let (b1_beta_full, b1_beta_span) = vertical_ink_span(&before, &frame, bin1_x, inks[1]);
    let (b2_alpha_full, _) = vertical_ink_span(&before, &frame, bin2_x, inks[0]);
    let (b2_beta_full, b2_beta_span) = vertical_ink_span(&before, &frame, bin2_x, inks[1]);

    // Both bins carry a 50/50 split and normalise to the same full height
    // despite bin 1 holding 8 rows and bin 2 holding 4 rows.
    let b1_top = b1_beta_span.expect("bin 1 beta at rest").0;
    let b2_top = b2_beta_span.expect("bin 2 beta at rest").0;
    assert!(
        b1_top.abs_diff(b2_top) <= 2,
        "under stackOffset: normalize both bins must reach the same top \
         (bin1_top={b1_top}, bin2_top={b2_top})"
    );
    assert!(
        b1_alpha_full > 80 && b1_beta_full > 80 && b2_alpha_full > 80 && b2_beta_full > 80,
        "fixture check: every segment must be tall enough to measure fractions cleanly \
         (b1=({b1_alpha_full}, {b1_beta_full}), b2=({b2_alpha_full}, {b2_beta_full}))"
    );
    let b1_alpha_bottom = b1_alpha_span.expect("bin 1 alpha span").1;
    let b1_beta_bottom = b1_beta_span.expect("bin 1 beta span").1;

    let selected = select_flag_one(&mut live);
    let after = raster(&dir, selected, "selected.png");

    let (b1_alpha_sel, b1_alpha_sel_span) = vertical_ink_span(&after, &frame, bin1_x, inks[0]);
    let (b1_beta_sel, b1_beta_sel_span) = vertical_ink_span(&after, &frame, bin1_x, inks[1]);
    let (b2_alpha_sel, _) = vertical_ink_span(&after, &frame, bin2_x, inks[0]);
    let (b2_beta_sel, _) = vertical_ink_span(&after, &frame, bin2_x, inks[1]);

    // Bin 1 alpha: 1/4 selected (25% of segment height), growing up from the
    // segment's own bottom edge.
    let want_b1_alpha = f64::from(b1_alpha_full) * 0.25;
    assert!(
        (f64::from(b1_alpha_sel) - want_b1_alpha).abs() <= 4.0,
        "normalised bin 1 alpha (1/4 selected) must draw at ~25% of segment height \
         (~{want_b1_alpha:.1}px of {b1_alpha_full}px), got {b1_alpha_sel}px"
    );
    let b1_alpha_sel_bottom = b1_alpha_sel_span.expect("bin 1 alpha overdraw").1;
    assert!(
        b1_alpha_sel_bottom.abs_diff(b1_alpha_bottom) <= 2,
        "bin 1 alpha overdraw must grow from segment bottom \
         (rest={b1_alpha_bottom}, overdraw={b1_alpha_sel_bottom})"
    );

    // Bin 1 beta: 3/4 selected (75% of segment height), growing up from beta's
    // own bottom edge (`yav = 0.5`).
    let want_b1_beta = f64::from(b1_beta_full) * 0.75;
    assert!(
        (f64::from(b1_beta_sel) - want_b1_beta).abs() <= 4.0,
        "normalised bin 1 beta (3/4 selected) must draw at ~75% of segment height \
         (~{want_b1_beta:.1}px of {b1_beta_full}px), got {b1_beta_sel}px"
    );
    let b1_beta_sel_bottom = b1_beta_sel_span.expect("bin 1 beta overdraw").1;
    assert!(
        b1_beta_sel_bottom.abs_diff(b1_beta_bottom) <= 2,
        "bin 1 beta overdraw must grow from its own segment bottom \
         (rest={b1_beta_bottom}, overdraw={b1_beta_sel_bottom})"
    );

    // Bin 2 alpha: 2/2 selected (100%); bin 2 beta: 0/2 selected (0%).
    assert!(
        b2_alpha_sel.abs_diff(b2_alpha_full) <= 2,
        "normalised bin 2 alpha (2/2 selected) must fill the full segment \
         (full={b2_alpha_full}px, got={b2_alpha_sel}px)"
    );
    assert_eq!(
        b2_beta_sel, 0,
        "normalised bin 2 beta (0/2 selected) must draw no full-ink overdraw \
         (got {b2_beta_sel}px)"
    );
}

/// The un-normalised control beside it: without `stackOffset: normalize`, bin 1
/// (8 rows) is twice as tall as bin 2 (4 rows), and each segment's highlight
/// overdraw still covers the exact selected share of that segment (25% of bin 1
/// `alpha`, 75% of bin 1 `beta` starting from `yav = 4`, 100% of bin 2 `alpha`,
/// 0% of bin 2 `beta`).
#[test]
fn unnormalised_stacked_rect_y_highlight_overdraws_selected_share_of_each_segment() {
    let dir = TempDir::new("recty-count");
    let spec = grouped_rect_y_spec(None);
    let mut live = LiveDashboard::load_str(&spec, None).expect("loads live");

    let resting = live.present().expect("resting composes");
    let frame = Frame::of(&resting, 0);
    let x_scale = resting.plots[0]
        .scales
        .get(Channel::X)
        .expect("rectY x scale");
    let bin1_x = (resting.plots[0].rect.x + x_scale.map_f64(2.5)).round() as u32;
    let bin2_x = (resting.plots[0].rect.x + x_scale.map_f64(7.5)).round() as u32;
    let before = raster(&dir, resting, "resting.png");

    let inks = category_inks();
    let (b1_alpha_full, b1_alpha_span) = vertical_ink_span(&before, &frame, bin1_x, inks[0]);
    let (b1_beta_full, b1_beta_span) = vertical_ink_span(&before, &frame, bin1_x, inks[1]);
    let (b2_alpha_full, _) = vertical_ink_span(&before, &frame, bin2_x, inks[0]);
    let (b2_beta_full, _) = vertical_ink_span(&before, &frame, bin2_x, inks[1]);

    // Without normalisation bin 1 (8 rows) is twice the height of bin 2 (4 rows).
    let b1_total = b1_alpha_full + b1_beta_full;
    let b2_total = b2_alpha_full + b2_beta_full;
    assert!(
        (f64::from(b1_total) - 2.0 * f64::from(b2_total)).abs() <= 6.0,
        "without normalise, bin 1 (8 rows) must be twice bin 2 (4 rows): \
         b1={b1_total}px, b2={b2_total}px"
    );
    let b1_alpha_bottom = b1_alpha_span.expect("bin 1 alpha span").1;
    let b1_beta_bottom = b1_beta_span.expect("bin 1 beta span").1;

    let selected = select_flag_one(&mut live);
    let after = raster(&dir, selected, "selected.png");

    let (b1_alpha_sel, b1_alpha_sel_span) = vertical_ink_span(&after, &frame, bin1_x, inks[0]);
    let (b1_beta_sel, b1_beta_sel_span) = vertical_ink_span(&after, &frame, bin1_x, inks[1]);
    let (b2_alpha_sel, _) = vertical_ink_span(&after, &frame, bin2_x, inks[0]);
    let (b2_beta_sel, _) = vertical_ink_span(&after, &frame, bin2_x, inks[1]);

    let want_b1_alpha = f64::from(b1_alpha_full) * 0.25;
    assert!(
        (f64::from(b1_alpha_sel) - want_b1_alpha).abs() <= 4.0,
        "un-normalised bin 1 alpha (1/4 selected) must draw at ~25% \
         (~{want_b1_alpha:.1}px of {b1_alpha_full}px), got {b1_alpha_sel}px"
    );
    let b1_alpha_sel_bottom = b1_alpha_sel_span.expect("bin 1 alpha overdraw").1;
    assert!(
        b1_alpha_sel_bottom.abs_diff(b1_alpha_bottom) <= 2,
        "un-normalised bin 1 alpha overdraw must start at segment bottom \
         (rest={b1_alpha_bottom}, overdraw={b1_alpha_sel_bottom})"
    );

    // Bin 1 beta sits at y=[4, 8]; dividing by its segment height (4) gives
    // 3/4 = 75%, whereas dividing by the stack top (8) would give 37.5%.
    let want_b1_beta = f64::from(b1_beta_full) * 0.75;
    assert!(
        (f64::from(b1_beta_sel) - want_b1_beta).abs() <= 4.0,
        "un-normalised bin 1 beta (3/4 selected, stacked above alpha) must draw at ~75% \
         (~{want_b1_beta:.1}px of {b1_beta_full}px), got {b1_beta_sel}px"
    );
    let b1_beta_sel_bottom = b1_beta_sel_span.expect("bin 1 beta overdraw").1;
    assert!(
        b1_beta_sel_bottom.abs_diff(b1_beta_bottom) <= 2,
        "un-normalised bin 1 beta overdraw must start at its segment bottom \
         (rest={b1_beta_bottom}, overdraw={b1_beta_sel_bottom})"
    );

    assert!(
        b2_alpha_sel.abs_diff(b2_alpha_full) <= 2,
        "un-normalised bin 2 alpha (2/2 selected) must fill the full segment \
         (full={b2_alpha_full}px, got={b2_alpha_sel}px)"
    );
    assert_eq!(
        b2_beta_sel, 0,
        "un-normalised bin 2 beta (0/2 selected) must draw no full-ink overdraw \
         (got {b2_beta_sel}px)"
    );
}

/// The horizontal counterpart (`rectX` with `y: { bin: ... }`, `x: { count: }`,
/// `stackOffset: normalize`): each segment overdraws only its selected share
/// horizontally (25% / 75% in bin 1, 100% / 0% in bin 2).
#[test]
fn normalised_stacked_rect_x_highlight_overdraws_selected_share_of_each_segment() {
    let dir = TempDir::new("rectx-norm");
    let spec = grouped_rect_x_spec(Some("normalize"));
    let mut live = LiveDashboard::load_str(&spec, None).expect("loads live");
    assert!(
        live.diagnostics().advisory().is_empty(),
        "normalised grouped rectX must not warn: {:?}",
        live.diagnostics().lines()
    );

    let resting = live.present().expect("resting composes");
    let frame = Frame::of(&resting, 0);
    let y_scale = resting.plots[0]
        .scales
        .get(Channel::Y)
        .expect("rectX y scale");
    let bin1_y = (resting.plots[0].rect.y + y_scale.map_f64(2.5)).round() as u32;
    let bin2_y = (resting.plots[0].rect.y + y_scale.map_f64(7.5)).round() as u32;
    let before = raster(&dir, resting, "resting.png");

    let inks = category_inks();
    let (b1_alpha_full, b1_alpha_span) = horizontal_ink_span(&before, &frame, bin1_y, inks[0]);
    let (b1_beta_full, b1_beta_span) = horizontal_ink_span(&before, &frame, bin1_y, inks[1]);
    let (b2_alpha_full, _) = horizontal_ink_span(&before, &frame, bin2_y, inks[0]);
    let (b2_beta_full, b2_beta_span) = horizontal_ink_span(&before, &frame, bin2_y, inks[1]);

    let b1_right = b1_beta_span.expect("bin 1 beta at rest").1;
    let b2_right = b2_beta_span.expect("bin 2 beta at rest").1;
    assert!(
        b1_right.abs_diff(b2_right) <= 2,
        "under stackOffset: normalize both horizontal bins must reach the same right edge \
         (bin1_right={b1_right}, bin2_right={b2_right})"
    );
    assert!(
        b1_alpha_full > 100 && b1_beta_full > 100 && b2_alpha_full > 100 && b2_beta_full > 100,
        "fixture check: every horizontal segment must be wide enough to measure \
         (b1=({b1_alpha_full}, {b1_beta_full}), b2=({b2_alpha_full}, {b2_beta_full}))"
    );
    let b1_alpha_left = b1_alpha_span.expect("bin 1 alpha span").0;
    let b1_beta_left = b1_beta_span.expect("bin 1 beta span").0;

    let selected = select_flag_one(&mut live);
    let after = raster(&dir, selected, "selected.png");

    let (b1_alpha_sel, b1_alpha_sel_span) = horizontal_ink_span(&after, &frame, bin1_y, inks[0]);
    let (b1_beta_sel, b1_beta_sel_span) = horizontal_ink_span(&after, &frame, bin1_y, inks[1]);
    let (b2_alpha_sel, _) = horizontal_ink_span(&after, &frame, bin2_y, inks[0]);
    let (b2_beta_sel, _) = horizontal_ink_span(&after, &frame, bin2_y, inks[1]);

    let want_b1_alpha = f64::from(b1_alpha_full) * 0.25;
    assert!(
        (f64::from(b1_alpha_sel) - want_b1_alpha).abs() <= 4.0,
        "normalised rectX bin 1 alpha (1/4 selected) must draw at ~25% \
         (~{want_b1_alpha:.1}px of {b1_alpha_full}px), got {b1_alpha_sel}px"
    );
    let b1_alpha_sel_left = b1_alpha_sel_span.expect("bin 1 alpha overdraw").0;
    assert!(
        b1_alpha_sel_left.abs_diff(b1_alpha_left) <= 2,
        "rectX bin 1 alpha overdraw must start at segment left edge \
         (rest={b1_alpha_left}, overdraw={b1_alpha_sel_left})"
    );

    let want_b1_beta = f64::from(b1_beta_full) * 0.75;
    assert!(
        (f64::from(b1_beta_sel) - want_b1_beta).abs() <= 4.0,
        "normalised rectX bin 1 beta (3/4 selected) must draw at ~75% \
         (~{want_b1_beta:.1}px of {b1_beta_full}px), got {b1_beta_sel}px"
    );
    let b1_beta_sel_left = b1_beta_sel_span.expect("bin 1 beta overdraw").0;
    assert!(
        b1_beta_sel_left.abs_diff(b1_beta_left) <= 2,
        "rectX bin 1 beta overdraw must start at segment left edge \
         (rest={b1_beta_left}, overdraw={b1_beta_sel_left})"
    );

    assert!(
        b2_alpha_sel.abs_diff(b2_alpha_full) <= 2,
        "normalised rectX bin 2 alpha (2/2 selected) must fill the full segment \
         (full={b2_alpha_full}px, got={b2_alpha_sel}px)"
    );
    assert_eq!(
        b2_beta_sel, 0,
        "normalised rectX bin 2 beta (0/2 selected) must draw no full-ink overdraw \
         (got {b2_beta_sel}px)"
    );
}

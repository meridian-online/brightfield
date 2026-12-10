//! Gate: a binned column on a **log** axis is binned in log space, and the
//! axis is ticked in decades.
//!
//! The failure this exists to catch looks exactly like success. `xScale: log`
//! is a plot attribute; a build that parses it, carries it through the AST and
//! reads it nowhere emits the same SQL, draws the same 20 equal-width bins and
//! writes a perfectly good PNG — which is what this tree did before this
//! branch, for the four vendored specs that ask for a log axis. Ink-versus-no-
//! ink proves nothing here.
//!
//! So what is asserted is the two places the spaces actually differ:
//!
//! - **Where the bins were cut.** `examples/rect-bin-count-log.yaml` holds the
//!   same 37 observations as `examples/rect-bin-count.yaml`. Cut on the raw
//!   column they snap outward to `[0, 100]` in steps of 5; cut on `log10(v)`
//!   they snap to `[0, 2]` in steps of 0.1, which is `[1, 100]` once the edges
//!   are mapped back. **0 against 1 is the whole difference**, and it is the
//!   one number a build that ignored the attribute cannot produce — zero has
//!   no logarithm and is not a place on this axis.
//! - **Where the ticks are.** Decades, from the scale itself, not `nice_step`'s
//!   1/2/5 decimal ladder.
//!
//! Both are read off the composition's own record — `PlotHandle::scales` is
//! the scale set the plot was DRAWN against, not a second derivation — and the
//! raster is read through `capture_vello_only` beside them, so a scale that is
//! right in the record and wrong on the page cannot pass.
//!
//! The second half is about **rows at or below zero**, which is where `log`
//! and `symlog` part company and the reason a spec is offered both. Eight rows
//! over one column holding a negative and a zero: under `log` Mosaic drops
//! those two and six rows stand in bars; under `symlog` the transform is
//! defined through the origin and all eight do. The count is read off the
//! picture as bar heights, because the count channel IS the height.

use std::path::{Path, PathBuf};

use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::capture::capture_vello_only;
use brightfield_shell::pipeline::{compose_spec, Composed};

/// `fill: steelblue` — the colour both example documents ask for, and the one
/// `binned_histogram.rs` measures the linear companion in.
const STEELBLUE: [i32; 3] = [0x46, 0x82, 0xb4];

/// Per-channel tolerance: the fill's core and the first ring of its
/// anti-aliasing. Matches `binned_histogram.rs`, which measures the same ink.
const MARK_INK_TOL: i32 = 20;

fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
}

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bf-log-binned-histogram-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Compose a spec file and rasterise it, returning both halves of the record:
/// the composition (scales included) and the PNG.
fn compose_and_capture(path: &Path, out: &str) -> (Composed, PathBuf) {
    let composed = compose_spec(path.to_str().expect("utf-8 path")).expect("the spec composes");
    let png = scratch().join(out);
    // `capture_vello_only` consumes the composition, so the record is read
    // from a second one built from the same document — the same bytes, and
    // the same query, run twice.
    let recorded = compose_spec(path.to_str().expect("utf-8 path")).expect("the spec composes");
    capture_vello_only(composed, 1.0, &png).expect("export");
    (recorded, png)
}

/// The x scale the first plot was drawn against.
fn x_scale(composed: &Composed) -> Scale {
    composed
        .plots
        .first()
        .expect("one plot")
        .scales
        .get(Channel::X)
        .expect("an x scale")
        .clone()
}

/// Inked pixels per image COLUMN, left to right — a rectY bar sits on the
/// baseline, so a column's inked count is that bar's height in pixels.
fn column_heights(png: &Path, want: [i32; 3]) -> Vec<u32> {
    let img = image::open(png).expect("open png").to_rgba8();
    let (w, h) = img.dimensions();
    (0..w)
        .map(|x| {
            (0..h)
                .filter(|&y| {
                    let p = img.get_pixel(x, y).0;
                    (0..3).all(|c| (i32::from(p[c]) - want[c]).abs() <= MARK_INK_TOL)
                })
                .count() as u32
        })
        .collect()
}

/// The solid bars in the picture as `(left_x, right_x, height)`, in image
/// columns.
///
/// A run of columns of the same height is one bar; anti-aliased edges sit
/// between two heights and are excluded by requiring `RUN` neighbours to
/// agree, the same rule `binned_histogram.rs` uses.
fn bars(png: &Path, want: [i32; 3]) -> Vec<(u32, u32, u32)> {
    const RUN: usize = 4;
    const TOL: u32 = 2;
    let cols = column_heights(png, want);
    let mut out: Vec<(u32, u32, u32)> = Vec::new();
    let mut run_start: Option<usize> = None;
    let mut run_height = 0_u32;
    for (x, &h) in cols.iter().enumerate() {
        match run_start {
            Some(start) if h > 0 && h.abs_diff(run_height) <= TOL => {
                let _ = start;
            }
            _ => {
                if let Some(start) = run_start {
                    if x - start >= RUN {
                        out.push((start as u32, (x - 1) as u32, run_height));
                    }
                }
                run_start = if h > 0 { Some(x) } else { None };
                run_height = h;
            }
        }
    }
    if let Some(start) = run_start {
        if cols.len() - start >= RUN {
            out.push((start as u32, (cols.len() - 1) as u32, run_height));
        }
    }
    out
}

/// The rows standing in bars, counted off the picture: every bar's height in
/// units of the shortest bar, summed.
fn rows_in_bars(png: &Path, want: [i32; 3]) -> u32 {
    let bars = bars(png, want);
    let unit = f64::from(bars.iter().map(|(_, _, h)| *h).min().expect("a bar"));
    bars.iter()
        .map(|(_, _, h)| (f64::from(*h) / unit).round() as u32)
        .sum()
}

// ---------------------------------------------------------------------------
// Where the bins were cut
// ---------------------------------------------------------------------------

/// The log document's bins are cut in log space, and the linear one's are not.
///
/// The two documents hold the same 37 observations, so every number below that
/// differs between them is the attribute doing something.
#[test]
fn a_log_axis_bins_the_column_in_log_space() {
    let (linear, _) = compose_and_capture(&example("rect-bin-count.yaml"), "linear.png");
    let (log, png) = compose_and_capture(&example("rect-bin-count-log.yaml"), "log.png");

    // The control. Cut on the raw column, Mosaic's extent snaps outward to a
    // nice step, and over 1..97 that is [0, 100] — the low edge is zero.
    let linear_x = x_scale(&linear);
    assert!(
        matches!(linear_x, Scale::Linear { .. }),
        "the companion document names no scale and must stay linear, got {linear_x:?}"
    );
    assert_eq!(
        (linear_x.domain_min(), linear_x.domain_max()),
        (Some(0.0), Some(100.0)),
        "the linear document's 37 observations bin across [0, 100] in steps of 5"
    );

    // The log document. Same rows; the extent is snapped in log10 space to
    // [0, 2] in steps of 0.1, which is [1, 100] in the column's own units.
    let log_x = x_scale(&log);
    assert!(
        matches!(log_x, Scale::Log { .. }),
        "`xScale: log` must reach the drawn scale set, got {log_x:?}"
    );
    let (lo, hi) = (
        log_x.domain_min().expect("lo"),
        log_x.domain_max().expect("hi"),
    );
    assert!(
        (lo - 1.0).abs() < 1e-9,
        "the first bin's low edge is 10^0 = 1, not {lo} — a low edge of 0 is \
         the raw column's extent, which is what a build that binned on the \
         column and then drew a log axis would produce"
    );
    assert!(
        (hi - 100.0).abs() < 1e-6,
        "the last bin's high edge is 10^2 = 100, got {hi}"
    );

    // …and the picture stands on those edges. The smallest observation is 1,
    // which is the first bin's low edge, and the largest is 97, which is in
    // the last bin — so the ink runs the full width between them.
    let cols = column_heights(&png, STEELBLUE);
    let first = cols.iter().position(|&h| h > 0).expect("some ink");
    let last = cols.iter().rposition(|&h| h > 0).expect("some ink");
    let (want_first, want_last) = (log_x.map_f64(1.0), log_x.map_f64(100.0));
    assert!(
        (first as f64 - want_first).abs() <= 2.0,
        "the leftmost bar stands on the first bin edge: ink starts at column \
         {first}, the scale puts 1 at {want_first}"
    );
    assert!(
        (last as f64 - want_last).abs() <= 2.0,
        "the rightmost bar reaches the last bin edge: ink ends at column \
         {last}, the scale puts 100 at {want_last}"
    );
}

/// A log axis is ticked in DECADES, and `nice_step`'s decimal ladder is not
/// reachable from one.
#[test]
fn a_log_axis_is_ticked_in_decades() {
    let (log, _) = compose_and_capture(&example("rect-bin-count-log.yaml"), "log-ticks.png");
    let scale = x_scale(&log);
    let ticks = brightfield_render::axis::compute_ticks(&scale, 10);
    let labels: Vec<String> = ticks.iter().map(|t| t.label.clone()).collect();
    assert_eq!(
        labels,
        vec!["1".to_string(), "10".to_string(), "100".to_string()],
        "a log axis over [1, 100] is ticked 1, 10, 100 — a linear nice step \
         over that span would be 10, 20, 30, … or 20, 40, 60, …"
    );
    // Equal ratios are equal distances: the gap 1→10 and the gap 10→100 are
    // the same number of pixels. A decimal ladder cannot have this property
    // and a tick placed by one would not.
    let gap_low = ticks[1].position - ticks[0].position;
    let gap_high = ticks[2].position - ticks[1].position;
    assert!(
        (gap_low - gap_high).abs() < 1e-6,
        "a decade is a decade: 1→10 spans {gap_low} px and 10→100 spans {gap_high}"
    );
}

// ---------------------------------------------------------------------------
// Symlog: the same 37 observations, ticked and binned
// ---------------------------------------------------------------------------

/// The 37 raw observations `examples/rect-bin-count.yaml` and
/// `examples/rect-bin-count-log.yaml` both hold, this time under `xScale:
/// symlog` — the third scale offered over the same data, so a domain
/// difference from the log document is the attribute doing something and not
/// a different fixture. None of the 37 sit at or below zero, so this fixture
/// is not where the domain's reach to zero is pinned —
/// `log_drops_the_rows_at_or_below_zero_and_symlog_keeps_them`, above, is that
/// half.
const SYMLOG_37: &str = r#"
data:
  observations:
    - { v: 1 }
    - { v: 3 }
    - { v: 4 }
    - { v: 6 }
    - { v: 7 }
    - { v: 9 }
    - { v: 11 }
    - { v: 12 }
    - { v: 12 }
    - { v: 13 }
    - { v: 14 }
    - { v: 14 }
    - { v: 15 }
    - { v: 16 }
    - { v: 16 }
    - { v: 17 }
    - { v: 17 }
    - { v: 18 }
    - { v: 19 }
    - { v: 19 }
    - { v: 21 }
    - { v: 22 }
    - { v: 23 }
    - { v: 24 }
    - { v: 26 }
    - { v: 27 }
    - { v: 29 }
    - { v: 31 }
    - { v: 34 }
    - { v: 38 }
    - { v: 42 }
    - { v: 47 }
    - { v: 53 }
    - { v: 61 }
    - { v: 72 }
    - { v: 88 }
    - { v: 97 }
plot:
  - mark: rectY
    data: { from: observations }
    x: { bin: v }
    y: { count: }
    fill: steelblue
xScale: symlog
width: 640
height: 400
"#;

/// Write [`SYMLOG_37`] to a fixture file of the caller's own, named by `name`.
///
/// Each test passes a different name. Under `cargo test` every test in this
/// file is a thread of one process and shares [`scratch`]'s folder, so one
/// fixed file name would let a test truncate and rewrite the document while
/// another test's `compose_spec` is reading it, and that read then finds no
/// marks to draw.
fn symlog_37_observations(name: &str) -> PathBuf {
    let path = scratch().join(format!("rect-bin-count-symlog-{name}.yaml"));
    std::fs::write(&path, SYMLOG_37).expect("write fixture");
    path
}

/// The bin space these 37 values snap their extent in is
/// `sign(v) * ln(1 + |v|)` — natural log, the base `bin_space_expr`'s
/// `ScaleType::Symlog` arm (`crates/brightfield-sql/src/lower.rs`) takes so it
/// agrees with `symlog_of` (`crates/brightfield-render/src/scale.rs`). Snapped
/// to a nice step in that space and mapped back, the low and high edges land
/// on `e^0.6 - 1` and `e^4.6 - 1` — not round numbers, unlike the log
/// document's edges, because nothing here asked for one.
///
/// **`SYMLOG_37_BIN_COUNT` = 20**: `bin_spec_query`
/// (`crates/brightfield-sql/src/lower.rs`) snaps the bin-space span `[0.6,
/// 4.6]` pinned above to a step of `0.2` for these 37 observations at the
/// default 25 target steps — `(4.6 - 0.6) / 0.2 = 20` — so the k-th of the 21
/// bin edges sits at bin-space value `0.6 + k * 0.2`.
///
/// Every bar in the picture — not only the outermost one's two ends — stands
/// on one of those 21 edges. The outermost two are a weak witness:
/// `interpolate` (`crates/brightfield-render/src/scale.rs`) forces the
/// domain's own two ends onto the range's own two ends for ANY monotonic
/// transform, so a build that placed bars by straight linear interpolation
/// over the raw column would still pass a check that only reads those two.
/// The bins are cut at an EQUAL STEP in bin space, though, and equal steps
/// are equal FRACTIONS of that span regardless of which transform did the
/// cutting — so the k-th edge belongs at exactly `k / SYMLOG_37_BIN_COUNT` of
/// the way from `range_start` to `range_end`, a fact about the nice-step
/// arithmetic above, not the renderer's own [`Scale::map_f64`].
/// `symlog_37_bin_edge_pixel`
/// computes exactly that — no call into `map_f64` or `symlog_of` anywhere in
/// this test — so a `symlog_of` that draws bars by some OTHER transform (the
/// renderer's and the query's bin space disagreeing on their base) cannot
/// make this check agree with itself the way it could a check built from
/// `map_f64` on both sides.
const SYMLOG_37_BIN_COUNT: usize = 20;

/// The pixel position of the query's k-th bin edge (`k` in
/// `0..=SYMLOG_37_BIN_COUNT`) for the 37-observation symlog fixture, derived
/// from the scale's own range alone — see the derivation on
/// [`a_symlog_axis_bins_the_column_in_symlog_space`] above.
fn symlog_37_bin_edge_pixel(scale: &Scale, k: usize) -> f64 {
    let t = k as f64 / SYMLOG_37_BIN_COUNT as f64;
    scale.range_start() + t * (scale.range_end() - scale.range_start())
}

#[test]
fn a_symlog_axis_bins_the_column_in_symlog_space() {
    let (symlog, png) = compose_and_capture(&symlog_37_observations("bins"), "symlog.png");

    let symlog_x = x_scale(&symlog);
    assert!(
        matches!(symlog_x, Scale::Symlog { .. }),
        "xScale: symlog must reach the drawn scale set, got {symlog_x:?}"
    );
    let (lo, hi) = (
        symlog_x.domain_min().expect("lo"),
        symlog_x.domain_max().expect("hi"),
    );
    assert!(
        (lo - 0.822_118_800_390_509_1).abs() < 1e-6,
        "the first bin's low edge is e^0.6 - 1 = 0.8221..., not {lo} — a bin \
         space rebased to log10 snaps its nice step over a differently-scaled \
         span and lands here instead"
    );
    assert!(
        (hi - 98.484_315_641_933_86).abs() < 1e-6,
        "the last bin's high edge is e^4.6 - 1 = 98.4843..., got {hi}"
    );

    // Every bar's rect stands on an edge the query's bin space cut — both
    // its left and its right, matched to the NEAREST of the 21 grid points
    // rather than an assumed bin index, because two adjacent occupied bins
    // of equal count draw as one wider bar and merge their shared edge away.
    const BAR_EDGE_TOL: f64 = 2.0;
    let found = bars(&png, STEELBLUE);
    assert!(!found.is_empty(), "the symlog picture has no bars to check");
    for &(left, right, _height) in &found {
        for (name, x) in [("left", left), ("right", right)] {
            let x = f64::from(x);
            let t = (x - symlog_x.range_start()) / (symlog_x.range_end() - symlog_x.range_start());
            let k = (t * SYMLOG_37_BIN_COUNT as f64)
                .round()
                .clamp(0.0, SYMLOG_37_BIN_COUNT as f64) as usize;
            let expected = symlog_37_bin_edge_pixel(&symlog_x, k);
            assert!(
                (x - expected).abs() <= BAR_EDGE_TOL,
                "a bar's {name} edge stands at column {x}, not within \
                 {BAR_EDGE_TOL}px of bin edge {k} (expected column {expected}) \
                 — every bar stands on an edge the query's bin space cut"
            );
        }
    }
}

/// A symlog axis over data whose domain stays clear of zero is ticked at the
/// powers of ten inside it — the same decade ladder `log_tick_values` walks on
/// its side of zero, built instead by `symlog_tick_values`
/// (`crates/brightfield-render/src/axis.rs`), which also carries zero onto the
/// axis when a domain reaches it. This domain — pinned by
/// `a_symlog_axis_bins_the_column_in_symlog_space`, above — spans
/// `[0.8221..., 98.4843...]`, which holds exactly two signed powers of ten and
/// no zero.
///
/// Read off the PAINTED shapes, not `compute_ticks`'s in-memory `Tick.label`
/// — a build whose tick VALUES are right but whose paint step drops or
/// mislabels them would still pass a check that reads `t.label` before the
/// scene is painted. `Composed::scene`'s own glyph runs
/// (`vello_encoding::GlyphRun`, the record `dashboard_baseline.rs`'s
/// `drawn_x_axis_rects` reads for the same reason) carry a glyph COUNT per
/// run, not the glyphs' characters — vello does not keep those — so `"1"`
/// (one glyph) and `"10"` (two) are told apart by length, and each run's own
/// screen position is checked against where the SCALE (not
/// `symlog_tick_values`) places that value, tying the count back to which
/// decade it is.
#[test]
fn a_symlog_axis_is_ticked_at_the_signed_decades() {
    let (symlog, _) = compose_and_capture(&symlog_37_observations("ticks"), "symlog-ticks.png");
    let scale = x_scale(&symlog);
    assert!(
        matches!(scale, Scale::Symlog { .. }),
        "xScale: symlog must reach the drawn scale set, got {scale:?}"
    );

    let plot = symlog.plots.first().expect("one plot");
    let label_size = brightfield_render::text::LABEL_SIZE;

    // The x-axis tick-label row sits `TICK_LENGTH + LABEL_SIZE` (both
    // private to `axis.rs`) below the plot's own bottom edge. `+ 10.0` finds
    // that row without the private constant: a Y-axis tick landing exactly
    // on the bottom edge draws its OWN label at most `LABEL_SIZE / 3` below
    // it (measured here at 3.67px), well short of the x-row's 16px.
    let x_label_row_y = plot.rect.y + plot.layout.plot_y_end() + 10.0;

    let mut runs: Vec<(f64, usize)> = symlog
        .scene
        .encoding()
        .resources
        .glyph_runs
        .iter()
        .filter(|run| {
            (run.font_size - label_size).abs() < 0.01
                && run.transform.matrix[0].abs() > 0.5 // horizontal, not the rotated y title
                && f64::from(run.transform.translation[1]) > x_label_row_y
        })
        .map(|run| (f64::from(run.transform.translation[0]), run.glyphs.len()))
        .collect();
    runs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());

    let counts: Vec<usize> = runs.iter().map(|&(_, count)| count).collect();
    assert_eq!(
        counts,
        vec![1, 2],
        "the axis band paints exactly two tick labels, \"1\" (one painted \
         glyph) then \"10\" (two), left to right; an empty \
         `symlog_tick_values` paints none here rather than this pair"
    );

    for (&(x0, _), &value) in runs.iter().zip([1.0_f64, 10.0_f64].iter()) {
        let label = format!("{}", value as i64);
        let width = brightfield_render::text::measure_width(&label, label_size);
        let expected_x0 = plot.rect.x + scale.map_f64(value) - width / 2.0;
        assert!(
            (x0 - expected_x0).abs() < 1.0,
            "the painted \"{label}\" run sits at column {x0}, not at column \
             {expected_x0} — where the scale (not `symlog_tick_values`) \
             places {value}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rows at or below zero
// ---------------------------------------------------------------------------

/// Eight rows over one column, two of them at or below zero, with the occupied
/// bins far enough apart in both spaces that every bar is its own run.
const ZERO_ROWS: &str = r#"
data:
  observations:
    - { v: -10 }
    - { v: 0 }
    - { v: 1 }
    - { v: 1 }
    - { v: 10 }
    - { v: 10 }
    - { v: 10 }
    - { v: 97 }
plot:
  - mark: rectY
    data: { from: observations }
    x: { bin: v }
    y: { count: }
    fill: steelblue
xScale: SCALE
width: 640
height: 400
"#;

fn zero_row_document(scale: &str) -> PathBuf {
    let path = scratch().join(format!("zero-rows-{scale}.yaml"));
    std::fs::write(&path, ZERO_ROWS.replace("SCALE", scale)).expect("write fixture");
    path
}

/// `log` drops the rows it has no logarithm for; `symlog` keeps them.
///
/// The same eight rows, the same mark, the same everything but the attribute.
/// Six rows stand in bars under `log` and eight under `symlog`, and the two
/// missing ones are exactly the negative and the zero.
#[test]
fn log_drops_the_rows_at_or_below_zero_and_symlog_keeps_them() {
    let (log, log_png) = compose_and_capture(&zero_row_document("log"), "zero-log.png");
    let (symlog, symlog_png) = compose_and_capture(&zero_row_document("symlog"), "zero-symlog.png");

    assert!(matches!(x_scale(&log), Scale::Log { .. }));
    assert!(matches!(x_scale(&symlog), Scale::Symlog { .. }));

    let under_log = rows_in_bars(&log_png, STEELBLUE);
    assert_eq!(
        under_log, 6,
        "log has no value at or below zero and Mosaic drops those rows: six of \
         the eight stand in bars"
    );

    let under_symlog = rows_in_bars(&symlog_png, STEELBLUE);
    assert_eq!(
        under_symlog, 8,
        "symlog is defined through the origin, so the -10 row and the 0 row \
         keep their bars and all eight rows stand"
    );

    // The zero row is not merely counted — it has a bar, and it is on the
    // positive side of nothing. Symlog's domain reaches below zero because a
    // row does; log's cannot.
    let symlog_x = x_scale(&symlog);
    assert!(
        symlog_x.domain_min().expect("lo") < 0.0,
        "the -10 row pulls the symlog domain below zero, got {:?}",
        symlog_x.domain_min()
    );
    assert!(
        x_scale(&log).domain_min().expect("lo") > 0.0,
        "a log domain cannot start at or below zero"
    );
}

// ---------------------------------------------------------------------------
// Symlog across zero: the ticks the 37-observation fixture cannot reach
// ---------------------------------------------------------------------------

/// Seven rows spread over both signs, so the domain the bins snap to reaches
/// past -100 and past 100. [`SYMLOG_37`] lies above zero, which is why its
/// tick test cannot see the zero tick or a negative decade: over `[1, 97]`
/// the signed decades and the plain log decades are the same two labels.
///
/// Built here rather than committed under `examples/`, the way the other two
/// fixtures in this file are: it is a gate fixture shaped to put one row in
/// each signed decade, not a document anyone opens.
const SIGNED_ROWS: &str = r#"
data:
  observations:
    - { v: -250 }
    - { v: -40 }
    - { v: -3 }
    - { v: 0 }
    - { v: 2 }
    - { v: 30 }
    - { v: 200 }
plot:
  - mark: rectY
    data: { from: observations }
    x: { bin: v }
    y: { count: }
    fill: steelblue
xScale: symlog
width: 640
height: 400
"#;

/// The glyph id the bundled label face paints for `c`, learnt by painting it
/// alone into a scratch scene with the public `draw_text` that
/// `render_x_axis` paints its tick labels with.
fn label_glyph(c: char) -> u32 {
    let mut scene = vello::Scene::new();
    brightfield_render::text::draw_text(
        &mut scene,
        &c.to_string(),
        0.0,
        0.0,
        brightfield_render::text::LABEL_SIZE,
        peniko::Color::BLACK,
        brightfield_render::text::TextAnchor::Start,
    );
    let glyphs = &scene.encoding().resources.glyphs;
    assert_eq!(glyphs.len(), 1, "{c:?} paints as one glyph");
    glyphs[0].id
}

/// **A symlog axis whose domain crosses zero is ticked at zero and at the
/// negative decades**, read as the text the x-axis band painted.
///
/// Every run of glyphs in the x tick-label row is decoded back into its
/// characters through [`label_glyph`], so what is asserted is the words on the
/// page — `-100 -10 -1 0 1 10 100` left to right — and each is placed where
/// the scale puts its value. Ticked by `log_tick_values` instead, this axis
/// paints no negative label, since a log tick lies above zero, and the `0` it
/// does paint is a power of ten too small to print.
#[test]
fn a_symlog_axis_across_zero_is_ticked_at_zero_and_the_negative_decades() {
    let path = scratch().join("signed-rows-symlog.yaml");
    std::fs::write(&path, SIGNED_ROWS).expect("write fixture");
    let composed = compose_spec(path.to_str().expect("utf-8 path")).expect("the spec composes");

    let scale = x_scale(&composed);
    let (lo, hi) = match scale {
        Scale::Symlog {
            domain_min,
            domain_max,
            ..
        } => (domain_min, domain_max),
        ref other => panic!("xScale: symlog must reach the drawn scale set, got {other:?}"),
    };
    assert!(
        (-1000.0..=-100.0).contains(&lo) && (100.0..1000.0).contains(&hi),
        "the fixture's domain [{lo}, {hi}] must hold ±100 and stop short of \
         ±1000 for the seven labels below to be the whole axis"
    );

    // A negative label is signed with d3-format's minus, U+2212, as Plot's
    // axis prints it, and the bundled face must carry that glyph: a face
    // without it would paint glyph 0, the missing-glyph box.
    let characters = "\u{2212}0123456789.";
    assert_ne!(
        label_glyph('\u{2212}'),
        0,
        "the bundled label face has no glyph for the minus sign U+2212"
    );
    let glyphs: Vec<(u32, char)> = characters.chars().map(|c| (label_glyph(c), c)).collect();
    let decode = |id: u32| {
        glyphs
            .iter()
            .find(|(glyph, _)| *glyph == id)
            .map_or('?', |(_, c)| *c)
    };

    let plot = composed.plots.first().expect("one plot");
    let label_size = brightfield_render::text::LABEL_SIZE;
    // The x tick-label row, found the way the 37-observation tick test finds
    // it: below the plot's bottom edge by more than a y label can reach.
    let x_label_row_y = plot.rect.y + plot.layout.plot_y_end() + 10.0;
    let resources = &composed.scene.encoding().resources;
    let mut painted: Vec<(f64, String)> = resources
        .glyph_runs
        .iter()
        .filter(|run| {
            (run.font_size - label_size).abs() < 0.01
                && run.transform.matrix[0].abs() > 0.5
                && f64::from(run.transform.translation[1]) > x_label_row_y
        })
        .map(|run| {
            let text: String = resources.glyphs[run.glyphs.clone()]
                .iter()
                .map(|g| decode(g.id))
                .collect();
            (f64::from(run.transform.translation[0]), text)
        })
        .collect();
    painted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());

    let labels: Vec<&str> = painted.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        labels,
        [
            "\u{2212}100",
            "\u{2212}10",
            "\u{2212}1",
            "0",
            "1",
            "10",
            "100"
        ],
        "the x-axis band paints the signed decades with zero among them, left \
         to right"
    );

    for (x0, text) in &painted {
        let value: f64 = text
            .replace('\u{2212}', "-")
            .parse()
            .expect("a numeric label");
        let width = brightfield_render::text::measure_width(text, label_size);
        let expected_x0 = plot.rect.x + scale.map_f64(value) - width / 2.0;
        assert!(
            (x0 - expected_x0).abs() < 1.0,
            "the painted {text:?} sits at column {x0}, not at column \
             {expected_x0} — where the scale places {value}"
        );
    }
}

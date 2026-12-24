//! **A hero's time axis stays inside its plot and clear of its title at every
//! window width the layout resolves.**
//!
//! The fixture is a table whose hero counts rows over a `DATE` column, so the
//! hero draws a time axis. The sweep drives the real pane group from a wide
//! window down, eight points at a time, to where the layout stops narrowing
//! the hero, and at each width reads the hero's tick labels and axis title
//! back out of the composed scene: every label lies inside the hero's plot,
//! none meets the title, and no two meet each other. A fixed handful of
//! widths once passed while the property failed between them, which is why
//! this sweeps.
//!
//! No GPU: `MeridianApp::headless` composes the same scene without a painter.

use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::PlotHandle;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement;

use std::path::PathBuf;

/// Four columns: a `DATE` the hero counts over, a region, a reading and a
/// sensor id of one value.
fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/dashboard_baseline.csv")
}

/// The sweep's step, in logical points: small enough to land inside a band
/// of failing widths as narrow as the one a hand sweep once found (48 points).
const SWEEP_STEP: f32 = 8.0;
const SWEEP_START_WIDTH: f32 = 1600.0;
/// A backstop: the sweep stops where the layout floors the hero, well above
/// this.
const SWEEP_MIN_WIDTH: f32 = 100.0;

/// `(x0, y0, x1, y1)` in the composed page's own coordinates.
type Rect4 = (f64, f64, f64, f64);

fn rects_intersect(a: Rect4, b: Rect4) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

fn rect_inside(inner: Rect4, outer: Rect4) -> bool {
    inner.0 >= outer.0 - 0.5
        && inner.2 <= outer.2 + 0.5
        && inner.1 >= outer.1 - 0.5
        && inner.3 <= outer.3 + 0.5
}

/// The fixture's dashboard in the real pane group, the hero shown and the
/// inspector rail shut, kept across the sweep and laid out again at each
/// width.
struct Sweep {
    app: MeridianApp,
    ctx: egui::Context,
}

impl Sweep {
    fn open(size: (f32, f32)) -> Self {
        let path = fixture();
        let chosen = path.to_str().expect("utf-8 fixture path");
        let boot = Boot::data_file(chosen).expect("the fixture opens");
        let mut sweep = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
        };
        sweep.lay_out(size);
        sweep.app.open_queue().ask_verb("show-chart");
        if !sweep.app.rail_is_collapsed(arrangement::INSPECTOR_RAIL) {
            sweep.app.open_queue().ask_verb("toggle-inspector-rail");
        }
        sweep.lay_out(size);
        sweep
    }

    /// Three frames at `size`: a resizable panel reads its size back on the
    /// frame after it was set.
    fn lay_out(&mut self, size: (f32, f32)) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size.0, size.1),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = self.ctx.run_ui(raw.clone(), |ui| self.app.draw(ui));
        }
    }
}

/// The rects the hero's x axis drew in `scene`: its tick labels, horizontal
/// or turned a quarter, and its title when it has one. A run's font size
/// tells the title from a label, and a turned run's rect runs down from its
/// pivot.
fn drawn_x_axis_rects(
    scene: &vello::Scene,
    plot: &PlotHandle,
    ticks: &[brightfield_render::axis::Tick],
    title_text: &str,
    size: f32,
) -> (Vec<Rect4>, Option<Rect4>) {
    let title_size = brightfield_render::text::TITLE_SIZE;
    let title_width = brightfield_render::text::measure_width(title_text, title_size);
    let slack = ticks
        .iter()
        .map(|t| brightfield_render::text::measure_width(&t.label, size))
        .fold(f64::from(size), f64::max);
    let x_lo = plot.rect.x - slack;
    let x_hi = plot.rect.x + plot.rect.width + slack;
    let y_lo = plot.rect.y + plot.layout.plot_y_end() + f64::from(size) / 2.0;
    let y_hi = plot.rect.y + plot.rect.height + slack;

    // Where the axis draws each label's left end: centred on its tick, and moved in so both
    // ends stay inside the plot where the label fits it. A label wider than the plot is not
    // drawn; its place here is where it would stand centred, so a run drawn there is still
    // read as that label and fails below.
    let horiz: Vec<(f64, &str)> = ticks
        .iter()
        .map(|t| {
            let width = brightfield_render::text::measure_width(&t.label, size);
            let centre = if width <= plot.layout.width {
                t.position
                    .clamp(width / 2.0, plot.layout.width - width / 2.0)
            } else {
                t.position
            };
            (plot.rect.x + centre - width / 2.0, t.label.as_str())
        })
        .collect();
    let turned: Vec<(f64, &str)> = ticks
        .iter()
        .map(|t| (plot.rect.x + t.position, t.label.as_str()))
        .collect();

    let mut labels = Vec::new();
    let mut title = None;
    for run in &scene.encoding().resources.glyph_runs {
        let x0 = f64::from(run.transform.translation[0]);
        let y0 = f64::from(run.transform.translation[1]);
        if x0 < x_lo || x0 > x_hi || y0 < y_lo || y0 > y_hi {
            continue;
        }
        if (run.font_size - title_size).abs() < 0.01 {
            title = Some((x0, y0 - f64::from(title_size), x0 + title_width, y0));
            continue;
        }
        let m = run.transform.matrix;
        if m[0].abs() < 1e-3 && m[3].abs() < 1e-3 {
            let label = turned
                .iter()
                .min_by(|a, b| (a.0 - x0).abs().total_cmp(&(b.0 - x0).abs()))
                .expect("at least one tick")
                .1;
            let len = brightfield_render::text::measure_width(label, size);
            labels.push((
                x0 - f64::from(size) / 2.0,
                y0,
                x0 + f64::from(size) / 2.0,
                y0 + len,
            ));
        } else {
            let label = horiz
                .iter()
                .min_by(|a, b| (a.0 - x0).abs().total_cmp(&(b.0 - x0).abs()))
                .expect("at least one tick")
                .1;
            let width = brightfield_render::text::measure_width(label, size);
            labels.push((x0, y0 - f64::from(size), x0 + width, y0));
        }
    }
    (labels, title)
}

/// One width of the sweep: the hero's labels inside its plot, clear of its
/// title and of each other. Returns the hero's width, or `None` once the pane
/// is too small to compose the hero, which ends the sweep.
fn assert_hero_axis_at(sweep: &mut Sweep, height: f32, width: f32) -> Option<f64> {
    sweep.lay_out((width, height));
    let composed = &sweep.app.chart_doc().composed;
    let hero = &composed.plots[0];
    assert_eq!(
        hero.x_column.as_deref(),
        Some("day"),
        "the hero no longer draws the date column, so this sweeps no time axis"
    );
    let hero_width = hero.rect.width;
    if hero_width <= 0.0 {
        return None;
    }
    let scale = hero
        .scales
        .get(brightfield_render::channel::Channel::X)
        .expect("the hero has an x scale");
    let ticks = brightfield_render::axis::compute_ticks(scale, 5);
    assert!(
        ticks.len() >= 2,
        "the hero's axis has {} ticks",
        ticks.len()
    );
    let size = brightfield_render::text::LABEL_SIZE;
    let (labels, title) = drawn_x_axis_rects(&composed.scene, hero, &ticks, "day", size);

    let narrowest = ticks
        .iter()
        .map(|t| brightfield_render::text::measure_width(&t.label, size))
        .fold(f64::MAX, f64::min);
    if narrowest > hero_width {
        assert!(
            labels.is_empty(),
            "the hero ({hero_width} wide) cannot hold its narrowest date, yet drew {} labels",
            labels.len()
        );
        return Some(hero_width);
    }
    assert!(
        !labels.is_empty(),
        "the hero drew no date label at window width {width}"
    );
    let plot: Rect4 = (
        hero.rect.x,
        hero.rect.y,
        hero.rect.x + hero.rect.width,
        hero.rect.y + hero.rect.height,
    );
    for rect in &labels {
        assert!(
            rect_inside(*rect, plot),
            "a date label {rect:?} runs outside the hero {plot:?} at window width {width}"
        );
        if let Some(title) = title {
            assert!(
                !rects_intersect(*rect, title),
                "a date label {rect:?} meets the axis title {title:?} at window width {width}"
            );
        }
    }
    for (i, a) in labels.iter().enumerate() {
        for b in &labels[i + 1..] {
            assert!(
                !rects_intersect(*a, *b),
                "two date labels meet at window width {width}: {a:?} and {b:?}"
            );
        }
    }
    Some(hero_width)
}

/// From a wide window down to where the hero is no longer composed, or the
/// layout stops narrowing it, with the narrowest hero met too narrow for its
/// narrowest date, so the sweep has crossed every width the labels draw at.
#[test]
fn the_heros_time_axis_never_overlaps_or_clips_across_real_window_widths() {
    let (w, h) = Boot::data_file(fixture().to_str().expect("utf-8 fixture path"))
        .expect("the fixture opens")
        .window_size();
    let mut sweep = Sweep::open((w, h));
    assert!(
        assert_hero_axis_at(&mut sweep, h, w).is_some(),
        "the hero was not composed at the window the fixture opens at"
    );

    let mut width = SWEEP_START_WIDTH;
    let mut last: Option<f64> = None;
    let mut narrowest = f64::MAX;
    while width >= SWEEP_MIN_WIDTH {
        let Some(hero_width) = assert_hero_axis_at(&mut sweep, h, width) else {
            break;
        };
        narrowest = narrowest.min(hero_width);
        if last.is_some_and(|prev| (hero_width - prev).abs() < 1e-6) {
            break;
        }
        last = Some(hero_width);
        width -= SWEEP_STEP;
    }
    assert!(
        narrowest < 200.0,
        "the sweep stopped with the hero still {narrowest} points wide, short of \
         the widths where its dates crowd"
    );
}

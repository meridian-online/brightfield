//! **A histogram hero on the generated dashboard carries its own scale
//! switch**, and throwing it re-bins that tile's column in the new space.
//!
//! Every assertion here reads a **laid-out frame**. The control's geometry
//! comes off [`ChartDoc::scale_switches`], which the chart pane writes as it
//! draws, and the tile boxes it is held inside come off
//! [`MeridianApp::composed_plot_rects`] — two surfaces, so a control drawn
//! somewhere the tile is not fails here rather than needing an eye on a
//! screenshot. The words come off the shapes the frame painted.
//!
//! # What is covered and what is not
//!
//! Covered: which tiles offer a switch and which do not, where the control
//! sits, what it says, what a click writes into the canonical spec, what that
//! does to the tile's bins and ticks, and where a brush swept on a log tile
//! lands. Not covered here: the pixels. `tests/dashboard_baseline.rs` is that
//! half, and its housing hero is a point map, so neither baseline carries a
//! scale switch.

use crate::support::harness::housing;
use brightfield_protocol::layout::Flow;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::layout::{PlotAxis, ScaleType};

/// [`housing`] with its coordinate pair removed and `population` placed first so
/// the dashboard promotes `population` to its visible hero histogram.
fn write_no_coord_housing(dir: &std::path::Path, filename: &str) -> std::path::PathBuf {
    let raw = std::fs::read_to_string(housing()).expect("housing csv reads");
    let mut lines = raw.lines();
    let header: Vec<&str> = lines
        .next()
        .expect("header")
        .split(',')
        .map(str::trim)
        .collect();
    let idx = |name: &str| {
        header
            .iter()
            .position(|c| *c == name)
            .unwrap_or_else(|| panic!("missing column {name:?}"))
    };
    let order = [
        idx("population"),
        idx("median_income"),
        idx("house_age"),
        idx("avg_rooms"),
        idx("avg_bedrooms"),
        idx("avg_occupancy"),
        idx("median_house_value"),
    ];
    let mut out = String::new();
    let row_fmt = |cols: &[&str], out: &mut String| {
        for (k, &i) in order.iter().enumerate() {
            if k > 0 {
                out.push(',');
            }
            out.push_str(cols[i].trim());
        }
        out.push('\n');
    };
    row_fmt(&header, &mut out);
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        row_fmt(&cols, &mut out);
    }
    let path = dir.join(filename);
    std::fs::write(&path, out).expect("write hero housing fixture");
    path
}

struct TempHolder(std::path::PathBuf);
impl Drop for TempHolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn no_coord_housing_boot(name: &str) -> (TempHolder, Boot) {
    let dir = scratch_dir(name);
    let path = write_no_coord_housing(&dir, "hero_housing.csv");
    let chosen = path.to_str().expect("utf-8 path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    (TempHolder(dir), boot)
}

/// A boot over [`housing`], as the front door's picker builds it.
fn housing_boot() -> Boot {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}

/// How many frames the pointer is held still before a hover is read back.
///
/// egui's pointer velocity is read off a position history `0.1` seconds wide,
/// and a scripted frame advances the input clock by one predicted step —
/// `1/60` of a second at the default refresh — so six frames is where the
/// arriving jump falls out of that window. Eight, and the stillness is then
/// asserted rather than assumed: this number is a floor the harness clears,
/// not a fact about egui that a comment here would be the only record of.
const STILL_FRAMES: usize = 8;

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click is resolved against the widget id a *previous* frame registered —
/// `tests/navigator_spine.rs`'s harness, over this file's own assertions.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    /// A window over `boot` at the size that boot asks for — the dashboard
    /// baseline's window.
    fn open(boot: Boot) -> Self {
        Self::open_in(boot, Mode::Light)
    }

    /// [`Live::open`] in a named mode. A composed scene is a finished list of
    /// drawing commands with its brushes already resolved, so the mode a page
    /// is inked in is a property of the composition and not of the paint —
    /// which is why the mode-restore assertion needs a window that is dark
    /// from its first frame.
    fn open_in(boot: Boot, mode: Mode) -> Self {
        let size = boot.window_size();
        let ctx = egui::Context::default();
        let mut live = Self {
            app: MeridianApp::headless(boot, mode),
            ctx,
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1)),
        };
        live.settle();
        if live.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            live.app.open_queue().ask_verb("show-chart");
            live.settle();
        }
        live
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    /// Three frames with no events — one more than the layout needs, for the
    /// reason `tests/arrangement.rs` runs three.
    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    /// One more frame with no events, handing back every shape it painted.
    fn shapes(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    /// The frame the pointer has been resting at `pos` for, handing back what
    /// it painted.
    ///
    /// **A tooltip is refused while egui thinks the pointer is moving**, and
    /// what egui calls moving is a velocity read off a position history that
    /// spans `0.1` seconds. A pointer put down somewhere new leaves the jump
    /// it arrived by in that history, so it is "moving" for the whole window
    /// however still it then holds — and a scripted frame advances the input
    /// clock by one predicted step, so the window is frames rather than
    /// milliseconds. `style.interaction.show_tooltips_only_when_still` is what
    /// reads it.
    ///
    /// So the pointer is put at `pos` and then held there, with no events, for
    /// [`STILL_FRAMES`] — and the stillness egui itself would test is asserted
    /// before the frame below is read, rather than a frame count being trusted
    /// to be enough. Held too few and the readback says *the control painted
    /// no hover text*, which is what a control that never drew one says too.
    fn hover_shapes(&mut self, pos: egui::Pos2) -> Vec<egui::epaint::ClippedShape> {
        // The delay is zeroed HERE and not at construction. The window
        // installs the design system's whole `Style` on its first draw —
        // `meridian_egui`'s `set_style_of` replaces the struct rather than
        // editing it — so a delay set before that frame is already gone when
        // the first pointer comes to rest.
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            self.ctx
                .style_mut_of(theme, |style| style.interaction.tooltip_delay = 0.0);
        }
        self.run(vec![vec![egui::Event::PointerMoved(pos)]]);
        self.run(vec![Vec::new(); STILL_FRAMES]);
        assert!(
            self.ctx.input(|i| i.pointer.is_still()),
            "the pointer is still moving by egui's own reading after \
             {STILL_FRAMES} frames at rest on {pos:?}, so a tooltip would be \
             refused for the pointer rather than for the control"
        );
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    fn doc(&self) -> &ChartDoc {
        self.app.chart_doc()
    }

    /// The switch the tile for `column` drew, panicking with the list of what
    /// was drawn instead — a dropped control fails with a sentence.
    fn switch(&self, column: &str) -> brightfield_shell::app::ScaleSwitchDrawn {
        let drawn = self.doc().scale_switches.clone();
        drawn
            .iter()
            .find(|s| s.column == column)
            .cloned()
            .unwrap_or_else(|| {
                let names: Vec<&str> = drawn.iter().map(|s| s.column.as_str()).collect();
                panic!("no scale switch for {column:?}; the page drew {names:?}")
            })
    }

    /// Press and release the primary button over `pos`, as three frames: egui
    /// resolves a click against the widget id the previous frame registered,
    /// and the canvas reads its own press edge across frames.
    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![egui::Event::PointerMoved(pos), button(false)],
            Vec::new(),
            Vec::new(),
        ]);
    }
}

impl Live {
    /// A point `fraction` of the way across plot `plot`'s box, at its middle
    /// height — clear of the switch at its head, which sits in the top corner.
    ///
    /// Read off [`MeridianApp::composed_plot_rects`], which resolves the two
    /// origins the page is painted at, so a tile in the scrolled column is
    /// aimed at where it is on screen.
    fn at(&self, plot: usize, fraction: f32) -> egui::Pos2 {
        let rect = self.app.composed_plot_rects()[plot];
        egui::pos2(rect.left() + rect.width() * fraction, rect.center().y)
    }

    /// Sweep a brush across plot `plot`, from one fraction of its width to
    /// another, and release — the press, the move and the release are each a
    /// frame, because the canvas reads its own press edge across frames.
    fn brush(&mut self, plot: usize, from: f32, to: f32) {
        let start = self.at(plot, from);
        let end = self.at(plot, to);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerMoved(start), button(start, true)],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerMoved(end), button(end, false)],
            Vec::new(),
            Vec::new(),
        ]);
    }

    /// Throw `column`'s switch to `kind` and let the page settle.
    fn switch_to(&mut self, column: &str, kind: ScaleType) {
        let at = self
            .switch(column)
            .states
            .iter()
            .find(|(state, _)| *state == kind)
            .unwrap_or_else(|| panic!("{column}'s switch offers no {kind:?}"))
            .1
            .center();
        self.click(at);
    }
}

/// Every text the frame painted, with its box and the font its first section
/// was set in — `tests/navigator_spine.rs`'s reader, so a label drawn in the
/// wrong face is a fact this file can state.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect, egui::FontId)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect, egui::FontId)>) {
        match shape {
            egui::Shape::Text(text) => {
                let font = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.font_id.clone())
                    .unwrap_or_else(egui::FontId::default);
                out.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                    font,
                ));
            }
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

// ---------------------------------------------------------------------------
// AC3 — the control is on every histogram tile, in its own box, and says so.
// ---------------------------------------------------------------------------

/// **A switch only on a histogram that is drawn**, inside the box it occupies.
///
/// The generated dashboard composes its hero alone, so the hero is the one
/// tile a switch can stand on. Over the housing file the hero is the
/// coordinate pair's point map, which takes no switch; with the pair removed
/// the hero is `population`'s histogram, which takes one, inside its own box.
#[test]
fn only_a_histogram_hero_carries_a_scale_switch_inside_its_own_box() {
    let mut live = Live::open(housing_boot());
    live.settle();
    let hero = live
        .doc()
        .tile_columns()
        .first()
        .expect("the dashboard named a first tile")
        .clone();
    assert_eq!(
        hero.tile.as_deref(),
        Some("point-map"),
        "the hero on this fixture is the coordinate pair's point map"
    );
    assert!(
        live.doc().scale_switches.is_empty(),
        "a tile no surface draws carried a switch: {:?}",
        live.doc().scale_switches
    );

    let (_hold, boot) = no_coord_housing_boot("every-tile-hero");
    let mut hero = Live::open(boot);
    hero.settle();
    assert_eq!(hero.doc().scale_switches.len(), 1);
    let sw = &hero.doc().scale_switches[0];
    assert_eq!(sw.column, "population");
    assert_eq!(sw.plot, 0);
    assert!(hero.app.composed_plot_rects()[0].contains_rect(sw.rect));
    for (state, seg) in &sw.states {
        assert!(
            sw.rect.contains_rect(*seg),
            "{}'s {state:?} segment escapes the control's own box",
            sw.column
        );
    }
}

/// Three states, named as the spec names them, drawn in the chart-label face
/// — one step below UI body, which is the small face a tile's own ink is set
/// in.
#[test]
fn the_switch_offers_linear_log_and_symlog_in_the_small_face() {
    let (_hold, boot) = no_coord_housing_boot("small-face");
    let mut live = Live::open(boot);
    live.settle();

    for switch in &live.doc().scale_switches {
        let offered: Vec<ScaleType> = switch.states.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            offered,
            vec![ScaleType::Linear, ScaleType::Log, ScaleType::Symlog],
            "{} offers the three continuous transforms in order",
            switch.column
        );
    }

    let shapes = live.shapes();
    let painted = texts(&shapes);
    let population = live.switch("population");
    for (state, seg) in &population.states {
        let word = state.wire_name();
        let found = painted
            .iter()
            .find(|(text, rect, _)| text == word && seg.contains_rect(*rect))
            .unwrap_or_else(|| {
                panic!("the frame painted no {word:?} inside population's {word} segment")
            });
        assert!(
            (found.2.size - meridian_design::typography::CHART_LABEL_SIZE).abs() < f32::EPSILON,
            "{word} is set at {} and not the chart-label size",
            found.2.size
        );
    }
}

/// The control names the tile it acts on, in its hover text, and resting the
/// pointer on it paints that text.
#[test]
fn the_switch_names_its_own_column_in_its_hover_text() {
    let (_hold, boot) = no_coord_housing_boot("hover-text");
    let mut hero = Live::open(boot);
    hero.settle();
    assert_eq!(hero.switch("population").hover, "scale: population");
    let at = hero.switch("population").rect.center();
    let shapes = hero.hover_shapes(at);
    let painted: Vec<String> = texts(&shapes).into_iter().map(|(t, _, _)| t).collect();
    assert!(
        painted.iter().any(|t| t == "scale: population"),
        "resting on population's switch painted no hover text; it painted {painted:?}"
    );
}

/// **An authored spec draws no switch even when it draws a binned histogram.**
///
/// The fixture is `examples/rect-bin-count.yaml` — one `rectY` over a binned
/// column, the same device a generated tile emits — so the assertion is about
/// where the offer comes from rather than about a page with no binned axis to
/// offer it on. The switch is the generated dashboard's: it exists because a
/// generated
/// tile has no author standing by to rewrite its spec, and a spec somebody
/// wrote has one. A build that decided switchability from the marks on the
/// page rather than from the generator's tile list draws one here and fails.
#[test]
fn an_authored_binned_histogram_draws_no_scale_switch() {
    let spec = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/rect-bin-count.yaml");
    let spec = spec.to_str().expect("utf-8 example path");
    let boot = Boot::open(spec, Flow::Vertical, None).expect("the example opens");
    let mut live = Live::open(boot);
    live.settle();
    assert!(
        live.doc().tile_columns().is_empty(),
        "an authored spec names no tiles"
    );
    assert!(
        live.doc()
            .composed
            .plots
            .iter()
            .any(|p| p.marks.contains(&brightfield_spec::vocab::MarkKind::RectY)),
        "the fixture draws no binned rect, so there is no offer to withhold"
    );
    assert!(
        live.doc().scale_switches.is_empty(),
        "it drew {:?}",
        live.doc().scale_switches
    );
}

// ---------------------------------------------------------------------------
// What the tiles actually drew — read off the live session, not off a second
// derivation of the same arithmetic.
// ---------------------------------------------------------------------------

/// One mark's bins, as `(bin start, count)` pairs in the order the engine
/// returned them.
///
/// This is what "the picture" means for a binned mark: the rows the session
/// returns after the composition has run, so a bin count read here is the
/// number of bars the tile has to draw. Counting anything the composer wrote
/// down would be asking the code under test to confirm its own intention.
fn mark_bins(doc: &mut ChartDoc, mark: usize, column: &str) -> Vec<(f64, f64)> {
    use arrow::array::Float64Array;
    use arrow::compute::cast;
    use arrow::datatypes::DataType;
    let batches = doc
        .live_coordinator()
        .expect("a live document")
        .chart_rows(mark)
        .expect("the mark queries");
    let mut out = Vec::new();
    for batch in &batches {
        let (Ok(bin), Ok(count)) = (
            batch.schema().index_of(column),
            batch.schema().index_of("__bf_count"),
        ) else {
            continue;
        };
        let bins = cast(batch.column(bin), &DataType::Float64).expect("numeric bins");
        let counts = cast(batch.column(count), &DataType::Float64).expect("numeric counts");
        let bins = bins
            .as_any()
            .downcast_ref::<Float64Array>()
            .expect("f64 bins");
        let counts = counts
            .as_any()
            .downcast_ref::<Float64Array>()
            .expect("f64 counts");
        for i in 0..bins.len() {
            out.push((bins.value(i), counts.value(i)));
        }
    }
    out
}

/// Which flat mark indices bin `column`, in index order.
///
/// A histogram tile emits two marks over one column — the unfiltered ghost and
/// the layer the selection narrows — so this answers with both, and the pair
/// is what makes "the filtered layer moved and the ghost did not" a thing a
/// test can say. Panics naming every mark's schema when none binds the column,
/// so a renamed bin output fails with a list rather than with an empty vector
/// that reads like a passing zero.
fn marks_binning(doc: &mut ChartDoc, column: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut schemas = Vec::new();
    for mark in 0..64 {
        let Some(coordinator) = doc.live_coordinator() else {
            break;
        };
        let Ok(batches) = coordinator.chart_rows(mark) else {
            break;
        };
        let Some(batch) = batches.first() else {
            continue;
        };
        let names: Vec<String> = batch
            .schema()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect();
        if names.iter().any(|n| n == column) && names.iter().any(|n| n == "__bf_count") {
            found.push(mark);
        }
        schemas.push(format!("{mark}: {names:?}"));
    }
    assert!(
        !found.is_empty(),
        "no mark binned {column:?} into counted bins; the marks read {schemas:?}"
    );
    found
}

/// The x-axis tick labels the plot's own scale produces, at the density the
/// axis renderer asks for.
fn x_tick_labels(doc: &ChartDoc, plot: usize) -> Vec<String> {
    let scale = doc.composed.plots[plot]
        .scales
        .get(brightfield_render::channel::Channel::X)
        .expect("the plot has an x scale")
        .clone();
    brightfield_render::axis::compute_ticks(&scale, 10)
        .into_iter()
        .map(|t| t.label)
        .collect()
}

// ---------------------------------------------------------------------------
// AC4 — a click rewrites one key, and the page re-queries around it.
// ---------------------------------------------------------------------------

/// Clicking `log` on `population` writes `xScale: log` into that plot's node
/// in the canonical spec and **changes nothing else in it**.
///
/// Held by walking every plot node in the spec before and after and comparing
/// them: the items of all ten, and the attribute maps of the nine the click
/// did not name. An edit that wrote to the focused plot *and* somewhere else —
/// or to the wrong plot — fails on a named path rather than on a byte count.
#[test]
fn a_click_writes_one_key_into_the_canonical_spec() {
    use brightfield_spec::layout::collect_plot_nodes;

    let (_hold, boot) = no_coord_housing_boot("canonical-spec");
    let mut live = Live::open(boot);
    live.settle();
    let before = live
        .doc()
        .live_dashboard()
        .expect("a live session")
        .spec()
        .clone();

    let switch = live.switch("population");
    let log = switch
        .states
        .iter()
        .find(|(state, _)| *state == ScaleType::Log)
        .expect("the switch offers log")
        .1;
    live.click(log.center());

    let after = live
        .doc()
        .live_dashboard()
        .expect("a live session")
        .spec()
        .clone();
    let was = collect_plot_nodes(&before);
    let now = collect_plot_nodes(&after);
    assert_eq!(
        was.len(),
        now.len(),
        "the edit is count-stable: {} plots before, {} after",
        was.len(),
        now.len()
    );

    let target = &live.doc().composed.plots[switch.plot].path;
    let mut touched = Vec::new();
    for ((path_a, plot_a), (path_b, plot_b)) in was.iter().zip(now.iter()) {
        assert_eq!(path_a, path_b, "the plot order moved");
        assert_eq!(plot_a.items, plot_b.items, "{path_a}'s marks moved");
        if plot_a.attributes == plot_b.attributes {
            continue;
        }
        touched.push(path_a.clone());
        assert_eq!(
            path_a, target,
            "the edit landed on {path_a} and not on the tile that was clicked"
        );
        assert_eq!(
            plot_b.attributes.len(),
            plot_a.attributes.len() + 1,
            "one attribute added and nothing else: {:?} -> {:?}",
            plot_a.attributes,
            plot_b.attributes
        );
        assert_eq!(
            plot_b.attributes.get("xScale"),
            Some(&brightfield_spec::ast::SpecValue::String("log".to_string()))
        );
    }
    assert_eq!(
        touched,
        vec![target.clone()],
        "exactly one plot node changed"
    );
}

/// The tile re-queries: its bins are cut in log space, more of them are
/// occupied than the linear cut left, its x axis is ticked in decades, and
/// the page keeps its size.
///
/// The bin count is read off the **session**, one row per occupied bin, so it
/// is the number of bars the tile has to draw rather than a number the
/// composer wrote down.
#[test]
fn the_log_tile_re_bins_and_the_page_stands_still() {
    let (_hold, boot) = no_coord_housing_boot("re-bins");
    let mut live = Live::open(boot);
    live.settle();

    let switch = live.switch("population");
    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    let linear_bins = mark_bins(live.app.chart_doc_mut(), marks[0], "population");
    let page_before = (live.doc().composed.width, live.doc().composed.height);
    assert!(
        matches!(
            live.doc().composed.plots[switch.plot]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Linear { .. })
        ),
        "population starts linear"
    );

    let log = switch
        .states
        .iter()
        .find(|(state, _)| *state == ScaleType::Log)
        .expect("the switch offers log")
        .1;
    live.click(log.center());

    // The picture is now a log picture, and the switch says so.
    assert!(
        matches!(
            live.doc().composed.plots[switch.plot]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Log { .. })
        ),
        "population's x scale after the click: {:?}",
        live.doc().composed.plots[switch.plot]
            .scales
            .get(brightfield_render::channel::Channel::X)
    );
    assert_eq!(live.switch("population").active, ScaleType::Log);

    // Ticked in decades: each label is ten times the last, which `nice_step`'s
    // 1/2/5 decimal ladder cannot produce.
    let labels = x_tick_labels(live.doc(), switch.plot);
    let values: Vec<f64> = labels
        .iter()
        .filter_map(|l| l.replace(',', "").parse::<f64>().ok())
        .collect();
    assert!(
        values.len() >= 3,
        "a log axis over population is ticked at least three times; it drew {labels:?}"
    );
    for pair in values.windows(2) {
        let ratio = pair[1] / pair[0];
        assert!(
            (ratio - 10.0).abs() < 0.01,
            "the ticks step by {ratio} and not by a decade: {labels:?}"
        );
    }

    // More bins carry rows than the linear cut left — the whole point of the
    // switch on a long-tailed column.
    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    let log_bins = mark_bins(live.app.chart_doc_mut(), marks[0], "population");
    assert!(
        log_bins.len() > linear_bins.len(),
        "log occupies {} bins and linear occupied {}",
        log_bins.len(),
        linear_bins.len()
    );
    let total = |bins: &[(f64, f64)]| bins.iter().map(|(_, c)| *c).sum::<f64>();
    assert!(
        (total(&log_bins) - total(&linear_bins)).abs() < f64::EPSILON,
        "the same rows are drawn either way: {} against {}",
        total(&log_bins),
        total(&linear_bins)
    );

    // And the page was not re-laid out.
    assert_eq!(
        (live.doc().composed.width, live.doc().composed.height),
        page_before,
        "the page was re-laid out"
    );
}

/// **A press that lands on the control is not a press on the canvas.**
///
/// The canvas selects a tile on its press edge, and it reads the pointer out
/// of the context rather than through an `egui::Response`, so egui's own
/// paint-order precedence, which does suppress the widget under a widget,
/// does not reach it. Without the gate in `drive_gestures` a click on `log`
/// also selected the tile under the control, so throwing the switch changed
/// what the inspector was describing.
///
/// Nothing is selected first, and the tile under the control is the one a
/// press on the canvas there would select, so a missing gate shows as a
/// selected column.
#[test]
fn a_press_on_the_switch_is_not_a_press_on_the_canvas() {
    let (_hold, boot) = no_coord_housing_boot("not-canvas");
    let mut live = Live::open(boot);
    live.settle();
    assert_eq!(live.doc().selected_column().map(|c| c.column.clone()), None);

    let switch = live.switch("population");
    live.click(switch.states[1].1.center());
    assert_eq!(
        live.switch("population").active,
        ScaleType::Log,
        "the press did not reach the switch, so the gate below is measured against nothing"
    );
    assert_eq!(
        live.doc().selected_column().map(|c| c.column.clone()),
        None,
        "the press on population's switch selected the tile under it"
    );
    assert!(
        live.doc().selection_sql().is_none(),
        "the press on the switch committed {:?}",
        live.doc().selection_sql()
    );
}

// ---------------------------------------------------------------------------
// Symlog — the switch's own drawn record after a throw to the third state.
// ---------------------------------------------------------------------------

/// A click on `population`'s `symlog` segment reads back `Symlog` on the
/// switch's own drawn record — the state
/// `a_click_writes_one_key_into_the_canonical_spec`, above, holds for `log`.
///
/// `active` is set from `composed_scale_type`
/// (`crates/brightfield-shell/src/chart_item.rs`), so a build whose symlog arm
/// read back `ScaleType::Linear` would still draw a symlog picture behind a
/// switch that disagrees with it — this readback is where that disagreement
/// shows up rather than in the pixels.
#[test]
fn a_click_to_symlog_reads_symlog_on_the_switchs_own_record() {
    let (_hold, boot) = no_coord_housing_boot("symlog-record");
    let mut live = Live::open(boot);
    live.settle();
    assert_eq!(
        live.switch("population").active,
        ScaleType::Linear,
        "population starts linear"
    );

    live.switch_to("population", ScaleType::Symlog);

    assert!(
        matches!(
            live.doc().composed.plots[live.switch("population").plot]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Symlog { .. })
        ),
        "population's x scale after the click: {:?}",
        live.doc().composed.plots[live.switch("population").plot]
            .scales
            .get(brightfield_render::channel::Channel::X)
    );
    assert_eq!(
        live.switch("population").active,
        ScaleType::Symlog,
        "the switch's drawn record after a throw to symlog: {:?}",
        live.switch("population")
    );
}

// ---------------------------------------------------------------------------
// AC5 — a brush elsewhere narrows the log tile without moving its scale.
// ---------------------------------------------------------------------------

/// **A brush swept across the log tile selects the rows under the pointer**:
/// the two ends the session records are the log inverse of the two pointer
/// positions.
///
/// A sweep on this tile is inverted through its displayed scale, so the rows
/// the grid lists are the rows whose `population` lies between the two ends.
/// If the log arm of that inversion interpolated linearly instead, the sweep
/// over the tile's lower decades would record ends in the thousands and the
/// grid would list rows that are nowhere under the pointer — with the brush
/// rectangle still painted in the right place, because the paint never
/// inverts.
///
/// The ends are read off the clause the live session holds, and the oracle is
/// written out here rather than borrowed from `Scale`: each recorded end is
/// taken back to a pixel by the log transform itself, `ln v` placed between
/// `ln min` and `ln max` on the tile's own range, and must land where the
/// pointer went down and came up. The sweep is placed on the scale's range
/// rather than on the tile's box, so both ends sit on the plotted area and
/// not on the axis margin.
#[test]
fn a_brush_on_the_log_tile_records_the_log_inverse_of_the_pointer() {
    use brightfield_engine::SqlPredicate;
    use brightfield_render::channel::Channel;
    use brightfield_render::scale::Scale;
    use brightfield_sql::ir::ScalarValue;

    let (_hold, boot) = no_coord_housing_boot("log-inverse");
    let mut live = Live::open(boot);
    live.settle();
    live.switch_to("population", ScaleType::Log);
    assert_eq!(live.switch("population").active, ScaleType::Log);
    let population = live.switch("population").plot;

    let Some(&Scale::Log {
        domain_min,
        domain_max,
        range_start,
        range_end,
    }) = live.doc().composed.plots[population].scales.get(Channel::X)
    else {
        panic!(
            "population's tile draws against {:?}, not a log scale",
            live.doc().composed.plots[population].scales.get(Channel::X)
        );
    };
    assert!(
        domain_min > 0.0 && domain_max / domain_min > 100.0,
        "population's log domain [{domain_min}, {domain_max}] must span more \
         than two decades, or a linear inversion lands too near the log one \
         to tell apart"
    );

    // A quarter and two thirds of the way along the scale's own range.
    let rect = live.app.composed_plot_rects()[population];
    let fraction_of_box = |along: f64| {
        let px = range_start + along * (range_end - range_start);
        (px / f64::from(rect.width())) as f32
    };
    let (from, to) = (fraction_of_box(0.25), fraction_of_box(0.67));
    let pressed = f64::from(live.at(population, from).x - rect.left());
    let released = f64::from(live.at(population, to).x - rect.left());
    live.brush(population, from, to);
    assert_eq!(
        live.app.composed_plot_rects()[population],
        rect,
        "the sweep moved population's tile, so the two pointer positions no \
         longer name the pixels the brush was inverted from"
    );

    let doc = live.app.chart_doc_mut();
    let session = doc
        .live_coordinator()
        .expect("the opened file has a live session")
        .session();
    let held: Vec<&SqlPredicate> = session
        .current_selections()
        .values()
        .flatten()
        .map(|(_, predicate)| predicate)
        .collect();
    let (lo, hi) = match held.as_slice() {
        [SqlPredicate::Interval {
            column,
            lo: ScalarValue::Float(lo),
            hi: ScalarValue::Float(hi),
            ..
        }] if column.contains("population") => (*lo, *hi),
        other => panic!("the sweep on population's tile committed {other:?}"),
    };

    // Each end, taken back to a pixel by the log transform written out.
    let (ln_min, ln_max) = (domain_min.ln(), domain_max.ln());
    let pixel_of =
        |v: f64| range_start + (v.ln() - ln_min) / (ln_max - ln_min) * (range_end - range_start);
    // Each bound is cut outward to the digits a pixel tells apart, so `lo` may
    // sit up to a pixel below the pointer and `hi` up to a pixel above it, and
    // neither inside it.
    for (end, value, pointer, outward) in [("lo", lo, pressed, -1.0), ("hi", hi, released, 1.0)] {
        let out = (pixel_of(value) - pointer) * outward;
        assert!(
            (-0.05..1.0).contains(&out),
            "the brush's {end} end records population {value}, which the log \
             scale over [{domain_min}, {domain_max}] places at pixel {}; the \
             pointer was at pixel {pointer}",
            pixel_of(value)
        );
    }
}

// ---------------------------------------------------------------------------
// What the recompose carries across the rebuild: the base the sources were
// resolved against, and the mode the page is inked in.
// ---------------------------------------------------------------------------

/// **A file opened by a relative path keeps its picture when a switch is
/// thrown**, because the rebuild resolves its `file:` source against the base
/// the first load used and not against the generated spec's scratch directory.
///
/// The same read as `the_log_tile_re_bins_and_the_page_stands_still`, over
/// a window opened the other way. Absolutely spelled, the two are the same
/// document; relatively spelled, the rebuild used to ask DuckDB for the
/// relative path underneath `$TMPDIR/brightfield-generated-<pid>/<hash>/`,
/// which is not where the file is — so the page that came back was the
/// engine's refusal to query it, with the chart gone. The fault is asserted
/// FIRST and by its words, because that is what the reader was left looking
/// at; the bins and the ticks after it say the picture that replaced it is the
/// log picture rather than merely not-a-fault.
#[test]
fn a_file_opened_by_a_relative_path_keeps_its_picture_through_a_switch() {
    let dir = target_scratch_dir("hero-relative");
    let path = write_no_coord_housing(&dir, "relative_hero.csv");
    let relative = spelled_from_the_working_directory(&path);
    assert!(
        relative.is_relative(),
        "{} is not a relative spelling",
        relative.display()
    );
    let boot = Boot::data_file(relative.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", relative.display()));
    let mut live = Live::open(boot);
    live.settle();

    let switch = live.switch("population");
    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    let linear_bins = mark_bins(live.app.chart_doc_mut(), marks[0], "population");

    live.switch_to("population", ScaleType::Log);

    assert_eq!(
        live.doc().chart_fault(),
        None,
        "the switch left a fault where the chart was"
    );
    assert!(
        matches!(
            live.doc().composed.plots[switch.plot]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Log { .. })
        ),
        "population's x scale after the click: {:?}",
        live.doc().composed.plots[switch.plot]
            .scales
            .get(brightfield_render::channel::Channel::X)
    );
    assert_eq!(live.switch("population").active, ScaleType::Log);

    // It re-queried, and it re-queried the same file: the rows are cut in log
    // space and they are all still there.
    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    let log_bins = mark_bins(live.app.chart_doc_mut(), marks[0], "population");
    assert!(
        log_bins.len() > linear_bins.len(),
        "log occupies {} bins and linear occupied {}",
        log_bins.len(),
        linear_bins.len()
    );
    let total = |bins: &[(f64, f64)]| bins.iter().map(|(_, c)| *c).sum::<f64>();
    assert!(
        (total(&log_bins) - total(&linear_bins)).abs() < f64::EPSILON,
        "the same rows are drawn either way: {} against {}",
        total(&log_bins),
        total(&linear_bins)
    );

    // Ticked in decades, as the absolutely-opened window is.
    let labels = x_tick_labels(live.doc(), switch.plot);
    let values: Vec<f64> = labels
        .iter()
        .filter_map(|l| l.replace(',', "").parse::<f64>().ok())
        .collect();
    assert!(
        values.len() >= 3,
        "a log axis over population is ticked at least three times; it drew {labels:?}"
    );
    for pair in values.windows(2) {
        let ratio = pair[1] / pair[0];
        assert!(
            (ratio - 10.0).abs() < 0.01,
            "the ticks step by {ratio} and not by a decade: {labels:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_switch_thrown_in_the_dark_leaves_the_page_in_the_dark() {
    let (_hold, boot) = no_coord_housing_boot("dark-mode");
    let mut live = Live::open_in(boot, Mode::Dark);
    live.settle();
    assert_eq!(
        live.doc().composed.mode,
        Mode::Dark,
        "a dark window has to open on a page inked in dark, or this test is asserting nothing"
    );

    let switch = live.switch("population");
    let doc = live.app.chart_doc_mut();
    assert!(
        doc.set_plot_scale(switch.plot, PlotAxis::X, ScaleType::Log),
        "the switch was refused, so nothing was recomposed"
    );
    assert_eq!(
        doc.composed.mode,
        Mode::Dark,
        "the page came back inked in the other mode: a reader in the dark throws a switch and the chart is repainted in light"
    );
}

/// A directory of this test's own under the system temp dir, unique per run so
/// two binaries of one suite cannot collide in it.
fn scratch_dir(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!(
        "bf-tile-scale-switch-{name}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
    dir
}

/// **An authored spec's relative source stays relative to the spec** when a
/// switch is thrown under it.
///
/// The other half of the base, and the half the generated dashboard cannot
/// exercise: a spec named on the command line resolves its `file:` sources
/// against its own directory, so the rebuild has to resolve them there too. A
/// build that answered the previous test by resolving every document's sources
/// against the working directory would pass it and break this one, which is
/// why both are here.
///
/// Thrown through the document because an authored histogram draws no control
/// — `an_authored_binned_histogram_draws_no_scale_switch` is the test that
/// says so — and `set_plot_scale` is the same entry point the control calls.
#[test]
fn an_authored_spec_keeps_a_source_relative_to_itself_through_a_switch() {
    let dir = scratch_dir("authored-relative-source");
    std::fs::write(
        dir.join("readings.csv"),
        "v\n1\n2\n5\n9\n20\n40\n90\n200\n400\n900\n",
    )
    .expect("the fixture writes");
    let spec = dir.join("readings.yaml");
    std::fs::write(
        &spec,
        "data:\n  rows:\n    file: readings.csv\nplot:\n  - mark: rectY\n    \
         data: { from: rows }\n    x: { bin: v }\n    y: { count: }\n    \
         fill: steelblue\nwidth: 640\nheight: 400\n",
    )
    .expect("the spec writes");

    let boot = Boot::open(
        spec.to_str().expect("utf-8 temp path"),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", spec.display()));
    let mut live = Live::open(boot);
    live.settle();

    let doc = live.app.chart_doc_mut();
    let thrown = doc.set_plot_scale(0, PlotAxis::X, ScaleType::Log);
    // The fault first: a rebuild that could not find the source refuses, and
    // its words are the ones that say where it looked.
    assert_eq!(
        doc.chart_fault(),
        None,
        "the rebuild looked for the source somewhere other than beside the spec"
    );
    assert!(thrown, "the switch was refused, so nothing was recomposed");
    assert!(
        matches!(
            doc.composed.plots[0]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Log { .. })
        ),
        "the plot's x scale after the switch: {:?}",
        doc.composed.plots[0]
            .scales
            .get(brightfield_render::channel::Channel::X)
    );
}

/// `path`, spelled **relative to the process's working directory** by climbing
/// out of it with `..` as far as the two share a prefix and no further.
///
/// Reads `std::env::current_dir` without calling `std::env::set_current_dir`
/// because working directory state is process-wide across concurrent threads.
/// Both sides are canonicalized first so a symlinked temp root spells one path
/// rather than two.
fn spelled_from_the_working_directory(path: &std::path::Path) -> std::path::PathBuf {
    let cwd = std::fs::canonicalize(std::env::current_dir().expect("a working directory"))
        .expect("the working directory canonicalizes");
    let target = std::fs::canonicalize(path)
        .unwrap_or_else(|e| panic!("{} canonicalizes: {e}", path.display()));
    let shared = cwd
        .components()
        .zip(target.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = std::path::PathBuf::new();
    for _ in cwd.components().skip(shared) {
        out.push("..");
    }
    for part in target.components().skip(shared) {
        out.push(part);
    }
    out
}

/// A directory of this test's own under cargo's per-target scratch directory
/// — beside the working directory's tree rather than under the system temp
/// root, so its relative spelling climbs a couple of levels and not to `/`.
fn target_scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("tile-scale-switch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory for the fixture");
    dir
}

/// **The base survives a second throw.** An authored spec opened by a
/// relative path, its source named relative to the spec, is thrown linear to
/// log and then log to symlog, and the tile is still drawn after the second.
///
/// The one-throw tests above cannot see a rebuild that drops the base: the
/// first throw reads the base off the dashboard the boot loaded, and only the
/// dashboard the first throw BUILT carries whatever the rebuild stored. So a
/// `LiveDashboard::load` that stored no base answered every test that throws
/// once and handed the second throw a source resolved against the working
/// directory, where there is no such file — the reader got the engine's
/// refusal back where the tile was, one throw later than anything looked.
///
/// Opened from a working directory that is not the spec's, by a spelling
/// relative to it, which is how a reader types a path at a terminal; the
/// source's own name is asserted absent from that directory first, so a
/// rebuild that lost the base cannot find a file of the same name by luck.
#[test]
fn an_authored_spec_keeps_its_source_through_a_second_switch() {
    const SOURCE: &str = "second-throw-readings.csv";
    let dir = target_scratch_dir("authored-second-throw");
    std::fs::write(
        dir.join(SOURCE),
        "v\n1\n2\n5\n9\n20\n40\n90\n200\n400\n900\n",
    )
    .expect("the fixture writes");
    let spec = dir.join("second-throw.yaml");
    std::fs::write(
        &spec,
        format!(
            "data:\n  rows:\n    file: {SOURCE}\nplot:\n  - mark: rectY\n    \
             data: {{ from: rows }}\n    x: {{ bin: v }}\n    y: {{ count: }}\n    \
             fill: steelblue\nwidth: 640\nheight: 400\n"
        ),
    )
    .expect("the spec writes");

    let relative = spelled_from_the_working_directory(&spec);
    assert!(
        relative.is_relative() && relative.parent() != Some(std::path::Path::new("")),
        "{} is not a relative spelling from another directory, so this is the \
         absolute test again",
        relative.display()
    );
    assert!(
        !std::path::Path::new(SOURCE).exists(),
        "{SOURCE} sits in the working directory, so a rebuild that lost the \
         spec's base would still find it and this test could not fail"
    );

    let boot = Boot::open(
        relative.to_str().expect("utf-8 scratch path"),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", relative.display()));
    let mut live = Live::open(boot);
    live.settle();

    let doc = live.app.chart_doc_mut();
    let marks = marks_binning(doc, "v");
    let rows: f64 = mark_bins(doc, marks[0], "v").iter().map(|(_, c)| c).sum();
    for (throw, kind) in [(1, ScaleType::Log), (2, ScaleType::Symlog)] {
        let thrown = doc.set_plot_scale(0, PlotAxis::X, kind);
        // The fault first and by its words, as the one-throw test reads it:
        // it is what the reader was left looking at.
        assert_eq!(
            doc.chart_fault(),
            None,
            "throw {throw}, to {kind:?}: the rebuild looked for the source \
             somewhere other than beside the spec"
        );
        assert!(thrown, "throw {throw}, to {kind:?}, was refused");
    }
    assert!(
        matches!(
            doc.composed.plots[0]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Symlog { .. })
        ),
        "the plot's x scale after the second switch: {:?}",
        doc.composed.plots[0]
            .scales
            .get(brightfield_render::channel::Channel::X)
    );
    // Drawn, and drawn from the same file: every row is still in a bin.
    let marks = marks_binning(doc, "v");
    let after: f64 = mark_bins(doc, marks[0], "v").iter().map(|(_, c)| c).sum();
    assert!(
        rows > 0.0 && (after - rows).abs() < f64::EPSILON,
        "the tile bins {after} rows after the second switch and {rows} before it"
    );
}

// ---------------------------------------------------------------------------
// One scale switch on the pane header in columns view, replacing per-tile switches
// ---------------------------------------------------------------------------

/// **A log histogram narrowed from another plot keeps its own bins.** An
/// authored page of two plots: `population` binned on a log axis, drawn as
/// the unfiltered layer behind the layer `$sel` narrows, beside a
/// `median_income` histogram whose `intervalX` brush publishes `$sel`.
///
/// After a brush on `median_income`, the unfiltered layer's bins are what
/// they were, the filtered layer holds fewer rows, and the bins it still
/// holds stand on edges of the log cut
/// (`a_brush_on_another_plot_narrows_a_log_histogram_on_its_own_bins`). A build that re-cut the log plot
/// on the filtered rows would pass a test that only counted, and fails the
/// edge check. The axis's ticks stay where they were too.
#[test]
fn a_brush_on_another_plot_narrows_a_log_histogram_on_its_own_bins() {
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::SqlPredicate;
    use brightfield_spec::analysis::ComponentPath;
    use brightfield_sql::ir::ScalarValue;

    let dir = scratch_dir("log-ghost");
    let spec = dir.join("log_ghost.yaml");
    std::fs::write(
        &spec,
        format!(
            "params:\n  sel: {{ select: crossfilter }}\n\
             data:\n  housing:\n    file: \"{data}\"\n\
             hconcat:\n\
             \x20 - plot:\n\
             \x20     - mark: rectY\n\
             \x20       data: {{ from: housing }}\n\
             \x20       x: {{ bin: population }}\n\
             \x20       y: {{ count: }}\n\
             \x20       fill: \"#c4bcb0\"\n\
             \x20     - mark: rectY\n\
             \x20       data: {{ from: housing, filterBy: $sel }}\n\
             \x20       x: {{ bin: population }}\n\
             \x20       y: {{ count: }}\n\
             \x20   xScale: log\n\
             \x20   width: 420\n\
             \x20   height: 320\n\
             \x20 - plot:\n\
             \x20     - mark: rectY\n\
             \x20       data: {{ from: housing }}\n\
             \x20       x: {{ bin: median_income }}\n\
             \x20       y: {{ count: }}\n\
             \x20     - select: intervalX\n\
             \x20       as: $sel\n\
             \x20   width: 420\n\
             \x20   height: 320\n",
            data = housing().display()
        ),
    )
    .expect("the spec writes");
    let boot = Boot::open(spec.to_str().expect("utf-8 path"), Flow::Vertical, None)
        .expect("the authored spec opens");
    let mut live = Live::open(boot);
    live.settle();
    assert!(
        matches!(
            live.doc().composed.plots[0]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(brightfield_render::scale::Scale::Log { .. })
        ),
        "population's axis is not log, so this measures nothing about log bins"
    );

    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    assert_eq!(marks.len(), 2, "the log plot draws two layers: {marks:?}");
    let (ghost, filtered) = (marks[0], marks[1]);
    let ghost_before = mark_bins(live.app.chart_doc_mut(), ghost, "population");
    let filtered_before = mark_bins(live.app.chart_doc_mut(), filtered, "population");
    let ticks_before = x_tick_labels(live.doc(), 0);
    let total = |bins: &[(f64, f64)]| bins.iter().map(|(_, c)| *c).sum::<f64>();
    assert!(
        (total(&ghost_before) - total(&filtered_before)).abs() < f64::EPSILON,
        "nothing is selected yet, so the two layers hold the same rows"
    );

    let income = ComponentPath(live.doc().composed.plots[1].path.clone());
    assert!(live
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: "sel".to_string(),
            contributor: income,
            predicate: SqlPredicate::Interval {
                column: "median_income".to_string(),
                lo: ScalarValue::Float(2.0),
                hi: ScalarValue::Float(4.0),
                meta: None,
            },
        }));
    live.settle();

    let ghost_after = mark_bins(live.app.chart_doc_mut(), ghost, "population");
    let filtered_after = mark_bins(live.app.chart_doc_mut(), filtered, "population");
    assert_eq!(
        ghost_after, ghost_before,
        "the unfiltered layer is what the plot keeps behind the selection"
    );
    assert!(
        total(&filtered_after) < total(&filtered_before) && total(&filtered_after) > 0.0,
        "the filtered layer holds {} rows and held {}",
        total(&filtered_after),
        total(&filtered_before)
    );
    let edges: Vec<f64> = ghost_before.iter().map(|(bin, _)| *bin).collect();
    for (bin, _) in &filtered_after {
        assert!(
            edges.iter().any(|e| (e - bin).abs() < f64::EPSILON),
            "the narrowed layer stands on {bin}, which is not one of the log edges {edges:?}"
        );
    }
    assert_eq!(
        x_tick_labels(live.doc(), 0),
        ticks_before,
        "the brush moved the log plot's ticks"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

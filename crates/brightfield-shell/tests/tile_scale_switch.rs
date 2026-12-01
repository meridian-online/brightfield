//! **Each histogram tile on the generated dashboard carries its own scale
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
//! does to the tile's bins and ticks, what it leaves alone on the other tiles,
//! and that a brush swept afterwards narrows a log tile without moving its
//! scale. Not covered here: the pixels. `tests/dashboard_baseline.rs` is that
//! half — `dashboard_dark` and `dashboard_light` open on the untransposed
//! grid pane, so neither baseline carries a scale switch.

use brightfield_protocol::layout::Flow;
use brightfield_shell::app::{ChartDoc, GridLayout, GridScale};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::layout::{PlotAxis, ScaleType};

/// The committed table these windows are opened over — the same fixture
/// `tests/navigator_spine.rs` and `tests/dashboard_baseline.rs` use.
fn housing() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv")
}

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
        Self {
            app: MeridianApp::headless(boot, mode),
            ctx,
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1)),
        }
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

    /// **Throw the layout switch on the grid pane's header band to its
    /// columns state**, and settle.
    ///
    /// Every claim in this file is about a *tile* — its scale switch, its
    /// bins, the key a click writes — and a tile is on screen only with the
    /// grid transposed. Untransposed the grid pane draws the table and each
    /// column's distribution is a rug in its header band, so the page's tile
    /// column is composed outside the hero pane's clip and there is nothing
    /// for a click to land on. Asserted rather than assumed: a miss would
    /// leave every switch assertion below reading a control nobody drew.
    fn transpose(&mut self) {
        self.throw_layout(GridLayout::Charts);
    }

    fn throw_layout(&mut self, target: GridLayout) {
        let at = self
            .app
            .chart_doc()
            .grid_layout_switch
            .as_ref()
            .expect("the grid pane's header band drew a layout switch")
            .states
            .iter()
            .find(|(state, _)| *state == target)
            .unwrap_or_else(|| panic!("the switch offers {target:?}"))
            .1
            .center();
        self.click(at);
        self.settle();
        assert_eq!(
            self.app.grid_layout(),
            target,
            "the click at {at:?} did not throw the switch to {target:?}"
        );
    }

    fn throw_grid_scale(&mut self, target: GridScale) {
        let at = self
            .app
            .chart_doc()
            .grid_scale_switch
            .as_ref()
            .expect("the grid pane's header band drew a scale switch")
            .states
            .iter()
            .find(|(state, _)| *state == target)
            .unwrap_or_else(|| panic!("the grid scale switch offers {target:?}"))
            .1
            .center();
        self.click(at);
        self.settle();
        assert_eq!(
            self.app.grid_scale(),
            target,
            "the click at {at:?} did not throw the grid scale switch to {target:?}"
        );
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

/// The columns the generator gives a histogram tile on this fixture, in the
/// order the composition places their plots — every column of the file, the
/// coordinate pair's own two among them. The hero point map is not among them:
/// it is the joint tile the pair earns **besides** those two.
const HISTOGRAM_COLUMNS: [&str; 9] = [
    "median_income",
    "house_age",
    "avg_rooms",
    "avg_bedrooms",
    "population",
    "avg_occupancy",
    "latitude",
    "longitude",
    "median_house_value",
];

// ---------------------------------------------------------------------------
// AC3 — the control is on every histogram tile, in its own box, and says so.
// ---------------------------------------------------------------------------

/// A switch per histogram tile, each **inside the box its own tile
/// occupies**.
///
/// The containment is the assertion: the control's rect comes off the chart
/// pane's own record and the tile's off [`MeridianApp::composed_plot_rects`],
/// which resolves a plot's two possible origins independently. A control
/// placed from the wrong origin — the map pane's, on a tile the grid pane
/// scrolled — lands outside and fails here.
#[test]
fn every_histogram_tile_carries_a_scale_switch_inside_its_own_box() {
    let mut live = Live::open(housing_boot());
    live.settle();

    let drawn: Vec<String> = live
        .doc()
        .scale_switches
        .iter()
        .map(|s| s.column.clone())
        .collect();
    assert_eq!(
        drawn, HISTOGRAM_COLUMNS,
        "one switch per histogram tile in plot order"
    );

    let tiles = live.app.composed_plot_rects();
    for switch in &live.doc().scale_switches {
        let tile = tiles[switch.plot];
        assert!(
            tile.contains_rect(switch.rect),
            "{}'s switch at {:?} is not inside its tile at {tile:?}",
            switch.column,
            switch.rect
        );
        for (state, seg) in &switch.states {
            assert!(
                switch.rect.contains_rect(*seg),
                "{}'s {state:?} segment escapes the control's own box",
                switch.column
            );
        }
    }

    // And a histogram promoted to the hero keeps its per-tile switch inside its
    // own box both in rows and when the grid beside it switches to charts.
    let (_hold, boot) = no_coord_housing_boot("every-tile-hero");
    let mut hero = Live::open(boot);
    hero.settle();
    hero.transpose();
    assert_eq!(hero.doc().scale_switches.len(), 1);
    let sw = &hero.doc().scale_switches[0];
    assert_eq!(sw.column, "population");
    assert!(hero.app.composed_plot_rects()[0].contains_rect(sw.rect));
}

/// The hero draws none, and neither does anything outside the tiles.
///
/// Held as a rect test rather than as a count so it reddens on a control
/// drawn over the hero from a *different* code path as loudly as on the
/// histogram rule growing one more entry.
#[test]
fn the_hero_point_map_draws_no_scale_switch() {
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
    let tiles = live.app.composed_plot_rects();
    let hero_rect = tiles[0];
    for switch in &live.doc().scale_switches {
        assert_ne!(switch.plot, 0, "the hero plot drew a switch");
        assert!(
            !hero_rect.intersects(switch.rect),
            "{}'s switch at {:?} reaches into the hero's box at {hero_rect:?}",
            switch.column,
            switch.rect
        );
    }

    live.transpose();
    assert!(live.doc().scale_switches.is_empty());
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

/// The control names the tile it acts on, in its hover text — nine controls,
/// nine different strings, which is what makes the readback able to tell a
/// control aimed at the wrong plot from one aimed at the right one.
#[test]
fn each_switch_names_its_own_column_in_its_hover_text() {
    let mut live = Live::open(housing_boot());
    live.settle();

    let said: Vec<String> = live
        .doc()
        .scale_switches
        .iter()
        .map(|s| s.hover.clone())
        .collect();
    let want: Vec<String> = HISTOGRAM_COLUMNS
        .iter()
        .map(|c| format!("scale: {c}"))
        .collect();
    assert_eq!(said, want);

    // Resting the pointer on a visible hero switch paints its hover text.
    let (_hold, boot) = no_coord_housing_boot("hover-text");
    let mut hero = Live::open(boot);
    hero.settle();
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

/// What a plot draws against, as one comparable value: the scale on each
/// positional axis and the box it was placed in.
fn plot_frame(doc: &ChartDoc, plot: usize) -> String {
    use brightfield_render::channel::Channel;
    let handle = &doc.composed.plots[plot];
    // Rendered rather than compared field by field: `Scale` carries a domain,
    // a pixel range and — on a band — its categories, and the debug form
    // holds each of the three, so a domain that widened by a pixel shows up
    // here. `Scale` derives no `PartialEq` to compare instead.
    format!(
        "x={:?} y={:?} at={:?}",
        handle.scales.get(Channel::X),
        handle.scales.get(Channel::Y),
        handle.rect
    )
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
/// occupied than the linear cut left, its x axis is ticked in decades — and
/// the other tiles' frames and rows are where they were.
///
/// The bin count is read off the **session**, one row per occupied bin, so it
/// is the number of bars the tile has to draw rather than a number the
/// composer wrote down. The others are read as their scales, their placed
/// boxes and their own rows: an edit that re-cut the whole page would move at
/// least one of the three.
#[test]
fn the_log_tile_re_bins_and_the_others_stand_still() {
    let (_hold, boot) = no_coord_housing_boot("re-bins");
    let mut live = Live::open(boot);
    live.settle();

    let switch = live.switch("population");
    let other_columns: Vec<String> = live
        .doc()
        .tile_columns()
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != switch.plot)
        .map(|(_, c)| c.column.clone())
        .collect();
    let others: Vec<usize> = live
        .doc()
        .scale_switches
        .iter()
        .map(|s| s.plot)
        .filter(|p| *p != switch.plot)
        .collect();
    assert_eq!(
        others.len(),
        other_columns.len(),
        "one switchable tile per column besides population"
    );

    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    let linear_bins = mark_bins(live.app.chart_doc_mut(), marks[0], "population");
    let frames_before: Vec<_> = others.iter().map(|p| plot_frame(live.doc(), *p)).collect();
    let rows_before: Vec<Vec<(f64, f64)>> = live
        .doc()
        .scale_switches
        .iter()
        .filter(|s| s.plot != switch.plot)
        .map(|s| (s.plot, s.column.clone()))
        .collect::<Vec<_>>()
        .into_iter()
        .map(|(_, column)| {
            let mark = marks_binning(live.app.chart_doc_mut(), &column)[0];
            mark_bins(live.app.chart_doc_mut(), mark, &column)
        })
        .collect();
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

    // And nothing else on the page moved.
    assert_eq!(
        (live.doc().composed.width, live.doc().composed.height),
        page_before,
        "the page was re-laid out"
    );
    for (i, plot) in others.iter().enumerate() {
        assert_eq!(
            plot_frame(live.doc(), *plot),
            frames_before[i],
            "plot {plot}'s scales or box moved"
        );
    }
    let columns: Vec<String> = live
        .doc()
        .scale_switches
        .iter()
        .filter(|s| s.plot != switch.plot)
        .map(|s| s.column.clone())
        .collect();
    for (i, column) in columns.iter().enumerate() {
        let mark = marks_binning(live.app.chart_doc_mut(), column)[0];
        assert_eq!(
            mark_bins(live.app.chart_doc_mut(), mark, column),
            rows_before[i],
            "{column}'s rows moved"
        );
    }
}

/// **A press that lands on the control is not a press on the canvas.**
///
/// The canvas selects a tile on its press edge, and it reads the pointer out
/// of the context rather than through an `egui::Response` — so egui's own
/// paint-order precedence, which does suppress the widget under a widget,
/// does not reach it. Without the gate in `drive_gestures` a click on `log`
/// also moved the window's selected tile to the tile under the control, so
/// throwing one tile's switch renamed what the inspector was describing.
///
/// The selection is set on another tile first, because a gate that were
/// missing would be invisible against no selection at all — which is the
/// state the page opens in.
#[test]
fn a_press_on_the_switch_is_not_a_press_on_the_canvas() {
    let (_hold, boot) = no_coord_housing_boot("not-canvas");
    let mut live = Live::open(boot);
    live.settle();
    live.transpose();

    let income = live
        .doc()
        .tile_columns()
        .iter()
        .position(|c| c.column == "median_income")
        .expect("median_income tile");
    let at = live.at(income, 0.5);
    live.click(at);
    assert_eq!(
        live.doc().selected_column().map(|c| c.column.clone()),
        Some("median_income".to_string()),
        "the press on the tile body did not select it, so the gate below is being measured against nothing"
    );

    let switch = live.switch("population");
    live.click(switch.states[1].1.center());
    assert_eq!(
        live.doc().selected_column().map(|c| c.column.clone()),
        Some("median_income".to_string()),
        "the press on population's switch moved the window's selected tile"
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

/// With `population` on log, a brush swept on `median_income` narrows
/// population's **filtered layer on the log bins** and leaves the tile's
/// scale, its bins and its ticks exactly where they were.
///
/// The two layers are the assertion. A histogram tile emits the unfiltered
/// ghost and the layer the selection narrows over one column; after the sweep
/// the ghost's rows are byte-equal to what they were and the filtered layer's
/// total has dropped, with every bin it still holds standing on an edge the
/// ghost also holds. A build that re-cut the tile on the *filtered* rows would
/// pass a test that only counted, and fails the edge check here.
#[test]
fn a_brush_on_another_tile_narrows_the_log_tile_on_its_own_bins() {
    let (_hold, boot) = no_coord_housing_boot("brush-other");
    let mut live = Live::open(boot);
    live.settle();
    live.transpose();
    live.switch_to("population", ScaleType::Log);
    assert_eq!(live.switch("population").active, ScaleType::Log);

    let population = live.switch("population").plot;
    let marks = marks_binning(live.app.chart_doc_mut(), "population");
    assert_eq!(
        marks.len(),
        2,
        "a histogram tile draws a ghost and a filtered layer; it drew {marks:?}"
    );
    let (ghost, filtered) = (marks[0], marks[1]);
    let ghost_before = mark_bins(live.app.chart_doc_mut(), ghost, "population");
    let filtered_before = mark_bins(live.app.chart_doc_mut(), filtered, "population");
    let frame_before = plot_frame(live.doc(), population);
    let ticks_before = x_tick_labels(live.doc(), population);
    let total = |bins: &[(f64, f64)]| bins.iter().map(|(_, c)| *c).sum::<f64>();
    assert!(
        (total(&ghost_before) - total(&filtered_before)).abs() < f64::EPSILON,
        "nothing is selected yet, so the two layers hold the same rows"
    );

    // The sweep lands on a grid column tile in the transposed view —
    // `median_income` — and not on population's hero tile.
    let income = live
        .doc()
        .tile_columns()
        .iter()
        .position(|c| c.column == "median_income")
        .expect("median_income tile");
    assert_ne!(income, population);
    live.brush(income, 0.15, 0.45);
    assert!(
        live.doc().selection_sql().is_some(),
        "the sweep committed no selection"
    );

    let ghost_after = mark_bins(live.app.chart_doc_mut(), ghost, "population");
    let filtered_after = mark_bins(live.app.chart_doc_mut(), filtered, "population");
    assert_eq!(
        ghost_after, ghost_before,
        "the unfiltered layer is what the tile keeps behind the selection"
    );
    assert!(
        total(&filtered_after) < total(&filtered_before),
        "the filtered layer holds {} rows and held {}",
        total(&filtered_after),
        total(&filtered_before)
    );
    assert!(
        total(&filtered_after) > 0.0,
        "the sweep left the tile empty, which measures nothing about its bins"
    );

    // On the SAME bins: every edge the narrowed layer still stands on is an
    // edge the log cut produced, not a fresh cut over the filtered rows.
    let edges: Vec<f64> = ghost_before.iter().map(|(bin, _)| *bin).collect();
    for (bin, _) in &filtered_after {
        assert!(
            edges.iter().any(|e| (e - bin).abs() < f64::EPSILON),
            "the narrowed layer stands on {bin}, which is not one of the log \
             edges {edges:?}"
        );
    }

    // And the tile's own frame is untouched: same scale, same box, same ticks.
    assert_eq!(
        plot_frame(live.doc(), population),
        frame_before,
        "the brush moved population's scale or its box"
    );
    assert_eq!(
        x_tick_labels(live.doc(), population),
        ticks_before,
        "the brush moved population's ticks"
    );
    assert_eq!(
        live.switch("population").active,
        ScaleType::Log,
        "the switch stopped saying log"
    );
}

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
    for (end, value, pointer) in [("lo", lo, pressed), ("hi", hi, released)] {
        assert!(
            (pixel_of(value) - pointer).abs() < 0.05,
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
/// The same read as `the_log_tile_re_bins_and_the_others_stand_still`, over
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
    let others: Vec<usize> = live
        .doc()
        .scale_switches
        .iter()
        .map(|s| s.plot)
        .filter(|p| *p != switch.plot)
        .collect();
    assert!(!others.is_empty());
    let frames_before: Vec<_> = others.iter().map(|p| plot_frame(live.doc(), *p)).collect();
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

    // And the other tiles are where they were.
    for (i, plot) in others.iter().enumerate() {
        assert_eq!(
            plot_frame(live.doc(), *plot),
            frames_before[i],
            "plot {plot}'s scales or box moved"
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

#[test]
fn the_pane_header_carries_one_scale_switch_in_charts() {
    use brightfield_shell::node_activity::NodeActivity;
    use brightfield_shell::text_ink;

    let mut live = Live::open(housing_boot());
    live.settle();

    let grid_header_in = |app: &MeridianApp| {
        app.canvas_panes()
            .pane_showing(NodeActivity::Grid)
            .expect("grid pane is visible")
            .header
    };

    let rows_texts: Vec<String> = texts(&live.shapes())
        .into_iter()
        .filter(|(_, r, _)| grid_header_in(&live.app).expand(1.0).contains_rect(*r))
        .map(|(t, _, _)| t)
        .collect();
    for word in ["auto", "linear", "log", "symlog"] {
        assert_eq!(
            rows_texts.iter().filter(|t| t.as_str() == word).count(),
            0,
            "rows layout drew scale switch word {word:?} in grid header: {rows_texts:?}"
        );
    }
    assert!(live.doc().grid_scale_switch.is_none());

    for layout in [GridLayout::List, GridLayout::Charts] {
        live.throw_layout(layout);
        let switch = live
            .doc()
            .grid_scale_switch
            .clone()
            .expect("columns layout drew the header scale switch");
        let layout_rect = live
            .doc()
            .grid_layout_switch
            .as_ref()
            .expect("columns layout drew the layout switch")
            .rect;
        let header = grid_header_in(&live.app);
        assert!(header.contains_rect(switch.rect));
        assert!(switch.rect.right() < layout_rect.left());
        assert_eq!(
            switch.states.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            vec![
                GridScale::Auto,
                GridScale::Linear,
                GridScale::Log,
                GridScale::Symlog
            ]
        );

        let painted: Vec<(String, egui::Rect)> = texts(&live.shapes())
            .into_iter()
            .filter(|(_, r, _)| header.expand(1.0).contains_rect(*r))
            .map(|(t, r, _)| (t, r))
            .collect();
        for word in ["auto", "linear", "log", "symlog"] {
            let count = painted.iter().filter(|(t, _)| t == word).count();
            assert_eq!(
                count, 1,
                "expected {word:?} once in grid header in {layout:?}; got {painted:?}"
            );
        }
    }

    // Verify no text overlaps inside the header at 1440x900 as well.
    live.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    live.settle();
    let raw = egui::RawInput {
        screen_rect: Some(live.screen),
        ..Default::default()
    };
    let ctx = live.ctx.clone();
    let mut collision = None;
    let _ = ctx.run_ui(raw, |ui| {
        live.app.draw(ui);
        collision = text_ink::collision_report(&ctx, "charts header");
    });
    assert_eq!(collision, None, "header texts collided in charts layout");
    assert!(
        live.doc().grid_scale_switch.is_some(),
        "1440x900 charts header dropped the grid scale switch"
    );
}

#[test]
fn no_transposed_tile_draws_its_own_scale_switch() {
    let mut live = Live::open(housing_boot());
    live.settle();
    for layout in [GridLayout::List, GridLayout::Charts] {
        live.throw_layout(layout);
        assert!(
            live.doc().scale_switches.is_empty(),
            "{layout:?} grid tiles drew per-tile scale switches: {:?}",
            live.doc().scale_switches
        );

        let tiles = live.app.composed_plot_rects();
        let painted = texts(&live.shapes());
        for (i, rect) in tiles.iter().enumerate().skip(1) {
            let inside: Vec<String> = painted
                .iter()
                .filter(|(_, r, _)| rect.contains_rect(*r))
                .map(|(t, _, _)| t.clone())
                .collect();
            for word in ["linear", "log", "symlog"] {
                assert!(
                    !inside.iter().any(|t| t == word),
                    "{layout:?} transposed plot {i} painted per-tile switch word {word:?}: {inside:?}"
                );
            }
        }
    }
}

#[test]
fn auto_puts_a_skewed_positive_column_on_a_log_axis_and_keeps_others_linear() {
    use brightfield_render::channel::Channel;
    use brightfield_render::scale::Scale;

    let dir = scratch_dir("auto-skew");
    let csv = dir.join("skewed.csv");
    let mut text = String::from("hero_col,skewed_pos,skewed_zero,symmetric_pos\n");
    let skewed = [
        1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 3.0, 5.0, 10.0, 50.0,
        200.0, 1000.0, 10000.0,
    ];
    for (i, val) in skewed.iter().enumerate() {
        let zero_val = if i == 0 { 0.0 } else { *val };
        let sym_val = (i + 1) * 10;
        text.push_str(&format!("{sym_val},{val},{zero_val},{sym_val}\n"));
    }
    std::fs::write(&csv, text).expect("write skewed csv");

    let boot = Boot::data_file(csv.to_str().expect("utf-8 path")).expect("open skewed csv");
    let mut live = Live::open(boot);
    live.settle();

    let plot_of = |doc: &ChartDoc, col: &str| {
        doc.tile_columns()
            .iter()
            .position(|c| c.column == col)
            .unwrap_or_else(|| panic!("missing tile column {col:?}"))
    };
    let x_scale = |live: &Live, col: &str| {
        let idx = plot_of(live.doc(), col);
        live.doc().composed.plots[idx]
            .scales
            .get(Channel::X)
            .expect("x scale")
            .clone()
    };
    let folder_files = |dir: &std::path::Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("dir")
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        names.sort();
        names
    };

    assert_eq!(folder_files(&dir), vec!["skewed.csv"]);
    assert!(!live.app.carries_unsaved_mark());

    // Enter Charts (default grid_scale == Auto): skewed_pos -> Log; zero/symmetric -> Linear.
    live.transpose();
    assert_eq!(live.app.grid_scale(), GridScale::Auto);
    assert!(matches!(x_scale(&live, "hero_col"), Scale::Linear { .. }));
    assert!(
        matches!(x_scale(&live, "skewed_pos"), Scale::Log { .. }),
        "auto did not put skewed positive column on log: {:?}",
        x_scale(&live, "skewed_pos")
    );
    assert!(
        matches!(x_scale(&live, "skewed_zero"), Scale::Linear { .. }),
        "auto did not keep skewed column with zero linear: {:?}",
        x_scale(&live, "skewed_zero")
    );
    assert!(
        matches!(x_scale(&live, "symmetric_pos"), Scale::Linear { .. }),
        "auto did not keep symmetric column linear: {:?}",
        x_scale(&live, "symmetric_pos")
    );
    assert!(!live.app.carries_unsaved_mark());
    assert_eq!(folder_files(&dir), vec!["skewed.csv"]);

    // Clicking Log turns every positive tile to Log while keeping skewed_zero on Linear.
    live.throw_grid_scale(GridScale::Log);
    assert!(matches!(x_scale(&live, "skewed_pos"), Scale::Log { .. }));
    assert!(matches!(x_scale(&live, "symmetric_pos"), Scale::Log { .. }));
    assert!(matches!(
        x_scale(&live, "skewed_zero"),
        Scale::Linear { .. }
    ));
    assert!(matches!(x_scale(&live, "hero_col"), Scale::Linear { .. }));
    assert!(!live.app.carries_unsaved_mark());

    // Clicking Symlog applies Symlog to every grid tile.
    live.throw_grid_scale(GridScale::Symlog);
    assert!(matches!(x_scale(&live, "skewed_pos"), Scale::Symlog { .. }));
    assert!(matches!(
        x_scale(&live, "skewed_zero"),
        Scale::Symlog { .. }
    ));
    assert!(matches!(
        x_scale(&live, "symmetric_pos"),
        Scale::Symlog { .. }
    ));
    assert!(matches!(x_scale(&live, "hero_col"), Scale::Linear { .. }));
    assert!(!live.app.carries_unsaved_mark());

    // Clicking Linear restores Linear on every grid tile.
    live.throw_grid_scale(GridScale::Linear);
    assert!(matches!(x_scale(&live, "skewed_pos"), Scale::Linear { .. }));
    assert!(matches!(
        x_scale(&live, "skewed_zero"),
        Scale::Linear { .. }
    ));
    assert!(matches!(
        x_scale(&live, "symmetric_pos"),
        Scale::Linear { .. }
    ));
    assert!(!live.app.carries_unsaved_mark());

    // Returning to Rows from Auto restores un-overridden Linear scales cleanly.
    live.throw_grid_scale(GridScale::Auto);
    assert!(matches!(x_scale(&live, "skewed_pos"), Scale::Log { .. }));
    live.throw_layout(GridLayout::Rows);
    assert!(matches!(x_scale(&live, "skewed_pos"), Scale::Linear { .. }));
    assert!(!live.app.carries_unsaved_mark());
    assert_eq!(folder_files(&dir), vec!["skewed.csv"]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hero_scale_edit_keeps_its_scale_and_never_leaks_grid_overrides() {
    use brightfield_render::channel::Channel;
    use brightfield_render::scale::Scale;

    let (_hold, boot) = no_coord_housing_boot("hero-vs-grid");
    let mut live = Live::open(boot);
    live.settle();
    live.transpose();
    live.throw_grid_scale(GridScale::Symlog);

    let income_plot = live
        .doc()
        .tile_columns()
        .iter()
        .position(|c| c.column == "median_income")
        .expect("median_income");
    assert!(matches!(
        live.doc().composed.plots[income_plot]
            .scales
            .get(Channel::X),
        Some(Scale::Symlog { .. })
    ));

    // Edit hero plot (`population`) to Log via its per-tile switch while grid is on Symlog.
    live.switch_to("population", ScaleType::Log);
    assert!(matches!(
        live.doc().composed.plots[0].scales.get(Channel::X),
        Some(Scale::Log { .. })
    ));
    assert!(matches!(
        live.doc().composed.plots[income_plot]
            .scales
            .get(Channel::X),
        Some(Scale::Symlog { .. })
    ));

    // Switching back to Rows clears the transient Symlog grid override while keeping hero Log.
    live.throw_layout(GridLayout::Rows);
    assert!(matches!(
        live.doc().composed.plots[0].scales.get(Channel::X),
        Some(Scale::Log { .. })
    ));
    assert!(matches!(
        live.doc().composed.plots[income_plot]
            .scales
            .get(Channel::X),
        Some(Scale::Linear { .. })
    ));
}

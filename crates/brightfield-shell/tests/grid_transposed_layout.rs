//! **The grid pane draws its columns as rows, one switch away from the rows it
//! opens in.**
//!
//! Every claim here is read off a **laid-out frame**. The control's geometry
//! comes off [`ChartDoc::grid_layout_switch`], which the canvas writes as it
//! draws; the rows come off [`ChartDoc::transposed_rows`], which is the record
//! the band's own painter leaves; the pictures beside them come off
//! [`MeridianApp::composed_plot_rects`], which resolves the two origins one
//! page is painted at. Three surfaces, so a row whose numbers and whose
//! picture came apart fails here rather than needing an eye on a screenshot.
//!
//! No GPU: `MeridianApp::headless` reserves the same boxes and paints no
//! raster, so the layout, the pane split and the gesture routing are the ones
//! the window runs. The pixels are `tests/dashboard_baseline.rs`'s half.

use brightfield_shell::app::{ChartDoc, GridLayout, LayoutSwitchDrawn};
use brightfield_shell::column_header::ColumnBandDrawn;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};

/// The committed table these windows are opened over — the sample
/// `tests/canvas_pane_group.rs` and `tests/tile_scale_switch.rs` use.
fn housing() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv")
}

/// The rows the transposed layout draws, in order: the fixture's own columns,
/// read off its header line.
///
/// The generator gives every column of this file a tile and adds the
/// coordinate pair's joint map on top, and the map is the hero — so the column
/// beside the hero, and the rows the transposed layout draws from it, is one
/// entry per column of the table in the table's own order, `latitude` and
/// `longitude` among them.
///
/// Read rather than written down, the same read
/// `tests/canvas_pane_group.rs::fixture_columns` makes: a column added to or
/// taken out of the fixture then reddens the layout rather than a list
/// standing beside it.
fn tile_order() -> Vec<String> {
    let path = housing();
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let header = text
        .lines()
        .next()
        .unwrap_or_else(|| panic!("{} has no header line", path.display()));
    let columns: Vec<String> = header.split(',').map(|c| c.trim().to_string()).collect();
    assert!(
        columns.len() > 1 && columns.iter().all(|c| !c.is_empty()),
        "the fixture's header line reads {columns:?}, which is not a table's"
    );
    columns
}

/// How many frames the pointer is held still before a hover is read back —
/// `tests/tile_scale_switch.rs::STILL_FRAMES`, which is where the measurement
/// behind it is written down.
const STILL_FRAMES: usize = 8;

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click is resolved against the widget id a *previous* frame registered.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

/// **The window a transposed claim is read in** — tall enough that the rows
/// the fixture earns clear the fold, and the window the transposed baselines
/// are photographed in.
///
/// Not the window the boot asks for. That one is derived from the hero the
/// **rows** layout draws, which is the right answer to the question a data
/// file opens on and leaves the grid pane less content than this fixture's
/// nine rows at `MIN_ROW_HEIGHT` stack to. A row past that fold is clipped
/// away — correctly, and `a_transposed_row_clears_its_own_floor` is the claim
/// about it — but a test that reads a row's numbers or sweeps a brush across
/// its histogram down there is aiming at a box nothing drew. `Live::at` says
/// so out loud rather than leaving it to whatever the gesture lands on.
///
/// 1344, matching `crates/brightfield-shell/tests/canvas_pane_group.rs`'s own
/// `TRANSPOSED_SCREEN` so that the rows one file reads back as text are the
/// rows the other photographs: the pane's content is the window less 164
/// points of chrome and the nine rows need 1152.
const TRANSPOSED_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 1344.0),
};

impl Live {
    /// A window over the fixture at [`TRANSPOSED_SCREEN`], settled.
    ///
    /// Every test in this file throws the grid to its columns, so the window
    /// they are read in is the transposed layout's and not the one the boot
    /// asks for. It was the boot's until the boot stopped sizing itself around
    /// the tile column: at that size the fixture's seventh row sat below the
    /// pane's foot, and the brush tests aimed at a box the painter had clipped
    /// away.
    fn open() -> Self {
        Self::open_at(Some(TRANSPOSED_SCREEN))
    }

    /// [`Live::open`] in a window of a named size — the short window the
    /// scroll claim is read in, where nine rows at their floor outreach the
    /// pane.
    fn open_at(screen: Option<egui::Rect>) -> Self {
        hermetic_transposed_home();
        let path = housing();
        let chosen = path.to_str().expect("utf-8 fixture path");
        let boot =
            Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
        let size = boot.window_size();
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: screen.unwrap_or_else(|| {
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1))
            }),
        };
        live.settle();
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

    /// Press and release the primary button over `pos`, as frames: egui
    /// resolves a click against the widget id the previous frame registered.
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

    /// The frame the pointer has been resting at `pos` for, handing back what
    /// it painted.
    ///
    /// egui refuses a tooltip while it reads the pointer as moving, and what
    /// it reads is a velocity off a position history `0.1` seconds wide — so
    /// a pointer put down somewhere new is "moving" for that whole window
    /// however still it then holds. `tests/tile_scale_switch.rs`'s
    /// `hover_shapes` carries the same rest and the same assertion, and its
    /// `STILL_FRAMES` is where the count comes from.
    fn hover_shapes(&mut self, pos: egui::Pos2) -> Vec<egui::epaint::ClippedShape> {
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

    /// The layout switch the last frame drew, panicking when the band drew
    /// none — a dropped control fails with a sentence rather than with an
    /// `unwrap`.
    fn switch(&self) -> LayoutSwitchDrawn {
        self.doc()
            .grid_layout_switch
            .clone()
            .expect("the grid pane's header band drew a layout switch")
    }

    /// Throw the switch to `state` by a click on the rect the frame recorded
    /// for it, and let the page settle.
    fn throw(&mut self, state: GridLayout) {
        let at = self
            .switch()
            .states
            .iter()
            .find(|(drawn, _)| *drawn == state)
            .unwrap_or_else(|| panic!("the switch offers no {state:?} state"))
            .1
            .center();
        self.click(at);
        self.settle();
    }

    /// The rows the transposed layout drew, in the order they were drawn.
    fn rows(&self) -> Vec<ColumnBandDrawn> {
        self.doc().transposed_rows.clone()
    }

    /// The row whose numbers name `column`, and **the picture that stands
    /// beside those numbers** — found by where it was drawn, not by an index
    /// the two records happen to share.
    ///
    /// That is the whole of the pairing claim. Looking the plot up by the
    /// cell's own index would ask the layout which plot it meant to draw
    /// there, which is a question it answers correctly however it paired them;
    /// the geometry is the only reading that can disagree. A row whose numbers
    /// have no picture at their trailing edge fails here by name.
    fn row(&self, column: &str) -> (ColumnBandDrawn, usize, egui::Rect) {
        let rows = self.rows();
        let cell = rows
            .iter()
            .find(|row| row.name == column)
            .unwrap_or_else(|| {
                let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
                panic!("no transposed row for {column:?}; the pane drew {names:?}")
            })
            .clone();
        let (plot, rect) = self.beside(&cell);
        (cell, plot, rect)
    }

    /// The plot drawn against `cell`'s trailing edge, as `(index, rect)`.
    fn beside(&self, cell: &ColumnBandDrawn) -> (usize, egui::Rect) {
        let rects = self.app.composed_plot_rects();
        rects
            .iter()
            .enumerate()
            .find(|(_, rect)| {
                (rect.left() - cell.cell.right()).abs() < 1.0
                    && (rect.top() - cell.cell.top()).abs() < 1.0
                    && (rect.bottom() + brightfield_shell::column_rows::UNDER_TILE_HEIGHT
                        - cell.cell.bottom())
                    .abs()
                        < 1.0
            })
            .map(|(i, rect)| (i, *rect))
            .unwrap_or_else(|| {
                panic!(
                    "no picture was drawn against {}'s numbers at {:?}; the \
                     page placed {rects:?}",
                    cell.name, cell.cell
                )
            })
    }
}

// ---------------------------------------------------------------------------
// What the tiles actually drew — read off the live session through the plot's
// own marks, not off a second derivation of the same arithmetic.
// ---------------------------------------------------------------------------

/// The flat mark indices plot `plot` owns, as the engine numbers them.
///
/// The composition places plots in the spec's own depth-first order and each
/// [`PlotHandle::marks`] is that plot's marks in declaration order, so a
/// plot's first mark is the running sum of the mark counts before it. The
/// derivation is self-checking: [`plot_bins`] refuses a mark whose rows do not
/// carry the column it was asked about, so a numbering that drifted fails by
/// name rather than by reading a neighbour's bins.
fn plot_marks(doc: &ChartDoc, plot: usize) -> Vec<usize> {
    let before: usize = doc.composed.plots[..plot]
        .iter()
        .map(|p| p.marks.len())
        .sum();
    (before..before + doc.composed.plots[plot].marks.len()).collect()
}

/// **The bins plot `plot` draws of `column`**, as `(bin start, count)` pairs
/// in the order the engine returned them, taken from the plot's own marks.
///
/// This is what "the picture" means for a binned mark: the rows the session
/// returns after the composition has run, so a bin read here is a bar the tile
/// has to draw. Counting what the composer wrote down instead would be asking
/// the code under test to confirm its own intention.
///
/// Panics naming the schemas when no mark of that plot bins the column, which
/// is what makes [`plot_marks`]'s numbering an assertion rather than a hope.
fn plot_bins(doc: &mut ChartDoc, plot: usize, column: &str) -> Vec<(f64, f64)> {
    use arrow::array::Float64Array;
    use arrow::compute::cast;
    use arrow::datatypes::DataType;
    let marks = plot_marks(doc, plot);
    let mut out = Vec::new();
    let mut schemas = Vec::new();
    for mark in marks {
        let Some(coordinator) = doc.live_coordinator() else {
            break;
        };
        let Ok(batches) = coordinator.chart_rows(mark) else {
            continue;
        };
        for batch in &batches {
            let names: Vec<String> = batch
                .schema()
                .fields()
                .iter()
                .map(|f| f.name().clone())
                .collect();
            schemas.push(format!("{mark}: {names:?}"));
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
    }
    assert!(
        !out.is_empty(),
        "plot {plot} drew no counted bins of {column:?}; its marks read {schemas:?}"
    );
    out
}

// ---------------------------------------------------------------------------
// AC1 — the rows are the tiles, in tile order, drawing their own columns.
// ---------------------------------------------------------------------------

/// **Thrown, the grid pane draws one row per tile column in tile order, and a
/// row's histogram is that column's own tile.**
///
/// Three claims, and the third is the one the layout exists for:
///
/// 1. the rows the pane drew are the nine tile columns, in the order the
///    column beside the hero stacks them, top to bottom;
/// 2. each row's numbers stand beside that row's own picture — the cell ends
///    where the plot begins, at the plot's own top and bottom;
/// 3. the picture beside `population`'s numbers bins `population`, at exactly
///    the bins the tile drew before the switch was thrown. Same edges, same
///    counts: the layout moved the plot, it did not re-query it.
#[test]
fn the_transposed_grid_draws_one_row_per_tile_column_in_tile_order() {
    let mut live = Live::open();

    // The column's own tile, before anything is thrown: which plot draws
    // `population`, and the bins it draws of it.
    let tile = live
        .doc()
        .tile_columns()
        .iter()
        .position(|c| c.column == "population")
        .expect("the fixture's tiles include population");
    let before = plot_bins(live.app.chart_doc_mut(), tile, "population");
    assert!(
        before.len() > 1,
        "population's tile drew {} bins, too few to tell one column's picture \
         from another's",
        before.len()
    );

    live.throw(GridLayout::Charts);

    // The picture beside `population`'s numbers is `population`'s tile, at the
    // bins the column drew before the throw. First, because it is the claim a
    // mis-paired row breaks in the fewest steps: a row that took its
    // neighbour's picture draws another column's bins, and this is the
    // assertion that says so.
    let (_, beside, _) = live.row("population");
    let column = live.doc().composed.plots[beside].x_column.clone();
    assert_eq!(
        column.as_deref(),
        Some("population"),
        "the picture beside population's numbers bins {column:?}"
    );
    let after = plot_bins(live.app.chart_doc_mut(), beside, "population");
    assert_eq!(
        after,
        before,
        "the row's histogram drew different bins from the tile it was laid out \
         from: {} bins against {}",
        after.len(),
        before.len()
    );

    let rows = live.rows();
    let drawn: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
    assert_eq!(
        drawn,
        tile_order(),
        "the transposed pane drew {drawn:?} where the table's columns are {:?}",
        tile_order()
    );
    let tops: Vec<f32> = rows.iter().map(|row| row.cell.top()).collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "the rows were drawn at {tops:?}, which is not top to bottom in tile order"
    );

    // Each row's numbers stand beside a picture of their own column — the
    // plot found at the cell's trailing edge, asked what it bins.
    for row in &rows {
        let (plot, rect) = live.beside(row);
        let binned = live.doc().composed.plots[plot].x_column.clone();
        assert_eq!(
            binned.as_deref(),
            Some(row.name.as_str()),
            "{}'s numbers stand beside a picture of {binned:?}, drawn at {rect:?}",
            row.name
        );
    }
}

/// **Every transposed row states the numbers the full band states.**
///
/// The record is the band's own — the same painter at
/// `GridDensity::Row` — so this reads the fields that painter fills: the
/// glyph and the name, the leaf and the storage type, the validity band's
/// three segments and its count, the range, and the five statistics. And no
/// bars: the picture is the tile beside the cell, and a second distribution in
/// the cell is the duplication the layout exists to end.
#[test]
fn every_transposed_row_states_the_numbers_the_band_states() {
    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    let rows = live.rows();
    assert_eq!(
        rows.len(),
        tile_order().len(),
        "the pane drew {} rows, so the loop below would state nothing",
        rows.len()
    );
    for row in rows {
        let name = row.name.clone();
        // The glyph is the column's own, off its finetype leaf: a plain
        // measure draws `#` and a coordinate draws the degree sign. The two
        // coordinate rows are new here — they exist because the pair's columns
        // keep their own histograms beside the joint map — and they are named
        // rather than waved through, so a row that lost its glyph fails and a
        // row that drew the wrong one fails too.
        let want = if matches!(name.as_str(), "latitude" | "longitude") {
            "\u{b0}"
        } else {
            "#"
        };
        assert_eq!(row.glyph, want, "{name} drew glyph {:?}", row.glyph);
        assert!(row.leaf.is_some(), "{name} stated no type");
        assert!(
            row.storage.is_none() || row.storage.as_deref() == row.leaf.as_deref(),
            "{name} recorded a second storage type {:?} beside single type {:?}",
            row.storage,
            row.leaf
        );
        assert!(row.range.is_some(), "{name} stated no range");
        assert_eq!(
            row.valid + row.invalid + row.missing,
            240,
            "{name}'s validity counts do not sum to the sample's 240 rows"
        );
        assert!(
            row.count_text.ends_with("valid"),
            "{name}'s validity share reads {:?}",
            row.count_text
        );
        let stats = row.stats.as_ref().unwrap_or_else(|| {
            panic!("{name} stated no statistics beside its picture");
        });
        assert!(
            stats.nulls_text.is_empty(),
            "{name} still recorded a nulls statistic {:?} beside the receipt's valid share",
            stats.nulls_text
        );
        for text in [
            &stats.mean_text,
            &stats.median_text,
            &stats.sd_text,
            &stats.distinct_text,
        ] {
            assert!(!text.is_empty(), "{name} drew an empty statistic");
        }
        assert!(
            row.bars.is_empty() && row.rug.is_none(),
            "{name} drew a distribution of its own beside the tile that is \
             already its distribution"
        );
    }
}

// ---------------------------------------------------------------------------
// AC3 — the control: two words, hover text, a rect, and both ways back.
// ---------------------------------------------------------------------------

/// **The switch's two states are words on the band, its rect is recorded, and
/// two scripted clicks take the pane out to the columns and back.**
///
/// The words are read off the shapes a frame painted, not off the record, so a
/// control that recorded a state it never drew fails here. The layout is read
/// back after each click off what the pane drew: the transposed rows record
/// populated for that arrangement and empty for the other.
#[test]
fn the_layout_switch_reads_its_two_states_and_takes_the_pane_both_ways() {
    let mut live = Live::open();

    // The fixture opens on its rows.
    assert_eq!(
        live.app.grid_layout(),
        GridLayout::Rows,
        "the file did not open on its rows"
    );
    assert!(
        live.rows().is_empty(),
        "a window that opened on its rows drew transposed rows"
    );

    let switch = live.switch();
    assert_eq!(switch.active, GridLayout::Rows);
    let words: Vec<&str> = switch
        .states
        .iter()
        .map(|(state, _)| state.word())
        .collect();
    assert_eq!(words, vec!["rows", "list", "charts"]);
    for (state, rect) in &switch.states {
        assert!(
            switch.rect.contains_rect(*rect),
            "the {:?} state was drawn at {rect:?}, outside the control's own \
             box {:?}",
            state,
            switch.rect
        );
    }
    let band = live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew")
        .header;
    assert!(
        band.contains_rect(switch.rect),
        "the control was drawn at {:?}, off the grid pane's header band {band:?}",
        switch.rect
    );

    // The words a stranger reads, off the frame.
    let painted = live.hover_shapes(switch.rect.center());
    let texts: Vec<String> = shape_texts(&painted);
    for word in ["rows", "list", "charts"] {
        assert!(
            texts.iter().any(|t| t == word),
            "the band painted no {word:?}; it painted {texts:?}"
        );
    }
    assert!(
        texts.contains(&switch.hover),
        "resting on the control painted no hover text {:?}; the frame painted \
         {texts:?}",
        switch.hover
    );

    // Out to the columns…
    live.throw(GridLayout::Charts);
    assert_eq!(live.app.grid_layout(), GridLayout::Charts);
    assert_eq!(live.switch().active, GridLayout::Charts);
    assert_eq!(live.rows().len(), tile_order().len());

    // …and back, by a second click on the rect this frame recorded.
    live.throw(GridLayout::Rows);
    assert_eq!(live.app.grid_layout(), GridLayout::Rows);
    assert_eq!(live.switch().active, GridLayout::Rows);
    assert!(
        live.rows().is_empty(),
        "the pane came back to its rows still drawing transposed rows"
    );
}

/// Every text a frame painted, in paint order.
fn shape_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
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
// Throwing the switch moves no edge.
// ---------------------------------------------------------------------------

/// **The canvas draws the same two panes at the same rects either way round,
/// and throwing the switch moves no edge.**
///
/// The hero pane and the grid pane share the canvas at their full height, and
/// which of its two layouts the grid is in is what the *grid pane draws*, not
/// where either pane stands. One `canvas_pane_rects` sizes both layouts for
/// exactly this reason: a reader who has dragged the boundary keeps it where
/// they put it across the throw.
///
/// The rects are read back through `canvas_panes` on each side of two clicks
/// on the control the frame drew, and compared whole — name, outer rect and
/// content rect — rather than by a share or a width, so an edge that moved and
/// came back by the same amount is still a failure of the first comparison.
///
/// The transposed rows are asserted on either side of the throws as well: a
/// window that drew no rows transposed would compare two identical pane
/// groups for want of a layout change rather than because throwing the switch
/// moves nothing.
#[test]
fn throwing_the_layout_switch_draws_the_same_two_panes_at_the_same_rects() {
    let mut live = Live::open();
    let before = pane_boxes(&live);
    let names: Vec<&str> = before.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(
        names,
        vec!["map", "grid"],
        "the canvas drew {names:?} on its rows"
    );
    assert!(
        live.rows().is_empty(),
        "a window that opened on its rows drew transposed rows, so the throw \
         below changes nothing and the comparison is empty"
    );

    live.throw(GridLayout::Charts);
    let transposed = pane_boxes(&live);
    assert_eq!(
        live.rows().len(),
        tile_order().len(),
        "the transposed canvas drew {} rows, so the pane group below is not \
         the transposed one",
        live.rows().len()
    );
    assert_eq!(
        transposed, before,
        "throwing the switch drew {transposed:?} where the rows layout drew \
         {before:?} — the grid's layout is what the grid pane draws, not where \
         either pane stands"
    );

    live.throw(GridLayout::Rows);
    let after = pane_boxes(&live);
    assert!(
        live.rows().is_empty(),
        "the pane came back to its rows still drawing transposed rows"
    );
    assert_eq!(
        after, before,
        "the panes came back at {after:?} from {before:?}"
    );
}

/// Each pane the canvas drew, as its name, its outer rect and its content
/// rect.
///
/// Compared whole rather than by a share: a pane group that kept its widths
/// and lost a header band is a pane group that changed.
fn pane_boxes(live: &Live) -> Vec<(String, egui::Rect, egui::Rect)> {
    live.app
        .canvas_panes()
        .panes
        .iter()
        .map(|pane| (pane.name.to_string(), pane.rect, pane.body))
        .collect()
}

// ---------------------------------------------------------------------------
// The floor, and the scroll that buys it.
// ---------------------------------------------------------------------------

/// **A row is tall enough for its bars and for its numbers, and the pane
/// scrolls rather than compressing past that.**
///
/// The constant is held to the two measurements it was chosen from rather than
/// to itself: the tile floor the column already keeps, and the height the row's
/// own numbers stack to. A face change that grows the summaries reddens here
/// instead of quietly overprinting a row.
#[test]
fn a_transposed_row_clears_its_own_floor() {
    use brightfield_shell::dashboard::{MIN_COLUMN_TILE_HEIGHT, MIN_ROW_HEIGHT};
    use brightfield_shell::receipt::receipt_extent;

    let numbers = receipt_extent();
    assert!(
        MIN_ROW_HEIGHT >= numbers,
        "a row's floor is {MIN_ROW_HEIGHT} points and its numbers stack to \
         {numbers}"
    );
    const {
        assert!(
            MIN_ROW_HEIGHT >= MIN_COLUMN_TILE_HEIGHT,
            "a row's floor must clear the floor a tile in the column keeps"
        );
    }

    // A window short enough that nine rows at that floor do not fit the pane.
    let mut live = Live::open_at(Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(1440.0, 900.0),
    )));
    live.throw(GridLayout::Charts);

    let rows = live.rows();
    assert_eq!(rows.len(), tile_order().len());
    for row in &rows {
        let (_, plot) = live.beside(row);
        assert!(
            row.cell.height() >= MIN_ROW_HEIGHT - 0.5,
            "{}'s row was drawn {} points tall, under the {MIN_ROW_HEIGHT}-point \
             floor",
            row.name,
            row.cell.height()
        );
        assert!(
            plot.height() >= MIN_COLUMN_TILE_HEIGHT - 0.5,
            "{}'s tile was drawn {} points tall, under the {MIN_COLUMN_TILE_HEIGHT}-point \
             floor",
            row.name,
            plot.height()
        );
        assert!(
            row.stacked > 0.0 && row.stacked <= row.extent,
            "{}'s receipt stacked {} points, outside 0..={}",
            row.name,
            row.stacked,
            row.extent
        );
    }
    let pane = live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew")
        .body;
    let stack = rows.len() as f32 * MIN_ROW_HEIGHT;
    assert!(
        stack > pane.height(),
        "the rows stack to {stack} points in a pane {} tall, so this window \
         makes no claim about scrolling",
        pane.height()
    );
}

// ---------------------------------------------------------------------------
// AC2 — a brush on a row's histogram is a brush on the tile it is.
// ---------------------------------------------------------------------------

impl Live {
    /// A point `fraction` of the way across plot `plot`'s drawn box, at its
    /// middle height — clear of the scale switch at its head.
    fn at(&self, plot: usize, fraction: f32) -> egui::Pos2 {
        let rect = self.app.composed_plot_rects()[plot];
        let point = egui::pos2(rect.left() + rect.width() * fraction, rect.center().y);
        // A row past the pane's foot is clipped away, and a press aimed there
        // lands on chrome: the sweep commits nothing and the reading below is
        // about some other row, or about no row at all. Said here, at the
        // point the gesture is aimed, because the symptom otherwise surfaces
        // as an absent selection several assertions later.
        let pane = self
            .app
            .canvas_panes()
            .pane("grid")
            .expect("the grid pane drew")
            .body;
        assert!(
            pane.contains(point),
            "plot {plot} was laid out at {rect:?} and this sweep presses \
             {point:?}, outside the grid pane {pane:?} — the row is below \
             the fold at this window and the painter clipped it away"
        );
        point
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
}

/// The fixture's own values for one column, straight out of the CSV — the
/// ground truth a narrowing is checked against, so no assertion below compares
/// the engine with itself.
fn fixture_column(column: &str) -> Vec<f64> {
    let text = std::fs::read_to_string(housing()).expect("the fixture reads");
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().expect("a header").split(',').collect();
    let at = header
        .iter()
        .position(|name| *name == column)
        .unwrap_or_else(|| panic!("the fixture has no {column:?} column: {header:?}"));
    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let cell = line.split(',').nth(at).expect("a cell");
            cell.parse::<f64>()
                .unwrap_or_else(|e| panic!("the fixture's {column} cell {cell:?}: {e}"))
        })
        .collect()
}

/// The two bounds a committed interval names, read out of the clause the
/// window says out loud — [`ChartDoc::selection_sql`], the same string the
/// status band paints.
///
/// Read rather than typed: the interval is whatever the sweep inverted through
/// the plot's own scale, so a test that wrote its own bounds would be checking
/// the rows against a brush nobody drew.
fn committed_interval(doc: &ChartDoc, column: &str) -> (f64, f64) {
    let clause = doc
        .selection_sql()
        .expect("the sweep committed a selection");
    assert!(
        clause.contains(column),
        "the committed clause {clause:?} does not name {column:?}"
    );
    let bounds: Vec<f64> = clause
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',')
        .filter_map(|token| token.parse::<f64>().ok())
        .collect();
    assert_eq!(
        bounds.len(),
        2,
        "the committed clause {clause:?} reads {bounds:?}, which is not an \
         interval this test can check rows against"
    );
    (bounds[0].min(bounds[1]), bounds[0].max(bounds[1]))
}

/// **A brush on the coordinate pair's own row narrows the grid, the count and
/// the other rows**, exactly as a brush on any other row does.
///
/// `latitude` has a row at all only because the pair's two columns keep their
/// own histograms beside the joint map, and a row a reader cannot brush is
/// half a row: the analyst who transposes the grid to find where the
/// coordinates lie wants to hold a span of latitude and watch the rest of the
/// screen answer. So the gesture is driven on that row — pointer events on the
/// rect the frame drew, no interaction registered by hand — and every figure
/// is read back **through the document**: the clause the window says out loud,
/// the count the status band states, the rows the grid's own read would list,
/// and the bins another row's histogram draws. None of it asks whether a field
/// was set.
///
/// The ghost is read too and must not move, for
/// `a_brush_on_a_transposed_row_narrows_the_grid_the_count_and_the_other_rows`'s
/// reason: a narrowing that took the unfiltered layer with it would be a
/// re-query of the file rather than a crossfilter.
#[test]
fn a_brush_on_the_latitude_row_narrows_the_grid_the_count_and_the_other_rows() {
    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    let (_, brushed, _) = live.row("latitude");
    let (_, other, _) = live.row("population");
    let ghost_before = plot_bins(live.app.chart_doc_mut(), other, "population");
    let subset_before: f64 = ghost_before.iter().map(|(_, count)| count).sum::<f64>() / 2.0;
    assert!(
        (subset_before - 240.0).abs() < f64::EPSILON,
        "population's two layers hold {subset_before} rows apiece before any \
         brush, where the sample is 240"
    );

    live.brush(brushed, 0.30, 0.62);

    // What the sweep committed, said out loud by the window itself.
    let (lo, hi) = committed_interval(live.doc(), "latitude");
    let values = fixture_column("latitude");
    assert_eq!(values.len(), 240, "the committed sample is 240 rows");
    let inside = values.iter().filter(|v| (lo..=hi).contains(v)).count();
    assert!(
        inside > 0 && inside < 240,
        "the sweep committed [{lo}, {hi}], which holds {inside} of 240 rows — \
         an interval that kept everything, or nothing, would make every \
         narrowing below unreadable"
    );

    // The count the status band states.
    assert_eq!(
        live.doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: inside as u64,
            total: 240
        }),
        "the count under the hero disagrees with the CSV's own count of rows \
         inside the brushed span of latitude"
    );

    // The rows the grid's own read would list.
    let doc = live.app.chart_doc_mut();
    let mark = doc
        .live_dashboard()
        .expect("the opened file has a live dashboard")
        .rows_mark();
    let session = doc
        .live_coordinator()
        .expect("the opened file has a live session")
        .session();
    assert_eq!(
        session
            .step_rows_count(mark, brightfield_engine::RowsAudience::Reader)
            .expect("the grid's own read"),
        inside as u64,
        "the rows the grid would list do not agree with the CSV's own count \
         inside the brushed span of latitude"
    );

    // The other rows' histograms: the subset narrowed and the ghost did not.
    let after = plot_bins(live.app.chart_doc_mut(), other, "population");
    let total_after: f64 = after.iter().map(|(_, count)| count).sum();
    #[allow(clippy::cast_precision_loss)]
    let expected = 240.0 + inside as f64;
    assert!(
        (total_after - expected).abs() < f64::EPSILON,
        "population's two layers hold {total_after} rows between them under \
         the brush, where the ghost's 240 and the subset's {inside} make \
         {expected}"
    );
    assert_ne!(
        after, ghost_before,
        "population's histogram drew the identical bins before and after the \
         sweep — the brush on the latitude row did not reach the other marks"
    );
}

/// **A brush dragged across a transposed row's histogram narrows the rest of
/// the screen**, exactly as the same sweep on the column's tile does.
///
/// The gesture is pointer events on the drawn row — no interaction is
/// registered by hand — and every figure below is read after it: the clause
/// the window says out loud, the count the status band states, the rows the
/// grid's own read would list, and the bins the other rows' histograms draw.
/// The ghost is read too, and it must NOT move: a narrowing that took the
/// unfiltered layer with it would be a re-query of the file rather than a
/// crossfilter.
#[test]
fn a_brush_on_a_transposed_row_narrows_the_grid_the_count_and_the_other_rows() {
    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    let (_, brushed, _) = live.row("median_income");
    let (_, other, _) = live.row("population");
    let ghost_before = plot_bins(live.app.chart_doc_mut(), other, "population");
    let subset_before: f64 = ghost_before.iter().map(|(_, count)| count).sum::<f64>() / 2.0;
    assert!(
        (subset_before - 240.0).abs() < f64::EPSILON,
        "population's two layers hold {subset_before} rows apiece before any \
         brush, where the sample is 240"
    );

    live.brush(brushed, 0.30, 0.62);

    // What the sweep committed, said out loud by the window itself.
    let (lo, hi) = committed_interval(live.doc(), "median_income");
    let values = fixture_column("median_income");
    assert_eq!(values.len(), 240, "the committed sample is 240 rows");
    let inside = values.iter().filter(|v| (lo..=hi).contains(v)).count();
    assert!(
        inside > 0 && inside < 240,
        "the sweep committed [{lo}, {hi}], which holds {inside} of 240 rows — \
         an interval that kept everything, or nothing, would make every \
         narrowing below unreadable"
    );

    // The count the status band states.
    assert_eq!(
        live.doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: inside as u64,
            total: 240
        }),
        "the count under the hero disagrees with the CSV's own count of rows \
         inside the brushed interval"
    );

    // The rows the grid's own read would list.
    let doc = live.app.chart_doc_mut();
    let mark = doc
        .live_dashboard()
        .expect("the opened file has a live dashboard")
        .rows_mark();
    let session = doc
        .live_coordinator()
        .expect("the opened file has a live session")
        .session();
    assert_eq!(
        session
            .step_rows_count(mark, brightfield_engine::RowsAudience::Reader)
            .expect("the grid's own read"),
        inside as u64,
        "the rows the grid would list do not agree with the CSV's own count \
         inside the brushed interval"
    );

    // The other rows' histograms: the subset narrowed and the ghost did not.
    let after = plot_bins(live.app.chart_doc_mut(), other, "population");
    let total_after: f64 = after.iter().map(|(_, count)| count).sum();
    #[allow(clippy::cast_precision_loss)]
    let expected = 240.0 + inside as f64;
    assert!(
        (total_after - expected).abs() < f64::EPSILON,
        "population's two layers hold {total_after} rows between them under \
         the brush, where the ghost's 240 and the subset's {inside} make \
         {expected}"
    );
    assert_ne!(
        after, ghost_before,
        "population's histogram drew the identical bins before and after the \
         sweep — the brush on the row did not reach the other marks"
    );
}

#[test]
fn the_switch_offers_rows_list_charts() {
    let mut live = Live::open();

    assert_eq!(live.app.grid_layout(), GridLayout::Rows);
    assert!(live.rows().is_empty());

    let switch = live.switch();
    assert_eq!(switch.active, GridLayout::Rows);
    let words: Vec<&str> = switch
        .states
        .iter()
        .map(|(state, _)| state.word())
        .collect();
    assert_eq!(words, vec!["rows", "list", "charts"]);

    let painted = live.hover_shapes(switch.rect.center());
    let texts: Vec<String> = shape_texts(&painted);
    for word in ["rows", "list", "charts"] {
        assert!(
            texts.iter().any(|t| t == word),
            "the band painted no {word:?}; it painted {texts:?}"
        );
    }

    live.throw(GridLayout::List);
    assert_eq!(live.app.grid_layout(), GridLayout::List);
    assert_eq!(live.switch().active, GridLayout::List);
    assert!(GridLayout::List.is_columns());
    assert_eq!(live.rows().len(), tile_order().len());

    live.throw(GridLayout::Charts);
    assert_eq!(live.app.grid_layout(), GridLayout::Charts);
    assert_eq!(live.switch().active, GridLayout::Charts);
    assert!(GridLayout::Charts.is_columns());
    assert_eq!(live.rows().len(), tile_order().len());

    live.throw(GridLayout::Rows);
    assert_eq!(live.app.grid_layout(), GridLayout::Rows);
    assert_eq!(live.switch().active, GridLayout::Rows);
    assert!(!GridLayout::Rows.is_columns());
    assert!(live.rows().is_empty());
}

#[test]
fn each_document_keeps_its_own_sort_and_scale() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::one_step::OneStepProtocol;
    use brightfield_shell::startup::{default_layout, opening_boot};
    use brightfield_workbench::persist::{
        self, GridScale, GridSort, LoadOutcome, SortField, LAYOUT_FILE,
    };

    struct CleanDir(std::path::PathBuf);
    impl Drop for CleanDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    hermetic_transposed_home();

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root = CleanDir(
        std::env::temp_dir().join(format!("bf-grid-sort-scale-{}-{nanos}", std::process::id())),
    );
    let dir_a = root.0.join("doc-a");
    let dir_b = root.0.join("doc-b");
    let cfg_dir = root.0.join("config");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&cfg_dir).expect("cfg_dir");

    let csv_a = dir_a.join("housing_a.csv");
    let csv_b = dir_b.join("housing_b.csv");
    std::fs::copy(housing(), &csv_a).expect("copy csv_a");
    std::fs::copy(housing(), &csv_b).expect("copy csv_b");

    let sort_a = GridSort {
        field: SortField::Median,
        descending: true,
    };
    let scale_a = GridScale::Log;
    let sort_b = GridSort {
        field: SortField::Name,
        descending: false,
    };
    let scale_b = GridScale::Symlog;

    let mut win_a = MeridianApp::headless_with_layout(
        Boot::data_file(&csv_a.to_string_lossy()).expect("open a"),
        default_layout(),
        Mode::Light,
    );
    let ctx_a = egui::Context::default();
    win_a.set_grid_layout(GridLayout::List);
    win_a.set_grid_sort(sort_a);
    win_a.set_grid_scale(scale_a);
    win_a
        .save_protocol(&ctx_a)
        .expect("has protocol")
        .expect("save a");
    let layout_path = cfg_dir.join(LAYOUT_FILE);
    win_a
        .flush_layout(&layout_path)
        .expect("flush a")
        .expect("write a");
    let (after_a, outcome) = persist::load(&layout_path, default_layout);
    assert_eq!(outcome, LoadOutcome::Restored);

    let mut win_b = MeridianApp::headless_with_layout(
        Boot::data_file(&csv_b.to_string_lossy()).expect("open b"),
        after_a,
        Mode::Light,
    );
    let ctx_b = egui::Context::default();
    win_b.set_grid_layout(GridLayout::Charts);
    win_b.set_grid_sort(sort_b);
    win_b.set_grid_scale(scale_b);
    win_b
        .save_protocol(&ctx_b)
        .expect("has protocol")
        .expect("save b");
    win_b
        .flush_layout(&layout_path)
        .expect("flush b")
        .expect("write b");

    let (restored, outcome) = persist::load(&layout_path, default_layout);
    assert_eq!(outcome, LoadOutcome::Restored);

    let manifest_a = OneStepProtocol::manifest_path_in(&dir_a);
    let manifest_b = OneStepProtocol::manifest_path_in(&dir_b);
    let spelled_a = manifest_a.to_str().expect("utf-8 a").to_string();
    let spelled_b = manifest_b.to_str().expect("utf-8 b").to_string();

    let mut reopened =
        MeridianApp::headless_with_layout(Boot::empty(), restored.clone(), Mode::Light);
    let rctx = egui::Context::default();
    assert_eq!(reopened.grid_layout(), GridLayout::Rows);
    assert_eq!(reopened.grid_sort(), GridSort::default());
    assert_eq!(reopened.grid_scale(), GridScale::Auto);

    reopened.open_protocol_path(&rctx, &spelled_a);
    assert_eq!(reopened.grid_layout(), GridLayout::List);
    assert_eq!(reopened.grid_sort(), sort_a);
    assert_eq!(reopened.grid_scale(), scale_a);

    reopened.open_protocol_path(&rctx, &spelled_b);
    assert_eq!(reopened.grid_layout(), GridLayout::Charts);
    assert_eq!(reopened.grid_sort(), sort_b);
    assert_eq!(reopened.grid_scale(), scale_b);

    // Updating sort and scale on an already-remembered document without a second Save
    // persists across switching away and back.
    let updated_sort_b = GridSort {
        field: SortField::Valid,
        descending: true,
    };
    reopened.set_grid_sort(updated_sort_b);
    reopened.set_grid_scale(GridScale::Linear);
    reopened.open_protocol_path(&rctx, &spelled_a);
    assert_eq!(reopened.grid_layout(), GridLayout::List);
    assert_eq!(reopened.grid_sort(), sort_a);
    assert_eq!(reopened.grid_scale(), scale_a);

    reopened.open_protocol_path(&rctx, &spelled_b);
    assert_eq!(reopened.grid_layout(), GridLayout::Charts);
    assert_eq!(reopened.grid_sort(), updated_sort_b);
    assert_eq!(reopened.grid_scale(), GridScale::Linear);

    // Direct command-line launch onto A's saved path also restores A's sort and scale.
    let boot_a = opening_boot(Some(&spelled_a), None, Flow::Vertical, None).expect("boot a");
    let direct_a = MeridianApp::headless_with_layout(boot_a, restored, Mode::Light);
    assert_eq!(direct_a.grid_layout(), GridLayout::List);
    assert_eq!(direct_a.grid_sort(), sort_a);
    assert_eq!(direct_a.grid_scale(), scale_a);
}

fn hermetic_transposed_home() {
    static HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let base = std::env::temp_dir().join(format!("bf-transposed-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for sub in ["config", "protocols"] {
            std::fs::create_dir_all(base.join(sub)).expect("scratch home");
        }
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            base.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            base.join("protocols"),
        );
        base
    });
}

#[test]
fn opening_a_fresh_file_resets_layout_sort_and_scale() {
    use brightfield_shell::one_step::OneStepProtocol;
    use brightfield_shell::startup::default_layout;
    use brightfield_workbench::persist::{GridScale, GridSort, SortField};

    hermetic_transposed_home();

    struct CleanDir(std::path::PathBuf);
    impl Drop for CleanDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root = CleanDir(std::env::temp_dir().join(format!(
        "bf-grid-fresh-reset-{}-{nanos}",
        std::process::id()
    )));
    let dir_a = root.0.join("doc-a");
    let dir_fresh = root.0.join("fresh");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    std::fs::create_dir_all(&dir_fresh).expect("dir_fresh");

    let csv_a = dir_a.join("housing_a.csv");
    let csv_fresh = dir_fresh.join("fresh.csv");
    std::fs::copy(housing(), &csv_a).expect("copy csv_a");
    std::fs::copy(housing(), &csv_fresh).expect("copy csv_fresh");

    let sort_a = GridSort {
        field: SortField::Median,
        descending: true,
    };

    let mut win = MeridianApp::headless_with_layout(
        Boot::data_file(&csv_a.to_string_lossy()).expect("open a"),
        default_layout(),
        Mode::Light,
    );
    let ctx = egui::Context::default();
    win.set_grid_layout(GridLayout::List);
    win.set_grid_sort(sort_a);
    win.set_grid_scale(GridScale::Log);
    win.save_protocol(&ctx)
        .expect("has protocol")
        .expect("save a");

    // Open a fresh data file into the same window: must not inherit A's layout, sort, or scale.
    win.open_data_file(&ctx, &csv_fresh.to_string_lossy());
    assert_eq!(
        win.grid_layout(),
        GridLayout::Rows,
        "fresh file inherited previous document's layout"
    );
    assert_eq!(
        win.grid_sort(),
        GridSort::default(),
        "fresh file inherited previous document's sort"
    );
    assert_eq!(
        win.grid_scale(),
        GridScale::Auto,
        "fresh file inherited previous document's scale"
    );

    // Saving the fresh file records defaults, leaving A's saved view untouched.
    win.save_protocol(&ctx)
        .expect("has protocol")
        .expect("save fresh");
    let manifest_a = OneStepProtocol::manifest_path_in(&dir_a);
    win.open_protocol_path(&ctx, &manifest_a.to_string_lossy());
    assert_eq!(win.grid_layout(), GridLayout::List);
    assert_eq!(win.grid_sort(), sort_a);
    assert_eq!(win.grid_scale(), GridScale::Log);

    let manifest_fresh = OneStepProtocol::manifest_path_in(&dir_fresh);
    win.open_protocol_path(&ctx, &manifest_fresh.to_string_lossy());
    assert_eq!(win.grid_layout(), GridLayout::Rows);
    assert_eq!(win.grid_sort(), GridSort::default());
    assert_eq!(win.grid_scale(), GridScale::Auto);
}

// ---------------------------------------------------------------------------
// Chart rows: heading strip, sort order, value strip, quartile ladder, scale note
// ---------------------------------------------------------------------------

impl Live {
    fn throw_scale(&mut self, scale: brightfield_shell::app::GridScale) {
        let at = self
            .doc()
            .grid_scale_switch
            .as_ref()
            .expect("the grid pane header drew a scale switch")
            .states
            .iter()
            .find(|(drawn, _)| *drawn == scale)
            .unwrap_or_else(|| panic!("the scale switch offers no {scale:?} state"))
            .1
            .center();
        self.click(at);
        self.settle();
    }

    fn heading_rect(&self, field: brightfield_shell::app::SortField) -> egui::Rect {
        let strip = self
            .doc()
            .column_heading_strip
            .as_ref()
            .expect("charts mode drew a heading strip");
        strip
            .headings
            .iter()
            .find(|(f, _)| *f == field)
            .unwrap_or_else(|| panic!("heading strip has no {field:?} heading"))
            .1
    }

    fn click_heading(&mut self, field: brightfield_shell::app::SortField) {
        let at = self.heading_rect(field).center();
        self.click(at);
        self.settle();
    }

    fn shapes(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }
}

#[test]
fn charts_mode_draws_a_row_per_column_in_sort_order() {
    use brightfield_shell::app::{GridSort, SortField};
    use brightfield_shell::column_rows::{HEADING_HEIGHT, LADDER_HEIGHT, STRIP_HEIGHT};

    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    let strip = live
        .doc()
        .column_heading_strip
        .as_ref()
        .expect("charts mode drew a sortable heading strip")
        .clone();
    let grid_body = live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("grid pane drew")
        .body;
    assert!(
        (strip.rect.top() - grid_body.top()).abs() < 1.0,
        "heading strip {:?} must sit at top of grid body {grid_body:?}",
        strip.rect
    );
    assert!(
        (strip.rect.height() - HEADING_HEIGHT).abs() < 1.0,
        "heading strip height {} != {HEADING_HEIGHT}",
        strip.rect.height()
    );
    let fields: Vec<SortField> = strip.headings.iter().map(|(f, _)| *f).collect();
    assert_eq!(
        fields,
        vec![
            SortField::Index,
            SortField::Name,
            SortField::Valid,
            SortField::Median,
            SortField::Range,
        ]
    );

    let shapes = live.shapes();
    let painted = shape_texts(&shapes);
    for word in ["index", "name", "valid", "median", "range"] {
        assert!(
            painted.iter().any(|t| t == word),
            "heading strip painted no {word:?} in {painted:?}"
        );
    }
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "charts mode initial"),
        None
    );

    let drawn_rows = live.doc().column_rows_drawn.clone();
    let row_names: Vec<String> = drawn_rows.iter().map(|r| r.column.clone()).collect();
    assert_eq!(row_names, tile_order());

    // Every row has a value strip, a quartile ladder, no x-axis title on its tile,
    // and its tile beside the receipt.
    let plot_rects = live.app.composed_plot_rects();
    for row in &drawn_rows {
        let value_strip = row
            .value_strip
            .as_ref()
            .unwrap_or_else(|| panic!("{} drew no value strip", row.column));
        assert!(
            (value_strip.rect.height() - STRIP_HEIGHT).abs() < 0.5,
            "{} value strip height {} != {STRIP_HEIGHT}",
            row.column,
            value_strip.rect.height()
        );
        assert!(
            value_strip.ticks > 0,
            "{} value strip had 0 ticks",
            row.column
        );
        let ladder = row
            .quartile_ladder
            .as_ref()
            .unwrap_or_else(|| panic!("{} drew no quartile ladder", row.column));
        assert!(
            (ladder.rect.height() - LADDER_HEIGHT).abs() < 0.5,
            "{} ladder height {} != {LADDER_HEIGHT}",
            row.column,
            ladder.rect.height()
        );
        assert!(
            value_strip.rect.top() >= row.tile_rect.bottom() - 0.5
                && ladder.rect.top() >= value_strip.rect.bottom() - 0.5
                && ladder.rect.bottom() <= row.row_rect.bottom() + 0.5,
            "{}: tile={:?}, strip={:?}, ladder={:?}, row={:?}",
            row.column,
            row.tile_rect,
            value_strip.rect,
            ladder.rect,
            row.row_rect
        );

        let plot_idx = live
            .doc()
            .composed
            .plots
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, p)| p.x_column.as_deref() == Some(row.column.as_str()))
            .map(|(idx, _)| idx)
            .unwrap_or_else(|| panic!("no plot for {}", row.column));
        assert_eq!(
            plot_rects[plot_idx], row.tile_rect,
            "composed plot rect for {} disagrees with row tile_rect",
            row.column
        );
        assert_eq!(
            live.doc().composed.plots[plot_idx]
                .axes
                .x
                .and_then(|x| x.title),
            None,
            "{} chart row should draw no x-axis title",
            row.column
        );
    }

    // Setting sort to Median ascending reorders BOTH the rows and the placed tile rects.
    let expected_sorted = vec![
        "longitude",
        "avg_bedrooms",
        "median_house_value",
        "avg_occupancy",
        "median_income",
        "avg_rooms",
        "house_age",
        "latitude",
        "population",
    ];
    live.app.set_grid_sort(GridSort {
        field: SortField::Median,
        descending: false,
    });
    live.settle();
    let sorted_rows = live.doc().column_rows_drawn.clone();
    let sorted_names: Vec<String> = sorted_rows.iter().map(|r| r.column.clone()).collect();
    assert_eq!(sorted_names, expected_sorted);
    let tops: Vec<f32> = sorted_rows.iter().map(|r| r.row_rect.top()).collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]));
    let sorted_plot_rects = live.app.composed_plot_rects();
    for row in &sorted_rows {
        let plot_idx = live
            .doc()
            .composed
            .plots
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, p)| p.x_column.as_deref() == Some(row.column.as_str()))
            .map(|(idx, _)| idx)
            .unwrap();
        assert_eq!(sorted_plot_rects[plot_idx], row.tile_rect);
    }
}

#[test]
fn a_heading_click_sorts_and_a_second_reverses() {
    use brightfield_shell::app::{GridSort, SortField};

    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    let mut alpha = tile_order();
    alpha.sort_by_key(|name| name.to_ascii_lowercase());

    live.click_heading(SortField::Name);
    assert_eq!(
        live.app.grid_sort(),
        GridSort {
            field: SortField::Name,
            descending: false,
        }
    );
    let asc: Vec<String> = live
        .doc()
        .column_rows_drawn
        .iter()
        .map(|r| r.column.clone())
        .collect();
    assert_eq!(asc, alpha);

    // Brushing a row while sorted still targets that column and narrows the grid.
    let (_, income_plot, _) = live.row("median_income");
    live.brush(income_plot, 0.30, 0.62);
    let (lo, hi) = committed_interval(live.doc(), "median_income");
    let inside = fixture_column("median_income")
        .into_iter()
        .filter(|v| (lo..=hi).contains(v))
        .count();
    assert!(inside > 0 && inside < 240);
    assert_eq!(
        live.doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: inside as u64,
            total: 240,
        })
    );

    live.click_heading(SortField::Name);
    assert_eq!(
        live.app.grid_sort(),
        GridSort {
            field: SortField::Name,
            descending: true,
        }
    );
    let mut rev_alpha = alpha;
    rev_alpha.reverse();
    let desc: Vec<String> = live
        .doc()
        .column_rows_drawn
        .iter()
        .map(|r| r.column.clone())
        .collect();
    assert_eq!(desc, rev_alpha);
}

#[test]
fn sorting_on_index_restores_source_order() {
    use brightfield_shell::app::{GridSort, SortField};

    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    live.click_heading(SortField::Name);
    assert_ne!(
        live.doc()
            .column_rows_drawn
            .iter()
            .map(|r| r.column.clone())
            .collect::<Vec<_>>(),
        tile_order()
    );

    live.click_heading(SortField::Index);
    assert_eq!(
        live.app.grid_sort(),
        GridSort {
            field: SortField::Index,
            descending: false,
        }
    );
    let restored: Vec<String> = live
        .doc()
        .column_rows_drawn
        .iter()
        .map(|r| r.column.clone())
        .collect();
    assert_eq!(restored, tile_order());
}

#[test]
fn a_row_carries_a_quartile_ladder_at_the_profiles_quartiles() {
    use brightfield_render::channel::Channel;
    use brightfield_shell::app::GridScale;

    let mut live = Live::open();
    live.throw(GridLayout::Charts);

    let check_column = |live: &Live, col: &str| {
        let row = live
            .doc()
            .column_rows_drawn
            .iter()
            .find(|r| r.column == col)
            .unwrap_or_else(|| panic!("no drawn row for {col}"))
            .clone();
        let ladder = row
            .quartile_ladder
            .as_ref()
            .unwrap_or_else(|| panic!("no quartile ladder for {col}"));
        let facts = live
            .doc()
            .column_facts()
            .get(col)
            .unwrap_or_else(|| panic!("no facts for {col}"))
            .clone();
        let moments = facts
            .moments
            .as_ref()
            .unwrap_or_else(|| panic!("no moments for {col}"));
        let plot_idx = live
            .doc()
            .composed
            .plots
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, p)| p.x_column.as_deref() == Some(col))
            .map(|(i, _)| i)
            .unwrap_or_else(|| panic!("no plot for {col}"));
        let scale = live.doc().composed.plots[plot_idx]
            .scales
            .get(Channel::X)
            .unwrap_or_else(|| panic!("no x scale for {col}"));
        let expected_x = |v: f64| row.tile_rect.left() + scale.map_f64(v) as f32;

        let p5 = moments.p5.expect("p5");
        let p25 = moments.lower_quartile.expect("p25");
        let p75 = moments.upper_quartile.expect("p75");
        let p95 = moments.p95.expect("p95");
        assert!((ladder.p5_x.expect("p5_x") - expected_x(p5)).abs() < 1.0);
        assert!((ladder.p25_x.expect("p25_x") - expected_x(p25)).abs() < 1.0);
        assert!((ladder.median_x.expect("median_x") - expected_x(moments.median)).abs() < 1.0);
        assert!((ladder.p75_x.expect("p75_x") - expected_x(p75)).abs() < 1.0);
        assert!((ladder.p95_x.expect("p95_x") - expected_x(p95)).abs() < 1.0);
        assert!(ladder.p5_x.unwrap() <= ladder.p25_x.unwrap() + 0.1);
        assert!(ladder.p25_x.unwrap() <= ladder.median_x.unwrap() + 0.1);
        assert!(ladder.median_x.unwrap() <= ladder.p75_x.unwrap() + 0.1);
        assert!(ladder.p75_x.unwrap() <= ladder.p95_x.unwrap() + 0.1);
    };

    check_column(&live, "median_income");
    live.throw_scale(GridScale::Log);
    check_column(&live, "population");
    live.throw_scale(GridScale::Symlog);
    check_column(&live, "longitude");
}

#[test]
fn a_log_row_names_its_scale() {
    use brightfield_shell::app::GridScale;

    hermetic_transposed_home();

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("bf-log-row-scale-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let csv = dir.join("skewed.csv");
    let mut rows = String::from("baseline,skewed,signed\n");
    for i in 0..80 {
        let base = 10.0 + f64::from(i);
        let skewed = match i {
            78 => 5000.0,
            79 => 10000.0,
            _ => 1.0 + f64::from(i % 4),
        };
        let signed = f64::from(i) - 30.0;
        rows.push_str(&format!("{base:.1},{skewed:.1},{signed:.1}\n"));
    }
    std::fs::write(&csv, rows).expect("csv writes");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("skewed csv opens");
    let mut live = Live {
        app: MeridianApp::headless(boot, Mode::Light),
        ctx: egui::Context::default(),
        screen: TRANSPOSED_SCREEN,
    };
    live.settle();
    live.throw(GridLayout::Charts);

    // Under auto, skewed positive `skewed` has skew > 3 and says "log x", while `signed` is linear with no note.
    let skewed_row = live
        .doc()
        .column_rows_drawn
        .iter()
        .find(|r| r.column == "skewed")
        .expect("skewed row")
        .clone();
    let (note, note_rect) = skewed_row
        .scale_note
        .clone()
        .expect("skewed under auto names log x");
    assert_eq!(note, "log x");
    assert!(skewed_row.row_rect.contains_rect(note_rect));
    let signed_auto = live
        .doc()
        .column_rows_drawn
        .iter()
        .find(|r| r.column == "signed")
        .expect("signed row");
    assert_eq!(signed_auto.scale_note, None);

    let auto_shapes = live.shapes();
    assert!(
        shape_texts(&auto_shapes).iter().any(|t| t == "log x"),
        "expected painted \"log x\" scale note"
    );
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "auto log x"),
        None
    );

    // Under explicit Log, `signed` (with negatives/zero) falls back and says "linear: has zeros or negatives".
    live.throw_scale(GridScale::Log);
    let signed_log = live
        .doc()
        .column_rows_drawn
        .iter()
        .find(|r| r.column == "signed")
        .expect("signed row")
        .clone();
    let (fallback_note, fallback_rect) = signed_log
        .scale_note
        .clone()
        .expect("signed under log names linear fallback");
    assert_eq!(fallback_note, "linear: has zeros or negatives");
    assert!(signed_log.row_rect.contains_rect(fallback_rect));
    let skewed_under_log = live
        .doc()
        .column_rows_drawn
        .iter()
        .find(|r| r.column == "skewed")
        .expect("skewed row");
    assert_eq!(skewed_under_log.scale_note, None);

    let log_shapes = live.shapes();
    assert!(
        shape_texts(&log_shapes)
            .iter()
            .any(|t| t == "linear: has zeros or negatives"),
        "expected painted fallback scale note"
    );
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "log fallback note"),
        None
    );
    let _ = std::fs::remove_dir_all(&dir);
}

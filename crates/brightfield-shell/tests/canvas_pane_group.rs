//! **The canvas as a pane group**: the map pane, the grid pane beside it,
//! and the count that reads at the map's lower-right.
//!
//! Every claim here is read off a **laid-out frame**, not off a declaration.
//! Whether a pane drew a header band, where its content rect fell, where the
//! hero landed and how far a wheel moved the column are facts about pixels a
//! frame put on a screen; a test that read them out of `arrangement.rs` would
//! be comparing the declaration with itself. `MeridianApp::canvas_panes` is
//! what the frame leaves behind for that, the way `region_rect` is for the
//! regions, and `composed_plot_rects` is where each plot was drawn.
//!
//! No GPU here on purpose. What `MeridianApp::headless` differs from the device
//! path in is the raster: the canvas pane reserves the same box and paints
//! nothing into it, so the layout, the pane split and the gesture routing are
//! the ones the window runs, and the *layout* half of this card is gated
//! without a wgpu adapter. The picture is `tests/dashboard_baseline.rs`'s.
//!
//! # The two panes
//!
//! The map, and the grid pane beside it. The assertion below states the count
//! as a number rather than as an inequality, so a third pane arriving is a
//! change this reports instead of one it absorbs.
//!
//! # Which of them the ledger rail is open for
//!
//! A data file opens as a Protocol of one step, so this window's ledger rail
//! opens **closed to its strip** and the canvas has the rail's other 124
//! points. That is the window the picture is photographed in, and the window
//! the claims about the group's own geometry are read in — [`settled`].

use brightfield_shell::column_header::format_value;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp, CANVAS_PANE_GAP, EVEN_CANVAS_SPLIT};
use brightfield_workbench::arrangement;
use brightfield_workbench::chrome;

/// A table shaped like California Housing: nine numeric columns, two of them a
/// coordinate pair the generator finds by name.
///
/// A committed **sample**, not the dataset — the real Parquet is 16,640 rows
/// and belongs in `open-analytics`, not in this repo's test data. What it
/// shares with the real file is what the layout depends on: the nine column
/// names, their order, a coordinate pair among them, and a tile for every one
/// of the nine — the pair's two included, each beside the joint map.
fn fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv")
}

/// The [`fixture`]'s own columns, in the file's own order, read off its header
/// line.
///
/// **Read rather than written down.** The generator gives every column of this
/// file a tile and adds the coordinate pair's joint map on top, and the map is
/// the hero, so the dashboard holds one plot per column of the table and the
/// map. The number a claim asserts is therefore the table's, and a column
/// added to or taken out of the fixture reddens it rather than a constant
/// standing beside it.
fn fixture_columns() -> Vec<String> {
    let path = fixture();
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

/// The window a settled frame is laid out in.
///
/// 1440 by 900 — the size the composition was drawn at.
const SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

/// A settled window over the fixture, laid out in `screen`, **as it opens**
/// and moved onto its chart: the hero beside the grid.
fn settled(screen: egui::Rect) -> MeridianApp {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    // Three frames, as `tests/region_gate.rs` runs: egui stores a resizable
    // panel's reported size and reads it back on the frame after.
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    show_chart(&mut app, &ctx, &raw);
    app
}

/// Switch a raw single-file window from its calm opening Grid onto its live
/// generated dashboard and split it, for the hero + grid pane group this file tests, collapsing
/// the open inspector rail so the dashboard gets its full split width.
fn show_chart(app: &mut MeridianApp, ctx: &egui::Context, raw: &egui::RawInput) {
    if app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        app.open_queue().ask_verb("show-chart");
        app.open_queue().ask_verb("split-canvas");
        if !app.rail_is_collapsed(arrangement::INSPECTOR_RAIL) {
            app.open_queue().ask_verb("toggle-inspector-rail");
        }
        if app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            app.open_queue().ask_verb("cycle-spine-width");
        }
        for _ in 0..3 {
            let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
        }
    }
}

/// One turn of the wheel, in logical points of travel.
///
/// egui's own note: a single notch on a Logitech wheel into a MacBook arrives
/// as 14 raw points. This is four of them, so a test scrolls a visible
/// distance in a few frames rather than a hairline.
const WHEEL_NOTCH: f32 = 56.0;

/// The window the dashboard baseline is photographed in — derived from the
/// composition, exactly as `capture_png` derives it.
fn baseline_screen() -> egui::Rect {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let (w, h) = boot.window_size();
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))
}

/// **The canvas draws no band of its own above the panes,
/// and the document's name is on screen once.**
///
/// The contract this card is cut from says the panes carry the headers and
/// there is no canvas head band above them. The band survived the first round:
/// the drawn frame still had a full-width band at the head of the canvas
/// carrying `california_housing_sample.csv`, under a locator band that already
/// carries the same string.
///
/// Two readings, because either alone can be satisfied the wrong way. The
/// **geometry** — a band pushes the panes down by `rail_selector_height`, so
/// the panes starting flush with the canvas is what its absence looks like —
/// could be met by a band painted behind them. The **ink** — the file name
/// drawn exactly once across the whole window — could be met by a band that
/// drew a different string. Together they are the claim.
#[test]
fn the_canvas_draws_no_band_of_its_own_above_the_panes() {
    for screen in [baseline_screen(), SCREEN] {
        let app = settled(screen);
        let canvas = app
            .region_rect(arrangement::CANVAS)
            .expect("the canvas drew");
        let group = app.canvas_panes();
        assert_eq!(group.panes.len(), 2, "the group drew its two panes");
        let top = group
            .panes
            .iter()
            .map(|p| p.rect.top())
            .fold(f32::INFINITY, f32::min);
        let gap = top - canvas.top();
        assert!(
            gap < chrome::rail_selector_height(),
            "at {screen:?} the group's panes start {gap} points below the \
             canvas at {canvas:?} — the head band is back, and it is \
             {} points of it",
            chrome::rail_selector_height()
        );
    }

    // …and the ink. The title band above the canvas carries the document's
    // name. What went is a second one, inside the canvas.
    let (mut app, ctx, raw) = settled_window();
    let name = fixture()
        .file_name()
        .expect("the fixture has a name")
        .to_string_lossy()
        .to_string();
    let canvas = app
        .region_rect(arrangement::CANVAS)
        .expect("the canvas drew");
    let inside = drawn_text_in(&mut app, &ctx, &raw, canvas);
    assert!(
        !inside.contains(&name),
        "the canvas drew {name:?} inside its own rect {canvas:?} — the title \
         band above it already carries that string, and the panes below each \
         name their node. Drawn there: {inside:?}"
    );
    let above = drawn_text_in(
        &mut app,
        &ctx,
        &raw,
        egui::Rect::from_min_max(SCREEN.min, egui::pos2(SCREEN.max.x, canvas.top())),
    );
    assert!(
        above.contains(&name),
        "the bands above the canvas do not name the document at all, so the \
         assertion above holds for want of a name rather than for want of a \
         band: {above:?}"
    );
}

/// **Each pane of the group draws its own header band.**
///
/// Counted off the frame: a pane that stopped drawing one, or a pane that
/// vanished from the group, both come out here as a different count. The
/// number is stated rather than bounded, so a third pane arriving is a
/// change this test reports instead of one it absorbs.
#[test]
fn every_pane_of_the_canvas_group_draws_its_own_header_band() {
    let app = settled(SCREEN);
    let group = app.canvas_panes();
    let names: Vec<&str> = group.panes.iter().map(|p| p.name).collect();
    assert_eq!(
        names,
        vec!["map", "grid"],
        "the canvas draws the hero pane and the grid pane beside it, in that \
         order"
    );

    let band = chrome::header_band_height();
    for pane in &group.panes {
        assert!(
            (pane.header.height() - band).abs() < 0.5,
            "the {} pane's header band drew {} points high where `pane_frame` \
             gives one {band}",
            pane.name,
            pane.header.height()
        );
        assert!(
            (pane.header.top() - pane.rect.top()).abs() < 0.5,
            "the {} pane's header band is not at the pane's own head: band {:?}, \
             pane {:?}",
            pane.name,
            pane.header,
            pane.rect
        );
        assert!(
            pane.body.top() >= pane.header.bottom() - 0.5,
            "the {} pane's content rect starts inside its header band, so the \
             band is drawn over the picture rather than above it",
            pane.name
        );
    }
}

/// **The hero pane and the grid pane stand side by side, each the height of
/// the canvas inside its sheet inset, sharing it evenly on a fresh open.**
///
/// The canvas leaves `chrome::sheet_inset` of the window's frame on each of
/// its sides, which is half the gap to the region beside it, and the two
/// panes are the sheets that stand inside that.
///
/// Four ways to fail it and each is its own assertion, so a failure says
/// which: a pane is missing, one of them stops short of that height, the grid
/// is not beside the hero, or the fresh-open split is not even.
///
/// **The even split is read off the two drawn rects, not against
/// [`EVEN_CANVAS_SPLIT`].** Comparing a rect the constant decided against the
/// constant that decided it is the declaration asserting itself — watched
/// pass at 0.62. What is asserted is that the two panes came out the same
/// width; the constant is then checked to be the half this window opens at,
/// which is the one thing about it a measurement cannot say.
///
/// At both windows, because a share that came out of a literal rather than
/// out of the canvas would only show up at the second one.
#[test]
fn the_hero_and_the_grid_split_the_canvas_evenly_side_by_side() {
    for screen in [baseline_screen(), SCREEN] {
        let app = settled(screen);
        let canvas = app
            .region_rect(arrangement::CANVAS)
            .expect("the canvas drew");
        let group = app.canvas_panes();
        let hero = group.pane("map").expect("the hero pane drew");
        let grid = group.pane("grid").expect("the grid pane drew");
        let inside = canvas.shrink(chrome::sheet_inset());

        for (name, pane) in [("hero", hero), ("grid", grid)] {
            assert!(
                (pane.rect.top() - inside.top()).abs() < 0.5
                    && (pane.rect.bottom() - inside.bottom()).abs() < 0.5,
                "at {screen:?} the {name} pane drew {:?} where the canvas \
                 inside its inset spans {} to {}: both panes take the whole \
                 of that height",
                pane.rect,
                inside.top(),
                inside.bottom()
            );
        }
        assert!(
            (hero.rect.left() - inside.left()).abs() < 0.5
                && (grid.rect.right() - inside.right()).abs() < 0.5,
            "at {screen:?} the panes span {} to {} where the canvas inside \
             its inset spans {} to {}",
            hero.rect.left(),
            grid.rect.right(),
            inside.left(),
            inside.right()
        );
        assert!(
            (grid.rect.left() - hero.rect.right() - CANVAS_PANE_GAP).abs() < 0.5,
            "at {screen:?} the grid pane starts at {} where the hero ends at {} \
             — the two stand one pane gap of {CANVAS_PANE_GAP} apart",
            grid.rect.left(),
            hero.rect.right()
        );
        assert!(
            (hero.rect.width() - grid.rect.width()).abs() <= 1.0,
            "at {screen:?} the hero pane drew {} points wide and the grid pane \
             {} — a fresh open splits the canvas evenly",
            hero.rect.width(),
            grid.rect.width()
        );
        assert!(
            (hero.rect.width() + grid.rect.width() + CANVAS_PANE_GAP - inside.width()).abs() < 1.0,
            "at {screen:?} the two panes and the gap between them span {} of \
             the {} inside the canvas's inset: the group leaves none of it \
             unclaimed",
            hero.rect.width() + grid.rect.width() + CANVAS_PANE_GAP,
            inside.width()
        );
    }
    assert!(
        (EVEN_CANVAS_SPLIT - 0.5).abs() < f32::EPSILON,
        "`EVEN_CANVAS_SPLIT` is {EVEN_CANVAS_SPLIT} where a fresh open is \
         declared to be an even one — the measurements above read whatever it \
         says, and this is the value they are supposed to be reading"
    );
}

/// **No pane of the group is called `rows` or `columns` any more.**
///
/// The group is two panes: the hero, and the grid pane. A third pane under
/// either of the old names is the column of tiles or the rows pane coming
/// back, and the geometry test above would not see it: it reads two panes by
/// name and says nothing about a third.
#[test]
fn the_group_draws_two_panes_and_neither_is_called_rows_or_columns() {
    let app = settled(SCREEN);
    let names: Vec<&str> = app.canvas_panes().panes.iter().map(|p| p.name).collect();
    assert_eq!(names, vec!["map", "grid"], "the canvas drew {names:?}");
}

/// **The hero lands exactly on the hero pane's content rect, across.**
///
/// The page is offered a box of *hero + gutter + tile* and told
/// to put the hero at the pane's own content width; a constrained `hconcat`
/// then shares the residual at exactly that split. Two halves of one number,
/// and a laid-out frame is what says whether they agree: get the box wrong by
/// the gutter and the hero comes out narrow with the head of a histogram
/// beside it, get it wrong the other way and the hero's own y-axis is clipped
/// off its pane.
///
/// Read at both windows, because a box that came out of a literal rather than
/// out of the pane would only show up at the second one.
#[test]
fn the_hero_lands_exactly_on_the_hero_panes_content_rect() {
    for screen in [baseline_screen(), SCREEN] {
        let app = settled(screen);
        let group = app.canvas_panes();
        let hero_pane = group.pane("map").expect("the hero pane drew");
        let hero = app.composed_plot_rects()[0];
        assert!(
            (hero.left() - hero_pane.body.left()).abs() < 1.0
                && (hero.right() - hero_pane.body.right()).abs() < 1.0,
            "at {screen:?} the hero spans {}..{} where its pane's content rect \
             is {}..{} — the box the page was offered and the width it was \
             told to take disagree",
            hero.left(),
            hero.right(),
            hero_pane.body.left(),
            hero_pane.body.right()
        );
    }
}

/// **A document that is one picture is drawn as one pane, not a group.**
///
/// The pane group is the shape of a *generated dashboard*; an authored spec is
/// one composition and gets the canvas it always had. Held here because the
/// branch is in the draw path and a frame is the only place it is taken.
#[test]
fn an_authored_spec_still_draws_one_pane() {
    let composed = brightfield_shell::pipeline::compose_spec("../../examples/dashboard.yaml")
        .expect("compose the example dashboard");
    let mut app = MeridianApp::headless(Boot::charts(composed), Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(SCREEN),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    assert!(
        app.canvas_panes().panes.is_empty(),
        "an authored spec drew a pane group: {:?}",
        app.canvas_panes()
    );
}

/// **The map pane holds the whole hero, axes and all**, at the window the
/// baseline is photographed in and at 1440 by 900, and the hero is the one
/// plot composed.
///
/// A hero that took a page taller than its pane would put its x-axis (ticks,
/// labels and the `longitude` title) below the pane and have them clipped
/// away.
///
/// Read off the drawn rect, which is the composition's own placed rect moved
/// by the origin the pane painted the page at.
#[test]
fn the_hero_is_composed_whole_inside_the_map_pane() {
    for screen in [baseline_screen(), SCREEN] {
        let app = settled(screen);
        let group = app.canvas_panes();
        let map = group.pane("map").expect("the map pane drew");
        let placed = app.composed_plot_rects();
        assert_eq!(
            placed.len(),
            fixture_columns().len() + 1,
            "a tile per column of the table and the pair's joint map were \
             chosen, and {} plots were placed",
            placed.len()
        );
        assert_eq!(
            app.chart_doc().composed_plots(),
            1,
            "a tile beside the hero was composed, where no surface draws one"
        );
        let hero = placed[0];
        assert!(
            map.body.contains_rect(hero.shrink(0.5)),
            "at {screen:?} the hero drew {hero:?}, which is not inside the map \
             pane's content rect {:?} — it overflows by {:.1} points at the \
             bottom, and what is down there is the x-axis",
            map.body,
            (hero.bottom() - map.body.bottom()).max(0.0)
        );
    }
}

/// A pointer button event, primary or secondary.
fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

/// **The grid pane says how many of the table's columns are visible on screen.**
///
/// The two figures are asserted against the header cells the table drew and
/// the clips it drew them under, which is where "visible" is a fact rather
/// than a plan: a column counts when its header cell draws whole inside its
/// clip or exposes at least half of its width and at least `min_column_width()`
/// (excluding heavily clipped stubs and bare leading-margin slivers). The count is recomputed here from those rects
/// rather than read from `TableDrawn::on_screen`, so a readout derived from
/// something other than the frame (declared widths, a stale record, or a
/// constant) comes out as a different number.
///
/// **An off-screen column with no readout is the failure this exists for**,
/// and it is the second assertion: the first establishes that at this window
/// some column really is off screen, so the `expect` below is a claim about a
/// note that is missing rather than about a window where none was due.
///
/// At the baseline window, the one the committed picture is taken in.
#[test]
fn the_rows_pane_says_how_many_of_the_tables_columns_are_on_screen() {
    let app = settled(baseline_screen());
    let group = app.canvas_panes();
    let rows = group.pane("grid").expect("the grid pane drew");
    let drawn = app
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("the grid pane's grid laid a table out");

    // The frame's own answer, recomputed from the drawn header rects and
    // clips: whole cells plus partially clipped columns showing at least half
    // of their width and at least `min_column_width()`.
    let min_visible = brightfield_shell::data_grid::min_column_width();
    let visible = drawn
        .header_cells
        .iter()
        .filter(|(_, rect, clip)| {
            let shown = clip.intersect(*rect);
            shown.height() > 0.5
                && shown.width() > 0.5
                && (clip.contains_rect(rect.shrink(0.5))
                    || (shown.width() >= min_visible && shown.width() * 2.0 >= rect.width()))
        })
        .count();
    assert_eq!(
        drawn.columns, HOUSING_COLUMNS,
        "the fixture's table has {} columns, not the {HOUSING_COLUMNS} this \
         test is written against",
        drawn.columns
    );
    assert!(
        visible < drawn.columns,
        "every one of the {} columns fits the grid pane at the baseline \
         window, so there is no readout due and this test would hold with the \
         readout deleted. The pane's content rect is {:?} and the header cells \
         are {:?}",
        drawn.columns,
        rows.body,
        drawn.header_cells
    );
    // And some of them do fit, which is what stops the readout and this test
    // agreeing on a record that says nothing drew at all. Watched fail with
    // `widest_per_column` keeping the first offer `egui_table` makes for each
    // header cell (the one under the zero-width corner region's clip).
    assert!(
        visible > 0,
        "no column of the table drew visibly inside the clip it was drawn \
         under, so the record the readout is built from says the grid put \
         nothing on screen: {:?}",
        drawn.header_cells
    );

    let (rect, note) = group.rows_note.clone().unwrap_or_else(|| {
        panic!(
            "{visible} of the table's {} columns drew visibly and the grid pane \
             said nothing - a reader sees a table cut off at the pane's edge \
             with no sign there is more of it",
            drawn.columns
        )
    });
    assert_eq!(
        note,
        format!("{visible} of {} columns", drawn.columns),
        "the grid pane's readout says {note:?} where the frame drew {visible} of \
         {} columns visibly",
        drawn.columns
    );
    assert!(
        rows.header.contains_rect(rect),
        "the readout drew at {rect:?}, outside the grid pane's header band \
         {:?}",
        rows.header
    );
    assert!(
        rect.right() <= rows.header.right(),
        "the readout at {rect:?} reaches past the trailing end of the band \
         {:?}",
        rows.header
    );
}

/// How many columns the California Housing sample declares. Nine, which is the
/// table's own shape and the reason the grid pane has a readout at all: the
/// pane holds a little over half the canvas's width and the columns at their
/// natural widths do not all fit in it.
const HOUSING_COLUMNS: usize = 9;

/// **The columns the pane cannot fit are reached by scrolling sideways** —
/// which is what makes the readout a readout rather than an apology.
///
/// A wheel with a horizontal component over the grid pane, then the same
/// header cells read again: the last column, which the pane cut off before,
/// draws whole afterwards. Asserted as a change in *which* columns are whole
/// rather than as a scroll offset, because the offset is `egui_table`'s and
/// what the reader gets is the column.
#[test]
fn the_rows_grid_scrolls_sideways_to_a_column_the_pane_cannot_fit() {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(baseline_screen()),
        ..Default::default()
    };
    let frame = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let mut input = raw.clone();
        input.events = events;
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..3 {
        frame(&mut app, Vec::new());
    }
    show_chart(&mut app, &ctx, &raw);

    let whole_now = |app: &MeridianApp| -> Vec<usize> {
        app.chart_doc()
            .grid_drawn()
            .expect("the grid pane's grid laid a table out")
            .header_cells
            .iter()
            .filter(|(_, rect, clip)| clip.contains_rect(rect.shrink(0.5)))
            .map(|(col, _, _)| *col)
            .collect()
    };
    let before = whole_now(&app);
    let last = HOUSING_COLUMNS - 1;
    assert!(
        !before.contains(&last),
        "the table's last column already drew whole at {before:?}, so nothing \
         below is a claim about reaching one that did not"
    );

    let over = app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew")
        .body
        .center();
    frame(&mut app, vec![egui::Event::PointerMoved(over)]);
    for _ in 0..12 {
        frame(
            &mut app,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-WHEEL_NOTCH, 0.0),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            }],
        );
    }
    for _ in 0..6 {
        frame(&mut app, Vec::new());
    }
    let after = whole_now(&app);
    assert!(
        after.contains(&last),
        "after scrolling the grid pane sideways the whole columns are {after:?} \
         and the table's last one is not among them — the grid does not scroll \
         across, so the columns the readout counts out are unreachable"
    );
    assert_ne!(
        before, after,
        "the same columns drew whole before and after the sideways scroll"
    );
}

// ---------------------------------------------------------------------------
// The grid pane under a brush — what the table lists, off the drawn frame.
// ---------------------------------------------------------------------------

/// [`settled`] at [`SCREEN`], with its context and input kept for the frames
/// a test drives after it.
fn settled_window() -> (MeridianApp, egui::Context, egui::RawInput) {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(SCREEN),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    show_chart(&mut app, &ctx, &raw);
    (app, ctx, raw)
}

/// Every string the next frame hands the painter inside `rect`.
///
/// The galleys, not a document field: what a table LISTS is what a reader sees
/// in it, and a cache the pane holds is not that. `one_step_protocol.rs` reads
/// its ledger strip the same way and for the same reason.
fn drawn_text_in(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    rect: egui::Rect,
) -> Vec<String> {
    let out = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    let mut text = Vec::new();
    for clipped in &out.shapes {
        collect_text_in(&clipped.shape, rect, &mut text);
    }
    text
}

fn drawn_cells_in(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    rect: egui::Rect,
) -> Vec<(egui::Pos2, String)> {
    let out = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    let mut cells = Vec::new();
    for clipped in &out.shapes {
        // **Only what the reader can see.** A shape painted under a clip
        // that does not show it is no cell of the table, whatever window
        // position it carries.
        let mut found = Vec::new();
        collect_cells_in(&clipped.shape, rect, &mut found);
        cells.extend(
            found
                .into_iter()
                .filter(|(pos, _)| clipped.clip_rect.contains(*pos)),
        );
    }
    cells
}

fn collect_cells_in(
    shape: &egui::epaint::Shape,
    rect: egui::Rect,
    into: &mut Vec<(egui::Pos2, String)>,
) {
    match shape {
        egui::epaint::Shape::Text(t) if rect.contains(t.pos) => {
            into.push((t.pos, t.galley.text().to_string()));
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_cells_in(s, rect, into);
            }
        }
        _ => {}
    }
}

fn collect_text_in(shape: &egui::epaint::Shape, rect: egui::Rect, into: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(t) if rect.contains(t.pos) => {
            into.push(t.galley.text().to_string());
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text_in(s, rect, into);
            }
        }
        _ => {}
    }
}

/// **The rows the pane DREW**, one map per row: column name to cell text.
///
/// Read off the galleys and their positions, bucketed into columns by the
/// header cell rects the table reported — so this is what a reader sees, and it
/// survives the pane scrolling sideways or fitting a different number of
/// columns. The header row is the row whose cells are the column names; every
/// other row is data.
fn drawn_rows(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    rect: egui::Rect,
) -> Vec<std::collections::BTreeMap<String, String>> {
    let cells = drawn_cells_in(app, ctx, raw, rect);
    let drawn = app
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("the grid pane's grid laid a table out");
    let columns: Vec<egui::Rect> = drawn.header_cells.iter().map(|(_, r, _)| *r).collect();
    let column_at = |x: f32| -> Option<usize> {
        columns
            .iter()
            .position(|r| x >= r.left() - 0.5 && x <= r.right() + 0.5)
    };
    // **The header band is not a row.** Where the table draws the column
    // header band, one header cell paints a name, a glyph, a valid share, a
    // range and — at the full density — the statistics, each on its own line;
    // bucketing those by y would read six rows of column facts as six rows of
    // the table. The band's own cells say exactly where that text is, so this
    // drops what falls inside them and keeps the body.
    let band: Vec<egui::Rect> = drawn.band.iter().map(|cell| cell.cell).collect();
    // Nor is the row at the grid's foot, which holds the fields and the count.
    let foot = app.chart_doc().foot_drawn().map(|f| f.rect);
    let in_the_band = |pos: egui::Pos2| {
        band.iter().any(|r| r.contains(pos)) || foot.is_some_and(|f| f.contains(pos))
    };

    // The header row names the columns; it is the row whose cells are drawn
    // from `HOUSING_HEADERS` rather than from the data. Found rather than
    // assumed to be first: the sticky header is painted after the body. Under
    // the band the names come off the band's record instead, because the band
    // is what drew them.
    let mut by_row: std::collections::BTreeMap<i64, Vec<(usize, String)>> =
        std::collections::BTreeMap::new();
    for (pos, text) in cells {
        if in_the_band(pos) {
            continue;
        }
        let Some(col) = column_at(pos.x) else {
            continue;
        };
        by_row
            .entry((pos.y * 10.0).round() as i64)
            .or_default()
            .push((col, text));
    }
    let names: std::collections::BTreeMap<usize, String> = if drawn.band.is_empty() {
        by_row
            .values()
            .find(|row| {
                row.iter()
                    .all(|(_, t)| HOUSING_HEADERS.contains(&t.as_str()))
            })
            .expect("the table drew its header row")
            .iter()
            .map(|(c, t)| (*c, t.clone()))
            .collect()
    } else {
        drawn
            .band
            .iter()
            .map(|cell| (cell.column, cell.name.clone()))
            .collect()
    };

    by_row
        .into_values()
        .filter(|row| {
            !row.iter()
                .all(|(_, t)| HOUSING_HEADERS.contains(&t.as_str()))
        })
        .map(|row| {
            row.into_iter()
                .filter_map(|(c, t)| names.get(&c).map(|n| (n.clone(), t)))
                .collect()
        })
        .collect()
}

/// The fixture's column names, in file order.
const HOUSING_HEADERS: [&str; 9] = [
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

/// The fixture as rows of `name -> value`, read straight out of the CSV.
///
/// **The independent oracle.** Every other figure below comes through DuckDB;
/// this one comes from the file, so "the table lists only rows inside the
/// brush" is checked against the data rather than against a second query that
/// would agree with the first whatever either of them did.
fn fixture_rows() -> Vec<std::collections::BTreeMap<String, f64>> {
    let text = std::fs::read_to_string(fixture()).expect("the fixture reads");
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().expect("a header").split(',').collect();
    assert_eq!(header, HOUSING_HEADERS, "the fixture's columns moved");
    lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            l.split(',')
                .enumerate()
                .map(|(i, c)| {
                    (
                        header[i].to_string(),
                        c.parse::<f64>().unwrap_or_else(|e| {
                            panic!("the fixture's {} cell {c:?}: {e}", header[i])
                        }),
                    )
                })
                .collect()
        })
        .collect()
}

/// The one fixture row whose drawn cells are `drawn`, by value on every column
/// the pane drew.
///
/// Panics when none matches (the table listed something the file does not hold)
/// and when several do (the fixture has duplicate rows on those columns, so the
/// oracle cannot say which row was listed and nothing below would mean
/// anything).
fn fixture_row_for(
    rows: &[std::collections::BTreeMap<String, f64>],
    drawn: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, f64> {
    let matches: Vec<&std::collections::BTreeMap<String, f64>> = rows
        .iter()
        .filter(|row| {
            // A cell shows an integer as it is and a double rounded to two
            // places, so a drawn text matches a file value it equals or the
            // file value written by the grid's own rule.
            drawn.iter().all(|(name, text)| {
                row.get(name).is_some_and(|f| {
                    text.parse::<f64>().is_ok_and(|v| (f - v).abs() < 1e-9)
                        || *text == format_value(*f)
                })
            })
        })
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "the drawn row {drawn:?} matches {} rows of the fixture — 0 means the \
         table listed something the file does not hold, more than 1 means the \
         oracle cannot say which row it is",
        matches.len()
    );
    matches[0].clone()
}

/// **The grid pane lists the rows the brush selects, and goes back when it is
/// cleared.**
///
/// The behaviour the whole card is for, read off the drawn frame at both ends.
/// It failed before this branch's second round in a way no criterion here
/// caught: the pane read depth-first mark 0, which on a generated dashboard is
/// the hero's GHOST layer — `data: { from: opened }`, no `filterBy:` — so the
/// table beside the map listed all 240 rows while the marks outside the brush
/// went grey and the status band said 45 were selected.
///
/// **The contributor is the hero's own plot path**, off the composition, and
/// that is the half a weaker fixture loses. The generated selection is
/// `select: crossfilter`, so a brush the hero published is dropped by the
/// hero's own layers: asking the subset layer as `RowsAudience::Plot` answers
/// 240 under this very brush. The assertion below checks that directly, so a
/// selection that stopped self-excluding reddens here rather than quietly
/// making the rest of the test pass for the wrong reason.
///
/// Three claims, none of them a count the pane reported about itself:
///
/// 1. the drawn cells change, and change to the rows inside the brush —
///    checked against [`fixture_rows`], the CSV, not a second query;
/// 2. the count the engine reports for the filtered layer at
///    `RowsAudience::Reader` agrees with the CSV's own count of rows inside
///    the interval;
/// 3. clearing the selection restores the frame byte for byte.
#[test]
fn the_rows_pane_lists_the_rows_the_brush_selects() {
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::{RowsAudience, SqlPredicate};
    use brightfield_spec::analysis::ComponentPath;
    use brightfield_sql::ir::ScalarValue;

    // A west-of-the-valley strip, chosen so that plenty of rows fall each side
    // of it: an interval that kept everything, or nothing, would make the
    // narrowing unreadable.
    const LO: f64 = -122.5;
    const HI: f64 = -121.5;

    let file = fixture_rows();
    assert_eq!(file.len(), 240, "the committed sample is 240 rows");
    let inside: Vec<&std::collections::BTreeMap<String, f64>> = file
        .iter()
        .filter(|r| {
            let lon = r["longitude"];
            (LO..=HI).contains(&lon)
        })
        .collect();
    assert_eq!(
        inside.len(),
        45,
        "the CSV holds 45 rows between {LO} and {HI} of longitude"
    );

    let (mut app, ctx, raw) = settled_window();
    let pane = app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew")
        .body;
    let before = drawn_rows(&mut app, &ctx, &raw, pane);
    // 9, not 10: the compact column header band gained a 13-point row of its
    // own (a distinct-count caption below the range), and the grid pane's own
    // rect is a fixed share of the canvas's height regardless of the band's
    // extent — so the same window now leaves the body one row of the dense
    // 20-point rung shorter. Still comfortably enough to read a narrowing off,
    // which is what the assertion below exists to guard.
    assert!(
        before.len() >= 9,
        "the grid pane drew {} rows at {SCREEN:?}, too few to read a change off",
        before.len()
    );
    assert!(
        before
            .iter()
            .any(|d| !(LO..=HI).contains(&fixture_row_for(&file, d)["longitude"])),
        "every row the pane lists at rest is already inside the brush's \
         interval, so narrowing to it would change nothing and the claim below \
         would hold on a pane that ignores the selection"
    );

    let hero = ComponentPath(app.chart_doc().composed.plots[0].path.clone());
    assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
        name: brightfield_shell::dashboard::SELECTION.to_string(),
        contributor: hero.clone(),
        predicate: SqlPredicate::Interval {
            column: "longitude".to_string(),
            lo: ScalarValue::Float(LO),
            hi: ScalarValue::Float(HI),
            meta: None,
        },
    }));
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }

    // What the engine holds, at the three readings that matter.
    let doc = app.chart_doc_mut();
    let mark = doc
        .live_dashboard()
        .expect("the opened file has a live dashboard")
        .rows_mark();
    assert_eq!(
        mark, 2,
        "the hero's countries backdrop is mark 0, its ghost is mark 1, and its subset is mark 2"
    );
    let session = doc
        .live_coordinator()
        .expect("the opened file has a live session")
        .session();
    assert_eq!(
        session
            .step_rows_count(1, RowsAudience::Reader)
            .expect("ghost"),
        240,
        "the ghost layer declares no `filterBy:`, so it holds the whole file \
         under any brush — a pane reading it lists 240 rows for ever"
    );
    assert_eq!(
        session
            .step_rows_count(mark, RowsAudience::Plot)
            .expect("subset as the plot"),
        240,
        "the subset layer asked as its own plot answers the whole file too, \
         because crossfilter drops the clause this plot published. If this is \
         45 the selection is no longer self-excluding and the rest of this \
         test passes without exercising the defect"
    );
    assert_eq!(
        session
            .step_rows_count(mark, RowsAudience::Reader)
            .expect("subset as a reader"),
        inside.len() as u64,
        "the filtered layer read as a reader must agree with the CSV's own \
         count of rows inside the interval"
    );
    assert_eq!(
        app.chart_doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: 45,
            total: 240
        }),
        "the status band's own figures come off the same two readings, so a \
         band saying `240 of 240 rows` under this brush is the same defect one \
         surface along"
    );

    // …and what the pane DREW.
    let after = drawn_rows(&mut app, &ctx, &raw, pane);
    assert_ne!(
        before, after,
        "the grid pane drew the identical cells before and after the brush — \
         the table beside the map does not follow the selection"
    );
    assert!(!after.is_empty(), "the pane drew no rows after the brush");
    for drawn in &after {
        let lon = fixture_row_for(&file, drawn)["longitude"];
        assert!(
            (LO..=HI).contains(&lon),
            "the pane lists a row at longitude {lon}, outside the brushed \
             [{LO}, {HI}]: {drawn:?}"
        );
    }

    // Clearing it puts the whole table back.
    assert!(app
        .chart_doc_mut()
        .apply_interaction(Interaction::ClearSelect {
            name: brightfield_shell::dashboard::SELECTION.to_string(),
            contributor: hero,
        }));
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    assert_eq!(
        drawn_rows(&mut app, &ctx, &raw, pane),
        before,
        "retracting the brush left the pane on the brushed rows — the read \
         follows the interaction state in one direction only"
    );
    assert_eq!(
        app.chart_doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: 240,
            total: 240
        }),
    );
}

// ---------------------------------------------------------------------------
// The column header band, beneath the hero — the compact density.
// ---------------------------------------------------------------------------

/// **The grid pane beneath the hero draws the band at the compact
/// density.**
///
/// Per visible column: the finetype glyph and the name, the validity band with
/// its valid share at the trailing end, the rug and the range — and none of
/// the rows the full density adds. Read off the record the table left behind
/// and then off the galleys the frame painted, because either alone can be
/// satisfied the wrong way: a record filled in by a function that paints
/// nothing, or a paint whose text lands somewhere the reader is not.
///
/// The counts are the fixture's own. Every cell of
/// `tests/data/california_housing_sample.csv` parses as a number, so no column
/// has a missing row and the count reads `100% valid` on all nine —
/// [`fixture_rows`] is what says so, and it panics rather than skipping a cell
/// it cannot parse.
#[test]
fn the_grid_beneath_the_hero_draws_the_compact_band() {
    let (mut app, ctx, raw) = settled_window();
    let drawn = app
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("the grid pane's grid laid a table out");

    assert!(
        !drawn.band.is_empty(),
        "the grid pane drew no band at all — the plain header is back, or the \
         density never reached the item"
    );
    assert_eq!(
        drawn.band.len(),
        drawn.header_cells.len(),
        "the band drew {} cells against {} header cells: the record is \
         carrying `egui_table`'s several offers per cell rather than one \
         reduced entry per column",
        drawn.band.len(),
        drawn.header_cells.len()
    );

    let rows = fixture_rows();
    assert_eq!(rows.len(), 240, "the fixture's row count moved");
    for cell in &drawn.band {
        assert_eq!(
            cell.density,
            brightfield_shell::column_header::GridDensity::Compact,
            "beneath the hero the band is compact: {cell:?}"
        );
        assert!(
            HOUSING_HEADERS.contains(&cell.name.as_str()),
            "the band names a column the fixture does not have: {}",
            cell.name
        );
        let want_glyph = if matches!(cell.name.as_str(), "latitude" | "longitude") {
            "current-location"
        } else {
            "hash"
        };
        assert_eq!(
            cell.glyph, want_glyph,
            "every column of this fixture is a number, and two of them are a \
             coordinate pair, so the glyph is hash or current-location — {} \
             drew {:?}",
            cell.name, cell.glyph
        );
        assert_eq!(
            cell.count_text, "100% valid",
            "{} has no empty cell in the file, so its validity share reads \
             `100% valid`",
            cell.name
        );
        assert_eq!(cell.missing, 0, "{}", cell.name);
        assert_eq!(cell.valid, 240, "{}", cell.name);
        assert!(
            cell.missing_mark.is_none(),
            "a 100% valid compact column draws no amber mark: {cell:?}"
        );
        assert!(
            !cell.bars.is_empty(),
            "the compact band draws distribution bars for numeric columns: {cell:?}"
        );
        assert!(
            cell.hover_text.contains("100% valid"),
            "the compact band carries valid share on hover: {:?}",
            cell.hover_text
        );
        assert!(
            cell.range.is_some(),
            "the compact band states the range: {cell:?}"
        );
        assert!(
            cell.leaf.is_none() && cell.storage.is_none() && cell.stats.is_none(),
            "the compact band has room for none of the rows the full density \
             adds — no leaf, no storage, no statistics: \
             {cell:?}"
        );
    }

    // …and the ink. The strings the record claims, found among the galleys the
    // frame painted inside the band's own cells.
    let cells: Vec<egui::Rect> = drawn.band.iter().map(|cell| cell.cell).collect();
    let band_rect = cells
        .iter()
        .copied()
        .reduce(|a, b| a.union(b))
        .expect("the band drew cells");
    let painted: Vec<String> = drawn_cells_in(&mut app, &ctx, &raw, band_rect)
        .into_iter()
        .filter(|(pos, _)| cells.iter().any(|r| r.contains(*pos)))
        .map(|(_, text)| text)
        .collect();
    let first = drawn
        .band
        .first()
        .expect("the band drew at least one column");
    let (min, max) = first.range.clone().expect("the first column's range");
    for wanted in [first.name.clone(), min, max] {
        assert!(
            painted.contains(&wanted),
            "the record says the band drew {wanted:?} and no galley inside its \
             cells carries it. Painted there: {painted:?}"
        );
    }
    assert!(
        !painted.contains(&first.count_text),
        "compact band keeps valid share on hover rather than painting {} at rest",
        first.count_text
    );
}

/// **The band scrolls with its columns and not with its rows.**
///
/// A horizontal wheel over the grid pane moves the band's cells by exactly
/// what it moves the body's cells by; a vertical wheel over the same pane
/// moves the body and leaves the band where it is. Both halves read rects off
/// laid-out frames, and each states its own guard: a horizontal scroll that
/// moved nothing would satisfy "they moved together", and a vertical scroll
/// that moved nothing would satisfy "the band stayed put".
///
/// Driven over the pane group rather than over the grid view because that is
/// where a competitor for the wheel exists — with the pointer over the rows
/// pane `over_columns` is false, so the page does not take the wheel and
/// `egui_table` gets it.
#[test]
fn the_band_scrolls_with_its_columns_and_not_with_its_rows() {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(baseline_screen()),
        ..Default::default()
    };
    let frame = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let mut input = raw.clone();
        input.events = events;
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..3 {
        frame(&mut app, Vec::new());
    }
    show_chart(&mut app, &ctx, &raw);

    /// Where each band cell the reader can see is, this frame.
    ///
    /// **Visible ones only.** A column scrolled entirely off the left is still
    /// offered to the delegate, under a region whose clip shows nothing, and
    /// the reduction that keeps the widest visible slice has nothing to choose
    /// between two offers that both show zero — so it keeps the first, whose
    /// rect is the untranslated one. That is the record behaving as designed
    /// for a column nobody can see, and comparing it would be comparing two
    /// frames' arbitrary tie-breaks rather than a scroll.
    fn band_lefts(app: &MeridianApp) -> std::collections::BTreeMap<String, egui::Rect> {
        app.chart_doc()
            .grid_drawn()
            .expect("the grid pane's grid laid a table out")
            .band
            .iter()
            .filter(|cell| cell.clip.intersect(cell.cell).width() > 0.5)
            .map(|cell| (cell.name.clone(), cell.cell))
            .collect()
    }

    let pane = app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew")
        .body;
    // The body's own cells, by the text they carry — the reference the band's
    // movement is compared against. Read below the band so the band's own
    // galleys are not in it.
    // Above the row at the grid's foot, which does not scroll with the table.
    let foot_top = app
        .chart_doc()
        .foot_drawn()
        .map_or(pane.bottom(), |f| f.rect.top());
    let body_rect = egui::Rect::from_min_max(
        egui::pos2(pane.left(), pane.top() + 200.0),
        egui::pos2(pane.right(), foot_top),
    );
    // **Keyed by the text AND the row it was drawn in.** A value the table
    // holds twice — `4.04` in two of the grid pane's nine columns — is one
    // entry in a map keyed by the text alone, and which of the two cells that
    // entry is can differ before and after the scroll: the difference between
    // those two positions is not a distance anything travelled. Measured
    // twice, at -9.875 points and at +327.25, beside the -334 every other cell
    // moved. A row's own top does not move under a **sideways** scroll, so the
    // row identifies the cell across the two frames; a key that still repeats
    // inside one frame — the same value twice in one row — is dropped, because
    // there is nothing to tell those two apart either.
    let body_cells = |app: &mut MeridianApp| -> std::collections::BTreeMap<String, egui::Pos2> {
        let drawn = drawn_cells_in(app, &ctx, &raw, body_rect);
        let key = |pos: &egui::Pos2, text: &str| format!("{text} in the row at {:.0}", pos.y);
        let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for (pos, text) in &drawn {
            *seen.entry(key(pos, text)).or_default() += 1;
        }
        drawn
            .iter()
            .filter(|(pos, text)| seen.get(&key(pos, text)) == Some(&1))
            .map(|(pos, text)| (key(pos, text), *pos))
            .collect()
    };

    let over = pane.center();
    frame(&mut app, vec![egui::Event::PointerMoved(over)]);
    let before_band = band_lefts(&app);
    let before_body = body_cells(&mut app);
    assert!(
        !before_band.is_empty() && !before_body.is_empty(),
        "nothing was laid out to compare: {before_band:?} / {before_body:?}"
    );

    // ----- sideways -----
    // A few notches: enough to move the band, and few enough that a column
    // the pane showed before is still in it after, at this pane's width.
    for _ in 0..3 {
        frame(
            &mut app,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-WHEEL_NOTCH, 0.0),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            }],
        );
    }
    // Settled until the scroll's easing has run out, and the band read off
    // the frame the body's cells were drawn in.
    for _ in 0..30 {
        frame(&mut app, Vec::new());
    }
    let after_body = body_cells(&mut app);
    let after_band = band_lefts(&app);

    let band_moved: Vec<(String, f32)> = before_band
        .iter()
        .filter_map(|(name, rect)| {
            after_band
                .get(name)
                .map(|now| (name.clone(), now.left() - rect.left()))
        })
        .collect();
    assert!(
        !band_moved.is_empty(),
        "no column of the band drew both before and after the sideways scroll, \
         so there is nothing to compare"
    );
    let dx = band_moved[0].1;
    assert!(
        dx < -1.0,
        "the sideways wheel moved the band by {dx} points, so nothing below is \
         a claim about a scroll: {band_moved:?}"
    );
    assert!(
        band_moved.iter().all(|(_, d)| (d - dx).abs() < 0.5),
        "the band's cells moved by different amounts: {band_moved:?}"
    );
    let body_moved: Vec<(String, f32)> = before_body
        .iter()
        .filter_map(|(text, pos)| {
            after_body
                .get(text)
                .map(|now| (text.clone(), now.x - pos.x))
        })
        .collect();
    assert!(
        !body_moved.is_empty(),
        "no body cell drew both before and after the sideways scroll"
    );
    assert!(
        body_moved.iter().all(|(_, d)| (d - dx).abs() < 0.5),
        "the band moved {dx} points sideways and the body's cells moved \
         {body_moved:?} — the header does not travel with its columns"
    );

    // ----- downwards -----
    let before_band = band_lefts(&app);
    let before_body = body_cells(&mut app);
    for _ in 0..12 {
        frame(
            &mut app,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -WHEEL_NOTCH),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            }],
        );
    }
    for _ in 0..6 {
        frame(&mut app, Vec::new());
    }
    let after_band = band_lefts(&app);
    let after_body = body_cells(&mut app);
    assert_ne!(
        before_body.keys().collect::<Vec<_>>(),
        after_body.keys().collect::<Vec<_>>(),
        "the vertical wheel listed the same rows before and after, so the \
         table did not scroll and the claim below holds for want of a scroll"
    );
    for (name, rect) in &before_band {
        let now = after_band
            .get(name)
            .unwrap_or_else(|| panic!("{name} left the band on a vertical scroll"));
        assert!(
            (now.left() - rect.left()).abs() < 0.5 && (now.top() - rect.top()).abs() < 0.5,
            "the vertical scroll moved {name}'s band cell from {rect:?} to \
             {now:?} — the band is scrolling with the rows"
        );
    }
}

// ---------------------------------------------------------------------------
// The edge between the panes, dragged and remembered
// ---------------------------------------------------------------------------

/// A scratch directory that removes itself, so a failing run cannot poison the
/// next one with a layout file it left behind.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "brightfield-canvas-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Self(dir)
    }

    fn file(&self) -> std::path::PathBuf {
        self.0.join(brightfield_workbench::persist::LAYOUT_FILE)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A window over [`fixture`], laid out in `screen` and settled, over `layout`.
///
/// [`settled`]'s twin for the persistence claims: the same three frames, over
/// an arrangement the caller supplies rather than the built-in default, which
/// is what makes "and it came back" askable.
fn settled_over(
    screen: egui::Rect,
    layout: brightfield_workbench::persist::SavedLayout,
) -> (MeridianApp, egui::Context, egui::RawInput) {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless_with_layout(boot, layout, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    show_chart(&mut app, &ctx, &raw);
    (app, ctx, raw)
}

/// Where the frame last drew the edge between the two panes — the middle of
/// the pane gap, which is where the grab zone is centred.
///
/// Read off the drawn rects rather than computed from the split, so a test
/// aiming at it aims at the pixels a reader would.
fn drawn_edge(app: &MeridianApp) -> f32 {
    let group = app.canvas_panes();
    let hero = group.pane("map").expect("the hero pane drew");
    let grid = group.pane("grid").expect("the grid pane drew");
    (hero.rect.right() + grid.rect.left()) / 2.0
}

/// The width the frame last drew the hero pane at.
fn hero_width(app: &MeridianApp) -> f32 {
    app.canvas_panes()
        .pane("map")
        .expect("the hero pane drew")
        .rect
        .width()
}

/// How far `the_dragged_pane_edge_comes_back_on_the_next_open` moves the edge,
/// in logical points — leftwards, so the grid pane gets wider.
///
/// Big enough that the hero pane could not have landed here by rounding, and
/// small enough that it stays well clear of `min_canvas_pane_width`, so what
/// is asserted is the drag rather than the clamp. The clamp is
/// `neither_pane_can_be_dragged_shut`'s.
const DRAG: f32 = 180.0;

/// Press on the edge, drag it to `to`, release, and settle.
///
/// Five frames rather than one, and each of them is load-bearing: egui decides
/// a press has become a *drag* from the distance travelled since the button
/// went down, so the press and the move cannot share a frame; and the split a
/// drag writes is read by `canvas_pane_rects` on the frame **after** the one
/// that wrote it, so the caller needs a frame drawn at the new split before it
/// reads the panes back.
fn drag_the_edge(app: &mut MeridianApp, ctx: &egui::Context, raw: &egui::RawInput, to: f32) {
    let from = drawn_edge(app);
    let y = app
        .canvas_panes()
        .pane("map")
        .expect("the hero pane drew")
        .rect
        .center()
        .y;
    let (start, end) = (egui::pos2(from, y), egui::pos2(to, y));
    let mut frame = |events: Vec<egui::Event>| {
        let mut input = raw.clone();
        input.events = events;
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    frame(vec![egui::Event::PointerMoved(start)]);
    frame(vec![button(start, egui::PointerButton::Primary, true)]);
    frame(vec![egui::Event::PointerMoved(end)]);
    frame(vec![button(end, egui::PointerButton::Primary, false)]);
    frame(Vec::new());
}

/// **The edge between the hero pane and the grid pane drags, and where it was
/// dragged to is where the next open draws it.**
///
/// The whole round trip, through the machinery the live host uses and no
/// shortcut around it: a real frame's press on the edge, the shell's own
/// `flush_layout`, `persist::load` off the file that landed on disk, and a
/// second window built on what came back. What is read at each end is
/// `canvas_panes` — the rect the frame **drew** the hero pane at — rather than
/// `canvas_split`, so a field that was set but did not reach the arithmetic
/// fails here.
///
/// Three claims, three assertions, because a failure should say which:
///
/// - the drag moved the edge, and moved it as far as the pointer went (the
///   hero pane lost exactly [`DRAG`] points, so the edge tracks the cursor
///   rather than merely responding to it);
/// - the file that was written is a file that loads — `LoadOutcome::Restored`,
///   not the `Corrupt` an incompatible shape produces;
/// - the second window drew the hero at the dragged width, and not at the
///   even one it would have opened at.
///
/// The last comparison is against the width the **first window opened at**,
/// measured, rather than against a number typed here: comparing a restored
/// rect to a constant would pass on a build where both were wrong together.
#[test]
fn the_dragged_pane_edge_comes_back_on_the_next_open() {
    let scratch = Scratch::new("split");
    let path = scratch.file();

    let (mut app, ctx, raw) = settled_over(SCREEN, brightfield_shell::startup::default_layout());
    let even = hero_width(&app);
    let edge = drawn_edge(&app);
    drag_the_edge(&mut app, &ctx, &raw, edge - DRAG);
    let dragged = hero_width(&app);
    assert!(
        (even - dragged - DRAG).abs() <= 1.0,
        "the hero pane was {even} points wide and is {dragged} after the edge \
         was dragged {DRAG} points left — the edge did not follow the pointer"
    );

    let written = app
        .flush_layout(&path)
        .expect("the dragged split left the layout dirty, so a flush writes it");
    assert!(
        written.is_ok(),
        "the layout file did not write: {written:?}"
    );

    // `default_layout` rather than a panicking closure: `from_json` builds the
    // fallback on each load that parses, because it is the yardstick the
    // completeness check measures the restored tree against. A load that
    // really did fail falls back to it and is caught by the outcome below and
    // by the last assertion, which is the one that would see the even split.
    let (restored, outcome) =
        brightfield_workbench::persist::load(&path, brightfield_shell::startup::default_layout);
    assert_eq!(
        outcome,
        brightfield_workbench::persist::LoadOutcome::Restored,
        "the layout file written with a dragged split came back as {outcome:?}"
    );

    let (reopened, _, _) = settled_over(SCREEN, restored);
    let after = hero_width(&reopened);
    assert!(
        (after - dragged).abs() <= 1.0,
        "the reopened window drew the hero pane {after} points wide where the \
         drag left it at {dragged} — the edge did not come back where it was \
         put"
    );
    assert!(
        (after - even).abs() > 1.0,
        "the reopened window drew the hero pane {after} points wide, which is \
         the {even} a fresh open draws — the restored split is the default, so \
         this test would pass over a layout file that recorded nothing"
    );
}

/// **Neither pane can be dragged shut.**
///
/// A pane dragged to nothing is a pane a reader cannot see, and therefore a
/// pane whose edge they cannot find to drag back — the one way this control
/// can leave the window in a state no gesture recovers from. The floor is read
/// off the frame rather than against `min_canvas_pane_width`, which is
/// private: what is asserted is that a drag far past either end of the canvas
/// leaves **both** panes wide enough to draw a header band in, and that the
/// two ends do not agree, so a clamp that pinned the split to one number
/// rather than to a range fails the second half.
#[test]
fn neither_pane_can_be_dragged_shut() {
    let canvas_of = |app: &MeridianApp| {
        app.region_rect(arrangement::CANVAS)
            .expect("the canvas drew")
    };
    let mut widths = Vec::new();
    for past in [-2000.0_f32, 2000.0] {
        let (mut app, ctx, raw) =
            settled_over(SCREEN, brightfield_shell::startup::default_layout());
        let edge = drawn_edge(&app);
        drag_the_edge(&mut app, &ctx, &raw, edge + past);
        let group = app.canvas_panes();
        let hero = group.pane("map").expect("the hero pane drew");
        let grid = group.pane("grid").expect("the grid pane drew");
        let floor = 2.0 * chrome::pane_content_inset();
        for (name, pane) in [("hero", hero), ("grid", grid)] {
            assert!(
                pane.rect.width() > floor,
                "dragging the edge {past} points left the {name} pane \
                 {} points wide, which is inside its own frame's {floor} \
                 points of inset — the pane has been dragged shut",
                pane.rect.width()
            );
        }
        assert!(
            hero.rect.right() < canvas_of(&app).right()
                && hero.rect.left() >= canvas_of(&app).left(),
            "dragging the edge {past} points put the hero pane at {:?}, outside \
             the canvas at {:?}",
            hero.rect,
            canvas_of(&app)
        );
        widths.push(hero.rect.width());
    }
    assert!(
        widths[1] - widths[0] > 100.0,
        "dragging the edge hard left left the hero pane {} points wide and \
         dragging it hard right left it {} — the two ends of the drag land in \
         the same place, so the clamp is pinning the split rather than \
         bounding it",
        widths[0],
        widths[1]
    );
}

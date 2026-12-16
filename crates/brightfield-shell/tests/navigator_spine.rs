//! **The navigator rail's pane is the Protocol** — a spine of what the file is,
//! what read it, what that made, and how you can look at what it made.
//!
//! Each assertion here reads a **laid-out frame**: the rows come off
//! [`MeridianApp::spine_rows`], which the pane fills as it draws, and the
//! markers and the header text come off the shapes the frame painted. Nothing
//! here asks the model what it would have drawn — a test that did would stay
//! green through a pane that drew none of it, which is the failure the rows
//! hook exists to make impossible.
//!
//! # What is covered and what is not
//!
//! Covered: the rows and their order, the two marks and the one mechanism each,
//! what a click on a view row moves, and the contract's measurements at two
//! window sizes. Not covered here: the pixels. The re-photographed baselines in
//! `tests/surfaces.rs` and `tests/dashboard_baseline.rs` are that half, and
//! they are a different kind of evidence — an image reddens on a font bump as
//! loudly as on a dropped row, which is why the structural half is here and
//! reads in sentences.

use crate::support::harness::{button as button_at, click_at, housing};
use brightfield_protocol::contract_graph::{AssetMeta, SeamStatus};
use brightfield_shell::app::GridLayout;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{
    GraphChipDrawn, ModelJoins, NodeView, SpineRole, SpineRow, SpineRowDrawn,
};
use brightfield_shell::spine::SpineState;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};
use meridian_design::{control, semantic, spacing};
use meridian_egui::StepMark;

/// A boot over [`housing`], as the front door's picker and
/// `brightfield-shot --spec table.csv` both build it.
fn housing_boot() -> Boot {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}

/// What a window over a one-step Protocol opens on: its table's dashboard
/// node, drawn as the page it is.
///
/// Read off the model's own graph, not spelled here, so a latch that named the
/// table's grid or a node the graph does not have reads as the difference it is.
fn the_dashboard(app: &MeridianApp) -> CanvasHolds {
    let model = app.protocol_model();
    CanvasHolds::Dashboard {
        node: model
            .dashboard()
            .cloned()
            .expect("a one-step Protocol has its table's dashboard as a node"),
        table: model
            .table()
            .cloned()
            .expect("the fixture opened as a one-step Protocol with a table"),
    }
}

/// What a window over a raw single-file drop opens on: its table's grid view.
fn the_grid(app: &MeridianApp) -> CanvasHolds {
    CanvasHolds::View {
        node: app
            .protocol_model()
            .table()
            .cloned()
            .expect("the fixture opened as a one-step Protocol with a table"),
        view: NodeView::Grid,
    }
}

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click is resolved against the widget id a *previous* frame registered — the
/// same harness `tests/arrangement.rs` uses and for the same reason.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    /// A window over `boot` at an explicit logical size.
    fn at(boot: Boot, size: (f32, f32)) -> Self {
        Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1)),
        }
    }

    /// A window over `boot` at the size that boot asks for — the dashboard
    /// baseline's window.
    fn open(boot: Boot) -> Self {
        let size = boot.window_size();
        Self::at(boot, size)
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

    /// Expand the navigator spine from Thin to List so the rail draws its rows.
    fn expand_spine(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            let mut modifiers = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            if cfg!(target_os = "macos") {
                modifiers |= egui::Modifiers::MAC_CMD;
            }
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                modifiers,
                events: vec![egui::Event::Key {
                    key: egui::Key::B,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            self.settle();
        }
    }

    /// Switch the canvas from a raw data file's opening Grid to its live Dashboard.
    fn show_dashboard(&mut self) {
        if self.app.canvas_holds().view() == Some(NodeView::Grid) {
            let mut modifiers = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
            if cfg!(target_os = "macos") {
                modifiers |= egui::Modifiers::MAC_CMD;
            }
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                modifiers,
                events: vec![egui::Event::Key {
                    key: egui::Key::C,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            self.settle();
        }
    }

    /// One more frame with no events, handing back every shape it painted.
    fn shapes(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    /// The rows the rail drew, cloned off the last frame.
    fn rows(&self) -> Vec<SpineRowDrawn> {
        self.app.spine_rows().to_vec()
    }

    /// The row whose label is `label` — panics naming what was drawn instead,
    /// so a dropped row fails with a list rather than with an index.
    fn row(&self, label: &str) -> SpineRowDrawn {
        let rows = self.rows();
        rows.iter()
            .find(|row| row.label == label)
            .cloned()
            .unwrap_or_else(|| {
                let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
                panic!("the rail drew no row labelled {label:?}; it drew {drawn:?}")
            })
    }

    /// **Throw the layout switch on the grid pane's header band to its
    /// columns state**, and settle.
    ///
    /// Each tiled column's own picture is on screen only with the grid
    /// transposed: untransposed the grid pane draws a table and each column's
    /// distribution is a rug in its header band, so a click aimed at a tile
    /// has no tile to land on until this is thrown.
    fn transpose(&mut self) {
        let at = self
            .app
            .chart_doc()
            .grid_layout_switch
            .as_ref()
            .expect("the grid pane's header band drew a layout switch")
            .states
            .iter()
            .find(|(state, _)| *state == GridLayout::Charts)
            .expect("the switch offers a columns state")
            .1
            .center();
        self.run(vec![
            vec![egui::Event::PointerMoved(at), button_at(at, true)],
            vec![button_at(at, false)],
        ]);
        self.settle();
        assert_eq!(
            self.app.grid_layout(),
            GridLayout::Charts,
            "the click at {at:?} did not throw the switch"
        );
    }

    /// Click where the last frame drew the row labelled `label`.
    fn click_row(&mut self, label: &str) {
        let at = self.row(label).rect.center();
        self.run(vec![click_at(at), Vec::new(), Vec::new()]);
    }

    /// Click rail `id`'s collapse control, at the place a pointer would find
    /// it — the caret that reopens a stub.
    fn click_rail_caret(&mut self, id: brightfield_workbench::arrangement::RegionId) {
        let at = self
            .app
            .rail_collapse_rect(id)
            .unwrap_or_else(|| panic!("{id} drew no collapse control"))
            .center();
        self.run(vec![click_at(at), Vec::new(), Vec::new()]);
    }

    /// Press and release on the composed plot at `index` — two frames, not
    /// one, because a tile's selection is edge-triggered on the pointer
    /// button state at the end of a frame, so a press and a release inside
    /// the same frame leave it unchanged. `hover_readout.rs` drives its own
    /// gesture across separate frames for the same reason, and
    /// `one_step_protocol.rs`'s own `click_tile` on its `Window` is the
    /// sibling this one copies.
    fn click_tile(&mut self, index: usize) {
        let at = self
            .app
            .composed_plot_rects()
            .get(index)
            .copied()
            .unwrap_or_else(|| panic!("the composition drew no plot at {index}"))
            .center();
        self.run(vec![vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
        ]]);
        self.run(vec![vec![button_at(at, false)]]);
        self.settle();
    }

    /// The graph chip the head row drew — panics when the head drew no chip,
    /// naming what the first row was instead, so a chip dropped off the head
    /// fails here with a sentence rather than with `unwrap` on a `None`.
    fn chip(&self) -> GraphChipDrawn {
        let rows = self.rows();
        let head = rows.first().unwrap_or_else(|| {
            panic!("the rail drew no rows at all, so it drew no head to carry a chip")
        });
        head.chip.unwrap_or_else(|| {
            panic!(
                "the spine's head row {:?} carries no graph chip",
                head.label
            )
        })
    }

    /// Click where the last frame drew the graph chip.
    fn click_chip(&mut self) {
        let at = self.chip().rect.center();
        self.run(vec![click_at(at), Vec::new(), Vec::new()]);
    }

    /// Click where the last frame drew the canvas chip for `view` on the node
    /// the canvas is showing views of — panics naming what was drawn instead.
    fn click_canvas_chip(&mut self, view: NodeView) {
        let chips = self.app.canvas_chips().to_vec();
        let chip = chips
            .iter()
            .find(|chip| chip.view == view)
            .unwrap_or_else(|| {
                let drawn: Vec<NodeView> = chips.iter().map(|chip| chip.view).collect();
                panic!(
                    "the canvas drew no chip for {:?}; it drew {drawn:?}",
                    view.label()
                )
            });
        let at = chip.rect.center();
        self.run(vec![click_at(at), Vec::new(), Vec::new()]);
    }

    /// Drag region `id`'s resize edge until it is `want` points across —
    /// `tests/arrangement.rs`'s `Live::drag_edge_to`, over this file's own
    /// window. Five frames because the press, the move and the release are
    /// each a frame, and egui reads the handle's response from the frame
    /// before.
    fn drag_edge_to(&mut self, id: brightfield_workbench::arrangement::RegionId, want: f32) {
        let rect = self
            .app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id} did not draw"));
        let grab = egui::pos2(rect.right(), rect.center().y);
        let to = egui::pos2(rect.left() + want, rect.center().y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(grab)],
            vec![egui::Event::PointerMoved(grab), button(grab, true)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerMoved(to), button(to, false)],
            Vec::new(),
            Vec::new(),
        ]);
    }
}

/// The text galleys the frame painted, with the rect each landed in and the
/// font its first section was set in — the sole section for a galley built
/// here from `layout_no_wrap` or `painter.text` — which is the face a caller
/// reads to catch a label drawn in the wrong one, a fact a rect alone does
/// not show.
///
/// Recursive, because a pane's chrome nests its shapes: a `Shape::Vec` holding
/// a fill and a stroke is one row's wash, and the galley under it is a level
/// down.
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

/// [`texts`] with the clip rect each galley was painted under — the one field
/// that [`texts`] does not return.
///
/// A clip narrows what reaches the screen without moving the galley's own
/// rect — `spine_head_row`'s own doc says so, "the rect handed back is the
/// galley's own, clip or no clip" — so a claim about what a *reader* sees has
/// to read this. `texts` alone would miss a caption that falls outside its
/// clip. Not recursive into `Shape::Vec`: a sub-painter's
/// `with_clip_rect` call adds its shape as its own entry in the frame's list
/// rather than nesting inside one, so the clip rect on each top-level
/// `ClippedShape` already belongs to whatever galley is under it.
fn clipped_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect, egui::Rect)> {
    fn walk(
        shape: &egui::Shape,
        clip: egui::Rect,
        out: &mut Vec<(String, egui::Rect, egui::Rect)>,
    ) {
        match shape {
            egui::Shape::Text(text) => {
                out.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                    clip,
                ));
            }
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, clip, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, clipped.clip_rect, &mut out);
    }
    out
}

/// Every circle the frame painted.
fn circles(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::epaint::CircleShape> {
    fn walk(shape: &egui::Shape, out: &mut Vec<egui::epaint::CircleShape>) {
        match shape {
            egui::Shape::Circle(circle) => out.push(*circle),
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

/// A design token as the colour egui painted it.
fn ink(token: meridian_design::colour::Rgba) -> egui::Color32 {
    brightfield_workbench::chrome::colour(token)
}

/// [`texts`] with each galley's own colour — the fourth field neither `texts`
/// nor [`clipped_texts`] returns, for the pane header's ink assertion: a rect
/// and a font do not show that the last crumb painted in a different colour
/// from the rest.
fn inks(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect, egui::Color32)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect, egui::Color32)>) {
        match shape {
            egui::Shape::Text(text) => {
                let colour = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map_or(egui::Color32::PLACEHOLDER, |section| section.format.color);
                out.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                    colour,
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

/// The label, trailing text, depth and state mark of one row — what a failure
/// prints.
fn shape_of(row: &SpineRowDrawn) -> (SpineRole, &str, &str, u8, Option<StepMark>) {
    (
        row.role,
        row.label.as_str(),
        row.kind.as_str(),
        row.depth,
        row.mark,
    )
}

/// The nine columns of the fixture, in the file's own order, with the leaf of
/// the type each row draws at its trailing end.
const HOUSING_COLUMNS: &[(&str, &str)] = &[
    ("median_income", "DOUBLE"),
    ("house_age", "BIGINT"),
    ("avg_rooms", "DOUBLE"),
    ("avg_bedrooms", "DOUBLE"),
    ("population", "BIGINT"),
    ("avg_occupancy", "DOUBLE"),
    ("latitude", "DOUBLE"),
    ("longitude", "DOUBLE"),
    ("median_house_value", "DOUBLE"),
];

// ---------------------------------------------------------------------------
// AC1 — the rows, in order, each with its label, kind, depth and marker
// ---------------------------------------------------------------------------

/// **AC1.** Opening the fixture draws the spine: the file, the step that reads
/// it with its kind and run state, the table, that table's grid as a child
/// row, the dashboard that reads the table as an asset of its own, then the
/// outline's caption and the column rows.
///
/// The whole list is asserted, in order, rather than a row at a time: a missing
/// row, a row in the wrong place and a step row carrying a run state the model
/// does not hold each fail here, and each fails printing the list that was
/// drawn.
#[test]
fn the_spine_lists_the_file_the_step_that_read_it_and_the_table_it_made() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();

    let rows = win.rows();
    let drawn: Vec<(SpineRole, &str, &str, u8, Option<StepMark>)> =
        rows.iter().map(shape_of).collect();

    // Nothing has run, so no row has measured output to show at its trailing
    // end: the list says what a row produced, and its state is its mark.
    let mut want: Vec<(SpineRole, &str, &str, u8, Option<StepMark>)> = vec![
        (SpineRole::Caption, "SPINE   \u{b7}   1 step", "", 0, None),
        // The file is on disk — the Protocol was opened by reading it — so it
        // is the one thing here that exists.
        (
            SpineRole::Asset,
            "./california_housing_sample.csv",
            "",
            0,
            Some(StepMark::Ok),
        ),
        // Brightfield writes the spec and runs no step.
        (SpineRole::Step, "load", "", 0, Some(StepMark::NotRun)),
        (
            SpineRole::Asset,
            "california_housing_sample",
            "",
            0,
            Some(StepMark::NotRun),
        ),
        // The table's one view: a grid is a way of looking at any tabular
        // node, and this is the tabular node here. It is no node of the
        // graph, so it draws no mark.
        (SpineRole::View, "grid", "", 1, None),
        // The dashboard is a node, not a view: it carries a mosaic spec of its
        // own, so it is listed at the asset depth after the table it reads.
        // Brightfield composed it when the file opened and no step of the
        // Protocol makes it, so it is there and says so.
        (SpineRole::Asset, "dashboard", "", 0, Some(StepMark::Ok)),
        // No table clause: at 240 points the caption that named it clipped
        // mid-word and took the count off the edge with it, and the table's own
        // name is three rows above in full.
        (
            SpineRole::Caption,
            "OUTLINE   \u{b7}   9 columns",
            "",
            0,
            None,
        ),
    ];
    for (column, leaf) in HOUSING_COLUMNS {
        want.push((SpineRole::Column, column, leaf, 1, None));
    }

    assert_eq!(
        drawn, want,
        "the rail drew a different Protocol than the one this file opened"
    );
}

/// **AC1, the run state.** The step row's words are the model's, not a literal
/// this pane types: move the step to a run that succeeded and the row says so.
///
/// The pair matters. The test above pins `sql · not run` against a fixture
/// whose step has never run, and a row that hardcoded that string would pass
/// it. This one changes the fact and reads the row again.
#[test]
fn the_step_rows_run_state_is_the_models_and_not_a_literal() {
    let mut fresh = Live::open(housing_boot());
    fresh.settle();
    fresh.expand_spine();
    assert_eq!(fresh.row("load").mark, Some(StepMark::NotRun));
    assert_eq!(spine_row(&fresh, "load").state, Some(SpineState::NotRun));

    // The same file, opened as though a run had happened: the step succeeded
    // and the table it produces is still not materialised. Two facts on two
    // levels, moved independently, because a marker reading the wrong one of
    // them is invisible while they agree.
    let mut boot = housing_boot();
    let table = boot
        .protocol
        .table
        .clone()
        .expect("the fixture has a table");
    boot.protocol
        .statuses
        .insert("load".to_string(), SeamStatus::Ok);
    let mut win = Live::open(boot);
    win.settle();
    win.expand_spine();

    let step = win.row("load");
    assert_eq!(
        step.mark,
        Some(StepMark::Ok),
        "the step row is marking a run state the model does not hold"
    );
    assert_eq!(
        spine_row(&win, "load").state,
        Some(SpineState::Ok),
        "the state the spine's mark will draw is the model's, as the words are"
    );
    assert_eq!(
        win.row("california_housing_sample").mark,
        Some(StepMark::NotRun),
        "the table is not materialised — a step that ran is not an asset that \
         exists, and one marker must not be reading the other's fact"
    );

    // …and now the other level: the asset was measured as materialised while
    // its step's status stays unrecorded.
    let mut boot = housing_boot();
    boot.protocol.assets.insert(
        table,
        AssetMeta {
            row_count: Some(240),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
        },
    );
    let mut win = Live::open(boot);
    win.settle();
    win.expand_spine();
    assert_eq!(
        win.row("california_housing_sample").mark,
        Some(StepMark::Ok),
        "an asset a run materialised exists, whatever its step's status map says"
    );
    assert_eq!(
        win.row("load").mark,
        Some(StepMark::NotRun),
        "…and the step's own marker did not move with it"
    );
}

/// A table a step skipped as current left in place is drawn as there, and one
/// a run neither wrote nor left in place is drawn as not made.
#[test]
fn a_table_a_skipped_step_left_in_place_is_drawn_as_there() {
    let open = |in_place: bool| {
        let mut boot = housing_boot();
        let table = boot
            .protocol
            .table
            .clone()
            .expect("the fixture has a table");
        boot.protocol
            .statuses
            .insert("load".to_string(), SeamStatus::Skipped);
        boot.protocol.assets.insert(
            table,
            AssetMeta {
                row_count: in_place.then_some(891),
                materialized: false,
                in_place,
                bytes: None,
                content_hash: None,
            },
        );
        let mut win = Live::open(boot);
        win.settle();
        win.expand_spine();
        win
    };
    assert_eq!(
        open(true).row("california_housing_sample").mark,
        Some(StepMark::Ok),
        "the table an earlier run made is still there"
    );
    assert_eq!(
        open(false).row("california_housing_sample").mark,
        Some(StepMark::NotRun),
        "a table no run wrote or left in place is not made"
    );
}

/// The model's spine row labelled `label`: the facts behind what the rail
/// draws, the state, the output, the timing, the fold and the lanes.
///
/// Read off the model, for the tests of the facts themselves; the drawn rows
/// stay the evidence for what the rail shows.
fn spine_row(win: &Live, label: &str) -> SpineRow {
    let rows = win.app.protocol_model().spine();
    rows.iter()
        .find(|row| row.label == label)
        .cloned()
        .unwrap_or_else(|| panic!("the spine has no row labelled {label:?}"))
}

/// **A table row carries its row count, and a step row the tables it made**,
/// once a run measured them, and the step row its place in the gutter above
/// the table it made.
#[test]
fn a_table_row_carries_its_row_count_and_a_step_row_what_it_made() {
    let mut boot = housing_boot();
    let table = boot
        .protocol
        .table
        .clone()
        .expect("the fixture has a table");
    boot.protocol
        .statuses
        .insert("load".to_string(), SeamStatus::Ok);
    boot.protocol.assets.insert(
        table,
        AssetMeta {
            row_count: Some(19_028),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
        },
    );
    let mut win = Live::open(boot);
    win.settle();
    assert_eq!(
        spine_row(&win, "california_housing_sample")
            .output
            .as_deref(),
        Some("19,028 rows")
    );
    assert_eq!(spine_row(&win, "load").output.as_deref(), Some("1 table"));

    let rows = win.app.protocol_model().spine();
    let at = |label: &str| rows.iter().position(|r| r.label == label).expect(label);
    let (file, step, table) = (
        at("./california_housing_sample.csv"),
        at("load"),
        at("california_housing_sample"),
    );
    assert!(
        file < step && step < table,
        "the file, its load, then the table"
    );
    assert_eq!(rows[file].lanes.to_below, [0], "the file feeds its load");
    assert_eq!(rows[step].lanes.from_above, [0]);
    assert_eq!(rows[step].lanes.to_below, [0], "the load makes the table");
    assert_eq!(rows[table].lanes.from_above, [0]);
    assert!(
        rows.iter()
            .filter(|r| r.role == SpineRole::View)
            .all(|r| r.lanes.node.is_none()),
        "a view is a way to look at a table, not a node of the graph"
    );
}

/// The housing boot with its load recorded as `status` after 2.3s, at the
/// start of the run, and its table measured at 19,028 rows by an earlier run.
fn housing_with_a_timed_load(status: SeamStatus) -> Boot {
    use brightfield_protocol::contract::{StepKind, StepState};
    let mut boot = housing_boot();
    let table = boot
        .protocol
        .table
        .clone()
        .expect("the fixture has a table");
    boot.protocol.statuses.insert("load".to_string(), status);
    boot.protocol.assets.insert(
        table,
        AssetMeta {
            row_count: Some(19_028),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
        },
    );
    boot.protocol.steps.insert(
        "load".to_string(),
        brightfield_protocol::contract_graph::StepView {
            name: "load".to_string(),
            label: "load".to_string(),
            kind: StepKind::Sql,
            state: if status == SeamStatus::Failed {
                StepState::Failed
            } else {
                StepState::Success
            },
            live_state: None,
            skip_reason: None,
            sql_text: None,
            op: None,
            gate: false,
            start_ms: Some(0),
            duration_ms: Some(2_300),
            reads: std::collections::BTreeSet::new(),
            check: None,
            measure: None,
        },
    );
    boot
}

/// **A step row shows its duration and a table row its row count**, off the
/// frame the step rows drew, with each row's state mark on its lane.
///
/// The step failed, so it made nothing to count and its row has room at the
/// list's width for its timeline column.
#[test]
fn a_step_row_shows_its_duration_and_a_table_row_its_row_count() {
    let mut win = Live::open(housing_with_a_timed_load(SeamStatus::Failed));
    win.settle();
    win.expand_spine();

    let step = win.row("load");
    assert_eq!(step.duration.as_deref(), Some("2.3s"));
    assert_eq!(step.kind, "", "a failed step made nothing");
    assert_eq!(step.mark, Some(StepMark::Failed));

    let table = win.row("california_housing_sample");
    assert_eq!(table.kind, "19,028 rows");
    assert_eq!(table.duration, None, "a table draws no duration");
    assert_eq!(
        table.mark,
        Some(StepMark::Ok),
        "a materialised table is there"
    );

    let painted = texts(&win.shapes());
    for (row, text) in [(&step, "2.3s"), (&table, "19,028 rows")] {
        assert!(
            painted
                .iter()
                .any(|(t, rect, _)| t == text && row.rect.contains_rect(*rect)),
            "the {:?} row painted no {text:?}",
            row.label
        );
    }
}

/// **A step row too narrow for its timeline keeps its output** and gives up
/// the bar and the duration together, as the step row does, and its record
/// says so. At the list's width a step that made a table is that row.
#[test]
fn a_step_row_too_narrow_for_its_timeline_keeps_what_it_made() {
    let mut win = Live::open(housing_with_a_timed_load(SeamStatus::Ok));
    win.settle();
    win.expand_spine();
    let step = win.row("load");
    assert_eq!(step.kind, "1 table", "the step says what it made");
    assert_eq!(step.mark, Some(StepMark::Ok));
    assert_eq!(step.duration, None, "the timeline column gave way");
    let painted = texts(&win.shapes());
    assert!(
        painted
            .iter()
            .any(|(t, rect, _)| t == "1 table" && step.rect.contains_rect(*rect)),
        "the step row painted no output"
    );
    assert!(
        !painted.iter().any(|(t, _, _)| t == "2.3s"),
        "a duration was painted that the record does not hold"
    );
}

/// **The focused node's row is marked apart from the cursor.** The row the
/// canvas holds is the focused one, and the row the keys act on carries the
/// cursor; moving the cursor leaves the focus where it was.
#[test]
fn the_focused_nodes_row_is_marked_apart_from_the_cursor() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    let focused: Vec<String> = win
        .rows()
        .into_iter()
        .filter(|row| row.on_canvas.is_some())
        .map(|row| row.label)
        .collect();
    assert_eq!(focused, ["grid"], "the canvas opens on the table's grid");

    win.click_row("california_housing_sample");
    let table = win.row("california_housing_sample");
    let grid = win.row("grid");
    assert!(table.washed, "the cursor moved to the table");
    assert_eq!(table.on_canvas, None, "the cursor is not the focus");
    assert!(!grid.washed);
    assert_eq!(grid.on_canvas, Some(grid.rect), "the grid keeps the focus");
}

/// **Clicking a row's fold control unfolds its family**, and a second click
/// on the control, now on a member's row, folds it again.
#[test]
fn clicking_a_rows_fold_control_unfolds_its_family() {
    let (_dir, inputs) = family_inputs();
    let boot = Boot::protocol(inputs, brightfield_protocol::layout::Flow::Vertical, None);
    let mut win = Live::at(boot, MEASURED_AT);
    win.settle();
    let fold = |win: &Live| {
        win.rows()
            .into_iter()
            .find_map(|row| row.fold_rect.map(|rect| (row.label, rect)))
            .expect("a row drew a fold control")
    };
    let members = |win: &Live| {
        win.rows()
            .iter()
            .filter(|row| row.label.starts_with("fetch_x_q"))
            .count()
    };
    assert_eq!(members(&win), 0, "folded, the members are not listed");

    let (family, at) = fold(&win);
    win.run(vec![click_at(at.center()), Vec::new(), Vec::new()]);
    assert_eq!(members(&win), 2, "unfolded from {family:?}'s control");
    assert_eq!(
        win.app.protocol_model().spine_expanded().len(),
        1,
        "one family unfolded"
    );

    let (member, at) = fold(&win);
    assert!(member.starts_with("fetch_x_q") || member.starts_with("extract_x_q"));
    win.run(vec![click_at(at.center()), Vec::new(), Vec::new()]);
    assert_eq!(members(&win), 0, "folded again from {member:?}'s control");
}

/// A Protocol whose two quarters are fetched and extracted alike: a
/// parameterised family, which the spine lists as one row until it is unfolded.
fn family_inputs() -> (
    tempfile::TempDir,
    brightfield_shell::protocol::ProtocolInputs,
) {
    let dir = tempfile::tempdir().expect("a scratch folder");
    std::fs::create_dir_all(dir.path().join("models")).expect("models folder");
    std::fs::write(
        dir.path().join("models/load.sql"),
        "CREATE TABLE loaded AS SELECT * FROM read_csv('build/x/*/p.tsv');",
    )
    .expect("write the model");
    let spec = dir.path().join("arcform.yaml");
    std::fs::write(
        &spec,
        r"name: fam
steps:
  - name: fetch_x_q1
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_x_q1
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/x/q1, members: [p.tsv] }
  - name: fetch_x_q2
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_x_q2
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/x/q2, members: [p.tsv] }
  - name: load
    sql: models/load.sql
    depends_on: [build/x/q1/p.tsv, build/x/q2/p.tsv]
",
    )
    .expect("write the manifest");
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        spec.to_str().expect("utf-8 scratch path"),
    )
    .expect("the family manifest loads");
    (dir, inputs)
}

/// **A family folds to one row and unfolds to its members**, each way by the
/// fold control's family, and the canvas's own fold is left as it was.
#[test]
fn a_family_folds_to_one_row_and_unfolds_to_its_members() {
    let (_dir, inputs) = family_inputs();
    let mut model = brightfield_shell::protocol::ProtocolModel::new(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
    );
    let folded = model.spine();
    let family = folded
        .iter()
        .find(|row| row.fold.is_some())
        .expect("the family's row carries a fold control");
    let fold = family.fold.clone().expect("checked");
    assert!(fold.folded);
    assert_eq!(fold.members, 2, "two quarters");
    assert!(
        !folded.iter().any(|row| row.label.starts_with("fetch_x_q")),
        "folded, the members are not listed"
    );
    let canvas_before = model.displayed_graph().nodes.len();

    model.toggle_spine_fold(&fold.family);
    let open = model.spine();
    let steps: Vec<&str> = open
        .iter()
        .filter(|row| row.role == SpineRole::Step)
        .map(|row| row.label.as_str())
        .collect();
    for member in ["fetch_x_q1", "extract_x_q1", "fetch_x_q2", "extract_x_q2"] {
        assert!(
            steps.contains(&member),
            "{member} is listed unfolded: {steps:?}"
        );
    }
    let controls: Vec<&SpineRow> = open.iter().filter(|row| row.fold.is_some()).collect();
    assert_eq!(controls.len(), 1, "one control, to fold the family again");
    let control = controls[0].fold.clone().expect("checked");
    assert!(!control.folded);
    assert_eq!(control.family, fold.family);
    assert!(
        controls[0].label.starts_with("fetch_x_q") || controls[0].label.starts_with("extract_x_q"),
        "the control is on a member's row, not {:?}",
        controls[0].label
    );
    assert_eq!(
        model.displayed_graph().nodes.len(),
        canvas_before,
        "the spine's fold leaves the canvas as it was"
    );

    model.toggle_spine_fold(&fold.family);
    assert_eq!(
        model.spine(),
        folded,
        "folded again, the spine is as it was"
    );
}

// ---------------------------------------------------------------------------
// AC2 — two marks, and what a click on a view row moves
// ---------------------------------------------------------------------------

/// **AC2.** A fresh open holds the table's `grid` on calm Screen 1: that row
/// carries the bar, no row carries the wash, and switching to the `dashboard`
/// brings the pane group and moves the bar to its row.
#[test]
fn a_fresh_open_holds_the_dashboard_and_marks_the_row_that_says_so() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();

    assert_eq!(
        win.app.canvas_holds(),
        &the_grid(&win.app),
        "a raw data file opens holding its table's grid"
    );

    let grid = win.row("grid");
    let bar = grid
        .on_canvas
        .expect("the grid row carries the on-canvas bar");
    assert!(
        (bar.left() - grid.rect.left()).abs() < 0.01,
        "the bar is at the row's leading edge"
    );

    let washed: Vec<String> = win
        .rows()
        .iter()
        .filter(|row| row.washed)
        .map(|row| row.label.clone())
        .collect();
    assert!(
        washed.is_empty(),
        "a fresh open selects nothing, so no row may carry the selection wash \
         — {washed:?} do"
    );

    let grid_names: Vec<&str> = win
        .app
        .canvas_panes()
        .panes
        .iter()
        .map(|pane| pane.name)
        .collect();
    assert_eq!(
        grid_names,
        vec!["grid"],
        "a raw data file opens on the grid pane"
    );

    win.show_dashboard();
    assert_eq!(
        win.app.canvas_holds(),
        &the_dashboard(&win.app),
        "switching to chart holds the table's dashboard"
    );
    let dashboard = win.row("dashboard");
    let bar = dashboard
        .on_canvas
        .expect("the dashboard row carries the on-canvas bar");
    assert!(
        (bar.left() - dashboard.rect.left()).abs() < 0.01,
        "the bar is at the row's leading edge"
    );

    let names: Vec<&str> = win
        .app
        .canvas_panes()
        .panes
        .iter()
        .map(|pane| pane.name)
        .collect();
    assert_eq!(
        names,
        vec!["map", "grid"],
        "the dashboard is the canvas's pane group"
    );
}

/// **The Step section, opened on a fresh open, describes the table the
/// canvas holds — it does not say "Nothing selected."**
///
/// The inspector stacks a section from each document — the chart's
/// Parameters over the Protocol's Step — and a fresh data-file open leaves
/// the chart's section open and Step folded, but a reader can open Step.
/// `has_selection` and `inspector` both fall back to the node the canvas
/// holds when no asset is explicitly picked, held by
/// `switching_to_operator_on_a_fresh_open_describes_the_canvas_held_table`
/// (this test) — so opening Step there answers for the table rather than for
/// an empty state. Before that fallback existed, this pane read
/// `Nothing selected` regardless of which row the bar was on.
///
/// The Address field's own explainer is a separate claim from the fallback
/// above, and this test holds it too. A data-file window does not feed the
/// `y` keystroke to the model — `MeridianApp::draw` gates that on the graph
/// being on the canvas, which it is not here — so the drawn copy names no
/// keystroke. A round that widened this pane's reach on a fresh open once
/// left the old "press y to copy it" clause on a window where `y` does
/// nothing.
///
/// A one-step Protocol (which the housing fixture is) opens the inspector
/// collapsed to its own stub, so this test's first gesture is the caret that
/// reopens it. The chart's Parameters section is open over the Step section
/// there, so the second is the click on Step's header that opens it.
#[test]
fn switching_to_operator_on_a_fresh_open_describes_the_canvas_held_table() {
    let mut win = Live::open(housing_boot());
    win.settle();
    // Over the grid the rail opens on its Columns tab; the sections and the
    // stub's pane title read below are its Inspector tab's.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    if win
        .app
        .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
    {
        win.click_rail_caret(brightfield_workbench::arrangement::INSPECTOR_RAIL);
    }

    let shapes = win.shapes();
    let step = texts(&shapes)
        .into_iter()
        .find(|(text, _, _)| text == "STEP")
        .map(|(_, rect, _)| rect)
        .expect("the inspector draws a Step section");
    win.run(vec![click_at(step.center()), Vec::new(), Vec::new()]);

    let shapes = win.shapes();
    let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _, _)| t).collect();
    assert!(
        !drawn.iter().any(|t| t == "Nothing selected"),
        "the Operator pane still shows its empty state after a fresh open, \
         though the canvas holds the table's dashboard: {drawn:?}"
    );
    assert!(
        drawn.iter().any(|t| t == "ADDRESS"),
        "the Operator pane drew no Address field for the table the canvas \
         holds: {drawn:?}"
    );
    assert!(
        !drawn.iter().any(|t| t.contains("press y")),
        "the Address field names a keystroke on a window whose grammar is \
         not fed — a data-file window never feeds `y` to the model, so \
         pressing it here does nothing the copy just promised: {drawn:?}"
    );
    let table = win
        .app
        .protocol_model()
        .table()
        .cloned()
        .expect("the fixture opened as a one-step Protocol with a table");
    assert!(
        drawn.iter().any(|t| t == &table),
        "the Operator pane's Address field does not name the table the \
         canvas holds ({table}): {drawn:?}"
    );
}

/// **A selected node on a manifest window draws the `y` hint, because that
/// window is the one where the grammar reaches the model.**
///
/// The companion to `switching_to_operator_on_a_fresh_open_describes_the_canvas_held_table`'s
/// negative: gating the Address field's explainer on
/// `CanvasHolds::Graph` has to still show the clause where it is true, or
/// the fix would have swapped one wrong answer for the opposite wrong
/// answer. `MeridianApp::draw` feeds `y` to the model while the graph is what
/// the canvas holds and no overlay owns the keyboard, so the clause is true on
/// exactly the windows whose canvas holds the graph. A manifest opened with no
/// chart beside it latches the graph;
/// `a_windows_latched_canvas_agrees_with_the_derived_answer` pins that on one
/// settled frame of the edgar_gleif fixture, beside a data-file window that
/// latches a view. Selecting an asset row here is the frame the keystroke
/// actually reaches on that same fixture; with no chart, the inspector's Step
/// section is its only one, and open.
#[test]
fn a_selected_node_on_a_manifest_window_draws_the_yank_hint() {
    let spec = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        spec.to_str().expect("utf-8 fixture path"),
    )
    .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    let mut win = Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ));
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Graph,
        "this test relies on the graph being on the canvas, which is what \
         feeds `y` to the model"
    );

    let asset_row = win
        .rows()
        .into_iter()
        .find(|row| row.role == SpineRole::Asset)
        .expect("a manifest with steps draws at least one asset row");
    win.click_row(&asset_row.label);
    assert_eq!(
        win.app.inspector_sections(),
        [(brightfield_shell::inspector::Section::Step, true)],
        "a manifest window with no chart draws the Step section alone, open"
    );

    let shapes = win.shapes();
    let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _, _)| t).collect();
    assert!(
        drawn.iter().any(|t| t.contains("press y to copy it")),
        "a selected node on a window whose grammar IS fed dropped the \
         keystroke hint it should carry: {drawn:?}"
    );
}

/// **AC2.** A click on `grid` puts the table's grid on the canvas: the bar
/// moves to that row, the canvas body becomes one pane headed
/// `Grid · california_housing_sample`, and a click on `dashboard` brings the
/// group back.
#[test]
fn clicking_a_view_row_moves_the_canvas_and_the_bar_with_it() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.show_dashboard();
    // The canvas body, read off the group that fills it — what the one grid
    // pane is asserted to occupy below. Reading it off the arrangement instead
    // would compare a declaration with itself.
    let body = win
        .app
        .canvas_panes()
        .panes
        .iter()
        .map(|pane| pane.rect)
        .reduce(|a, b| a.union(b))
        .expect("the pane group drew");

    win.click_row("grid");

    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "clicking the grid row puts the grid on the canvas"
    );
    assert!(
        win.row("dashboard").on_canvas.is_none(),
        "the bar moved off the dashboard row"
    );
    assert!(
        win.row("grid").on_canvas.is_some(),
        "the bar moved onto the grid row"
    );

    let panes = win.app.canvas_panes().panes.clone();
    assert_eq!(
        panes.iter().map(|p| p.name).collect::<Vec<_>>(),
        vec!["grid"],
        "the grid takes the whole canvas body, as one pane"
    );
    let grid = panes.first().expect("one pane");
    assert!(
        (grid.rect.left() - body.left()).abs() < 0.5
            && (grid.rect.right() - body.right()).abs() < 0.5
            && (grid.rect.top() - body.top()).abs() < 0.5
            && (grid.rect.bottom() - body.bottom()).abs() < 0.5,
        "the grid pane is {:?}, which is not the canvas body {body:?}",
        grid.rect
    );

    let header = grid.header;
    let body = grid.body;
    let shapes = win.shapes();
    let named: Vec<String> = texts(&shapes)
        .into_iter()
        .filter(|(_, rect, _)| header.contains_rect(*rect))
        .map(|(text, _, _)| text)
        .collect();
    assert!(
        named.iter().any(|t| t == "california_housing_sample"),
        "the pane's header band does not name the table the grid is of: {named:?}"
    );

    // **The grid actually drew the table, not just a correctly headed empty
    // pane.** The header band names the table whether or not
    // `draw_chart_body` is ever called under it — the two are painted by two
    // different calls, and the assertions above this line pass either way.
    // `california_housing_sample.csv`'s first row has a `population` of
    // 3244, a value distinctive enough that its presence means the engine's
    // own session, not a fixture string, put it on screen.
    let in_body: Vec<String> = texts(&shapes)
        .into_iter()
        .filter(|(_, rect, _)| body.contains_rect(*rect))
        .map(|(text, _, _)| text)
        .collect();
    assert!(
        in_body.len() > 20,
        "the grid pane's body drew {} galleys — a table of 240 rows by 9 \
         columns draws far more cells than that: {in_body:?}",
        in_body.len()
    );
    assert!(
        in_body.iter().any(|t| t == "3244"),
        "the grid pane's body drew no cell reading 3244 — the table's first \
         row's population — so the pane drew a header with no table under \
         it: {in_body:?}"
    );

    win.click_row("dashboard");
    assert_eq!(
        win.app.canvas_holds(),
        &the_dashboard(&win.app),
        "clicking the dashboard row brings the dashboard back"
    );
    assert_eq!(
        win.app
            .canvas_panes()
            .panes
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>(),
        vec!["map", "grid"],
        "…and with it the pane group's two panes"
    );
    assert!(
        win.row("dashboard").on_canvas.is_some(),
        "…and the bar with it"
    );
}

/// **Opening a second data file while the canvas holds the first table's
/// grid resets the latch to the new table's dashboard — by identity, not by
/// "a View is already latched."**
///
/// `MeridianApp::reconcile_canvas_holds` keeps a latched `View` when, and
/// just when, its node still names the CURRENT table (`*node == table`) —
/// held by
/// `opening_a_second_file_over_a_grid_resets_the_latch_to_the_new_tables_dashboard`
/// (this test). Drop that comparison for "any View counts as held" and it
/// stays green with the bar sitting on the first table's `grid` row after a
/// second, unrelated file has opened — the state a reader would see as the
/// canvas showing a table that is no longer the one behind the rail.
#[test]
fn opening_a_second_file_over_a_grid_resets_the_latch_to_the_new_tables_dashboard() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.click_row("grid");
    let first_grid = the_grid(&win.app);
    assert_eq!(
        win.app.canvas_holds(),
        &first_grid,
        "the fixture: the first table's grid is on the canvas before the \
         second file opens"
    );

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/point_map_baseline.csv");
    let ctx = win.ctx.clone();
    win.app
        .open_data_file(&ctx, path.to_str().expect("utf-8 fixture path"));
    win.settle();
    win.expand_spine();

    assert_ne!(
        win.app.canvas_holds(),
        &first_grid,
        "the latch still names the first table's grid after a second, \
         unrelated file opened"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &the_grid(&win.app),
        "opening a second raw data file resets the latch to the new table's grid"
    );
    let bar_row: Vec<String> = win
        .rows()
        .into_iter()
        .filter(|row| row.on_canvas.is_some())
        .map(|row| row.label)
        .collect();
    assert_eq!(
        bar_row,
        vec!["grid".to_string()],
        "the on-canvas bar does not sit on the new table's grid row: \
         {bar_row:?}"
    );
}

/// **AC2, the two marks are two mechanisms.** Picking a column washes that row
/// and moves nothing: the bar stays where the canvas is.
///
/// This is the assertion a shared mechanism fails. A rail that drew one mark
/// for both states passes every test above — the bar would simply follow the
/// selection and there would be no frame in which they disagree.
#[test]
fn selecting_a_column_washes_that_row_and_leaves_the_bar_where_the_canvas_is() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.show_dashboard();
    let before = win.row("dashboard").rect;

    win.click_row("house_age");

    let washed: Vec<String> = win
        .rows()
        .iter()
        .filter(|row| row.washed)
        .map(|row| row.label.clone())
        .collect();
    assert_eq!(
        washed,
        vec!["house_age".to_string()],
        "the picked column, and only it, carries the wash"
    );

    let dashboard = win.row("dashboard");
    assert!(
        dashboard.on_canvas.is_some(),
        "the canvas still holds the dashboard, so its row still carries the bar"
    );
    assert_eq!(
        dashboard.rect, before,
        "picking a column moved a row of the spine"
    );
    assert!(
        !dashboard.washed,
        "the row on the canvas is not the row that was picked, and must not \
         wear the picked row's mark"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &the_dashboard(&win.app),
        "a column pick is not a canvas move"
    );
}

/// **The latch and the derived answer agree about the graph.**
///
/// `graph_on_canvas` reads [`CanvasHolds`], the latch, directly; it performs
/// no derivation of its own. The derived answer is `graph_takes_the_canvas`,
/// and it is the latch that gets reconciled from that function each frame,
/// not the other way around. Two windows, one on each side of the question,
/// read off a real frame.
#[test]
fn a_windows_latched_canvas_agrees_with_the_derived_answer() {
    let mut data = Live::open(housing_boot());
    data.settle();
    assert!(!data.app.graph_on_canvas());
    assert_ne!(data.app.canvas_holds(), &CanvasHolds::Graph);

    let spec = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        spec.to_str().expect("utf-8 fixture path"),
    )
    .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    let mut manifest = Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ));
    manifest.settle();
    assert!(manifest.app.graph_on_canvas());
    assert_eq!(
        manifest.app.canvas_holds(),
        &CanvasHolds::Graph,
        "a Protocol with no chart beside it keeps the graph on the canvas"
    );
    // The graph is not a row of the LIST, so no row of the list is marked for
    // it — the head row is, which is where the chip that names the graph sits.
    assert!(
        manifest
            .rows()
            .iter()
            .skip(1)
            .all(|row| row.on_canvas.is_none()),
        "a row of the spine's list is marked for a graph that is not in it"
    );
    let head = manifest.rows().first().cloned().expect("a head row");
    assert!(
        head.on_canvas.is_some(),
        "the spine's head carries no on-canvas bar on a window whose canvas \
         holds nothing but the graph"
    );
    let chip = manifest.chip();
    assert!(
        chip.filled,
        "…and its chip is not the state the canvas is in"
    );
    assert!(
        !chip.live,
        "the chip is a control on a Protocol whose canvas can only ever hold \
         the graph — a click there would be undone by the next frame's \
         reconciliation, so it must not offer one"
    );
}

/// **A rail with no Protocol behind it reports no rows.**
///
/// The pane draws its empty state instead, which means `OutlinePane::ui` does
/// not run — so the record has to be cleared by the frame rather than by the
/// pane, or a row list from a previous document answers for a rail that is
/// drawing "No assets yet". That is the same failure the canvas's pane record
/// is cleared per frame for, one rail over.
#[test]
fn a_window_with_no_protocol_reports_no_spine_rows() {
    let composed = brightfield_shell::pipeline::compose_spec("../../examples/dashboard.yaml")
        .expect("compose the shipped dashboard");
    let mut win = Live::open(Boot::charts(composed));
    win.settle();
    assert!(
        win.app.spine_rows().is_empty(),
        "a chart-only window drew {:?} in a rail whose pane is its empty state",
        win.app
            .spine_rows()
            .iter()
            .map(|row| row.label.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        win.app.spine_body().is_none(),
        "…and reported a content box for a pane that laid none out"
    );
}

// ---------------------------------------------------------------------------
// AC3 — the measurements, at two window sizes
// ---------------------------------------------------------------------------

/// The window the contract names beside the boot's own.
const MEASURED_AT: (f32, f32) = (1440.0, 900.0);

/// **AC3.** The contract's measurements, off the drawn rects, at 1440x900 and
/// at the window the dashboard baseline is photographed in.
///
/// Two sizes because every measure here is a constant offset from an edge, and
/// a rail whose width came out of a share rather than a token would hold at one
/// size and drift at the other.
#[test]
fn the_spines_measurements_hold_at_both_windows() {
    for size in [MEASURED_AT, housing_boot().window_size()] {
        let mut win = Live::at(housing_boot(), size);
        win.settle();
        win.expand_spine();
        win.show_dashboard();
        let rows = win.rows();
        assert!(
            rows.len() > 6,
            "at {size:?} the rail drew {} rows",
            rows.len()
        );
        // One more settled frame, purely to read the fonts the galleys were
        // built with — `SpineRowDrawn` carries the rect a kind label landed
        // in, not the face it was set in, so that has to come off the shapes
        // themselves.
        let shapes = win.shapes();
        let painted = texts(&shapes);
        // The contract's mono caption face — one step under the UI size, the
        // same construction `caption_font` makes in `protocol/outline_pane.rs`, restated
        // here rather than called across the crate boundary a `tests/`
        // binary sits on the far side of.
        let mono_caption = egui::FontId::monospace(meridian_design::typography::UI_SIZE - 1.0);

        let body = win.app.spine_body().expect("the pane was laid out");
        let first = rows.first().expect("a caption leads the pane");
        assert!(
            (first.rect.top() - body.top() - spacing::SPACE_1).abs() < 0.01,
            "at {size:?} the first caption sits {} below the body's top, not \
             SPACE_1",
            first.rect.top() - body.top()
        );

        for row in &rows {
            // A caption and a column row keep the dense rung; every row the
            // step row draws is the list row at the grid rung.
            let rung = match row.role {
                SpineRole::Caption | SpineRole::Column | SpineRole::Unjoined => spacing::ROW_DENSE,
                _ => spacing::ROW_GRID,
            };
            assert!(
                (row.rect.height() - rung).abs() < 0.01,
                "at {size:?} the row {:?} is {} tall, not {rung}",
                row.label,
                row.rect.height()
            );
            // A column row is drawn as the outline draws it, its type the
            // dense binding's own `pad_x` in from the row's right edge.
            if let Some(kind) = row.kind_rect.filter(|_| !row.kind.is_empty()) {
                let want = control::binding(spacing::ROW_DENSE).pad_x;
                assert!(
                    (row.rect.right() - kind.right() - want).abs() < 0.01,
                    "at {size:?} the kind on {:?} sits {} from the row's right \
                     edge, not {want}",
                    row.label,
                    row.rect.right() - kind.right()
                );
            }
            // What a spine row produced is drawn as the step row draws its
            // output, in the UI face: no longer the mono caption face of a
            // kind word, since it is a count rather than a field.
            if matches!(row.role, SpineRole::Asset | SpineRole::Step) && !row.kind.is_empty() {
                assert!(
                    painted.iter().any(|(text, rect, font)| *text == row.kind
                        && row.rect.contains_rect(*rect)
                        && *font != mono_caption),
                    "at {size:?} the row {:?} drew no output {:?} in the UI face",
                    row.label,
                    row.kind
                );
            }
        }

        // **Both captions fit the rail.** The rect is the galley's own whether
        // the clip cut it or not, so a caption too wide for the pane fails here
        // rather than being cropped quietly and shipped half-read — which is
        // what the caption naming the table did on its first render.
        for caption in rows.iter().filter(|row| row.role == SpineRole::Caption) {
            assert!(
                body.contains_rect(caption.name_rect),
                "at {size:?} the caption {:?} drew at {:?}, which is not inside \
                 the pane {body:?} — it is being cut by the clip rect",
                caption.label,
                caption.name_rect
            );
        }

        // A view hangs under its node by the gutter: no mark of its own, and
        // its name in the same column as the node's.
        let table = win.row("california_housing_sample");
        for view in NodeView::ALL {
            let row = win.row(view.label());
            assert_eq!(row.mark, None, "the {} row drew a mark", view.label());
            assert!(
                (row.name_rect.left() - table.name_rect.left()).abs() < 0.01,
                "at {size:?} the {} row's name starts {} past the node's",
                view.label(),
                row.name_rect.left() - table.name_rect.left()
            );
        }

        let dashboard = win.row("dashboard");
        assert_eq!(
            dashboard.on_canvas,
            Some(dashboard.rect),
            "at {size:?} the dashboard is on the canvas, so its whole row is \
             the focused one"
        );
    }
}

/// **The rail's selector strip names the pane `Protocol`.**
///
/// Off the strip the frame drew rather than off the registry, because the strip
/// draws the pane's own `Subject` and the two could disagree.
#[test]
fn the_navigator_rails_strip_names_the_pane_protocol() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    let name = win
        .app
        .rail_name_rect(brightfield_workbench::arrangement::NAVIGATOR_RAIL, 0)
        .expect("the navigator rail drew a name in its strip");
    let shapes = win.shapes();
    let drawn = texts(&shapes)
        .into_iter()
        .find(|(_, rect, _)| name.expand(2.0).contains_rect(*rect))
        .map(|(text, _, _)| text);
    assert_eq!(
        drawn.as_deref(),
        Some("Protocol"),
        "the navigator rail's strip names the pane it draws"
    );
}

// ---------------------------------------------------------------------------
// The other Protocols: a manifest of many steps gets the same spine
// ---------------------------------------------------------------------------

/// A window over the shipped crosswalk manifest — twelve steps, no profiled
/// table, and the graph on the canvas.
fn crosswalk() -> Live {
    let spec = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        spec.to_str().expect("utf-8 fixture path"),
    )
    .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ))
}

/// **A Protocol of many steps gets the same spine.** Every step row stands
/// above the asset it produces; the hosts the run reads from stand alone and
/// filled; both captions are drawn and the outline names no table.
///
/// The step-above-its-asset rule is the one worth having a test for. It reads
/// as an ordering claim and it is a **lineage** claim: `AssetNode::step` means
/// *produced by* except on a `Source` node, where it names the step that
/// fetches from that host. Taking it at face value drew `fetch_edgar` above
/// `openlake.meridian.online` — a row saying the fetch made the website.
#[test]
fn a_manifest_of_many_steps_puts_each_step_above_the_asset_it_produced() {
    let mut win = crosswalk();
    win.settle();
    let rows = win.rows();

    let first = rows.first().expect("a caption leads the pane");
    assert_eq!(
        first.label, "SPINE   \u{b7}   12 steps",
        "the spine's caption counts the steps it lists"
    );
    let steps: std::collections::BTreeSet<&str> = rows
        .iter()
        .filter(|row| row.role == SpineRole::Step)
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(
        steps.len(),
        12,
        "the caption says twelve and the rail drew {} distinct steps: {steps:?}",
        steps.len()
    );

    for pair in rows.windows(2) {
        if pair[0].role == SpineRole::Step {
            assert_eq!(
                pair[1].role,
                SpineRole::Asset,
                "the step {:?} stands above {:?}, which is not an asset — a \
                 step row is a claim that this asset came through this step",
                pair[0].label,
                pair[1].label
            );
        }
    }

    // Which rows are hosts is the model's account of them; the list draws
    // what a row produced at its trailing end, not its kind.
    let sources: std::collections::BTreeSet<String> = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .filter(|row| row.kind == "source")
        .map(|row| row.label)
        .collect();
    let is_host =
        |row: &SpineRowDrawn| row.role == SpineRole::Asset && sources.contains(&row.label);
    let hosts: Vec<&SpineRowDrawn> = rows.iter().filter(|row| is_host(row)).collect();
    assert!(
        !hosts.is_empty(),
        "the crosswalk reads from hosts; the rail listed none"
    );
    for host in &hosts {
        assert_eq!(
            host.mark,
            Some(StepMark::Ok),
            "{:?} is a host the run reads from — an external input the \
             Protocol has before it starts",
            host.label
        );
    }
    let above: Vec<&str> = rows
        .windows(2)
        .filter(|pair| is_host(&pair[1]) && pair[0].role == SpineRole::Step)
        .map(|pair| pair[0].label.as_str())
        .collect();
    assert!(
        above.is_empty(),
        "{above:?} were drawn above a host, which says a fetch produced the \
         website it reads from"
    );

    assert!(
        rows.iter().all(|row| row.role != SpineRole::View),
        "a manifest declares relations and profiles no table, so it has no \
         views to list"
    );
    let outline = rows
        .iter()
        .filter(|row| row.role == SpineRole::Caption)
        .nth(1)
        .expect("the outline's caption is drawn too");
    assert_eq!(
        outline.label, "OUTLINE   \u{b7}   0 columns",
        "a manifest profiles no table and has no columns, and says so"
    );
    assert!(
        rows.iter().all(|row| row.role != SpineRole::Column),
        "…and lists none"
    );

    // The graph holds this canvas and the graph is not a row of the LIST, so
    // the bar is on the head — the row that names the whole Protocol, which is
    // what the graph is — and on nothing under it.
    assert!(
        rows.iter().skip(1).all(|row| row.on_canvas.is_none()),
        "a row of the spine's list is marked for a graph that is not in it"
    );
    assert!(
        rows.first().is_some_and(|head| head.on_canvas.is_some()),
        "the spine's head carries no bar on a canvas holding the graph"
    );
    let washed = rows.iter().filter(|row| row.washed).count();
    assert_eq!(
        washed, 1,
        "a manifest-opened Protocol keeps its boot selection — one row washed, \
         not {washed}"
    );
}

// ---------------------------------------------------------------------------
// The graph chip: the way from the picture to the map, and back
// ---------------------------------------------------------------------------

/// **AC1.** The spine's head carries a `graph` chip at its trailing end, and on
/// a fresh open of a data file it is unfilled — because what the canvas holds
/// is the table's dashboard, not the graph.
///
/// Every measure is read off the drawn frame: the chip's box off the head row's
/// own record, the word and the caption off the galleys the frame painted. The
/// caption's clearance is the one that would fail silently otherwise — a
/// caption laid out over the chip is clipped by the row rather than refused, so
/// what is asserted is where the galley *is*, which the record carries whether
/// the clip cut it or not.
#[test]
fn the_spines_head_carries_an_unfilled_graph_chip_over_a_dashboard() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.show_dashboard();

    let head = win
        .rows()
        .first()
        .cloned()
        .expect("a caption leads the pane");
    assert_eq!(
        head.role,
        SpineRole::Caption,
        "the chip belongs to the head row, and the head row is the caption"
    );
    let chip = win.chip();
    assert!(
        !chip.filled,
        "a fresh open holds the table's dashboard, so the graph chip is not \
         the state the canvas is in"
    );
    assert!(
        chip.live,
        "the fixture's Protocol has a table with views, so the chip has \
         somewhere to take the canvas and back"
    );
    assert!(
        (chip.rect.height() - control::HEIGHT_XS).abs() < 0.01,
        "the chip is {} tall, not the HEIGHT_XS rung ({})",
        chip.rect.height(),
        control::HEIGHT_XS
    );
    assert!(
        (head.rect.right() - chip.rect.right() - spacing::SPACE_4).abs() < 0.01,
        "the chip sits {} from the head row's trailing edge, not SPACE_4",
        head.rect.right() - chip.rect.right()
    );
    assert!(
        (chip.rect.center().y - head.rect.center().y).abs() < 0.01,
        "the chip's centre is {} off the row's",
        chip.rect.center().y - head.rect.center().y
    );

    // The word, off the frame — a box with no `graph` in it is a box.
    let shapes = win.shapes();
    let painted = texts(&shapes);
    let word = painted
        .iter()
        .find(|(text, rect, _)| text == "graph" && chip.rect.expand(0.5).contains_rect(*rect));
    assert!(
        word.is_some(),
        "no galley reading \"graph\" landed inside the chip's box {:?}; the \
         frame painted {:?}",
        chip.rect,
        painted
            .iter()
            .map(|(text, _, _)| text.as_str())
            .collect::<Vec<_>>()
    );

    // **The caption ends left of the chip.** `SPACE_4` of it, which is the
    // clearance the head's clip rect is built from.
    assert!(
        head.name_rect.right() <= chip.rect.left() - spacing::SPACE_4 + 0.01,
        "the head caption's galley ends at {} and the chip starts at {}, so \
         the caption is running under the chip rather than stopping SPACE_4 \
         short of it",
        head.name_rect.right(),
        chip.rect.left()
    );
}

/// **AC1, at the rail's floor rather than its default.** The test above skips
/// `spine_head_row`'s `with_clip_rect(room)` call: at the default
/// 240-point rail the caption's own galley already ends left of the chip. Its
/// "ends left of the chip" assertion reads `name_rect` — which
/// `spine_head_row`'s own doc says is "the galley's own, clip or no clip" —
/// and would pass identically if the clip were deleted.
///
/// Drag the rail to `NAVIGATOR_RAIL`'s declared floor, where the same
/// caption's unclipped galley runs well past the chip, and read what the
/// frame actually painted through [`clipped_texts`] rather than the galley's
/// own rect: the clip rect egui recorded against the caption's `Shape::Text`,
/// intersected with the galley to get the extent that actually reached the
/// screen.
#[test]
fn the_head_captions_clip_keeps_it_off_the_chip_at_the_rails_floor() {
    use brightfield_workbench::arrangement::{self, NAVIGATOR_RAIL};

    let arrangement::Extent::Rail { min, .. } = arrangement::default_arrangement()
        .expect_region(NAVIGATOR_RAIL)
        .extent
    else {
        panic!("the navigator rail is declared a rail");
    };

    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    // Well past the floor, so what stops the drag is the floor rather than
    // where the pointer was let go — `a_rail_dragged_past_its_floor_stops_
    // at_the_floor_it_declares` in `tests/arrangement.rs` is the same move.
    win.drag_edge_to(NAVIGATOR_RAIL, min / 2.0);

    let rail = win
        .app
        .region_rect(NAVIGATOR_RAIL)
        .expect("the navigator rail drew");
    assert!(
        (rail.width() - min).abs() < 1e-3,
        "the drag did not reach the rail's declared floor: it drew at {}pt \
         against a {min}pt floor",
        rail.width()
    );

    let head = win
        .rows()
        .first()
        .cloned()
        .expect("a caption leads the pane");
    let chip = win.chip();

    // Prove this test is exercising the clip at all: at the floor, the
    // caption's own unclipped galley has to overrun the chip, or nothing
    // below distinguishes the clip existing from the clip being deleted.
    assert!(
        head.name_rect.right() > chip.rect.left(),
        "at the {min}pt floor the caption's unclipped galley ends at {}, \
         still left of the chip at {} — narrow further, or this test proves \
         nothing about the clip",
        head.name_rect.right(),
        chip.rect.left()
    );

    let shapes = win.shapes();
    let painted = clipped_texts(&shapes);
    let (_, caption_rect, caption_clip) = painted
        .iter()
        .find(|(text, _, _)| text == &head.label)
        .unwrap_or_else(|| {
            panic!(
                "no galley reading {:?} landed in the frame; it painted {:?}",
                head.label,
                painted
                    .iter()
                    .map(|(text, _, _)| text.as_str())
                    .collect::<Vec<_>>()
            )
        });
    let visible = caption_rect.intersect(*caption_clip);
    assert!(
        visible.right() <= chip.rect.left() - spacing::SPACE_4 + 0.01,
        "the caption painted at {caption_rect:?} clipped to {caption_clip:?} \
         still reaches {}, against a chip starting at {} — the clip is not \
         keeping the caption off the chip",
        visible.right(),
        chip.rect.left()
    );
}

/// **AC2.** Clicking the chip puts the asset graph on the canvas, and clicking
/// it again brings back exactly the view it left.
///
/// Six facts, each read off a drawn frame rather than off the model: what the
/// latch holds, whether the pane group drew, where the on-canvas bar is, the
/// chip's own fill, whether the key-hint band is there, and whether the title
/// band offers the flow toggle. The band and the toggle are in here rather than
/// in a test of their own because they are the reason `graph_on_canvas` had to
/// stop being derived — a window drawing the graph with no hint band under it
/// is a window whose chrome is describing the other document.
#[test]
fn clicking_the_graph_chip_puts_the_graph_on_the_canvas_and_a_second_click_brings_the_view_back() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.show_dashboard();
    assert_eq!(
        win.app
            .canvas_panes()
            .panes
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>(),
        vec!["map", "grid"],
        "the fresh open draws the dashboard as the pane group"
    );
    assert!(
        win.row("dashboard").on_canvas.is_some(),
        "…with the bar on the dashboard row"
    );

    win.click_chip();

    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Graph,
        "the chip put the graph on the canvas"
    );
    assert!(
        win.app.graph_on_canvas(),
        "…and the window's answer to \"is the graph on the canvas\" follows it, \
         which is what every band below reads"
    );
    assert!(
        win.app.canvas_panes().panes.is_empty(),
        "the pane group is still drawn over the graph: {:?}",
        win.app
            .canvas_panes()
            .panes
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
    );
    let canvas = win
        .app
        .region_rect(brightfield_workbench::arrangement::CANVAS)
        .expect("the canvas region drew");
    let pane = win
        .app
        .canvas_viewport()
        .expect("the DAG canvas pane drew, so it recorded the box it was given");
    assert!(
        canvas.expand(0.5).contains_rect(pane),
        "the DAG pane drew at {pane:?}, which is not inside the canvas region \
         {canvas:?}"
    );

    assert!(win.chip().filled, "the chip is the state the canvas is in");
    assert!(
        win.rows().first().and_then(|row| row.on_canvas).is_some(),
        "the spine's head carries the on-canvas bar while the graph is on it"
    );
    for view in NodeView::ALL {
        assert!(
            win.row(view.label()).on_canvas.is_none(),
            "the {} row still carries the bar with the graph on the canvas",
            view.label()
        );
    }

    let shapes = win.shapes();
    let painted = texts(&shapes);
    assert!(
        painted
            .iter()
            .any(|(text, _, _)| text.contains("producer\u{b7}consumer")),
        "the key-hint band is not drawn over a graph that reached the canvas \
         through the chip, so a reader is being given the DAG grammar with \
         nothing telling them the keys: {:?}",
        painted
            .iter()
            .map(|(text, _, _)| text.as_str())
            .collect::<Vec<_>>()
    );
    let title = win
        .app
        .region_rect(brightfield_workbench::arrangement::TITLE_BAND)
        .expect("the title band drew");
    assert!(
        painted
            .iter()
            .any(|(text, rect, _)| text.starts_with("flow: ") && title.contains_rect(*rect)),
        "the title band offers no flow toggle over a graph the chip put on the \
         canvas, though it offers one over every other graph"
    );

    win.click_chip();

    assert_eq!(
        win.app.canvas_holds(),
        &the_dashboard(&win.app),
        "the second click gives the canvas back to the view the chip took it \
         from"
    );
    assert!(!win.chip().filled, "…and the chip is unfilled again");
    assert_eq!(
        win.app
            .canvas_panes()
            .panes
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>(),
        vec!["map", "grid"],
        "…and the pane group is back"
    );
    assert!(
        win.row("dashboard").on_canvas.is_some(),
        "…and the bar with it"
    );
    assert!(
        win.rows().first().and_then(|row| row.on_canvas).is_none(),
        "…and off the head"
    );
}

/// **AC2, the round trip is to where you were and not to a default.** The chip
/// clicked off the `grid` comes back to the `grid`.
///
/// The pair with the test above matters: that one leaves from the dashboard,
/// which is also what a fresh open holds, so a chip that always came back to
/// the table's dashboard would pass it. This one leaves from somewhere else.
#[test]
fn the_graph_chip_comes_back_to_the_view_it_left_and_not_to_the_dashboard() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.click_row("grid");
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));

    win.click_chip();
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);

    win.click_chip();
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "the chip came back to the table's dashboard from a canvas it took off \
         the grid"
    );
    assert!(
        win.row("grid").on_canvas.is_some(),
        "…and the bar is back on the grid row"
    );
}

/// **AC3, the click half.** A click on the `grid` chip in the table node's foot
/// puts the grid on the canvas, with the bar on the `grid` row.
///
/// This is the assertion the chips exist for, and it is driven through the real
/// pointer path: the click goes at the rect the canvas pane recorded, through
/// the pane's own `Sense::click`, into `hit_test`. A chip that is drawn and not
/// reachable fails here, and so does a `hit_test` that resolves the node under
/// the chip first — which it would, a chip's page being page its node covers
/// too.
#[test]
fn clicking_a_view_chip_on_the_graph_puts_that_view_on_the_canvas() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.click_chip();
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);

    let chips = win.app.canvas_chips().to_vec();
    let table = win
        .app
        .canvas_chips()
        .first()
        .map(|chip| chip.node.clone())
        .expect("the graph drew the table node's chips");
    assert_eq!(
        chips
            .iter()
            .map(|chip| (chip.node.clone(), chip.view))
            .collect::<Vec<_>>(),
        vec![(table.clone(), NodeView::Grid)],
        "the canvas drew a different set of chips than the table's one view: \
         a dashboard is a node of the graph, not a chip in the table's foot"
    );
    // The words the layout laid out, as well as the chips a click resolves: a
    // `dashboard` word in the table's foot would be drawn by the raster and
    // dropped by `NodeView::from_label` before it reached the list above.
    let laid: Vec<(String, Vec<String>)> = win
        .app
        .protocol_model()
        .layout()
        .view_chips
        .iter()
        .map(|(node, chips)| {
            (
                node.clone(),
                chips.iter().map(|chip| chip.label.clone()).collect(),
            )
        })
        .collect();
    assert_eq!(
        laid,
        vec![(table.clone(), vec!["grid".to_string()])],
        "the graph laid out chip words other than the table's grid"
    );
    let dashboard = win
        .app
        .protocol_model()
        .dashboard()
        .cloned()
        .expect("the table's dashboard is a node of the graph");
    assert!(
        win.app
            .protocol_model()
            .layout()
            .positions
            .contains_key(&dashboard),
        "the graph the canvas draws has no card for the dashboard node"
    );

    win.click_canvas_chip(NodeView::Grid);

    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: table,
            view: NodeView::Grid,
        },
        "the chip in the node's foot did not put the grid on the canvas"
    );
    assert!(
        win.row("grid").on_canvas.is_some(),
        "…and the bar did not follow it to the grid row"
    );
    assert!(
        !win.chip().filled,
        "…and the graph chip is still the state the canvas is in"
    );
}

/// **Every view reads back from the word its chip carries.**
///
/// `brightfield_protocol::layout` lays the chips out from words — that crate
/// has no view type and should not grow one — so a click resolved against a
/// chip rectangle comes back holding a string, and `NodeView::from_label` is
/// what turns it back into a view. A view whose word did not round-trip would
/// draw a chip nothing could resolve: the chip would be there and the click
/// would fall through to the node under it.
#[test]
fn every_view_reads_back_from_the_word_the_chip_carries() {
    for view in NodeView::ALL {
        assert_eq!(
            NodeView::from_label(view.label()),
            Some(view),
            "{:?} does not read back from its own word",
            view
        );
    }
    assert_eq!(
        NodeView::chip_labels(),
        NodeView::ALL
            .iter()
            .map(|view| view.label().to_string())
            .collect::<Vec<_>>(),
        "the chips a node draws are a different list than the views it has"
    );
    assert_eq!(
        NodeView::from_label("dashboards"),
        None,
        "a word that is not a view reads back as one"
    );
}

/// **The layout the boot computes is the layout the canvas draws.**
///
/// Chips make the node that carries them taller and wider, so a layout computed
/// without them places the cards somewhere else. This view lays out in four
/// places for four purposes, and they go through one private
/// `ProtocolModel::layout_config` — which is a claim about a private helper, so
/// what is asserted here is the consequence: the two `Layout` values a reader
/// meets first, whole, field for field. A second spelling of the configuration
/// at either site fails this on `view_chips`, and on the positions with it.
#[test]
fn the_boot_layout_is_the_layout_the_canvas_draws() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::protocol::ProtocolModel;

    for flow in [Flow::Horizontal, Flow::Vertical] {
        let booted = ProtocolModel::boot_layout(&housing_boot().protocol, flow);
        let model = ProtocolModel::new(housing_boot().protocol, flow);
        assert_eq!(
            model.layout(),
            &booted,
            "at {flow:?} the boot's layout and the model's opening layout are \
             two different arrangements of the same Protocol"
        );
        let table = housing_boot()
            .protocol
            .table
            .clone()
            .expect("the fixture has a table");
        assert_eq!(
            booted
                .view_chips
                .get(&table)
                .map(|chips| chips.iter().map(|c| c.label.clone()).collect::<Vec<_>>()),
            Some(NodeView::chip_labels()),
            "the boot laid the table out without the chips it draws"
        );
    }
}

/// **Opening a second data file while the canvas holds the GRAPH comes back to
/// the new table's dashboard**, by the same identity rule a grid comes back by.
///
/// The sibling of
/// `opening_a_second_file_over_a_grid_resets_the_latch_to_the_new_tables_dashboard`,
/// and it needs its own test because `CanvasHolds::Graph` names no node and so
/// cannot be compared against the current table the way a `View` is.
/// `MeridianApp::graph_reached_from` is the record that carries the identity for
/// it. Take the comparison out — let a latched `Graph` count as held on a
/// window that has a table — and a second, unrelated file opens onto the first
/// file's map, with the rail listing a Protocol the canvas is not drawing.
#[test]
fn opening_a_second_file_over_the_graph_comes_back_to_the_new_tables_dashboard() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.click_chip();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Graph,
        "the fixture: the first file's graph is on the canvas before the \
         second file opens"
    );

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/point_map_baseline.csv");
    let ctx = win.ctx.clone();
    win.app
        .open_data_file(&ctx, path.to_str().expect("utf-8 fixture path"));
    win.settle();
    win.expand_spine();

    assert_eq!(
        win.app.canvas_holds(),
        &the_grid(&win.app),
        "the latch still holds the graph after a second, unrelated file opened"
    );
    assert!(
        !win.chip().filled,
        "…and the chip still says the canvas holds the graph"
    );

    // …and the round trip is now the new file's. A `graph_reached_from` left
    // pointing at the first file's table would send this click back to a node
    // the rail no longer lists.
    win.click_chip();
    win.click_chip();
    assert_eq!(
        win.app.canvas_holds(),
        &the_grid(&win.app),
        "the chip's round trip landed somewhere other than the new table's \
         grid"
    );
    assert!(
        win.row("grid").on_canvas.is_some(),
        "…and the bar is not on the new table's grid row"
    );
}

/// **AC1 — the closed inspector stub is the rail's own width, and reads its
/// own name with no dot.**
///
/// A one-step Protocol collapses the inspector by default —
/// `MeridianApp::apply_rail_defaults`'s own contract — so the fixture opens
/// straight into the state this checks, with no caret click needed. No tile
/// has been clicked, so `ChartDoc::selected_column` is `None` and the stub
/// paints no dot.
#[test]
fn the_closed_inspector_stub_reads_its_own_name_and_paints_no_dot() {
    let mut win = Live::open(housing_boot());
    win.settle();
    // Over the grid the rail opens on its Columns tab; the sections and the
    // stub's pane title read below are its Inspector tab's.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    let inspector = brightfield_workbench::arrangement::INSPECTOR_RAIL;
    if !win.app.rail_is_collapsed(inspector) {
        win.click_rail_caret(inspector);
    }
    let shapes = win.shapes();

    let width = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew")
        .width();
    assert!(
        (width - brightfield_workbench::chrome::rail_selector_height()).abs() < 0.5,
        "the collapsed inspector stub did not draw at the stub's own \
         width: {width}"
    );

    assert_eq!(
        win.app.rail_stub_dot(inspector),
        None,
        "nothing is selected yet, so the closed stub must paint no dot"
    );

    win.app
        .rail_stub_label_rect(inspector)
        .expect("the closed stub drew a rotated label");
    let name = win
        .app
        .chart_pane_title(brightfield_workbench::PaneKey::new(
            brightfield_shell::app::CONTROLS,
        ))
        .expect("the inspector slot carries a pane title");
    let stub = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew");
    let found = texts(&shapes)
        .into_iter()
        .any(|(text, rect, _)| text == name && stub.contains(rect.min));
    assert!(
        found,
        "the stub's label does not read {name:?} inside {stub:?}"
    );
}

/// **AC2 (recut 2026-09-12) — a tile click selects the column, paints the
/// stub's dot, and never puts the column's name on the stub.**
///
/// `composed_plot_rects()[1]` is `median_income`: `plot_order` leads with the
/// hero — the point map this fixture picks — then the file's own column
/// order, whose first column in `california_housing_sample.csv` is
/// `median_income`. Hugh's ruling struck the *Inspector · <selection>* line
/// the label used to draw: two other places on this same screen already name
/// a clicked column, so the stub keeps saying only what it is.
#[test]
fn clicking_a_tile_paints_the_stub_dot_and_leaves_its_name_alone() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.show_dashboard();
    win.transpose();
    // Over the grid the rail opens on its Columns tab; the sections and the
    // stub's pane title read below are its Inspector tab's.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);

    let inspector = brightfield_workbench::arrangement::INSPECTOR_RAIL;
    if !win.app.rail_is_collapsed(inspector) {
        win.click_rail_caret(inspector);
    }
    let before_width = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew")
        .width();

    win.click_tile(1);

    let selected = win
        .app
        .chart_doc()
        .selected_column()
        .cloned()
        .expect("clicking a tile selects the column it draws");
    assert_eq!(
        selected.column, "median_income",
        "the clicked tile's column was not the one this fixture expects"
    );

    let width = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew")
        .width();
    assert_eq!(
        width, before_width,
        "a tile click selects a column; it must not reopen the rail"
    );

    win.app
        .rail_stub_label_rect(inspector)
        .expect("the closed stub drew a rotated label");
    let name = win
        .app
        .chart_pane_title(brightfield_workbench::PaneKey::new(
            brightfield_shell::app::CONTROLS,
        ))
        .expect("the inspector slot carries a pane title");
    let stub = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew");
    let shapes = win.shapes();
    let in_stub: Vec<String> = texts(&shapes)
        .into_iter()
        .filter(|(_, rect, _)| stub.contains(rect.min))
        .map(|(text, _, _)| text)
        .collect();
    assert!(
        in_stub.iter().any(|t| t == &name),
        "the stub's label is not {name:?} after a tile click: {in_stub:?}"
    );
    assert!(
        !in_stub.iter().any(|t| t == "median_income"),
        "the stub drew the selected column's name — Hugh's 2026-09-12 ruling \
         keeps that off the stub, since the outline row and the grid header \
         already carry it: {in_stub:?}"
    );

    let dot = win
        .app
        .rail_stub_dot(inspector)
        .expect("a live selection paints the stub's dot");
    let mark = brightfield_workbench::chrome::mark_colour(Mode::Light);
    let painted = circles(&shapes)
        .into_iter()
        .any(|circle| (circle.center - dot).length() < 0.5 && circle.fill == mark);
    assert!(
        painted,
        "no circle painted at the stub's own dot position {dot:?} in the mark colour"
    );
}

/// **AC3 — the caret reopens the rail at its default width, on the Inspector
/// pane showing the column a prior tile click selected.**
#[test]
fn the_caret_reopens_the_inspector_on_the_clicked_column() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.show_dashboard();
    win.transpose();
    // Over the grid the rail opens on its Columns tab; the sections and the
    // stub's pane title read below are its Inspector tab's.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);

    let inspector = brightfield_workbench::arrangement::INSPECTOR_RAIL;
    if !win.app.rail_is_collapsed(inspector) {
        win.click_rail_caret(inspector);
    }
    win.click_tile(1); // median_income — see the AC2 test above for why.

    win.click_rail_caret(inspector);

    let width = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew")
        .width();
    assert!(
        (width - brightfield_workbench::arrangement::INSPECTOR_RAIL_WIDTH).abs() < 0.5,
        "the caret did not reopen the inspector at its declared default \
         width: {width}"
    );

    let shapes = win.shapes();
    let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _, _)| t).collect();
    assert!(
        drawn.iter().any(|t| t == "median_income"),
        "the reopened Inspector pane does not show the clicked column: {drawn:?}"
    );
}

// ---------------------------------------------------------------------------
// The pane header: the step and the node — or, on the graph, its head and
// the graph's own counts
// ---------------------------------------------------------------------------

/// On the housing fixture the pane header's crumbs name the node on the
/// canvas and what made it, each in the ink the layout contract gives it: the
/// dashboard first, after the table it reads, and then the table's grid, after
/// the step that made it.
///
/// The crumbs come off [`MeridianApp::header_crumbs`], the window's own hook,
/// and the ink comes off the galleys the frame actually painted, at the rects
/// the header reports for them — reading the hook twice would prove the
/// derivation agrees with itself, not that the header drew it.
#[test]
fn the_pane_header_reads_the_step_and_the_node() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.expand_spine();
    win.show_dashboard();

    let crumbs = win.app.header_crumbs();
    assert_eq!(
        crumbs,
        vec![
            "california_housing_sample".to_string(),
            "dashboard".to_string(),
        ],
        "the dashboard's header does not read the table it reads, then itself"
    );
    assert_painted_as_crumbs(&mut win, &crumbs);

    win.click_row("grid");
    assert_eq!(
        win.app.header_crumbs(),
        vec!["load".to_string(), "california_housing_sample".to_string()],
        "the grid's header does not read the step, then the table"
    );
    let grid_crumbs = win.app.header_crumbs();
    assert_painted_as_crumbs(&mut win, &grid_crumbs);

    // …and the dashboard's own row brings the page back, named as the node.
    win.click_row("dashboard");
    assert_eq!(
        win.app.canvas_holds(),
        &the_dashboard(&win.app),
        "a click on the dashboard row did not put the dashboard node on the canvas"
    );
    assert_eq!(
        win.app.header_crumbs(),
        crumbs,
        "the header reads the dashboard differently once the grid has been visited"
    );
}

/// Each of `crumbs` was painted where the pane header says it drew it, the
/// last in the primary ink and the rest in the secondary, with a muted `›`
/// inside the header between them.
fn assert_painted_as_crumbs(win: &mut Live, crumbs: &[String]) {
    let header = win
        .app
        .pane_header()
        .cloned()
        .expect("the canvas drew a pane header");
    // A pane that draws a part of the node, such as the dashboard's hero
    // chart, follows the node's crumbs with its own title.
    let drawn: Vec<String> = header.crumbs.iter().map(|(c, _)| c.clone()).collect();
    assert!(
        drawn.starts_with(crumbs) && drawn.len() <= crumbs.len() + 1,
        "the header drew {drawn:?}, not the crumbs the hook names, {crumbs:?}"
    );
    let shapes = win.shapes();
    let painted = inks(&shapes);
    let sem = semantic(Mode::Light.is_dark());
    for (i, (crumb, at)) in header.crumbs.iter().enumerate() {
        let want = if i + 1 == drawn.len() {
            ink(sem.text.primary)
        } else {
            ink(sem.text.secondary)
        };
        let (_, _, got) = painted
            .iter()
            .find(|(text, rect, _)| text == crumb && rect.expand(0.5).contains_rect(*at))
            .unwrap_or_else(|| panic!("no galley reading {crumb:?} landed at {at:?}"));
        assert_eq!(*got, want, "the crumb {crumb:?} painted in the wrong ink");
    }
    let row = header.crumbs[0].1.y_range();
    let (_, _, sep_ink) = painted
        .iter()
        .find(|(text, rect, _)| text == "\u{203a}" && row.contains(rect.center().y))
        .unwrap_or_else(|| panic!("no separator glyph landed in the pane header"));
    assert_eq!(
        *sep_ink,
        ink(sem.text.muted),
        "the crumb separator is not painted text.muted"
    );
}

/// **The header names the dashboard as the node, not as a view of the table.**
///
/// This relabels the dashboard node before the window opens: the header has
/// to read the node's own label, and the spine's row under that label carries
/// the bar.
#[test]
fn the_pane_header_names_the_dashboard_as_the_node_it_is() {
    let mut boot = housing_boot();
    let table = boot
        .protocol
        .table
        .clone()
        .expect("the housing file holds a table");
    let id = brightfield_protocol::graph::generated_dashboard_id(&table);
    for graph in [
        &mut boot.protocol.graph_collapsed,
        &mut boot.protocol.graph_full,
        &mut boot.protocol.graph_exploded,
        &mut boot.protocol.graph_contracted,
    ] {
        graph
            .nodes
            .get_mut(&id)
            .expect("the held table's dashboard is a node of each graph")
            .label = "overview".to_string();
    }
    let mut win = Live::open(boot);
    win.settle();
    win.expand_spine();
    win.show_dashboard();

    assert_eq!(win.app.canvas_holds(), &the_dashboard(&win.app));
    assert_eq!(
        win.app.header_crumbs(),
        vec![
            "california_housing_sample".to_string(),
            "overview".to_string(),
        ],
        "the header's last crumb is not the dashboard node's own label"
    );
    let row = win.row("overview");
    // What kind of row it is is the model's account; the list draws its mark.
    assert_eq!(
        (row.role, spine_row(&win, "overview").kind.as_str()),
        (SpineRole::Asset, "dashboard"),
        "the relabelled dashboard is not an asset row of kind dashboard"
    );
    assert!(
        row.on_canvas.is_some(),
        "the dashboard's own row does not carry the on-canvas bar"
    );
}

/// With the graph on the canvas there is no pane header: the graph's head
/// names it, and its trailing counts are the graph's own — not a literal, and
/// not the same two numbers on two different graphs.
#[test]
fn the_graph_head_reads_the_graphs_own_counts() {
    let mut housing = Live::open(housing_boot());
    housing.settle();
    housing.expand_spine();
    housing.click_chip();
    assert_eq!(
        housing.app.canvas_holds(),
        &CanvasHolds::Graph,
        "the chip did not put the graph on the canvas"
    );
    assert!(
        housing.app.header_crumbs().is_empty(),
        "the graph has no pane header to name it"
    );
    let housing_counts = housing
        .app
        .header_counts()
        .expect("the graph holds the canvas, so its head has counts to say");
    assert_eq!(
        housing_counts,
        counted_pair(
            housing.app.protocol_model().node_count(),
            housing.app.protocol_model().step_count(),
        ),
        "the housing graph's counts are not the graph's own node and step counts"
    );
    let shapes = housing.shapes();
    assert!(
        inks(&shapes)
            .iter()
            .any(|(text, _, _)| *text == housing_counts),
        "the graph's head did not draw its counts"
    );

    let mut cross = crosswalk();
    cross.settle();
    assert_eq!(
        cross.app.canvas_holds(),
        &CanvasHolds::Graph,
        "a manifest with no chart gives the graph the canvas from the start"
    );
    let cross_counts = cross
        .app
        .header_counts()
        .expect("the graph holds the canvas, so its head has counts to say");
    assert_eq!(
        cross_counts,
        counted_pair(
            cross.app.protocol_model().node_count(),
            cross.app.protocol_model().step_count(),
        ),
        "the crosswalk graph's counts are not the graph's own node and step counts"
    );

    assert_ne!(
        housing_counts, cross_counts,
        "the housing graph and the crosswalk manifest have different node and \
         step counts, and the head drew the same text for both"
    );
}

/// `graph_counts`' own pluralisation, independently — [`ProtocolModel::graph_counts`]
/// composes this from a private `counted`, so a test asserting against the
/// production text has to spell the rule rather than import it.
fn counted_pair(nodes: usize, steps: usize) -> String {
    let noun = |n: usize, word: &str| {
        if n == 1 {
            format!("{n} {word}")
        } else {
            format!("{n} {word}s")
        }
    };
    format!("{} \u{b7} {}", noun(nodes, "node"), noun(steps, "step"))
}

// ---------------------------------------------------------------------------
// A dashboard a run contract names, and a Protocol of more than one table
// ---------------------------------------------------------------------------

/// A contract whose run published a dashboard from the table it tallied.
fn dashboard_contract() -> Live {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-protocol/fixtures/dashboard_run.contract.json");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let inputs = brightfield_shell::protocol::load_contract_str(&bytes)
        .unwrap_or_else(|e| panic!("load {}: {e}", path.display()));
    Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ))
}

/// **AC3.** A run contract whose assets include a dashboard reaches the spine
/// as a dashboard row and the graph as a dashboard node, not as a file.
///
/// The row is read off the drawn frame and the node off the graph the canvas
/// draws, which is the one the graph chip puts there: a contract dashboard
/// folded into a produced file reads `file` on both.
///
/// Watched redden, one mutation: mapping `ContractAssetKind::Dashboard` back
/// to `AssetKind::File` in `build_contract_view` — the row reads `file`.
#[test]
fn a_contract_dashboard_is_a_dashboard_row_and_a_dashboard_node() {
    let mut win = dashboard_contract();
    win.settle();

    let row = win.row("widgets_overview");
    assert_eq!(
        (
            row.role,
            spine_row(&win, "widgets_overview").kind.as_str(),
            row.depth
        ),
        (SpineRole::Asset, "dashboard", 0),
        "the contract's dashboard is not an asset row of kind dashboard"
    );
    assert_eq!(
        row.mark,
        Some(StepMark::Ok),
        "the run published the dashboard, so its row says it is there"
    );
    let labels: Vec<String> = win.rows().iter().map(|r| r.label.clone()).collect();
    let at = |want: &str| labels.iter().position(|l| l == want);
    assert!(
        at("publish") < at("widgets_overview") && at("widget_tally") < at("publish"),
        "the dashboard does not follow the step that published it from the \
         table: {labels:?}"
    );

    assert!(
        win.app.graph_on_canvas(),
        "a contract with no chart open holds the graph"
    );
    let graph = win.app.protocol_model().displayed_graph();
    let node = graph
        .nodes
        .get("asset.widgets_demo.widgets_overview")
        .expect("the graph the canvas draws has the dashboard");
    assert_eq!(
        node.kind,
        brightfield_protocol::graph::AssetKind::Dashboard,
        "the graph the canvas draws holds the contract's dashboard as {:?}",
        node.kind
    );
}

/// A boot over [`housing`] whose Protocol has a second table: the one-step
/// Protocol's `load`, and a `by_age` step that summarises the table it made.
///
/// The engine holds the table the file opened as and nothing else, which is
/// the pair AC4 is about — one tabular node the session can list and one it
/// cannot.
fn housing_with_a_second_table() -> Boot {
    let mut boot = housing_boot();
    let manifest = "name: california_housing_sample\n\
                    engine: duckdb\n\
                    steps:\n  \
                    - name: load\n    \
                    sql: models/load.sql\n    \
                    depends_on:\n      \
                    - './california_housing_sample.csv'\n    \
                    produces:\n      \
                    - california_housing_sample\n  \
                    - name: by_age\n    \
                    sql: models/by_age.sql\n    \
                    produces:\n      \
                    - rooms_by_age\n";
    let models = [
        (
            "models/load.sql",
            "CREATE OR REPLACE TABLE california_housing_sample AS \
             SELECT * FROM read_csv('./california_housing_sample.csv');\n",
        ),
        (
            "models/by_age.sql",
            "CREATE OR REPLACE TABLE rooms_by_age AS SELECT house_age, \
             avg(avg_rooms) AS rooms FROM california_housing_sample GROUP BY house_age;\n",
        ),
    ];
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the two-table manifest loads: {e}"));
    let table = boot
        .protocol
        .table
        .clone()
        .expect("the housing file holds a table");
    inputs.hold_table(table);
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    boot
}

impl Live {
    /// Click the `grid` row listed under the asset row labelled `node`.
    fn click_grid_under(&mut self, node: &str) {
        let rows = self.rows();
        let at = rows
            .iter()
            .position(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| panic!("the rail drew no asset row labelled {node:?}"));
        let grid = rows
            .get(at + 1)
            .filter(|row| row.role == SpineRole::View && row.label == "grid")
            .unwrap_or_else(|| panic!("no grid row stands under {node:?}"));
        let centre = grid.rect.center();
        self.run(vec![click_at(centre), Vec::new(), Vec::new()]);
    }
}

/// **AC4.** On a Protocol with more than one table node each table row
/// carries a `grid` row, and a click on one lands on that node's grid: the
/// rows, for the table the engine holds; an empty state naming the node, for
/// the one it does not.
///
/// `3244` is the population in the housing file's first row, the cell
/// `clicking_a_view_row_moves_the_canvas_and_the_bar_with_it` reads for the
/// same reason: a grid drawing the session's rows draws it, and a grid of a
/// node the session does not hold must not.
///
/// Watched redden, two mutations: listing views under the held table alone in
/// `ProtocolModel::spine` (`has_views` back to `table == row.id`) — no grid
/// row stands under `rooms_by_age`; and dropping the `grid_unheld` branch in
/// the canvas draw — the second table's grid draws the first table's rows.
#[test]
fn each_table_carries_a_grid_row_and_its_click_lands_on_that_nodes_grid() {
    let mut win = Live::open(housing_with_a_second_table());
    win.settle();

    // The kind is the model's account of each row, read beside the drawn
    // row's role, label and depth.
    let kinds: Vec<String> = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .map(|row| row.kind)
        .collect();
    let shape: Vec<(SpineRole, String, String, u8)> = win
        .rows()
        .iter()
        .filter(|row| row.role != SpineRole::Column && row.role != SpineRole::Caption)
        .zip(kinds)
        .map(|(row, kind)| (row.role, row.label.clone(), kind, row.depth))
        .collect();
    let row =
        |role, label: &str, kind: &str, depth| (role, label.to_string(), kind.to_string(), depth);
    assert_eq!(
        shape,
        vec![
            row(
                SpineRole::Asset,
                "./california_housing_sample.csv",
                "file",
                0
            ),
            row(SpineRole::Step, "load", "sql \u{b7} not run", 0),
            row(SpineRole::Asset, "california_housing_sample", "table", 0),
            row(SpineRole::View, "grid", "view", 1),
            row(SpineRole::Step, "by_age", "sql \u{b7} not run", 0),
            row(SpineRole::Asset, "rooms_by_age", "table", 0),
            row(SpineRole::View, "grid", "view", 1),
            // After the table it reads, in the outline's topological order —
            // the one the rail, the canvas and the render proof share — which
            // puts the table's two consumers in the order that sorts them.
            row(SpineRole::Asset, "dashboard", "dashboard", 0),
        ],
        "each table of the Protocol does not carry its own grid row"
    );

    let second = "asset.california_housing_sample.rooms_by_age".to_string();
    assert!(
        win.app
            .protocol_model()
            .layout()
            .view_chips
            .contains_key(&second),
        "the graph gives the second table no grid chip, though the spine gives \
         it a grid row"
    );

    win.click_grid_under("rooms_by_age");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: second,
            view: NodeView::Grid,
        },
        "the second table's grid row did not put that node's grid on the canvas"
    );
    let drawn: Vec<String> = texts(&win.shapes())
        .into_iter()
        .map(|(t, _, _)| t)
        .collect();
    assert!(
        drawn.contains(&brightfield_shell::window::unheld_grid_headline(
            "rooms_by_age"
        )),
        "the grid of a node the engine does not hold drew no empty state naming \
         it: {drawn:?}"
    );
    assert!(
        !drawn.iter().any(|t| t == "3244"),
        "the grid of the second table drew the first table's rows"
    );
    assert_eq!(
        win.app.header_crumbs(),
        vec!["by_age".to_string(), "rooms_by_age".to_string()],
        "the header does not name the second table and the step that made it"
    );

    win.click_grid_under("california_housing_sample");
    let drawn: Vec<String> = texts(&win.shapes())
        .into_iter()
        .map(|(t, _, _)| t)
        .collect();
    assert!(
        drawn.iter().any(|t| t == "3244"),
        "the held table's grid drew none of its rows after the second table's \
         empty one"
    );
    assert!(
        !drawn.contains(&brightfield_shell::window::unheld_grid_headline(
            "california_housing_sample"
        )),
        "the held table's grid drew the empty state of a node the engine lacks"
    );
}

// ---------------------------------------------------------------------------
// The spine leads with the model
// ---------------------------------------------------------------------------

/// The five sources of the star Protocol, in the order a folder of them is
/// read: a fact table, `orders`, that joins two dimensions, and two sources
/// nothing joins.
const STAR: [&str; 5] = ["customers", "holidays", "orders", "products", "weather"];

/// The star's joins: the fact table to each dimension.
const STAR_JOINS: [(&str, &str); 2] = [("orders", "customers"), ("orders", "products")];

/// A Protocol of `tables` as a Protocol of several sources is written: a load
/// step per table reading its file into `raw_<table>`, then a step per table
/// making `<table>` from that. The manifest, and each model's path and SQL.
fn sources_manifest(name: &str, tables: &[&str]) -> (String, Vec<(String, String)>) {
    let mut manifest = format!("name: {name}\nengine: duckdb\nsteps:\n");
    let mut models = Vec::new();
    for t in tables {
        manifest.push_str(&format!(
            "  - name: load_{t}\n    sql: models/01_load_{t}.sql\n    depends_on:\n      \
             - './{t}.csv'\n    produces:\n      - raw_{t}\n"
        ));
        models.push((
            format!("models/01_load_{t}.sql"),
            format!("CREATE OR REPLACE TABLE raw_{t} AS SELECT * FROM read_csv('./{t}.csv');\n"),
        ));
    }
    for t in tables {
        manifest.push_str(&format!(
            "  - name: silver_{t}\n    sql: models/02_silver_{t}.sql\n    produces:\n      - {t}\n"
        ));
        models.push((
            format!("models/02_silver_{t}.sql"),
            format!("CREATE OR REPLACE TABLE {t} AS SELECT * FROM raw_{t};\n"),
        ));
    }
    (manifest, models)
}

/// The star Protocol, its model making `joins`, or with no model for `None`,
/// on a window of its own.
fn star_boot(joins: Option<&[(&str, &str)]>) -> Boot {
    let (manifest, models) = sources_manifest("star", &STAR);
    manifest_boot(&manifest, &models, &STAR, joins)
}

/// A window over `manifest` and its `models`, its model holding `tables` and
/// making `joins`, or with no model for `None`.
fn manifest_boot(
    manifest: &str,
    models: &[(String, String)],
    tables: &[&str],
    joins: Option<&[(&str, &str)]>,
) -> Boot {
    Boot::protocol(
        manifest_inputs(manifest, models, tables, joins),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
}

/// The inputs [`manifest_boot`] opens a window over.
fn manifest_inputs(
    manifest: &str,
    models: &[(String, String)],
    tables: &[&str],
    joins: Option<&[(&str, &str)]>,
) -> brightfield_shell::protocol::ProtocolInputs {
    let models: Vec<(&str, &str)> = models
        .iter()
        .map(|(path, sql)| (path.as_str(), sql.as_str()))
        .collect();
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the manifest loads: {e}"));
    inputs.model_joins = joins.map(|joins| ModelJoins {
        tables: tables.iter().map(|t| (*t).to_string()).collect(),
        joins: joins
            .iter()
            .map(|(from, to)| ((*from).to_string(), (*to).to_string()))
            .collect(),
    });
    inputs
}

/// The rows of the spine proper, as the last frame drew them: under its head
/// and above the outline's caption.
fn spine_proper(win: &Live) -> Vec<SpineRowDrawn> {
    win.rows()
        .into_iter()
        .skip(1)
        .take_while(|row| row.role != SpineRole::Caption)
        .collect()
}

/// The source a row of the star's spine is one of — its file, its load, its
/// raw table, the step that makes its table, or its table — or `None` for the
/// model step and the heading, which are no source's.
fn source_of(row: &SpineRowDrawn) -> Option<String> {
    if matches!(row.role, SpineRole::Model | SpineRole::Unjoined) {
        return None;
    }
    let label = row.label.as_str();
    let name = label
        .strip_prefix("./")
        .and_then(|l| l.strip_suffix(".csv"))
        .or_else(|| label.strip_prefix("load_"))
        .or_else(|| label.strip_prefix("raw_"))
        .or_else(|| label.strip_prefix("silver_"))
        .unwrap_or(label);
    Some(name.to_string())
}

/// **The joined tables lead, each beside the tables it joins**: on a star of
/// three tables and two sources nothing joins, the fact table's rows, then
/// each dimension's, then the model step, then the heading and the two loose
/// sources in the order the spine listed them before.
///
/// Read at two grains. The table rows with the model step and the heading in
/// between are the order the design names; and every row of the spine proper is
/// one source's or one of those two, each source's rows standing together, so
/// a file or a load left behind in the outline's order fails here.
#[test]
fn joined_tables_lead_and_each_sits_beside_its_partner() {
    let mut win = Live::open(star_boot(Some(&STAR_JOINS)));
    win.settle();
    let spine = spine_proper(&win);

    let landmarks: Vec<(SpineRole, String)> = spine
        .iter()
        .filter(|row| {
            matches!(row.role, SpineRole::Model | SpineRole::Unjoined)
                || (row.role == SpineRole::Asset && STAR.contains(&row.label.as_str()))
        })
        .map(|row| (row.role, row.label.clone()))
        .collect();
    let asset = |label: &str| (SpineRole::Asset, label.to_string());
    assert_eq!(
        landmarks,
        vec![
            asset("orders"),
            asset("customers"),
            asset("products"),
            (SpineRole::Model, "model".to_string()),
            (
                SpineRole::Unjoined,
                "NO JOIN   \u{b7}   2 sources".to_string()
            ),
            asset("holidays"),
            asset("weather"),
        ],
        "the spine does not lead with the joined tables"
    );
    let model = spine
        .iter()
        .find(|row| row.role == SpineRole::Model)
        .expect("the model step is drawn");
    assert_eq!(model.kind, "2 joins", "the model step counts its joins");

    // Each source's rows together, in the order above.
    let mut runs: Vec<Option<String>> = Vec::new();
    for row in &spine {
        let source = source_of(row);
        if runs.last() != Some(&source) {
            runs.push(source);
        }
    }
    let run = |s: &str| Some(s.to_string());
    assert_eq!(
        runs,
        vec![
            run("orders"),
            run("customers"),
            run("products"),
            None,
            run("holidays"),
            run("weather"),
        ],
        "a source's rows are split: {:?}",
        spine.iter().map(|r| r.label.as_str()).collect::<Vec<_>>()
    );
    // Each source's five rows: its file, its load, its raw table, the step that
    // makes its table, and its table.
    for source in STAR {
        let count = spine
            .iter()
            .filter(|row| source_of(row).as_deref() == Some(source))
            .count();
        assert_eq!(count, 5, "{source} has {count} rows on the spine, not 5");
    }

    // The loose sources keep the order the spine gives them with no model.
    let mut before = Live::open(star_boot(None));
    before.settle();
    let loose: Vec<String> = spine_proper(&before)
        .into_iter()
        .filter(|row| {
            row.role == SpineRole::Asset && ["holidays", "weather"].contains(&row.label.as_str())
        })
        .map(|row| row.label)
        .collect();
    assert_eq!(loose, ["holidays", "weather"]);
}

/// **One curve per join**, drawn in the gutter between the rows of the two
/// tables it joins: each starts and ends at a table row's middle, left of the
/// row's marker and inside the rail, and two whose rows overlap take two
/// lanes, so neither runs over the other.
///
/// A second pair of tables joined twice draws two curves for them, since a
/// curve is a join and not a pair of tables.
#[test]
fn one_curve_per_join() {
    let mut win = Live::open(star_boot(Some(&STAR_JOINS)));
    win.settle();
    let rows = spine_proper(&win);
    let curves = win.app.spine_curves().to_vec();
    let mut pairs: Vec<(&str, &str)> = curves
        .iter()
        .map(|c| (c.from.as_str(), c.to.as_str()))
        .collect();
    pairs.sort_unstable();
    assert_eq!(pairs, [("orders", "customers"), ("orders", "products")]);

    for curve in &curves {
        let row = |label: &str| {
            rows.iter()
                .find(|r| r.role == SpineRole::Asset && r.label == label)
                .unwrap_or_else(|| panic!("no row for {label}"))
        };
        let (from, to) = (row(&curve.from), row(&curve.to));
        let [start, _, _, end] = curve.points;
        assert_eq!(
            start.y,
            from.rect.center().y,
            "{curve:?} starts off its row"
        );
        assert_eq!(end.y, to.rect.center().y, "{curve:?} ends off its row");
        // The join curves have a gutter of their own, left of the rows: the
        // step row's gutter, which draws the graph's edges, starts where
        // each row does, and no curve reaches into it.
        for at in [start, end] {
            assert!(
                at.x < from.rect.left(),
                "{curve:?} reaches into the row at {at:?}"
            );
        }
        let body = win.app.spine_body().expect("the rail drew its spine");
        assert!(
            curve.reach > body.left() && curve.reach < start.x,
            "{curve:?} does not bow out into the gutter inside the rail"
        );
    }
    let lanes: std::collections::BTreeSet<usize> = curves.iter().map(|c| c.lane).collect();
    assert_eq!(
        lanes.len(),
        2,
        "the two curves from orders overlap and share a lane: {curves:?}"
    );

    let twice = [
        ("orders", "customers"),
        ("orders", "customers"),
        ("orders", "products"),
    ];
    let mut win = Live::open(star_boot(Some(&twice)));
    win.settle();
    assert_eq!(
        win.app.spine_curves().len(),
        3,
        "two joins between orders and customers draw one curve"
    );
}

/// **A Protocol with no joins keeps today's order**: a model that joins no two
/// tables draws the spine the outline gives, row for row, as a Protocol with
/// no model does — no model step, no heading and no curve.
#[test]
fn a_protocol_with_no_joins_keeps_todays_order() {
    let shape = |boot: Boot| {
        let mut win = Live::open(boot);
        win.settle();
        let rows: Vec<(SpineRole, String, String, u8, egui::Rect)> = win
            .rows()
            .iter()
            .map(|r| {
                (
                    r.role,
                    r.label.clone(),
                    r.kind.clone(),
                    r.depth,
                    r.name_rect,
                )
            })
            .collect();
        (rows, win.app.spine_curves().len())
    };
    let (today, none) = shape(star_boot(None));
    assert_eq!(none, 0);
    assert!(
        today
            .iter()
            .all(|(role, ..)| !matches!(role, SpineRole::Model | SpineRole::Unjoined)),
        "a Protocol with no model draws a model step or a heading"
    );
    for joins in [
        &[][..],
        &[("orders", "orders")][..],
        &[("orders", "nowhere")][..],
    ] {
        let (rows, curves) = shape(star_boot(Some(joins)));
        assert_eq!(
            rows, today,
            "a model joining {joins:?} moved the spine's rows"
        );
        assert_eq!(curves, 0, "a model joining {joins:?} drew a curve");
    }
}

/// A shop of five sources where some rows are not a table's own: `orders`
/// keeps its failed rows, `customers` and `products` are two sheets read out
/// of one workbook, `order_details` is made from two joined tables and
/// `daily_weather` from `weather`, one of the two sources with no join.
fn shop() -> (String, Vec<(String, String)>) {
    let step = |name: &str, reads: Option<&str>, makes: &str, sql: &str| {
        let depends = reads.map_or_else(String::new, |file| {
            format!("    depends_on:\n      - '{file}'\n")
        });
        (
            format!(
                "  - name: {name}\n    sql: models/{name}.sql\n{depends}    produces:\n      \
                 - {makes}\n"
            ),
            (
                format!("models/{name}.sql"),
                format!("CREATE OR REPLACE TABLE {makes} AS {sql};\n"),
            ),
        )
    };
    let steps = [
        step(
            "load_orders",
            Some("./orders.csv"),
            "raw_orders",
            "SELECT 1 AS id",
        ),
        step(
            "load_customers",
            Some("./dims.xlsx"),
            "raw_customers",
            "SELECT 1 AS id",
        ),
        step(
            "load_products",
            Some("./dims.xlsx"),
            "raw_products",
            "SELECT 1 AS id",
        ),
        step(
            "load_weather",
            Some("./weather.csv"),
            "raw_weather",
            "SELECT 1 AS id",
        ),
        step(
            "load_zones",
            Some("./zones.csv"),
            "raw_zones",
            "SELECT 1 AS id",
        ),
        step("silver_orders", None, "orders", "SELECT * FROM raw_orders"),
        step(
            "failed_orders",
            None,
            "orders__failed",
            "SELECT * FROM raw_orders",
        ),
        step(
            "silver_customers",
            None,
            "customers",
            "SELECT * FROM raw_customers",
        ),
        step(
            "silver_products",
            None,
            "products",
            "SELECT * FROM raw_products",
        ),
        step(
            "silver_weather",
            None,
            "weather",
            "SELECT * FROM raw_weather",
        ),
        step("silver_zones", None, "zones", "SELECT * FROM raw_zones"),
        step(
            "detail_orders",
            None,
            "order_details",
            "SELECT * FROM orders JOIN customers USING (id)",
        ),
        step(
            "sum_weather",
            None,
            "daily_weather",
            "SELECT * FROM weather",
        ),
    ];
    let mut manifest = "name: shop\nengine: duckdb\nsteps:\n".to_string();
    let mut models = Vec::new();
    for (text, model) in steps {
        manifest.push_str(&text);
        models.push(model);
    }
    (manifest, models)
}

/// **A row that is no table's own stands where what it is made from puts it**:
/// the failed-rows table with its table, a workbook two joined tables are read
/// out of above both, an asset made from joined tables after the model step
/// and before the heading, and an asset made from a source nothing joins
/// after every such source.
#[test]
fn rows_that_are_no_tables_own_stand_where_they_are_made() {
    let (manifest, models) = shop();
    let tables = ["orders", "customers", "products", "weather", "zones"];
    let joins = [("orders", "customers"), ("orders", "products")];
    let mut inputs = manifest_inputs(&manifest, &models, &tables, Some(&joins));
    // The failed-rows table holds rows, so the spine lists it.
    inputs.assets.insert(
        "asset.shop.orders__failed".to_string(),
        AssetMeta {
            row_count: Some(2),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
        },
    );
    let mut win = Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ));
    win.settle();
    let spine = spine_proper(&win);
    let labels: Vec<&str> = spine.iter().map(|r| r.label.as_str()).collect();
    let at = |label: &str| {
        let found: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(_, l)| **l == label)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            found.len(),
            1,
            "{label} is listed {} times: {labels:?}",
            found.len()
        );
        found[0]
    };
    let heading = labels
        .iter()
        .position(|l| l.starts_with("NO JOIN"))
        .unwrap_or_else(|| panic!("no heading: {labels:?}"));

    // The failed-rows table among the orders' own rows, before the next
    // table's.
    assert!(
        at("./orders.csv") < at("orders__failed") && at("orders__failed") < at("./dims.xlsx"),
        "the failed-rows table left its table's rows: {labels:?}"
    );
    // The workbook once, above both tables read out of it, with the first.
    assert!(
        at("./dims.xlsx") < at("raw_customers") && at("raw_customers") < at("raw_products"),
        "the workbook does not stand above both its tables: {labels:?}"
    );
    // Made from two joined tables: after the model step, before the heading.
    assert!(
        at("model") < at("order_details") && at("order_details") < heading,
        "the asset made from joined tables is not under the model step: {labels:?}"
    );
    // Made from a source nothing joins: after the rows of every such source,
    // `zones` among them, which it is not made from.
    assert!(
        at("weather") < at("zones") && at("zones") < at("daily_weather"),
        "the asset made from a loose source is not after the loose sources: {labels:?}"
    );
    assert_eq!(
        labels.last(),
        Some(&"daily_weather"),
        "the asset made from a loose source is not last: {labels:?}"
    );
    // And no row above an asset it is made from: each step row stands right
    // above the asset it makes, as the outline's order has it.
    for pair in spine.windows(2) {
        if pair[0].role == SpineRole::Step {
            assert_eq!(
                pair[1].role,
                SpineRole::Asset,
                "{:?} stands above no asset",
                pair[0].label
            );
        }
    }
}

/// **A table joined to many keeps the gutter narrow**: eight joins from one
/// table take eight lanes, which share the gutter's widest rather than each
/// taking a lane's width, so every name moves right by no more than that and
/// every curve stays inside the rail.
#[test]
fn a_table_joined_to_many_keeps_the_gutter_narrow() {
    let tables = ["orders", "d1", "d2", "d3", "d4", "d5", "d6", "d7", "d8"];
    let joins: Vec<(&str, &str)> = tables[1..].iter().map(|d| ("orders", *d)).collect();
    let (manifest, models) = sources_manifest("hub", &tables);
    let names = |joins: Option<&[(&str, &str)]>| {
        let mut win = Live::open(manifest_boot(&manifest, &models, &tables, joins));
        win.settle();
        let rows: std::collections::BTreeMap<String, (f32, egui::Rect)> = spine_proper(&win)
            .into_iter()
            .filter(|r| r.role == SpineRole::Asset)
            .map(|r| (r.label.clone(), (r.name_rect.left(), r.rect)))
            .collect();
        let rail = win.app.spine_body().expect("the rail drew its spine");
        (rows, win.app.spine_curves().to_vec(), rail)
    };
    let (before, _, _) = names(None);
    let (after, curves, rail) = names(Some(&joins));
    assert_eq!(curves.len(), 8);
    let lanes: std::collections::BTreeSet<usize> = curves.iter().map(|c| c.lane).collect();
    assert_eq!(
        lanes.len(),
        8,
        "each join from orders takes a lane of its own"
    );
    for (label, (left, _)) in &after {
        let moved = left - before[label].0;
        assert!(
            moved <= brightfield_shell::protocol::SPINE_GUTTER_MAX + 0.01,
            "{label}'s name moved {moved} right, past the gutter's widest"
        );
    }
    for curve in &curves {
        assert!(
            curve.reach > rail.left(),
            "{curve:?} reaches out of the rail at {}",
            rail.left()
        );
    }
}

/// A folder holding a model file: the retail model `tests/discovery.rs` reads,
/// beside a manifest of its eight tables.
fn retail_folder() -> std::path::PathBuf {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("navigator-spine-retail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("a folder for the Protocol");
    let tables = [
        "customers",
        "stores",
        "products",
        "categories",
        "transactions",
        "loyalty_visits",
        "customer_segments",
        "promo_codes",
    ];
    let (manifest, models) = sources_manifest("retail_extract", &tables);
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("the manifest writes");
    for (path, sql) in models {
        std::fs::write(dir.join(path), sql).expect("a model writes");
    }
    std::fs::copy(&fixture, dir.join("model.ossie.yaml")).expect("the model file copies");
    dir
}

/// **A Protocol folder's spine is led by the joins its model file makes**: the
/// retail model read off disk, the table with the most joins first and the
/// rest breadth first by name, and a join dovetail only proposed, which the
/// model pane offers for review, neither counted nor curved — so the table it
/// would join is listed with the sources with no join.
#[test]
fn a_protocol_folder_reads_its_joins_from_its_model_file() {
    let dir = retail_folder();
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        dir.join("arcform.yaml").to_str().expect("utf-8 path"),
    )
    .unwrap_or_else(|e| panic!("the retail Protocol loads: {e}"));
    let mut win = Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ));
    win.settle();
    let tables = [
        "customers",
        "stores",
        "products",
        "categories",
        "transactions",
        "loyalty_visits",
        "customer_segments",
        "promo_codes",
    ];
    let landmarks: Vec<String> = spine_proper(&win)
        .iter()
        .filter(|row| {
            matches!(row.role, SpineRole::Model | SpineRole::Unjoined)
                || (row.role == SpineRole::Asset && tables.contains(&row.label.as_str()))
        })
        .map(|row| match row.role {
            SpineRole::Model => format!("{} ({})", row.label, row.kind),
            _ => row.label.clone(),
        })
        .collect();
    assert_eq!(
        landmarks,
        [
            "transactions",
            "customers",
            "products",
            "stores",
            "loyalty_visits",
            "categories",
            "model (6 joins)",
            "NO JOIN   \u{b7}   2 sources",
            "customer_segments",
            "promo_codes",
        ]
    );
    assert_eq!(win.app.spine_curves().len(), 6);
    let _ = std::fs::remove_dir_all(&dir);
}

// The pair of baselines: the star's rail in each theme, through the crate's
// real capture path, diffed with the `UPDATE_SNAPSHOTS=1` workflow
// `tests/front_door.rs` uses.

/// Photograph the star's window in `mode`, guarded first: under
/// `UPDATE_SNAPSHOTS=1` a snapshot writes whatever it is handed, so a guard
/// behind it would author a golden of the wrong window.
fn spine_model_first_surface(mode: Mode, name: &str) {
    // Tall enough for the whole spine — each source's rows, the model step,
    // the heading and the loose sources — to stand above the outline's caption.
    let size = (1280.0, 1300.0);
    let mut win = Live::at(star_boot(Some(&STAR_JOINS)), size);
    win.settle();
    assert_eq!(
        win.app.spine_curves().len(),
        2,
        "{name}: the guard window drew no curves"
    );
    let body = win.app.spine_body().expect("the rail drew its spine");
    let outline = win
        .rows()
        .into_iter()
        .filter(|row| row.role == SpineRole::Caption)
        .nth(1)
        .expect("the outline's caption is drawn");
    assert!(
        outline.rect.bottom() <= body.bottom(),
        "{name}: the spine runs past the rail at {size:?}, so the picture would not show it whole"
    );
    let out =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.capture.png"));
    let (w, h) = brightfield_shell::capture::capture_png_at(
        star_boot(Some(&STAR_JOINS)),
        mode,
        1.0,
        size,
        &out,
        Vec::new(),
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, name);
}

#[test]
fn spine_model_first_light_surface() {
    spine_model_first_surface(Mode::Light, "spine_model_first_light");
}

#[test]
fn spine_model_first_dark_surface() {
    spine_model_first_surface(Mode::Dark, "spine_model_first_dark");
}

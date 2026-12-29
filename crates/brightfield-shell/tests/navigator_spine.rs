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

// ---------------------------------------------------------------------------
// The rows, in order, each with its label, kind, depth and marker
// ---------------------------------------------------------------------------

/// Opening the fixture draws the spine: the file, the step that reads
/// it with its kind and run state, the table, that table's grid as a child
/// row, and the dashboard that reads the table as an asset of its own. No
/// column is listed under them: the Columns tab lists the table's columns.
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
    let want: Vec<(SpineRole, &str, &str, u8, Option<StepMark>)> = vec![
        (SpineRole::Caption, "SPINE   \u{b7}   1 step", "", 0, None),
        (SpineRole::StageHeader, "Acquire", "", 0, Some(StepMark::Ok)),
        (
            SpineRole::Asset,
            "./california_housing_sample.csv",
            "",
            1,
            Some(StepMark::Ok),
        ),
        (
            SpineRole::StageHeader,
            "Shape",
            "",
            0,
            Some(StepMark::NotRun),
        ),
        (
            SpineRole::Asset,
            "california_housing_sample",
            "",
            1,
            Some(StepMark::NotRun),
        ),
        (
            SpineRole::StageHeader,
            "Publish",
            "",
            0,
            Some(StepMark::NotRun),
        ),
        (
            SpineRole::Asset,
            "dashboard",
            "Dashboard",
            1,
            Some(StepMark::Ok),
        ),
    ];

    assert_eq!(
        drawn, want,
        "the rail drew a different Protocol than the one this file opened"
    );
}

/// **The run state.** The step row's words are the model's, not a literal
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
    assert_eq!(
        fresh.row("california_housing_sample").mark,
        Some(StepMark::NotRun)
    );
    assert_eq!(
        spine_row(&fresh, "california_housing_sample").state,
        Some(SpineState::NotRun)
    );

    // Move the step to Ok: the merged 1:1 (load -> california_housing_sample)
    // row carries the producing step's Ok mark.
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

    let merged = win.row("california_housing_sample");
    assert_eq!(
        merged.mark,
        Some(StepMark::Ok),
        "the merged row reflects the producing step's Ok state"
    );
    assert_eq!(
        spine_row(&win, "california_housing_sample").state,
        Some(SpineState::Ok),
    );

    // Asset measured as materialised while step status stays unrecorded.
    let mut boot = housing_boot();
    boot.protocol.assets.insert(
        table,
        AssetMeta {
            row_count: Some(240),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
            contract_kind: brightfield_protocol::contract::ContractAssetKind::Table,
            path: None,
            produced_by: None,
        },
    );
    let mut win = Live::open(boot);
    win.settle();
    win.expand_spine();
    assert_eq!(
        win.row("california_housing_sample").mark,
        Some(StepMark::Ok),
        "an asset a run materialised draws Ok"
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
                contract_kind: brightfield_protocol::contract::ContractAssetKind::Table,
                path: None,
                produced_by: None,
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
            contract_kind: brightfield_protocol::contract::ContractAssetKind::Table,
            path: None,
            produced_by: None,
        },
    );
    let mut win = Live::open(boot);
    win.settle();
    let merged = spine_row(&win, "california_housing_sample");
    assert_eq!(merged.output.as_deref(), Some("19,028 rows"));
    assert_eq!(merged.step.as_deref(), Some("load"));

    let rows = win.app.protocol_model().spine();
    let at = |label: &str| rows.iter().position(|r| r.label == label).expect(label);
    let (file, table) = (
        at("./california_housing_sample.csv"),
        at("california_housing_sample"),
    );
    assert!(
        file < table,
        "the file stands above the merged table it feeds"
    );
    assert_eq!(rows[table].step.as_deref(), Some("load"));
    assert!(
        rows[file].lanes.to_below.is_empty(),
        "vertical lanes close cleanly above the Shape StageHeader rather than dangling across it"
    );
    assert!(
        rows[table].lanes.from_above.is_empty(),
        "vertical lanes do not open an orphan stub below the Shape StageHeader"
    );
    assert!(
        rows.iter()
            .filter(|r| matches!(r.role, SpineRole::StageHeader | SpineRole::GroupHeader))
            .all(|r| r.lanes.node.is_none() && r.lanes.through.is_empty()),
        "stage and group headers do not claim gutter nodes or carry vertical lanes through them"
    );
    assert!(
        rows.iter()
            .filter(|r| r.role == SpineRole::PlumbingDrawer)
            .all(|r| r.lanes.node.is_none()),
        "plumbing drawers do not claim gutter nodes"
    );
    assert_eq!(
        rows[file].lanes.node,
        Some(0),
        "the file Asset row occupies lane 0"
    );
    assert_eq!(
        rows[table].lanes.node,
        Some(0),
        "the table Asset row occupies lane 0"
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
            contract_kind: brightfield_protocol::contract::ContractAssetKind::Table,
            path: None,
            produced_by: None,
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
            attempts: None,
            max_attempts: None,
            sql_text: None,
            op: None,
            gate: false,
            start_ms: Some(0),
            duration_ms: Some(2_300),
            reads: std::collections::BTreeSet::new(),
            check: None,
            measure: None,
            stage: None,
            stage_authored: false,
            group: None,
            tags: Vec::new(),
        },
    );
    boot
}

/// **A merged 1:1 step+table row shows its row count and step mark**, while
/// surfacing its measured step duration on row hover as well as in the Step
/// pane header and Run log.
#[test]
fn merged_step_table_row_shows_row_count_and_step_mark() {
    let mut win = Live::open(housing_with_a_timed_load(SeamStatus::Failed));
    win.settle();
    win.expand_spine();

    // Merged 1:1 (load -> california_housing_sample) row carries the failed
    // step's mark, the table's measured row count, and the load step's 2.3s
    // timing metadata.
    let spine_row = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|r| r.label == "california_housing_sample")
        .expect("merged california_housing_sample spine row");
    assert_eq!(
        spine_row.timing.as_ref().map(|t| t.duration.as_str()),
        Some("2.3s"),
        "merged row preserves step timing metadata"
    );

    let table = win.row("california_housing_sample");
    assert_eq!(table.kind, "19,028 rows");
    assert_eq!(table.mark, Some(StepMark::Failed));

    // Hovering the merged row renders its step duration tooltip once the pointer
    // rests over the row past egui's tooltip delay.
    let hover_at = table.rect.center();
    let t0 = win.ctx.input(|i| i.time);
    let _ = win.ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(win.screen),
            time: Some(t0 + 0.05),
            events: vec![egui::Event::PointerMoved(hover_at)],
            ..Default::default()
        },
        |ui| win.app.draw(ui),
    );
    let mut hovered_shapes = Vec::new();
    for dt in [0.5_f64, 1.2, 2.0] {
        let raw = egui::RawInput {
            screen_rect: Some(win.screen),
            time: Some(t0 + dt),
            ..Default::default()
        };
        hovered_shapes = win.ctx.run_ui(raw, |ui| win.app.draw(ui)).shapes;
    }
    let hovered_texts = texts(&hovered_shapes);
    assert!(
        hovered_texts.iter().any(|t| t.0.contains("Duration: 2.3s")),
        "hovering merged step/table row must show Duration: 2.3s tooltip, got {hovered_texts:?}"
    );
    // Move pointer away so the resting row assertion sees no tooltip.
    let _ = win.ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(win.screen),
            time: Some(t0 + 2.5),
            events: vec![egui::Event::PointerMoved(egui::pos2(0.0, 0.0))],
            ..Default::default()
        },
        |ui| win.app.draw(ui),
    );

    let painted = texts(&win.shapes());
    assert!(
        painted
            .iter()
            .any(|(t, rect, _)| t == "19,028 rows" && table.rect.contains_rect(*rect)),
        "the {:?} row painted no row count",
        table.label
    );
}

/// **A standalone timed step row draws its duration when wide, and gives up
/// the timeline column when narrow while keeping what it made.**
#[test]
fn a_step_row_too_narrow_for_its_timeline_keeps_what_it_made() {
    use brightfield_protocol::contract::{StepKind, StepState};
    use brightfield_workbench::arrangement::{self, NAVIGATOR_RAIL};

    let arrangement::Extent::Rail { min, .. } = arrangement::default_arrangement()
        .expect_region(NAVIGATOR_RAIL)
        .extent
    else {
        panic!("the navigator rail is declared a rail");
    };

    let manifest = "\
name: split
steps:
  - name: split
    sql: models/split.sql
    produces:
      - north
      - south
";
    let models = [(
        "models/split.sql",
        "CREATE TABLE north AS SELECT 1 AS id;\n\
         CREATE TABLE south AS SELECT 2 AS id;\n",
    )];
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the multi-output manifest loads: {e}"));
    inputs.statuses.insert("split".to_string(), SeamStatus::Ok);
    inputs.steps.insert(
        "split".to_string(),
        brightfield_protocol::contract_graph::StepView {
            name: "split".to_string(),
            label: "split".to_string(),
            kind: StepKind::Sql,
            state: StepState::Success,
            live_state: None,
            skip_reason: None,
            attempts: None,
            max_attempts: None,
            sql_text: None,
            op: None,
            gate: false,
            start_ms: Some(0),
            duration_ms: Some(2_300),
            reads: std::collections::BTreeSet::new(),
            check: None,
            measure: None,
            stage: None,
            stage_authored: false,
            group: None,
            tags: Vec::new(),
        },
    );

    let boot = Boot::protocol(inputs, brightfield_protocol::layout::Flow::Vertical, None);
    let mut win = Live::open(boot);
    win.settle();
    win.expand_spine();

    // Wide rail: the standalone step row keeps both its output and its timeline duration.
    win.drag_edge_to(NAVIGATOR_RAIL, 360.0);
    let wide_step = win.row("split");
    assert_eq!(
        wide_step.role,
        SpineRole::Step,
        "a multi-output step stands alone rather than merging into a table row"
    );
    assert_eq!(wide_step.mark, Some(StepMark::Ok));
    assert_eq!(
        wide_step.kind, "2 tables",
        "the wide step row says what it made"
    );
    assert_eq!(
        wide_step.duration.as_deref(),
        Some("2.3s"),
        "the wide step row keeps its timeline duration"
    );
    let wide_painted = texts(&win.shapes());
    assert!(
        wide_painted
            .iter()
            .any(|(t, rect, _)| t == "2 tables" && wide_step.rect.contains_rect(*rect)),
        "the wide step row painted no output"
    );
    assert!(
        wide_painted
            .iter()
            .any(|(t, rect, _)| t == "2.3s" && wide_step.rect.contains_rect(*rect)),
        "the wide step row painted no duration"
    );

    // Narrow rail (floor): the timeline column gives way while the output stays.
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
    let narrow_step = win.row("split");
    assert_eq!(narrow_step.role, SpineRole::Step);
    assert_eq!(narrow_step.mark, Some(StepMark::Ok));
    assert_eq!(
        narrow_step.kind, "2 tables",
        "the narrow step row keeps what it made"
    );
    assert_eq!(
        narrow_step.duration, None,
        "the timeline column gave way at the narrow width"
    );
    let narrow_painted = texts(&win.shapes());
    assert!(
        narrow_painted
            .iter()
            .any(|(t, rect, _)| t == "2 tables" && narrow_step.rect.contains_rect(*rect)),
        "the narrow step row painted no output"
    );
    assert!(
        !narrow_painted.iter().any(|(t, _, _)| t == "2.3s"),
        "a duration was painted after the timeline column gave way"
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
    assert_eq!(
        focused,
        ["california_housing_sample"],
        "the canvas opens on the table's grid, marked on its asset row"
    );

    win.click_row("./california_housing_sample.csv");
    let file = win.row("./california_housing_sample.csv");
    let table = win.row("california_housing_sample");
    assert!(file.washed, "the cursor moved to the file");
    assert_eq!(file.on_canvas, None, "the cursor is not the focus");
    assert!(!table.washed);
    assert_eq!(
        table.on_canvas,
        Some(table.rect),
        "the table keeps the focus"
    );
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
            .filter(|row| matches!(row.role, SpineRole::Asset | SpineRole::Step))
            .find_map(|row| row.fold_rect.map(|rect| (row.label, rect)))
            .expect("a family row drew a fold control")
    };
    let members = |win: &Live| {
        win.app
            .protocol_model()
            .spine()
            .iter()
            .filter(|row| row.step_id().is_some_and(|s| s.starts_with("fetch_x_q")))
            .count()
    };
    assert_eq!(members(&win), 0, "folded, the members are not listed");

    let (family, at) = fold(&win);
    win.run(vec![click_at(at.center()), Vec::new(), Vec::new()]);
    assert_eq!(members(&win), 2, "unfolded from {family:?}'s control");
    assert_eq!(
        win.app.protocol_model().fold_state.open_families.len(),
        1,
        "one family unfolded"
    );

    let (member, at) = fold(&win);
    assert!(
        member.contains("q1") || member.contains("q2") || member == "p.tsv",
        "unexpected unfolded family member row: {member:?}"
    );
    win.run(vec![click_at(at.center()), Vec::new(), Vec::new()]);
    assert_eq!(members(&win), 0, "folded again from {member:?}'s control");
    assert!(
        win.app.protocol_model().fold_state.open_families.is_empty(),
        "family refolded"
    );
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
        .find(|row| {
            row.fold
                .as_ref()
                .is_some_and(|f| f.kind == brightfield_shell::spine::SpineFoldKind::Family)
        })
        .expect("the family's row carries a family fold control");
    let fold = family.fold.clone().expect("checked");
    assert!(fold.folded);
    assert_eq!(fold.members, 2, "two quarters");
    assert!(
        !folded
            .iter()
            .any(|row| row.step_id().is_some_and(|s| s.starts_with("fetch_x_q"))),
        "folded, the members are not listed"
    );
    let canvas_before = model.displayed_graph().nodes.len();

    model.toggle_family_fold(&fold.family);
    let open = model.spine();
    let steps: Vec<&str> = open.iter().filter_map(SpineRow::step_id).collect();
    for member in ["fetch_x_q1", "extract_x_q1", "fetch_x_q2", "extract_x_q2"] {
        assert!(
            steps.contains(&member),
            "{member} is listed unfolded: {steps:?}"
        );
    }
    let controls: Vec<&SpineRow> = open
        .iter()
        .filter(|row| {
            row.fold
                .as_ref()
                .is_some_and(|f| f.kind == brightfield_shell::spine::SpineFoldKind::Family)
        })
        .collect();
    assert_eq!(
        controls.len(),
        1,
        "one family control, to fold the family again"
    );
    let control = controls[0].fold.clone().expect("checked");
    assert!(!control.folded);
    assert_eq!(control.family, fold.family);
    assert!(
        controls[0]
            .step_id()
            .is_some_and(|s| s.starts_with("fetch_x_q") || s.starts_with("extract_x_q")),
        "the control is on a member's row, not {:?}",
        controls[0].label
    );
    assert!(
        model.displayed_graph().nodes.len() > canvas_before,
        "unified FoldState expands the family on both Spine and Graph"
    );

    model.toggle_family_fold(&fold.family);
    assert_eq!(
        model.spine(),
        folded,
        "folded again, the spine is as it was"
    );
}

// ---------------------------------------------------------------------------
// Two marks, and what a click on a view row moves
// ---------------------------------------------------------------------------

/// A fresh open holds the table's `grid` on calm Screen 1: that row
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

    let table = win.row("california_housing_sample");
    let bar = table
        .on_canvas
        .expect("the table asset row carries the on-canvas bar");
    assert!(
        (bar.left() - table.rect.left()).abs() < 0.01,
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
/// actually reaches on that same fixture; with no chart, the inspector draws
/// the Protocol's Run parameters, since its file declares one, and Step.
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
        [
            (brightfield_shell::inspector::Section::RunParameters, true),
            (brightfield_shell::inspector::Section::Step, true)
        ],
        "a manifest window with no chart draws its parameters and Step, open"
    );

    let shapes = win.shapes();
    let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _, _)| t).collect();
    assert!(
        drawn.iter().any(|t| t.contains("press y to copy it")),
        "a selected node on a window whose grammar IS fed dropped the \
         keystroke hint it should carry: {drawn:?}"
    );
}

/// A click on `grid` puts the table's grid on the canvas: the bar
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

    win.click_row("california_housing_sample");

    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "clicking the table row puts the grid on the canvas"
    );
    assert!(
        win.row("dashboard").on_canvas.is_none(),
        "the bar moved off the dashboard row"
    );
    assert!(
        win.row("california_housing_sample").on_canvas.is_some(),
        "the bar moved onto the table asset row"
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
    win.click_row("california_housing_sample");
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
        vec!["point_map_baseline".to_string()],
        "the on-canvas bar does not sit on the new table's asset row: \
         {bar_row:?}"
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
// The measurements, at two window sizes
// ---------------------------------------------------------------------------

/// The window the contract names beside the boot's own.
const MEASURED_AT: (f32, f32) = (1440.0, 900.0);

/// The contract's measurements, off the drawn rects, at 1440x900 and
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
            rows.len() >= 5,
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
            // A caption keeps the dense rung; every row the
            // step row draws is the list row at the grid rung.
            let rung = match row.role {
                SpineRole::Caption
                | SpineRole::StageHeader
                | SpineRole::GroupHeader
                | SpineRole::PlumbingDrawer
                | SpineRole::Pending => spacing::ROW_DENSE,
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

        // **The caption fits the rail.** The rect is the galley's own whether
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

        // No redundant `"grid"` sub-rows hang under tabular nodes.
        assert!(
            rows.iter().all(|row| row.label != "grid"),
            "at {size:?} the rail must not draw redundant grid sub-rows"
        );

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
        first.label,
        format!(
            "SPINE   \u{b7}   {} steps",
            win.app.protocol_model().step_count()
        ),
        "the spine's caption counts the steps the Protocol declares"
    );
    // Uniform left stage headers lead each band; Acquire and Shape start collapsed.
    let stages: Vec<&str> = rows
        .iter()
        .filter(|r| r.role == SpineRole::StageHeader)
        .map(|r| r.label.as_str())
        .collect();
    assert!(stages.contains(&"Acquire") && stages.contains(&"Publish"));

    // Expand all folds and verify hosts still stand alone with Ok marks and no
    // step row drawn above a host.
    win.app.protocol_model_mut().expand_all_folds();
    win.settle();
    let open_rows = win.rows();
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
    let hosts: Vec<&SpineRowDrawn> = open_rows.iter().filter(|row| is_host(row)).collect();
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
    let above: Vec<&str> = open_rows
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
        rows.iter().all(|row| row.label != "grid"),
        "a manifest declares relations and profiles no table, so it has no \
         grid sub-rows to list"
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

/// The spine's head carries a `graph` chip at its trailing end, and on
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

/// **At the rail's floor rather than its default.** The test above skips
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

/// Clicking the chip puts the asset graph on the canvas, and clicking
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
    assert!(
        win.row("california_housing_sample").on_canvas.is_none(),
        "the table asset row still carries the bar with the graph on the canvas"
    );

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

/// **The round trip is to where you were and not to a default.** The chip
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
    win.click_row("california_housing_sample");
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
        win.row("california_housing_sample").on_canvas.is_some(),
        "…and the bar is back on the table asset row"
    );
}

/// A click on the `grid` chip in the table node's foot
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
        win.row("california_housing_sample").on_canvas.is_some(),
        "…and the bar did not follow it to the table asset row"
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
        win.row("point_map_baseline").on_canvas.is_some(),
        "…and the bar is not on the new table's asset row"
    );
}

/// **The closed inspector stub is the rail's own width, and reads its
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

/// **A click on the hero selects its column, paints the stub's dot, and
/// never puts the column's name on the stub.**
///
/// The hero is plot 0, the only plot composed, and the column a click on it
/// selects is the one its tile names. The stub keeps saying only what it is,
/// because other places on this same screen already name a clicked column.
#[test]
fn clicking_the_hero_paints_the_stub_dot_and_leaves_its_name_alone() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.show_dashboard();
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

    let hero_column = win.app.chart_doc().tile_columns()[0].column.clone();
    win.click_tile(0);
    // Clicking the hero opens the Change section in the Inspector rail; closing
    // Change with Escape restores the rail to its collapsed stub while keeping
    // the clicked column selected.
    win.run(vec![vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]]);
    win.settle();

    let selected = win
        .app
        .chart_doc()
        .selected_column()
        .cloned()
        .expect("clicking the hero selects the column it draws");
    assert_eq!(
        selected.column, hero_column,
        "the clicked hero's column was not the one its tile names"
    );

    let width = win
        .app
        .region_rect(inspector)
        .expect("the inspector rail drew")
        .width();
    assert_eq!(
        width, before_width,
        "closing Change after a tile click must restore the collapsed rail"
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
        !in_stub.iter().any(|t| t == &hero_column),
        "the stub drew the selected column's name, which other places on the \
         screen already carry: {in_stub:?}"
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

/// **The caret reopens the rail at its default width, on the Inspector pane
/// showing the column a prior click on the hero selected.**
#[test]
fn the_caret_reopens_the_inspector_on_the_clicked_column() {
    let mut win = Live::open(housing_boot());
    win.settle();
    win.show_dashboard();
    // Over the grid the rail opens on its Columns tab; the sections and the
    // stub's pane title read below are its Inspector tab's.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);

    let inspector = brightfield_workbench::arrangement::INSPECTOR_RAIL;
    if !win.app.rail_is_collapsed(inspector) {
        win.click_rail_caret(inspector);
    }
    let hero_column = win.app.chart_doc().tile_columns()[0].column.clone();
    win.click_tile(0);
    // Closing the Change section opened by clicking the hero restores the rail
    // to its collapsed stub while keeping the column selected.
    win.run(vec![vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]]);
    win.settle();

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
        drawn.iter().any(|t| t == &hero_column),
        "the reopened Inspector pane does not show the clicked column \
         {hero_column:?}: {drawn:?}"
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
    // Wide enough that the hero pane's header has room for the node's crumbs
    // beside the chart's own title; narrower, it keeps the title alone.
    let mut win = Live::at(housing_boot(), (1662.0, 916.0));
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

    win.click_row("california_housing_sample");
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
    boot.protocol
        .graph_full
        .nodes
        .get_mut(&id)
        .expect("the held table's dashboard is a node of the graph")
        .label = "overview".to_string();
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

/// A run contract whose assets include a dashboard reaches the spine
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
        (SpineRole::Asset, "dashboard", 1),
        "the contract's dashboard is an asset row of kind dashboard inside Publish"
    );
    assert_eq!(
        row.mark,
        Some(StepMark::Ok),
        "the run published the dashboard, so its row says it is there"
    );
    assert_eq!(
        spine_row(&win, "widgets_overview").step.as_deref(),
        Some("publish"),
        "merged 1:1 dashboard row records its producing publish step"
    );
    let labels: Vec<String> = win.rows().iter().map(|r| r.label.clone()).collect();
    let at = |want: &str| labels.iter().position(|l| l == want);
    assert!(
        at("widget_tally") < at("widgets_overview"),
        "the dashboard follows the table it reads: {labels:?}"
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
/// the pair a grid row depends on — one tabular node the session can list and one it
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
    /// Click the asset row labelled `node` to open its grid.
    fn click_grid_under(&mut self, node: &str) {
        let rows = self.rows();
        let asset = rows
            .iter()
            .find(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| panic!("the rail drew no asset row labelled {node:?}"));
        let centre = asset.rect.center();
        self.run(vec![click_at(centre), Vec::new(), Vec::new()]);
    }
}

/// On a Protocol with more than one table node each table row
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
        .filter(|row| row.role != SpineRole::Caption)
        .zip(kinds)
        .map(|(row, kind)| (row.role, row.label.clone(), kind, row.depth))
        .collect();
    let row =
        |role, label: &str, kind: &str, depth| (role, label.to_string(), kind.to_string(), depth);
    assert_eq!(
        shape,
        vec![
            row(SpineRole::StageHeader, "Acquire", "stage", 0),
            row(
                SpineRole::Asset,
                "./california_housing_sample.csv",
                "file",
                1
            ),
            row(SpineRole::StageHeader, "Shape", "stage", 0),
            row(SpineRole::Asset, "california_housing_sample", "table", 1),
            row(SpineRole::Asset, "rooms_by_age", "table", 1),
            row(SpineRole::StageHeader, "Publish", "stage", 0),
            row(SpineRole::Asset, "dashboard", "dashboard", 1),
        ],
        "uniform left stage headers with merged 1:1 table rows"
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

/// **Uniform left stage headers replace model-first ordering**: on a star of
/// five CSV sources with a model joining three of them, clean tables sit in
/// the `Acquire` stage band with their ingest plumbing folded into drawers,
/// the `model` step sits inside the `Model` stage band counting its joins, and
/// zero `NO JOIN` headings appear.
#[test]
fn source_tables_sit_in_acquire_above_the_model_band() {
    let mut win = Live::open(star_boot(Some(&STAR_JOINS)));
    win.settle();
    let spine = spine_proper(&win);

    assert!(
        spine.iter().all(|row| !row.label.starts_with("NO JOIN")),
        "retired NO JOIN heading must not appear"
    );
    let acquire = spine
        .iter()
        .position(|r| r.role == SpineRole::StageHeader && r.label == "Acquire")
        .expect("Acquire stage header");
    let model_hdr = spine
        .iter()
        .position(|r| r.role == SpineRole::StageHeader && r.label == "Model")
        .expect("Model stage header");
    let model_idx = spine
        .iter()
        .position(|r| r.role == SpineRole::Model && r.label == "model")
        .expect("model row");
    assert!(acquire < model_hdr && model_hdr < model_idx);
    assert_eq!(spine[model_idx].kind, "2 joins");

    for table in STAR {
        let pos = spine
            .iter()
            .position(|r| r.role == SpineRole::Asset && r.label == table)
            .unwrap_or_else(|| panic!("missing outcome table {table} in {spine:?}"));
        assert!(pos > acquire && pos < model_hdr);
        assert_eq!(
            spine.get(pos + 1).map(|r| r.role),
            Some(SpineRole::PlumbingDrawer),
            "outcome table {table} must carry a collapsed ingest drawer directly beneath it"
        );
    }
}

/// **A Protocol without a model file emits no Model stage band**, while a
/// Protocol with a model file places `model` in the `Model` stage band with
/// its join count.
#[test]
fn a_model_file_adds_a_model_row_and_no_model_file_adds_none() {
    let mut no_model = Live::open(star_boot(None));
    no_model.settle();
    assert!(
        spine_proper(&no_model)
            .iter()
            .all(|r| r.role != SpineRole::Model),
        "a Protocol with no model file draws no model row"
    );

    let mut zero_joins = Live::open(star_boot(Some(&[])));
    zero_joins.settle();
    let model_row = spine_proper(&zero_joins)
        .into_iter()
        .find(|r| r.role == SpineRole::Model)
        .expect("a Protocol with a model file lists its model row");
    assert_eq!(model_row.kind, "0 joins");
}

/// A shop of five sources where some rows are not a table's own: `orders`
/// keeps its failed rows, `customers` and `products` are two sheets read out
/// of one workbook, `order_details` is made from two joined tables and
/// `daily_weather` from `weather`.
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

/// **Failed rows surface as an amber badge on the collapsed ingest drawer**,
/// and downstream derived tables appear in their resolved stage band.
#[test]
fn rows_that_are_no_tables_own_stand_where_they_are_made() {
    let (manifest, models) = shop();
    let tables = ["orders", "customers", "products", "weather", "zones"];
    let joins = [("orders", "customers"), ("orders", "products")];
    let mut inputs = manifest_inputs(&manifest, &models, &tables, Some(&joins));
    inputs.assets.insert(
        "asset.shop.orders__failed".to_string(),
        AssetMeta {
            row_count: Some(2),
            materialized: true,
            in_place: false,
            bytes: None,
            content_hash: None,
            contract_kind: brightfield_protocol::contract::ContractAssetKind::Table,
            path: None,
            produced_by: None,
        },
    );
    let mut win = Live::open(Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    ));
    win.settle();
    let rows = win.app.protocol_model().spine();
    let orders_idx = rows
        .iter()
        .position(|r| r.role == SpineRole::Asset && r.label == "orders")
        .expect("orders outcome row");
    let drawer = rows
        .get(orders_idx + 1)
        .filter(|r| r.role == SpineRole::PlumbingDrawer)
        .expect("orders ingest drawer");
    assert_eq!(drawer.badge_text.as_deref(), Some("2 failed"));
    assert!(rows
        .iter()
        .any(|r| r.role == SpineRole::Asset && r.label == "order_details"));
    assert!(rows
        .iter()
        .any(|r| r.role == SpineRole::Asset && r.label == "daily_weather"));
    assert!(rows.iter().any(|r| r.role == SpineRole::Model));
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

/// **A Protocol folder reads its model file into the `Model` stage band**,
/// counting accepted joins (excluding proposals) while keeping the eight
/// source outcomes folded cleanly under `Acquire`.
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
    let spine = spine_proper(&win);
    let model = spine
        .iter()
        .find(|r| r.role == SpineRole::Model)
        .expect("model row in Model stage band");
    assert_eq!(model.kind, "6 joins");
    assert!(spine.iter().all(|r| !r.label.starts_with("NO JOIN")));
    let _ = std::fs::remove_dir_all(&dir);
}

// The pair of baselines: the star's rail in each theme, through the crate's
// real capture path, diffed with the `UPDATE_SNAPSHOTS=1` workflow
// `tests/front_door.rs` uses.

/// Photograph the star's window in `mode`, guarded first: under
/// `UPDATE_SNAPSHOTS=1` a snapshot writes whatever it is handed, so a guard
/// behind it would author a golden of the wrong window.
fn spine_model_first_surface(mode: Mode, name: &str) {
    let size = (1280.0, 1300.0);
    let mut win = Live::at(star_boot(Some(&STAR_JOINS)), size);
    win.settle();
    assert!(
        win.rows()
            .iter()
            .any(|r| r.role == SpineRole::Model && r.kind == "2 joins"),
        "{name}: the guard window drew no model row"
    );
    let body = win.app.spine_body().expect("the rail drew its spine");
    let last = win
        .rows()
        .into_iter()
        .last()
        .expect("the spine drew its rows");
    assert!(
        last.rect.bottom() <= body.bottom(),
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
    crate::support::gpu_jitter::image_snapshot(&image, name);
}

#[test]
fn spine_model_first_light_surface() {
    spine_model_first_surface(Mode::Light, "spine_model_first_light");
}

#[test]
fn spine_model_first_dark_surface() {
    spine_model_first_surface(Mode::Dark, "spine_model_first_dark");
}

#[test]
fn left_stage_headers_and_merged_rows() {
    let mut win = crosswalk();
    win.settle();
    let rows = win.app.protocol_model().spine();

    // Uniform left stage headers covering all five stages in topological band order.
    let stage_headers: Vec<&str> = rows
        .iter()
        .filter(|r| r.role == SpineRole::StageHeader)
        .map(|r| r.label.as_str())
        .collect();
    for expected in ["Acquire", "Shape", "Model", "Join", "Publish"] {
        assert!(
            stage_headers.contains(&expected),
            "missing {expected} stage header in {stage_headers:?}"
        );
    }

    // Zero NO JOIN rows.
    assert!(
        rows.iter().all(|r| !r.label.starts_with("NO JOIN")),
        "retired NO JOIN heading must not appear"
    );

    // Merged 1:1 (Step, Asset) row: `build/edgar_gleif.parquet` is directly clickable
    // without a separate `export_edgar_gleif` step row above it.
    let drawn = win.rows();
    let parquet_row = drawn
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "build/edgar_gleif.parquet")
        .expect("merged build/edgar_gleif.parquet row");
    assert!(
        parquet_row.control,
        "merged 1:1 row must be directly clickable"
    );
    assert!(
        !rows
            .iter()
            .any(|r| r.role == SpineRole::Step && r.label == "export_edgar_gleif"),
        "1:1 export_edgar_gleif step should merge into its parquet asset row"
    );

    // Expanding Shape reveals multi-output `load` (load.sql) as parent Step + indented Assets.
    let shape_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == brightfield_protocol::stage::ResolvedStage::Shape)
        .expect("Shape band")
        .id
        .clone();
    win.app
        .protocol_model_mut()
        .toggle_stage_fold(&shape_band_id);
    win.settle();
    let open_rows = win.app.protocol_model().spine();
    let load_idx = open_rows
        .iter()
        .position(|r| r.role == SpineRole::Step && r.label == "load")
        .expect("multi-output load step row after expanding Shape");
    let load_depth = open_rows[load_idx].depth;
    let mut children = Vec::new();
    for row in open_rows.iter().skip(load_idx + 1) {
        if row.role == SpineRole::Asset && row.depth == load_depth + 1 {
            children.push(row.label.as_str());
        } else {
            break;
        }
    }
    assert!(
        children.len() >= 2,
        "multi-output load step must have >= 2 indented child asset rows, got {children:?}"
    );
}

#[test]
fn publish_gates_drawer_lists_all_three_gates_on_contract_and_manifest_paths() {
    let manifest_yaml = r"
name: gated
engine: duckdb
steps:
  - name: build_out
    sql: models/out.sql
    produces: [out_rows]
  - name: export_out
    op: parquet_export@1
    with:
      input: out_rows
      dest: build/out.parquet
  - name: finetype_validate
    op: finetype_validate@1
    with:
      parquet: build/out.parquet
      schema: schema.finetype.json
  - name: datapackage_describe
    op: datapackage_describe@1
    with:
      parquet: build/out.parquet
      overrides: descriptor.overrides.json
      out: build/datapackage.json
  - name: frictionless_validate
    op: frictionless_validate@1
    with:
      descriptor: build/datapackage.json
";
    let models = [(
        "models/out.sql",
        "CREATE OR REPLACE TABLE out_rows AS SELECT 1 AS id;",
    )];
    let manifest_inputs = brightfield_shell::protocol::load_protocol_str(manifest_yaml, &models)
        .expect("load gated manifest");

    let contract_json = r#"{
      "contract_version": "b5/1",
      "run": { "run_id": "r1", "protocol": { "name": "gated" }, "outcome": "success" },
      "assets": [
        { "id": "table:out_rows", "kind": "table", "name": "out_rows",
          "produced_by": "build_out", "consumed_by": ["export_out"] },
        { "id": "file:build/out.parquet", "kind": "file", "name": "out.parquet",
          "produced_by": "export_out", "consumed_by": ["finetype_validate", "datapackage_describe"] },
        { "id": "file:build/datapackage.json", "kind": "file", "name": "datapackage.json",
          "produced_by": "datapackage_describe", "consumed_by": ["frictionless_validate"] }
      ],
      "steps": [
        { "name": "build_out", "kind": "sql", "status": { "state": "success" } },
        { "name": "export_out", "kind": "op",
          "op_ref": { "name": "parquet_export", "version_resolved": "1" },
          "status": { "state": "success" } },
        { "name": "finetype_validate", "kind": "op",
          "op_ref": { "name": "finetype_validate", "version_resolved": "1" },
          "status": { "state": "success" } },
        { "name": "datapackage_describe", "kind": "op",
          "op_ref": { "name": "datapackage_describe", "version_resolved": "1" },
          "status": { "state": "success" } },
        { "name": "frictionless_validate", "kind": "op",
          "op_ref": { "name": "frictionless_validate", "version_resolved": "1" },
          "status": { "state": "success" } }
      ]
    }"#;
    let contract_inputs = brightfield_shell::protocol::load_contract_str(contract_json.as_bytes())
        .expect("load gated contract");

    for (path_kind, inputs) in [("manifest", manifest_inputs), ("contract", contract_inputs)] {
        let mut win = Live::at(
            Boot::protocol(inputs, brightfield_protocol::layout::Flow::Vertical, None),
            (1280.0, 800.0),
        );
        win.settle();

        let drawer = win
            .rows()
            .into_iter()
            .find(|r| r.role == SpineRole::PlumbingDrawer)
            .unwrap_or_else(|| {
                panic!(
                    "{path_kind}: expected publish-gates PlumbingDrawer in {:?}",
                    win.rows()
                )
            });
        let click_at = drawer.fold_rect.unwrap_or(drawer.rect).center();
        win.run(vec![click_at_pos(click_at), Vec::new(), Vec::new()]);

        let drawn = win.rows();
        let drawer_steps: Vec<&SpineRowDrawn> = drawn
            .iter()
            .filter(|r| r.role == SpineRole::DrawerStep)
            .collect();
        let labels: Vec<&str> = drawer_steps.iter().map(|r| r.label.as_str()).collect();
        for gate in [
            "finetype_validate",
            "datapackage_describe",
            "frictionless_validate",
        ] {
            assert!(
                labels.contains(&gate),
                "{path_kind}: missing gate {gate} in expanded drawer steps {labels:?}"
            );
        }

        // Clicking a gate row selects Pick::Step(step_id) for the Inspector.
        for gate in [
            "finetype_validate",
            "datapackage_describe",
            "frictionless_validate",
        ] {
            let gate_row = win
                .rows()
                .into_iter()
                .find(|r| r.role == SpineRole::DrawerStep && r.label == gate)
                .unwrap_or_else(|| panic!("{path_kind}: no DrawerStep row for {gate}"));
            assert!(
                gate_row.control,
                "{path_kind}: gate {gate} must be clickable"
            );
            win.run(vec![
                click_at_pos(gate_row.rect.center()),
                Vec::new(),
                Vec::new(),
            ]);
            assert_eq!(
                win.app.protocol_model().picked_step().map(String::as_str),
                Some(gate),
                "{path_kind}: clicking {gate} must select Pick::Step({gate})"
            );
        }
    }
}

fn click_at_pos(at: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn spine_narrow_160pt_width_keeps_controls_bounded_and_visible() {
    use brightfield_workbench::arrangement::{
        NAVIGATOR_RAIL, NAVIGATOR_RAIL_MIN_WIDTH, NAVIGATOR_RAIL_WIDTH,
    };

    for target_w in [NAVIGATOR_RAIL_WIDTH, NAVIGATOR_RAIL_MIN_WIDTH] {
        let mut win = crosswalk();
        win.settle();
        if (target_w - NAVIGATOR_RAIL_WIDTH).abs() > 0.5 {
            let rail = win.app.region_rect(NAVIGATOR_RAIL).expect("navigator rail");
            let start = egui::pos2(rail.right(), rail.center().y);
            let end = egui::pos2(rail.left() + target_w, rail.center().y);
            let btn = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            win.run(vec![
                vec![egui::Event::PointerMoved(start)],
                vec![btn(start, true)],
                vec![egui::Event::PointerMoved(end)],
                vec![btn(end, false)],
                Vec::new(),
                Vec::new(),
            ]);
        }
        let body = win.app.spine_body().expect("spine body");
        let rail = win.app.region_rect(NAVIGATOR_RAIL).expect("navigator rail");
        assert!(
            (rail.width() - target_w).abs() <= 2.0,
            "expected rail width ~{target_w}pt, got {}pt",
            rail.width()
        );

        let compact = win
            .app
            .compact_chip()
            .unwrap_or_else(|| panic!("at {target_w}pt Compact chip was not drawn"));
        let expand_all = win
            .app
            .expand_all_chip()
            .unwrap_or_else(|| panic!("at {target_w}pt Expand all chip was not drawn"));
        assert!(
            body.expand(0.5).contains_rect(compact),
            "at {target_w}pt Compact chip {compact:?} overflows body {body:?}"
        );
        assert!(
            body.expand(0.5).contains_rect(expand_all),
            "at {target_w}pt Expand all chip {expand_all:?} overflows body {body:?}"
        );

        for row in win.rows() {
            if let Some(fold) = row.fold_rect {
                assert!(
                    body.expand(0.5).contains_rect(fold),
                    "at {target_w}pt fold_rect {fold:?} for {:?} overflows body {body:?}",
                    row.label
                );
            }
            if row.control {
                assert!(
                    row.rect.left() >= body.left() - 0.5 && row.rect.right() <= body.right() + 0.5,
                    "at {target_w}pt control row {:?} rect {:?} overflows body {body:?}",
                    row.label,
                    row.rect
                );
            }
            if row.role == brightfield_shell::protocol::SpineRole::PlumbingDrawer {
                assert!(
                    row.name_rect.right() <= body.right() - meridian_design::spacing::SPACE_3 + 0.5,
                    "at {target_w}pt plumbing drawer label {:?} name_rect {:?} overflows dashed box inside body {body:?}",
                    row.label,
                    row.name_rect
                );
            }
        }
    }
}

#[test]
fn thin_spine_unchanged_on_single_file_drop() {
    let mut win = Live::open(housing_boot());
    win.settle();
    assert_eq!(
        win.app.spine_width(),
        brightfield_shell::spine::SpineWidth::Thin,
        "single-file drop must still open in SpineWidth::Thin"
    );
    let marks = win.app.thin_marks();
    assert_eq!(
        marks.len(),
        1,
        "single-file drop Thin spine must still draw exactly 1 step mark: {marks:?}"
    );
    assert_eq!(marks[0].step, "load");
    assert!(marks[0].focused, "the sole step mark starts focused");
}

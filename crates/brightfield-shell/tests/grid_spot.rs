//! **The table's one grid lives on the canvas.**
//!
//! The grid is a view of the table node, drawn beside the hero as the second
//! pane of the canvas's split and shown or hidden by the split, never in the
//! ledger. The ledger rail once had a Rows spot the grid could be sent to;
//! that spot is retired, and a layout file saved while the grid was in it still
//! loads and opens with the grid on the canvas. Every assertion here reads a
//! drawn frame of the housing sample: where the table's header landed and what
//! the ledger strip names.

use crate::support::harness::button;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::startup::{default_layout, opening_boot};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::{LEDGER_RAIL, STATUS_BAND};
use brightfield_workbench::RunState;

/// The housing sample every criterion opens: **the calling test's own copy**
/// of it, in a directory named after the test, so no two tests open one file.
///
/// Opening a data file writes the spec generated for it to a path keyed by the
/// file's own path, and the window watches that spec. When every test opened
/// the committed file, tests running at once each rewrote the spec another
/// test's window was watching, and that window's status band read "spec
/// changed on disk" where `no_chrome_ink_is_drawn_inside_the_heros_data_area`
/// expects "240 of 240 rows". A copy at a path of the test's own gives each
/// test a spec of its own. The file keeps its name, which is all the window
/// shows of the path.
///
/// The directory is named after the thread, which libtest names after the test
/// it runs. The bytes are written only when the copy is missing or differs, so
/// a test that opens the file twice does not touch it under a window still
/// watching it.
fn housing() -> std::path::PathBuf {
    let committed = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    let bytes =
        std::fs::read(&committed).unwrap_or_else(|e| panic!("read {}: {e}", committed.display()));
    let thread = std::thread::current();
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("grid_spot")
        .join(thread.name().unwrap_or("main").replace("::", "-"));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("make {}: {e}", dir.display()));
    let copy = dir.join("california_housing_sample.csv");
    if std::fs::read(&copy).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&copy, &bytes).unwrap_or_else(|e| panic!("write {}: {e}", copy.display()));
    }
    copy
}

/// The ledger strip's names in the order it draws them, and so the index each
/// is clicked at.
const LEDGER_NAMES: [&str; 4] = ["Run log", "Problems", "Versions", "Editor"];

/// The height every ledger pane opens at: 180 for its sheet and 6 for the gap
/// above and below it. A number and not the constant it came from, so a floor
/// read off the declaration does not move with it.
const LEDGER_OPENED_AT: f32 = 186.0;

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn over(boot: Boot, layout: brightfield_workbench::SavedLayout) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, layout, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
        };
        win.settle();
        win
    }

    fn housing() -> Self {
        let path = housing();
        Self::over(
            Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens"),
            default_layout(),
        )
    }

    fn live_chart(fixture: &str) -> Self {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(fixture);
        let (live, composed) =
            brightfield_shell::pipeline::live_spec(path.to_str().expect("utf-8 example path"))
                .unwrap_or_else(|e| panic!("{fixture} loads live: {e}"));
        let mut boot = Boot::charts(composed);
        boot.live = Some(live);
        boot.spec_path = Some(path);
        Self::over(boot, default_layout())
    }

    fn still_chart(fixture: &str) -> Self {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(fixture);
        let composed =
            brightfield_shell::pipeline::compose_spec(path.to_str().expect("utf-8 example path"))
                .unwrap_or_else(|e| panic!("{fixture} composes: {e}"));
        Self::over(Boot::charts(composed), default_layout())
    }

    /// Press `⌘\` (`split-canvas`) and settle the window.
    fn press_split(&mut self) {
        self.run(vec![egui::Event::Key {
            key: egui::Key::Backslash,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }]);
        self.settle();
    }

    /// One frame, and the text it handed the painter.
    fn run(&mut self, events: Vec<egui::Event>) -> Vec<(egui::Pos2, String)> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        text
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![button(at, true), button(at, false)]);
        self.settle();
    }

    /// Click the ledger strip's name at `index`, where the last frame drew it,
    /// with the console opened first where it is put away.
    fn pick_ledger_name(&mut self, index: usize) {
        crate::support::harness::open_console(
            self,
            |w| &w.app,
            |w, e| {
                w.run(e);
            },
        );
        let at = self
            .app
            .rail_name_rect(LEDGER_RAIL, index)
            .unwrap_or_else(|| {
                panic!(
                    "the ledger strip drew no {} name",
                    LEDGER_NAMES.get(index).unwrap_or(&"such")
                )
            })
            .center();
        self.click(at);
    }

    /// One frame, and every shape it handed the painter with the clip each was
    /// drawn under.
    fn shapes(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    /// **The hero's data area**, in window space: the frame its own axes bound,
    /// read off the composition's layout at the rect the hero was drawn at.
    fn hero_data_area(&self) -> egui::Rect {
        let hero = self.app.composed_plot_rects()[0];
        let layout = &self.app.chart_doc().composed.plots[0].layout;
        #[allow(clippy::cast_possible_truncation)]
        egui::Rect::from_min_max(
            egui::pos2(
                hero.left() + layout.plot_x_start() as f32,
                hero.top() + layout.plot_y_start() as f32,
            ),
            egui::pos2(
                hero.left() + layout.plot_x_end() as f32,
                hero.top() + layout.plot_y_end() as f32,
            ),
        )
    }

    /// The text the last frame drew inside `rect`, in reading order.
    fn words_in(&mut self, rect: egui::Rect) -> String {
        let mut text = self.run(Vec::new());
        text.retain(|(at, _)| rect.contains(*at));
        text.sort_by(|a, b| a.0.y.total_cmp(&b.0.y).then(a.0.x.total_cmp(&b.0.x)));
        text.into_iter()
            .map(|(_, t)| t)
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn rect(&self, region: brightfield_workbench::arrangement::RegionId) -> egui::Rect {
        self.app.region_rect(region).expect("the region drew")
    }

    /// Where this frame's one table put its first header cell.
    fn table_head(&self) -> egui::Rect {
        self.app
            .chart_doc()
            .grid_drawn()
            .expect("a table was drawn this frame")
            .header_cells
            .first()
            .expect("the table drew a header cell")
            .1
    }

    fn pane_names(&self) -> Vec<&'static str> {
        self.app
            .canvas_panes()
            .panes
            .iter()
            .map(|p| p.name)
            .collect()
    }
}

fn collect_text(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Pos2, String)>) {
    match shape {
        egui::epaint::Shape::Text(t) => into.push((t.pos, t.galley.text().to_string())),
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text(s, into);
            }
        }
        _ => {}
    }
}

/// Every piece of chrome ink a frame drew inside `area`: each galley whose
/// visible part reaches into it, and each filled rect whose visible part
/// reaches into it without covering all of it. A fill that covers the whole
/// area is a pane's background under the picture, not a chip over it. The
/// picture itself is a textured mesh and is not read.
fn chrome_ink_inside(shapes: &[egui::epaint::ClippedShape], area: egui::Rect) -> Vec<String> {
    fn walk(
        shape: &egui::epaint::Shape,
        clip: egui::Rect,
        area: egui::Rect,
        into: &mut Vec<String>,
    ) {
        match shape {
            egui::epaint::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, clip, area, into);
                }
            }
            egui::epaint::Shape::Text(t) => {
                let seen = t.visual_bounding_rect().intersect(clip);
                if seen.is_positive() && seen.intersects(area.shrink(1.0)) {
                    into.push(format!("the galley {:?} at {seen:?}", t.galley.text()));
                }
            }
            egui::epaint::Shape::Rect(r) if r.fill.a() > 0 => {
                let seen = r.rect.intersect(clip);
                if seen.is_positive()
                    && seen.intersects(area.shrink(1.0))
                    && !r.rect.contains_rect(area)
                {
                    into.push(format!("a filled rect {:?} at {seen:?}", r.fill));
                }
            }
            _ => {}
        }
    }
    let mut ink = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, clipped.clip_rect, area, &mut ink);
    }
    ink
}

/// A second file for the hero, whose points fill its whole extent — the
/// north-east corner the housing sample leaves empty included, so no corner of
/// this map is clear of marks. `latitude` and `longitude` on a half-degree
/// lattice over California's box, and one value column beside them.
fn corner_filling_fixture(dir: &std::path::Path) -> std::path::PathBuf {
    let mut csv = String::from("latitude,longitude,value\n");
    for i in 0..=20 {
        for j in 0..=20 {
            let lat = 32.0 + 0.5 * f64::from(i);
            let lon = -124.0 + 0.5 * f64::from(j);
            csv.push_str(&format!("{lat},{lon},{}\n", i * 21 + j));
        }
    }
    let path = dir.join("corners.csv");
    std::fs::write(&path, csv).expect("the fixture writes");
    path
}

/// **A layout saved while the grid was in the ledger's Rows spot opens with the
/// grid on the canvas.**
///
/// The file is this build's own layout with the one field a build that had the
/// spot wrote into the document's row, `"grid_spot": "ledger"`, put back by
/// hand, so the only hand-made part of it is the shape under test. It loads as
/// restored rather than corrupt, and the launch over it draws the hero and the
/// grid side by side with the table's header inside the grid pane, while the
/// ledger strip names no Rows panel to send it to.
#[test]
fn a_layout_that_kept_the_grid_in_the_ledger_opens_with_it_on_the_canvas() {
    let path = housing();
    let spelled = path.to_str().expect("utf-8 fixture path").to_string();
    let mut saved = default_layout();
    saved.remember(brightfield_workbench::Recent {
        id: spelled.clone(),
        name: "Housing".to_string(),
        run: RunState::NeverRun,
        grid_sort: Default::default(),
        opened_at: 1_000,
    });
    let mut value: serde_json::Value =
        serde_json::from_str(&saved.to_json().expect("the layout serialises")).expect("json");
    value["recents"][0]["grid_spot"] = serde_json::Value::from("ledger");
    // Read back the way a launch reads it: off disk, through the boot's own
    // loader, which publishes every view's ids first.
    let file = path.with_file_name(brightfield_workbench::persist::LAYOUT_FILE);
    std::fs::write(&file, value.to_string()).expect("the old layout writes");
    let (restored, outcome) = brightfield_shell::startup::boot_layout(Some(&file));
    assert_eq!(
        outcome,
        brightfield_workbench::LoadOutcome::Restored,
        "a layout naming the retired spot did not load as restored"
    );
    assert_eq!(restored.recents.len(), 1, "the document's row was dropped");

    let boot =
        opening_boot(Some(&spelled), None, Flow::Vertical, None).expect("the named file opens");
    let mut win = Window::over(boot, restored);
    win.run(Vec::new());
    // A raw data file now opens on its Grid canvas (not in the ledger);
    // switching to its dashboard puts the grid beside the hero.
    assert_eq!(
        win.pane_names(),
        vec!["grid"],
        "a layout that kept the grid in the ledger did not open with it on the canvas"
    );
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(
        win.pane_names(),
        vec!["map", "grid"],
        "a layout that kept the grid in the ledger opened without the grid beside the hero"
    );
    let grid_pane = win
        .app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew")
        .body;
    assert!(
        grid_pane.contains_rect(win.table_head().shrink(1.0)),
        "the table's header drew at {:?}, outside the grid pane {grid_pane:?}",
        win.table_head()
    );
    assert!(
        win.app
            .rail_name_rect(LEDGER_RAIL, LEDGER_NAMES.len())
            .is_none(),
        "the ledger strip drew more names than {LEDGER_NAMES:?}"
    );
}

/// **The retired Rows pane's id still parses**, so a layout whose tile tree a
/// build with the spot wrote, naming that pane, is not read as corrupt.
#[test]
fn the_retired_rows_pane_id_still_parses() {
    brightfield_shell::app::publish_item_ids();
    let key: Result<brightfield_workbench::PaneKey, _> = serde_json::from_str("\"chart-rows\"");
    assert!(key.is_ok(), "the retired pane id no longer parses: {key:?}");
}

/// **A ledger pane opens at the rail's one height.** With no grid in the
/// ledger, `every_ledger_pane_opens_at_the_rails_height` holds that each of
/// the strip's four names opens the rail at [`LEDGER_OPENED_AT`] and no other.
#[test]
fn every_ledger_pane_opens_at_the_rails_height() {
    for (index, name) in LEDGER_NAMES.iter().enumerate() {
        let mut win = Window::housing();
        win.pick_ledger_name(index);
        let height = win.rect(LEDGER_RAIL).height();
        assert!(
            (height - LEDGER_OPENED_AT).abs() < 1e-3,
            "{name} drew the ledger rail {height:.1}pt tall, not {LEDGER_OPENED_AT}pt"
        );
    }
}

/// **No chrome ink is drawn inside the hero's data area, on this file or on one
/// whose points fill every corner.**
///
/// The frame is read for any galley or filled chip inside the frame the hero's
/// axes bound, with the grid beside the hero, on the housing sample and on
/// [`corner_filling_fixture`]. What the
/// caption used to say is read where it went: the map pane's header names the
/// axes and the projection, and the status band carries the row count.
#[test]
fn no_chrome_ink_is_drawn_inside_the_heros_data_area() {
    let dir = std::env::temp_dir().join(format!("bf-hero-ink-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch dir");
    let corners = corner_filling_fixture(&dir);

    for (file, path, rows) in [
        ("the housing sample", housing(), 240_u64),
        ("the corner-filling file", corners, 441),
    ] {
        let mut win = Window::over(
            Boot::data_file(path.to_str().expect("utf-8")).expect("the file opens"),
            default_layout(),
        );
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
        {
            assert_eq!(
                win.pane_names(),
                vec!["map", "grid"],
                "{file}: the canvas is not split"
            );
            let area = win.hero_data_area();
            let shapes = win.shapes();
            let ink = chrome_ink_inside(&shapes, area);
            assert!(
                ink.is_empty(),
                "{file}: chrome ink inside the hero's \
                 data area {area:?}: {ink:#?}"
            );

            let header = win
                .app
                .canvas_panes()
                .pane("map")
                .expect("the map pane drew")
                .header;
            let title = win.words_in(header);
            for wanted in ["latitude \u{d7} longitude", "equirectangular"] {
                assert!(
                    title.contains(wanted),
                    "{file}: the map pane's header reads \
                     {title:?}, without {wanted:?}"
                );
            }
            let status = win.rect(STATUS_BAND);
            let said = win.words_in(status);
            let count = format!("{rows} rows");
            assert!(
                said.contains(&count),
                "{file}: the status band reads {said:?}, \
                 without {count:?}"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_live_standalone_chart_opens_as_one_pane_and_splits_on_demand() {
    let mut win = Window::live_chart("scatter.yaml");
    assert!(!win.app.has_protocol_to_save());
    assert!(
        win.pane_names().is_empty(),
        "a standalone chart opens as one pane, not a split: {:?}",
        win.pane_names()
    );
    assert!(
        win.app.chart_doc().grid_drawn().is_none(),
        "no grid draws before Split"
    );

    win.press_split();
    assert_eq!(win.pane_names(), vec!["map", "grid"]);
    assert!(
        win.app.chart_doc().grid_drawn().is_some(),
        "Split draws the live chart's rows beside it"
    );
    let grid = win
        .app
        .canvas_panes()
        .pane("grid")
        .expect("the grid pane drew");
    let head = win.table_head();
    assert!(
        grid.body.contains(head.center()),
        "the grid's header cell {head:?} landed outside the grid pane {:?}",
        grid.body
    );

    win.press_split();
    assert!(
        win.pane_names().is_empty(),
        "a second Split closes the standalone split back to one pane: {:?}",
        win.pane_names()
    );
    assert!(
        win.app.chart_doc().grid_drawn().is_none(),
        "the grid stops drawing once the split closes"
    );
}

#[test]
fn a_standalone_split_leaves_the_right_rail_on_inspector_and_columns_says_why_it_is_empty() {
    use brightfield_shell::window::{RightRailTab, NOT_PROFILED_TITLE};

    let mut win = Window::live_chart("scatter.yaml");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    win.press_split();
    assert_eq!(win.pane_names(), vec!["map", "grid"]);
    assert_eq!(
        win.app.right_rail_tab(),
        RightRailTab::Inspector,
        "a chart file's rows have no profiles for the Columns tab to list"
    );

    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();
    assert_eq!(
        win.app.column_explorer_said(),
        Some(NOT_PROFILED_TITLE),
        "the grid is on the canvas, so the tab may not say no table is"
    );
    win.press_split();
    assert_eq!(
        win.app.right_rail_tab(),
        RightRailTab::Columns,
        "closing the split leaves the tab the reader picked"
    );
}

#[test]
fn closing_a_standalone_split_from_the_grid_clears_grid_focus_and_foot_prompt() {
    use brightfield_keys::activity::SPLIT_CANVAS;
    use brightfield_shell::app::CHART;
    use brightfield_shell::data_grid::{GridCursor, DATA};
    use brightfield_shell::grid_foot::FootField;
    use brightfield_workbench::PaneKey;

    let mut win = Window::live_chart("scatter.yaml");
    win.press_split();
    assert_eq!(win.pane_names(), vec!["map", "grid"]);

    assert!(win.app.focus_pane(PaneKey::new(DATA)));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.app.chart_doc_mut().ask_where_at_cursor();
    win.settle();
    assert_eq!(win.app.focused_pane(), Some(PaneKey::new(DATA)));
    assert_eq!(
        win.app.chart_doc().foot_asking().map(|(f, _)| f),
        Some(FootField::Where)
    );

    // Invoking Split from the menu or ribbon while DATA holds focus and its
    // foot-row prompt is open closes back to the chart, moves focus off DATA,
    // and cancels the foot prompt.
    win.app.open_queue().ask_verb(SPLIT_CANVAS);
    win.settle();
    assert!(
        win.pane_names().is_empty(),
        "Split closed the grid back to the chart alone: {:?}",
        win.pane_names()
    );
    assert_eq!(
        win.app.focused_pane(),
        Some(PaneKey::new(CHART)),
        "closing a standalone split from the grid moves focus back to the chart"
    );
    assert_eq!(
        win.app.chart_doc().foot_asking(),
        None,
        "closing a standalone split cancels any open foot-row prompt"
    );
}

#[test]
fn a_non_live_standalone_chart_refuses_split_and_stays_one_pane() {
    let mut win = Window::still_chart("scatter.yaml");
    assert!(win.pane_names().is_empty());

    win.press_split();
    assert!(
        win.pane_names().is_empty(),
        "a still standalone chart must not open an empty split"
    );
    assert_eq!(
        win.app.menu_said(),
        Some(brightfield_shell::window::SPLIT_NEEDS)
    );
}

#[test]
fn a_live_multi_plot_standalone_spec_splits_with_its_rows_and_closes() {
    let mut win = Window::live_chart("dashboard.yaml");
    assert!(
        win.pane_names().is_empty(),
        "a multi-plot standalone spec opens as one pane"
    );

    win.press_split();
    assert_eq!(win.pane_names(), vec!["map", "grid"]);
    assert!(
        win.app.chart_doc().grid_drawn().is_some(),
        "Split draws rows beside a multi-plot standalone spec"
    );

    win.press_split();
    assert!(win.pane_names().is_empty());
    assert!(win.app.chart_doc().grid_drawn().is_none());
}

#[test]
fn document_transitions_keep_protocol_split_open_and_standalone_unsplit() {
    let scatter =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scatter.yaml");
    let scatter_str = scatter.to_str().expect("utf-8 scatter path").to_string();
    let csv = housing();
    let csv_str = csv.to_str().expect("utf-8 csv path").to_string();

    // Starting from a data-file Protocol switched to its split dashboard,
    // opening a standalone chart lands unsplit.
    let mut win = Window::housing();
    assert_eq!(win.pane_names(), vec!["grid"]);
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(win.pane_names(), vec!["map", "grid"]);

    win.app.open_protocol_path(&win.ctx, &scatter_str);
    win.settle();
    assert!(
        win.pane_names().is_empty(),
        "opening a standalone chart after a split Protocol starts unsplit: {:?}",
        win.pane_names()
    );

    // Starting from an unsplit standalone chart, opening a data-file Protocol
    // resets the split latch so its dashboard lands split as before.
    win.app.open_protocol_path(&win.ctx, &csv_str);
    win.settle();
    assert_eq!(win.pane_names(), vec!["grid"]);
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(
        win.pane_names(),
        vec!["map", "grid"],
        "opening a data-file Protocol after a standalone chart starts split"
    );
}

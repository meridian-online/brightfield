//! **The table's one grid lives on the canvas.**
//!
//! The grid is a view of the table node, drawn beside the hero as the second
//! pane of the canvas's split and shown or hidden by the split, never in the
//! ledger. The ledger rail once had a Rows spot the grid could be sent to;
//! that spot is retired, and a layout file saved while the grid was in it still
//! loads and opens with the grid on the canvas. Every assertion here reads a
//! drawn frame of the housing sample: where the table's header landed and what
//! the ledger strip names.

use brightfield_protocol::layout::Flow;
use brightfield_shell::app::GridLayout;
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

/// The height every ledger pane opens at. A number and not the constant it
/// came from, so a floor read off the declaration does not move with it.
const LEDGER_OPENED_AT: f32 = 180.0;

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

    /// Click the ledger strip's name at `index`, where the last frame drew it.
    fn pick_ledger_name(&mut self, index: usize) {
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

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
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
    saved.remember(
        &spelled,
        "Housing",
        RunState::NeverRun,
        GridLayout::Rows,
        Default::default(),
        Default::default(),
        1_000,
    );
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
            let count = format!("{rows} of {rows} rows");
            assert!(
                said.contains(&count),
                "{file}: the status band reads {said:?}, \
                 without {count:?}"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

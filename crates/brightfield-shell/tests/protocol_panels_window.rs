//! An agent-written Protocol opens in the window as tiles, one per panel: each
//! tile draws its chart or says, in its own words, why it cannot.
//!
//! The Protocols are real runs, as in `tests/protocol_panels.rs`: the CO2
//! fixture copied into a directory of the test's own and run by `arc` through
//! the `brightfield-shell` binary cargo built (`support/agent_protocol.rs` says
//! how the fetch step is kept off the network).

use crate::support::agent_protocol;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agent_protocol::{copied_fixture, copied_fixture_in, ran_fixture, run_protocol};
use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_render::Scale;
use brightfield_shell::capture::{capture_png_awaiting, WindowCapture};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol_panels::{
    strip_protocol_tables, with_protocol_tables, PanelProblem, ProtocolPanels,
};
use brightfield_shell::run::Runner;
use brightfield_shell::shelf::{RowEdit, SettingValue, TITLE_ROW};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::versions::{Listing, BEFORE_NOT_HERE, NOT_ON_THIS_MACHINE};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::LEDGER_RAIL;
use brightfield_workbench::channel::ShelfChannel;

const CO2: &str = "co2-per-capita";
const CHANGE: &str = "panels/co2_per_capita_change_pct.yaml";

/// The window the live binary opens when nothing was saved: the size these
/// tiles have to be readable at.
const DEFAULT_WINDOW: (f32, f32) = (1280.0, 820.0);

fn manifest(dir: &Path) -> String {
    dir.join("arcform.yaml").to_string_lossy().into_owned()
}

fn open(dir: &Path) -> Boot {
    Boot::open(&manifest(dir), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("{} did not open: {e}", dir.display()))
}

fn panels(boot: &Boot) -> &ProtocolPanels {
    boot.panels
        .as_ref()
        .expect("the Protocol opened by the agent-panels route")
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).expect("the file reads");
    assert!(text.contains(from), "{} has no {from:?}", path.display());
    std::fs::write(path, text.replace(from, to)).expect("the file writes");
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => out.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// A device-free window that keeps its context across frames, with the text
/// each frame painted.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    texts: Vec<String>,
    text_rects: Vec<(String, egui::Rect)>,
}

impl Window {
    fn over(boot: Boot) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(DEFAULT_WINDOW.0, DEFAULT_WINDOW.1),
            ),
            texts: Vec::new(),
            text_rects: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        self.texts = texts.iter().map(|(t, _)| t.clone()).collect();
        self.text_rects = texts;
    }

    /// Press and release the primary button at `at`, and settle.
    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![button(true), button(false)]);
        self.settle();
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.settle();
    }

    /// Where the last frame painted `text`.
    fn text_at(&self, text: &str) -> egui::Rect {
        self.text_rects
            .iter()
            .find(|(t, _)| t == text)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("no {text:?} drawn: {:?}", self.texts))
    }

    fn selected(&self) -> Option<usize> {
        self.app.panel_tiles().and_then(|t| t.selected())
    }

    /// The CO2 bar tile, open as the chart.
    fn open_bar_tile(&mut self) -> usize {
        let at = self.tile_index(CHANGE);
        assert!(self.app.open_panel_with_grid(at));
        self.settle();
        assert_eq!(self.selected(), Some(at));
        at
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn drew(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.contains(text))
    }

    fn panels(&self) -> &ProtocolPanels {
        self.app
            .panel_tiles()
            .and_then(|tiles| tiles.panels())
            .expect("the window holds the Protocol's panels")
    }

    /// Open the console on its Versions panel, the strip's third name.
    fn show_versions(&mut self) {
        crate::support::harness::open_console_tab(
            self,
            crate::support::harness::ConsoleTab::Versions,
            |w| &w.app,
            |w, e| w.run(e),
        );
        assert_eq!(
            self.app.rail_pane_title(LEDGER_RAIL).as_deref(),
            Some("Versions")
        );
    }

    /// The Versions panel's head line and its rows' who, what changed and
    /// whether each is on this machine, newest first.
    fn versions(&self) -> (String, Vec<(String, String, bool)>) {
        match self.app.chart_doc().versions().listing() {
            Listing::Listed { head, rows } => (
                head.clone(),
                rows.iter()
                    .map(|r| (r.who.clone(), r.changed.clone(), r.on_this_machine))
                    .collect(),
            ),
            other => panic!("the Versions panel lists nothing: {other:?}"),
        }
    }

    fn tile_index(&self, file: &str) -> usize {
        self.panels()
            .tiles
            .iter()
            .position(|t| t.file == Path::new(file))
            .unwrap_or_else(|| panic!("no tile for {file}"))
    }
}

/// The y categories of the bar tile's plot: one per bar.
fn bar_categories(panels: &ProtocolPanels) -> Vec<String> {
    let tile = panels
        .tiles
        .iter()
        .find(|t| t.file == Path::new(CHANGE))
        .expect("the bar tile");
    let Ok(composed) = &tile.outcome else {
        panic!("the bar tile did not draw");
    };
    match composed.plots[0].scales.get(Channel::Y) {
        Some(Scale::Band { categories, .. }) => categories.clone(),
        other => panic!("the bar tile's y scale is not a band: {other:?}"),
    }
}

#[test]
fn the_co2_protocol_opens_as_two_tiles() {
    let ran = ran_fixture(CO2);
    let boot = open(&ran.dir);
    {
        let panels = panels(&boot);
        assert_eq!(panels.tiles.len(), 2);
        for tile in &panels.tiles {
            assert!(tile.outcome.is_ok(), "{} did not draw", tile.file.display());
        }
    }
    assert!(
        !boot.has_chart(),
        "no generated dashboard stands in for the tiles"
    );

    let out = std::env::temp_dir().join(format!(
        "bf-protocol-panels-window-{}.png",
        std::process::id()
    ));
    let mut bodies: Vec<egui::Rect> = Vec::new();
    let (w, h) = capture_png_awaiting(
        WindowCapture {
            boot,
            layout: default_layout(),
            mode: Mode::Light,
            scale: 1.0,
            size: DEFAULT_WINDOW,
            out: &out,
            script: Vec::new(),
        },
        |_| {},
        |app| {
            bodies = app
                .panel_tiles()
                .map(|tiles| tiles.drawn().iter().map(|t| t.body).collect())
                .unwrap_or_default();
            true
        },
    )
    .expect("the window captures");
    let image = image::open(&out).expect("the capture reads").to_rgba8();
    let _ = std::fs::remove_file(&out);
    assert_eq!((image.width(), image.height()), (w, h));
    assert_eq!(bodies.len(), 2, "two tiles were drawn");
    assert!(
        !bodies[0].intersects(bodies[1]),
        "the tiles overlap: {bodies:?}"
    );
    for body in &bodies {
        assert!(body.width() >= 300.0 && body.height() >= 200.0, "{body:?}");
        // A tile with a chart in it holds many colours; a blank one, its
        // surface and little else.
        let mut colours = std::collections::BTreeSet::new();
        for y in (body.top() as u32..body.bottom() as u32).step_by(2) {
            for x in (body.left() as u32..body.right() as u32).step_by(2) {
                if x < image.width() && y < image.height() {
                    colours.insert(image.get_pixel(x, y).0);
                }
            }
        }
        assert!(
            colours.len() > 20,
            "the tile at {body:?} is blank: {} colours",
            colours.len()
        );
    }
}

#[test]
fn the_line_tile_says_its_colours_repeat_and_the_bar_tile_does_not() {
    let ran = ran_fixture(CO2);
    let win = Window::over(open(&ran.dir));
    let note = "9 series share 8 colours, so the last 2 are grouped as";
    assert!(win.drew(note), "no note in {:?}", win.texts);
    assert_eq!(
        win.texts
            .iter()
            .filter(|t| t.contains("are grouped as"))
            .count(),
        1,
        "the bar tile draws no note: {:?}",
        win.texts
    );
    let drawn = win.app.panel_tiles().expect("tiles").drawn();
    let line = drawn
        .iter()
        .find(|t| t.file != Path::new(CHANGE))
        .expect("the line tile");
    let at = win.text_at(
        win.texts
            .iter()
            .find(|t| t.contains("are grouped as"))
            .expect("the note"),
    );
    assert!(
        at.top() >= line.body.top() - 1.0 && at.bottom() <= line.body.top() + 40.0,
        "the note stands at the top of the tile's body: {at:?} in {:?}",
        line.body
    );
    // Beneath the note, not over the chart: the composed chart leaves its band.
    let composed = win.panels().tiles[win.tile_index(&line.file.to_string_lossy())]
        .outcome
        .as_ref()
        .expect("the line tile draws");
    assert!(
        line.body.top() + composed.height as f32 + 30.0 <= line.body.bottom() + 1.0,
        "the chart fits under the note"
    );
}

/// A tile says what its panel's load had to say, once per sentence, and the
/// lines are the ones `export-png` prints for the same panel: one list, so the
/// window and the exports never disagree about a panel.
#[test]
fn a_tile_shows_the_notes_the_export_prints_once_each() {
    let ran = ran_fixture(CO2);
    std::fs::write(
        ran.dir.join("panels/labelled.yaml"),
        "plot:\n\
         - mark: text\n  data: { from: co2_per_capita_change }\n  \
         x: change_pct\n  y: country\n  text: country\n  length: 10\n\
         - mark: text\n  data: { from: co2_per_capita_change }\n  \
         x: change_pct\n  y: country\n  text: change_pct\n  length: 20\n",
    )
    .expect("the panel writes");
    let win = Window::over(open(&ran.dir));
    let note = "The `length` option on `text` is not supported yet, so it had no effect.";
    assert_eq!(
        win.texts.iter().filter(|t| t.as_str() == note).count(),
        1,
        "the tile says the note once though two marks set `length`: {:?}",
        win.texts
    );
    let drawn = win.app.panel_tiles().expect("tiles").drawn();
    let tile = drawn
        .iter()
        .find(|t| t.file == Path::new("panels/labelled.yaml"))
        .expect("the labelled tile");
    let at = win.text_at(note);
    assert!(
        at.top() >= tile.body.top() - 1.0
            && at.bottom()
                <= tile.body.top() + brightfield_shell::protocol_panels::NOTE_HEIGHT as f32,
        "the note stands in the band at the top of the tile: {at:?} in {:?}",
        tile.body
    );

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_brightfield-shell"))
        .args(["export-png", &ran.dir.to_string_lossy(), "labelled"])
        .output()
        .expect("the binary runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed: Vec<String> = String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(|l| {
            l.strip_prefix("panels/labelled.yaml: ")
                .unwrap_or_else(|| panic!("an export line names the panel: {l}"))
                .to_string()
        })
        .collect();
    assert_eq!(printed, [note], "the export prints what the tile shows");
}

/// A panel that sets more unread options than a tile has lines for shows the
/// first notes and a line counting the rest, and its chart stays inside the
/// tile under them rather than being pushed out of it.
#[test]
fn a_tile_with_many_notes_caps_them_and_keeps_its_chart_inside() {
    use brightfield_shell::protocol_panels::{MAX_NOTE_LINES, NOTE_HEIGHT};
    let ran = ran_fixture(CO2);
    std::fs::write(
        ran.dir.join("panels/busy.yaml"),
        "plot:\n\
         - mark: text\n  data: { from: co2_per_capita_change }\n  \
         x: change_pct\n  y: country\n  text: country\n  \
         length: 10\n  symbol: star\n  r: 3\n  tension: 0.5\n  \
         bandwidth: 20\n  padding: 2\n  bend: true\n",
    )
    .expect("the panel writes");
    let win = Window::over(open(&ran.dir));
    let unread = win
        .texts
        .iter()
        .filter(|t| t.contains("option on `text` is not supported yet"))
        .count();
    assert_eq!(unread, MAX_NOTE_LINES - 1, "{:?}", win.texts);
    assert!(
        win.drew("…and 5 more notes about this chart: hover to read all"),
        "the last line counts the rest: {:?}",
        win.texts
    );
    let drawn = win.app.panel_tiles().expect("tiles").drawn();
    let tile = drawn
        .iter()
        .find(|t| t.file == Path::new("panels/busy.yaml"))
        .expect("the busy tile");
    let chart = tile.chart.expect("the tile drew its chart");
    assert!(
        (chart.top() - (tile.body.top() + (NOTE_HEIGHT * MAX_NOTE_LINES as f64) as f32)).abs()
            < 1.0,
        "the chart starts under the capped band: {chart:?} in {:?}",
        tile.body
    );
    assert!(
        chart.bottom() <= tile.body.bottom() + 1.0 && chart.right() <= tile.body.right() + 1.0,
        "the chart stays inside the tile: {chart:?} in {:?}",
        tile.body
    );
}

/// In the narrowest window the note stays within its band, whatever it has to
/// give up to do so, and the chart starts below it.
#[test]
fn the_note_stays_in_its_band_in_a_narrow_window() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 820.0));
    win.settle();
    let line = win
        .app
        .panel_tiles()
        .expect("tiles")
        .drawn()
        .iter()
        .find(|t| t.file != Path::new(CHANGE))
        .expect("the line tile")
        .body;
    let (_, at) = win
        .text_rects
        .iter()
        .find(|(t, _)| t.contains("are grouped as") || t.contains("series share"))
        .unwrap_or_else(|| panic!("no note drawn: {:?}", win.texts));
    assert!(
        at.bottom() <= line.top() + brightfield_shell::protocol_panels::NOTE_HEIGHT as f32,
        "the note overruns its band: {at:?} in {line:?}"
    );
}

#[test]
fn a_broken_tile_shows_its_message() {
    let ran = ran_fixture(CO2);
    edit(&ran.dir.join(CHANGE), "x: change_pct", "x: change_percent");
    let boot = open(&ran.dir);
    let message = {
        let tile = panels(&boot)
            .tiles
            .iter()
            .find(|t| t.file == Path::new(CHANGE))
            .expect("the broken tile");
        let Err(problems) = &tile.outcome else {
            panic!("the broken panel drew");
        };
        problems[0].message()
    };
    let win = Window::over(boot);

    assert!(win.drew(&message), "no {message:?} in {:?}", win.texts);
    assert!(
        win.texts.iter().any(|t| t == "co2_per_capita_change_pct"),
        "the tile names its panel: {:?}",
        win.texts
    );
    assert!(
        !win.texts.iter().any(|t| t.ends_with(".yaml")),
        "a tile's header spells its file's extension: {:?}",
        win.texts
    );
    let tiles = win.app.panel_tiles().expect("tiles");
    assert_eq!(tiles.drawn().len(), 2);
    assert!(tiles.drawn().iter().any(|t| t.drew), "the other tile draws");
}

#[test]
fn a_one_step_protocol_with_agent_panels_opens_by_the_new_route() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tiny");
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("panels")).unwrap();
    std::fs::write(dir.join("tiny.csv"), "country,value\nA,1\nB,3\nC,2\n").unwrap();
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: tiny\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/load.sql\n    \
         depends_on:\n      - tiny.csv\n    produces:\n      - tiny\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("models/load.sql"),
        "CREATE OR REPLACE TABLE tiny AS SELECT * FROM read_csv('tiny.csv');\n",
    )
    .unwrap();
    for (file, mark) in [("bars.yaml", "barX"), ("dots.yaml", "dot")] {
        std::fs::write(
            dir.join("panels").join(file),
            format!("plot:\n  - mark: {mark}\n    data: {{ from: tiny }}\n    x: value\n    y: country\n"),
        )
        .unwrap();
    }
    run_protocol(&dir);

    let boot = open(&dir);
    let panels = panels(&boot);
    assert_eq!(panels.tiles.len(), 2);
    for tile in &panels.tiles {
        assert!(tile.outcome.is_ok(), "{} did not draw", tile.file.display());
    }
    assert!(
        !boot.has_chart(),
        "a generated dashboard was opened instead"
    );
}

/// A folder made the way an analyst makes one: a window over the housing file
/// applies a view and Saves, which records it through arc and writes the chart
/// file beside it. Its `dashboards/` holds Brightfield's own file, and it has no `panels/`
/// for the tile window to open.
#[test]
fn a_brightfield_protocol_opens_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("data");
    std::fs::create_dir_all(&folder).unwrap();
    let data = folder.join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet")).unwrap();
    {
        let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
        let mut win = Window::over(boot);
        win.app
            .chart_doc_mut()
            .apply_grid_view(brightfield_engine::RowsView {
                condition: Some("house_age > 28".to_owned()),
                order: None,
            });
        win.settle();
        win.app
            .save_protocol(&win.ctx)
            .expect("the window has a Protocol to save")
            .expect("the Save records");
    }
    let saved: Vec<PathBuf> = std::fs::read_dir(folder.join("dashboards"))
        .map(|entries| entries.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default();
    assert_eq!(saved.len(), 1, "Save wrote its own chart file: {saved:?}");
    assert!(
        !folder.join("panels").exists(),
        "Save wrote nothing under panels/"
    );

    let boot = open(&folder);
    assert!(boot.panels.is_none(), "the agent-panels route took it");
    assert!(boot.has_chart(), "the generated dashboard did not open");
    let win = Window::over(boot);
    assert!(win.app.panel_tiles().is_none());
    let steps: Vec<String> = win
        .app
        .protocol_model()
        .sheet()
        .rows()
        .iter()
        .map(|r| r.name.clone())
        .collect();
    assert_eq!(steps.len(), 2, "{steps:?}");
}

#[test]
fn saving_a_tile_writes_the_panel_without_injected_tables() {
    let ran = ran_fixture(CO2);
    let path = ran.dir.join(CHANGE);
    let before = std::fs::read_to_string(&path).unwrap();
    let mut win = Window::over(open(&ran.dir));
    let tables = win.panels().tables_dir().to_path_buf();
    let at = win.tile_index(CHANGE);

    assert!(
        win.app.open_panel_with_grid(at),
        "the tile opens as the chart"
    );
    win.settle();
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("percent change since 1990".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("a tile's Save writes its panel")
        .expect("the Save writes");

    let after = std::fs::read_to_string(&path).unwrap();
    assert!(after.contains("percent change since 1990"), "{after}");
    assert!(
        !after.contains(&*tables.to_string_lossy()) && !after.contains(".parquet"),
        "an injected table reached the file:\n{after}"
    );
    let changed: Vec<(&str, &str)> = before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(before.lines().count(), after.lines().count(), "{after}");
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert!(changed[0].0.starts_with("xLabel:"), "{changed:?}");
    assert_eq!(
        before.ends_with('\n'),
        after.ends_with('\n'),
        "the file's last line ending changed"
    );
}

/// The Versions panel lists the panel open from its tile, the file a Save
/// writes: first the agent's version from the Protocol's log, not on this
/// machine, and after a Save from the tile the Save's own rows above it.
#[test]
fn the_versions_panel_lists_the_open_tiles_panel_and_its_save() {
    let ran = ran_fixture(CO2);
    let history = tempfile::tempdir().expect("a temp store");
    let mut win = Window::over(open(&ran.dir));
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(
            history.path().join("history"),
        )));
    win.open_bar_tile();
    win.show_versions();

    let (head, rows) = win.versions();
    assert!(head.starts_with(CHANGE), "{head}");
    assert_eq!(
        rows,
        [(
            "arc (command line)".to_string(),
            NOT_ON_THIS_MACHINE.to_string(),
            false
        )]
    );

    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("percent change since 1990".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("a tile's Save writes its panel")
        .expect("the Save writes");
    win.settle();

    let (head, rows) = win.versions();
    assert!(head.starts_with(CHANGE), "{head}");
    let who: Vec<(&str, bool)> = rows.iter().map(|r| (r.0.as_str(), r.2)).collect();
    assert_eq!(
        who,
        [
            ("Brightfield", true),
            ("Brightfield", true),
            ("arc (command line)", false)
        ],
        "the Save and the text it replaced, above the agent's version: {rows:?}"
    );
    assert!(rows[0].1.contains("percent change since 1990"), "{rows:?}");
    assert_eq!(
        rows[1].1, BEFORE_NOT_HERE,
        "the text the Save replaced has no version before it on this machine"
    );
}

#[test]
fn strip_protocol_tables_is_the_inverse_of_with_protocol_tables() {
    let panel = "title: t\nplot:\n  - mark: dot\n    data: { from: tiny }\n    x: a\n    y: b\n";
    let dir = Path::new("/tmp/bf-tables");
    let injected = with_protocol_tables(panel, dir).unwrap();
    assert!(injected.contains("tiny.parquet"));
    let stripped = strip_protocol_tables(&injected, &["tiny".to_owned()]);
    assert!(!stripped.contains(".parquet"), "{stripped}");
    let a: serde_yaml::Value = serde_yaml::from_str(panel).unwrap();
    let b: serde_yaml::Value = serde_yaml::from_str(&stripped).unwrap();
    assert_eq!(a, b);
    // A text with no injected entry is handed back as it is.
    assert_eq!(strip_protocol_tables(panel, &["tiny".to_owned()]), panel);
}

#[test]
fn a_new_run_reloads_the_tiles() {
    let ran = copied_fixture_in(CO2, CO2);
    run_protocol(&ran.dir);
    let mut win = Window::over(open(&ran.dir));
    let first_run = win.panels().run_id.clone();
    assert_eq!(bar_categories(win.panels()).len(), 9);

    let model = ran.dir.join("models/03_co2_per_capita_change.sql");
    let text = std::fs::read_to_string(&model).unwrap();
    std::fs::write(&model, format!("{} LIMIT 3\n", text.trim_end())).unwrap();
    run_protocol(&ran.dir);

    let deadline = Instant::now() + Duration::from_secs(30);
    while win.panels().run_id == first_run {
        assert!(Instant::now() < deadline, "the tiles never reloaded");
        std::thread::sleep(Duration::from_millis(50));
        win.run(Vec::new());
    }
    assert_eq!(bar_categories(win.panels()).len(), 3);
    for tile in &win.panels().tiles {
        if let Err(problems) = &tile.outcome {
            let said: Vec<String> = problems.iter().map(PanelProblem::message).collect();
            panic!(
                "{} stopped drawing after the reload: {said:?}",
                tile.file.display()
            );
        }
    }
}

/// A Protocol that has not run opens saying so, and its Run, taken through the
/// window's own run path, lands as the tiles of the run it made.
#[test]
fn an_unrun_protocols_run_reloads_the_tiles() {
    let copy = copied_fixture(CO2);
    let boot = open(&copy.dir);
    assert!(
        boot.panels.is_none(),
        "an unrun Protocol has no panels to load"
    );
    let mut win = Window::over(boot);
    let tiles = win
        .app
        .panel_tiles()
        .expect("the agent-panels route took it");
    assert!(
        matches!(
            tiles.problem(),
            Some(brightfield_shell::protocol_panels::OpenProblem::NotRun { .. })
        ),
        "{:?}",
        tiles.problem()
    );
    assert!(win.drew("has not run"), "{:?}", win.texts);

    assert!(win.app.run_protocol(&win.ctx), "the run started");
    let deadline = Instant::now() + Duration::from_secs(180);
    while win.app.panel_tiles().and_then(|t| t.panels()).is_none() {
        assert!(Instant::now() < deadline, "the run never landed as tiles");
        std::thread::sleep(Duration::from_millis(50));
        win.run(Vec::new());
    }
    win.settle();
    assert_eq!(win.panels().tiles.len(), 2);
    assert!(win.panels().tiles.iter().all(|t| t.outcome.is_ok()));
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 2);
}

/// Tiles that cannot open for a reason that outlasts a reload are opened
/// again when the folder changes under them: a run made outside the window
/// reaches the rail, and the agent's first panel file opens the tiles.
#[test]
fn panels_added_to_a_protocol_without_any_open_as_tiles() {
    use brightfield_shell::protocol_panels::OpenProblem;
    let copy = copied_fixture(CO2);
    let mut win = Window::over(open(&copy.dir));
    let problem = |win: &Window| win.app.panel_tiles().and_then(|t| t.problem()).cloned();
    assert!(matches!(problem(&win), Some(OpenProblem::NotRun { .. })));

    // The agent takes every panel away: the tiles say there are none.
    let panels_dir = copy.dir.join("panels");
    let aside = copy.dir.join("panels-aside");
    std::fs::rename(&panels_dir, &aside).unwrap();
    frames_until(
        &mut win,
        "the tiles never said there were no panels",
        &|w| matches!(problem(w), Some(OpenProblem::NoPanels { .. })),
    );
    assert_eq!(win.app.protocol_model().last_run_word(), "not run");

    // A run made outside the window: the tiles still have no panels, and the
    // rail reads the run.
    run_protocol(&copy.dir);
    frames_until(&mut win, "the rail never read the run", &|w| {
        w.app.protocol_model().last_run_word() != "not run"
    });
    assert!(matches!(problem(&win), Some(OpenProblem::NoPanels { .. })));

    // The agent writes its panels one at a time: the first opens the tiles
    // from the run, and the second joins them.
    std::fs::create_dir(&panels_dir).unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&aside)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let place = |from: &Path| {
        std::fs::copy(from, panels_dir.join(from.file_name().unwrap())).unwrap();
    };
    place(&files[0]);
    frames_until(&mut win, "the first panel never opened as a tile", &|w| {
        w.app.panel_tiles().and_then(|t| t.panels()).is_some()
    });
    assert_eq!(win.panels().tiles.len(), 1);
    place(&files[1]);
    frames_until(&mut win, "the second panel never joined the tiles", &|w| {
        w.panels().tiles.len() == 2
    });
    win.settle();
    assert!(win.panels().tiles.iter().all(|t| t.outcome.is_ok()));
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 2);
}

/// Open tiles see a chart the agent adds, and one it rewrites, without a run.
#[test]
fn a_panel_added_or_rewritten_reloads_the_open_tiles() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    assert_eq!(win.panels().tiles.len(), 2);
    let run = win.panels().run_id.clone();

    let added = "panels/co2_per_capita_change_pct_copy.yaml";
    std::fs::copy(ran.dir.join(CHANGE), ran.dir.join(added)).unwrap();
    frames_until(&mut win, "the added panel never showed", &|w| {
        w.panels().tiles.len() == 3
    });
    assert!(win
        .panels()
        .tiles
        .iter()
        .any(|t| t.file == Path::new(added)));

    let title = "Per-capita CO2, rewritten";
    edit(
        &ran.dir.join(CHANGE),
        "title: Change in per-capita CO2, 1990 to 2024 (percent)",
        &format!("title: {title}"),
    );
    frames_until(&mut win, "the rewritten title never showed", &|w| {
        w.panels()
            .tiles
            .iter()
            .any(|t| t.file == Path::new(CHANGE) && t.title.as_deref() == Some(title))
    });
    win.settle();
    assert_eq!(
        win.panels().run_id,
        run,
        "the tiles still draw the same run"
    );
    assert!(win.panels().tiles.iter().all(|t| t.outcome.is_ok()));
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 3);
}

/// Draw frames, on the tiles' own check cadence, until `done` holds.
fn frames_until(win: &mut Window, what: &str, done: &dyn Fn(&Window) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(win) {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(50));
        win.run(Vec::new());
    }
}

/// Going back to all panels over an unsaved panel edit refuses cleanly with a
/// warning banner when no Versions store is configured, and moves at once after
/// recording an unsaved Versions entry once a store is available.
#[test]
fn going_back_is_refused_while_the_open_tile_has_unsaved_edits() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    let at = win.tile_index(CHANGE);
    assert!(win.app.open_panel_with_grid(at));
    win.settle();
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("an unsaved title".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();

    // Without a Versions store, going back refuses and keeps the edit held.
    assert!(!win.app.back_to_panel_tiles(), "it went back over the edit");
    win.settle();
    assert_eq!(win.app.panel_tiles().unwrap().selected(), Some(at));
    assert!(win.app.chart_doc().has_unsaved_work());
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "expected Versions refusal banner"
    );
    assert!(win.drew("\u{2190} Gallery"), "the way back is still drawn");

    // Once a Versions store is configured, going back succeeds without blocking
    // and records an unsaved entry for the panel file.
    let history_root = ran.dir.join(".versions-test");
    let store = brightfield_protocol::HistoryStore::At(history_root.clone());
    let panel_file = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("open panel path");
    win.app.set_history(Some(store));
    assert!(
        win.app.back_to_panel_tiles(),
        "going back with a Versions store must succeed without blocking"
    );
    win.settle();
    assert_eq!(win.app.panel_tiles().unwrap().selected(), None);
    let history = brightfield_protocol::chart_history::LocalHistory::at_root(history_root);
    let entries = history
        .entries_for_file(&panel_file)
        .expect("versions read");
    assert!(
        entries
            .iter()
            .any(|e| e.kind == brightfield_protocol::chart_history::HistoryKind::Unsaved),
        "expected an Unsaved version entry for {panel_file:?}: {entries:?}"
    );
}

/// Attempting to open an out-of-range panel tile while unsaved work is held
/// leaves the current edits untouched, records no Versions entry, and raises
/// no Versions-refusal banner.
#[test]
fn failed_panel_open_leaves_unsaved_work_and_versions_untouched() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    let history_root = ran.dir.join(".versions-failed-open");
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(
            history_root.clone(),
        )));
    let at = win.tile_index(CHANGE);
    assert!(win.app.open_panel_with_grid(at));
    win.settle();
    let panel_file = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("open panel path");
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("kept across failed open".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();
    assert!(win.app.chart_doc().has_unsaved_work());

    let bogus_index = win.panels().tiles.len() + 5;
    assert!(
        !win.app.open_panel_with_grid(bogus_index),
        "opening an out-of-range tile must fail"
    );
    win.settle();
    assert_eq!(win.app.panel_tiles().unwrap().selected(), Some(at));
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "unsaved edits must stay held after a failed tile open"
    );
    assert!(
        !win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "a failed tile open must not raise a Versions refusal banner"
    );
    let history = brightfield_protocol::chart_history::LocalHistory::at_root(history_root);
    let entries = history
        .entries_for_file(&panel_file)
        .expect("versions read");
    assert!(
        entries.is_empty(),
        "a failed tile open must not write a spurious Versions entry: {entries:?}"
    );
}

/// A run that lands while a tile is open waits: the open tile's session reads
/// the snapshot a reload would replace. Going back draws the newer run.
#[test]
fn a_reload_waits_for_the_way_back_from_an_open_tile() {
    let ran = copied_fixture_in(CO2, CO2);
    run_protocol(&ran.dir);
    let mut win = Window::over(open(&ran.dir));
    let first_run = win.panels().run_id.clone();
    let at = win.tile_index(CHANGE);
    assert!(win.app.open_panel_with_grid(at));
    win.settle();

    let model = ran.dir.join("models/03_co2_per_capita_change.sql");
    let text = std::fs::read_to_string(&model).unwrap();
    std::fs::write(&model, format!("{} LIMIT 3\n", text.trim_end())).unwrap();
    run_protocol(&ran.dir);
    // Past several checks' worth of frames.
    let until = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        win.run(Vec::new());
    }
    assert_eq!(
        win.panels().run_id,
        first_run,
        "it reloaded under the open tile"
    );
    assert_eq!(win.app.panel_tiles().unwrap().selected(), Some(at));

    assert!(win.app.back_to_panel_tiles());
    frames_until(
        &mut win,
        "the tiles never reloaded after going back",
        &|w| !w.app.panel_tiles_reloading(),
    );
    win.settle();
    assert_ne!(win.panels().run_id, first_run);
    assert_eq!(bar_categories(win.panels()).len(), 3);
}

/// A run this window made says that an open panel still shows the rows from before it, until the
/// way back to the gallery.
#[test]
fn a_run_under_an_open_panel_says_its_rows_are_from_before_it() {
    let ran = copied_fixture_in(CO2, CO2);
    run_protocol(&ran.dir);
    let mut win = Window::over(open(&ran.dir));
    let at = win.tile_index(CHANGE);
    assert!(win.app.open_panel_with_grid(at));
    win.settle();
    assert!(win.app.run_protocol(&win.ctx), "the run started");
    frames_until(&mut win, "the run never landed", &|w| {
        !w.app.run_outstanding()
    });
    let title = "co2_per_capita_change_pct shows rows from before the last run";
    let said = |win: &Window| win.app.notifications().iter().any(|n| n.title == title);
    assert!(said(&win), "nothing says the panel is old");
    assert!(win.app.back_to_panel_tiles());
    win.settle();
    assert!(!said(&win), "the banner stayed in the gallery");
}

/// A tile's header names its panel without `.yaml`; its tooltip says where the
/// file is and what it is.
#[test]
fn a_panels_name_drops_its_extension_and_its_tooltip_names_the_file() {
    use brightfield_shell::panel_tiles::{panel_about, panel_name};
    let file = Path::new(CHANGE);
    assert_eq!(panel_name(file), "co2_per_capita_change_pct");
    assert_eq!(
        panel_about(file),
        "panels/co2_per_capita_change_pct.yaml \u{b7} Mosaic spec"
    );
}

/// The Protocol rail lists the agent's steps and the tables they make, read
/// from the steps: the Protocol declares no `assets:`.
#[test]
fn the_protocol_rail_lists_the_steps_and_the_tables_they_make() {
    let ran = ran_fixture(CO2);
    // The committed manifest, fetch step and all: the run's copy dropped it
    // only to keep the run off the network.
    std::fs::copy(
        agent_protocol::fixture_dir(CO2).join("arcform.yaml"),
        ran.dir.join("arcform.yaml"),
    )
    .unwrap();
    let mut win = Window::over(open(&ran.dir));
    let steps: Vec<String> = win
        .app
        .protocol_model()
        .sheet()
        .rows()
        .iter()
        .map(|r| r.name.clone())
        .collect();
    assert_eq!(
        steps,
        [
            "fetch_owid_co2",
            "raw_owid_co2",
            "clean_co2_per_capita",
            "co2_per_capita_change",
            "china_overtakes_g7",
            "co2_headline",
            "every_g7_below_1990",
        ]
    );
    // Open the rail, which the tiles open shut, and read what it drew.
    let rail = brightfield_workbench::arrangement::NAVIGATOR_RAIL;
    assert!(win.app.rail_is_collapsed(rail));
    let toggle = win.app.rail_collapse_rect(rail).expect("the rail's toggle");
    win.click(toggle.center());
    assert!(!win.app.rail_is_collapsed(rail), "the rail did not open");
    assert!(
        !win.drew(brightfield_shell::protocol::NO_TABLES),
        "{:?}",
        win.texts
    );
    let rows: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .map(|r| r.label.clone())
        .collect();
    for table in [
        "raw_owid_co2",
        "clean_co2_per_capita",
        "co2_per_capita_change",
        "china_overtakes_g7",
    ] {
        assert!(rows.iter().any(|r| r == table), "no {table} in {rows:?}");
    }
    // The tiles still hold the canvas.
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 2);
}

#[test]
fn the_all_panels_control_goes_back_to_the_tiles() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    win.open_bar_tile();
    let control = win.text_at("\u{2190} Gallery");
    win.click(control.center());
    assert_eq!(win.selected(), None);
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 2);
}

#[test]
fn the_protocols_crumb_goes_back_to_the_tiles() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    win.open_bar_tile();
    assert_eq!(
        win.app.header_crumbs(),
        [
            "Protocol \u{b7} co2_per_capita",
            "co2_per_capita_change_pct"
        ]
    );
    // The link is the pane header's first crumb, as the frame drew it.
    let header = win.app.pane_header().expect("the open panel's pane header");
    let crumb = win
        .app
        .crumb_link_rect()
        .expect("the Protocol's crumb is a link");
    assert_eq!(
        header.crumbs.first().map(|(_, rect)| *rect),
        Some(crumb),
        "the link is not the header's first crumb"
    );
    win.click(crumb.center());
    assert_eq!(win.selected(), None);
    // Every tile again, which draws no pane header of its own.
    assert!(win.app.header_crumbs().is_empty());
}

#[test]
fn escape_goes_back_to_the_tiles() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    win.open_bar_tile();
    win.key(egui::Key::Escape);
    assert_eq!(win.selected(), None);
}

#[test]
fn moving_between_panel_gallery_and_tile_keeps_readers_spine_width() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    assert_eq!(
        win.app.spine_width(),
        brightfield_shell::spine::SpineWidth::Thin
    );
    win.app.open_queue().ask_verb("cycle-spine-width");
    win.settle();
    assert_eq!(
        win.app.spine_width(),
        brightfield_shell::spine::SpineWidth::List
    );
    win.open_bar_tile();
    assert_eq!(
        win.app.spine_width(),
        brightfield_shell::spine::SpineWidth::List,
        "opening a panel tile must not reset the spine width the reader chose"
    );
    win.key(egui::Key::Escape);
    assert_eq!(win.selected(), None);
    assert_eq!(
        win.app.spine_width(),
        brightfield_shell::spine::SpineWidth::List,
        "returning to the panel gallery must not snap the reader's spine back to Thin"
    );
}

/// Esc puts a row dropped from a collapsed ribbon away before it goes back
/// to the tiles: the row stands over the panel, so the key is the row's.
#[test]
fn escape_puts_a_dropped_ribbon_row_away_before_it_goes_back_to_the_tiles() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    let at = win.open_bar_tile();
    assert!(win.app.ribbon().collapsed);
    let tab = win
        .app
        .ribbon_tab_rects()
        .iter()
        .find(|(pick, _)| {
            *pick
                == brightfield_shell::ribbon::RibbonPick::Stage(
                    brightfield_keys::ribbon::Stage::Publish,
                )
        })
        .map(|(_, rect)| *rect)
        .expect("the title band drew the Publish tab");
    win.click(tab.center());
    assert!(win.app.ribbon().dropdown, "the tab dropped no row");
    win.key(egui::Key::Escape);
    assert!(!win.app.ribbon().dropdown, "Esc left the row down");
    assert_eq!(win.selected(), Some(at), "Esc went back under the row");
    win.key(egui::Key::Escape);
    assert_eq!(win.selected(), None, "the next Esc did not go back");
}

/// Each way back stands down when no Versions store can keep the open panel's
/// unsaved edit, and moves non-blockingly once a Versions store is present.
#[test]
fn every_way_back_is_refused_over_an_unsaved_edit() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    let at = win.open_bar_tile();
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("an unsaved title".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();

    // Without a Versions store, Esc, crumb, and the All panels control all refuse.
    win.key(egui::Key::Escape);
    assert_eq!(win.selected(), Some(at), "Esc went back over the edit");
    let crumb = win.app.crumb_link_rect().expect("the crumb");
    win.click(crumb.center());
    assert_eq!(
        win.selected(),
        Some(at),
        "the crumb went back over the edit"
    );
    let control = win.text_at("\u{2190} Gallery");
    win.click(control.center());
    assert_eq!(
        win.selected(),
        Some(at),
        "the control went back over the edit"
    );
    assert!(win.app.chart_doc().has_unsaved_work());
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "expected Versions refusal banner"
    );

    // With a Versions store configured, Esc returns to All panels at once.
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(
            ran.dir.join(".versions-way-back"),
        )));
    win.key(egui::Key::Escape);
    assert_eq!(
        win.selected(),
        None,
        "Esc with a Versions store must return to All panels"
    );
}

/// The rail reads the steps' outcomes from the Protocol's newest run, as a
/// saved Protocol's rail does: a Protocol that ran does not say "not run".
/// (The run's own manifest, without the fetch step the runner drops to stay
/// off the network, so the run's steps are the manifest's.)
#[test]
fn the_rail_reads_the_protocols_newest_run() {
    let ran = ran_fixture(CO2);
    let win = Window::over(open(&ran.dir));
    assert_ne!(
        win.app.protocol_model().last_run_word(),
        "not run",
        "the rail does not read the Protocol's run"
    );
    assert!(!win.drew("not run"), "{:?}", win.texts);
}

/// Esc that takes a text field's keyboard away is the field's: the open panel
/// stays. The next Esc, with no field holding the keyboard, goes back.
#[test]
fn escape_leaves_a_text_field_before_it_leaves_the_panel() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    let at = win.open_bar_tile();
    // The spec editor, in the console, holds the panel's text: open the
    // console on it and click into it.
    crate::support::harness::open_console_tab(
        &mut win,
        crate::support::harness::ConsoleTab::Editor,
        |w| &w.app,
        |w, e| w.run(e),
    );
    let line = win
        .text_rects
        .iter()
        .find(|(t, _)| t.contains("xLabel"))
        .map(|(_, r)| *r)
        .unwrap_or_else(|| panic!("the editor drew no panel text: {:?}", win.texts));
    win.click(line.center());
    assert!(
        win.ctx.memory(|m| m.focused().is_some()),
        "the editor did not take the keyboard"
    );

    win.key(egui::Key::Escape);
    assert!(
        win.ctx.memory(|m| m.focused().is_none()),
        "Esc left the field focused"
    );
    assert_eq!(
        win.selected(),
        Some(at),
        "Esc left the panel with the field"
    );

    win.key(egui::Key::Escape);
    assert_eq!(win.selected(), None, "the second Esc did not go back");
}

/// With a panel open the window is titled by the locator's crumbs, and the
/// locator's right edge names the panel as its tile does.
#[test]
fn an_open_panel_titles_the_window_and_the_locator_by_its_name() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    win.open_bar_tile();
    let crumbs = "Protocol \u{b7} co2_per_capita \u{203a} co2_per_capita_change_pct";
    assert_eq!(win.app.title(), crumbs);
    assert!(win.texts.iter().any(|t| t == crumbs), "{:?}", win.texts);
    assert!(
        !win.texts.iter().any(|t| t.ends_with(".yaml")),
        "the window spells a panel's extension: {:?}",
        win.texts
    );
}

/// The rows the grid drew on the last frame, and its column count.
fn grid_drew(win: &Window) -> (u64, usize) {
    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the grid drew a table");
    (drawn.rows, drawn.columns)
}

/// A Protocol's panel opens full-width as the chart document by default, and
/// Split (`⌘\`) toggles the Data pane beside it listing the table the panel's
/// marks read: the bar panel reads the one-row-per-country change table (nine
/// countries, nine columns), not the per-year table it is built from (hundreds
/// of rows, seven columns).
#[test]
fn a_protocol_panel_opens_beside_the_grid_of_the_table_it_reads() {
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    assert_eq!(win.tile_index(CHANGE), 0, "the bar panel is the first tile");
    let countries = bar_categories(win.panels()).len();
    assert_eq!(countries, 9, "the change table holds one row per country");

    assert!(win.app.open_panel_with_grid(0), "the panel opens");
    win.settle();
    assert_eq!(win.selected(), Some(0));

    let panes = win.app.canvas_panes();
    assert!(
        panes.pane("map").is_some() && panes.pane("grid").is_none(),
        "an open protocol panel should start full-width without the split grid"
    );
    assert!(!win.app.split_is_open());

    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    let panes = win.app.canvas_panes();
    assert!(
        panes.pane("map").is_some() && panes.pane("grid").is_some(),
        "Split did not open the panel beside its grid"
    );
    assert_eq!(
        grid_drew(&win),
        (countries as u64, 9),
        "the grid lists a table other than the one the panel reads"
    );

    // Its foot row takes a filter, and an ask opened there outlives the frame.
    win.app.chart_doc_mut().foot_offer(
        brightfield_shell::grid_foot::FootField::Where,
        "grouping = 'G7'".into(),
    );
    win.settle();
    assert!(
        win.app.chart_doc().foot_asking().is_some(),
        "the frame put back the filter being typed in the panel's grid"
    );

    // The committed panel declares no crossfilter selection: a typed filter
    // narrows its grid, leaves its chart whole, and raises no fault.
    win.app.chart_doc_mut().foot_cancel();
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("grouping = 'G7'".into()),
            ..Default::default()
        });
    win.settle();
    assert_eq!(grid_drew(&win).0, 7, "the grid did not take the filter");
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "a filter on a panel with no crossfilter raised a fault: {:?}",
        win.app
            .chart_doc()
            .chart_fault()
            .map(|f| (f.title, f.detail))
    );
}

/// A filter typed in a Protocol panel's grid narrows the panel's charts when
/// the panel declares a crossfilter selection, through the same path as a
/// data file's dashboard. The committed panels declare none, so the copy's
/// bar panel is given one.
#[test]
fn a_typed_grid_filter_narrows_a_protocol_panels_charts() {
    let ran = ran_fixture(CO2);
    let path = ran.dir.join(CHANGE);
    edit(
        &path,
        "data: { from: co2_per_capita_change }",
        "data: { from: co2_per_capita_change, filterBy: $sel }",
    );
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("params:\n  sel: {{ select: crossfilter }}\n{text}"),
    )
    .unwrap();
    let mut win = Window::over(open(&ran.dir));
    assert!(win.app.open_panel_with_grid(0), "the panel opens");
    win.settle();
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    let bars = |win: &Window| match win.app.chart_doc().composed.plots[0].scales.get(Channel::Y) {
        Some(Scale::Band { categories, .. }) => categories.len(),
        other => panic!("the bar panel's y scale is not a band: {other:?}"),
    };
    assert_eq!(bars(&win), 9, "the panel opens whole");

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("grouping = 'G7'".into()),
            ..Default::default()
        });
    win.settle();

    assert_eq!(grid_drew(&win).0, 7, "the grid did not take the filter");
    assert_eq!(
        bars(&win),
        7,
        "the chart still draws the rows the grid filtered out"
    );
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "a filter over the panel's own table raised a fault: {:?}",
        win.app
            .chart_doc()
            .chart_fault()
            .map(|f| (f.title, f.detail))
    );
}

/// **A failed run of the reader's own Protocol keeps its database after the
/// window moves on.** Only a shipped start's run removes what a failed run
/// left; a Protocol the reader wrote keeps its tables from earlier runs.
#[test]
fn a_failed_run_of_a_users_protocol_keeps_its_database_after_the_window_moves_on() {
    let ran = ran_fixture(CO2);
    let db = arc::spec::protocol_db_path(&ran.dir).expect("the Protocol names a database");
    assert!(db.is_file(), "the first run made no database");
    std::fs::write(
        ran.dir.join("models/04_china_overtakes_g7.sql"),
        "CREATE OR REPLACE TABLE \"china_overtakes_g7\" AS SELECT * FROM no_such_table\n",
    )
    .unwrap();
    let mut win = Window::over(open(&ran.dir));
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run started");
    // The reader opens something else while the run goes.
    let csv = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/site_readings_sample.csv");
    win.app.open_data_file(&ctx, &csv.to_string_lossy());
    let deadline = Instant::now() + Duration::from_secs(180);
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run never finished");
        std::thread::sleep(Duration::from_millis(50));
        win.run(Vec::new());
    }
    win.settle();
    let newest = brightfield_shell::run::records_newest_first(&ran.dir, "co2_per_capita")
        .next()
        .expect("the failed run wrote a record");
    assert_ne!(
        newest.run.outcome,
        brightfield_protocol::contract::Outcome::Success,
        "the broken step ran, so this test proves nothing"
    );
    assert!(
        db.is_file(),
        "a failed run of the reader's own Protocol removed its database"
    );
}

/// Build a Protocol whose one SQL step materialises a large raw table so that
/// copying it out of DuckDB to Parquet takes long enough for multiple UI
/// frames to draw while the reload worker runs.
fn large_table_protocol(rows: usize) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("a temp directory");
    let dir = tmp.path().join("large_raw");
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("panels")).unwrap();
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: large_raw\nengine: duckdb\nsteps:\n  - name: build\n    sql: models/build.sql\n    \
         produces:\n      - big_raw\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("models/build.sql"),
        format!(
            "CREATE OR REPLACE TABLE big_raw AS \
             SELECT i, 'group_' || (i % 10) AS grp, \
             'row_payload_padding_' || CAST(i AS VARCHAR) AS label, \
             (i % 1000) * 1.25 AS val \
             FROM range({rows}) t(i);\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("panels/summary.yaml"),
        concat!(
            "title: Raw table summary\n",
            "data:\n",
            "  by_grp: \"SELECT grp, avg(val) AS avg_val FROM big_raw GROUP BY grp\"\n",
            "plot:\n",
            "  - mark: barX\n",
            "    data: { from: by_grp }\n",
            "    x: avg_val\n",
            "    y: grp\n",
        ),
    )
    .unwrap();
    (tmp, dir)
}

/// **A panel edit over a large raw table reloads on a worker without freezing
/// the UI thread**: frames continue to draw the existing tile while the table
/// snapshot is written to Parquet and composed, and the edited panel lands once
/// the worker finishes.
#[test]
fn a_panel_edit_over_a_large_table_reloads_off_the_ui_thread() {
    let (_tmp, dir) = large_table_protocol(500_000);
    run_protocol(&dir);
    let mut win = Window::over(open(&dir));
    assert_eq!(win.panels().tiles.len(), 1);
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 1);

    let updated = "Raw table summary, edited";
    edit(
        &dir.join("panels/summary.yaml"),
        "title: Raw table summary",
        &format!("title: {updated}"),
    );

    // Wait past the folder check cadence until the background reload starts.
    let start_deadline = Instant::now() + Duration::from_secs(30);
    let mut first_frame = Duration::ZERO;
    while !win.app.panel_tiles_reloading()
        && win.panels().tiles[0].title.as_deref() != Some(updated)
    {
        assert!(
            Instant::now() < start_deadline,
            "the panel edit never triggered a reload"
        );
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        win.run(Vec::new());
        first_frame = t.elapsed();
    }

    let reload_started = Instant::now();
    let mut reloading_frames = 0usize;
    let mut longest_frame = first_frame;
    let deadline = Instant::now() + Duration::from_secs(60);
    while win.app.panel_tiles_reloading() {
        assert!(
            Instant::now() < deadline,
            "the background reload never finished"
        );
        assert_eq!(
            win.app.panel_tiles().unwrap().drawn().len(),
            1,
            "existing tiles must remain drawn while reloading"
        );
        reloading_frames += 1;
        std::thread::sleep(Duration::from_millis(5));
        let t = Instant::now();
        win.run(Vec::new());
        longest_frame = longest_frame.max(t.elapsed());
    }
    let reload_total = reload_started.elapsed();
    win.settle();

    assert!(
        reloading_frames >= 1,
        "expected frames to draw while reloading on a worker, saw {reloading_frames}"
    );
    assert!(
        longest_frame < reload_total,
        "longest UI frame ({longest_frame:?}) was not shorter than the reload ({reload_total:?})"
    );
    assert_eq!(win.panels().tiles[0].title.as_deref(), Some(updated));
    assert!(win.panels().tiles[0].outcome.is_ok());
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 1);
}

/// **A run over a large raw table reloads its tiles off the UI thread**: while
/// an unrun Protocol's post-run reload runs on the worker, frames keep drawing
/// the loading state rather than flashing "has not run", and the run log
/// settled when the run finished survives the reload landing.
#[test]
fn a_run_over_a_large_table_reloads_tiles_off_the_ui_thread_and_keeps_the_run_log() {
    let (_tmp, dir) = large_table_protocol(500_000);
    let mut win = Window::over(open(&dir));
    assert!(win.drew("has not run"), "{:?}", win.texts);

    assert!(win.app.run_protocol(&win.ctx), "the run started");
    let run_deadline = Instant::now() + Duration::from_secs(180);
    while win.app.run_outstanding() {
        assert!(Instant::now() < run_deadline, "the run never finished");
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
    assert!(
        win.app.protocol_model().run_log().is_some(),
        "the run settled with a log"
    );

    let reload_started = Instant::now();
    let mut reloading_frames = 0usize;
    let mut saw_loading_title = false;
    let mut longest_frame = Duration::ZERO;
    let reload_deadline = Instant::now() + Duration::from_secs(60);
    while win.app.panel_tiles_reloading() {
        assert!(
            Instant::now() < reload_deadline,
            "the post-run reload never finished"
        );
        reloading_frames += 1;
        if win.drew(brightfield_shell::panel_tiles::LOADING_TITLE) {
            saw_loading_title = true;
        }
        assert!(
            !win.drew("has not run"),
            "unopened tiles flashed 'has not run' while loading: {:?}",
            win.texts
        );
        std::thread::sleep(Duration::from_millis(5));
        let t = Instant::now();
        win.run(Vec::new());
        longest_frame = longest_frame.max(t.elapsed());
    }
    let reload_total = reload_started.elapsed();
    win.settle();

    assert!(
        reloading_frames >= 1,
        "expected frames to draw while the post-run reload ran on a worker"
    );
    assert!(
        saw_loading_title,
        "unopened tiles did not show the loading state while reloading"
    );
    assert!(
        longest_frame < reload_total,
        "longest UI frame ({longest_frame:?}) was not shorter than the reload ({reload_total:?})"
    );
    assert_eq!(win.panels().tiles.len(), 1);
    assert!(win.panels().tiles[0].outcome.is_ok());
    assert_eq!(win.app.panel_tiles().unwrap().drawn().len(), 1);
    assert!(
        win.app.protocol_model().run_log().is_some(),
        "the post-run panel reload wiped the settled run log"
    );
}

/// **Opening a tile while a reload is in flight cancels the reload** so its
/// completion cannot drop the Parquet snapshot the open chart reads; going back
/// to all panels then reloads the pending edit on a worker.
#[test]
fn opening_a_tile_while_a_reload_is_in_flight_cancels_the_reload_and_keeps_the_snapshot() {
    let (_tmp, dir) = large_table_protocol(500_000);
    run_protocol(&dir);
    let mut win = Window::over(open(&dir));
    let snapshot_dir = win.panels().tables_dir().to_path_buf();

    let updated = "Raw table summary, after return";
    edit(
        &dir.join("panels/summary.yaml"),
        "title: Raw table summary",
        &format!("title: {updated}"),
    );

    let start_deadline = Instant::now() + Duration::from_secs(30);
    while !win.app.panel_tiles_reloading() {
        assert!(
            Instant::now() < start_deadline,
            "the panel edit never triggered a reload"
        );
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }

    assert!(win.app.open_panel_with_grid(0), "the tile opens");
    assert!(
        !win.app.panel_tiles_reloading(),
        "opening a tile must cancel the in-flight reload"
    );
    win.settle();
    assert!(
        snapshot_dir.is_dir(),
        "the open tile's snapshot folder was removed"
    );
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert_eq!(grid_drew(&win).0, 10, "the open panel's grid still draws");

    assert!(win.app.back_to_panel_tiles());
    frames_until(
        &mut win,
        "the tiles never reloaded after returning from the open tile",
        &|w| !w.app.panel_tiles_reloading(),
    );
    win.settle();
    assert_eq!(win.panels().tiles[0].title.as_deref(), Some(updated));
}

/// **Starting a run while a panel reload is in flight waits off the UI thread
/// for the cancelled reload to release the database**, so `arc run` does not
/// hit a POSIX lock conflict on its SQL step.
#[test]
fn starting_a_run_while_a_panel_reload_is_in_flight_succeeds_without_a_lock_conflict() {
    let (_tmp, dir) = large_table_protocol(500_000);
    run_protocol(&dir);
    let mut win = Window::over(open(&dir));
    let first_run = win.panels().run_id.clone();

    // Change the SQL step so the run actually executes and opens the DB for writing.
    edit(&dir.join("models/build.sql"), "1.25 AS val", "1.50 AS val");
    // Trigger a panel reload over the 500k-row table.
    edit(
        &dir.join("panels/summary.yaml"),
        "title: Raw table summary",
        "title: Raw table summary, rerun",
    );
    let start_deadline = Instant::now() + Duration::from_secs(30);
    while !win.app.panel_tiles_reloading() {
        assert!(
            Instant::now() < start_deadline,
            "the panel edit never triggered a reload"
        );
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }

    // Start Run immediately while the reload worker is reading the database.
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run started");
    let deadline = Instant::now() + Duration::from_secs(180);
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(
            Instant::now() < deadline,
            "the run and reload never finished"
        );
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
    win.settle();

    assert!(
        win.app.notifications().is_empty(),
        "starting a run during a reload raised an error banner: {:?}",
        win.app
            .notifications()
            .iter()
            .map(|n| (&n.title, &n.body))
            .collect::<Vec<_>>()
    );
    assert_ne!(win.panels().run_id, first_run);
    assert!(win.panels().tiles[0].outcome.is_ok());
}

/// **Cancelling a post-run reload by opening a tile preserves the settled run
/// log when returning to the panel tiles**: `refresh_agent_protocol` carries
/// the settled log over when the refreshed model still reads the same run id.
#[test]
fn cancelling_a_post_run_reload_by_opening_a_tile_preserves_the_run_log_on_back() {
    let (_tmp, dir) = large_table_protocol(500_000);
    run_protocol(&dir);
    let mut win = Window::over(open(&dir));
    let first_run = win.panels().run_id.clone();

    edit(&dir.join("models/build.sql"), "1.25 AS val", "1.75 AS val");
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run started");
    let run_deadline = Instant::now() + Duration::from_secs(180);
    while win.app.run_outstanding() {
        assert!(Instant::now() < run_deadline, "the run never finished");
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
    assert!(
        win.app.panel_tiles_reloading(),
        "expected the post-run reload to be running on a worker"
    );
    assert!(
        win.app.protocol_model().run_log().is_some(),
        "the run settled with a log"
    );

    // Opening a tile cancels the post-run reload before the new run_id lands on tiles.
    assert!(win.app.open_panel_with_grid(0), "the tile opens");
    assert!(!win.app.panel_tiles_reloading());
    win.settle();

    // Returning starts a normal reload whose run_id now advances; the settled run log stays.
    assert!(win.app.back_to_panel_tiles());
    frames_until(
        &mut win,
        "the tiles never reloaded after returning from the open tile",
        &|w| !w.app.panel_tiles_reloading(),
    );
    win.settle();

    assert_ne!(win.panels().run_id, first_run);
    assert!(win.panels().tiles[0].outcome.is_ok());
    assert!(
        win.app.protocol_model().run_log().is_some(),
        "the reload after returning from an open tile wiped the settled run log"
    );
}

/// **Opening a panel tile with worker mode enabled loads off the UI thread,
/// and returning without changes skips a redundant gallery reload; saving the
/// open panel still triggers a reload on return.**
#[test]
fn opening_a_panel_tile_on_a_worker_loads_async_and_unchanged_return_skips_reload() {
    let (_tmp, dir) = large_table_protocol(200_000);
    run_protocol(&dir);
    let mut win = Window::over(open(&dir));
    win.settle();

    // Measure synchronous tile open on the same fixture so the worker check
    // below asserts against an independent blocking baseline rather than a
    // sub-interval of its own wall clock.
    let sync_start = Instant::now();
    assert!(win.app.open_panel_with_grid(0));
    let sync_elapsed = sync_start.elapsed();
    assert!(win.app.back_to_panel_tiles());
    win.settle();

    win.app.set_opening_protocols_on_a_worker(true);
    let began = Instant::now();
    assert!(
        win.app.open_panel_with_grid(0),
        "opening tile 0 must start on the worker"
    );
    let trigger_elapsed = began.elapsed();
    assert!(
        win.app.panel_tile_opening(),
        "tile 0 must be loading asynchronously while worker mode is enabled"
    );
    assert_eq!(
        win.app.panel_tiles().unwrap().selected(),
        None,
        "tile 0 is not selected until the worker finishes loading it"
    );

    let mut frames_while_loading = 0usize;
    let mut longest_loading_frame = trigger_elapsed;
    let deadline = Instant::now() + Duration::from_secs(60);
    while win.app.panel_tile_opening() {
        assert!(Instant::now() < deadline, "panel tile worker never landed");
        std::thread::sleep(Duration::from_millis(2));
        let frame_start = Instant::now();
        win.run(Vec::new());
        let elapsed = frame_start.elapsed();
        // Exclude the landing frame, which runs `finish_open_panel_tile` and
        // paints the newly opened 200k-row chart + grid for the first time
        // (work `sync_elapsed` above does not include).
        if win.app.panel_tile_opening() {
            longest_loading_frame = longest_loading_frame.max(elapsed);
        }
        frames_while_loading += 1;
    }
    assert!(
        frames_while_loading >= 2,
        "multiple frames must pump while the 200k-row tile loads on the worker (got {frames_while_loading})"
    );
    assert!(
        longest_loading_frame < sync_elapsed,
        "longest worker-loading frame ({longest_loading_frame:?}) must stay below synchronous tile open ({sync_elapsed:?})"
    );
    assert_eq!(
        win.app.panel_tiles().unwrap().selected(),
        Some(0),
        "tile 0 must be selected once its worker lands"
    );
    assert!(
        win.app.chart_doc().is_live(),
        "landed panel tile must carry a live dashboard"
    );
    win.settle();

    // Returning without modifying files, runs, or mode must skip re-exporting
    // and recomposing the gallery.
    assert!(win.app.back_to_panel_tiles());
    assert_eq!(win.app.panel_tiles().unwrap().selected(), None);
    assert!(
        !win.app.panel_tiles_reloading(),
        "returning to an unchanged gallery must skip a redundant background reload"
    );
    win.settle();

    // Opening again, editing and saving the panel file must mark the gallery
    // stale so returning triggers a background reload that reflects the save.
    assert!(win.app.open_panel_with_grid(0));
    frames_until(&mut win, "second panel tile open never landed", &|w| {
        !w.app.panel_tile_opening() && w.app.panel_tiles().unwrap().selected() == Some(0)
    });
    win.settle();
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("Saved panel x label".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    let ctx = win.ctx.clone();
    win.app
        .save_protocol(&ctx)
        .expect("open panel saves")
        .expect("panel file writes cleanly");

    assert!(win.app.back_to_panel_tiles());
    assert!(
        win.app.panel_tiles_reloading(),
        "returning after saving an open panel must reload the gallery"
    );
    frames_until(
        &mut win,
        "saved panel gallery reload never finished",
        &|w| !w.app.panel_tiles_reloading(),
    );
}

/// With the graph over the tiles, the first `Escape` lets go of the choice it
/// is drawn round, and the next goes back to the tiles.
#[test]
fn escape_lets_go_of_the_graphs_choice_before_it_goes_back_to_the_tiles() {
    use brightfield_shell::window::CanvasHolds;
    let ran = ran_fixture(CO2);
    let mut win = Window::over(open(&ran.dir));
    win.settle();
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }
    let rows = win.app.spine_rows();
    let chip = rows.first().and_then(|head| head.chip);
    win.click(chip.expect("the graph chip").rect.center());
    win.settle();
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
    let model = win.app.protocol_model_mut();
    let node = model.layout().positions.keys().next().cloned();
    model.select_id(node.expect("a node is drawn"));
    win.settle();

    win.key(egui::Key::Escape);
    assert!(!win.app.protocol_model().has_choice());
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
    win.key(egui::Key::Escape);
    assert_ne!(win.app.canvas_holds(), &CanvasHolds::Graph);
}

/// A panel opened from its tile stays open under the graph, and `Escape` does
/// not reach it while the graph has a choice to let go of.
#[test]
fn escape_over_the_graph_of_an_open_tile_lets_go_of_the_choice_first() {
    use brightfield_shell::window::CanvasHolds;
    let ran = ran_fixture(CO2);
    // The chart's rows answer a selection, so the panel can hold one.
    let path = ran.dir.join(CHANGE);
    let source = "from: co2_per_capita_change";
    edit(&path, source, &format!("{source}, filterBy: $sel"));
    let text = std::fs::read_to_string(&path).unwrap();
    let params = "params:\n  sel: { select: crossfilter }\n";
    std::fs::write(&path, format!("{params}{text}")).unwrap();
    let mut win = Window::over(open(&ran.dir));
    win.settle();
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }
    assert!(win.app.open_panel_with_grid(0));
    frames_until(&mut win, "the panel tile never opened", &|w| {
        !w.app.panel_tile_opening() && w.app.panel_tiles().unwrap().selected() == Some(0)
    });
    win.settle();
    // A selection on the panel is out of sight under the graph, so it does not
    // hold the key there.
    let doc = win.app.chart_doc_mut();
    assert!(doc.toggle_explorer_value("country", Some("China".to_owned())));
    win.settle();
    assert!(win.app.chart_doc().selection_active());
    let rows = win.app.spine_rows();
    let chip = rows.first().and_then(|head| head.chip);
    win.click(chip.expect("the graph chip").rect.center());
    win.settle();
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
    let model = win.app.protocol_model_mut();
    let node = model.layout().positions.keys().next().cloned();
    model.select_id(node.expect("a node is drawn"));
    win.settle();

    win.key(egui::Key::Escape);
    assert!(!win.app.protocol_model().has_choice());
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
    win.key(egui::Key::Escape);
    assert_ne!(win.app.canvas_holds(), &CanvasHolds::Graph);
    assert_eq!(win.app.panel_tiles().unwrap().selected(), Some(0));
    assert!(win.app.chart_doc().selection_active());
}

/// **Switching the canvas off the gallery while a panel tile is opening on a
/// worker cancels the pending open** so a late worker result never pulls the
/// user back off the Graph.
#[test]
fn switching_to_graph_while_panel_tile_opens_drops_the_pending_open() {
    let (_tmp, dir) = large_table_protocol(500_000);
    run_protocol(&dir);
    let mut win = Window::over(open(&dir));
    win.app.set_opening_protocols_on_a_worker(true);
    win.settle();
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }
    let graph_chip_center = |w: &Window| {
        w.app
            .spine_rows()
            .first()
            .and_then(|head| head.chip)
            .expect("the spine head draws the graph chip")
            .rect
            .center()
    };

    assert!(win.app.open_panel_with_grid(0));
    assert!(
        win.app.panel_tile_opening(),
        "fixture check: tile 0 must still be loading when switching to Graph"
    );

    // Click the graph chip on the very next frame while the worker is still
    // loading tile 0, then pump frames past worker completion.
    win.click(graph_chip_center(&win));
    for _ in 0..8 {
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !win.app.panel_tile_opening(),
        "switching to Graph must drop the pending panel tile open"
    );
    assert_eq!(
        win.app.panel_tiles().unwrap().selected(),
        None,
        "cancelled tile open must not select the tile"
    );
    assert!(
        matches!(
            win.app.canvas_holds(),
            brightfield_shell::window::CanvasHolds::Graph
        ),
        "late tile open must not pull the canvas off Graph"
    );

    // Return to the gallery first, then verify that if a run-only gallery
    // reload (whose folder mark `reload_due` already recorded) is cancelled by
    // a tile open that is subsequently dropped on Graph switch, returning to
    // the gallery restarts the stale reload rather than leaving the old run
    // drawn.
    win.click(graph_chip_center(&win));
    assert!(
        matches!(
            win.app.canvas_holds(),
            brightfield_shell::window::CanvasHolds::Chart
        ),
        "clicking the graph chip again must return to the panel gallery"
    );
    let first_run = win.panels().run_id.clone();
    // Run the Protocol outside the window without editing a panel file so the
    // run-records folder moves (`reload_due` updates `self.mark` before
    // starting the reload).
    run_protocol(&dir);
    let start_deadline = Instant::now() + Duration::from_secs(30);
    while !win.app.panel_tiles_reloading() {
        assert!(
            Instant::now() < start_deadline,
            "the external run never triggered a reload"
        );
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
    // Start a tile open (cancelling the reload) then switch to Graph to drop it.
    assert!(win.app.open_panel_with_grid(0));
    assert!(!win.app.panel_tiles_reloading());
    win.click(graph_chip_center(&win));
    assert!(!win.app.panel_tile_opening());
    assert!(matches!(
        win.app.canvas_holds(),
        brightfield_shell::window::CanvasHolds::Graph
    ));
    // Return to the gallery: `reload_due` must see `stale` and restart the
    // reload even though `self.mark` already holds the new run listing.
    win.click(graph_chip_center(&win));
    frames_until(
        &mut win,
        "stale gallery reload never finished after returning from Graph",
        &|w| !w.app.panel_tiles_reloading() && w.panels().run_id != first_run,
    );
}

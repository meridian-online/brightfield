//! The small helpers that many test files carried a copy of: the runner, the
//! committed housing sample, pointer and key events, a spec composed or
//! refused, and the text a frame drew. A function is here when its copies
//! were the same but for comments and layout; a helper that behaves
//! differently from one of these stays in its own file under its own name.
//!
//! No suite uses every function, so the file allows dead code.

#![allow(dead_code)]

use std::path::PathBuf;

use brightfield_shell::pipeline::{compose_spec_str, Composed};
use brightfield_shell::run::Runner;
use brightfield_shell::window::MeridianApp;
use brightfield_workbench::arrangement::LEDGER_RAIL;

/// arc, as the `brightfield-shell` binary cargo built for the suite.
pub fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// The committed California Housing sample.
pub fn housing() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv")
}

/// A file in the repository's `examples/` folder.
pub fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
}

/// Where a test writes the capture named `name`, in cargo's folder for the
/// crate's test output.
pub fn capture_path(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).ok();
    dir.join(format!("{name}.capture.png"))
}

/// The window most tests draw: 1280 by 820 points.
pub fn screen() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0))
}

/// The primary button going down or up at `at`, with no modifier held.
pub fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The pointer moved to `pos`, then the primary button down and up there.
pub fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(pos)];
    for pressed in [true, false] {
        events.push(button(pos, pressed));
    }
    events
}

/// A key going down with `modifiers` held.
pub fn press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// A key going down with no modifier held.
pub fn key_down(key: egui::Key) -> egui::Event {
    press(key, egui::Modifiers::NONE)
}

/// The command modifier alone.
pub fn command() -> egui::Modifiers {
    egui::Modifiers {
        command: true,
        ..Default::default()
    }
}

/// A tab of the console, by the place its strip names it at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleTab {
    RunLog,
    Problems,
    Versions,
    Editor,
    Tests,
}

impl ConsoleTab {
    /// Where the console's strip names this tab, counted from its leading end.
    pub const fn index(self) -> usize {
        match self {
            Self::RunLog => 0,
            Self::Problems => 1,
            Self::Versions => 2,
            Self::Editor => 3,
            Self::Tests => 4,
        }
    }
}

/// Open the console where it is put away: by its key, as a keyboard brings
/// it, or, while a field holds the keyboard and the key is the field's, by a
/// click on the status band's run status.
///
/// A console put away draws nothing, so no click on it opens it. `app` reads
/// the window's app and `run` draws one frame with the events given, since
/// each test file drives its own window.
pub fn open_console<W>(
    win: &mut W,
    app: impl Fn(&W) -> &MeridianApp,
    mut run: impl FnMut(&mut W, Vec<egui::Event>),
) {
    if !app(win).rail_is_collapsed(LEDGER_RAIL) {
        return;
    }
    run(win, vec![press(egui::Key::J, command())]);
    run(win, Vec::new());
    run(win, Vec::new());
    if app(win).rail_is_collapsed(LEDGER_RAIL) {
        let at = app(win)
            .rail()
            .rects
            .iter()
            .find(|(id, _)| *id == brightfield_shell::window::RUN_STATUS_ID)
            .map(|(_, rect)| rect.center())
            .expect("the console's key did not open it, and the status band drew no run status");
        run(win, vec![egui::Event::PointerMoved(at)]);
        run(win, vec![button(at, true), button(at, false)]);
        run(win, Vec::new());
        run(win, Vec::new());
    }
    assert!(
        !app(win).rail_is_collapsed(LEDGER_RAIL),
        "neither the console's key nor the status band's run status opened it"
    );
}

/// Put the console on `tab`: opened first where it is put away
/// ([`open_console`]), then by a click on the tab's name on its strip.
pub fn open_console_tab<W>(
    win: &mut W,
    tab: ConsoleTab,
    app: impl Fn(&W) -> &MeridianApp,
    mut run: impl FnMut(&mut W, Vec<egui::Event>),
) {
    open_console(win, &app, &mut run);
    let at = app(win)
        .rail_name_rect(LEDGER_RAIL, tab.index())
        .unwrap_or_else(|| panic!("the console's strip drew no name for {tab:?}"))
        .center();
    run(win, vec![egui::Event::PointerMoved(at)]);
    run(win, vec![button(at, true), button(at, false)]);
    run(win, Vec::new());
    run(win, Vec::new());
}

/// `source` composed, or a panic that prints it with the refusal.
pub fn compose(source: &str) -> Composed {
    compose_spec_str(source, None)
        .unwrap_or_else(|e| panic!("the spec must compose: {e}\n{source}"))
}

/// What composing said, a line per diagnostic.
pub fn said(composed: &Composed) -> Vec<String> {
    composed.diagnostics.lines()
}

/// What composing said about the attribute a spec writes as `key`.
pub fn about(composed: &Composed, key: &str) -> Vec<String> {
    composed
        .diagnostics
        .diagnostics
        .iter()
        .filter(|d| d.wire_name == key)
        .map(ToString::to_string)
        .collect()
}

/// The colour words of the scene, in draw order.
pub fn painted(composed: &Composed) -> Vec<u32> {
    composed.scene.encoding().draw_data.to_vec()
}

/// Each run of text under `shape`, with where it was drawn.
pub fn collect_text(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
    match shape {
        egui::Shape::Text(text) => out.push((text.pos, text.galley.text().to_owned())),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// True when two lengths agree to a hundredth of a point.
pub fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// The plot `column`'s tile is on the page. A generated dashboard keeps a plot
/// for each of [`ChartDoc::tile_columns`], in that order, whether the window
/// composed it or not, so a scale written onto a tile the window does not draw
/// still lands in the chart's text.
///
/// [`ChartDoc::tile_columns`]: brightfield_shell::app::ChartDoc::tile_columns
pub fn tile_plot(doc: &brightfield_shell::app::ChartDoc, column: &str) -> usize {
    doc.tile_columns()
        .iter()
        .position(|c| c.column == column)
        .unwrap_or_else(|| panic!("the page has no tile for {column:?}"))
}

/// The `xScale` `column`'s tile carries in the spec the page was loaded from,
/// or linear, the scale a plot is drawn on when its node leaves the key out.
pub fn tile_x_scale(
    doc: &brightfield_shell::app::ChartDoc,
    column: &str,
) -> brightfield_spec::layout::ScaleType {
    use brightfield_spec::ast::SpecValue;
    use brightfield_spec::layout::ScaleType;
    let path = &doc.composed.plots[tile_plot(doc, column)].path;
    let spec = doc.live_spec().expect("a live page");
    let plot = brightfield_spec::edit::plot_at_path(spec, path)
        .unwrap_or_else(|| panic!("no plot node at {path} for {column:?}"));
    match plot.attributes.get("xScale") {
        None => ScaleType::Linear,
        Some(SpecValue::String(name)) => ScaleType::from_wire(name)
            .unwrap_or_else(|| panic!("{column:?}'s tile names an unknown scale {name:?}")),
        Some(other) => panic!("{column:?}'s tile carries a scale that is not a word: {other:?}"),
    }
}

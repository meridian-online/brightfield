//! **The mark's size and opacity are set on its shelf entry**: `Tab` turns the
//! mark's list to its settings, a row reads auto until it is set and carries a
//! dot once it is, `⌫` puts it back, and Save and reopen keep what was set.
//!
//! The rows and the edits are read off small specs. The keys, the page drawn and
//! the file are read off a headless window over a copy of the housing sample,
//! whose hero is a ghost of dots with the highlighted dots over it.

use std::path::PathBuf;

use crate::support::harness::{button, key_down};
use brightfield_protocol::layout::Flow;
use brightfield_render::mark::DOT_RADIUS;
use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::shelf::{
    foot_sentence, opacity_number, size_number, ChannelSettings, ColumnList, ListTab, SettingRow,
    ShelfChannels, OPACITY_ROW, SIZE_ROW,
};
use brightfield_shell::shelf_edit::{number_value, put_mark_setting, SettingWrite};
use brightfield_shell::startup::default_layout;
use brightfield_shell::text_ink;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Component, Mark, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::edit::{plot_at_path, ChartEdit};
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

const HOUSING_FILE: &str = "california_housing_sample.csv";

// ---------------------------------------------------------------------------
// The rows and the edits, off a spec.
// ---------------------------------------------------------------------------

/// A one-mark plot whose mark is `kind` with `options` written on it.
fn one_mark(kind: &str, options: &str) -> Spec {
    let source = format!(
        "params:\n  p: 0.5\ndata:\n  t:\n    - {{ a: 1 }}\nplot:\n  - mark: {kind}\n    data: {{ from: t }}\n    x: a\n    y: a\n{options}"
    );
    parse_spec(&source, Format::Yaml).expect("parses").spec
}

fn rows_of(spec: &Spec, layer: usize) -> Vec<SettingRow> {
    let plot = plot_at_path(spec, "root").expect("the root plot");
    let channels = ShelfChannels::of_plot(plot).expect("a mark");
    ChannelSettings::of_plot(spec, plot, "root", &channels)
        .with_mark_layer(plot, layer, &brightfield_render::scale::ScaleSet::new())
        .rows(ShelfChannel::Mark)
        .to_vec()
}

fn row(spec: &Spec, name: &str) -> SettingRow {
    rows_of(spec, 0)
        .into_iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no {name} row"))
}

fn marks(spec: &Spec, path: &str) -> Vec<Mark> {
    plot_at_path(spec, path)
        .expect("a plot")
        .items
        .iter()
        .filter_map(|item| match item {
            Component::Mark(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

fn options(spec: &Spec, path: &str, key: &str) -> Vec<Option<SpecValue>> {
    marks(spec, path)
        .iter()
        .map(|m| match m.options.get(key) {
            Some(ValueOrParamRef::Value(v)) => Some(v.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_mark_that_sets_nothing_reads_auto_and_a_written_default_does_too() {
    for spec in [
        one_mark("dot", ""),
        one_mark("dot", "    r: 4\n    opacity: 1\n"),
    ] {
        let size = row(&spec, SIZE_ROW);
        assert_eq!((size.value.as_str(), size.set), ("4", false));
        let opacity = row(&spec, OPACITY_ROW);
        assert_eq!((opacity.value.as_str(), opacity.set), ("1", false));
        assert!(size.takes_field() && opacity.takes_field());
    }
    // The foot names the radius the renderer draws at.
    assert!(foot_sentence(&row(&one_mark("dot", ""), SIZE_ROW))
        .ends_with(&format!("auto draws at {DOT_RADIUS}.")));
}

#[test]
fn a_written_size_and_opacity_read_set() {
    let spec = one_mark("dot", "    r: 2.5\n    opacity: '0.3'\n");
    let size = row(&spec, SIZE_ROW);
    assert_eq!((size.value.as_str(), size.set), ("2.5", true));
    let opacity = row(&spec, OPACITY_ROW);
    assert_eq!((opacity.value.as_str(), opacity.set), ("0.3", true));
    assert!(!size.warns() && !opacity.warns());
}

/// Size is a dot's radius alone; opacity is drawn by every mark.
#[test]
fn size_is_muted_with_its_reason_off_a_dot_and_opacity_is_not() {
    let spec = one_mark("lineY", "");
    let size = row(&spec, SIZE_ROW);
    assert_eq!(size.reason.as_deref(), Some("Size applies only to dots"));
    assert!(!size.set && !size.takes_field() && !size.warns());
    assert!(row(&spec, OPACITY_ROW).takes_field());

    let written = one_mark("lineY", "    r: 9\n");
    assert!(
        row(&written, SIZE_ROW).warns(),
        "a size no line draws warns"
    );
}

#[test]
fn a_size_or_opacity_bound_to_a_column_or_a_param_is_left_as_written() {
    let spec = one_mark("dot", "    r: a\n    opacity: $p\n");
    for (name, reads) in [(SIZE_ROW, "a"), (OPACITY_ROW, "$p")] {
        let row = row(&spec, name);
        assert_eq!((row.value.as_str(), row.set), (reads, true), "{name}");
        assert!(!row.takes_field(), "{name} takes no value over the file's");
        assert!(!row.warns(), "{name} draws what the file asks");
    }
}

#[test]
fn a_number_the_chart_cannot_draw_warns_and_says_what_is_drawn() {
    let spec = one_mark("dot", "    r: 0\n    opacity: 1.5\n");
    let size = row(&spec, SIZE_ROW);
    assert!(size.warns());
    assert!(foot_sentence(&size).contains("so the chart draws no dots."));
    let opacity = row(&spec, OPACITY_ROW);
    assert!(opacity.warns());
    assert!(foot_sentence(&opacity).contains("so the chart draws 1."));
}

#[test]
fn the_fields_refuse_what_no_dot_is_drawn_at() {
    for good in ["0.5", " 12 ", "100"] {
        assert!(size_number(good).is_ok(), "{good}");
    }
    for bad in ["", "0", "-1", "101", "big", "NaN", "inf"] {
        assert!(size_number(bad).is_err(), "{bad}");
    }
    for good in ["0", "0.25", "1"] {
        assert!(opacity_number(good).is_ok(), "{good}");
    }
    for bad in ["", "-0.1", "1.1", "50%", "NaN"] {
        assert!(opacity_number(bad).is_err(), "{bad}");
    }
    assert_eq!(
        size_number("0").unwrap_err(),
        "Enter a number above 0 and up to 100; \"0\" is not one."
    );
}

/// A chart of two tables has two layers: a row reads and writes the open one's
/// marks, and a layer's ghost goes with the marks over it.
#[test]
fn a_layers_ghost_and_highlight_take_the_value_and_another_layer_does_not() {
    let mut spec = parse_spec(
        "params:\n  brush: { select: crossfilter }\ndata:\n  t:\n    - { a: 1 }\n  u:\n    - { a: 1 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: a\n  - mark: dot\n    data: { from: t, filterBy: $brush }\n    x: a\n    y: a\n  - mark: dot\n    data: { from: u }\n    x: a\n    y: a\n",
        Format::Yaml,
    )
    .expect("parses")
    .spec;
    let root = ComponentPath("root".to_string());
    let four = number_value(DOT_RADIUS);
    let put = |spec: &mut Spec, layer, write| {
        put_mark_setting(spec, &root, layer, "r", &four, &write).expect("written")
    };
    let value = |n: i64| Some(SpecValue::Integer(n));

    let edits = put(&mut spec, 0, SettingWrite::Value(SpecValue::Integer(7)));
    assert_eq!(edits.len(), 2);
    assert!(matches!(
        edits[0],
        ChartEdit::SetMarkOption {
            mark_ordinal: 0,
            ..
        }
    ));
    put(&mut spec, 1, SettingWrite::Value(SpecValue::Integer(9)));
    assert_eq!(options(&spec, "root", "r"), [value(7), value(7), value(9)]);
    assert_eq!(rows_of(&spec, 0)[0].value, "7");
    assert_eq!(rows_of(&spec, 1)[0].value, "9");

    // The default is the option taken out, as `⌫` takes it.
    put(&mut spec, 0, SettingWrite::Value(four.clone()));
    assert_eq!(options(&spec, "root", "r"), [None, None, value(9)]);
    put(&mut spec, 1, SettingWrite::Auto);
    assert_eq!(options(&spec, "root", "r"), [None, None, None]);
    assert!(put(&mut spec, 1, SettingWrite::Auto).is_empty());
}

/// The row reads one of the marks the cell stands for; a binding on another of
/// them outlives a value set and one taken out.
#[test]
fn a_binding_on_a_mark_the_row_does_not_read_is_never_overwritten() {
    let mut spec = one_mark(
        "dot",
        "    r: a\n  - mark: dot\n    data: { from: t, filterBy: $sel }\n    x: a\n    y: a\n    r: 3\n",
    );
    assert_eq!(row(&spec, SIZE_ROW).value, "3");
    let root = ComponentPath("root".to_string());
    let four = number_value(DOT_RADIUS);
    let bound = Some(SpecValue::String("a".to_string()));
    for (write, highlighted) in [
        (
            SettingWrite::Value(SpecValue::Integer(6)),
            Some(SpecValue::Integer(6)),
        ),
        (SettingWrite::Auto, None),
    ] {
        let edits = put_mark_setting(&mut spec, &root, 0, "r", &four, &write).expect("written");
        assert_eq!(edits.len(), 1);
        assert_eq!(options(&spec, "root", "r"), [bound.clone(), highlighted]);
    }
}

// ---------------------------------------------------------------------------
// The window.
// ---------------------------------------------------------------------------

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bf-shelf-mark-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    /// The text the frame before drew.
    texts: Vec<text_ink::DrawnText>,
    root: TempDir,
}

impl Window {
    fn housing(name: &str) -> Self {
        let root = TempDir::new(name);
        let data = root.0.join(HOUSING_FILE);
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data")
                .join(HOUSING_FILE),
            &data,
        )
        .expect("the housing fixture copies");
        let boot = Boot::data_file(data.to_str().expect("utf-8 path")).expect("the sample opens");
        Self::around(boot, root)
    }

    fn around(boot: Boot, root: TempDir) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            texts: Vec::new(),
            root,
        };
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        assert!(win.app.focus_pane(PaneKey::new(CHART)));
        win.settle();
        win
    }

    /// Close this window and open the Protocol it saved, into a new one.
    fn reopen(self) -> Self {
        let Self { app, root, .. } = self;
        drop(app);
        let manifest = root.0.join("arcform.yaml");
        let boot = Boot::open(manifest.to_str().expect("utf-8 path"), Flow::Vertical, None)
            .unwrap_or_else(|e| panic!("reopen: {e}"));
        Self::around(boot, root)
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut texts = Vec::new();
        let _ = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
            texts = text_ink::frame_text(ui.ctx());
        });
        self.texts = texts;
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn letter(&mut self, key: egui::Key, text: &str) {
        self.run(vec![key_down(key), egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_down(key)]);
        self.run(Vec::new());
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.settle();
        self.run(vec![button(at, true)]);
        self.run(vec![button(at, false)]);
        self.settle();
    }

    fn list(&self) -> &ColumnList {
        self.app
            .protocol_model()
            .column_list()
            .expect("a list is open")
    }

    /// `e` `m` `Tab`: the mark's list on its settings.
    fn open_mark_settings(&mut self) {
        self.letter(egui::Key::E, "e");
        self.letter(egui::Key::M, "m");
        self.press(egui::Key::Tab);
        assert_eq!(self.list().channel(), ShelfChannel::Mark);
        assert_eq!(self.list().tab(), ListTab::Settings);
    }

    /// `/`, the row's name, `Enter`.
    fn find(&mut self, name: &str) {
        self.letter(egui::Key::Slash, "/");
        self.text(name);
        self.press(egui::Key::Enter);
        assert_eq!(self.list().setting_cursor().map(|r| r.name), Some(name));
    }

    /// Put the value typed into the row under the cursor.
    fn keep(&mut self, value: &str) {
        self.press(egui::Key::Enter);
        self.text(value);
        self.press(egui::Key::Enter);
        assert!(self.list().field().is_none(), "keeping closed the field");
    }

    /// Leave the shelf and save from the palette.
    fn save(&mut self) {
        for _ in 0..5 {
            if self.app.protocol_model().column_list().is_none() && !self.app.shelf_holds_keys() {
                break;
            }
            self.press(egui::Key::Escape);
        }
        self.press(egui::Key::Space);
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.settle();
        self.text("save-protocol");
        self.press(egui::Key::Enter);
        assert_eq!(self.app.open_overlay(), None, "the palette ran the save");
        self.settle();
    }

    /// The row as the open list reads it.
    fn reads(&self, name: &str) -> (String, bool) {
        let row = self
            .list()
            .settings()
            .iter()
            .find(|r| r.name == name)
            .expect("the row");
        (row.value.clone(), row.set)
    }

    /// What each of the hero's dots holds under `key`.
    fn hero(&self, key: &str) -> Vec<Option<SpecValue>> {
        let doc = self.app.chart_doc();
        let spec = doc.live_spec().expect("a live spec");
        options(spec, &doc.composed.plots[0].path, key)
            .into_iter()
            .zip(marks(spec, &doc.composed.plots[0].path))
            .filter(|(_, m)| m.kind.wire_name() == "dot")
            .map(|(v, _)| v)
            .collect()
    }
}

/// The two rows are listed at once and found by name; a typed value previews and
/// is kept on the ghost and the highlighted dots, `u` takes it back, and `⌫`
/// puts it back to auto.
#[test]
fn a_size_typed_on_the_marks_settings_is_previewed_kept_undone_and_reset() {
    let mut win = Window::housing("size");
    let none = vec![None; win.hero("r").len()];
    assert_eq!(none.len(), 2, "the hero is a ghost and its highlight");
    win.open_mark_settings();
    let names: Vec<_> = win.list().settings().iter().map(|r| r.name).collect();
    assert_eq!(names, [SIZE_ROW, OPACITY_ROW]);
    assert_eq!(win.reads(SIZE_ROW), ("4".to_string(), false));

    win.find(SIZE_ROW);
    win.press(egui::Key::Enter);
    win.text("8");
    assert!(
        win.app.chart_doc().shelf_preview().is_some(),
        "a typed size is previewed"
    );
    let cell = win.app.shelf_drawn().expect("the band").cells[ShelfChannel::Mark.index()];
    let words: Vec<_> = win
        .texts
        .iter()
        .filter(|t| cell.contains_rect(t.visible))
        .map(|t| t.text.as_str())
        .collect();
    assert!(
        words.contains(&"dot"),
        "the cell keeps its mark's name under a typed size: {words:?}"
    );
    win.press(egui::Key::Escape);
    assert_eq!(win.hero("r"), none, "dropping the field kept nothing");

    let eight = vec![Some(SpecValue::Integer(8)); 2];
    win.keep("8");
    assert_eq!(win.hero("r"), eight);
    assert_eq!(win.reads(SIZE_ROW), ("8".to_string(), true));

    win.letter(egui::Key::U, "u");
    assert_eq!(win.hero("r"), none, "u takes the size back");
    assert_eq!(win.reads(SIZE_ROW), ("4".to_string(), false));

    win.keep("8");
    assert_eq!(win.hero("r"), eight);
    win.press(egui::Key::Backspace);
    assert_eq!(win.hero("r"), none, "⌫ takes the option out");
    assert_eq!(win.reads(SIZE_ROW), ("4".to_string(), false));
}

/// A value the row refuses keeps the field open and says why; a click on the dot
/// of a set row puts it back.
#[test]
fn an_opacity_out_of_range_is_refused_and_a_click_on_the_dot_resets_one_kept() {
    let mut win = Window::housing("opacity");
    win.open_mark_settings();
    win.find(OPACITY_ROW);
    win.press(egui::Key::Enter);
    win.text("2");
    win.press(egui::Key::Enter);
    let refusal = win.list().field().and_then(|f| f.refusal.clone());
    assert_eq!(
        refusal.as_deref(),
        Some("Enter a number from 0 to 1; \"2\" is not one.")
    );
    win.press(egui::Key::Escape);
    win.keep("0.5");
    assert_eq!(win.hero("opacity"), vec![Some(SpecValue::Float(0.5)); 2]);

    let dot = win
        .app
        .shelf_card_drawn()
        .expect("the list hangs from the cell")
        .list
        .settings
        .iter()
        .find(|r| r.name == OPACITY_ROW)
        .expect("the opacity row drew")
        .marker;
    win.click(dot.center());
    assert_eq!(win.hero("opacity"), vec![None; 2]);
}

#[test]
fn size_and_opacity_are_kept_across_save_and_reopen() {
    let mut win = Window::housing("save");
    win.open_mark_settings();
    win.find(SIZE_ROW);
    win.keep("2.5");
    win.press(egui::Key::Escape);
    win.find(OPACITY_ROW);
    win.keep("0.4");
    win.save();
    assert!(!win.app.chart_doc().has_unsaved_edit(), "Save wrote them");

    let mut win = win.reopen();
    assert_eq!(win.hero("r"), vec![Some(SpecValue::Float(2.5)); 2]);
    assert_eq!(win.hero("opacity"), vec![Some(SpecValue::Float(0.4)); 2]);
    win.open_mark_settings();
    assert_eq!(win.reads(SIZE_ROW), ("2.5".to_string(), true));
    assert_eq!(win.reads(OPACITY_ROW), ("0.4".to_string(), true));
}

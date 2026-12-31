//! **A column's row in the Outline puts the column on a channel of the hero's
//! shelf: by `z` and the channel's letter, or by a chip on the row.**
//!
//! The band's own route is `e`, a channel's letter, a column in the list the
//! Outline draws for it, and `Enter`. This is the other route, from where the
//! column is listed: with a column's row under the Outline's cursor and the
//! Outline holding the keys, `z c` keeps the column on the hero's colour; under
//! the pointer the row trades its type for three chips, x, y and c, the pointer
//! on a chip draws the hero with the column on that channel as a preview, and a
//! click keeps it.
//!
//! Every assertion reads what a frame drew or what the window holds after it:
//! the hero's composition, the band's cells, the Outline's rows and chips, the
//! spec the page is drawn from and the window title.

use crate::support::agent_protocol;

use crate::support::harness::{button, key_down};
use brightfield_keys::{registry, VerbStatus};
use brightfield_protocol::graph::AssetId;
use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::PlotHandle;
use brightfield_shell::protocol::{SpineRole, SpineRowDrawn, OUTLINE};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::text_ink;
use brightfield_shell::window::{Boot, MeridianApp, PlaceField, UNSAVED_MARK};
use brightfield_spec::ast::Spec;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::{ItemId, PaneKey};

const HOUSING_FILE: &str = "california_housing_sample.csv";
const INCOME: &str = "median_income";
const VALUE: &str = "median_house_value";
/// A file whose `sensor` column the generated dashboard draws no tile for.
const BASELINE_FILE: &str = "dashboard_baseline.csv";
const SENSOR: &str = "sensor";

/// The three verbs, as the registry names them.
const PUT_VERBS: [&str; 3] = ["put-column-on-x", "put-column-on-y", "put-column-on-colour"];

fn housing() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(HOUSING_FILE)
}

fn baseline() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(BASELINE_FILE)
}

/// A key pressed with `modifiers` held, as a keyboard brings it.
fn key_down_with(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// One headless window over a data file.
struct Window {
    app: Box<MeridianApp>,
    ctx: egui::Context,
    screen: egui::Rect,
    /// The text the frame before drew.
    texts: Vec<text_ink::DrawnText>,
    /// Platform commands emitted across frames.
    commands: Vec<egui::OutputCommand>,
}

impl Window {
    fn over(boot: Boot) -> Self {
        let mut win = Self {
            app: Box::new(MeridianApp::headless_with_layout(
                boot,
                default_layout(),
                Mode::Light,
            )),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
            texts: Vec::new(),
            commands: Vec::new(),
        };
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            if !win
                .app
                .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
            {
                win.app.open_queue().ask_verb("toggle-inspector-rail");
            }
            win.settle();
        }
        if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            win.app.open_queue().ask_verb("cycle-spine-width");
            win.settle();
        }
        win
    }

    /// A window over the committed housing sample, the dashboard on the
    /// canvas. Two of them read one file, so their specs name the same path.
    fn fixture() -> Self {
        let boot =
            Boot::data_file(housing().to_str().expect("utf-8 path")).expect("the sample opens");
        let win = Self::over(boot);
        assert!(
            !win.app.graph_on_canvas(),
            "the housing sample opened with the graph on the canvas"
        );
        win
    }

    /// A window over the baseline file, the dashboard on the canvas: a table
    /// with a column, `sensor`, that the generated dashboard does not tile.
    fn baseline() -> Self {
        let boot =
            Boot::data_file(baseline().to_str().expect("utf-8 path")).expect("the file opens");
        let win = Self::over(boot);
        assert!(
            !win.app.graph_on_canvas(),
            "the baseline file opened with the graph on the canvas"
        );
        assert!(
            win.app
                .chart_doc()
                .tile_columns()
                .iter()
                .all(|c| c.column != SENSOR),
            "the dashboard drew a tile for {SENSOR}, so these tests prove nothing about a column with none"
        );
        win
    }

    /// The shipped crosswalk, its graph on the canvas: a Protocol with
    /// families, siblings and a drill for the grammar to act on.
    /// A window holding the one-source Protocol an open of a copy of the housing sample made, in
    /// a Protocols folder under the temp directory, with the cargo-built binary as its runner.
    fn own_protocol() -> Self {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-shelf-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("input")).expect("a scratch folder");
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        let csv = root.join("input").join("rename_me.csv");
        std::fs::copy(housing(), &csv).expect("the housing sample copies");
        let app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .running_with(Some(brightfield_shell::run::Runner::at(env!(
                "CARGO_BIN_EXE_brightfield-shell"
            ))));
        let mut win = Self {
            app: Box::new(app),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
            texts: Vec::new(),
            commands: Vec::new(),
        };
        win.settle();
        win.app
            .open_queue()
            .push(brightfield_shell::open_queue::OpenRequest::Path(csv));
        win.settle();
        assert!(
            win.app.own_protocol().is_some(),
            "the open made no Protocol to rename"
        );
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            if !win
                .app
                .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
            {
                win.app.open_queue().ask_verb("toggle-inspector-rail");
            }
            win.settle();
        }
        if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            win.app.open_queue().ask_verb("cycle-spine-width");
            win.settle();
        }
        win
    }

    fn crosswalk() -> Self {
        let boot = Boot::start(starts::CROSSWALK, Flow::Vertical).expect("the crosswalk ships");
        let win = Self::over(boot);
        assert!(
            win.app.graph_on_canvas(),
            "the crosswalk opened on no graph"
        );
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let mut texts = Vec::new();
        let out = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
            texts = text_ink::frame_text(ui.ctx());
        });
        self.commands.extend(out.platform_output.commands);
        self.texts = texts;
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Press a letter, as a keyboard brings it, and let the frame after run.
    fn type_letter(&mut self, key: egui::Key, text: &str) {
        self.run(vec![key_down(key), egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_down(key)]);
        self.run(Vec::new());
    }

    /// The pointer moved to `at` and the frames after it settled.
    fn point(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.settle();
    }

    /// A click at `at`: the pointer moved there, pressed, released, and the
    /// frames after it settled.
    fn click(&mut self, at: egui::Pos2) {
        self.point(at);
        self.run(vec![button(at, true)]);
        self.run(vec![button(at, false)]);
        self.settle();
    }

    /// The spine row labelled `label`.
    fn spine_row(&self, label: &str) -> SpineRowDrawn {
        self.app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == label)
            .unwrap_or_else(|| panic!("the spine drew no asset row {label}"))
            .clone()
    }

    /// Click the source file's spine row, which puts the Outline's cursor on
    /// a spine row and leaves the dashboard on the canvas with its band. A
    /// click on the table's row opens the table's grid in its place, and a
    /// `z` put with no band drawn is dropped whatever the cursor holds, so a
    /// test of the cursor must keep the band. Returns the file's id.
    fn click_source_row(&mut self) -> AssetId {
        let source = self
            .app
            .protocol_model()
            .outline()
            .into_iter()
            .find(|r| r.id.starts_with("file."))
            .expect("the outline lists the source file");
        let row = self.spine_row(&source.label);
        self.click(row.name_rect.center());
        assert!(
            self.app.shelf_drawn().is_some(),
            "a click on the source file's spine row took the band off the canvas"
        );
        source.id
    }

    /// Select `column` on the dashboard, as a press on its plot selects it,
    /// which puts the Outline's cursor on it, then give the Outline the keys.
    fn select_in_outline(&mut self, column: &str) {
        self.app.chart_doc_mut().select_column(column);
        self.settle();
        assert_eq!(
            self.app.protocol_model().outline_column(),
            Some(column),
            "selecting {column} on the dashboard left the Outline's cursor elsewhere"
        );
        self.focus(OUTLINE);
    }

    /// Give the keys to `pane` and let the frames after it settle.
    fn focus(&mut self, pane: ItemId) {
        assert!(
            self.app.focus_pane(PaneKey::new(pane)),
            "{pane:?} did not take focus"
        );
        self.settle();
        assert_eq!(
            self.app.focused_pane(),
            Some(PaneKey::new(pane)),
            "the keys are not with {pane:?} after it took focus"
        );
    }

    /// `z` and then `letter`, as the keyboard brings them.
    fn chord(&mut self, key: egui::Key, letter: &str) {
        self.type_letter(egui::Key::Z, "z");
        self.type_letter(key, letter);
    }

    /// The hero's plot, as the page composed it.
    fn hero(&self) -> &PlotHandle {
        self.app
            .chart_doc()
            .composed
            .plots
            .first()
            .expect("the page composed its hero")
    }

    /// The column the hero's top layer draws on `channel`.
    fn hero_column(&self, channel: Channel) -> Option<String> {
        self.hero()
            .hover
            .as_ref()
            .and_then(|layer| layer.column(channel).map(str::to_owned))
    }

    fn marked_unsaved(&self) -> bool {
        self.app.title().contains(UNSAVED_MARK)
    }

    /// The spec the page is drawn from.
    fn spec(&self) -> Spec {
        self.app
            .chart_doc()
            .live_dashboard()
            .expect("a live dashboard")
            .spec()
            .clone()
    }

    /// The text the last frame drew inside `rect`.
    fn text_in(&self, rect: egui::Rect) -> Vec<String> {
        self.texts
            .iter()
            .filter(|t| rect.contains_rect(t.visible) && t.visible.is_positive())
            .map(|t| t.text.clone())
            .collect()
    }

    /// The text the last frame drew in `channel`'s cell of the band.
    fn cell_text(&self, channel: ShelfChannel) -> Vec<String> {
        let drawn = self.app.shelf_drawn().expect("the band drew");
        self.text_in(drawn.cells[channel.index()])
    }

    /// Whether `channel`'s cell drew `column` as its column: whole, or cut to
    /// the cell's room and ended in an ellipsis alongside the cell's shared
    /// column mark, as the band draws a name longer than its room.
    fn cell_names(&self, channel: ShelfChannel, column: &str) -> bool {
        let drawn = self.app.shelf_drawn().expect("the band drew");
        let cell = drawn.cells[channel.index()];
        let mark_matches = drawn
            .column_marks
            .get(channel.index())
            .and_then(|m| m.as_ref())
            .is_some_and(|m| m.column == column);
        self.texts
            .iter()
            .filter(|t| cell.contains_rect(t.visible) && t.visible.is_positive())
            .any(|t| {
                t.text == column
                    || (t.elided && {
                        let kept = t.text.trim_end_matches('\u{2026}');
                        let long_enough = if mark_matches {
                            kept.len() >= 3
                        } else {
                            kept.len() > column.len() / 2
                        };
                        long_enough && column.starts_with(kept)
                    })
            })
    }

    /// Move the open list's cursor to `column`, down the rows by `j` and then
    /// up them by `k`, and keep it with `Enter`.
    fn keep_from_list(&mut self, column: &str) {
        let cursor = |w: &Self| {
            w.app
                .protocol_model()
                .column_list()
                .and_then(|l| l.cursor().map(str::to_owned))
        };
        for (key, text) in [(egui::Key::J, "j"), (egui::Key::K, "k")] {
            for _ in 0..12 {
                if cursor(self).as_deref() == Some(column) {
                    self.press(egui::Key::Enter);
                    return;
                }
                self.type_letter(key, text);
            }
        }
        panic!(
            "the list's cursor did not reach {column}: it is on {:?}",
            cursor(self)
        );
    }

    /// Open the palette with `space`, type `longname` and confirm it.
    fn confirm(&mut self, longname: &str) {
        let left = self.confirm_leaving(longname);
        assert_eq!(left, None, "confirming {longname} left the palette open");
    }

    /// Open the palette with `space`, type `longname`, confirm it, and say which overlay is open
    /// after: a verb that opens a sheet of its own leaves that sheet, not nothing.
    fn confirm_leaving(&mut self, longname: &str) -> Option<&'static str> {
        self.press(egui::Key::Space);
        assert_eq!(
            self.app.open_overlay(),
            Some("palette"),
            "space opened no palette"
        );
        self.settle();
        self.run(vec![egui::Event::Text(longname.to_owned())]);
        self.run(Vec::new());
        self.press(egui::Key::Enter);
        self.app.open_overlay()
    }

    /// The rows the palette greys when `space` opens it, each with the
    /// sentence it says, closed again after.
    fn palette_missing(&mut self) -> Vec<(&'static str, String)> {
        self.press(egui::Key::Space);
        assert_eq!(
            self.app.open_overlay(),
            Some("palette"),
            "space opened no palette"
        );
        self.settle();
        let missing = self.app.open_palette_missing();
        self.press(egui::Key::Escape);
        assert_eq!(
            self.app.open_overlay(),
            None,
            "escape left the palette open"
        );
        missing
    }

    /// The rows the palette lists when `space` opens it, closed again after.
    fn palette_rows(&mut self) -> Vec<String> {
        self.press(egui::Key::Space);
        assert_eq!(
            self.app.open_overlay(),
            Some("palette"),
            "space opened no palette"
        );
        self.settle();
        let rows = self.app.open_palette_rows();
        self.press(egui::Key::Escape);
        assert_eq!(
            self.app.open_overlay(),
            None,
            "escape left the palette open"
        );
        rows
    }

    /// Put the graph on the canvas by the chip in the spine's head.
    fn graph_to_canvas(&mut self) {
        let chip = self
            .app
            .spine_rows()
            .iter()
            .find_map(|r| r.chip)
            .expect("the spine's head drew its graph chip");
        self.click(chip.rect.center());
        assert!(
            self.app.graph_on_canvas(),
            "the graph chip put no graph on the canvas"
        );
    }

    /// Select the `index`th row of the outline directly on the model.
    fn jump_to(&mut self, index: usize) {
        let id = self.app.protocol_model().outline()[index].id.clone();
        self.app.protocol_model_mut().select_id(id);
        self.settle();
    }
}

/// The open hero, before anything is put on it: no column paints it.
fn assert_unpainted(win: &Window, when: &str) {
    assert_eq!(
        win.hero_column(Channel::Fill),
        None,
        "{when}: a column already paints the hero"
    );
}

/// With `median_house_value` selected in the Outline by a click on its
/// row, the dashboard on the canvas and the Outline holding the keys, `z c`
/// keeps it on the hero's colour and the window is marked unsaved.
#[test]
fn z_c_on_a_selected_columns_row_keeps_it_on_the_heros_colour() {
    let mut win = Window::fixture();
    assert_unpainted(&win, "at open");
    assert!(
        !win.marked_unsaved(),
        "a window just opened is marked unsaved"
    );
    win.select_in_outline(VALUE);
    assert_unpainted(&win, "after the click that selected it");

    win.chord(egui::Key::C, "c");

    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(VALUE),
        "z c did not paint the hero by median_house_value"
    );
    assert_eq!(
        win.app.chart_doc().shelf_preview(),
        None,
        "the column was left standing as a preview, not kept"
    );
    assert!(
        win.cell_names(ShelfChannel::Colour, VALUE),
        "the band's colour cell drew {:?}, not median_house_value",
        win.cell_text(ShelfChannel::Colour)
    );
    assert!(
        win.marked_unsaved(),
        "z c kept a column and left the title unmarked"
    );
}

/// **The keys taken.** The `x` after a `z` is the chord's: it puts the
/// column on x and does not also cycle the axis lock, which `x` is with the
/// keys elsewhere.
#[test]
fn z_x_puts_the_column_on_x_and_does_not_also_cycle_the_axis_lock() {
    let mut win = Window::fixture();
    let lock = win.app.chart_doc().axis_lock;
    win.select_in_outline(INCOME);

    win.chord(egui::Key::X, "x");

    assert_eq!(
        win.hero_column(Channel::X).as_deref(),
        Some(INCOME),
        "z x did not put median_income on the hero's x"
    );
    assert_eq!(
        win.app.chart_doc().axis_lock,
        lock,
        "the x of z x also cycled the axis lock"
    );
    assert!(win.marked_unsaved());
}

/// `z a` on a spine row still opens and closes its fold, through the
/// keys on the window: the crosswalk's Acquire stage and ncen family.
#[test]
fn z_a_on_a_spine_row_still_folds_and_unfolds() {
    let mut win = Window::crosswalk();
    let acquire = win
        .app
        .protocol_model()
        .outline()
        .iter()
        .position(|r| r.id.starts_with("stage.") && r.id.contains(".acquire."))
        .expect("the crosswalk folds Acquire at rest");
    win.jump_to(acquire);
    win.chord(egui::Key::A, "a");

    let ncen_group = win
        .app
        .protocol_model()
        .outline()
        .iter()
        .position(|r| r.id.starts_with("group.") && r.label == "sec_ncen")
        .expect("the crosswalk lists sec_ncen group once Acquire opens");
    win.jump_to(ncen_group);
    win.chord(egui::Key::A, "a");

    let family = win
        .app
        .protocol_model()
        .outline()
        .iter()
        .position(|r| r.id.starts_with("family."))
        .expect("the crosswalk lists a family once sec_ncen opens");
    win.jump_to(family);
    assert!(!win.app.protocol_model().is_expanded());

    win.chord(egui::Key::A, "a");
    assert!(
        win.app.protocol_model().is_expanded(),
        "z a did not open the family"
    );
    win.chord(egui::Key::A, "a");
    assert!(
        !win.app.protocol_model().is_expanded(),
        "z a again did not close it"
    );
}

/// **`z c` on a spine row changes nothing**, with a column selected before
/// the spine row was: the column stays highlighted, the Outline's cursor is on
/// the spine row, and neither the chart nor the title moves. The spine row is
/// the source file's, so the band stands and the put is refused for the
/// cursor, not for a canvas with no band.
#[test]
fn z_c_on_a_spine_row_changes_nothing() {
    let mut win = Window::fixture();
    win.select_in_outline(VALUE);
    let source = win.click_source_row();
    assert_eq!(
        win.app.protocol_model().selected(),
        Some(&source),
        "the click did not select the source file's spine row"
    );
    assert_eq!(
        win.app.protocol_model().selected_column(),
        Some(VALUE),
        "the column is no longer selected, so this proves nothing about a spine row"
    );
    assert_eq!(win.app.focused_pane(), Some(PaneKey::new(OUTLINE)));
    let kept = win.spec();

    win.chord(egui::Key::C, "c");

    assert_unpainted(&win, "after z c on a spine row");
    assert_eq!(win.spec(), kept, "z c on a spine row changed the spec");
    assert!(
        !win.marked_unsaved(),
        "z c on a spine row marked the window unsaved"
    );
}

/// A column put on a channel from its row leaves the same spec the
/// band's route leaves for the same column: colour by `z c` against `e c` and
/// `Enter` on `median_house_value`, and x by `z x` against `e x` and `Enter` on
/// `median_income`.
#[test]
fn a_column_put_from_its_row_leaves_the_spec_the_bands_route_leaves() {
    for (column, key, letter) in [(VALUE, egui::Key::C, "c"), (INCOME, egui::Key::X, "x")] {
        let mut by_band = Window::fixture();
        assert!(by_band.app.focus_pane(PaneKey::new(CHART)));
        by_band.settle();
        by_band.type_letter(egui::Key::E, "e");
        by_band.type_letter(key, letter);
        by_band.keep_from_list(column);
        assert!(
            by_band.marked_unsaved(),
            "the band's route kept nothing for {column}"
        );

        let mut by_row = Window::fixture();
        by_row.select_in_outline(column);
        by_row.chord(key, letter);
        assert!(
            by_row.marked_unsaved(),
            "z {letter} kept nothing for {column}"
        );

        let (row, band) = (by_row.spec(), by_band.spec());
        if row != band {
            let (r, b) = (format!("{row:#?}"), format!("{band:#?}"));
            let differ: Vec<(&str, &str)> = r
                .lines()
                .zip(b.lines())
                .filter(|(a, b)| a != b)
                .take(12)
                .collect();
            panic!("z {letter} on {column}'s row left a different spec from the band: {differ:#?}");
        }
    }
}

/// With a second layer over the same table on the shelf, a column put from its
/// row goes on that layer, whose cells the shelf shows, and the first layer
/// keeps its own.
#[test]
fn a_column_put_from_its_row_goes_on_the_layer_the_shelf_is_on() {
    let mut win = Window::fixture();
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    let held = win.app.protocol_model().table().cloned().expect("a table");
    let ctx = win.ctx.clone();
    assert!(win.app.add_layer_from_table(&ctx, &held));
    win.settle();
    assert_eq!(win.app.shelf_active_layer(), 1);
    let y = |win: &Window| win.app.shelf_band().expect("a band").channels().y.clone();
    win.app.select_shelf_layer(0);
    win.settle();
    let first = y(&win);
    win.app.select_shelf_layer(1);
    win.settle();

    win.select_in_outline(INCOME);
    win.chord(egui::Key::Y, "y");
    assert_eq!(
        y(&win),
        brightfield_shell::shelf::Binding::Column(INCOME.to_string())
    );
    win.app.select_shelf_layer(0);
    win.settle();
    assert_eq!(y(&win), first, "the first layer moved");
}

/// The Protocol palette opens over the graph, where a split has no chart and
/// rows to pair, so it greys Split with its sentence; choosing the row keeps
/// the palette open and leaves the canvas as it was.
#[test]
fn the_protocol_palette_greys_split_over_the_graph_with_its_sentence() {
    let mut win = Window::fixture();
    win.graph_to_canvas();
    let before = win.app.canvas_holds().clone();
    let rows = win.palette_rows();
    assert!(
        rows.iter().any(|r| r == "split-canvas"),
        "the Protocol palette does not list Split: {rows:?}"
    );
    let missing = win.palette_missing();
    assert!(
        missing
            .iter()
            .any(|(v, s)| *v == "split-canvas" && s == brightfield_shell::window::SPLIT_NEEDS),
        "the Protocol palette lists Split live over the graph, where it splits nothing, \
         or greys it in other words: {missing:?}"
    );
    assert_eq!(
        win.confirm_leaving("split-canvas"),
        Some("palette"),
        "confirming the greyed Split closed the palette"
    );
    win.press(egui::Key::Escape);
    assert_eq!(
        win.app.canvas_holds(),
        &before,
        "Split over the graph changed the canvas"
    );
}

/// The Protocol palette opens over the graph, where a column put on a channel
/// is dropped, so with a column under the Outline's cursor it greys the three
/// put rows, each with the sentence it declares; choosing one puts no column,
/// and `z c` there changes nothing either.
#[test]
fn the_protocol_palette_greys_the_put_rows_over_the_graph_with_their_sentence() {
    let mut win = Window::fixture();
    win.select_in_outline(VALUE);
    let kept = win.spec();
    win.graph_to_canvas();
    assert_eq!(win.app.protocol_model().outline_column(), Some(VALUE));

    let rows = win.palette_rows();
    assert!(
        rows.iter().any(|r| r == "toggle-fold"),
        "the palette lists no Protocol verb, so this is not the Protocol palette: {rows:?}"
    );
    let missing = win.palette_missing();
    for (verb, label) in
        PUT_VERBS
            .iter()
            .zip(["Put column on x", "Put column on y", "Put column on colour"])
    {
        assert!(
            rows.iter().any(|r| r == verb),
            "the Protocol palette does not list {verb}: {rows:?}"
        );
        let sentence = format!("{label} needs a chart. Open a chart first.");
        assert!(
            missing.iter().any(|(v, s)| v == verb && *s == sentence),
            "the Protocol palette lists {verb} live over the graph, where it puts nothing, \
             or greys it in other words: {missing:?}"
        );
        // Choosing the greyed row keeps the palette open and puts no column.
        assert_eq!(
            win.confirm_leaving(verb),
            Some("palette"),
            "confirming the greyed {verb} closed the palette"
        );
        win.press(egui::Key::Escape);
        assert_eq!(win.spec(), kept, "{verb} over the graph changed the spec");
    }

    win.chord(egui::Key::C, "c");
    assert_eq!(
        win.spec(),
        kept,
        "z c over the graph changed the hero's spec"
    );
    assert!(
        !win.marked_unsaved(),
        "z c over the graph marked the window unsaved"
    );
}

/// A column kept from the shelf is the edit Undo waits on: with none kept the
/// command says so, and with one kept it is available.
#[test]
fn a_kept_column_is_a_condition() {
    use brightfield_keys::{Availability, Condition};
    let mut win = Window::fixture();
    assert!(!win
        .app
        .situation()
        .conditions
        .contains(&Condition::EditToTakeBack));
    assert_eq!(
        win.app.availability_of("undo"),
        Some(Availability::Missing(
            "Nothing to undo: no column has been changed in the chart shelf since the last save."
                .to_owned()
        ))
    );

    win.select_in_outline(VALUE);
    win.chord(egui::Key::C, "c");
    assert!(win.marked_unsaved(), "z c kept no column");
    assert!(
        win.app
            .situation()
            .conditions
            .contains(&Condition::EditToTakeBack),
        "{:?}",
        win.app.situation()
    );
    assert_eq!(
        win.app.availability_of("undo"),
        Some(Availability::Available)
    );
}

/// Every row the Protocol palette offers as enabled does something
/// when chosen.
///
/// The rows are the palette's own, read off the window the key opened it over:
/// the housing sample with a column under the Outline's cursor and the graph on
/// the canvas, the state that would draw the put rows if any did. Each row is
/// then chosen through the palette on a window in a state where it has work,
/// and the one piece of state it is documented to change is read. **A row with
/// no arm here panics**: a verb that joins the Protocol palette later is not
/// passed over in silence, which is how the three put rows sat enabled and inert.
#[test]
fn every_row_the_protocol_palette_offers_as_enabled_does_something_when_chosen() {
    let mut win = Window::fixture();
    win.select_in_outline(VALUE);
    win.graph_to_canvas();
    let reg = registry::registry();
    let missing = win.palette_missing();
    let enabled: Vec<String> = win
        .palette_rows()
        .into_iter()
        .filter(|r| {
            reg.iter()
                .find(|v| v.longname == r)
                .is_some_and(|v| v.status != VerbStatus::Reserved)
        })
        .filter(|r| !missing.iter().any(|(greyed, _)| greyed == r))
        .collect();
    // Organising joins is greyed here, as over each Protocol this palette
    // opens on: it is drawn over the graph, which holds the canvas only for a
    // Protocol of one source. tests/organise_joins.rs opens the sheet over
    // several.
    assert!(
        missing
            .iter()
            .any(|(greyed, sentence)| *greyed == "organise-joins"
                && sentence
                    == "Organise joins needs two or more sources. Add another source first."),
        "organise-joins is live over one source: {missing:?}"
    );
    assert!(
        enabled.len() > 3,
        "the Protocol palette offers too little to sweep: {enabled:?}"
    );

    for verb in &enabled {
        let verb = verb.as_str();
        match verb {
            "protocol-producer"
            | "protocol-consumer"
            | "protocol-sibling-next"
            | "protocol-sibling-prev" => {
                // Expand stages so both producer/consumer and sibling axes exist.
                let mut moved = false;
                let mut probe = Window::crosswalk();
                probe.app.protocol_model_mut().expand_all_folds();
                let nodes = probe.app.protocol_model().outline().len();
                for index in 0..nodes {
                    let mut at = Window::crosswalk();
                    at.app.protocol_model_mut().expand_all_folds();
                    at.jump_to(index);
                    let before = at.app.protocol_model().selected().cloned();
                    at.confirm(verb);
                    if at.app.protocol_model().selected().cloned() != before {
                        moved = true;
                        break;
                    }
                }
                assert!(
                    moved,
                    "{verb} moved the selection from no node of the crosswalk"
                );
            }
            "toggle-fold" => {
                let mut at = Window::crosswalk();
                let stage = at
                    .app
                    .protocol_model()
                    .outline()
                    .iter()
                    .position(|r| r.id.starts_with("stage."))
                    .expect("the crosswalk lists a folded StageTile at rest");
                let before = at.app.protocol_model().fold_state.open_stages.len();
                at.jump_to(stage);
                at.confirm(verb);
                assert!(
                    at.app.protocol_model().fold_state.open_stages.len() > before,
                    "{verb} opened no fold"
                );
            }
            "protocol-drill-in" => {
                let mut at = Window::crosswalk();
                let stage = at
                    .app
                    .protocol_model()
                    .outline()
                    .iter()
                    .position(|r| r.id.starts_with("stage."))
                    .expect("the crosswalk lists a folded StageTile at rest");
                let before = at.app.protocol_model().fold_state.open_stages.len();
                at.jump_to(stage);
                at.confirm(verb);
                assert!(
                    at.app.protocol_model().fold_state.open_stages.len() > before,
                    "{verb} expanded no folded tile"
                );
            }
            "protocol-drill-out" => {
                let mut at = Window::crosswalk();
                at.app
                    .protocol_model_mut()
                    .set_filter_query("gleif".to_string());
                assert!(at.app.protocol_model().has_active_filter());
                at.confirm(verb);
                assert!(
                    !at.app.protocol_model().has_active_filter(),
                    "{verb} did not clear active filter"
                );
            }
            "open-steps-sheet" => {
                let mut at = Window::crosswalk();
                at.confirm(verb);
                assert!(
                    at.app.protocol_model().show_sheet(),
                    "{verb} opened no sheet"
                );
            }
            "fit-graph" => {
                let mut at = Window::crosswalk();
                assert!(!at.app.protocol_model().fits_graph());
                at.confirm(verb);
                assert!(
                    at.app.protocol_model().fits_graph(),
                    "{verb} fitted no graph"
                );
            }
            "flip-flow" => {
                let mut at = Window::crosswalk();
                let before = at.app.protocol_model().flow();
                at.confirm(verb);
                assert_ne!(
                    at.app.protocol_model().flow(),
                    before,
                    "{verb} flipped no graph"
                );
            }
            "yank-address" => {
                let mut at = Window::crosswalk();
                at.jump_to(1);
                at.confirm(verb);
                assert!(
                    at.app.protocol_model().yank_flash().is_some(),
                    "{verb} yanked nothing"
                );
            }
            "toggle-outline-rail" => {
                let mut at = Window::crosswalk();
                assert_ne!(at.app.focused_pane(), Some(PaneKey::new(OUTLINE)));
                at.confirm(verb);
                assert_eq!(
                    at.app.focused_pane(),
                    Some(PaneKey::new(OUTLINE)),
                    "{verb} did not take focus to the Outline"
                );
            }
            "cycle-spine-width" => {
                let mut at = Window::crosswalk();
                let before = at.app.spine_width();
                at.confirm(verb);
                assert_eq!(
                    at.app.spine_width(),
                    before.next(),
                    "{verb} did not cycle the spine width"
                );
            }
            "toggle-inspector-rail" => {
                let mut at = Window::crosswalk();
                let rail = brightfield_workbench::arrangement::INSPECTOR_RAIL;
                let before = at.app.rail_is_collapsed(rail);
                at.confirm(verb);
                assert_ne!(
                    at.app.rail_is_collapsed(rail),
                    before,
                    "{verb} did not fold or open the inspector"
                );
            }
            "show-stored-values" => {
                // Over a table's rows, as the sweep's own window holds: a
                // shipped start's graph holds no table to show.
                let mut at = Window::fixture();
                at.graph_to_canvas();
                assert!(!brightfield_shell::data_grid::showing_stored(&at.ctx));
                at.confirm(verb);
                assert!(
                    brightfield_shell::data_grid::showing_stored(&at.ctx),
                    "{verb} did not turn the grid to its stored values"
                );
            }
            "toggle-console" => {
                let mut at = Window::crosswalk();
                let rail = brightfield_workbench::arrangement::LEDGER_RAIL;
                let before = at.app.rail_is_collapsed(rail);
                at.confirm(verb);
                assert_ne!(
                    at.app.rail_is_collapsed(rail),
                    before,
                    "{verb} did not open or put away the console"
                );
            }
            "open-run-log" | "open-run-quality" | "open-chart-versions" | "open-protocol-tests" => {
                let mut at = Window::crosswalk();
                let rail = brightfield_workbench::arrangement::LEDGER_RAIL;
                at.confirm(verb);
                let want = match verb {
                    "open-run-log" => "Run log",
                    "open-run-quality" => "Problems",
                    "open-protocol-tests" => "Tests",
                    _ => "Versions",
                };
                assert!(
                    !at.app.rail_is_collapsed(rail),
                    "{verb} left the console closed"
                );
                assert_eq!(
                    at.app.rail_pane_title(rail).as_deref(),
                    Some(want),
                    "{verb} opened the console on the wrong tab"
                );
            }
            "paste-table" => {
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                at.confirm(verb);
                // What the platform hands back once the clipboard is asked for.
                at.run(vec![egui::Event::Paste("id\tname\n1\tAda\n".to_owned())]);
                at.settle();
                assert_eq!(
                    at.app.open_overlay(),
                    Some("paste-table"),
                    "{verb} showed no table"
                );
            }
            "open-protocol-versions" => {
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                at.confirm(verb);
                at.settle();
                assert_eq!(
                    at.app
                        .rail_pane_title(brightfield_workbench::arrangement::LEDGER_RAIL)
                        .as_deref(),
                    Some("Versions"),
                    "{verb} opened the console on the wrong tab"
                );
                assert!(at.app.chart_doc().versions().protocol_asked());
            }
            "open-home" => {
                let mut at = Window::crosswalk();
                at.confirm(verb);
                assert!(
                    at.app.front_door_is_live(),
                    "{verb} did not go to the front door"
                );
            }
            "quit" => {
                let mut at = Window::crosswalk();
                at.confirm(verb);
                assert!(
                    at.app.is_closing(),
                    "{verb} did not close a window with nothing to lose"
                );
            }
            "rename-protocol" => {
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                at.confirm(verb);
                assert_eq!(
                    at.app.place_field(),
                    Some(PlaceField::Name),
                    "{verb} did not open the Protocol's name field"
                );
            }
            "open" => {
                let mut at = Window::crosswalk();
                let before = at.app.picker_asks();
                at.confirm(verb);
                assert!(at.app.picker_asks() > before, "{verb} raised no picker");
            }
            "new-protocol" => {
                let mut at = Window::crosswalk();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("new-protocol"),
                    "{verb} opened no location chooser"
                );
            }
            "open-sources-browser" => {
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("sources-browser"),
                    "{verb} opened no sources browser"
                );
            }
            "untrust-protocol" => {
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                assert!(
                    at.app.restricted().is_none(),
                    "the made Protocol opened restricted"
                );
                at.confirm(verb);
                at.settle();
                assert!(
                    at.app.restricted().is_some(),
                    "{verb} did not open the Protocol again restricted"
                );
            }
            "quick-open" => {
                let mut at = Window::crosswalk();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("quick-open"),
                    "{verb} opened no quick open"
                );
                assert!(
                    !at.app.quick_open_rows().is_empty(),
                    "{verb} listed no table"
                );
            }
            "open-preferences" => {
                let mut at = Window::crosswalk();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("preferences"),
                    "{verb} opened no Preferences sheet"
                );
            }
            "open-downloaded-assets" => {
                let mut at = Window::crosswalk();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("downloaded-assets"),
                    "{verb} opened no Downloaded assets sheet"
                );
            }
            "open-credentials" => {
                let mut at = Window::crosswalk();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("credentials"),
                    "{verb} opened no Credentials sheet"
                );
            }
            "share-protocol" => {
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("share-protocol"),
                    "{verb} opened no Share dialog"
                );
            }
            "share" => {
                // Share opens its menu below the Share button beside Run:
                // confirming it from the palette swaps the palette for the
                // menu, which lists the Protocol's own rows over the graph.
                let mut at = Window::own_protocol();
                at.graph_to_canvas();
                assert_eq!(
                    at.confirm_leaving(verb),
                    Some("share-menu"),
                    "{verb} opened no Share menu"
                );
                at.settle();
                assert!(
                    !at.app.share_menu_rows().is_empty(),
                    "the Share menu drew no rows"
                );
            }
            verb if brightfield_shell::share_door::Want::from_verb(verb).is_some() => {
                let want =
                    brightfield_shell::share_door::Want::from_verb(verb).expect("matched above");
                let mut at = Window::crosswalk();
                at.commands.clear();
                at.confirm(verb);
                assert_eq!(
                    at.commands,
                    vec![egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab(
                        brightfield_shell::share_door::door_url(want)
                    ))],
                    "{verb} did not open its door URL"
                );
            }
            // A built operator's verb opens its form, or says on the status
            // band what it waits on or why it cannot start in this window,
            // which was started without arc.
            verb if brightfield_shell::operator_ui::by_verb(verb).is_some() => {
                let mut at = Window::fixture();
                at.graph_to_canvas();
                at.confirm(verb);
                at.settle();
                assert!(
                    at.app.making_operator().is_some()
                        || at.app.spine_pick().is_some()
                        || at.app.operation_said().is_some(),
                    "{verb} started no operator and said nothing"
                );
            }
            "add-command-step" => {
                let mut at = Window::fixture();
                at.graph_to_canvas();
                assert!(at.app.making_command().is_none());
                at.confirm(verb);
                assert!(
                    at.app.making_command().is_some(),
                    "{verb} opened no command form"
                );
            }
            verb if brightfield_keys::ribbon::RIBBON_VERBS.contains(&verb) => {
                let mut at = Window::fixture();
                at.graph_to_canvas();
                // Away from the tab the verb selects first, so choosing it is
                // seen to move the ribbon.
                let away = if verb == "show-context-tab" {
                    "show-model-tab"
                } else {
                    "show-context-tab"
                };
                at.confirm(away);
                let before = at.app.ribbon();
                at.confirm(verb);
                assert_ne!(at.app.ribbon(), before, "{verb} did not move the ribbon");
            }
            verb if brightfield_keys::places::PLACE_VERBS.contains(&verb) => {
                // The opening grid, the dashboard's chart, then the graph:
                // three places, the graph current, so each verb is seen to move
                // the list.
                let mut at = Window::fixture();
                at.graph_to_canvas();
                at.settle();
                let before = at.app.open_places().clone();
                assert_eq!(
                    before.places().len(),
                    3,
                    "{verb}: three places were not open"
                );
                at.confirm(verb);
                assert_ne!(
                    *at.app.open_places(),
                    before,
                    "{verb} did not move the open places"
                );
            }
            other => panic!(
                "{other} is offered enabled on the Protocol palette with no proof here that \
                 choosing it does something"
            ),
        }
    }
}

/// **A `z` the Outline was holding goes when the Outline loses the keys.** `z`
/// is typed in the Outline, the keys go to the chart's pane and come back, and
/// a `c` typed then is a letter on its own: it does not finish a chord begun
/// before the keys left, so the hero is not painted and nothing is kept.
#[test]
fn a_z_typed_in_the_outline_is_gone_when_the_keys_come_back() {
    let mut win = Window::fixture();
    win.select_in_outline(VALUE);
    let kept = win.spec();

    win.type_letter(egui::Key::Z, "z");
    win.focus(CHART);
    win.focus(OUTLINE);
    win.type_letter(egui::Key::C, "c");

    assert_unpainted(&win, "after a z, the keys leaving and returning, and a c");
    assert_eq!(
        win.spec(),
        kept,
        "the c finished a chord the z began before the keys left"
    );
    assert!(
        !win.marked_unsaved(),
        "the c finished a chord the z began before the keys left, and marked the window unsaved"
    );
}

/// **The chord's second key takes no modifier.** After `z`, shift-`c` (the key
/// with shift down and the capital the keystroke types), and `c` with alt or
/// ctrl down, put nothing: the chord goes, and the hero is not painted and the
/// window is not marked unsaved.
#[test]
fn a_modified_c_after_a_z_puts_nothing() {
    let modified = [
        ("shift", egui::Modifiers::SHIFT, Some("C")),
        ("alt", egui::Modifiers::ALT, None),
        ("ctrl", egui::Modifiers::CTRL, None),
    ];
    // Every modifier is tried before the test fails, so a second key that takes
    // one modifier and not another reports which.
    let mut put = Vec::new();
    for (held, modifiers, text) in modified {
        let mut win = Window::fixture();
        win.select_in_outline(VALUE);
        let kept = win.spec();

        win.type_letter(egui::Key::Z, "z");
        let mut events = vec![key_down_with(egui::Key::C, modifiers)];
        events.extend(text.map(|t| egui::Event::Text(t.to_owned())));
        win.run(events);
        win.run(Vec::new());

        if win.hero_column(Channel::Fill).is_some() || win.spec() != kept || win.marked_unsaved() {
            put.push(held);
        }
    }
    assert!(
        put.is_empty(),
        "z then c with {put:?} held kept a column: the chord's second key took a modifier"
    );
}

/// **A column selected on the dashboard is the one under the Outline's
/// cursor.** With the cursor on a spine row (the source file's, so the band
/// stands), selecting `median_income` on the dashboard (the chart document's
/// own selection, which a press on its tile ends in) puts the cursor on
/// `median_income`'s row, and a `z c` from the Outline then keeps that column
/// on colour: the chord acts on the column the dashboard chose, not on the one
/// the cursor held before.
#[test]
fn a_column_selected_on_the_dashboard_moves_the_outlines_cursor_to_its_row() {
    let mut win = Window::fixture();
    win.select_in_outline(VALUE);
    assert_eq!(
        win.app
            .chart_doc()
            .selected_column()
            .map(|c| c.column.as_str()),
        Some(VALUE),
        "selecting {VALUE} left the dashboard's selection elsewhere"
    );
    win.click_source_row();
    assert_eq!(
        win.app.protocol_model().outline_column(),
        None,
        "the cursor is still on a column's row after a click on the source file's spine row"
    );

    win.app.chart_doc_mut().select_column(INCOME);
    win.settle();

    assert_eq!(
        win.app
            .chart_doc()
            .selected_column()
            .map(|c| c.column.as_str()),
        Some(INCOME),
        "the dashboard did not select {INCOME}, so this proves nothing about the mirror"
    );
    assert_eq!(
        win.app.protocol_model().outline_column(),
        Some(INCOME),
        "a column selected on the dashboard left the Outline's cursor off its row"
    );

    win.focus(OUTLINE);
    win.chord(egui::Key::C, "c");
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(INCOME),
        "z c put {:?} on colour, not the column the dashboard selected",
        win.hero_column(Channel::Fill)
    );
}

/// **`u` takes a put back from the Outline.** `z c` on `median_house_value`
/// paints the hero's colour; `u` with the Outline still holding the keys takes
/// it back, the hero is drawn as it was and the band's colour cell no longer
/// names the column.
#[test]
fn u_after_z_c_from_the_outline_takes_the_put_back() {
    let mut win = Window::fixture();
    win.select_in_outline(VALUE);
    assert_unpainted(&win, "before z c");
    let before = win.spec();

    win.chord(egui::Key::C, "c");
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(VALUE),
        "z c did not paint the hero, so there is no put for u to take back"
    );
    assert_eq!(
        win.app.focused_pane(),
        Some(PaneKey::new(OUTLINE)),
        "the keys left the Outline with the put"
    );

    win.type_letter(egui::Key::U, "u");

    assert_unpainted(&win, "after u");
    assert_eq!(
        win.spec(),
        before,
        "u left a spec other than the one before z c"
    );
    assert!(
        !win.cell_names(ShelfChannel::Colour, VALUE),
        "the band's colour cell still names {VALUE} after u: {:?}",
        win.cell_text(ShelfChannel::Colour)
    );
}

/// **A column with no tile: the Outline's cursor stays on it.** Selecting
/// `sensor`, a column the generated dashboard drew no tile for, puts the Outline's cursor on that column, and the next frames leave it
/// there: the window mirrors the chart document's selection back every frame,
/// so a selection the document could not hold came back as none.
#[test]
fn a_selected_column_with_no_tile_keeps_the_outlines_cursor_there() {
    let mut win = Window::baseline();
    win.select_in_outline(SENSOR);

    for frame in 1..=3 {
        win.run(Vec::new());
        assert_eq!(
            win.app.protocol_model().outline_column(),
            Some(SENSOR),
            "the Outline's cursor left {SENSOR} on frame {frame} after it was selected"
        );
    }
}

/// **A column with no tile: `z` puts it.** `z x` and `z y` with
/// `sensor` picked change the spec, the band's cell for the channel names the
/// column, and the title is marked unsaved.
#[test]
fn z_puts_a_column_with_no_tile_on_each_channel() {
    for (key, letter, channel) in [
        (egui::Key::X, "x", ShelfChannel::X),
        (egui::Key::Y, "y", ShelfChannel::Y),
    ] {
        let before = Window::baseline().spec();

        let mut by_keys = Window::baseline();
        by_keys.select_in_outline(SENSOR);
        by_keys.chord(key, letter);

        assert!(
            by_keys.cell_names(channel, SENSOR),
            "z {letter} with {SENSOR} selected left the band's {channel:?} cell reading {:?}",
            by_keys.cell_text(channel)
        );
        assert_eq!(by_keys.app.chart_doc().shelf_preview(), None);
        assert!(
            by_keys.marked_unsaved(),
            "z {letter} kept a column and left the title unmarked"
        );
        assert!(
            by_keys.spec() != before,
            "z {letter} with {SENSOR} selected left the spec as it was"
        );
    }
}

/// **A colour that would split a counted bar is refused, and says why.** The
/// baseline's hero counts the rows of each group, so `z c` with `sensor` picked
/// would ask for a count a sensor within each bar, which the chart cannot draw.
#[test]
fn z_c_over_a_bar_that_counts_rows_is_refused_with_its_reason() {
    let mut win = Window::baseline();
    let before = win.spec();
    win.select_in_outline(SENSOR);
    win.chord(egui::Key::C, "c");
    assert_eq!(win.spec(), before);
    let fault = win.app.chart_doc().chart_fault().expect("a refusal");
    assert!(
        fault.detail.contains("counts the rows in each group"),
        "{fault:?}"
    );
}

/// **A name the table does not have is not selected, and a press on no tile
/// ends a selection held by name.** Selecting a name the table has no column of
/// leaves the Outline's cursor off the rows, and a press that reaches the
/// document as `select_tile` with no tile under it ends the selection of
/// `sensor`, so the cursor leaves its row.
#[test]
fn a_selection_with_no_tile_holds_only_a_column_of_the_table_and_a_tile_press_ends_it() {
    let mut win = Window::baseline();

    win.app.chart_doc_mut().select_column("no_such_column");
    win.settle();
    assert_eq!(
        win.app.protocol_model().outline_column(),
        None,
        "a name the table does not have put the Outline's cursor on a row"
    );

    win.select_in_outline(SENSOR);
    win.app.chart_doc_mut().select_tile(usize::MAX);
    win.settle();
    assert_eq!(
        win.app.protocol_model().outline_column(),
        None,
        "a press on no tile left the Outline's cursor on {SENSOR}'s row"
    );
}

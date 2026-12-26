//! **A second `Tab` turns a channel's list to *set N*, listing the chart's set
//! rows under their channels' names, the open channel's first.**
//!
//! Each row reads as it does in its own channel's settings list, wearing that
//! channel's hue, and `⌫` or a click on its filled dot resets it back to auto
//! there too. When nothing is set on the chart the list reads *nothing set on
//! this chart*.

use crate::support::harness::key_down as key_event;
use brightfield_shell::app::CHART;
use brightfield_shell::design::{self, Mode};
use brightfield_shell::shelf::{
    Binding, ChannelSettings, ColumnList, ColumnListRequest, ListColumn, ListDrawn, ListReport,
    ListTab, RowEdit, SettingValue, ShelfChannels, GRID_ROW, NOTHING_SET, REVERSE_ROW, SCALE_ROW,
    SCHEME_ROW, TICKS_ROW, TITLE_ROW,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::text_ink::{self, DrawnText};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::edit::plot_at_path;
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_workbench::arrangement;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::chrome;
use brightfield_workbench::PaneKey;
use egui::epaint::{ClippedShape, Shape};

const WIDTH: f32 = 240.0;
const ORIGIN: egui::Pos2 = egui::pos2(12.0, 9.0);

fn columns() -> Vec<ListColumn> {
    [
        ("longitude", "DOUBLE"),
        ("latitude", "DOUBLE"),
        ("population", "BIGINT"),
        ("median_income", "DOUBLE"),
    ]
    .into_iter()
    .map(|(name, kind)| ListColumn {
        name: name.to_string(),
        kind: kind.to_string(),
        moments: None,
    })
    .collect()
}

fn channels() -> ShelfChannels {
    ShelfChannels {
        mark: "dot".to_string(),
        x: Binding::Column("population".to_string()),
        y: Binding::Column("latitude".to_string()),
        colour: Binding::Column("median_income".to_string()),
        own: None,
    }
}

fn settings_of(attrs: &str) -> ChannelSettings {
    let source = format!(
        "data:\n  t:\n    - {{ a: 1 }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: a\n    y: a\n    fill: a\n  - legend: color\nwidth: 600\nheight: 300\n{attrs}\n"
    );
    let spec = parse_spec(&source, Format::Yaml)
        .expect("the spec parses")
        .spec;
    let plot = plot_at_path(&spec, "root").expect("the spec's root is its plot");
    ChannelSettings::of_plot(&spec, plot, "root", &channels())
}

fn list_with(channel: ShelfChannel, attrs: &str) -> ColumnList {
    let mut list = ColumnList::new(ColumnListRequest {
        tile: "hero".to_string(),
        channel,
        channels: channels(),
        columns: columns(),
    });
    list.set_settings(settings_of(attrs));
    list
}

fn typed(key: egui::Key, text: &str) -> Vec<egui::Event> {
    vec![key_event(key), egui::Event::Text(text.to_string())]
}

fn tab() -> Vec<egui::Event> {
    vec![key_event(egui::Key::Tab)]
}

fn search(list: &mut ColumnList, word: &str) {
    list.feed_events(&typed(egui::Key::Slash, "/"));
    list.feed_events(&[egui::Event::Text(word.to_string())]);
}

struct Frame {
    drawn: ListDrawn,
    shapes: Vec<ClippedShape>,
    texts: Vec<DrawnText>,
}

struct Stage {
    ctx: egui::Context,
    mode: Mode,
    width: f32,
}

impl Stage {
    fn new(mode: Mode) -> Self {
        Self::with_width(mode, WIDTH)
    }

    fn with_width(mode: Mode, width: f32) -> Self {
        let ctx = egui::Context::default();
        design::apply(&ctx, mode);
        Self { ctx, mode, width }
    }

    fn draw_with(&self, list: &mut ColumnList, events: Vec<egui::Event>) -> Frame {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width + 64.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut drawn = None;
        let mut texts = Vec::new();
        let output = self.ctx.run_ui(raw, |ui| {
            let area = egui::Rect::from_min_size(ORIGIN, egui::vec2(self.width, 860.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(area)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            drawn = Some(list.show(&mut child, self.mode));
            texts = text_ink::frame_text(ui.ctx());
        });
        Frame {
            drawn: drawn.expect("the list drew"),
            shapes: output.shapes,
            texts,
        }
    }

    fn draw(&self, list: &mut ColumnList) -> Frame {
        self.draw_with(list, Vec::new())
    }

    fn click(&self, list: &mut ColumnList, at: egui::Pos2) -> Frame {
        let _ = self.draw_with(list, vec![egui::Event::PointerMoved(at)]);
        let _ = self.draw_with(
            list,
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        self.draw_with(
            list,
            vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        )
    }
}

fn texts_in(frame: &Frame, within: egui::Rect) -> Vec<&str> {
    let mut found: Vec<_> = frame
        .texts
        .iter()
        .filter(|t| within.expand(1.5).contains(t.visible.center()))
        .collect();
    found.sort_by(|a, b| a.visible.left().total_cmp(&b.visible.left()));
    found.into_iter().map(|t| t.text.as_str()).collect()
}

fn fills(frame: &Frame) -> Vec<(egui::Rect, egui::Color32)> {
    let mut out = Vec::new();
    fn visit(shape: &Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
        match shape {
            Shape::Rect(r) if r.fill != egui::Color32::TRANSPARENT => out.push((r.rect, r.fill)),
            Shape::Vec(v) => v.iter().for_each(|s| visit(s, out)),
            _ => {}
        }
    }
    for clipped in &frame.shapes {
        visit(&clipped.shape, &mut out);
    }
    out
}

// ---------------------------------------------------------------------------
// List-level tests: ordering, count, empty state, query, hues, reset & edit.
// ---------------------------------------------------------------------------

/// **On an unedited chart, a second `Tab` turns to *set 0* and shows
/// `NOTHING_SET`.**
#[test]
fn empty_chart_shows_set_0_and_nothing_set_on_this_chart() {
    for mode in [Mode::Light, Mode::Dark] {
        let stage = Stage::new(mode);
        let mut list = list_with(ShelfChannel::X, "");

        assert_eq!(
            list.feed_events(&tab()),
            [ListReport::Turned(ListTab::Settings)]
        );
        assert_eq!(list.feed_events(&tab()), [ListReport::Turned(ListTab::Set)]);
        assert_eq!(list.tab(), ListTab::Set);
        assert!(list.setting_cursor().is_none());

        let frame = stage.draw(&mut list);
        let strip = frame.drawn.tabs.as_ref().expect("the strip drew");
        assert_eq!(
            texts_in(&frame, strip.rect),
            ["columns", "\u{b7}", "settings", "\u{b7}", "set 0"],
            "{mode:?}: strip reads set 0"
        );
        assert!(frame.drawn.settings.is_empty());
        assert!(frame.drawn.groups.is_empty());
        assert!(frame.drawn.rule.is_none());
        assert!(frame.drawn.sentence.is_none());
        assert!(
            frame.texts.iter().any(|t| t.text == NOTHING_SET),
            "{mode:?}: empty state reads '{NOTHING_SET}', got {:?}",
            frame.texts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
        // Backspace on an empty set tab reports nothing.
        assert!(list
            .feed_events(&[key_event(egui::Key::Backspace)])
            .is_empty());
    }
}

/// **Set rows are grouped under their channel names, the open channel's first,
/// with *set N* counting every set row across the chart (head and by-name alike).**
#[test]
fn set_rows_are_grouped_under_channel_names_with_open_channel_first() {
    let attrs = "\
xLabel: People
xTicks: 4
yScale: log
yGrid: false
colorScheme: turbo
colorReverse: true
";
    // 6 set rows across x (2), y (2), colour (2).
    for (open, expected_groups, expected_rows) in [
        (
            ShelfChannel::X,
            vec![ShelfChannel::X, ShelfChannel::Y, ShelfChannel::Colour],
            vec![
                (ShelfChannel::X, TITLE_ROW),
                (ShelfChannel::X, TICKS_ROW),
                (ShelfChannel::Y, SCALE_ROW),
                (ShelfChannel::Y, GRID_ROW),
                (ShelfChannel::Colour, SCHEME_ROW),
                (ShelfChannel::Colour, REVERSE_ROW),
            ],
        ),
        (
            ShelfChannel::Y,
            vec![ShelfChannel::Y, ShelfChannel::X, ShelfChannel::Colour],
            vec![
                (ShelfChannel::Y, SCALE_ROW),
                (ShelfChannel::Y, GRID_ROW),
                (ShelfChannel::X, TITLE_ROW),
                (ShelfChannel::X, TICKS_ROW),
                (ShelfChannel::Colour, SCHEME_ROW),
                (ShelfChannel::Colour, REVERSE_ROW),
            ],
        ),
        (
            ShelfChannel::Colour,
            vec![ShelfChannel::Colour, ShelfChannel::X, ShelfChannel::Y],
            vec![
                (ShelfChannel::Colour, SCHEME_ROW),
                (ShelfChannel::Colour, REVERSE_ROW),
                (ShelfChannel::X, TITLE_ROW),
                (ShelfChannel::X, TICKS_ROW),
                (ShelfChannel::Y, SCALE_ROW),
                (ShelfChannel::Y, GRID_ROW),
            ],
        ),
    ] {
        let stage = Stage::new(Mode::Light);
        let mut list = list_with(open, attrs);
        list.feed_events(&tab());
        list.feed_events(&tab());
        assert_eq!(list.tab(), ListTab::Set);

        let frame = stage.draw(&mut list);
        let strip = frame.drawn.tabs.as_ref().expect("strip drew");
        assert_eq!(
            texts_in(&frame, strip.rect),
            ["columns", "\u{b7}", "settings", "\u{b7}", "set 6"]
        );

        let groups: Vec<ShelfChannel> = frame.drawn.groups.iter().map(|g| g.channel).collect();
        assert_eq!(groups, expected_groups, "open={open:?}: group order");
        for group in &frame.drawn.groups {
            assert_eq!(
                texts_in(&frame, group.rect),
                [group.channel.word()],
                "group heading reads the channel's word"
            );
        }

        let rows: Vec<(ShelfChannel, &'static str)> = frame
            .drawn
            .settings
            .iter()
            .map(|r| (r.channel, r.name))
            .collect();
        assert_eq!(rows, expected_rows, "open={open:?}: row order");

        // Each group heading sits above its channel's first row.
        for group in &frame.drawn.groups {
            let first = frame
                .drawn
                .settings
                .iter()
                .find(|r| r.channel == group.channel)
                .expect("group has at least one row");
            assert!(
                group.rect.bottom() <= first.rect.top() + 0.01,
                "heading for {:?} sits above its first row",
                group.channel
            );
        }
        assert!(
            frame.drawn.rule.is_none(),
            "no trailing head-rows rule on set tab"
        );
    }
}

/// **When the open channel has nothing set, only channels with set values draw
/// headings, and each row wears its own channel's hue under the cursor.**
#[test]
fn channels_without_set_values_are_omitted_and_cursor_row_uses_cursor_bar_ink() {
    let attrs = "\
yScale: log
colorScheme: turbo
";
    for mode in [Mode::Light, Mode::Dark] {
        let stage = Stage::new(mode);
        let cursor_bar_ink =
            chrome::colour(meridian_design::semantic(mode.is_dark()).rows.cursor_bar);
        let mut list = list_with(ShelfChannel::X, attrs);
        list.feed_events(&tab());
        list.feed_events(&tab());

        let first_frame = stage.draw(&mut list);
        let groups: Vec<ShelfChannel> =
            first_frame.drawn.groups.iter().map(|g| g.channel).collect();
        assert_eq!(
            groups,
            [ShelfChannel::Y, ShelfChannel::Colour],
            "{mode:?}: x has no set rows so only y and colour appear"
        );
        // Cursor starts on y's scale row and wears the neutral cursor bar ink.
        assert_eq!(list.setting_cursor_channel(), Some(ShelfChannel::Y));
        assert_eq!(list.setting_cursor().map(|r| r.name), Some(SCALE_ROW));
        let y_bar = first_frame.drawn.settings[0]
            .bar
            .expect("first row wears cursor bar");
        assert!(
            fills(&first_frame).contains(&(y_bar, cursor_bar_ink)),
            "{mode:?}: y row's cursor bar wears rows.cursor_bar"
        );

        // Move down onto colour's scheme row: wears the same cursor bar ink.
        list.feed_events(&typed(egui::Key::J, "j"));
        assert_eq!(list.setting_cursor_channel(), Some(ShelfChannel::Colour));
        assert_eq!(list.setting_cursor().map(|r| r.name), Some(SCHEME_ROW));
        let second_frame = stage.draw(&mut list);
        let c_bar = second_frame.drawn.settings[1]
            .bar
            .expect("second row wears cursor bar");
        assert!(
            fills(&second_frame).contains(&(c_bar, cursor_bar_ink)),
            "{mode:?}: colour row's cursor bar wears rows.cursor_bar"
        );
    }
}

/// **`⌫` and a click on a row's filled dot both reset that row on its own
/// channel, even when another channel's list is open.**
#[test]
fn backspace_and_dot_click_reset_the_rows_own_channel() {
    let attrs = "\
xLabel: People
yScale: log
colorReverse: true
";
    let stage = Stage::new(Mode::Light);
    let mut list = list_with(ShelfChannel::X, attrs);
    list.feed_events(&tab());
    list.feed_events(&tab());

    // Cursor is on x's title; move down to y's scale and press Backspace.
    list.feed_events(&typed(egui::Key::J, "j"));
    assert_eq!(
        (
            list.setting_cursor_channel(),
            list.setting_cursor().map(|r| r.name)
        ),
        (Some(ShelfChannel::Y), Some(SCALE_ROW))
    );
    let reports = list.feed_events(&[key_event(egui::Key::Backspace)]);
    assert_eq!(
        reports,
        [ListReport::Set(RowEdit {
            channel: ShelfChannel::Y,
            row: SCALE_ROW,
            value: SettingValue::Auto,
        })],
        "Backspace resets y's scale even while x is the open channel"
    );

    // Click the filled dot on colour's reverse row.
    let frame = stage.draw(&mut list);
    let colour_row = frame
        .drawn
        .settings
        .iter()
        .find(|r| r.channel == ShelfChannel::Colour && r.name == REVERSE_ROW)
        .expect("colour reverse row drew");
    let clicked = stage.click(&mut list, colour_row.marker.center());
    assert_eq!(
        clicked.drawn.reports,
        [ListReport::Set(RowEdit {
            channel: ShelfChannel::Colour,
            row: REVERSE_ROW,
            value: SettingValue::Auto,
        })],
        "clicking the filled dot resets colour's reverse row"
    );
}

/// **Stepping with `h`/`l` and typing into a field on the set tab target the
/// cursor row's own channel.**
#[test]
fn stepping_and_typing_on_the_set_tab_target_the_rows_own_channel() {
    let attrs = "\
xLabel: People
yLabel: Height
yScale: log
";
    let mut list = list_with(ShelfChannel::X, attrs);
    list.feed_events(&tab());
    list.feed_events(&tab());

    // Move to y's title (index 1) and edit it via Enter + typing + Enter.
    list.feed_events(&typed(egui::Key::J, "j"));
    assert_eq!(
        (
            list.setting_cursor_channel(),
            list.setting_cursor().map(|r| r.name)
        ),
        (Some(ShelfChannel::Y), Some(TITLE_ROW))
    );
    list.feed_events(&[key_event(egui::Key::Enter)]);
    assert!(list.field().is_some());
    list.feed_events(&[egui::Event::Text("Elevation".to_string())]);
    let reports = list.feed_events(&[key_event(egui::Key::Enter)]);
    assert_eq!(
        reports,
        [ListReport::Set(RowEdit {
            channel: ShelfChannel::Y,
            row: TITLE_ROW,
            value: SettingValue::Text("Elevation".to_string()),
        })],
        "typed edit writes to y, not the open channel x"
    );

    // Move to y's scale (index 2) and step it forward with l.
    list.feed_events(&typed(egui::Key::J, "j"));
    let reports = list.feed_events(&typed(egui::Key::L, "l"));
    assert_eq!(
        reports,
        [ListReport::Set(RowEdit {
            channel: ShelfChannel::Y,
            row: SCALE_ROW,
            value: SettingValue::Word("symlog".to_string()),
        })],
        "stepping scale writes to y, not x"
    );
}

/// **Querying narrows the set tab across channels, omitting channels with no
/// matching set rows, and switching channels with `y`/`c` reorders the groups
/// while keeping the list on the set tab.**
#[test]
fn query_narrows_set_rows_and_channel_keys_keep_the_set_tab() {
    let attrs = "\
xLabel: People
yScale: log
colorReverse: true
";
    let stage = Stage::new(Mode::Light);
    let mut list = list_with(ShelfChannel::X, attrs);
    list.feed_events(&tab());
    list.feed_events(&tab());

    search(&mut list, "sc");
    let frame = stage.draw(&mut list);
    assert_eq!(
        frame
            .drawn
            .groups
            .iter()
            .map(|g| g.channel)
            .collect::<Vec<_>>(),
        [ShelfChannel::Y]
    );
    assert_eq!(
        frame
            .drawn
            .settings
            .iter()
            .map(|r| (r.channel, r.name))
            .collect::<Vec<_>>(),
        [(ShelfChannel::Y, SCALE_ROW)]
    );

    // Non-matching query says so without claiming the chart has nothing set.
    list.feed_events(&[key_event(egui::Key::Escape)]);
    search(&mut list, "zz");
    let no_match = stage.draw(&mut list);
    assert!(no_match.drawn.settings.is_empty());
    assert!(no_match
        .texts
        .iter()
        .any(|t| t.text == "no setting has \"zz\" in its name"));
    assert!(!no_match.texts.iter().any(|t| t.text == NOTHING_SET));

    // Clear query, then jump to colour with `c`: stays on Set with colour first.
    list.feed_events(&[key_event(egui::Key::Escape)]);
    assert_eq!(
        list.feed_events(&typed(egui::Key::C, "c")),
        [ListReport::GoTo(ShelfChannel::Colour)]
    );
    assert_eq!(list.tab(), ListTab::Set);
    let reordered = stage.draw(&mut list);
    assert_eq!(
        reordered
            .drawn
            .groups
            .iter()
            .map(|g| g.channel)
            .collect::<Vec<_>>(),
        [ShelfChannel::Colour, ShelfChannel::X, ShelfChannel::Y]
    );
}

/// **Stepping a set row back to auto keeps that row under the cursor until the
/// cursor moves, so a second `h` or `l` does not edit whichever row shifted
/// into its slot.**
#[test]
fn stepping_a_set_row_to_auto_keeps_it_under_the_cursor_until_moved() {
    let stage = Stage::new(Mode::Light);
    let diverging_rdbu = "\
colorScale: diverging
colorScheme: rdbu
xScale: log
";
    let diverging_auto_scheme = "\
colorScale: diverging
xScale: log
";
    let mut list = list_with(ShelfChannel::Colour, diverging_rdbu);
    list.feed_events(&tab());
    list.feed_events(&tab());
    assert_eq!(list.tab(), ListTab::Set);
    // Colour's scheme (rdbu) is first, followed by colour's scale and x's scale.
    assert_eq!(
        (
            list.setting_cursor_channel(),
            list.setting_cursor().map(|r| r.name)
        ),
        (Some(ShelfChannel::Colour), Some(SCHEME_ROW))
    );

    // Step scheme left to auto (brightfield's diverging pair).
    let reports = list.feed_events(&typed(egui::Key::H, "h"));
    assert_eq!(
        reports,
        [ListReport::Set(RowEdit {
            channel: ShelfChannel::Colour,
            row: SCHEME_ROW,
            value: SettingValue::Auto,
        })]
    );
    // Rebind settings after the write: scheme is now auto, while scale and x's scale remain set.
    list.set_settings(settings_of(diverging_auto_scheme));
    assert_eq!(
        (
            list.setting_cursor_channel(),
            list.setting_cursor().map(|r| r.name)
        ),
        (Some(ShelfChannel::Colour), Some(SCHEME_ROW)),
        "cursor stays on colour's scheme row instead of jumping to the row below"
    );
    let pinned_frame = stage.draw(&mut list);
    let strip = pinned_frame.drawn.tabs.as_ref().expect("strip drew");
    assert_eq!(
        texts_in(&pinned_frame, strip.rect),
        ["columns", "\u{b7}", "settings", "\u{b7}", "set 2"],
        "tab strip count reflects only the two rows still set"
    );

    // A second `h` acts on the already-auto scheme row (a no-op), never on another row.
    assert!(
        list.feed_events(&typed(egui::Key::H, "h")).is_empty(),
        "second h must not step another row"
    );
    // Stepping right steps the same scheme row back to rdbu.
    assert_eq!(
        list.feed_events(&typed(egui::Key::L, "l")),
        [ListReport::Set(RowEdit {
            channel: ShelfChannel::Colour,
            row: SCHEME_ROW,
            value: SettingValue::Word("rdbu".to_string()),
        })]
    );

    // Moving the cursor off the pinned auto row drops it from the set tab.
    list.feed_events(&typed(egui::Key::J, "j"));
    assert_eq!(
        (
            list.setting_cursor_channel(),
            list.setting_cursor().map(|r| r.name)
        ),
        (Some(ShelfChannel::Colour), Some(SCALE_ROW))
    );
    let after_move = stage.draw(&mut list);
    assert_eq!(
        after_move
            .drawn
            .settings
            .iter()
            .map(|r| (r.channel, r.name))
            .collect::<Vec<_>>(),
        [
            (ShelfChannel::Colour, SCALE_ROW),
            (ShelfChannel::X, SCALE_ROW)
        ],
        "pinned auto scheme row leaves the list once the cursor moves off it"
    );
}

/// **At the narrowest Outline rail width (160 pt), the three-tab strip stays
/// bounded within its strip rectangle, including with a two-digit set count.**
#[test]
fn three_tab_strip_fits_at_narrow_rail_width() {
    let stage = Stage::with_width(Mode::Light, 160.0);
    // 11 set rows across x (5), y (4), and colour (2).
    let eleven_set = "\
xLabel: People
xScale: log
xTicks: 4
xGrid: false
xReverse: true
yLabel: Height
yScale: symlog
yTicks: 6
yGrid: false
colorScheme: turbo
colorReverse: true
";
    let mut list = list_with(ShelfChannel::X, eleven_set);
    list.feed_events(&tab());
    list.feed_events(&tab());
    let frame = stage.draw(&mut list);
    let strip = frame.drawn.tabs.as_ref().expect("strip drew");
    assert_eq!(strip.tabs.len(), 3);
    assert_eq!(
        texts_in(&frame, strip.tabs[2].word),
        ["set 11"],
        "two-digit set count stays intact at 160 pt"
    );
    assert!(
        strip.tabs.last().expect("third tab").word.right() <= strip.rect.right() + 0.5,
        "third tab overflows narrow 160 pt rail: word={:?} strip={:?}",
        strip.tabs.last().unwrap().word,
        strip.rect
    );
}

// ---------------------------------------------------------------------------
// Full-window end-to-end tests: Outline & shut-rail card, reset + undo.
// ---------------------------------------------------------------------------

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    last_texts: Vec<DrawnText>,
}

impl Window {
    fn open(shut_rail: bool) -> Self {
        let csv = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = Boot::data_file(csv.to_str().expect("utf-8 path")).expect("sample opens");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
            last_texts: Vec::new(),
        };
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            win.app.open_queue().ask_verb("cycle-spine-width");
            win.settle();
        }
        assert!(win.app.focus_pane(PaneKey::new(CHART)));
        win.settle();
        if shut_rail {
            let at = win
                .app
                .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
                .expect("collapse control")
                .center();
            win.click(at);
            assert!(win.app.rail_is_collapsed(arrangement::NAVIGATOR_RAIL));
        }
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let mut texts = Vec::new();
        let _ = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
            texts = text_ink::frame_text(ui.ctx());
        });
        self.last_texts = texts;
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn type_letter(&mut self, key: egui::Key, text: &str) {
        self.run(vec![key_event(key), egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_event(key)]);
        self.run(Vec::new());
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.settle();
        self.run(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.run(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.settle();
    }

    fn open_cell(&mut self, key: egui::Key, letter: &str) {
        self.type_letter(egui::Key::E, "e");
        self.type_letter(key, letter);
    }

    fn list(&self) -> &ColumnList {
        self.app
            .protocol_model()
            .column_list()
            .expect("a list is open")
    }
}

/// **In the window, setting values across x and y, turning to *set 2* with a
/// second `Tab`, resetting each with `⌫` until the empty message shows, and
/// undoing with `u` update the live plot and list together.**
#[test]
fn window_set_tab_lists_resets_and_undoes_across_channels() {
    for shut_rail in [false, true] {
        let mut win = Window::open(shut_rail);

        // Set x's scale to log.
        win.open_cell(egui::Key::X, "x");
        win.press(egui::Key::Tab);
        assert_eq!(win.list().tab(), ListTab::Settings);
        win.type_letter(egui::Key::J, "j");
        assert_eq!(win.list().setting_cursor().map(|r| r.name), Some(SCALE_ROW));
        win.type_letter(egui::Key::L, "l");

        // Switch to y's settings and set y's title.
        win.type_letter(egui::Key::Y, "y");
        assert_eq!(win.list().channel(), ShelfChannel::Y);
        assert_eq!(win.list().tab(), ListTab::Settings);
        assert_eq!(win.list().setting_cursor().map(|r| r.name), Some(TITLE_ROW));
        win.press(egui::Key::Enter);
        win.run(vec![egui::Event::Text("North".to_string())]);
        win.press(egui::Key::Enter);

        // Second Tab from y's settings opens the set tab: y's title first, x's scale second.
        win.press(egui::Key::Tab);
        assert_eq!(win.list().tab(), ListTab::Set);
        assert_eq!(
            (
                win.list().setting_cursor_channel(),
                win.list().setting_cursor().map(|r| r.name)
            ),
            (Some(ShelfChannel::Y), Some(TITLE_ROW)),
            "shut_rail={shut_rail}: y is open so y's set title comes first"
        );
        assert!(
            win.last_texts.iter().any(|t| t.text == "set 2"),
            "shut_rail={shut_rail}: tab strip shows set 2"
        );

        // Reset y's title with Backspace; cursor advances to x's scale.
        win.press(egui::Key::Backspace);
        assert_eq!(win.list().tab(), ListTab::Set);
        assert_eq!(
            (
                win.list().setting_cursor_channel(),
                win.list().setting_cursor().map(|r| r.name)
            ),
            (Some(ShelfChannel::X), Some(SCALE_ROW)),
            "shut_rail={shut_rail}: cursor lands on the remaining x scale row"
        );
        assert!(
            win.last_texts.iter().any(|t| t.text == "set 1"),
            "shut_rail={shut_rail}: tab strip now shows set 1"
        );

        // Reset x's scale with Backspace; list now reads nothing set on this chart.
        win.press(egui::Key::Backspace);
        assert_eq!(win.list().tab(), ListTab::Set);
        assert!(win.list().setting_cursor().is_none());
        assert!(
            win.last_texts.iter().any(|t| t.text == "set 0"),
            "shut_rail={shut_rail}: tab strip now shows set 0"
        );
        assert!(
            win.last_texts.iter().any(|t| t.text == NOTHING_SET),
            "shut_rail={shut_rail}: empty set tab reads '{NOTHING_SET}'"
        );

        // Undo brings x's scale back onto the set tab.
        win.type_letter(egui::Key::U, "u");
        assert_eq!(win.list().tab(), ListTab::Set);
        assert_eq!(
            (
                win.list().setting_cursor_channel(),
                win.list().setting_cursor().map(|r| r.name)
            ),
            (Some(ShelfChannel::X), Some(SCALE_ROW)),
            "shut_rail={shut_rail}: undo restores x's scale onto the set tab"
        );
        assert!(
            win.last_texts.iter().any(|t| t.text == "set 1"),
            "shut_rail={shut_rail}: tab strip returns to set 1 after undo"
        );
    }
}

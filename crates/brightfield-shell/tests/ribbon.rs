//! The ribbon: its tabs in the title band, the selected tab's commands in a band of their own
//! under it, and the sentence a greyed command says, whether the pointer is over it or its key was
//! pressed.
//!
//! The ribbon's taxonomy names only icons the design system carries, so no command on a stage's
//! tab or a contextual tab is drawn without its glyph. The operation forms' icons are checked
//! where the forms join the ribbon, in `brightfield_shell::ribbon`'s own tests.

use crate::support::scenes;

use brightfield_keys::ribbon::{context_groups, stage_groups, Context, Stage};
use brightfield_keys::{registry, Availability, BindingContext, Need, Selected, VerbStatus};
use brightfield_shell::ribbon::RibbonPick;
use brightfield_shell::window::RUN_PROTOCOL;
use brightfield_workbench::arrangement::{CANVAS, RIBBON_BAND, RIBBON_BAND_HEIGHT, TITLE_BAND};
use meridian_egui::Icon;
use scenes::Window;

#[test]
fn every_ribbon_command_names_an_icon_the_design_system_carries() {
    let groups = Stage::ALL
        .into_iter()
        .flat_map(|stage| stage_groups(stage).iter())
        .chain(
            Context::ALL
                .into_iter()
                .flat_map(|context| context_groups(context).iter()),
        );
    let mut checked = 0;
    let mut missing = Vec::new();
    for group in groups {
        for entry in group.iter() {
            checked += 1;
            if Icon::by_name(entry.icon).is_none() {
                missing.push(format!("{} names {:?}", entry.longname, entry.icon));
            }
        }
    }
    assert!(checked > 0, "the taxonomy lists no commands to check");
    assert!(
        missing.is_empty(),
        "the design system's icon manifest carries none of these: {missing:?}"
    );
}

/// Where the last frame drew the tab `pick`.
fn tab(win: &Window, pick: RibbonPick) -> egui::Rect {
    win.app
        .ribbon_tab_rects()
        .iter()
        .find(|(p, _)| *p == pick)
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| panic!("the title band drew no {pick:?} tab"))
}

/// Where the last frame drew the command `longname` on the ribbon's row.
fn command(win: &Window, longname: &str) -> Option<egui::Rect> {
    win.app
        .ribbon_command_rects()
        .iter()
        .find(|(name, _)| *name == longname)
        .map(|(_, rect)| *rect)
}

/// Whether the last frame drew `text` anywhere.
fn on_screen(win: &Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, drawn)| drawn.contains(text))
}

/// The sentence `longname` says in this window, which the test expects it cannot act in.
fn missing(win: &Window, longname: &str) -> String {
    match win.app.availability_of(longname) {
        Some(Availability::Missing(sentence)) => sentence,
        other => panic!("{longname} was expected greyed here and reads {other:?}"),
    }
}

#[test]
fn the_command_row_draws_under_the_title_band_at_its_declared_height() {
    let mut win = scenes::data_file();
    assert!(win.app.ribbon().collapsed, "ribbon defaults collapsed");
    assert_eq!(win.app.region_rect(RIBBON_BAND), None);
    win.press("alt-r");
    let title = win.app.region_rect(TITLE_BAND).expect("the title band");
    let row = win.app.region_rect(RIBBON_BAND).expect("the ribbon band");
    assert!(
        (row.height() - RIBBON_BAND_HEIGHT).abs() < 1e-3,
        "the ribbon band drew {}pt tall against the {RIBBON_BAND_HEIGHT}pt declared",
        row.height()
    );
    let ctx = egui::Context::default();
    meridian_egui::theme::apply(&ctx, meridian_egui::Mode::Light);
    let mut drawn_row_height = 0.0_f32;
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 120.0),
            )),
            ..Default::default()
        },
        |ui| {
            let group = [meridian_egui::Button::new("Filter")];
            let groups: [&[meridian_egui::Button<'_>]; 1] = [&group];
            let response = meridian_egui::ribbon_row(ui, meridian_egui::RibbonRow::new(&groups));
            drawn_row_height = response.response.rect.height();
        },
    );
    assert!(
        (drawn_row_height - RIBBON_BAND_HEIGHT).abs() < 1e-3,
        "meridian_egui::ribbon_row drew {drawn_row_height}pt tall against RIBBON_BAND_HEIGHT ({RIBBON_BAND_HEIGHT}pt)"
    );
    let tab_rects = win.app.ribbon_tab_rects();
    assert!(!tab_rects.is_empty(), "the title band drew no ribbon tabs");
    for (pick, rect) in tab_rects {
        assert!(
            (rect.height() - meridian_design::control::CHROME_MD).abs() < 1e-3,
            "ribbon tab {pick:?} drew {}pt tall against CHROME_MD ({}pt)",
            rect.height(),
            meridian_design::control::CHROME_MD
        );
        assert!(
            title.contains_rect(*rect),
            "ribbon tab {pick:?} at {rect:?} left title band {title:?}"
        );
    }
    assert!(
        (row.top() - title.bottom()).abs() < 1e-3,
        "the ribbon band starts at {} and the title band ends at {}",
        row.top(),
        title.bottom()
    );
    assert!(
        !win.app.ribbon_command_rects().is_empty(),
        "the Shape tab listed no command"
    );
    for (longname, rect) in win.app.ribbon_command_rects() {
        assert!(
            row.contains_rect(*rect),
            "{longname} at {rect:?} left {row:?}"
        );
        // The row is the band's whole height, so a command stands at the band's middle. A
        // margin round the row would lower every command by it.
        assert!(
            (rect.center().y - row.center().y).abs() < 1.0,
            "{longname} stands at {} in a band whose middle is {}",
            rect.center().y,
            row.center().y
        );
    }
}

#[test]
fn the_front_door_draws_no_ribbon() {
    let win = scenes::door();
    assert_eq!(win.app.region_rect(RIBBON_BAND), None);
    assert!(win.app.ribbon_tab_rects().is_empty());
}

#[test]
fn clicking_a_stage_tab_shows_its_commands() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 820.0));
    win.settle();
    assert_eq!(command(&win, "copy-chart-picture"), None);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Publish));
    assert!(
        command(&win, "copy-chart-picture").is_some(),
        "the Publish tab drew {:?}",
        win.app.ribbon_command_rects()
    );
}

/// Half a second with no input, so the next click is not read as the second of a double click.
fn pause(win: &mut Window) {
    win.run(vec![Vec::new(); 30]);
}

/// Two clicks on `at`, near enough together to be a double click.
fn double_click(win: &mut Window, at: egui::Pos2) {
    win.click(at);
    win.click(at);
}

#[test]
fn double_clicking_the_selected_tab_puts_the_command_row_away() {
    let mut win = scenes::data_file();
    win.press("alt-r");
    let canvas = win.app.region_rect(CANVAS).expect("the canvas");
    let shape = tab(&win, RibbonPick::Stage(Stage::Shape)).center();
    double_click(&mut win, shape);
    assert!(
        win.app.ribbon().collapsed,
        "the double click left the ribbon open"
    );
    assert!(!win.app.ribbon().dropdown, "the double click dropped a row");
    assert_eq!(win.app.region_rect(RIBBON_BAND), None);
    let grown = win.app.region_rect(CANVAS).expect("the canvas");
    assert!(
        (grown.height() - canvas.height() - RIBBON_BAND_HEIGHT).abs() < 1e-3,
        "the canvas went from {} to {} tall, not by the band's {RIBBON_BAND_HEIGHT}",
        canvas.height(),
        grown.height()
    );
    pause(&mut win);
    let shape = tab(&win, RibbonPick::Stage(Stage::Shape)).center();
    double_click(&mut win, shape);
    assert!(
        !win.app.ribbon().collapsed,
        "a second double click left it away"
    );
    assert!(win.app.region_rect(RIBBON_BAND).is_some());
}

#[test]
fn toggle_ribbon_puts_it_away_and_brings_it_back() {
    let mut win = scenes::data_file();
    assert!(win.app.ribbon().collapsed);
    assert_eq!(
        win.app.region_rect(RIBBON_BAND),
        None,
        "the band starts put away"
    );
    assert!(win.app.layout().ribbon_collapsed);
    win.press("alt-r");
    assert!(!win.app.ribbon().collapsed);
    assert!(win.app.region_rect(RIBBON_BAND).is_some());
    assert!(
        !win.app.layout().ribbon_collapsed,
        "the layout file was not told"
    );
    win.press("alt-r");
    assert!(win.app.ribbon().collapsed);
    assert_eq!(
        win.app.region_rect(RIBBON_BAND),
        None,
        "the band is put away"
    );
    assert!(win.app.layout().ribbon_collapsed);
}

#[test]
fn a_window_whose_layout_kept_the_ribbon_collapsed_opens_it_collapsed() {
    let mut layout = brightfield_shell::startup::default_layout();
    layout.ribbon_collapsed = true;
    let app = brightfield_shell::window::MeridianApp::headless_with_layout(
        brightfield_shell::window::Boot::empty(),
        layout,
        brightfield_shell::design::Mode::Light,
    );
    assert!(app.ribbon().collapsed);
    assert!(!app.ribbon().dropdown);

    let mut open_layout = brightfield_shell::startup::default_layout();
    open_layout.ribbon_collapsed = false;
    let open_app = brightfield_shell::window::MeridianApp::headless_with_layout(
        brightfield_shell::window::Boot::empty(),
        open_layout,
        brightfield_shell::design::Mode::Light,
    );
    assert!(!open_app.ribbon().collapsed);
    assert!(!open_app.ribbon().dropdown);
}

#[test]
fn a_tab_of_a_collapsed_ribbon_opens_its_commands_as_a_dropdown_row() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 820.0));
    win.settle();
    assert!(win.app.ribbon().collapsed);
    assert_eq!(command(&win, "copy-chart-picture"), None);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    assert!(win.app.ribbon().collapsed, "the click opened the ribbon");
    assert!(win.app.ribbon().dropdown, "the click dropped no row");
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Publish));
    assert_eq!(
        win.app.region_rect(RIBBON_BAND),
        None,
        "the dropped row is no band"
    );
    let title = win.app.region_rect(TITLE_BAND).expect("the title band");
    let copy = command(&win, "copy-chart-picture").expect("the row lists Publish's commands");
    assert!(
        copy.top() >= title.bottom(),
        "Copy picture at {copy:?} is not under the title band {title:?}"
    );
    assert!(
        on_screen(&win, "Copy chart as picture"),
        "the row drew no label"
    );
    // The same tab again puts it away, as a menu title does.
    pause(&mut win);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    assert!(!win.app.ribbon().dropdown);
    assert_eq!(command(&win, "copy-chart-picture"), None);
}

#[test]
fn escape_and_a_click_outside_close_the_dropdown() {
    let mut win = scenes::data_file();
    assert!(win.app.ribbon().collapsed);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    assert!(win.app.ribbon().dropdown);
    win.key(egui::Key::Escape);
    win.settle();
    assert!(!win.app.ribbon().dropdown, "Escape left the row down");
    assert!(win.app.ribbon().collapsed);

    pause(&mut win);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    assert!(win.app.ribbon().dropdown);
    pause(&mut win);
    let canvas = win.app.region_rect(CANVAS).expect("the canvas");
    win.click(canvas.center_bottom() - egui::vec2(0.0, 40.0));
    assert!(
        !win.app.ribbon().dropdown,
        "a click on the canvas left the row down"
    );
    assert!(win.app.ribbon().collapsed);
}

#[test]
fn going_home_puts_a_dropped_row_away() {
    let mut win = scenes::data_file();
    assert!(win.app.ribbon().collapsed);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    assert!(win.app.ribbon().dropdown);
    win.choose("open-home");
    assert!(win.app.front_door_is_live(), "Home left the Protocol open");
    assert!(
        !win.app.ribbon().dropdown,
        "the row stays down, to fall over the next Protocol opened"
    );
    assert!(win.app.ribbon().collapsed, "Home opened the ribbon");
}

#[test]
fn a_press_on_the_dropped_row_gives_the_pane_under_it_no_focus() {
    use brightfield_shell::node_activity::NodeActivity;
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    win.press("cmd-\\");
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Chart));
    assert!(win.app.ribbon().collapsed);
    win.click(tab(&win, RibbonPick::Context).center());
    assert!(
        win.app.ribbon().dropdown,
        "the contextual tab dropped no row"
    );
    let grid = win
        .app
        .canvas_panes()
        .pane_showing(NodeActivity::Grid)
        .expect("the chart split shows the grid beside the chart")
        .rect;
    let (longname, over_grid) = win
        .app
        .ribbon_command_rects()
        .iter()
        .find(|(_, rect)| grid.contains(rect.center()))
        .copied()
        .unwrap_or_else(|| {
            panic!(
                "no command of the dropped row lies over the grid pane {grid:?}: {:?}",
                win.app.ribbon_command_rects()
            )
        });
    pause(&mut win);
    win.click(over_grid.center());
    assert_eq!(
        win.app.focused_canvas_pane(),
        Some(NodeActivity::Chart),
        "the press on {longname} in the row moved focus to the grid under it"
    );
}

#[test]
fn choosing_a_command_from_the_dropdown_closes_it_and_runs_the_command() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 820.0));
    win.settle();
    win.press("cmd-alt-c");
    assert!(win.app.ribbon().collapsed);
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    let copy = command(&win, "copy-chart-picture").expect("the row lists Copy picture");
    pause(&mut win);
    win.applied.clear();
    win.click(copy.center());
    assert!(
        win.applied.contains(&"copy-chart-picture"),
        "the click applied {:?}",
        win.applied
    );
    assert!(!win.app.ribbon().dropdown, "the row stayed down");
    assert!(win.app.ribbon().collapsed);
    assert!(
        win.commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyImage(_))),
        "the chart's picture did not reach the clipboard: {}",
        win.said()
    );
}

#[test]
fn a_tab_the_narrow_band_cuts_away_is_no_control_and_no_anchor() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 820.0));
    win.settle();
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    let run = win.app.run_control_rect().expect("Run");
    let tabs = win.app.ribbon_tab_rects().to_vec();
    assert!(tabs.len() < 5, "the narrow band cut no tab: {tabs:?}");
    for (pick, rect) in &tabs {
        assert!(
            band.contains_rect(*rect),
            "{pick:?} at {rect:?} left the band"
        );
        assert!(
            rect.right() <= run.left(),
            "{pick:?} at {rect:?} reaches Run"
        );
    }
}

#[test]
fn clicking_a_command_performs_it() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 820.0));
    win.settle();
    win.press("cmd-alt-c");
    win.click(tab(&win, RibbonPick::Stage(Stage::Publish)).center());
    let copy = command(&win, "copy-chart-picture").expect("Publish lists Copy picture");
    win.applied.clear();
    win.click(copy.center());
    assert!(
        win.applied.contains(&"copy-chart-picture"),
        "the click applied {:?}",
        win.applied
    );
    assert!(
        win.commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyImage(_))),
        "the chart's picture did not reach the clipboard: {}",
        win.said()
    );
}

#[test]
fn the_contextual_tab_is_named_for_the_activity_and_the_node() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let node = win
        .app
        .header_crumbs()
        .last()
        .cloned()
        .expect("the grid's header names its node");
    let want = format!("Grid \u{b7} {node}");
    win.click(tab(&win, RibbonPick::Context).center());
    assert_eq!(win.app.ribbon().selected, RibbonPick::Context);
    let context = tab(&win, RibbonPick::Context);
    assert!(
        win.app
            .named_controls()
            .iter()
            .any(|c| c.name == want && c.rect == context),
        "no tab is named {want:?}"
    );
    assert!(
        command(&win, "filter-rows-at-cursor").is_some(),
        "the grid's tab leads with the forms its foot row asks"
    );
}

#[test]
fn pointing_at_a_greyed_command_opens_its_reason() {
    let mut win = scenes::data_file();
    win.click(tab(&win, RibbonPick::Stage(Stage::Model)).center());
    let sentence = missing(&win, "relate");
    let relate = command(&win, "relate").expect("Model lists Relate");
    assert_eq!(win.app.ribbon_reason_rect(), None);
    win.run(vec![vec![egui::Event::PointerMoved(relate.center())]]);
    win.settle();
    let shown = win
        .app
        .ribbon_reason_rect()
        .expect("the reason popover opened");
    assert!(shown.top() >= relate.bottom(), "{shown:?} under {relate:?}");
    assert!(on_screen(&win, &sentence), "{sentence:?} is not on screen");
}

#[test]
fn pressing_a_greyed_commands_key_shows_the_same_sentence() {
    let mut win = scenes::live_chart("crossfilter.yaml");
    let sentence = missing(&win, RUN_PROTOCOL);
    let run = win.app.run_control_rect().expect("the title band drew Run");
    win.press("cmd-enter");
    assert!(
        !win.answered.contains(&RUN_PROTOCOL),
        "a refused key is not answered"
    );
    assert_eq!(
        win.app.ribbon_reason().map(|r| r.longname),
        Some(RUN_PROTOCOL)
    );
    let shown = win.app.ribbon_reason_rect().expect("the sentence is up");
    assert!(
        shown.top() >= run.bottom(),
        "{shown:?} under Run at {run:?}"
    );
    assert!(on_screen(&win, &sentence), "{sentence:?} is not on screen");
}

#[test]
fn a_greyed_commands_key_still_says_why_when_its_tab_is_not_open() {
    let mut win = scenes::data_file();
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Shape));
    let sentence = missing(&win, "relate");
    win.press("cmd-alt-m");
    assert!(!win.answered.contains(&"relate"));
    let model = tab(&win, RibbonPick::Stage(Stage::Model));
    let shown = win.app.ribbon_reason_rect().expect("the sentence is up");
    assert!(
        shown.top() >= model.bottom() && (shown.left() - model.left()).abs() < 1.0,
        "{shown:?} is not under the Model tab at {model:?}"
    );
    assert!(on_screen(&win, &sentence), "{sentence:?} is not on screen");
}

#[test]
fn a_refused_keys_sentence_comes_down_after_a_while() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-m");
    assert!(win.app.ribbon_reason().is_some());
    // Five seconds of frames at sixty a second.
    win.run(vec![Vec::new(); 300]);
    assert_eq!(win.app.ribbon_reason(), None);
    assert_eq!(win.app.ribbon_reason_rect(), None);
}

#[test]
fn every_global_key_of_a_greyed_command_says_its_sentence() {
    let mut swept = 0;
    for verb in registry()
        .iter()
        .filter(|v| v.status == VerbStatus::Built && !v.is_reserved())
    {
        for binding in verb
            .binding_specs
            .iter()
            .filter(|b| b.context == BindingContext::Global)
        {
            let mut win = scenes::door();
            let Some(Availability::Missing(sentence)) = win.app.availability_of(verb.longname)
            else {
                continue;
            };
            swept += 1;
            win.press(binding.keystrokes);
            assert!(
                !win.answered.contains(&verb.longname),
                "{} performed {} on the front door, where it cannot act",
                binding.keystrokes,
                verb.longname
            );
            assert!(
                on_screen(&win, &sentence),
                "{} for {} left {sentence:?} off the screen: {}",
                binding.keystrokes,
                verb.longname,
                win.said()
            );
        }
    }
    assert!(swept > 0, "no Global key is greyed on the front door");
}

#[test]
fn at_the_narrow_window_the_title_band_keeps_run_and_every_tab_whole() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
    win.settle();
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    let mark = win.app.mark_rect().expect("the mark");
    let run = win.app.run_control_rect().expect("Run");
    let tabs = win.app.ribbon_tab_rects().to_vec();
    assert_eq!(
        tabs.len(),
        5,
        "four stages and the contextual tab: {tabs:?}"
    );
    let mut drawn = vec![("the mark".to_owned(), mark), ("Run".to_owned(), run)];
    drawn.extend(tabs.iter().map(|(pick, rect)| (format!("{pick:?}"), *rect)));
    for (i, (a, ra)) in drawn.iter().enumerate() {
        assert!(
            band.contains_rect(*ra),
            "{a} at {ra:?} left the band {band:?}"
        );
        for (b, rb) in &drawn[i + 1..] {
            // Tabs abut, so a shared edge is not an overlap.
            let shared = ra.intersect(*rb);
            assert!(
                shared.width() <= 0.0 || shared.height() <= 0.0,
                "{a} at {ra:?} and {b} at {rb:?} overlap"
            );
        }
    }
}

/// The sentence `longname` would say here, whether or not the window can act on it.
fn would_say(win: &Window, longname: &str) -> Option<String> {
    match win.app.availability_of(longname) {
        Some(Availability::Missing(sentence)) => Some(sentence),
        _ => None,
    }
}

#[test]
fn every_model_key_with_nothing_picked_says_its_sentence() {
    let mut swept = 0;
    for verb in registry().iter().filter(|v| {
        brightfield_shell::model_pane::RESHAPE_VERBS.contains(&v.longname)
            && v.needs.iter().any(|r| {
                matches!(
                    r.need,
                    Need::Selected(Selected::ModelTable | Selected::ModelJoin)
                )
            })
    }) {
        for binding in verb
            .binding_specs
            .iter()
            .filter(|b| b.context == BindingContext::Workspace)
        {
            let mut win = scenes::scene_for(verb.longname, BindingContext::Workspace);
            win.app
                .model_pane_mut()
                .expect("the model pane is open")
                .focus
                .selected = None;
            win.settle();
            let sentence = missing(&win, verb.longname);
            scenes::hold_keys(&mut win, BindingContext::Workspace, verb.longname);
            win.press(binding.keystrokes);
            swept += 1;
            assert!(
                !win.answered.contains(&verb.longname),
                "{} performed {} with nothing picked",
                binding.keystrokes,
                verb.longname
            );
            assert!(
                on_screen(&win, &sentence),
                "{} for {} left {sentence:?} off the screen: {}",
                binding.keystrokes,
                verb.longname,
                win.said()
            );
        }
    }
    assert!(swept > 0, "no model key was pressed");

    // `add-join` stays available with nothing picked when two materialised tables exist,
    // and says its sentence when fewer than two materialised tables remain.
    let mut win = scenes::scene_for("add-join", BindingContext::Workspace);
    {
        let pane = win.app.model_pane_mut().expect("the model pane is open");
        pane.focus.selected = None;
    }
    win.settle();
    assert_eq!(
        win.app.availability_of("add-join"),
        Some(Availability::Available)
    );
    {
        let pane = win.app.model_pane_mut().expect("the model pane is open");
        for dataset in pane.model.datasets.iter_mut().skip(1) {
            dataset.meta.excluded = true;
        }
    }
    win.settle();
    let sentence = missing(&win, "add-join");
    assert_eq!(
        sentence,
        "Add join needs at least two loaded tables in the model."
    );
    scenes::hold_keys(&mut win, BindingContext::Workspace, "add-join");
    win.press("shift-a");
    assert!(
        !win.answered.contains(&"add-join"),
        "shift-a performed add-join with only one table"
    );
    assert!(
        on_screen(&win, &sentence),
        "shift-a for add-join left {sentence:?} off the screen: {}",
        win.said()
    );
}

#[test]
fn undo_with_nothing_to_take_back_says_its_sentence() {
    let mut win = scenes::live_chart("crossfilter.yaml");
    scenes::hold_keys(&mut win, BindingContext::Workspace, "undo");
    let sentence = missing(&win, "undo");
    win.press("u");
    assert!(!win.answered.contains(&"undo"), "u took nothing back");
    assert!(
        on_screen(&win, &sentence),
        "{sentence:?} is not on screen: {}",
        win.said()
    );
}

#[test]
fn a_canvas_key_over_another_view_says_nothing() {
    let mut win = scenes::data_file();
    assert!(win.graph_to_canvas(), "the graph took the canvas");
    for (key, longname) in [("u", "undo"), ("y", "keep-join")] {
        let sentence = would_say(&win, longname);
        win.press(key);
        assert_eq!(
            win.app.ribbon_reason().map(|r| r.longname),
            None,
            "{key} over the graph opened a reason"
        );
        if let Some(sentence) = sentence {
            assert!(
                !on_screen(&win, &sentence),
                "{key} over the graph said {sentence:?}"
            );
        }
    }
    // `u` is a chart's key: on the model pane it says nothing, though there it
    // would say Undo needs a chart.
    let mut win = scenes::scene_for("keep-join", BindingContext::Workspace);
    let sentence = missing(&win, "undo");
    win.press("u");
    assert_eq!(
        win.app.ribbon_reason().map(|r| r.longname),
        None,
        "u on the model pane opened a reason"
    );
    assert!(
        !on_screen(&win, &sentence),
        "u on the model pane said {sentence:?}"
    );
}

#[test]
fn e_on_a_chart_that_draws_no_shelf_says_its_sentence() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    win.app.set_shelf_band_drawn(true);
    win.settle();
    scenes::hold_keys(&mut win, BindingContext::Workspace, "set-channel");
    assert!(
        win.app.shelf_band().is_some(),
        "the live chart drew its band first"
    );
    win.app.set_shelf_band_drawn(false);
    win.settle();
    scenes::hold_keys(&mut win, BindingContext::Workspace, "set-channel");
    let sentence = missing(&win, "set-channel");
    win.press("e");
    assert!(
        !win.answered.contains(&"set-channel"),
        "e opened a shelf the chart does not draw"
    );
    assert!(
        on_screen(&win, &sentence),
        "{sentence:?} is not on screen: {}",
        win.said()
    );
}

#[test]
fn e_on_a_single_pane_chart_says_its_sentence() {
    // A live chart drawn as one picture in one pane draws no band, with the
    // shelf on and the hero's spec to read.
    let mut win = scenes::live_chart("crossfilter.yaml");
    win.app.set_shelf_band_drawn(true);
    win.settle();
    scenes::hold_keys(&mut win, BindingContext::Workspace, "set-channel");
    assert!(win.app.shelf_band().is_none(), "the chart drew a band");
    let sentence = missing(&win, "set-channel");
    win.press("e");
    assert!(!win.answered.contains(&"set-channel"));
    assert!(
        on_screen(&win, &sentence),
        "{sentence:?} is not on screen: {}",
        win.said()
    );
}

/// One frame with ⌥ alone held and nothing pressed.
fn hold_option(win: &mut Window) {
    win.frame(egui::Modifiers::ALT, Vec::new());
}

/// Each tab's key, as its key tip reads.
fn tab_keys() -> Vec<String> {
    let reg = registry();
    brightfield_keys::ribbon::RIBBON_VERBS
        .into_iter()
        .filter(|verb| *verb != brightfield_keys::ribbon::TOGGLE_RIBBON)
        .map(|verb| {
            let binding = reg
                .iter()
                .find(|v| v.longname == verb)
                .and_then(|v| v.binding_specs.first())
                .unwrap_or_else(|| panic!("{verb} has a binding"));
            brightfield_keys::keys_label(binding.keystrokes, brightfield_keys::KeyPlatform::host())
        })
        .collect()
}

#[test]
fn holding_option_puts_a_key_tip_on_every_tab_and_command() {
    let mut win = scenes::data_file();
    // Connect lists Open, whose ⌘O fires over the canvas.
    win.press("alt-c");
    let keys = tab_keys();
    assert_eq!(keys.len(), 5, "four stages and the contextual tab");
    for key in &keys {
        assert!(!on_screen(&win, key), "{key} is drawn before ⌥ is held");
    }
    hold_option(&mut win);
    assert!(win.app.key_tips());
    for key in &keys {
        assert!(on_screen(&win, key), "no key tip reads {key}");
    }
    // Each command the row drew with a key carries it as its tip, outside its own slot.
    let views = brightfield_shell::ribbon::ribbon_views(
        &brightfield_shell::ribbon::stage_commands(Stage::Connect),
        &brightfield_keys::Situation::default(),
        win.app.dispatch_context(),
        brightfield_keys::KeyPlatform::host(),
    );
    let keyed: Vec<_> = views
        .iter()
        .flatten()
        .filter_map(|view| Some((view.longname, view.keycap.clone()?)))
        .filter(|(longname, _)| command(&win, longname).is_some())
        .collect();
    assert!(
        !keyed.is_empty(),
        "the Connect tab drew no command with a key"
    );
    for (longname, key) in keyed {
        let at = command(&win, longname).expect("drawn");
        assert!(
            win.drawn
                .iter()
                .any(|(rect, text)| *text == key && !at.contains_rect(*rect)),
            "{longname}'s key {key} is not drawn as a tip on it"
        );
    }
    // Let go, and the tips are gone.
    win.settle();
    assert!(!win.app.key_tips());
    for key in &keys {
        assert!(!on_screen(&win, key), "{key} stays after ⌥ is let go");
    }
}

#[test]
fn option_held_with_another_modifier_shows_no_key_tips() {
    let mut win = scenes::data_file();
    win.frame(egui::Modifiers::ALT | egui::Modifiers::SHIFT, Vec::new());
    assert!(!win.app.key_tips());
    win.frame(egui::Modifiers::ALT | egui::Modifiers::COMMAND, Vec::new());
    assert!(!win.app.key_tips());
}

#[test]
fn option_typed_into_a_text_field_shows_no_key_tips_and_opens_no_tab() {
    let mut win = scenes::data_file();
    win.key(egui::Key::F2);
    assert!(
        win.app.title_place_rects().and_then(|p| p.name).is_some(),
        "F2 opens the title band's Name field"
    );
    let before = win.app.ribbon().selected;
    // ⌥C on macOS types ç.
    win.frame(
        egui::Modifiers::ALT,
        vec![
            scenes::chord(egui::Modifiers::ALT, egui::Key::C),
            egui::Event::Text("ç".to_owned()),
        ],
    );
    assert!(!win.app.key_tips(), "a key tip showed over the Name field");
    for key in tab_keys() {
        assert!(!on_screen(&win, &key), "{key} is drawn over the Name field");
    }
    win.settle();
    assert_eq!(win.app.ribbon().selected, before, "⌥C opened a tab");
    assert!(on_screen(&win, "ç"), "the Name field took no ç");
}

#[test]
fn key_tips_still_show_on_a_collapsed_ribbon() {
    let mut win = scenes::data_file();
    assert!(win.app.ribbon().collapsed);
    hold_option(&mut win);
    assert!(win.app.key_tips());
    for key in tab_keys() {
        assert!(on_screen(&win, &key), "no key tip reads {key}");
    }
}

#[test]
fn option_and_a_tabs_letter_opens_that_tab() {
    let mut win = scenes::data_file();
    win.press("alt-c");
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Connect));
    win.press("alt-p");
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Publish));
    win.press("alt-x");
    assert_eq!(win.app.ribbon().selected, RibbonPick::Context);
    win.press("alt-s");
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Shape));
}

#[test]
fn steps_sheet_draws_on_the_canvas_from_shift_s_and_from_the_graph_ribbon() {
    let mut win = scenes::crosswalk();
    let canvas = win.app.region_rect(CANVAS).expect("the canvas region");
    let in_canvas = |w: &Window, text: &str| {
        w.drawn
            .iter()
            .any(|(rect, drawn)| canvas.contains(rect.center()) && drawn.contains(text))
    };

    assert!(!win.app.protocol_model().show_sheet());
    assert!(
        in_canvas(&win, "Protocol"),
        "the graph canvas head names Protocol"
    );
    assert!(
        !in_canvas(&win, "datapackage_describe"),
        "the steps sheet's rows are not drawn before the sheet opens"
    );

    // Shift-S switches the canvas to the Steps sheet and Esc returns to the graph.
    win.press("shift-s");
    assert!(win.app.protocol_model().show_sheet());
    assert!(
        in_canvas(&win, "Steps"),
        "the canvas head names Steps while the sheet is open"
    );
    assert!(
        in_canvas(&win, "fetch_edgar") && in_canvas(&win, "datapackage_describe"),
        "shift-S drew no steps sheet rows inside the canvas"
    );

    win.press("escape");
    assert!(!win.app.protocol_model().show_sheet());
    assert!(
        !in_canvas(&win, "datapackage_describe"),
        "Esc did not return the canvas to the graph"
    );

    // Clicking Steps sheet on the Graph contextual tab opens and closes it too.
    win.press("alt-r");
    win.click(tab(&win, RibbonPick::Context).center());
    let button =
        command(&win, "open-steps-sheet").expect("the Graph ribbon tab lists open-steps-sheet");
    win.click(button.center());
    win.settle();
    assert!(
        win.app.protocol_model().show_sheet(),
        "clicking Steps sheet on the Graph ribbon did not keep the sheet open"
    );
    assert!(
        in_canvas(&win, "Steps") && in_canvas(&win, "datapackage_describe"),
        "clicking Steps sheet on the Graph ribbon did not draw the sheet on the canvas"
    );

    win.click(button.center());
    win.settle();
    assert!(
        !win.app.protocol_model().show_sheet(),
        "clicking Steps sheet a second time did not close the sheet"
    );
    assert!(
        !in_canvas(&win, "datapackage_describe"),
        "closing the sheet from the Graph ribbon left sheet rows on the canvas"
    );
}

#[test]
fn step_contextual_ribbon_omits_steps_sheet_and_offers_remove_step() {
    use brightfield_shell::window::CanvasHolds;

    let mut win = scenes::two_tables("step-ribbon-context", &[]);
    win.expand_spine();
    let bands_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("bands"))
        .cloned()
        .expect("bands step row");
    win.click(
        bands_row
            .step_rect
            .expect("bands step open target")
            .center(),
    );
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "bands".to_string()
        }
    );

    win.press("alt-r");
    win.click(tab(&win, RibbonPick::Context).center());
    assert_eq!(
        command(&win, "open-steps-sheet"),
        None,
        "Step contextual ribbon tab must not list open-steps-sheet (requires Graph)"
    );
    assert!(
        command(&win, "remove-step").is_some(),
        "Step contextual ribbon tab must list remove-step"
    );
    assert_eq!(
        win.app.availability_of("remove-step"),
        Some(Availability::Available),
        "remove-step must be available for a removable picked step on CanvasHolds::Step"
    );
}

/// Every command drawn on the ribbon's row carries its full label text inside
/// its rect and zero buttons collapsed to icon-only.
fn assert_all_visible_ribbon_commands_labelled(win: &Window, context: &str) {
    assert_eq!(
        win.app.ribbon_icon_only_count(),
        0,
        "{context}: ribbon collapsed {} command(s) to icon-only",
        win.app.ribbon_icon_only_count()
    );
    let rects = win.app.ribbon_command_rects();
    assert!(!rects.is_empty(), "{context}: ribbon drew no commands");
    let reg = registry();
    for (longname, rect) in rects {
        let verb = reg
            .iter()
            .find(|v| v.longname == *longname)
            .unwrap_or_else(|| panic!("{longname} is registered"));
        let label = brightfield_shell::operation_ui::verb_label(verb);
        let has_label = win
            .drawn
            .iter()
            .any(|(text_rect, drawn)| rect.contains(text_rect.center()) && drawn == &label);
        assert!(
            has_label,
            "{context}: command {longname:?} at {rect:?} did not draw its full label {label:?}"
        );
    }
}

#[test]
fn shape_and_model_ribbons_keep_every_visible_command_labelled_at_1440x900() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    // Open the ribbon at 1440x900 and verify every stage tab keeps its visible
    // commands fully labelled with zero icon-only collapse.
    win.press("alt-r");
    for stage in Stage::ALL {
        win.click(tab(&win, RibbonPick::Stage(stage)).center());
        win.settle();
        assert_all_visible_ribbon_commands_labelled(&win, stage.label());
        if let Some(more) = win.app.ribbon_overflow_rect() {
            let row = win.app.region_rect(RIBBON_BAND).expect("the ribbon band");
            assert!(
                row.contains_rect(more),
                "{}: More button at {more:?} left band {row:?}",
                stage.label()
            );
            for (longname, rect) in win.app.ribbon_command_rects() {
                let shared = rect.intersect(more);
                assert!(
                    shared.width() <= 0.0 || shared.height() <= 0.0,
                    "{}: {longname} at {rect:?} overlaps More at {more:?}",
                    stage.label()
                );
            }
        }
    }

    // Shape overflows at 1440x900 into `More (N)`: opening it shows the
    // overflowed commands with full labels, and Escape dismisses only the
    // overflow popover while keeping the ribbon open.
    win.click(tab(&win, RibbonPick::Stage(Stage::Shape)).center());
    win.settle();
    let more = win
        .app
        .ribbon_overflow_rect()
        .expect("Shape tab must show More (N) overflow button at 1440x900");
    assert!(!win.app.ribbon_overflow_open());
    win.click(more.center());
    win.settle();
    assert!(
        win.app.ribbon_overflow_open(),
        "clicking More (N) did not open the overflow menu"
    );
    let menu_rect = win
        .app
        .ribbon_overflow_menu_rect()
        .expect("overflow menu recorded its rect");
    assert!(
        menu_rect.top() >= more.bottom(),
        "overflow menu {menu_rect:?} did not open below {more:?}"
    );
    // An overflowed Shape operation (`limit-rows`, which needs a selected
    // column) renders with its full label inside the overflow popover; before
    // a column is selected, hovering it shows its unavailable reason popover.
    let limit_title = brightfield_shell::operation_ui::title("limit-rows");
    let limit_rect = win
        .drawn
        .iter()
        .find(|(r, text)| menu_rect.contains(r.center()) && text == &limit_title)
        .map(|(r, _)| *r)
        .unwrap_or_else(|| panic!("overflow menu did not list {limit_title:?}"));
    let sentence = missing(&win, "limit-rows");
    win.run(vec![vec![egui::Event::PointerMoved(limit_rect.center())]]);
    win.settle();
    assert!(
        on_screen(&win, &sentence),
        "hovering unavailable overflow item {limit_title:?} did not show {sentence:?}"
    );
    // Escape closes the overflow popover without collapsing the open ribbon.
    win.key(egui::Key::Escape);
    win.settle();
    assert!(!win.app.ribbon_overflow_open());
    assert!(!win.app.ribbon().collapsed);

    // Focus a grid cell so `limit-rows` is available, reopen `More (N)`, and
    // click `limit-rows` to verify it dispatches and closes the overflow menu.
    scenes::hold_keys(&mut win, BindingContext::Grid, "limit-rows");
    let more = win
        .app
        .ribbon_overflow_rect()
        .expect("Shape tab still shows More (N)");
    win.click(more.center());
    win.settle();
    assert!(win.app.ribbon_overflow_open());
    let menu_rect = win
        .app
        .ribbon_overflow_menu_rect()
        .expect("reopened overflow menu recorded its rect");
    let limit_rect = win
        .drawn
        .iter()
        .find(|(r, text)| menu_rect.contains(r.center()) && text == &limit_title)
        .map(|(r, _)| *r)
        .unwrap_or_else(|| panic!("reopened overflow menu did not list {limit_title:?}"));
    win.applied.clear();
    win.click(limit_rect.center());
    win.settle();
    assert!(
        !win.app.ribbon_overflow_open(),
        "clicking an available overflow item must close the overflow menu"
    );
    assert!(
        win.applied.contains(&"limit-rows"),
        "clicking {limit_title:?} in More did not apply limit-rows: {:?}",
        win.applied
    );
    // Dismiss the opened Limit rows form before testing the collapsed dropdown.
    win.key(egui::Key::Escape);
    win.settle();

    // Collapsed-ribbon dropdown also keeps every visible Shape command labelled
    // and allows opening and dismissing its `More (N)` popover cleanly.
    win.press("alt-r");
    assert!(win.app.ribbon().collapsed);
    win.click(tab(&win, RibbonPick::Stage(Stage::Shape)).center());
    win.settle();
    assert!(win.app.ribbon().dropdown);
    assert_all_visible_ribbon_commands_labelled(&win, "Shape dropdown");
    let more = win
        .app
        .ribbon_overflow_rect()
        .expect("Shape dropdown must show More (N) at 1440x900");
    pause(&mut win);
    win.click(more.center());
    win.settle();
    assert!(win.app.ribbon_overflow_open());
    assert!(win.app.ribbon().dropdown);
    // First Escape closes the overflow menu; second Escape closes the dropdown.
    win.key(egui::Key::Escape);
    win.settle();
    assert!(!win.app.ribbon_overflow_open());
    assert!(win.app.ribbon().dropdown);
    win.key(egui::Key::Escape);
    win.settle();
    assert!(!win.app.ribbon().dropdown);
}

#[test]
fn focusing_a_grid_cell_keeps_ribbon_controls_labelled_with_keycaps_at_1440x900() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    win.press("alt-r");
    win.press("cmd-alt-g");
    win.click(tab(&win, RibbonPick::Stage(Stage::Shape)).center());
    win.settle();
    assert_all_visible_ribbon_commands_labelled(&win, "Shape before grid focus");

    // Focus a grid cell so Grid-context single-letter shortcuts (`W`, `O`, `H`, `R`, ...)
    // become live keycaps on the Shape ribbon.
    scenes::hold_keys(&mut win, BindingContext::Grid, "filter-rows-at-cursor");
    assert!(win.app.chart_doc().grid_cursor_on_cell());
    assert_eq!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::GridFocused
    );

    // Zero commands may collapse into icon-only squares or single-letter
    // shortcut pills: primary Shape commands stay fully labelled with keycaps.
    assert_all_visible_ribbon_commands_labelled(&win, "Shape with grid cell focused");
    let dispatch = win.app.dispatch_context();
    let platform = brightfield_keys::KeyPlatform::host();
    for verb in [
        "filter-rows-at-cursor",
        "sort-rows-at-cursor",
        "hide-column",
        "rename-column",
    ] {
        let expected_key = brightfield_shell::ribbon::keycap_of(verb, dispatch, platform)
            .unwrap_or_else(|| panic!("{verb} must have a Grid-focused keycap"));
        let rect = command(&win, verb)
            .unwrap_or_else(|| panic!("{verb} must remain visible on Shape when grid is focused"));
        assert!(
            win.drawn
                .iter()
                .any(|(r, text)| rect.contains(r.center()) && text == &expected_key),
            "{verb} at {rect:?} lost its keycap {expected_key:?} when grid was focused"
        );
    }

    // The contextual Grid tab also keeps every command labelled when focused.
    win.click(tab(&win, RibbonPick::Context).center());
    win.settle();
    assert_all_visible_ribbon_commands_labelled(&win, "Grid context tab with grid cell focused");
}

#[test]
fn no_duplicate_encoding_or_column_list_controls_at_1440x900() {
    use brightfield_workbench::arrangement::{INSPECTOR_RAIL, NAVIGATOR_RAIL};

    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    // Open Split view (chart beside grid), expand spine to List, and switch
    // the right rail to Inspector so all three regions are visible at 1440x900.
    win.choose("split-canvas");
    win.expand_spine();
    let inspector_tab = win
        .app
        .named_controls()
        .iter()
        .find(|c| c.name == "Details")
        .map(|c| c.rect.center())
        .expect("right rail exposes the Inspector tab");
    win.click(inspector_tab);
    win.settle();

    let nav = win.app.region_rect(NAVIGATOR_RAIL).expect("navigator rail");
    let insp = win.app.region_rect(INSPECTOR_RAIL).expect("inspector rail");

    // Chart encoding controls live on the shelf band, not in a duplicated
    // ENCODING section of the right Inspector.
    assert!(
        win.app.shelf_band().is_some(),
        "split view chart must draw its shelf band"
    );
    assert!(
        !win.drawn
            .iter()
            .any(|(r, text)| insp.contains(r.center()) && text.eq_ignore_ascii_case("ENCODING")),
        "right Inspector must not duplicate an ENCODING section"
    );
    assert!(
        !win.drawn
            .iter()
            .any(|(r, text)| insp.contains(r.center()) && text.eq_ignore_ascii_case("FIELDS")),
        "right Inspector must not duplicate a FIELDS section"
    );
    assert!(
        !win.drawn
            .iter()
            .any(|(r, text)| nav.contains(r.center()) && text.eq_ignore_ascii_case("OUTLINE")),
        "left navigator rail must not duplicate an OUTLINE column list"
    );
}

#[test]
fn clicking_a_dropdown_command_while_sliding_open_still_fires_it() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 820.0));
    win.app.set_reduce_motion_override(Some(false));
    win.settle();
    win.press("cmd-alt-c");
    assert!(win.app.ribbon().collapsed);

    // Open the collapsed Publish dropdown and click immediately while the
    // popover is still within its 180 ms vertical reveal slide (so band.top()
    // changes between pointer-down and pointer-up).
    let tab_pt = tab(&win, RibbonPick::Stage(Stage::Publish)).center();
    win.run(vec![
        vec![egui::Event::PointerMoved(tab_pt)],
        vec![
            egui::Event::PointerMoved(tab_pt),
            egui::Event::PointerButton {
                pos: tab_pt,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
        ],
        vec![
            egui::Event::PointerMoved(tab_pt),
            egui::Event::PointerButton {
                pos: tab_pt,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ],
    ]);
    assert!(win.app.ribbon().dropdown, "the click opened the dropdown");
    let copy = command(&win, "copy-chart-picture").expect("Publish lists Copy picture");
    win.applied.clear();
    win.run(vec![
        vec![egui::Event::PointerMoved(copy.center())],
        vec![
            egui::Event::PointerMoved(copy.center()),
            egui::Event::PointerButton {
                pos: copy.center(),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
        ],
        vec![
            egui::Event::PointerMoved(copy.center()),
            egui::Event::PointerButton {
                pos: copy.center(),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ],
    ]);
    assert!(
        win.applied.contains(&"copy-chart-picture"),
        "mid-slide click dropped the command; applied {:?}",
        win.applied
    );
}
